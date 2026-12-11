//! Plugins / Mods tab of a local server (frames 51–53): the jars of `plugins/` and/or `mods/`
//! (name, version, source, compatibility, side for mods, enabled toggle, update, remove), "Add
//! .jar…", the search (Modrinth, Hangar, CurseForge with a compatibility filter) and install with
//! hash verification. The same search, with data packs, serves the Worlds tab.
//!
//! The server keeps its jars open, so changes made while it runs are staged ([`StagedOps`]) and
//! applied when it stops ("Restart now" stops, applies and starts again). Client-only mods
//! (declared by their metadata, [`hermes_local_servers::content::mod_side`]) are disabled when the
//! server is stopped and reported in a banner.
//!
//! Where each installed jar came from is remembered in `<server>/.hermes/content-sources.json`
//! (source, project, version, game versions) for the Source column and update checks.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, img, px,
};
use hermes_core::jobs::JobKind;
use hermes_core::{InstanceId, Message};
use hermes_local_servers::content::{self, ContentFolder, ContentJar, ModSide};
use hermes_local_servers::sources::{self, ContentHit, ContentSources, ContentType, ContentVersion, Source};
use hermes_local_servers::{ServerKind, schema};
use serde::{Deserialize, Serialize};

use super::LocalServerHandle;
use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::services::{AppModels, JobRequest, ToastKind, user_error};
use crate::theme::{Palette, colors};
use crate::ui::kit::{activatable, check_box, format_bytes, format_count, segmented};
use crate::ui::server_hub::{btn, btn_disabled, col_head, icon_btn};
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, icon, keycap, tag};

// ---------------------------------------------------------------------------
// View model (pure, unit tested)

/// Where an installed jar came from (`content-sources.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceEntry {
    pub file_name: String,
    pub source: Source,
    pub project_id: String,
    pub version_id: String,
    pub version_number: String,
    pub title: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceIndex {
    #[serde(default)]
    pub entries: Vec<SourceEntry>,
}

pub const SOURCES_FILE: &str = "content-sources.json";
const MAX_INDEX_BYTES: u64 = 1024 * 1024;

impl SourceIndex {
    pub fn path(server_dir: &Path) -> PathBuf {
        server_dir.join(hermes_local_servers::server::HERMES_DIR).join(SOURCES_FILE)
    }

    /// Missing, too large or unreadable → empty.
    pub fn load(server_dir: &Path) -> Self {
        let p = Self::path(server_dir);
        if std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0) > MAX_INDEX_BYTES {
            return Self::default();
        }
        std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, server_dir: &Path) -> std::io::Result<()> {
        let p = Self::path(server_dir);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        hermes_store::write_atomic(&p, &bytes).map_err(std::io::Error::other)
    }

    /// Entry of a jar (`.disabled` ignored).
    pub fn get(&self, file_name: &str) -> Option<&SourceEntry> {
        let base = base_name(file_name);
        self.entries.iter().find(|e| e.file_name == base)
    }

    pub fn has_project(&self, source: Source, project: &str) -> bool {
        self.entries.iter().any(|e| e.source == source && e.project_id == project)
    }

    pub fn upsert(&mut self, e: SourceEntry) {
        self.entries.retain(|x| x.file_name != e.file_name && !(x.source == e.source && x.project_id == e.project_id));
        self.entries.push(e);
    }

    pub fn remove(&mut self, file_name: &str) {
        let base = base_name(file_name);
        self.entries.retain(|e| e.file_name != base);
    }
}

/// File name without `.disabled`.
pub fn base_name(file_name: &str) -> &str {
    file_name.strip_suffix(content::DISABLED_SUFFIX).unwrap_or(file_name)
}

/// Compatibility shown for a jar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compat {
    /// Fits this version (`label`: `1.21.4`, `NeoForge 1.21.1`).
    Ok(String),
    /// Built for another version; may work (`Made for 1.21.1`).
    Other(String),
    /// Will not load (`api-version` newer than the server, not Folia-ready, client-only mod).
    Broken(BrokenReason),
    /// Nothing to go on.
    Unknown,
    /// The jar could not be read.
    Damaged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrokenReason {
    NeedsNewer(String),
    NotFolia,
    ClientOnly,
}

/// `major.minor` of a release id (`1.21.4` → `(1, 21)`).
fn major_minor(v: &str) -> Option<(u32, u32)> {
    let k = schema::release_key(v.trim().trim_matches(['\'', '"']))?;
    Some((*k.first()?, *k.get(1)?))
}

/// Compatibility of a jar with `kind` / `game`.
pub fn compat(
    jar: &ContentJar,
    side: Option<ModSide>,
    entry: Option<&SourceEntry>,
    kind: ServerKind,
    game: &str,
) -> Compat {
    if jar.damaged {
        return Compat::Damaged;
    }
    if side == Some(ModSide::ClientOnly) {
        return Compat::Broken(BrokenReason::ClientOnly);
    }
    if let Some(p) = &jar.plugin {
        if kind == ServerKind::Folia && !p.folia_supported {
            return Compat::Broken(BrokenReason::NotFolia);
        }
        if let (Some(api), Some(g)) = (p.api_version.as_deref(), major_minor(game))
            && let Some(a) = major_minor(api)
            && a > g
        {
            return Compat::Broken(BrokenReason::NeedsNewer(api.trim_matches(['\'', '"']).to_owned()));
        }
    }
    let label = |g: &str| match kind.mod_loader().filter(|_| jar.plugin.is_none()) {
        Some(l) => format!("{} {g}", loader_name(l)),
        None => g.to_owned(),
    };
    if let Some(e) = entry.filter(|e| !e.game_versions.is_empty()) {
        if e.game_versions.iter().any(|v| v == game) {
            return Compat::Ok(label(game));
        }
        let newest =
            e.game_versions.iter().max_by(|a, b| schema::compare_releases(a, b).unwrap_or(std::cmp::Ordering::Equal));
        return Compat::Other(newest.cloned().unwrap_or_default());
    }
    if jar.plugin.as_ref().is_some_and(|p| p.api_version.is_some()) {
        return Compat::Ok(label(game));
    }
    Compat::Unknown
}

fn loader_name(l: hermes_core::LoaderKind) -> &'static str {
    match l {
        hermes_core::LoaderKind::Fabric => "Fabric",
        hermes_core::LoaderKind::Forge => "Forge",
        hermes_core::LoaderKind::NeoForge => "NeoForge",
        _ => "Mod",
    }
}

/// A change to `plugins/`/`mods/` waiting for the server to stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentOp {
    SetEnabled {
        file: String,
        enabled: bool,
    },
    Remove {
        file: String,
    },
    /// A downloaded or picked jar to copy in (`replaces`: the jar it updates).
    Add {
        source: PathBuf,
        replaces: Option<String>,
        entry: Option<SourceEntry>,
    },
}

/// Staged changes, in order (toggling back cancels a staged toggle).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StagedOps {
    pub ops: Vec<ContentOp>,
}

impl StagedOps {
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    pub fn len(&self) -> usize {
        self.ops.len()
    }

    pub fn set_enabled(&mut self, file: &str, current: bool, enabled: bool) {
        self.ops.retain(|o| !matches!(o, ContentOp::SetEnabled { file: f, .. } if f == file));
        if enabled != current {
            self.ops.push(ContentOp::SetEnabled { file: file.to_owned(), enabled });
        }
    }

    pub fn remove(&mut self, file: &str) {
        self.ops.retain(|o| !matches!(o, ContentOp::SetEnabled { file: f, .. } if f == file));
        if !self.is_removed(file) {
            self.ops.push(ContentOp::Remove { file: file.to_owned() });
        }
    }

    pub fn add(&mut self, source: PathBuf, replaces: Option<String>, entry: Option<SourceEntry>) {
        self.ops.push(ContentOp::Add { source, replaces, entry });
    }

    pub fn effective_enabled(&self, file: &str, current: bool) -> bool {
        self.ops
            .iter()
            .rev()
            .find_map(|o| match o {
                ContentOp::SetEnabled { file: f, enabled } if f == file => Some(*enabled),
                _ => None,
            })
            .unwrap_or(current)
    }

    pub fn is_removed(&self, file: &str) -> bool {
        self.ops.iter().any(|o| match o {
            ContentOp::Remove { file: f } => f == file,
            ContentOp::Add { replaces: Some(r), .. } => r == file,
            _ => false,
        })
    }

    pub fn is_staged(&self, file: &str) -> bool {
        self.is_removed(file)
            || self.ops.iter().any(|o| matches!(o, ContentOp::SetEnabled { file: f, .. } if f == file))
    }

    /// Names of the jars affected (for the restart banner).
    pub fn names(&self) -> Vec<String> {
        self.ops
            .iter()
            .map(|o| match o {
                ContentOp::SetEnabled { file, .. } | ContentOp::Remove { file } => base_name(file).to_owned(),
                ContentOp::Add { source, .. } => {
                    source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                }
            })
            .collect()
    }

    /// Applies every change (server stopped). Returns the problems (the others still apply).
    pub fn apply(
        &self,
        server_dir: &Path,
        folder: ContentFolder,
        trash: &hermes_instance::Trash,
        index: &mut SourceIndex,
    ) -> Vec<hermes_local_servers::LocalServerError> {
        let mut errors = Vec::new();
        for op in &self.ops {
            let r = match op {
                ContentOp::SetEnabled { file, enabled } => {
                    content::set_enabled(server_dir, folder, file, *enabled, false).map(|_| ())
                }
                ContentOp::Remove { file } => {
                    content::remove(server_dir, folder, file, trash, false).map(|_| index.remove(file))
                }
                ContentOp::Add { source, replaces, entry } => {
                    let r = (|| {
                        if let Some(old) = replaces {
                            content::remove(server_dir, folder, old, trash, false)?;
                            index.remove(old);
                        }
                        let name = content::add_jar(server_dir, folder, source, false)?;
                        if let Some(e) = entry {
                            index.upsert(SourceEntry { file_name: name, ..e.clone() });
                        }
                        Ok(())
                    })();
                    let _ = std::fs::remove_file(source);
                    r
                }
            };
            if let Err(e) = r {
                errors.push(e);
            }
        }
        errors
    }
}

/// Filter of the mods list by side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SideFilter {
    #[default]
    All,
    Both,
    ServerOnly,
    ClientOnly,
}

/// Name/description match of the filter box.
pub fn matches_filter(jar: &ContentJar, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let desc = jar
        .plugin
        .as_ref()
        .and_then(|p| p.description.clone())
        .or_else(|| jar.mods.first().and_then(|m| m.description.clone()))
        .unwrap_or_default();
    jar.display_name().to_lowercase().contains(&q)
        || jar.file_name.to_lowercase().contains(&q)
        || desc.to_lowercase().contains(&q)
}

