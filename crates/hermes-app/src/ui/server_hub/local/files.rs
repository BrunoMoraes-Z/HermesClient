//! Files tab of a local server (frame 54): the server folder on this PC. Breadcrumb with the path
//! (copy), filter, refresh, new file/folder, "Open in Explorer", a sortable table (name, size,
//! modified) with tags for the files Hermes knows (active world, server jar, `server.properties`
//! → Properties tab, `server-icon.png`, `eula.txt`), and per-row actions: open, show in Explorer,
//! rename, delete (to the launcher trash). Everything stays inside the server folder (names are
//! checked; no `..`, no separators); jars and the active world cannot be renamed or deleted while
//! the server runs.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, div, point, px,
};
use hermes_core::{InstanceId, Message};

use super::{LocalServerHandle, LocalTab};
use crate::app::{HermesApp, Route};
use crate::i18n::{t, ta};
use crate::services::{AppModels, ToastKind};
use crate::theme::colors;
use crate::ui::kit::pill;
use crate::ui::kit::{check_box, format_bytes};
use crate::ui::menu::MenuEntry;
use crate::ui::server_hub::{HubRoute, btn, col_head, icon_btn};
use crate::ui::widgets::{ButtonKind, icon, icon_button, keycap};

// ---------------------------------------------------------------------------
// View model (pure, unit tested)

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortBy {
    #[default]
    Name,
    Size,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sort {
    pub by: SortBy,
    pub desc: bool,
}

impl Sort {
    pub fn toggle(self, by: SortBy) -> Self {
        if self.by == by { Sort { by, desc: !self.desc } } else { Sort { by, desc: by != SortBy::Name } }
    }
}

/// Folders first, then by the column.
pub fn sort_entries(list: &mut [FileEntry], sort: Sort) {
    list.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            let o = match sort.by {
                SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortBy::Size => a.size.cmp(&b.size),
                SortBy::Modified => a.modified.cmp(&b.modified),
            };
            if sort.desc { o.reverse() } else { o }
        })
    });
}

/// A file or folder name the user may create or rename to.
pub fn valid_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty()
        && n == name
        && n != "."
        && n != ".."
        && n.len() <= 200
        && !n.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !n.chars().any(char::is_control)
        && !n.ends_with('.')
}

/// Relative folder (`["world", "region"]`) joined to the server folder, refusing anything that
/// could leave it.
pub fn resolve(root: &Path, rel: &[String]) -> Option<PathBuf> {
    let mut p = root.to_path_buf();
    for part in rel {
        if !valid_name(part) {
            return None;
        }
        p.push(part);
    }
    Some(p)
}

/// What Hermes knows about a top-level file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Known {
    ActiveWorld,
    ServerJar,
    Properties,
    Icon,
    Eula(bool),
}

/// Tag of an entry of the server folder's root (`rel` empty).
pub fn known(rel: &[String], e: &FileEntry, active_world: &str, server_jar: Option<&str>, eula: bool) -> Option<Known> {
    if !rel.is_empty() {
        return None;
    }
    match (e.is_dir, e.name.as_str()) {
        (true, n) if n == active_world => Some(Known::ActiveWorld),
        (false, "server.properties") => Some(Known::Properties),
        (false, "server-icon.png") => Some(Known::Icon),
        (false, "eula.txt") => Some(Known::Eula(eula)),
        (false, n) if server_jar == Some(n) => Some(Known::ServerJar),
        _ => None,
    }
}

/// Renaming/deleting is refused while running for the jars the server holds and the worlds it
/// writes (the active world and its dimension folders, `plugins/`, `mods/`, `libraries/`).
pub fn locked_while_running(rel: &[String], e: &FileEntry, active_world: &str, server_jar: Option<&str>) -> bool {
    match rel.first().map(String::as_str) {
        None => {
            let n = e.name.as_str();
            n == active_world
                || n == format!("{active_world}_nether")
                || n == format!("{active_world}_the_end")
                || matches!(n, "plugins" | "mods" | "libraries" | "logs")
                || server_jar == Some(n)
                || (!e.is_dir && n.to_ascii_lowercase().ends_with(".jar"))
        }
        Some(top) => {
            top == active_world
                || top.starts_with(&format!("{active_world}_"))
                || matches!(top, "plugins" | "mods" | "libraries")
        }
    }
}