/// Merges hits of several sources: newest duplicates (same title) dropped, most downloaded first.
pub fn merge_hits(lists: Vec<Vec<ContentHit>>) -> Vec<ContentHit> {
    let mut out: Vec<ContentHit> = Vec::new();
    for h in lists.into_iter().flatten() {
        if !out.iter().any(|o| o.title.eq_ignore_ascii_case(&h.title) && o.author.eq_ignore_ascii_case(&h.author)) {
            out.push(h);
        }
    }
    out.sort_by_key(|h| std::cmp::Reverse(h.downloads));
    out
}

/// Work to run after the staged changes are applied (start the server again).
type AfterApply = Option<Box<dyn FnOnce(&mut App)>>;

/// Content type of a folder.
pub fn folder_type(f: ContentFolder) -> ContentType {
    match f {
        ContentFolder::Plugins => ContentType::Plugin,
        ContentFolder::Mods => ContentType::Mod,
    }
}

// ---------------------------------------------------------------------------
// Installed list state

#[derive(Debug, Clone)]
pub struct JarVm {
    pub jar: ContentJar,
    pub side: Option<ModSide>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Installed,
    Search,
}

pub struct PluginsState {
    pub server: Option<InstanceId>,
    pub kind: ServerKind,
    pub game: String,
    seen_rev: u64,
    pub folder: ContentFolder,
    pub view: View,
    pub jars: Vec<JarVm>,
    pub loaded: bool,
    pub index: SourceIndex,
    pub staged: StagedOps,
    pub updates: HashMap<String, ContentVersion>,
    pub checking: bool,
    /// Client-only mods disabled automatically on the last load.
    pub auto_disabled: Vec<String>,
    pub filter: Entity<InputState>,
    pub side_filter: SideFilter,
    pub side_open: bool,
    pub search: Option<Entity<SearchState>>,
    /// Install confirmation with dependencies ([`super::deps`]).
    pub deps: Option<super::deps::DepConfirm>,
    /// Required dependencies of the installed jars that nothing installed provides.
    pub missing: Vec<content::MissingDependency>,
    /// "Install missing dependencies" is looking them up.
    pub deps_busy: bool,
    was_running: bool,
    _subs: Vec<Subscription>,
    tasks: Vec<Task<()>>,
}

impl PluginsState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx));
        let subs = vec![cx.subscribe(&filter, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })];
        Self {
            server: None,
            kind: ServerKind::Paper,
            game: String::new(),
            seen_rev: 0,
            folder: ContentFolder::Plugins,
            view: View::Installed,
            jars: Vec::new(),
            loaded: false,
            index: SourceIndex::default(),
            staged: StagedOps::default(),
            updates: HashMap::new(),
            checking: false,
            auto_disabled: Vec::new(),
            filter,
            side_filter: SideFilter::All,
            side_open: false,
            search: None,
            deps: None,
            missing: Vec::new(),
            deps_busy: false,
            was_running: false,
            _subs: subs,
            tasks: Vec::new(),
        }
    }

    fn ensure(&mut self, server: &LocalServerHandle, window: &mut Window, cx: &mut Context<Self>) {
        let rev = server.revision(cx);
        let running = server.is_running(cx);
        if self.server.as_ref() == Some(&server.id) {
            // The server stopped with staged changes: apply them now.
            if self.was_running && !running && !self.staged.is_empty() && !server.mock(cx) {
                self.apply_staged(server, None, cx);
            }
            self.was_running = running;
            if self.seen_rev != rev {
                self.seen_rev = rev;
                self.reload(server, cx);
            }
            return;
        }
        let kind = server.kind(cx).unwrap_or(ServerKind::Paper);
        self.server = Some(server.id.clone());
        self.kind = kind;
        self.game = server.game_version(cx);
        self.seen_rev = rev;
        self.was_running = running;
        self.folder = if kind.content().plugins { ContentFolder::Plugins } else { ContentFolder::Mods };
        self.view = View::Installed;
        self.staged = StagedOps::default();
        self.updates.clear();
        self.auto_disabled.clear();
        self.search = None;
        self.deps = None;
        self.missing.clear();
        let ph = t(
            cx,
            if self.folder == ContentFolder::Plugins {
                "local-content-filter-plugins"
            } else {
                "local-content-filter-mods"
            },
        );
        self.filter.update(cx, |i, cx| i.set_placeholder(ph, window, cx));
        self.reload(server, cx);
        let mock_env = std::env::var("HERMES_MOCK_LOCAL_CONTENT").unwrap_or_default();
        if mock_env == "search" || mock_env == "deps" {
            self.view = View::Search;
        }
        if server.mock(cx) && self.folder == ContentFolder::Plugins {
            let label = format!("{} {}", self.kind.display_name(), self.game);
            match mock_env.as_str() {
                "deps" => self.deps = Some(super::deps::mock_confirm(Some("EconomyShopGUI"), &label)),
                "deps-missing" => self.deps = Some(super::deps::mock_confirm(None, &label)),
                _ => {}
            }
        }
    }

    pub fn reload(&mut self, server: &LocalServerHandle, cx: &mut Context<Self>) {
        if server.mock(cx) {
            let (jars, index) = mock_jars(self.folder);
            self.jars = jars;
            self.index = index;
            self.loaded = true;
            if self.updates.is_empty() {
                self.updates = mock_updates(self.folder);
            }
            let mock_env = std::env::var("HERMES_MOCK_LOCAL_CONTENT").unwrap_or_default();
            if self.folder == ContentFolder::Mods {
                self.auto_disabled = vec!["Sodium".into()];
            } else if mock_env.starts_with("missing") || mock_env == "deps-missing" {
                self.missing = super::deps::mock_missing();
            } else if !mock_env.is_empty() && !mock_env.starts_with("deps") && self.staged.is_empty() {
                self.staged.set_enabled("CoreProtect-22.4.jar", true, false);
            }
            cx.notify();
            return;
        }
        let dir = server.dir(cx);
        let folder = self.folder;
        let running = server.is_running(cx);
        let want = server.id.clone();
        let task = crate::rt::spawn_blocking(cx, move || {
            let list = content::list(&dir, folder)?;
            let mut out = Vec::new();
            let mut disabled = Vec::new();
            for jar in list {
                let side = (folder == ContentFolder::Mods && !jar.damaged)
                    .then(|| content::mod_side(&jar.path).ok())
                    .flatten();
                // Client-only mods crash or are ignored on a dedicated server: turn them off.
                if side == Some(ModSide::ClientOnly)
                    && jar.enabled
                    && !running
                    && let Ok(new_name) = content::set_enabled(&dir, folder, &jar.file_name, false, false)
                {
                    disabled.push(jar.display_name());
                    let path = jar.path.with_file_name(&new_name);
                    out.push(JarVm { jar: ContentJar { file_name: new_name, path, enabled: false, ..jar }, side });
                    continue;
                }
                out.push(JarVm { jar, side });
            }
            Ok::<_, hermes_local_servers::LocalServerError>((out, SourceIndex::load(&dir), disabled))
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.server.as_ref() != Some(&want) {
                    return;
                }
                s.loaded = true;
                match r {
                    Ok(Ok((jars, index, disabled))) => {
                        let listed: Vec<ContentJar> = jars.iter().map(|j| j.jar.clone()).collect();
                        s.missing = content::missing_dependencies(&listed);
                        s.jars = jars;
                        s.index = index;
                        if !disabled.is_empty() {
                            s.auto_disabled = disabled;
                        }
                    }
                    Ok(Err(e)) => toast_err(&e, cx),
                    Err(e) => tracing::warn!("content list task failed: {e}"),
                }
                cx.notify();
            });
        }));
    }

    /// Applies the staged changes (server stopped), then runs `then` (start again).
    fn apply_staged(&mut self, server: &LocalServerHandle, then: AfterApply, cx: &mut Context<Self>) {
        let staged = std::mem::take(&mut self.staged);
        if staged.is_empty() {
            if let Some(f) = then {
                f(cx);
            }
            return;
        }
        let dir = server.dir(cx);
        let folder = self.folder;
        let trash = server.trash(cx);
        let task = crate::rt::spawn_blocking(cx, move || {
            let mut index = SourceIndex::load(&dir);
            let errors = staged.apply(&dir, folder, &trash, &mut index);
            let _ = index.save(&dir);
            errors
        });
        let server = server.clone();
        self.tasks.push(cx.spawn(async move |this, cx| {
            let errors = task.await.unwrap_or_default();
            cx.update(|cx| {
                for e in &errors {
                    toast_err(e, cx);
                }
                server.changed(cx);
                if let Some(f) = then {
                    f(cx);
                }
            });
            let _ = this.update(cx, |s, cx| s.reload(&server, cx));
        }));
    }

    /// Runs a change now (stopped) or stages it (running).
    pub(super) fn change(&mut self, server: &LocalServerHandle, op: ContentOp, cx: &mut Context<Self>) {
        let running = server.is_running(cx) || server.mock(cx);
        match &op {
            ContentOp::SetEnabled { file, enabled } => {
                let cur =
                    self.jars.iter().find(|j| &j.jar.file_name == file).map(|j| j.jar.enabled).unwrap_or(!enabled);
                self.staged.set_enabled(file, cur, *enabled);
            }
            ContentOp::Remove { file } => self.staged.remove(file),
            ContentOp::Add { source, replaces, entry } => {
                self.staged.add(source.clone(), replaces.clone(), entry.clone())
            }
        }
        if !running {
            self.apply_staged(server, None, cx);
        }
        cx.notify();
    }

    /// Looks for newer versions of the jars installed from a platform.
    fn check_updates(&mut self, server: &LocalServerHandle, cx: &mut Context<Self>) {
        if server.mock(cx) || self.checking {
            return;
        }
        self.checking = true;
        let entries = self.index.entries.clone();
        let (kind, game, ty) = (self.kind, self.game.clone(), folder_type(self.folder));
        let src = content_sources(cx);
        let task = crate::rt::spawn(cx, async move {
            let mut found = HashMap::new();
            for e in entries {
                let versions = match e.source {
                    Source::Modrinth => src.modrinth_versions(&e.project_id, ty, kind, &game).await,
                    Source::Hangar => src.hangar_versions(&e.project_id, kind, &game).await,
                    Source::CurseForge => src.curseforge_versions(&e.project_id, ty, kind, &game).await,
                };
                if let Ok(v) = versions
                    && let Some(best) = ContentSources::pick(&v)
                    && best.version_id != e.version_id
                {
                    found.insert(e.file_name.clone(), best.clone());
                }
            }
            found
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let found = task.await.unwrap_or_default();
            let _ = this.update(cx, |s, cx| {
                s.checking = false;
                s.updates = found;
                cx.notify();
            });
        }));
    }
}

fn toast_err(e: &hermes_local_servers::LocalServerError, cx: &mut App) {
    let err = user_error(e);
    AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
}

/// The content sources with the app's HTTP client and the CurseForge key when configured.
pub fn content_sources(cx: &App) -> ContentSources {
    let s = crate::services::Services::get(cx);
    let src = ContentSources::new(s.http.clone());
    match hermes_platforms::curseforge::CurseForgeConfig::from_env().api_key {
        Some(key) => src.with_curseforge(sources::CURSEFORGE_API, key),
        None => src,
    }
}

fn mock_jars(folder: ContentFolder) -> (Vec<JarVm>, SourceIndex) {
    use hermes_instance::content::ModMetadata;
    use hermes_local_servers::content::PluginMeta;
    let mut index = SourceIndex::default();
    let mut entry = |file: &str, source: Source, version: &str, games: &[&str]| {
        index.entries.push(SourceEntry {
            file_name: file.into(),
            source,
            project_id: file.into(),
            version_id: version.into(),
            version_number: version.into(),
            title: file.into(),
            game_versions: games.iter().map(|g| (*g).to_owned()).collect(),
        })
    };
    if folder == ContentFolder::Plugins {
        let p = |file: &str, name: &str, version: &str, desc: &str, api: Option<&str>, enabled: bool, damaged: bool| {
            JarVm {
                jar: ContentJar {
                    file_name: if enabled { file.into() } else { format!("{file}.disabled") },
                    path: PathBuf::from(file),
                    enabled,
                    size: 2_600_000,
                    plugin: Some(PluginMeta {
                        name: name.into(),
                        version: Some(version.into()),
                        api_version: api.map(str::to_owned),
                        description: Some(desc.into()),
                        ..PluginMeta::default()
                    }),
                    mods: Vec::new(),
                    damaged,
                    mod_depends: Vec::new(),
                },
                side: None,
            }
        };
        entry("EssentialsX-2.21.0.jar", Source::Hangar, "2.21.0", &["1.21.4"]);
        entry("LuckPerms-5.4.141.jar", Source::Modrinth, "5.4.141", &["1.21.4"]);
        entry("worldedit-7.3.9.jar", Source::Modrinth, "7.3.9", &["1.21.4"]);
        entry("ChestShop-3.12.2.jar", Source::Hangar, "3.12.2", &["1.21", "1.21.1"]);
        entry("CoreProtect-22.4.jar", Source::Modrinth, "22.4", &["1.21.4"]);
        let jars = vec![
            p(
                "EssentialsX-2.21.0.jar",
                "EssentialsX",
                "2.21.0",
                "Comandos essenciais: /home, /spawn, kits, economia",
                Some("1.21"),
                true,
                false,
            ),
            p("LuckPerms-5.4.141.jar", "LuckPerms", "5.4.141", "Permissões e grupos", Some("1.13"), true, false),
            p("worldedit-7.3.9.jar", "WorldEdit", "7.3.9", "Edição de mundo em massa", Some("1.20"), true, false),
            p("ChestShop-3.12.2.jar", "ChestShop", "3.12.2", "Lojas com baús e placas", Some("1.21"), true, false),
            p(
                "Vault-1.7.3.jar",
                "Vault",
                "1.7.3",
                "Ponte de economia/permissões para outros plugins",
                None,
                true,
                false,
            ),
            p(
                "CoreProtect-22.4.jar",
                "CoreProtect",
                "22.4",
                "Registro de blocos e rollback de griefing",
                Some("1.21"),
                true,
                false,
            ),
            p("OldCombat-1.0.2.jar", "OldCombat", "1.0.2", "Combate estilo 1.8", Some("1.22"), true, false),
        ];
        (jars, index)
    } else {
        let m = |file: &str, name: &str, version: &str, desc: &str, side: ModSide, enabled: bool| JarVm {
            jar: ContentJar {
                file_name: if enabled { file.into() } else { format!("{file}.disabled") },
                path: PathBuf::from(file),
                enabled,
                size: 9_400_000,
                plugin: None,
                mods: vec![ModMetadata {
                    format: None,
                    id: name.to_lowercase(),
                    name: Some(name.into()),
                    version: Some(version.into()),
                    authors: Vec::new(),
                    description: Some(desc.into()),
                    icon: None,
                }],
                damaged: false,
                mod_depends: Vec::new(),
            },
            side: Some(side),
        };
        entry("create-6.0.4.jar", Source::Modrinth, "6.0.4", &["1.21.1"]);
        entry("sophisticatedbackpacks-3.23.4.jar", Source::CurseForge, "3.23.4", &["1.21.1"]);
        entry("ftbchunks-2101.1.4.jar", Source::CurseForge, "2101.1.4", &["1.21.1"]);
        entry("spark-1.10.109.jar", Source::Modrinth, "1.10.109", &["1.21.1"]);
        entry("sodium-0.6.5.jar", Source::Modrinth, "0.6.5", &["1.21.1"]);
        entry("jade-15.8.2.jar", Source::Modrinth, "15.8.2", &["1.21.1"]);
        let jars = vec![
            m("create-6.0.4.jar", "Create", "6.0.4", "Máquinas, engrenagens e automação", ModSide::Both, true),
            m(
                "sophisticatedbackpacks-3.23.4.jar",
                "Sophisticated Backpacks",
                "3.23.4",
                "Mochilas com upgrades",
                ModSide::Both,
                true,
            ),
            m(
                "ftbchunks-2101.1.4.jar",
                "FTB Chunks",
                "2101.1.4",
                "Mapa e proteção de chunks por time",
                ModSide::Both,
                true,
            ),
            m(
                "spark-1.10.109.jar",
                "Spark",
                "1.10.109",
                "Perfilador de desempenho do servidor",
                ModSide::ServerOnly,
                true,
            ),
            m("sodium-0.6.5.jar", "Sodium", "0.6.5", "Otimização de renderização", ModSide::ClientOnly, false),
            m("jade-15.8.2.jar", "Jade", "15.8.2", "Mostra informações do bloco olhado", ModSide::Both, true),
        ];
        (jars, index)
    }
}

fn mock_updates(folder: ContentFolder) -> HashMap<String, ContentVersion> {
    let v = |file: &str, number: &str, source: Source| {
        (
            file.to_owned(),
            ContentVersion {
                source,
                project_id: file.into(),
                version_id: number.into(),
                name: number.into(),
                version_number: number.into(),
                stable: true,
                game_versions: Vec::new(),
                loaders: Vec::new(),
                file_name: format!("{file}-{number}.jar"),
                url: String::new(),
                size: None,
                sha512: None,
                sha256: None,
                sha1: None,
                required: Vec::new(),
                manual_download: false,
                dependencies: Vec::new(),
                project_title: None,
                project_slug: None,
            },
        )
    };
    match folder {
        ContentFolder::Plugins => [
            v("EssentialsX-2.21.0.jar", "2.21.1", Source::Hangar),
            v("worldedit-7.3.9.jar", "7.3.10", Source::Modrinth),
        ]
        .into_iter()
        .collect(),
        ContentFolder::Mods => {
            [v("sophisticatedbackpacks-3.23.4.jar", "3.23.6", Source::CurseForge)].into_iter().collect()
        }
    }
}