/// Entries of a folder (unreadable entries skipped).
pub fn list_dir(dir: &Path) -> std::io::Result<Vec<FileEntry>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)?.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        out.push(FileEntry {
            name: e.file_name().to_string_lossy().into_owned(),
            is_dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified: meta.modified().ok(),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Screen state

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    NewFile,
    NewFolder,
    Rename(String),
    Delete(Vec<String>),
}

pub struct FilesState {
    pub server: Option<InstanceId>,
    seen_rev: u64,
    /// Folder shown, relative to the server folder.
    pub rel: Vec<String>,
    pub entries: Option<Vec<FileEntry>>,
    pub error: Option<SharedString>,
    pub sort: Sort,
    pub selected: std::collections::BTreeSet<String>,
    pub filter: Entity<InputState>,
    pub prompt: Option<Prompt>,
    pub prompt_input: Entity<InputState>,
    pub active_world: String,
    pub server_jar: Option<String>,
    pub eula: bool,
    _subs: Vec<Subscription>,
    tasks: Vec<Task<()>>,
}

impl FilesState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ph = t(cx, "local-files-filter");
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(ph));
        let prompt_input = cx.new(|cx| InputState::new(window, cx));
        let subs = vec![
            cx.subscribe(&filter, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&prompt_input, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        Self {
            server: None,
            seen_rev: 0,
            rel: Vec::new(),
            entries: None,
            error: None,
            sort: Sort::default(),
            selected: Default::default(),
            filter,
            prompt: None,
            prompt_input,
            active_world: "world".into(),
            server_jar: None,
            eula: false,
            _subs: subs,
            tasks: Vec::new(),
        }
    }

    fn ensure(&mut self, server: &LocalServerHandle, cx: &mut Context<Self>) {
        let rev = server.revision(cx);
        if self.server.as_ref() == Some(&server.id) {
            if self.seen_rev != rev {
                self.seen_rev = rev;
                self.reload(server, cx);
            }
            return;
        }
        self.server = Some(server.id.clone());
        self.seen_rev = rev;
        self.rel.clear();
        self.selected.clear();
        self.prompt = None;
        self.reload(server, cx);
    }

    pub fn reload(&mut self, server: &LocalServerHandle, cx: &mut Context<Self>) {
        let cfg = server.config(cx);
        self.server_jar = cfg.as_ref().and_then(|c| match &c.launch {
            Some(hermes_local_servers::LaunchTarget::Jar { jar }) => Some(jar.clone()),
            _ => None,
        });
        if server.mock(cx) {
            let mut list = mock_entries(&self.rel);
            sort_entries(&mut list, self.sort);
            self.entries = Some(list);
            self.active_world = "world".into();
            self.server_jar = Some("paper-1.21.4-232.jar".into());
            self.eula = true;
            if std::env::var("HERMES_MOCK_LOCAL_FILES").is_ok() && self.selected.is_empty() {
                self.selected.insert("server.properties".into());
            }
            cx.notify();
            return;
        }
        let root = server.dir(cx);
        let rel = self.rel.clone();
        let sort = self.sort;
        let task = crate::rt::spawn_blocking(cx, move || {
            let dir = resolve(&root, &rel).ok_or_else(|| std::io::Error::other("invalid path"))?;
            let mut list = list_dir(&dir)?;
            sort_entries(&mut list, sort);
            let active = hermes_local_servers::worlds::active_level(&root).unwrap_or_else(|_| "world".into());
            let eula = std::fs::read_to_string(root.join("eula.txt"))
                .map(|s| s.lines().any(|l| l.trim().eq_ignore_ascii_case("eula=true")))
                .unwrap_or(false);
            Ok::<_, std::io::Error>((list, active, eula))
        });
        let want = (server.id.clone(), self.rel.clone());
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.server.as_ref() != Some(&want.0) || s.rel != want.1 {
                    return;
                }
                match r {
                    Ok(Ok((list, active, eula))) => {
                        s.selected.retain(|n| list.iter().any(|e| &e.name == n));
                        s.entries = Some(list);
                        s.active_world = active;
                        s.eula = eula;
                        s.error = None;
                    }
                    Ok(Err(e)) => {
                        s.entries = Some(Vec::new());
                        s.error = Some(e.to_string().into());
                    }
                    Err(e) => tracing::warn!("files task failed: {e}"),
                }
                cx.notify();
            });
        }));
    }

    fn open_dir(&mut self, rel: Vec<String>, server: &LocalServerHandle, cx: &mut Context<Self>) {
        self.rel = rel;
        self.selected.clear();
        self.entries = None;
        self.reload(server, cx);
    }

    fn dir(&self, server: &LocalServerHandle, cx: &App) -> Option<PathBuf> {
        resolve(&server.dir(cx), &self.rel)
    }
}

fn mock_entries(rel: &[String]) -> Vec<FileEntry> {
    let now = SystemTime::now();
    let ago = |secs: u64| Some(now - std::time::Duration::from_secs(secs));
    let d = |name: &str, secs: u64| FileEntry { name: name.into(), is_dir: true, size: 0, modified: ago(secs) };
    let f =
        |name: &str, size: u64, secs: u64| FileEntry { name: name.into(), is_dir: false, size, modified: ago(secs) };
    if !rel.is_empty() {
        return vec![f("example.yml", 2_048, 600)];
    }
    vec![
        d("logs", 120),
        d("plugins", 720),
        d("world", 5),
        d("world_nether", 5),
        d("world_the_end", 3600),
        d("config", 80 * 86_400),
        f("paper-1.21.4-232.jar", 54_682_419, 3 * 86_400),
        f("server.properties", 1_638, 300),
        f("server-icon.png", 4_300, 3600),
        f("eula.txt", 158, 3 * 86_400),
        f("ops.json", 212, 3 * 86_400),
        f("whitelist.json", 401, 2400),
        f("banned-players.json", 2, 80 * 86_400),
    ]
}