pub fn state(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> Entity<PluginsState> {
    app.screen::<PluginsState>(cx, |cx| cx.new(|cx| PluginsState::new(window, cx)))
}

// ---------------------------------------------------------------------------
// Search (plugins, mods, data packs)

/// Where the search installs.
#[derive(Clone)]
pub enum Target {
    Folder(Entity<PluginsState>),
    /// Data packs into the worlds of the Worlds tab.
    Worlds {
        worlds: Entity<super::worlds::WorldsState>,
        folders: Vec<String>,
    },
}

pub struct SearchState {
    pub server: LocalServerHandle,
    pub ty: ContentType,
    pub target: Target,
    pub query: Entity<InputState>,
    pub modrinth: bool,
    pub hangar: bool,
    pub curseforge: bool,
    pub compat_only: bool,
    pub results: Option<Vec<ContentHit>>,
    pub error: Option<SharedString>,
    pub installing: BTreeSet<String>,
    pub installed: BTreeSet<String>,
    /// Data pack search shown as a modal over the Worlds tab.
    pub open: bool,
    debounce: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl SearchState {
    fn new(
        server: LocalServerHandle,
        ty: ContentType,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ph = t(
            cx,
            match ty {
                ContentType::Plugin => "local-search-plugins",
                ContentType::Mod => "local-search-mods",
                ContentType::Datapack => "local-search-datapacks",
            },
        );
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(ph));
        let subs = vec![cx.subscribe(&query, |s, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change | InputEvent::PressEnter { .. }) {
                s.schedule(cx);
            }
        })];
        let kind = server.kind(cx).unwrap_or(ServerKind::Paper);
        let has_cf = content_sources(cx).has_curseforge();
        let mut s = Self {
            server,
            ty,
            target,
            query,
            modrinth: true,
            hangar: ty == ContentType::Plugin && kind.hangar_platform().is_some(),
            curseforge: has_cf && ty != ContentType::Plugin,
            compat_only: true,
            results: None,
            error: None,
            installing: BTreeSet::new(),
            installed: BTreeSet::new(),
            open: true,
            debounce: None,
            _subs: subs,
        };
        if s.server.mock(cx) {
            let fallback = if ty == ContentType::Datapack { "biomes" } else { "economia" };
            let q = std::env::var("HERMES_MOCK_LOCAL_SEARCH").unwrap_or_else(|_| fallback.into());
            s.query.update(cx, |i, cx| i.set_value(q, window, cx));
            s.results = Some(mock_hits(ty));
            s.installed.insert("vault".into());
        } else {
            s.schedule(cx);
        }
        s
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        if self.server.mock(cx) {
            return;
        }
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let _ = this.update(cx, |s, cx| s.run(cx));
        }));
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        let text = self.query.read(cx).value().trim().to_owned();
        let kind = self.server.kind(cx).unwrap_or(ServerKind::Paper);
        let game = if self.compat_only { self.server.game_version(cx) } else { String::new() };
        let (ty, m, h, c) = (self.ty, self.modrinth, self.hangar, self.curseforge);
        let src = content_sources(cx);
        self.error = None;
        let task = crate::rt::spawn(cx, async move {
            let (a, b, d) = futures::join!(
                async { if m { src.search_modrinth(&text, ty, kind, &game, 0, 30).await } else { Ok(Vec::new()) } },
                async {
                    if h && ty == ContentType::Plugin {
                        src.search_hangar(&text, kind, &game, 0, 25).await
                    } else {
                        Ok(Vec::new())
                    }
                },
                async {
                    if c && src.has_curseforge() {
                        src.search_curseforge(&text, ty, kind, &game, 0, 30).await
                    } else {
                        Ok(Vec::new())
                    }
                },
            );
            let mut errors = Vec::new();
            let mut lists = Vec::new();
            for r in [a, b, d] {
                match r {
                    Ok(v) => lists.push(v),
                    Err(e) => errors.push(e),
                }
            }
            (merge_hits(lists), errors)
        });
        self.debounce = Some(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                match r {
                    Ok((hits, errors)) => {
                        if hits.is_empty()
                            && let Some(e) = errors.first()
                        {
                            s.error = Some(
                                cx.global::<crate::i18n::I18n>().message(&hermes_core::Localize::message(e)).into(),
                            );
                        }
                        s.results = Some(hits);
                    }
                    Err(e) => tracing::warn!("content search task failed: {e}"),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn mock_hits(ty: ContentType) -> Vec<ContentHit> {
    let h = |source: Source, id: &str, title: &str, author: &str, desc: &str, downloads: u64| ContentHit {
        source,
        id: id.into(),
        slug: id.into(),
        title: title.into(),
        author: author.into(),
        description: desc.into(),
        icon_url: None,
        downloads,
        page_url: String::new(),
    };
    match ty {
        ContentType::Datapack => vec![
            h(Source::Modrinth, "terralith", "Terralith", "Stardust Labs", "Explore almost 100 new biomes", 4_200_000),
            h(Source::Modrinth, "incendium", "Incendium", "Stardust Labs", "Nether overhaul", 1_900_000),
            h(Source::Modrinth, "nullscape", "Nullscape", "Stardust Labs", "End overhaul", 1_100_000),
        ],
        _ => vec![
            h(
                Source::Modrinth,
                "economyshopgui",
                "EconomyShopGUI",
                "Gypopo",
                "Loja em menu com preços configuráveis; usa Vault.",
                1_200_000,
            ),
            h(
                Source::Hangar,
                "vault",
                "Vault",
                "MilkBowl",
                "Ponte de economia e permissões para outros plugins.",
                9_800_000,
            ),
            h(
                Source::Modrinth,
                "quickshop-hikari",
                "QuickShop-Hikari",
                "Ghost_chu",
                "Lojas em baús com hologramas e impostos.",
                640_000,
            ),
            h(
                Source::Hangar,
                "jobs-reborn",
                "Jobs Reborn",
                "Zrips",
                "Profissões que pagam por minerar, plantar, caçar…",
                2_300_000,
            ),
            h(
                Source::Modrinth,
                "bettereconomy",
                "BetterEconomy",
                "Hrin",
                "Economia leve com banco de dados MySQL/SQLite.",
                98_000,
            ),
        ],
    }
}

/// Install job of a search hit: versions → best → download (hash verified) → into the folder
/// (staged while running) or the worlds (data packs, kept in the library).
fn install(search: &Entity<SearchState>, hit: ContentHit, cx: &mut App) {
    let (server, ty, target) = {
        let s = search.read(cx);
        (s.server.clone(), s.ty, s.target.clone())
    };
    let key = format!("{:?}:{}", hit.source, hit.id);
    // Plugins/mods: resolve the dependencies first, confirm, then install the whole plan.
    if let Target::Folder(st) = &target {
        if !server.mock(cx) {
            search.update(cx, |s, cx| {
                s.installing.insert(key.clone());
                cx.notify();
            });
            let s3 = search.clone();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(120)).await;
                cx.update(|cx| {
                    s3.update(cx, |s, cx| {
                        s.installing.remove(&key);
                        cx.notify();
                    })
                });
            })
            .detach();
        }
        super::deps::start_install(st, &server, hit, cx);
        return;
    }
    if server.mock(cx) {
        search.update(cx, |s, cx| {
            s.installed.insert(hit.id.clone());
            cx.notify();
        });
        return;
    }
    search.update(cx, |s, cx| {
        s.installing.insert(key.clone());
        cx.notify();
    });
    let kind = server.kind(cx).unwrap_or(ServerKind::Paper);
    let game = server.game_version(cx);
    let dir = server.dir(cx);
    let staging = dir.join(hermes_local_servers::server::HERMES_DIR).join("downloads");
    let src = content_sources(cx);
    let downloader = crate::services::Services::get(cx).downloader.clone();
    let title = Message::new("local-content-job-install").arg("name", hit.title.clone());
    let search2 = search.clone();
    let key2 = key.clone();
    let hit2 = hit.clone();
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::UpdateContent, title).instance(server.id.to_string()),
            move |ctx| {
                let (src, downloader, staging, hit, game) =
                    (src.clone(), downloader.clone(), staging.clone(), hit2.clone(), game.clone());
                async move {
                    let versions = match hit.source {
                        Source::Modrinth => src.modrinth_versions(&hit.id, ty, kind, &game).await,
                        Source::Hangar => src.hangar_versions(&hit.slug, kind, &game).await,
                        Source::CurseForge => src.curseforge_versions(&hit.id, ty, kind, &game).await,
                    }
                    .map_err(|e| user_error(&e))?;
                    let v = ContentSources::pick(&versions).cloned().ok_or_else(|| {
                        user_error(&hermes_local_servers::LocalServerError::NotFound(hit.title.clone()))
                    })?;
                    if v.manual_download {
                        return Ok((v, None));
                    }
                    std::fs::create_dir_all(&staging).map_err(crate::services::errors::internal_error)?;
                    let path =
                        src.download(&downloader, &v, &staging, &ctx.cancel).await.map_err(|e| user_error(&e))?;
                    Ok((v, Some(path)))
                }
            },
            move |(v, path): (ContentVersion, Option<PathBuf>), cx| {
                search2.update(cx, |s, cx| {
                    s.installing.remove(&key2);
                    if path.is_some() {
                        s.installed.insert(hit.id.clone());
                    }
                    cx.notify();
                });
                let Some(path) = path else {
                    // The author disabled third-party downloads: open the file page.
                    cx.open_url(&v.url);
                    AppModels::get(cx).toasts.update(cx, |t, cx| {
                        t.push(
                            ToastKind::Info,
                            Message::new("local-content-manual").arg("name", hit.title.clone()),
                            None,
                            cx,
                        )
                    });
                    return;
                };
                let entry = SourceEntry {
                    file_name: v.file_name.clone(),
                    source: v.source,
                    project_id: match v.source {
                        Source::Hangar => hit.slug.clone(),
                        _ => hit.id.clone(),
                    },
                    version_id: v.version_id.clone(),
                    version_number: v.version_number.clone(),
                    title: hit.title.clone(),
                    game_versions: v.game_versions.clone(),
                };
                match &target {
                    Target::Folder(st) => {
                        let server = server.clone();
                        st.update(cx, |s, cx| {
                            s.change(&server, ContentOp::Add { source: path, replaces: None, entry: Some(entry) }, cx)
                        });
                    }
                    Target::Worlds { worlds, folders } => {
                        let lib_entry = hermes_instance::datapack_library::LibraryEntry {
                            file_name: v.file_name.clone(),
                            title: hit.title.clone(),
                            platform: match v.source {
                                Source::CurseForge => "curse-forge".into(),
                                _ => "modrinth".into(),
                            },
                            project_id: hit.id.clone(),
                            version_id: v.version_id.clone(),
                            sha1: v.sha1.clone().unwrap_or_default(),
                        };
                        let expected = v.hash().map(|h| (h, lib_entry));
                        super::worlds::install_zips(&server, worlds, vec![path], folders.clone(), expected, cx);
                    }
                }
            },
            cx,
        );
    });
    // Clear the spinner if the job fails (the job reports the error).
    let s3 = search.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(120)).await;
        cx.update(|cx| {
            s3.update(cx, |s, cx| {
                s.installing.remove(&key);
                cx.notify();
            })
        });
    })
    .detach();
}

/// "Search data packs" from the Worlds tab: a search modal installing into the selected world.
pub fn open_datapack_search(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    worlds: &Entity<super::worlds::WorldsState>,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) {
    let folders: Vec<String> = {
        let w = worlds.read(cx);
        if w.panel == super::worlds::Panel::Library && !w.lib_worlds.is_empty() {
            w.lib_worlds.iter().cloned().collect()
        } else {
            w.selected.iter().cloned().collect()
        }
    };
    let target = Target::Worlds { worlds: worlds.clone(), folders };
    let server = server.clone();
    let st = cx.new(|cx| SearchState::new(server, ContentType::Datapack, target, window, cx));
    let obs = cx.observe(&st, |_, _, cx| cx.notify());
    let ds = app.screen::<DatapackSearch>(cx, |cx| cx.new(|_| DatapackSearch { search: None, _sub: None }));
    ds.update(cx, |d, cx| {
        d.search = Some(st);
        d._sub = Some(obs);
        cx.notify();
    });
}

/// Holder of the data pack search modal (Worlds tab).
pub struct DatapackSearch {
    pub search: Option<Entity<SearchState>>,
    _sub: Option<Subscription>,
}

/// The data pack search modal, when open for `server`.
pub fn render_datapack_search(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    cx: &mut Context<HermesApp>,
) -> Option<AnyElement> {
    let ds = app.screen_existing::<DatapackSearch>(cx)?;
    let search = ds.read(cx).search.clone()?;
    if !search.read(cx).open || search.read(cx).server.id != server.id {
        return None;
    }
    let c = colors(cx);
    let body = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(20.))
                .py(px(14.))
                .border_b_1()
                .border_color(c.border)
                .child(
                    div()
                        .flex_1()
                        .text_size(px(17.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t(cx, "local-dp-search-title")),
                )
                .child(keycap("Esc", &c))
                .child({
                    let ds = ds.clone();
                    icon_btn("local-dp-search-close", IconName::X, t(cx, "local-close"), cx, move |_, _, cx| {
                        ds.update(cx, |d, cx| {
                            d.search = None;
                            cx.notify();
                        })
                    })
                }),
        )
        .child(div().flex().flex_1().min_h_0().px(px(20.)).py(px(14.)).child(search_view(&search, cx)));
    let ds2 = ds.clone();
    Some(
        div()
            .id("local-dp-search-modal")
            .absolute()
            .inset_0()
            .p(px(16.))
            .bg(c.overlay)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_click(move |_, _, cx| {
                ds2.update(cx, |d, cx| {
                    d.search = None;
                    cx.notify();
                })
            })
            .child(
                div()
                    .id("local-dp-search-dialog")
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .w(px(980.))
                    .h_full()
                    .rounded(px(14.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border_strong)
                    .overflow_hidden()
                    .child(body),
            )
            .into_any_element(),
    )
}