pub fn state(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> Entity<FilesState> {
    app.screen::<FilesState>(cx, |cx| cx.new(|cx| FilesState::new(window, cx)))
}

// ---------------------------------------------------------------------------
// Actions

fn toast_io(e: &std::io::Error, cx: &mut App) {
    let msg = Message::new("local-files-error").arg("error", e.to_string());
    AppModels::get(cx).toasts.update(cx, |t, cx| t.push(ToastKind::Error, msg, None, cx));
}

fn run_io(
    server: &LocalServerHandle,
    st: &Entity<FilesState>,
    op: impl FnOnce() -> std::io::Result<()> + Send + 'static,
    cx: &mut App,
) {
    if server.mock(cx) {
        return;
    }
    let task = crate::rt::spawn_blocking(cx, op);
    let (server, st) = (server.clone(), st.clone());
    cx.spawn(async move |cx| {
        let r = task.await;
        cx.update(|cx| {
            if let Ok(Err(e)) = &r {
                toast_io(e, cx);
            }
            st.update(cx, |s, cx| s.reload(&server, cx));
            server.changed(cx);
        });
    })
    .detach();
}

fn submit_prompt(server: &LocalServerHandle, st: &Entity<FilesState>, cx: &mut App) {
    let (prompt, value, dir) = {
        let s = st.read(cx);
        (s.prompt.clone(), s.prompt_input.read(cx).value().to_string(), s.dir(server, cx))
    };
    let Some(dir) = dir else { return };
    st.update(cx, |s, cx| {
        s.prompt = None;
        cx.notify();
    });
    match prompt {
        Some(Prompt::NewFile) if valid_name(&value) => {
            let p = dir.join(&value);
            run_io(
                server,
                st,
                move || std::fs::OpenOptions::new().write(true).create_new(true).open(&p).map(|_| ()),
                cx,
            )
        }
        Some(Prompt::NewFolder) if valid_name(&value) => {
            let p = dir.join(&value);
            run_io(server, st, move || std::fs::create_dir(&p), cx)
        }
        Some(Prompt::Rename(from)) if valid_name(&value) && value != from => {
            let (a, b) = (dir.join(&from), dir.join(&value));
            run_io(
                server,
                st,
                move || {
                    if b.exists() {
                        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
                    }
                    std::fs::rename(&a, &b)
                },
                cx,
            )
        }
        Some(Prompt::Delete(names)) => {
            let trash = server.trash(cx);
            let paths: Vec<PathBuf> = names.iter().filter(|n| valid_name(n)).map(|n| dir.join(n)).collect();
            st.update(cx, |s, _| s.selected.clear());
            run_io(
                server,
                st,
                move || {
                    for p in paths {
                        trash.put(&p).map_err(std::io::Error::other)?;
                    }
                    Ok(())
                },
                cx,
            )
        }
        _ => {}
    }
}

fn ask(st: &Entity<FilesState>, prompt: Prompt, initial: String, window: &mut Window, cx: &mut App) {
    let input = st.read(cx).prompt_input.clone();
    input.update(cx, |i, cx| {
        i.set_value(initial, window, cx);
        i.focus(window, cx);
    });
    st.update(cx, |s, cx| {
        s.prompt = Some(prompt);
        cx.notify();
    });
}

fn goto_properties(app: &mut HermesApp, server: &LocalServerHandle, cx: &mut Context<HermesApp>) {
    app.navigate(Route::ServerHub(HubRoute::Local { id: server.id.to_string(), tab: LocalTab::Properties }), cx);
}

// ---------------------------------------------------------------------------
// Rendering

fn when_label(m: Option<SystemTime>, cx: &App) -> SharedString {
    let Some(m) = m else { return SharedString::from("—") };
    let Ok(d) = m.duration_since(SystemTime::UNIX_EPOCH) else { return SharedString::from("—") };
    let at = time::OffsetDateTime::from_unix_timestamp(d.as_secs() as i64).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let raw = at.format(&time::format_description::well_known::Rfc3339).unwrap_or_default();
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    if now - at.unix_timestamp() < 86_400 {
        crate::ui::server_hub::ago(at.unix_timestamp(), cx)
    } else if now - at.unix_timestamp() < 7 * 86_400 {
        ta(cx, "local-files-days-ago", crate::args![("count", (now - at.unix_timestamp()) / 86_400)])
    } else {
        crate::ui::server_hub::when(&raw, false, cx)
    }
}

fn file_icon(e: &FileEntry) -> IconName {
    if e.is_dir {
        return IconName::Folder;
    }
    let lower = e.name.to_ascii_lowercase();
    match lower.rsplit_once('.').map(|(_, x)| x) {
        Some("jar") => IconName::FileArchive,
        Some("zip" | "gz") => IconName::FileArchive,
        Some("png" | "jpg" | "jpeg") => IconName::FileImage,
        Some("json" | "yml" | "yaml" | "toml" | "properties") => IconName::FileCode,
        Some("txt" | "log") => IconName::FileText,
        _ => IconName::File,
    }
}

pub fn render(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let st = state(app, window, cx);
    st.update(cx, |s, cx| s.ensure(server, cx));
    let running = server.is_running(cx)
        || (server.mock(cx) && server.state(cx) == crate::services::server_hub::local::RunState::Running);
    let (rel, entries, sort, selected, filter, prompt, active, jar, eula, error) = {
        let s = st.read(cx);
        (
            s.rel.clone(),
            s.entries.clone(),
            s.sort,
            s.selected.clone(),
            s.filter.clone(),
            s.prompt.clone(),
            s.active_world.clone(),
            s.server_jar.clone(),
            s.eula,
            s.error.clone(),
        )
    };
    let q = filter.read(cx).value().to_lowercase();
    let list: Vec<FileEntry> = entries
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| q.is_empty() || e.name.to_lowercase().contains(&q))
        .collect();
    let total: u64 = entries.as_ref().map(|l| l.iter().map(|e| e.size).sum()).unwrap_or(0);
    let count = entries.as_ref().map(Vec::len).unwrap_or(0);
    let root = server.dir(cx);
    let mock = server.mock(cx);

    // Breadcrumb.
    let root_label = if mock { "C:\\…\\servers\\".to_owned() } else { short_parent(&root) };
    let leaf = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut crumbs: Vec<AnyElement> = Vec::new();
    let (st_root, srv_root) = (st.clone(), server.clone());
    crumbs.push(
        div()
            .id("local-files-crumb-root")
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .child(SharedString::from(leaf))
            .on_click(move |_, _, cx| st_root.update(cx, |s, cx| s.open_dir(Vec::new(), &srv_root, cx)))
            .into_any_element(),
    );
    for (i, part) in rel.iter().enumerate() {
        let (st2, srv2, to) = (st.clone(), server.clone(), rel[..=i].to_vec());
        crumbs.push(div().text_color(c.subtle).child("\\").into_any_element());
        crumbs.push(
            div()
                .id(("local-files-crumb", i))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .child(SharedString::from(part.clone()))
                .on_click(move |_, _, cx| st2.update(cx, |s, cx| s.open_dir(to.clone(), &srv2, cx)))
                .into_any_element(),
        );
    }
    let full_path = resolve(&root, &rel).unwrap_or_else(|| root.clone());
    let copy_path = full_path.display().to_string();
    let breadcrumb = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(36.))
        .px(px(12.))
        .rounded(px(8.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .child(icon(IconName::HardDrive, 14., c.muted))
        .child(div().text_size(px(12.)).text_color(c.muted).child(SharedString::from(root_label)))
        .children(crumbs)
        .child(icon_btn(
            "local-files-copy-path",
            IconName::Copy,
            t(cx, "local-files-copy-path"),
            cx,
            move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone())),
        ));
    let (st_r, srv_r) = (st.clone(), server.clone());
    let (st_nf, st_nd) = (st.clone(), st.clone());
    let open_path = full_path.clone();
    let toolbar = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(breadcrumb)
        .child(div().text_size(px(12.)).text_color(c.subtle).child(ta(
            cx,
            "local-files-summary",
            crate::args![("count", count as i64), ("size", format_bytes(total, cx))],
        )))
        .child(div().flex_1())
        .child(
            div()
                .w(px(220.))
                .child(Input::new(&filter).prefix(icon(IconName::Search, 14., c.muted)).suffix(keycap("Ctrl F", &c))),
        )
        .child(icon_btn(
            "local-files-refresh",
            IconName::RefreshCw,
            t(cx, "local-files-refresh"),
            cx,
            move |_, _, cx| st_r.update(cx, |s, cx| s.reload(&srv_r, cx)),
        ))
        .child(btn(
            "local-files-new-file",
            ButtonKind::Secondary,
            Some(IconName::FilePlus),
            t(cx, "local-files-new-file"),
            cx,
            move |_, window, cx| ask(&st_nf, Prompt::NewFile, String::new(), window, cx),
        ))
        .child(btn(
            "local-files-new-folder",
            ButtonKind::Secondary,
            Some(IconName::FolderPlus),
            t(cx, "local-files-new-folder"),
            cx,
            move |_, window, cx| ask(&st_nd, Prompt::NewFolder, String::new(), window, cx),
        ))
        .child(btn(
            "local-files-explorer",
            ButtonKind::Primary,
            Some(IconName::ExternalLink),
            t(cx, "local-files-explorer"),
            cx,
            move |_, _, cx| {
                if !mock && open_path.is_dir() {
                    cx.open_with_system(&open_path);
                }
            },
        ));

    // Table.
    let (st_sort1, st_sort2, st_sort3) = (st.clone(), st.clone(), st.clone());
    let (srv_s1, srv_s2, srv_s3) = (server.clone(), server.clone(), server.clone());
    let arrow = |by: SortBy| {
        (sort.by == by).then(|| icon(if sort.desc { IconName::ArrowDown } else { IconName::ArrowUp }, 12., c.muted))
    };
    let all_names: Vec<String> = list.iter().map(|e| e.name.clone()).collect();
    let all_on = !list.is_empty() && list.iter().all(|e| selected.contains(&e.name));
    let st_all = st.clone();
    let head = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(32.))
        .px(px(16.))
        .border_b_1()
        .border_color(c.border)
        .child(div().id("local-files-all").cursor_pointer().child(check_box(all_on, &c)).on_click(move |_, _, cx| {
            st_all.update(cx, |s, cx| {
                if all_on {
                    s.selected.clear();
                } else {
                    s.selected = all_names.iter().cloned().collect();
                }
                cx.notify();
            })
        }))
        .child(
            sort_head("local-files-sort-name", t(cx, "local-files-col-name"), arrow(SortBy::Name), cx, move |cx| {
                sort_by(&st_sort1, &srv_s1, SortBy::Name, cx)
            })
            .flex_1(),
        )
        .child(
            sort_head("local-files-sort-size", t(cx, "local-files-col-size"), arrow(SortBy::Size), cx, move |cx| {
                sort_by(&st_sort2, &srv_s2, SortBy::Size, cx)
            })
            .w(px(90.))
            .justify_end(),
        )
        .child(
            sort_head(
                "local-files-sort-modified",
                t(cx, "local-files-col-modified"),
                arrow(SortBy::Modified),
                cx,
                move |cx| sort_by(&st_sort3, &srv_s3, SortBy::Modified, cx),
            )
            .w(px(150.)),
        )
        .child(div().w(px(30.)));
    let mut rows: Vec<AnyElement> = vec![head.into_any_element()];
    if !rel.is_empty() {
        let (st_up, srv_up, up) = (st.clone(), server.clone(), rel[..rel.len() - 1].to_vec());
        rows.push(
            div()
                .id("local-files-up")
                .flex()
                .items_center()
                .gap(px(12.))
                .h(px(40.))
                .px(px(16.))
                .border_b_1()
                .border_color(c.border)
                .cursor_pointer()
                .hover(move |s| s.bg(c.surface2))
                .child(div().w(px(16.)))
                .child(icon(IconName::CornerLeftUp, 15., c.muted))
                .child(div().text_color(c.muted).child(".."))
                .on_click(move |_, _, cx| st_up.update(cx, |s, cx| s.open_dir(up.clone(), &srv_up, cx)))
                .into_any_element(),
        );
    }
    for (i, e) in list.iter().enumerate() {
        let k = known(&rel, e, &active, jar.as_deref(), eula);
        let locked = running && locked_while_running(&rel, e, &active, jar.as_deref());
        rows.push(file_row(app, &st, server, e, k, i, selected.contains(&e.name), locked, &rel, cx));
    }
    if entries.is_none() {
        rows.push(
            div()
                .flex()
                .justify_center()
                .py(px(24.))
                .child(crate::ui::widgets::spinner(18., c.muted))
                .into_any_element(),
        );
    } else if list.is_empty() {
        rows.push(
            div()
                .p(px(20.))
                .text_color(c.muted)
                .child(error.unwrap_or_else(|| t(cx, "local-files-empty")))
                .into_any_element(),
        );
    }
    let table = div()
        .id("local-files-table")
        .flex()
        .flex_col()
        .min_h_0()
        .rounded(px(12.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .overflow_y_scroll()
        .children(rows);

    // Selection bar.
    let batch: Option<AnyElement> = (selected.len() > 1).then(|| {
        let names: Vec<String> = selected.iter().cloned().collect();
        let any_locked = running
            && list
                .iter()
                .filter(|e| selected.contains(&e.name))
                .any(|e| locked_while_running(&rel, e, &active, jar.as_deref()));
        let st_d = st.clone();
        let st_c = st.clone();
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .py(px(8.))
            .rounded(px(10.))
            .bg(c.accent_soft)
            .border_1()
            .border_color(c.accent.opacity(0.5))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
                cx,
                "local-files-selected",
                crate::args![("count", names.len() as i64)],
            )))
            .child(div().flex_1())
            .child(btn(
                "local-files-clear",
                ButtonKind::Ghost,
                None,
                t(cx, "local-files-clear"),
                cx,
                move |_, _, cx| {
                    st_c.update(cx, |s, cx| {
                        s.selected.clear();
                        cx.notify();
                    })
                },
            ))
            .child(if any_locked {
                crate::ui::server_hub::btn_disabled(
                    "local-files-delete-sel-off",
                    Some(IconName::Trash),
                    t(cx, "local-files-delete"),
                    cx,
                )
                .into_any_element()
            } else {
                btn(
                    "local-files-delete-sel",
                    ButtonKind::Danger,
                    Some(IconName::Trash),
                    t(cx, "local-files-delete"),
                    cx,
                    move |_, window, cx| ask(&st_d, Prompt::Delete(names.clone()), String::new(), window, cx),
                )
                .into_any_element()
            })
            .into_any_element()
    });

    let mut root_el = div()
        .id("local-files")
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(px(12.))
        .px(px(28.))
        .py(px(16.))
        .child(toolbar)
        .when_some(batch, |d, b| d.child(b))
        .child(table);
    if running {
        root_el = root_el.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(c.subtle)
                .child(icon(IconName::Lock, 12., c.subtle))
                .child(t(cx, "local-files-running-note")),
        );
    }
    if let Some(p) = prompt {
        root_el = root_el.child(prompt_modal(&st, server, p, cx));
    }
    root_el.into_any_element()
}