// ---------------------------------------------------------------------------
// Rendering

pub(super) fn source_label(s: Source) -> &'static str {
    match s {
        Source::Modrinth => "Modrinth",
        Source::Hangar => "Hangar",
        Source::CurseForge => "CurseForge",
    }
}

fn source_color(s: Source, c: &Palette) -> Hsla {
    match s {
        Source::Modrinth => c.success,
        Source::Hangar => c.accent,
        Source::CurseForge => c.warning,
    }
}

pub(super) fn source_cell(s: Option<Source>, cx: &App) -> AnyElement {
    let c = colors(cx);
    let (label, color): (SharedString, Hsla) = match s {
        Some(s) => (source_label(s).into(), source_color(s, &c)),
        None => (t(cx, "local-content-manual-source"), c.subtle),
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(c.muted)
        .child(crate::ui::server_hub::dot(color))
        .child(label)
        .into_any_element()
}

fn compat_cell(cp: &Compat, cx: &App) -> AnyElement {
    let c = colors(cx);
    let (glyph, color, text): (IconName, Hsla, SharedString) = match cp {
        Compat::Ok(l) => (IconName::CircleCheck, c.success, l.clone().into()),
        Compat::Other(v) => {
            (IconName::TriangleAlert, c.warning, ta(cx, "local-content-made-for", crate::args![("version", v.clone())]))
        }
        Compat::Broken(BrokenReason::NeedsNewer(v)) => {
            (IconName::CircleX, c.danger, ta(cx, "local-content-needs", crate::args![("version", v.clone())]))
        }
        Compat::Broken(BrokenReason::NotFolia) => (IconName::CircleX, c.danger, t(cx, "local-content-not-folia")),
        Compat::Broken(BrokenReason::ClientOnly) => (IconName::CircleX, c.danger, t(cx, "local-content-client-only")),
        Compat::Unknown => (IconName::CircleDashed, c.subtle, t(cx, "local-content-no-info")),
        Compat::Damaged => (IconName::CircleX, c.danger, t(cx, "local-content-damaged")),
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(color)
        .child(icon(glyph, 13., color))
        .child(text)
        .into_any_element()
}

fn side_cell(side: Option<ModSide>, cx: &App) -> AnyElement {
    let c = colors(cx);
    match side {
        Some(ModSide::ClientOnly) => {
            tag(t(cx, "local-content-side-client"), Some(IconName::Monitor), c.warning, c.warning_soft)
                .h(px(22.))
                .into_any_element()
        }
        Some(ModSide::ServerOnly) => div()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(22.))
            .px(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(c.border)
            .text_size(px(12.))
            .text_color(c.muted)
            .child(icon(IconName::Server, 12., c.muted))
            .child(t(cx, "local-content-side-server"))
            .into_any_element(),
        _ => div()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(22.))
            .px(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(c.border)
            .text_size(px(12.))
            .text_color(c.muted)
            .child(icon(IconName::Users, 12., c.muted))
            .child(t(cx, "local-content-side-both"))
            .into_any_element(),
    }
}

fn jar_tile(name: &str, cx: &App) -> AnyElement {
    let c = colors(cx);
    let palette = [c.accent, c.success, c.warning, c.danger];
    let i = name.bytes().fold(0usize, |a, b| a.wrapping_add(b as usize)) % palette.len();
    crate::ui::server_hub::tile(IconName::Puzzle, 30., c.accent_fg, palette[i]).into_any_element()
}

pub fn render(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let st = state(app, window, cx);
    st.update(cx, |s, cx| s.ensure(server, window, cx));
    if st.read(cx).view == View::Search && st.read(cx).search.is_none() {
        open_view(&st, View::Search, window, cx);
    }
    let view = st.read(cx).view;
    let c = colors(cx);
    let support = server
        .kind(cx)
        .map(|k| k.content())
        .unwrap_or(hermes_local_servers::ContentSupport { plugins: true, mods: false });
    let (folder, count) = {
        let s = st.read(cx);
        (s.folder, s.jars.len())
    };
    if st.read(cx).loaded {
        super::worlds::TabCounts::set(&server.id, super::LocalTab::Content, count, cx);
    }
    let is_plugins = folder == ContentFolder::Plugins;
    let st_v = st.clone();
    let view_switch = segmented(
        "local-content-view",
        vec![
            (ta(cx, "local-content-installed", crate::args![("count", count as i64)]), view == View::Installed, true),
            (
                t(cx, if is_plugins { "local-content-search-plugins" } else { "local-content-search-mods" }),
                view == View::Search,
                true,
            ),
        ],
        false,
        cx,
        move |_, i, window, cx| {
            let v = if i == 0 { View::Installed } else { View::Search };
            open_view(&st_v, v, window, cx)
        },
    );
    // Hybrids load both: switch folder.
    let folder_switch: Option<AnyElement> = (support.plugins && support.mods).then(|| {
        let st_f = st.clone();
        let srv = server.clone();
        segmented(
            "local-content-folder",
            vec![(t(cx, "local-tab-plugins"), is_plugins, true), (t(cx, "local-tab-mods"), !is_plugins, true)],
            false,
            cx,
            move |_, i, _, cx| {
                st_f.update(cx, |s, cx| {
                    s.folder = if i == 0 { ContentFolder::Plugins } else { ContentFolder::Mods };
                    s.staged = StagedOps::default();
                    s.updates.clear();
                    s.search = None;
                    s.view = View::Installed;
                    s.reload(&srv, cx);
                })
            },
        )
        .into_any_element()
    });
    let body = match view {
        View::Installed => installed(app, &st, server, window, cx),
        View::Search => match st.read(cx).search.clone() {
            Some(s) => search_view(&s, cx),
            None => div().into_any_element(),
        },
    };
    let dialog = super::deps::render_dialog(&st, server, cx);
    div()
        .id("local-content")
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(px(14.))
        .px(px(28.))
        .py(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .when_some(folder_switch, |d, f| d.child(f))
                .child(view_switch)
                .child(div().flex_1().child(if view == View::Installed {
                    installed_toolbar(&st, server, cx)
                } else {
                    div().into_any_element()
                })),
        )
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
        .when_some(dialog, |d, dlg| d.child(dlg))
        .text_color(c.text)
        .into_any_element()
}

fn open_view(st: &Entity<PluginsState>, v: View, window: &mut Window, cx: &mut App) {
    let needs_search = v == View::Search && st.read(cx).search.is_none();
    if needs_search {
        let Some(id) = st.read(cx).server.clone() else { return };
        let server = LocalServerHandle::new(id, cx);
        let ty = folder_type(st.read(cx).folder);
        let target = Target::Folder(st.clone());
        let search = cx.new(|cx| SearchState::new(server, ty, target, window, cx));
        st.update(cx, |s, cx| {
            s._subs.push(cx.observe(&search, |_, _, cx| cx.notify()));
            s.search = Some(search);
        });
    }
    st.update(cx, |s, cx| {
        s.view = v;
        cx.notify();
    });
}

fn installed_toolbar(st: &Entity<PluginsState>, server: &LocalServerHandle, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let (filter, folder, updates, checking, side_filter, side_open) = {
        let s = st.read(cx);
        (s.filter.clone(), s.folder, s.updates.len(), s.checking, s.side_filter, s.side_open)
    };
    let is_mods = folder == ContentFolder::Mods;
    let (st_add, srv_add) = (st.clone(), server.clone());
    let (st_up, srv_up) = (st.clone(), server.clone());
    let st_search = st.clone();
    let side_dd: Option<AnyElement> = is_mods.then(|| {
        let st_t = st.clone();
        let st_p = st.clone();
        let label = t(
            cx,
            match side_filter {
                SideFilter::All => "local-content-side-all",
                SideFilter::Both => "local-content-side-both",
                SideFilter::ServerOnly => "local-content-side-server",
                SideFilter::ClientOnly => "local-content-side-client",
            },
        );
        let items = vec![
            (t(cx, "local-content-side-all"), side_filter == SideFilter::All),
            (t(cx, "local-content-side-both"), side_filter == SideFilter::Both),
            (t(cx, "local-content-side-server"), side_filter == SideFilter::ServerOnly),
            (t(cx, "local-content-side-client"), side_filter == SideFilter::ClientOnly),
        ];
        div()
            .relative()
            .w(px(170.))
            .child(crate::ui::kit::dropdown_trigger(
                "local-content-side",
                None,
                label,
                side_open,
                cx,
                move |_, _, cx| {
                    st_t.update(cx, |s, cx| {
                        s.side_open = !s.side_open;
                        cx.notify();
                    })
                },
            ))
            .when(side_open, |d| {
                d.child(crate::ui::kit::float(crate::ui::kit::dropdown_menu(
                    "local-content-side",
                    items,
                    cx,
                    move |_, i, _, cx| {
                        st_p.update(cx, |s, cx| {
                            s.side_filter =
                                [SideFilter::All, SideFilter::Both, SideFilter::ServerOnly, SideFilter::ClientOnly]
                                    [i.min(3)];
                            s.side_open = false;
                            cx.notify();
                        })
                    },
                )))
            })
            .into_any_element()
    });
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .w(px(220.))
                .child(Input::new(&filter).prefix(icon(IconName::Search, 14., c.muted)).suffix(keycap("Ctrl F", &c))),
        )
        .when_some(side_dd, |d, s| d.child(s))
        .child(div().flex_1())
        .child(btn(
            "local-content-add-jar",
            ButtonKind::Ghost,
            Some(IconName::FilePlus),
            t(cx, "local-content-add-jar"),
            cx,
            move |_, _, cx| pick_jars(&srv_add, &st_add, cx),
        ))
        .when(!is_mods || updates > 0, |d| {
            d.child(if checking {
                btn_disabled(
                    "local-content-updates-busy",
                    Some(IconName::LoaderCircle),
                    t(cx, "local-content-checking"),
                    cx,
                )
                .into_any_element()
            } else if updates > 0 {
                btn(
                    "local-content-update-all",
                    ButtonKind::Secondary,
                    Some(IconName::CircleArrowUp),
                    ta(cx, "local-content-update-n", crate::args![("count", updates as i64)]),
                    cx,
                    move |_, _, cx| update_all(&srv_up, &st_up, cx),
                )
                .into_any_element()
            } else {
                btn(
                    "local-content-check",
                    ButtonKind::Secondary,
                    Some(IconName::RefreshCw),
                    t(cx, "local-content-check"),
                    cx,
                    move |_, _, cx| st_up.update(cx, |s, cx| s.check_updates(&srv_up, cx)),
                )
                .into_any_element()
            })
        })
        .child(btn(
            "local-content-search",
            ButtonKind::Primary,
            Some(IconName::Search),
            t(cx, if is_mods { "local-content-search-mods" } else { "local-content-search-plugins" }),
            cx,
            move |_, window, cx| open_view(&st_search, View::Search, window, cx),
        ))
        .into_any_element()
}

fn pick_jars(server: &LocalServerHandle, st: &Entity<PluginsState>, cx: &mut App) {
    let title = t(cx, "local-content-add-dialog").to_string();
    let (server, st) = (server.clone(), st.clone());
    cx.spawn(async move |cx| {
        let Some(files) =
            rfd::AsyncFileDialog::new().set_title(title).add_filter("Java (.jar)", &["jar"]).pick_files().await
        else {
            return;
        };
        let paths: Vec<PathBuf> = files.iter().map(|f| f.path().to_path_buf()).collect();
        cx.update(|cx| {
            if server.mock(cx) {
                return;
            }
            // Copy into the staging folder first so a later delete of the original is harmless.
            let staging = server.dir(cx).join(hermes_local_servers::server::HERMES_DIR).join("downloads");
            for p in paths {
                let Some(name) = p.file_name().map(|n| n.to_owned()) else { continue };
                let dest = staging.join(&name);
                if std::fs::create_dir_all(&staging).is_ok() && std::fs::copy(&p, &dest).is_ok() {
                    st.update(cx, |s, cx| {
                        s.change(&server, ContentOp::Add { source: dest, replaces: None, entry: None }, cx)
                    });
                }
            }
        });
    })
    .detach();
}

/// Downloads the newer versions (staged as Add + replace).
fn update_all(server: &LocalServerHandle, st: &Entity<PluginsState>, cx: &mut App) {
    let updates: Vec<(String, ContentVersion)> =
        st.read(cx).updates.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (file, v) in updates {
        update_one(server, st, file, v, cx);
    }
}

fn update_one(server: &LocalServerHandle, st: &Entity<PluginsState>, file: String, v: ContentVersion, cx: &mut App) {
    if server.mock(cx) {
        st.update(cx, |s, cx| {
            s.updates.remove(&file);
            cx.notify();
        });
        return;
    }
    let staging = server.dir(cx).join(hermes_local_servers::server::HERMES_DIR).join("downloads");
    let src = content_sources(cx);
    let downloader = crate::services::Services::get(cx).downloader.clone();
    let entry = st.read(cx).index.get(&file).cloned();
    let title = Message::new("local-content-job-update").arg("name", base_name(&file).to_owned());
    let (server2, st2) = (server.clone(), st.clone());
    let current = st
        .read(cx)
        .jars
        .iter()
        .find(|j| base_name(&j.jar.file_name) == base_name(&file))
        .map(|j| j.jar.file_name.clone())
        .unwrap_or(file.clone());
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::UpdateContent, title).instance(server.id.to_string()),
            move |ctx| {
                let (src, downloader, staging, v) = (src.clone(), downloader.clone(), staging.clone(), v.clone());
                async move {
                    std::fs::create_dir_all(&staging).map_err(crate::services::errors::internal_error)?;
                    let p = src.download(&downloader, &v, &staging, &ctx.cancel).await.map_err(|e| user_error(&e))?;
                    Ok((v, p))
                }
            },
            move |(v, path): (ContentVersion, PathBuf), cx| {
                let entry = entry.clone().map(|e| SourceEntry {
                    version_id: v.version_id.clone(),
                    version_number: v.version_number.clone(),
                    game_versions: v.game_versions.clone(),
                    ..e
                });
                let current = current.clone();
                let server = server2.clone();
                st2.update(cx, |s, cx| {
                    s.updates.retain(|k, _| base_name(k) != base_name(&current));
                    s.change(&server, ContentOp::Add { source: path, replaces: Some(current), entry }, cx);
                });
            },
            cx,
        );
    });
}