fn short_parent(root: &Path) -> String {
    let parent = root.parent().map(|p| p.display().to_string()).unwrap_or_default();
    if parent.chars().count() > 28 {
        let tail: String = parent.chars().rev().take(20).collect::<Vec<_>>().into_iter().rev().collect();
        let drive: String = parent.chars().take(3).collect();
        format!("{drive}…{tail}\\")
    } else {
        format!("{parent}\\")
    }
}

fn sort_by(st: &Entity<FilesState>, server: &LocalServerHandle, by: SortBy, cx: &mut App) {
    st.update(cx, |s, cx| {
        s.sort = s.sort.toggle(by);
        if let Some(l) = s.entries.as_mut() {
            sort_entries(l, s.sort);
        }
        let _ = server;
        cx.notify();
    })
}

fn sort_head(
    id: &'static str,
    label: SharedString,
    arrow: Option<gpui_kit::component::Icon>,
    cx: &mut Context<HermesApp>,
    f: impl Fn(&mut App) + 'static,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let c = colors(cx);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(4.))
        .cursor_pointer()
        .child(col_head(label, &c))
        .when_some(arrow, |d, a| d.child(a))
        .on_click(move |_, _, cx| f(cx))
}

#[allow(clippy::too_many_arguments)]
fn file_row(
    _app: &mut HermesApp,
    st: &Entity<FilesState>,
    server: &LocalServerHandle,
    e: &FileEntry,
    k: Option<Known>,
    i: usize,
    selected: bool,
    locked: bool,
    rel: &[String],
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let (st_sel, name_sel) = (st.clone(), e.name.clone());
    let tag_el: Option<AnyElement> = match &k {
        Some(Known::ActiveWorld) => {
            Some(pill(t(cx, "local-files-tag-world"), c.success, c.success_soft).into_any_element())
        }
        Some(Known::ServerJar) => Some(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(20.))
                .px(px(6.))
                .rounded(px(4.))
                .border_1()
                .border_color(c.border)
                .text_size(px(11.))
                .text_color(c.muted)
                .child(icon(IconName::Lock, 11., c.muted))
                .child(t(cx, "local-files-tag-jar"))
                .into_any_element(),
        ),
        Some(Known::Properties) => {
            let srv = server.clone();
            Some(
                div()
                    .id(("local-files-props", i))
                    .text_color(c.accent)
                    .cursor_pointer()
                    .child(t(cx, "local-files-open-props"))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        goto_properties(app, &srv, cx)
                    }))
                    .into_any_element(),
            )
        }
        Some(Known::Icon) => Some(pill("64×64", c.muted, c.surface2).into_any_element()),
        Some(Known::Eula(true)) => Some(pill("eula=true", c.success, c.success_soft).into_any_element()),
        Some(Known::Eula(false)) => Some(pill("eula=false", c.warning, c.warning_soft).into_any_element()),
        None => None,
    };
    let path = server.dir(cx).join(rel.iter().collect::<PathBuf>()).join(&e.name);
    let mock = server.mock(cx);
    let (st_o, srv_o, rel_o, name_o, is_dir) = (st.clone(), server.clone(), rel.to_vec(), e.name.clone(), e.is_dir);
    let path_o = path.clone();
    let open = move |cx: &mut App| {
        if is_dir {
            let mut r = rel_o.clone();
            r.push(name_o.clone());
            st_o.update(cx, |s, cx| s.open_dir(r, &srv_o, cx));
        } else if !mock && path_o.is_file() {
            cx.open_with_system(&path_o);
        }
    };
    let open = std::rc::Rc::new(open);
    let open2 = open.clone();
    let (st_m, name_m, path_m) = (st.clone(), e.name.clone(), path.clone());
    let open_m = open.clone();
    div()
        .id(("local-file", i))
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(40.))
        .px(px(16.))
        .border_b_1()
        .border_color(c.border)
        .cursor_pointer()
        .when(selected, |d| d.bg(c.accent_soft))
        .when(!selected, |d| d.hover(move |s| s.bg(c.surface2)))
        .on_click(move |ev, _, cx| {
            if ev.click_count() >= 2 {
                open(cx);
            }
        })
        .child(div().id(("local-file-check", i)).child(check_box(selected, &c)).on_click(move |_, _, cx| {
            cx.stop_propagation();
            st_sel.update(cx, |s, cx| {
                if !s.selected.remove(&name_sel) {
                    s.selected.insert(name_sel.clone());
                }
                cx.notify();
            })
        }))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .child(icon(file_icon(e), 15., if e.is_dir { c.accent } else { c.muted }))
                .child(div().id(("local-file-name", i)).truncate().child(SharedString::from(e.name.clone())).on_click(
                    move |_, _, cx| {
                        cx.stop_propagation();
                        open2(cx)
                    },
                ))
                .when_some(tag_el, |d, t| d.child(t)),
        )
        .child(div().w(px(90.)).text_right().text_size(px(12.)).text_color(c.muted).child(if e.is_dir {
            SharedString::from("—")
        } else {
            format_bytes(e.size, cx).into()
        }))
        .child(div().w(px(150.)).text_size(px(12.)).text_color(c.muted).child(when_label(e.modified, cx)))
        .child(icon_button(("local-file-more", i), IconName::Ellipsis, 30., false, cx).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let mut entries = Vec::new();
                let o = open_m.clone();
                entries.push(MenuEntry::item(
                    if is_dir { IconName::FolderOpen } else { IconName::ExternalLink },
                    t(cx, "local-files-open"),
                    move |_, _, cx| o(cx),
                ));
                let p = path_m.clone();
                entries.push(MenuEntry::item(IconName::Folder, t(cx, "local-files-reveal"), move |_, _, cx| {
                    if !mock && let Some(parent) = p.parent() {
                        cx.open_with_system(parent);
                    }
                }));
                let (s1, n1) = (st_m.clone(), name_m.clone());
                entries.push(
                    MenuEntry::item(IconName::Pencil, t(cx, "local-files-rename"), move |_, window, cx| {
                        ask(&s1, Prompt::Rename(n1.clone()), n1.clone(), window, cx)
                    })
                    .disabled(locked),
                );
                entries.push(MenuEntry::Separator);
                let (s2, n2) = (st_m.clone(), name_m.clone());
                entries.push(
                    MenuEntry::item(IconName::Trash, t(cx, "local-files-delete"), move |_, window, cx| {
                        ask(&s2, Prompt::Delete(vec![n2.clone()]), String::new(), window, cx)
                    })
                    .danger()
                    .disabled(locked),
                );
                this.open_menu(point(ev.position.x - px(210.), ev.position.y + px(16.)), entries, cx);
            }),
        ))
        .into_any_element()
}