fn installed(
    app: &mut HermesApp,
    st: &Entity<PluginsState>,
    server: &LocalServerHandle,
    _window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let _ = app;
    let c = colors(cx);
    let s = st.read(cx);
    let (kind, game, folder) = (s.kind, s.game.clone(), s.folder);
    let query = s.filter.read(cx).value().to_string();
    let jars: Vec<JarVm> = s
        .jars
        .iter()
        .filter(|j| matches_filter(&j.jar, &query))
        .filter(|j| match s.side_filter {
            SideFilter::All => true,
            SideFilter::Both => j.side.is_none_or(|x| x == ModSide::Both),
            SideFilter::ServerOnly => j.side == Some(ModSide::ServerOnly),
            SideFilter::ClientOnly => j.side == Some(ModSide::ClientOnly),
        })
        .cloned()
        .collect();
    let staged = s.staged.clone();
    let index = s.index.clone();
    let updates = s.updates.clone();
    let auto_disabled = s.auto_disabled.clone();
    let total_size: u64 = s.jars.iter().map(|j| j.jar.size).sum();
    let all = s.jars.len();
    let loaded = s.loaded;
    let is_mods = folder == ContentFolder::Mods;
    let running = server.is_running(cx) || server.mock(cx);

    let mut out: Vec<AnyElement> = Vec::new();
    out.extend(super::deps::missing_banner(st, server, cx));
    if !staged.is_empty() {
        let (srv, st2) = (server.clone(), st.clone());
        let names = staged.names();
        out.push(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(14.))
                .py(px(12.))
                .rounded(px(10.))
                .bg(c.warning_soft)
                .border_1()
                .border_color(c.warning.opacity(0.5))
                .child(icon(IconName::RotateCcw, 16., c.warning))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
                            cx,
                            "local-content-restart-title",
                            crate::args![("count", staged.len() as i64)],
                        )))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(ta(
                            cx,
                            "local-content-restart-body",
                            crate::args![("names", names.join(", ")), ("kind", kind.display_name())],
                        ))),
                )
                .when(running, |d| {
                    d.child(btn(
                        "local-content-restart",
                        ButtonKind::Secondary,
                        Some(IconName::RotateCcw),
                        t(cx, "local-props-restart-now"),
                        cx,
                        move |_, _, cx| restart_and_apply(&srv, &st2, cx),
                    ))
                })
                .into_any_element(),
        );
    }
    // Header row.
    let mut header = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(36.))
        .px(px(16.))
        .border_b_1()
        .border_color(c.border)
        .child(div().w(px(16.)).child(check_box(false, &c)))
        .child(
            div()
                .flex_1()
                .child(col_head(t(cx, if is_mods { "local-content-col-mod" } else { "local-content-col-plugin" }), &c)),
        )
        .child(div().w(px(110.)).child(col_head(t(cx, "local-content-col-source"), &c)));
    if is_mods {
        header = header.child(div().w(px(160.)).child(col_head(t(cx, "local-content-col-side"), &c)));
    }
    header = header
        .child(div().w(px(160.)).child(col_head(t(cx, "local-content-col-compat"), &c)))
        .child(div().w(px(56.)).child(col_head(t(cx, "local-content-col-enabled"), &c)))
        .child(div().w(px(196.)));
    let mut rows: Vec<AnyElement> = vec![header.into_any_element()];
    for (i, j) in jars.iter().enumerate() {
        rows.push(jar_row(st, server, j, i, &staged, &index, &updates, kind, &game, is_mods, cx));
    }
    if loaded && jars.is_empty() {
        rows.push(
            div()
                .p(px(20.))
                .text_color(c.muted)
                .child(t(cx, if all == 0 { "local-content-empty" } else { "local-props-no-match" }))
                .into_any_element(),
        );
    }
    out.push(
        div()
            .id("local-content-table")
            .flex()
            .flex_col()
            .min_h_0()
            .rounded(px(12.))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .overflow_y_scroll()
            .children(rows)
            .into_any_element(),
    );
    if is_mods && !auto_disabled.is_empty() {
        let names = auto_disabled.join(", ");
        let (srv, st2) = (server.clone(), st.clone());
        let to_remove: Vec<String> =
            jars.iter().filter(|j| j.side == Some(ModSide::ClientOnly)).map(|j| j.jar.file_name.clone()).collect();
        out.push(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(14.))
                .py(px(12.))
                .rounded(px(10.))
                .bg(c.warning_soft)
                .border_1()
                .border_color(c.warning.opacity(0.5))
                .child(icon(IconName::TriangleAlert, 16., c.warning))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
                            cx,
                            "local-content-client-title",
                            crate::args![("names", names), ("count", auto_disabled.len() as i64)],
                        )))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "local-content-client-body"))),
                )
                .child(btn(
                    "local-content-client-remove",
                    ButtonKind::Ghost,
                    None,
                    t(cx, "local-content-remove"),
                    cx,
                    move |_, _, cx| {
                        st2.update(cx, |s, cx| {
                            for f in &to_remove {
                                s.change(&srv, ContentOp::Remove { file: f.clone() }, cx);
                            }
                            s.auto_disabled.clear();
                        })
                    },
                ))
                .into_any_element(),
        );
    }
    let dir_label = format!("{}\\", folder.dir_name());
    out.push(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(c.subtle)
            .child(icon(IconName::Folder, 13., c.subtle))
            .child(SharedString::from(format!("{dir_label} · {all} .jar · {}", format_bytes(total_size, cx))))
            .child(div().flex_1())
            .child(t(cx, "local-content-footer"))
            .into_any_element(),
    );
    div().flex().flex_col().flex_1().min_h_0().gap(px(12.)).children(out).into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn jar_row(
    st: &Entity<PluginsState>,
    server: &LocalServerHandle,
    j: &JarVm,
    i: usize,
    staged: &StagedOps,
    index: &SourceIndex,
    updates: &HashMap<String, ContentVersion>,
    kind: ServerKind,
    game: &str,
    is_mods: bool,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let jar = &j.jar;
    let entry = index.get(&jar.file_name);
    let cp = compat(jar, j.side, entry, kind, game);
    let removed = staged.is_removed(&jar.file_name);
    let enabled = staged.effective_enabled(&jar.file_name, jar.enabled);
    let name = jar.display_name();
    let version = jar
        .plugin
        .as_ref()
        .and_then(|p| p.version.clone())
        .or_else(|| jar.mods.first().and_then(|m| m.version.clone()))
        .unwrap_or_default();
    let desc = jar
        .plugin
        .as_ref()
        .and_then(|p| p.description.clone())
        .or_else(|| jar.mods.first().and_then(|m| m.description.clone()))
        .unwrap_or_default();
    let broken =
        matches!(cp, Compat::Broken(_) | Compat::Damaged) && !matches!(cp, Compat::Broken(BrokenReason::ClientOnly));
    let update = updates.get(&jar.file_name).or_else(|| updates.get(base_name(&jar.file_name)));
    let (st_t, srv_t, file_t, cur) = (st.clone(), server.clone(), jar.file_name.clone(), jar.enabled);
    let (st_r, srv_r, file_r) = (st.clone(), server.clone(), jar.file_name.clone());
    let (st_u, srv_u, file_u, upd_u) = (st.clone(), server.clone(), jar.file_name.clone(), update.cloned());
    let mut row = div()
        .id(("local-jar", i))
        .flex()
        .items_center()
        .gap(px(12.))
        .min_h(px(56.))
        .px(px(16.))
        .py(px(8.))
        .border_b_1()
        .border_color(c.border)
        .when(broken || matches!(cp, Compat::Broken(BrokenReason::ClientOnly)), |d| d.bg(c.surface2))
        .when(removed, |d| d.opacity(0.5))
        .child(div().w(px(16.)).child(check_box(false, &c)))
        .child(
            div().flex().items_center().gap(px(10.)).flex_1().min_w_0().child(jar_tile(&name, cx)).child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(SharedString::from(name.clone())),
                            )
                            .child(div().text_size(px(12.)).text_color(c.subtle).child(SharedString::from(version)))
                            .when(!enabled && !removed, |d| {
                                d.child(
                                    tag(
                                        t(cx, "local-content-disabled"),
                                        Some(IconName::CirclePause),
                                        c.muted,
                                        c.surface2,
                                    )
                                    .h(px(20.)),
                                )
                            })
                            .when(removed, |d| {
                                d.child(
                                    tag(
                                        t(cx, "local-content-removing"),
                                        Some(IconName::Trash),
                                        c.danger,
                                        c.danger_soft,
                                    )
                                    .h(px(20.)),
                                )
                            })
                            .when(broken && enabled, |d| {
                                d.child(
                                    tag(
                                        t(cx, "local-content-failed"),
                                        Some(IconName::CircleX),
                                        c.danger,
                                        c.danger_soft,
                                    )
                                    .h(px(20.)),
                                )
                            }),
                    )
                    .child(div().truncate().text_size(px(12.)).text_color(c.muted).child(SharedString::from(desc))),
            ),
        )
        .child(div().w(px(110.)).child(source_cell(entry.map(|e| e.source), cx)));
    if is_mods {
        row = row.child(div().w(px(160.)).child(side_cell(j.side, cx)));
    }
    row.child(div().w(px(160.)).child(compat_cell(&cp, cx)))
        .child(div().w(px(56.)).child(
            toggle_switch(("local-jar-toggle", i)).checked(enabled).disabled(removed).on_click(move |v, _, cx| {
                let v = *v;
                let _ = cur;
                st_t.update(cx, |s, cx| {
                    s.change(&srv_t, ContentOp::SetEnabled { file: file_t.clone(), enabled: v }, cx)
                })
            }),
        ))
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(4.))
                .w(px(196.))
                .when_some(upd_u.filter(|_| !removed), |d, v| {
                    let label = if is_mods {
                        v.version_number.clone()
                    } else {
                        ta(cx, "local-content-update-to", crate::args![("version", v.version_number.clone())])
                            .to_string()
                    };
                    d.child(activatable(
                        div()
                            .id(("local-jar-update", i))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(28.))
                            .px(px(10.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c.success)
                            .bg(c.success_soft)
                            .text_color(c.success)
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .cursor_pointer()
                            .child(icon(IconName::CircleArrowUp, 13., c.success))
                            .child(SharedString::from(label)),
                        cx,
                        move |_, _, cx| update_one(&srv_u, &st_u, file_u.clone(), v.clone(), cx),
                    ))
                })
                .child(icon_btn(
                    ("local-jar-remove", i),
                    IconName::Trash,
                    t(cx, "local-content-remove"),
                    cx,
                    move |_, _, cx| {
                        st_r.update(cx, |s, cx| s.change(&srv_r, ContentOp::Remove { file: file_r.clone() }, cx))
                    },
                )),
        )
        .into_any_element()
}