fn prompt_modal(
    st: &Entity<FilesState>,
    server: &LocalServerHandle,
    p: Prompt,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let input = st.read(cx).prompt_input.clone();
    let value = input.read(cx).value().to_string();
    let (title, ok_label, danger): (SharedString, SharedString, bool) = match &p {
        Prompt::NewFile => (t(cx, "local-files-new-file"), t(cx, "local-files-create"), false),
        Prompt::NewFolder => (t(cx, "local-files-new-folder"), t(cx, "local-files-create"), false),
        Prompt::Rename(_) => (t(cx, "local-files-rename"), t(cx, "local-files-rename"), false),
        Prompt::Delete(names) => (
            ta(cx, "local-files-delete-title", crate::args![("count", names.len() as i64)]),
            t(cx, "local-files-delete"),
            true,
        ),
    };
    let ok = match &p {
        Prompt::Delete(_) => true,
        Prompt::Rename(from) => valid_name(&value) && value != *from,
        _ => valid_name(&value),
    };
    let body: AnyElement = match &p {
        Prompt::Delete(names) => div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(names.iter().take(8).map(|n| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(IconName::File, 13., c.muted))
                    .child(SharedString::from(n.clone()))
            }))
            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "local-files-delete-note")))
            .into_any_element(),
        _ => div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(Input::new(&input))
            .when(!ok && !value.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(c.danger).child(t(cx, "local-files-invalid-name")))
            })
            .into_any_element(),
    };
    let (st_ok, srv_ok) = (st.clone(), server.clone());
    let st_x = st.clone();
    let st_scrim = st.clone();
    let st_key = st.clone();
    let srv_key = server.clone();
    div()
        .id("local-files-prompt-scrim")
        .absolute()
        .inset_0()
        .bg(c.overlay)
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .on_click(move |_, _, cx| {
            st_scrim.update(cx, |s, cx| {
                s.prompt = None;
                cx.notify();
            })
        })
        .child(
            div()
                .id("local-files-prompt")
                .occlude()
                .on_click(|_, _, cx| cx.stop_propagation())
                .on_key_down(move |ev: &gpui_kit::KeyDownEvent, _, cx| match ev.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        st_key.update(cx, |s, cx| {
                            s.prompt = None;
                            cx.notify();
                        })
                    }
                    "enter" => {
                        cx.stop_propagation();
                        submit_prompt(&srv_key, &st_key, cx)
                    }
                    _ => {}
                })
                .w(px(440.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .p(px(20.))
                .rounded(px(14.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border_strong)
                .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(body)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(10.))
                        .child(btn(
                            "local-files-prompt-cancel",
                            ButtonKind::Ghost,
                            None,
                            t(cx, "action-cancel"),
                            cx,
                            move |_, _, cx| {
                                st_x.update(cx, |s, cx| {
                                    s.prompt = None;
                                    cx.notify();
                                })
                            },
                        ))
                        .child(if ok {
                            btn(
                                "local-files-prompt-ok",
                                if danger { ButtonKind::Danger } else { ButtonKind::Primary },
                                None,
                                ok_label,
                                cx,
                                move |_, _, cx| submit_prompt(&srv_ok, &st_ok, cx),
                            )
                            .into_any_element()
                        } else {
                            crate::ui::server_hub::btn_disabled("local-files-prompt-off", None, ok_label, cx)
                                .into_any_element()
                        }),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, dir: bool, size: u64) -> FileEntry {
        FileEntry { name: name.into(), is_dir: dir, size, modified: None }
    }

    #[test]
    fn sorting_keeps_folders_first() {
        let mut l = vec![e("b.txt", false, 5), e("world", true, 0), e("A.jar", false, 50), e("config", true, 0)];
        sort_entries(&mut l, Sort::default());
        assert_eq!(l.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["config", "world", "A.jar", "b.txt"]);
        let s = Sort::default().toggle(SortBy::Size);
        assert!(s.desc, "sizes start with the largest");
        sort_entries(&mut l, s);
        assert_eq!(l[2].name, "A.jar");
        assert_eq!(Sort::default().toggle(SortBy::Name), Sort { by: SortBy::Name, desc: true });
    }

    #[test]
    fn names_and_paths_stay_inside() {
        assert!(valid_name("server.properties"));
        assert!(!valid_name(".."));
        assert!(!valid_name("a/b"));
        assert!(!valid_name("a\\b"));
        assert!(!valid_name(" x"));
        assert!(!valid_name("con:"));
        assert!(!valid_name("x."));
        let root = Path::new("srv");
        assert_eq!(
            resolve(root, &["world".into(), "region".into()]),
            Some(PathBuf::from("srv").join("world").join("region"))
        );
        assert_eq!(resolve(root, &["..".into()]), None);
        assert_eq!(resolve(root, &[]), Some(PathBuf::from("srv")));
    }

    #[test]
    fn known_files_and_locks() {
        let jar = Some("paper.jar");
        assert_eq!(known(&[], &e("world", true, 0), "world", jar, true), Some(Known::ActiveWorld));
        assert_eq!(known(&[], &e("paper.jar", false, 1), "world", jar, true), Some(Known::ServerJar));
        assert_eq!(known(&[], &e("eula.txt", false, 1), "world", jar, false), Some(Known::Eula(false)));
        assert_eq!(known(&["plugins".into()], &e("server.properties", false, 1), "world", jar, true), None);
        assert!(locked_while_running(&[], &e("world_nether", true, 0), "world", jar));
        assert!(locked_while_running(&[], &e("plugins", true, 0), "world", jar));
        assert!(locked_while_running(&[], &e("other.jar", false, 1), "world", jar));
        assert!(!locked_while_running(&[], &e("ops.json", false, 1), "world", jar));
        assert!(!locked_while_running(&[], &e("old-world", true, 0), "world", jar));
        assert!(locked_while_running(&["plugins".into()], &e("x.yml", false, 1), "world", jar));
        assert!(!locked_while_running(&["config".into()], &e("x.yml", false, 1), "world", jar));
    }

    #[test]
    fn lists_a_real_folder() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("world")).unwrap();
        std::fs::write(tmp.path().join("eula.txt"), "eula=true").unwrap();
        let mut l = list_dir(tmp.path()).unwrap();
        sort_entries(&mut l, Sort::default());
        assert_eq!(l.len(), 2);
        assert!(l[0].is_dir && l[1].size == 9);
        assert_eq!(mock_entries(&[]).iter().filter(|e| e.is_dir).count(), 6);
    }
}