fn restart_and_apply(server: &LocalServerHandle, st: &Entity<PluginsState>, cx: &mut App) {
    if server.mock(cx) {
        st.update(cx, |s, cx| {
            s.staged = StagedOps::default();
            cx.notify();
        });
        return;
    }
    let id = server.id.clone();
    server.model.update(cx, |m, cx| m.stop(&id, cx));
    let (server, st) = (server.clone(), st.clone());
    cx.spawn(async move |cx| {
        for _ in 0..600 {
            if !cx.update(|cx| server.is_running(cx)) {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(250)).await;
        }
        cx.update(|cx| {
            if server.is_running(cx) {
                return;
            }
            let s2 = server.clone();
            st.update(cx, |s, cx| {
                s.was_running = false;
                s.apply_staged(
                    &s2.clone(),
                    Some(Box::new(move |cx: &mut App| {
                        let id = s2.id.clone();
                        s2.model.update(cx, |m, cx| m.start(&id, cx));
                    })),
                    cx,
                )
            });
        });
    })
    .detach();
}

fn search_view(search: &Entity<SearchState>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let s = search.read(cx);
    let server = s.server.clone();
    let kind = server.kind(cx).unwrap_or(ServerKind::Paper);
    let game = server.game_version(cx);
    let ty = s.ty;
    let query = s.query.clone();
    let (m, h, cf, compat_only) = (s.modrinth, s.hangar, s.curseforge, s.compat_only);
    let has_cf = content_sources(cx).has_curseforge();
    let results = s.results.clone();
    let error = s.error.clone();
    let installing = s.installing.clone();
    let mut installed = s.installed.clone();
    // Projects already installed from a platform (`content-sources.json`).
    if let Target::Folder(p) = &s.target {
        installed.extend(p.read(cx).index.entries.iter().map(|e| e.project_id.clone()));
    }
    let hangar_ok = ty == ContentType::Plugin && kind.hangar_platform().is_some();
    let target_label = match ty {
        ContentType::Datapack => format!("{kind} {game}"),
        _ => format!("{} {game}", kind.display_name()),
    };
    let src_row = |id: &'static str,
                   label: &str,
                   on: bool,
                   enabled: bool,
                   trailing: Option<SharedString>,
                   f: fn(&mut SearchState, bool),
                   cx: &mut Context<HermesApp>| {
        let search = search.clone();
        let el = div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(30.))
            .cursor_pointer()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .child(check_box(on && enabled, &c))
            .child(
                div()
                    .flex_1()
                    .text_color(if enabled { c.text } else { c.subtle })
                    .child(SharedString::from(label.to_owned())),
            )
            .when_some(trailing, |d, t| d.child(div().text_size(px(11.)).text_color(c.subtle).child(t)));
        if enabled {
            activatable(el, cx, move |_, _, cx| {
                search.update(cx, |s, cx| {
                    f(s, !on);
                    s.run(cx);
                })
            })
            .into_any_element()
        } else {
            el.into_any_element()
        }
    };
    let search_c = search.clone();
    let side = div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(220.))
        .gap(px(4.))
        .child(crate::ui::widgets::section_label(t(cx, "local-search-sources"), &c))
        .child(src_row("local-src-modrinth", "Modrinth", m, true, None, |s, v| s.modrinth = v, cx))
        .when(hangar_ok, |d| d.child(src_row("local-src-hangar", "Hangar", h, true, None, |s, v| s.hangar = v, cx)))
        .child(src_row(
            "local-src-curseforge",
            if ty == ContentType::Plugin { "CurseForge (Bukkit)" } else { "CurseForge" },
            cf,
            has_cf,
            (!has_cf).then(|| t(cx, "local-search-configure")),
            |s, v| s.curseforge = v,
            cx,
        ))
        .child(div().h(px(10.)))
        .child(crate::ui::widgets::section_label(t(cx, "local-search-compat"), &c))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(toggle_switch("local-search-compat").checked(compat_only).on_click(move |v, _, cx| {
                    let v = *v;
                    search_c.update(cx, |s, cx| {
                        s.compat_only = v;
                        s.run(cx);
                    })
                }))
                .child(div().font_weight(FontWeight::MEDIUM).child(ta(
                    cx,
                    "local-search-only",
                    crate::args![("target", target_label.clone())],
                ))),
        )
        .child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-search-compat-hint")));
    let mut cards: Vec<AnyElement> = Vec::new();
    match &results {
        None => cards.push(
            div()
                .flex()
                .justify_center()
                .py(px(30.))
                .child(crate::ui::widgets::spinner(20., c.muted))
                .into_any_element(),
        ),
        Some(list) if list.is_empty() => cards.push(
            div()
                .p(px(20.))
                .text_color(c.muted)
                .child(error.clone().unwrap_or_else(|| t(cx, "local-search-empty")))
                .into_any_element(),
        ),
        Some(list) => {
            for (i, hit) in list.iter().enumerate() {
                cards.push(hit_card(
                    search,
                    hit,
                    i,
                    i + 1 == list.len(),
                    &installing,
                    &installed,
                    compat_only,
                    &target_label,
                    cx,
                ));
            }
        }
    }
    let count = results.as_ref().map(|r| r.len()).unwrap_or(0);
    let sources: Vec<&str> = [(m, "Modrinth"), (h && hangar_ok, "Hangar"), (cf && has_cf, "CurseForge")]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| n)
        .collect();
    let q = query.read(cx).value().to_string();
    let dest = match ty {
        ContentType::Plugin => "plugins\\",
        ContentType::Mod => "mods\\",
        ContentType::Datapack => "datapacks\\",
    };
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .gap(px(24.))
        .child(side)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .gap(px(10.))
                .child(Input::new(&query).prefix(icon(IconName::Search, 15., c.muted)).suffix(keycap("Ctrl F", &c)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
                            cx,
                            "local-search-count",
                            crate::args![("count", count as i64)],
                        )))
                        .child(div().flex_1().truncate().text_size(px(12.)).text_color(c.subtle).child(ta(
                            cx,
                            "local-search-for",
                            crate::args![("query", q), ("sources", sources.join(" + "))],
                        )))
                        .child(div().text_size(px(11.)).text_color(c.subtle).child(ta(
                            cx,
                            "local-search-dest",
                            crate::args![("dest", dest)],
                        ))),
                )
                .child(
                    div()
                        .id("local-search-results")
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .rounded(px(12.))
                        .bg(c.surface)
                        .border_1()
                        .border_color(c.border)
                        .overflow_y_scroll()
                        .children(cards),
                ),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn hit_card(
    search: &Entity<SearchState>,
    hit: &ContentHit,
    i: usize,
    last: bool,
    installing: &BTreeSet<String>,
    installed: &BTreeSet<String>,
    compat_only: bool,
    target_label: &str,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let key = format!("{:?}:{}", hit.source, hit.id);
    let busy = installing.contains(&key);
    let done = installed.contains(&hit.id) || installed.contains(&hit.slug);
    let icon_el: AnyElement = match hit.icon_url.as_deref().and_then(|u| crate::ui::remote_image::remote_image(u, cx)) {
        Some(image) => div()
            .flex_none()
            .size(px(44.))
            .rounded(px(10.))
            .overflow_hidden()
            .child(img(image).size(px(44.)))
            .into_any_element(),
        None => {
            let palette = [c.accent, c.success, c.warning, c.danger];
            let n = hit.title.bytes().fold(0usize, |a, b| a.wrapping_add(b as usize)) % palette.len();
            crate::ui::server_hub::tile(IconName::Puzzle, 44., c.accent_fg, palette[n]).into_any_element()
        }
    };
    let (search2, hit2) = (search.clone(), hit.clone());
    let action: AnyElement = if done {
        btn_disabled(("local-hit-installed", i), Some(IconName::Check), t(cx, "local-search-installed"), cx)
            .into_any_element()
    } else if busy {
        btn_disabled(("local-hit-busy", i), Some(IconName::LoaderCircle), t(cx, "local-search-installing"), cx)
            .into_any_element()
    } else if !compat_only {
        btn(
            ("local-hit-install-any", i),
            ButtonKind::Secondary,
            Some(IconName::Download),
            t(cx, "local-search-install-anyway"),
            cx,
            move |_, _, cx| install(&search2, hit2.clone(), cx),
        )
        .into_any_element()
    } else {
        btn(
            ("local-hit-install", i),
            ButtonKind::Primary,
            Some(IconName::Download),
            t(cx, "local-search-install"),
            cx,
            move |_, _, cx| install(&search2, hit2.clone(), cx),
        )
        .into_any_element()
    };
    div()
        .flex()
        .items_center()
        .gap(px(14.))
        .px(px(16.))
        .py(px(12.))
        .when(!last, |d| d.border_b_1().border_color(c.border))
        .child(icon_el)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(hit.title.clone())))
                        .when(!hit.author.is_empty(), |d| {
                            d.child(div().text_size(px(12.)).text_color(c.subtle).child(ta(
                                cx,
                                "local-search-by",
                                crate::args![("author", hit.author.clone())],
                            )))
                        })
                        .child(source_cell(Some(hit.source), cx)),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(SharedString::from(hit.description.clone())),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .text_size(px(11.))
                        .text_color(c.subtle)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(icon(IconName::Download, 11., c.subtle))
                                .child(format_count(hit.downloads, cx)),
                        )
                        .when(compat_only, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_color(c.success)
                                    .child(icon(IconName::CircleCheck, 11., c.success))
                                    .child(SharedString::from(target_label.to_owned())),
                            )
                        }),
                ),
        )
        .child(action)
        .into_any_element()
}

/// Shared tile colour of jars (kept stable per name).
pub fn tile_color(name: &str, c: &Palette) -> Hsla {
    let palette = [c.accent, c.success, c.warning, c.danger];
    palette[name.bytes().fold(0usize, |a, b| a.wrapping_add(b as usize)) % palette.len()]
}

/// Size of a jar list (footer).
pub fn total_size(jars: &[JarVm]) -> u64 {
    jars.iter().map(|j| j.jar.size).sum()
}

/// Staged changes by file (tests, banners).
pub fn staged_map(s: &StagedOps) -> BTreeMap<String, bool> {
    s.ops
        .iter()
        .filter_map(|o| match o {
            ContentOp::SetEnabled { file, enabled } => Some((file.clone(), *enabled)),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use hermes_local_servers::content::PluginMeta;

    use super::*;

    fn plugin(api: Option<&str>, folia: bool) -> ContentJar {
        ContentJar {
            file_name: "p.jar".into(),
            path: PathBuf::from("p.jar"),
            enabled: true,
            size: 1,
            plugin: Some(PluginMeta {
                name: "P".into(),
                api_version: api.map(str::to_owned),
                folia_supported: folia,
                ..PluginMeta::default()
            }),
            mods: Vec::new(),
            damaged: false,
            mod_depends: Vec::new(),
        }
    }

    fn entry(file: &str, games: &[&str]) -> SourceEntry {
        SourceEntry {
            file_name: file.into(),
            source: Source::Modrinth,
            project_id: "id".into(),
            version_id: "v1".into(),
            version_number: "1.0".into(),
            title: "T".into(),
            game_versions: games.iter().map(|g| (*g).to_owned()).collect(),
        }
    }

    #[test]
    fn compatibility_rules() {
        let k = ServerKind::Paper;
        assert_eq!(compat(&plugin(Some("1.21"), false), None, None, k, "1.21.4"), Compat::Ok("1.21.4".into()));
        assert_eq!(
            compat(&plugin(Some("'1.22'"), false), None, None, k, "1.21.4"),
            Compat::Broken(BrokenReason::NeedsNewer("1.22".into()))
        );
        assert_eq!(compat(&plugin(None, false), None, None, k, "1.21.4"), Compat::Unknown);
        assert_eq!(
            compat(&plugin(Some("1.20"), false), None, None, ServerKind::Folia, "1.21.4"),
            Compat::Broken(BrokenReason::NotFolia)
        );
        assert_eq!(
            compat(&plugin(Some("1.20"), true), None, None, ServerKind::Folia, "1.21.4"),
            Compat::Ok("1.21.4".into())
        );
        let e = entry("p.jar", &["1.21", "1.21.1"]);
        assert_eq!(compat(&plugin(Some("1.21"), false), None, Some(&e), k, "1.21.4"), Compat::Other("1.21.1".into()));
        let mut m = plugin(None, false);
        m.plugin = None;
        assert_eq!(
            compat(&m, Some(ModSide::ClientOnly), None, ServerKind::NeoForge, "1.21.1"),
            Compat::Broken(BrokenReason::ClientOnly)
        );
        assert_eq!(
            compat(&m, Some(ModSide::Both), Some(&entry("p.jar", &["1.21.1"])), ServerKind::NeoForge, "1.21.1"),
            Compat::Ok("NeoForge 1.21.1".into())
        );
        m.damaged = true;
        assert_eq!(compat(&m, None, None, ServerKind::NeoForge, "1.21.1"), Compat::Damaged);
    }

    #[test]
    fn staged_changes() {
        let mut s = StagedOps::default();
        s.set_enabled("a.jar", true, false);
        assert!(!s.effective_enabled("a.jar", true));
        s.set_enabled("a.jar", true, true);
        assert!(s.is_empty(), "toggling back cancels");
        s.set_enabled("b.jar", true, false);
        s.remove("b.jar");
        assert_eq!(s.len(), 1, "removing drops the toggle");
        s.remove("b.jar");
        assert_eq!(s.len(), 1);
        assert!(s.is_removed("b.jar"));
        s.add(PathBuf::from("x/new.jar"), Some("c.jar".into()), None);
        assert!(s.is_removed("c.jar"), "an update replaces the old jar");
        assert_eq!(s.names(), vec!["b.jar".to_owned(), "new.jar".to_owned()]);
        assert!(staged_map(&s).is_empty());
    }

    fn jar_file(path: &Path, yml: &str) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        z.start_file("plugin.yml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(yml.as_bytes()).unwrap();
        z.finish().unwrap();
    }

    #[test]
    fn applying_staged_changes_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let server = tmp.path().join("srv");
        let plugins = server.join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        jar_file(&plugins.join("a.jar"), "name: A\n");
        jar_file(&plugins.join("old.jar"), "name: Old\n");
        let staging = tmp.path().join("dl");
        std::fs::create_dir_all(&staging).unwrap();
        jar_file(&staging.join("new.jar"), "name: New\n");
        let trash = hermes_instance::Trash::new(tmp.path().join("trash"));
        let mut index = SourceIndex::default();
        index.upsert(entry("old.jar", &[]));
        let mut s = StagedOps::default();
        s.set_enabled("a.jar", true, false);
        s.add(staging.join("new.jar"), Some("old.jar".into()), Some(entry("ignored", &["1.21.4"])));
        let errors = s.apply(&server, ContentFolder::Plugins, &trash, &mut index);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(plugins.join("a.jar.disabled").is_file());
        assert!(!plugins.join("old.jar").exists());
        assert!(plugins.join("new.jar").is_file());
        assert!(!staging.join("new.jar").exists(), "the staged download is consumed");
        assert_eq!(index.entries.len(), 1);
        assert_eq!(index.entries[0].file_name, "new.jar");
        index.save(&server).unwrap();
        assert_eq!(SourceIndex::load(&server), index);
        assert_eq!(index.get("new.jar.disabled").map(|e| e.file_name.as_str()), Some("new.jar"));
        // A failing op is reported, the others still apply.
        let mut s = StagedOps::default();
        s.remove("missing.jar");
        s.set_enabled("a.jar.disabled", false, true);
        let errors = s.apply(&server, ContentFolder::Plugins, &trash, &mut index);
        assert_eq!(errors.len(), 1);
        assert!(plugins.join("a.jar").is_file());
    }

    #[test]
    fn filters_and_merging() {
        let mut j = plugin(Some("1.21"), false);
        j.plugin.as_mut().unwrap().description = Some("Economy shops".into());
        assert!(matches_filter(&j, "shop"));
        assert!(matches_filter(&j, ""));
        assert!(!matches_filter(&j, "zzz"));
        let hit = |src: Source, title: &str, d: u64| ContentHit {
            source: src,
            id: title.into(),
            slug: title.into(),
            title: title.into(),
            author: "a".into(),
            description: String::new(),
            icon_url: None,
            downloads: d,
            page_url: String::new(),
        };
        let merged = merge_hits(vec![
            vec![hit(Source::Modrinth, "Vault", 5), hit(Source::Modrinth, "B", 50)],
            vec![hit(Source::Hangar, "vault", 9)],
        ]);
        assert_eq!(merged.iter().map(|h| h.title.as_str()).collect::<Vec<_>>(), vec!["B", "Vault"]);
        assert_eq!(base_name("x.jar.disabled"), "x.jar");
        assert_eq!(folder_type(ContentFolder::Mods), ContentType::Mod);
    }
}
