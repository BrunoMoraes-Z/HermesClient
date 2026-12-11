//! Worlds tab of a local server (frames 48–50, 61–64): the worlds of the server folder (size,
//! last played, backups, data packs) and the worlds created but not generated yet; make active
//! (stopped server, or stop → switch → start), "Create world" (seed, type, feature packs, make
//! active now or later), import a zip or a folder (menu or drop zone), backups (backup now while
//! running with `save-off`/`save-all flush`, restore as a new world), rename, export a zip, open
//! the folder, delete with an optional backup first.
//!
//! The data packs of the selected world (1.13+, frame 64 otherwise): toggles apply to
//! `level.dat` while the server is stopped; while it runs they are staged and "Apply now" sends
//! `/datapack enable|disable` (after `/reload` for packs copied while running, which arrive
//! disabled). Packs come from disk, from the shared library (`<data>/datapacks/`, frame 63) or
//! from a search (Modrinth, shared with the Plugins tab).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, ExternalPaths, FontWeight, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, div, point, px,
};
use hermes_core::jobs::JobKind;
use hermes_core::{InstanceId, Message};
use hermes_instance::datapack_library::LibraryPack;
use hermes_instance::worlds::{BackupInfo, DataPack, GameMode, WorldInfo};
use hermes_local_servers::schema;
use hermes_local_servers::worlds::{self as lw, PendingWorld, ServerWorld};

use super::LocalServerHandle;
use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::services::server_hub::local::RunState;
use crate::services::{AppModels, JobRequest, ToastKind, user_error};
use crate::theme::colors;
use crate::ui::kit::pill;
use crate::ui::kit::{activatable, check_box, format_bytes, radio_card};
use crate::ui::menu::MenuEntry;
use crate::ui::server_hub::{btn, btn_disabled, icon_btn};
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, icon, icon_button, keycap, tag};

// ---------------------------------------------------------------------------
// View model (pure, unit tested)

/// Whether an action can run now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Avail {
    Yes,
    /// Needs a stopped server (the UI offers to stop, or explains).
    NeedsStop,
    No,
}

/// What can be done with a world row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldActions {
    pub set_active: Avail,
    pub backup: Avail,
    pub restore: Avail,
    pub rename: Avail,
    pub export: Avail,
    pub open_folder: Avail,
    pub delete: Avail,
}

/// Actions of a world: `active` is `level-name`, `pending` = created but not generated yet.
pub fn world_actions(running: bool, active: bool, pending: bool) -> WorldActions {
    let stop = |a: Avail| if running && a == Avail::Yes { Avail::NeedsStop } else { a };
    let generated = if pending { Avail::No } else { Avail::Yes };
    WorldActions {
        set_active: if active { Avail::No } else { stop(Avail::Yes) },
        // A live backup sends save-off / save-all flush first.
        backup: generated,
        restore: stop(Avail::Yes),
        rename: stop(generated),
        export: generated,
        open_folder: generated,
        // The active world is never deleted from here (the server would make a new one).
        delete: if active {
            Avail::No
        } else if pending {
            Avail::Yes
        } else {
            stop(Avail::Yes)
        },
    }
}

/// Data pack changes staged while the server runs (file → wanted state).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DpPending {
    pub changes: BTreeMap<String, bool>,
    /// Packs copied while the server ran: the server must `/reload` to see them.
    pub new_files: BTreeSet<String>,
}

impl DpPending {
    /// Records the wanted state; going back to what the server has drops the change.
    pub fn toggle(&mut self, file: &str, server_state: bool, want: bool) {
        if want == server_state && !self.new_files.contains(file) {
            self.changes.remove(file);
        } else {
            self.changes.insert(file.to_owned(), want);
        }
    }

    /// A pack copied while running (arrives disabled; enabled on apply).
    pub fn added(&mut self, file: &str) {
        self.new_files.insert(file.to_owned());
        self.changes.insert(file.to_owned(), true);
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// State shown for a pack.
    pub fn effective(&self, file: &str, server_state: bool) -> bool {
        self.changes.get(file).copied().unwrap_or(server_state)
    }

    /// Console commands of "Apply now": `reload` first when new packs must be discovered, then
    /// one `datapack enable|disable` per change (each of those reloads the data).
    pub fn commands(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.changes.keys().any(|f| self.new_files.contains(f)) {
            v.push("reload".to_owned());
        }
        v.extend(self.changes.iter().map(|(f, on)| lw::datapack_command(f, *on)));
        v
    }

    pub fn clear(&mut self) {
        self.changes.clear();
        self.new_files.clear();
    }
}

/// Folder name proposed for a world name (`Survival 2027` → `survival-2027`), unique among
/// `taken` (case-insensitive).
pub fn folder_from_name(name: &str, taken: &[String]) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        let ch = fold_accent(ch).to_ascii_lowercase();
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut base: String = out.trim_matches('-').chars().take(48).collect();
    if base.is_empty() || lw::check_world_folder(&base).is_err() {
        base = format!("world-{base}").trim_end_matches('-').to_owned();
    }
    let free = |n: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if free(&base) {
        return base;
    }
    (2..).map(|i| format!("{base}-{i}")).find(|n| free(n)).unwrap_or(base)
}

fn fold_accent(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'Á' | 'À' | 'Â' | 'Ã' | 'Ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
        'ç' | 'Ç' => 'c',
        'ñ' | 'Ñ' => 'n',
        other => other,
    }
}

/// World types offered by "Create world": `(level-type value, Fluent id suffix, icon)`.
pub fn level_types(game: &str) -> Vec<(&'static str, &'static str, IconName)> {
    let modern = schema::lookup("level-type", game).is_none_or(|d| d.default.starts_with("minecraft:"));
    if modern {
        vec![
            ("minecraft:normal", "normal", IconName::Mountain),
            ("minecraft:flat", "flat", IconName::Square),
            ("minecraft:amplified", "amplified", IconName::MountainSnow),
            ("minecraft:large_biomes", "large-biomes", IconName::Map),
        ]
    } else {
        vec![
            ("default", "normal", IconName::Mountain),
            ("flat", "flat", IconName::Square),
            ("amplified", "amplified", IconName::MountainSnow),
            ("largeBiomes", "large-biomes", IconName::Map),
        ]
    }
}

/// Experimental feature packs can be chosen at creation (1.19.3+).
pub fn feature_packs_supported(game: &str) -> bool {
    schema::lookup("initial-enabled-packs", game).is_some()
}

/// A random seed (what the game would pick).
pub fn random_seed() -> String {
    let n = uuid::Uuid::new_v4().as_u128() as i64;
    n.to_string()
}

/// Renames a world folder and its dimension folders (server stopped). Updates `level-name`
/// when it is the active world.
pub fn rename_world(server_dir: &Path, from: &str, to: &str) -> hermes_local_servers::Result<()> {
    lw::check_world_folder(from)?;
    lw::check_world_folder(to)?;
    let src = server_dir.join(from);
    let dst = server_dir.join(to);
    if dst.exists() {
        return Err(hermes_local_servers::LocalServerError::AlreadyExists(to.to_owned()));
    }
    let io = |p: &Path| {
        let p = p.to_path_buf();
        move |e: std::io::Error| hermes_local_servers::LocalServerError::Io { path: p, source: e }
    };
    std::fs::rename(&src, &dst).map_err(io(&dst))?;
    for s in ["_nether", "_the_end"] {
        let d = server_dir.join(format!("{from}{s}"));
        if d.is_dir() {
            let nd = server_dir.join(format!("{to}{s}"));
            std::fs::rename(&d, &nd).map_err(io(&nd))?;
        }
    }
    if lw::active_level(server_dir)? == from {
        let path = server_dir.join("server.properties");
        let mut p = hermes_local_servers::Properties::load(&path)?;
        p.set("level-name", to);
        p.save(&path)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Screen state

/// A row of the list.
#[derive(Clone, Debug)]
pub struct WorldRow {
    pub world: ServerWorld,
    /// Created in Hermes, generated on activation.
    pub pending: Option<PendingWorld>,
    pub backups: usize,
    pub datapacks: usize,
    pub imported: bool,
}

impl WorldRow {
    pub fn folder(&self) -> &str {
        &self.world.folder
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    DataPacks,
    Backups,
    Library,
}

/// Modal of the tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Modal {
    Create,
    Delete {
        folder: String,
        backup_first: bool,
    },
    Rename {
        folder: String,
    },
    /// Make active while running: stop, switch, start.
    SwitchRunning {
        folder: String,
    },
}

pub struct CreateForm {
    pub name: Entity<InputState>,
    pub folder: Entity<InputState>,
    pub seed: Entity<InputState>,
    /// The folder was typed by hand (stop following the name).
    pub folder_edited: bool,
    pub level_type: usize,
    pub structures: bool,
    pub activate: bool,
    pub feature_packs: BTreeSet<String>,
}

pub struct WorldsState {
    pub server: Option<InstanceId>,
    pub game: String,
    seen_rev: u64,
    pub rows: Vec<WorldRow>,
    pub loaded: bool,
    pub selected: Option<String>,
    pub datapacks: Option<Vec<DataPack>>,
    pub backups: Vec<BackupInfo>,
    pub pending: DpPending,
    pub panel: Panel,
    pub library: Option<Vec<LibraryPack>>,
    pub lib_packs: BTreeSet<String>,
    pub lib_worlds: BTreeSet<String>,
    pub lib_filter: Entity<InputState>,
    pub modal: Option<Modal>,
    pub create: Option<CreateForm>,
    pub rename: Entity<InputState>,
    pub busy: bool,
    mock_create_done: bool,
    subs: Vec<Subscription>,
    tasks: Vec<Task<()>>,
}

const MAX_ICON_BYTES: u64 = 512 * 1024;

impl WorldsState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ph = t(cx, "local-worlds-library-filter");
        let lib_filter = cx.new(|cx| InputState::new(window, cx).placeholder(ph));
        let rename = cx.new(|cx| InputState::new(window, cx));
        let subs = vec![cx.subscribe(&lib_filter, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })];
        Self {
            server: None,
            game: String::new(),
            seen_rev: 0,
            rows: Vec::new(),
            loaded: false,
            selected: None,
            datapacks: None,
            backups: Vec::new(),
            pending: DpPending::default(),
            panel: Panel::DataPacks,
            library: None,
            lib_packs: BTreeSet::new(),
            lib_worlds: BTreeSet::new(),
            lib_filter,
            modal: None,
            create: None,
            rename,
            busy: false,
            mock_create_done: false,
            subs,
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
        self.game = server.game_version(cx);
        self.seen_rev = rev;
        self.selected = None;
        self.datapacks = None;
        self.pending.clear();
        self.panel = Panel::DataPacks;
        self.modal = None;
        self.create = None;
        self.library = None;
        self.reload(server, cx);
        match std::env::var("HERMES_MOCK_LOCAL_WORLDS").as_deref() {
            Ok("backups") => self.panel = Panel::Backups,
            Ok("library") => self.open_library(server, cx),
            Ok("delete") => self.modal = Some(Modal::Delete { folder: "mapa-parkour".into(), backup_first: true }),
            _ => {}
        }
    }

    pub fn reload(&mut self, server: &LocalServerHandle, cx: &mut Context<Self>) {
        self.game = server.game_version(cx);
        if server.mock(cx) {
            self.rows = mock_rows();
            self.loaded = true;
            if self.selected.is_none() {
                self.selected = self.rows.first().map(|r| r.world.folder.clone());
            }
            self.load_selected(server, cx);
            cx.notify();
            return;
        }
        let dir = server.dir(cx);
        let want = server.id.clone();
        let task = crate::rt::spawn_blocking(cx, move || load_rows(&dir));
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.server.as_ref() != Some(&want) {
                    return;
                }
                s.loaded = true;
                match r {
                    Ok(Ok(rows)) => {
                        s.rows = rows;
                        if s.selected.as_ref().is_none_or(|f| !s.rows.iter().any(|r| &r.world.folder == f)) {
                            s.selected = s.rows.first().map(|r| r.world.folder.clone());
                        }
                    }
                    Ok(Err(e)) => toast_err(&e, cx),
                    Err(e) => tracing::warn!("worlds task failed: {e}"),
                }
                cx.notify();
            });
            let _ = this.update(cx, |s, cx| {
                if let Some(server) = s.handle(cx) {
                    s.load_selected(&server, cx);
                }
            });
        }));
    }

    fn handle(&self, cx: &mut App) -> Option<LocalServerHandle> {
        self.server.clone().map(|id| LocalServerHandle::new(id, cx))
    }

    fn selected_row(&self) -> Option<&WorldRow> {
        let f = self.selected.as_ref()?;
        self.rows.iter().find(|r| &r.world.folder == f)
    }

    fn select(&mut self, folder: String, server: &LocalServerHandle, cx: &mut Context<Self>) {
        if self.selected.as_ref() == Some(&folder) {
            return;
        }
        self.selected = Some(folder);
        self.pending.clear();
        if self.panel == Panel::Library {
            self.panel = Panel::DataPacks;
        }
        self.load_selected(server, cx);
        cx.notify();
    }

    /// Data packs and backups of the selected world.
    fn load_selected(&mut self, server: &LocalServerHandle, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            self.datapacks = None;
            self.backups.clear();
            return;
        };
        if server.mock(cx) {
            self.datapacks = Some(if row.world.folder == "world" { mock_datapacks() } else { Vec::new() });
            self.backups = if row.world.folder == "world" { mock_backups() } else { Vec::new() };
            if row.world.folder == "world" && std::env::var("HERMES_MOCK_LOCAL_WORLDS").is_ok() {
                self.pending.toggle("incendium.zip", true, false);
                self.pending.added("vanilla-tweaks-crafting.zip");
            }
            return;
        }
        if row.pending.is_some() {
            self.datapacks = Some(Vec::new());
            self.backups.clear();
            return;
        }
        let dir = server.dir(cx);
        let folder = row.world.folder.clone();
        let supported = lw::supports_datapacks(&self.game, None);
        let task = crate::rt::spawn_blocking(cx, move || {
            let packs = if supported { lw::list_datapacks(&dir, &folder).unwrap_or_default() } else { Vec::new() };
            let backups = lw::list_backups(&dir, Some(&folder));
            (folder, packs, backups)
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            if let Ok((folder, packs, backups)) = task.await {
                let _ = this.update(cx, |s, cx| {
                    if s.selected.as_ref() == Some(&folder) {
                        s.datapacks = Some(packs);
                        s.backups = backups;
                        cx.notify();
                    }
                });
            }
        }));
    }

    pub fn open_library(&mut self, server: &LocalServerHandle, cx: &mut Context<Self>) {
        self.panel = Panel::Library;
        self.lib_packs.clear();
        self.lib_worlds = self.selected.iter().cloned().collect();
        if server.mock(cx) {
            self.library = Some(mock_library());
            self.lib_packs = ["Nullscape_1.21.x_v1.2.6.zip", "BlazeandCave's Advancements Pack 1.19.zip"]
                .iter()
                .map(|s| (*s).to_owned())
                .collect();
            cx.notify();
            return;
        }
        let lib = lw::shared_library_dir(&crate::services::Services::get(cx).dirs);
        let task = crate::rt::spawn_blocking(cx, move || lw::list_datapack_library(&lib));
        self.tasks.push(cx.spawn(async move |this, cx| {
            let list = task.await.unwrap_or_default();
            let _ = this.update(cx, |s, cx| {
                s.library = Some(list);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Runs blocking work on the server folder, then reloads (errors become toasts).
    fn run<T: Send + 'static>(
        &mut self,
        server: &LocalServerHandle,
        op: impl FnOnce() -> hermes_local_servers::Result<T> + Send + 'static,
        done: impl FnOnce(T, &mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if server.mock(cx) {
            return;
        }
        self.busy = true;
        let task = crate::rt::spawn_blocking(cx, op);
        let server = server.clone();
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match r {
                    Ok(Ok(v)) => done(v, s, cx),
                    Ok(Err(e)) => toast_err(&e, cx),
                    Err(e) => tracing::warn!("world operation failed: {e}"),
                }
                s.reload(&server, cx);
            });
            cx.update(|cx| server.changed(cx));
        }));
    }
}

/// Work to run once a backup is done (delete after backing up).
type AfterBackup = Option<Box<dyn Fn(&mut App)>>;

/// Switch of the "Create world" modal: what it changes in the form.
type ToggleFn = Box<dyn Fn(&mut WorldsState, bool)>;

fn toast_err(e: &hermes_local_servers::LocalServerError, cx: &mut App) {
    let err = user_error(e);
    AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
}

fn toast_ok(msg: Message, cx: &mut App) {
    AppModels::get(cx).toasts.update(cx, |t, cx| t.push(ToastKind::Success, msg, None, cx));
}

fn load_rows(dir: &Path) -> hermes_local_servers::Result<Vec<WorldRow>> {
    let worlds = lw::list_worlds(dir)?;
    let all_backups = lw::list_backups(dir, None);
    let mut rows: Vec<WorldRow> = worlds
        .into_iter()
        .map(|mut w| {
            if w.info
                .icon
                .as_ref()
                .is_some_and(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(u64::MAX) > MAX_ICON_BYTES)
            {
                w.info.icon = None;
            }
            let backups = all_backups.iter().filter(|b| b.world_folder == w.folder).count();
            let datapacks = lw::list_datapacks(dir, &w.folder).map(|v| v.len()).unwrap_or(0);
            WorldRow { backups, datapacks, imported: false, pending: None, world: w }
        })
        .collect();
    for p in lw::pending_worlds(dir) {
        rows.push(WorldRow {
            world: ServerWorld {
                folder: p.folder.clone(),
                info: placeholder_info(&p.folder),
                active: false,
                dimensions: Vec::new(),
                total_size_bytes: 0,
                last_modified: None,
            },
            pending: Some(p),
            backups: 0,
            datapacks: 0,
            imported: false,
        });
    }
    Ok(rows)
}

fn placeholder_info(folder: &str) -> WorldInfo {
    WorldInfo {
        folder: folder.to_owned(),
        path: PathBuf::from(folder),
        name: folder.to_owned(),
        game_mode: None,
        hardcore: false,
        last_played_ms: None,
        version: None,
        size_bytes: 0,
        icon: None,
        damaged: false,
    }
}

fn mock_rows() -> Vec<WorldRow> {
    let now = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;
    let w = |folder: &str, name: &str, active: bool, days: i64, size: u64, version: &str, dims: bool| ServerWorld {
        folder: folder.into(),
        info: WorldInfo {
            folder: folder.into(),
            path: PathBuf::from(folder),
            name: name.into(),
            game_mode: Some(if folder == "criativo-teste" { GameMode::Creative } else { GameMode::Survival }),
            hardcore: false,
            last_played_ms: (days >= 0).then_some(now - days * 86_400_000),
            version: Some(version.into()),
            size_bytes: size,
            icon: None,
            damaged: false,
        },
        active,
        dimensions: if dims { vec![format!("{folder}_nether"), format!("{folder}_the_end")] } else { Vec::new() },
        total_size_bytes: size,
        last_modified: Some(SystemTime::now()),
    };
    vec![
        WorldRow {
            world: w("world", "Mundo principal", true, 0, 1_288_490_188, "1.21.4", true),
            pending: None,
            backups: 4,
            datapacks: 4,
            imported: false,
        },
        WorldRow {
            world: w("criativo-teste", "Criativo de testes", false, 3, 325_058_560, "1.21.4", false),
            pending: None,
            backups: 1,
            datapacks: 1,
            imported: false,
        },
        WorldRow {
            world: w("mapa-parkour", "Parkour do Lucas", false, -1, 251_658_240, "1.20.1", false),
            pending: None,
            backups: 0,
            datapacks: 2,
            imported: true,
        },
    ]
}

fn mock_datapacks() -> Vec<DataPack> {
    let d = |name: &str, desc: &str, enabled: bool| DataPack {
        file_name: name.into(),
        id: format!("file/{name}"),
        is_zip: name.ends_with(".zip"),
        description: Some(desc.into()),
        enabled,
    };
    vec![
        d("Terralith_1.21_v2.5.4.zip", "Quase 100 biomas novos", true),
        d("incendium.zip", "Nether renovado", true),
        d("vanilla-tweaks-crafting.zip", "Receitas extras", false),
    ]
}

fn mock_backups() -> Vec<BackupInfo> {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let today4 = now - now.rem_euclid(86_400) + 4 * 3600;
    [
        (today4, 1_181_116_006),
        (today4 - 86_400, 1_181_116_006),
        (today4 - 2 * 86_400 + 3 * 3600, 1_073_741_824),
        (today4 - 3 * 86_400, 1_073_741_824),
    ]
    .into_iter()
    .map(|(at, size)| BackupInfo {
        path: PathBuf::from(format!("world-{at}.zip")),
        world_folder: "world".into(),
        created: Some(at),
        size_bytes: size,
    })
    .collect()
}

fn mock_library() -> Vec<LibraryPack> {
    let p = |file: &str, title: &str, size: u64| LibraryPack {
        file_name: file.into(),
        path: PathBuf::from(file),
        size,
        title: Some(title.into()),
    };
    vec![
        p("Nullscape_1.21.x_v1.2.6.zip", "Nullscape", 2_100_000),
        p("BlazeandCave's Advancements Pack 1.19.zip", "BlazeandCave's Advancements", 3_100_000),
        p("Terralith_1.21_v2.5.4.zip", "Terralith", 9_800_000),
        p("incendium.zip", "Incendium", 6_400_000),
        p("armor-statues.zip", "Armor Statues (Vanilla Tweaks)", 400_000),
    ]
}

pub fn state(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> Entity<WorldsState> {
    app.screen::<WorldsState>(cx, |cx| cx.new(|cx| WorldsState::new(window, cx)))
}

/// Badge counts of the tabs (worlds, plugins/mods), filled when a tab loads its list.
#[derive(Default)]
pub struct TabCounts(std::collections::HashMap<(InstanceId, super::LocalTab), usize>);

impl gpui_kit::Global for TabCounts {}

impl TabCounts {
    pub fn get(server: &LocalServerHandle, tab: super::LocalTab, cx: &App) -> Option<usize> {
        cx.try_global::<TabCounts>()?.0.get(&(server.id.clone(), tab)).copied()
    }

    pub fn set(id: &InstanceId, tab: super::LocalTab, n: usize, cx: &mut App) {
        if cx.try_global::<TabCounts>().and_then(|c| c.0.get(&(id.clone(), tab))) == Some(&n) {
            return;
        }
        cx.default_global::<TabCounts>().0.insert((id.clone(), tab), n);
    }
}

// ---------------------------------------------------------------------------
// Actions

fn set_active(server: &LocalServerHandle, st: &Entity<WorldsState>, folder: String, cx: &mut App) {
    if server.mock(cx) {
        st.update(cx, |s, cx| {
            for r in &mut s.rows {
                r.world.active = r.world.folder == folder;
            }
            cx.notify();
        });
        return;
    }
    let dir = server.dir(cx);
    let running = server.is_running(cx);
    let s2 = server.clone();
    st.update(cx, |s, cx| {
        s.run(
            &s2,
            move || lw::set_active(&dir, &folder, running),
            |_, _, cx| toast_ok(Message::new("local-worlds-activated"), cx),
            cx,
        )
    });
}

/// Stop → switch → start (frame 48 note: players are warned by the stop countdown).
fn switch_running(server: &LocalServerHandle, st: &Entity<WorldsState>, folder: String, cx: &mut App) {
    let id = server.id.clone();
    server.model.update(cx, |m, cx| m.stop(&id, cx));
    let server = server.clone();
    let st = st.clone();
    cx.spawn(async move |cx| {
        // Wait for the process to exit (the stop timeout kills it at worst).
        for _ in 0..600 {
            let alive = cx.update(|cx| server.is_running(cx));
            if !alive {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(250)).await;
        }
        cx.update(|cx| {
            if server.is_running(cx) {
                return;
            }
            let dir = server.dir(cx);
            let f = folder.clone();
            let s2 = server.clone();
            let s3 = server.clone();
            st.update(cx, |s, cx| {
                s.run(
                    &s3,
                    move || lw::set_active(&dir, &f, false),
                    move |_, _, cx| {
                        let id = s2.id.clone();
                        s2.model.update(cx, |m, cx| m.start(&id, cx));
                    },
                    cx,
                )
            });
        });
    })
    .detach();
}

fn backup_job(server: &LocalServerHandle, st: &Entity<WorldsState>, folder: String, then: AfterBackup, cx: &mut App) {
    if server.mock(cx) {
        return;
    }
    let dir = server.dir(cx);
    let running = server.is_running(cx);
    let (before, after) = lw::backup_commands();
    if running {
        for c in &before {
            server.send_command(c, cx);
        }
    }
    let title = Message::new("local-worlds-job-backup").arg("name", folder.clone());
    let s2 = server.clone();
    let st2 = st.clone();
    let after: Vec<String> = after.iter().map(|s| (*s).to_owned()).collect();
    let after2 = after.clone();
    let s3 = server.clone();
    let then = std::rc::Rc::new(then);
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::Refresh, title).instance(server.id.to_string()),
            move |ctx| {
                let (dir, folder) = (dir.clone(), folder.clone());
                async move {
                    // Give `save-all flush` a moment to finish writing.
                    if running {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                    let sink = ctx.sink();
                    let cancel = ctx.cancel.clone();
                    tokio::task::spawn_blocking(move || {
                        lw::backup_world(
                            &dir,
                            &folder,
                            hermes_instance::worlds::DEFAULT_BACKUPS_KEPT,
                            &|done, total| sink.bytes(done, Some(total)),
                            &|| !cancel.is_cancelled(),
                        )
                    })
                    .await
                    .map_err(crate::services::errors::internal_error)?
                    .map_err(|e| user_error(&e))
                }
            },
            move |_zips: Vec<PathBuf>, cx| {
                if running {
                    for c in &after {
                        s2.send_command(c, cx);
                    }
                }
                toast_ok(Message::new("local-worlds-backup-done"), cx);
                st2.update(cx, |s, cx| s.reload(&s2, cx));
                if let Some(f) = then.as_ref() {
                    f(cx);
                }
            },
            cx,
        );
    });
    // If the job fails, `save-on` must still be sent: the job manager reports the error; send it
    // after a delay as a safety net (sending it twice is harmless).
    if running {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_secs(600)).await;
            cx.update(|cx| {
                if s3.is_running(cx) {
                    for c in &after2 {
                        s3.send_command(c, cx);
                    }
                }
            });
        })
        .detach();
    }
}

fn export_job(server: &LocalServerHandle, folder: String, cx: &mut App) {
    if server.mock(cx) {
        return;
    }
    let dir = server.dir(cx);
    let title_dlg = t(cx, "local-worlds-export-dialog").to_string();
    let id = server.id.to_string();
    cx.spawn(async move |cx| {
        let Some(dest) = rfd::AsyncFileDialog::new().set_title(title_dlg).pick_folder().await else { return };
        let dest = dest.path().to_path_buf();
        cx.update(|cx| {
            let title = Message::new("local-worlds-job-export").arg("name", folder.clone());
            AppModels::get(cx).jobs.update(cx, |jobs, cx| {
                jobs.submit(
                    JobRequest::new(JobKind::Refresh, title).instance(id.clone()),
                    move |ctx| {
                        let (dir, folder, dest) = (dir.clone(), folder.clone(), dest.clone());
                        async move {
                            let sink = ctx.sink();
                            let cancel = ctx.cancel.clone();
                            tokio::task::spawn_blocking(move || {
                                lw::check_world_folder(&folder).map_err(|e| Box::new(user_error(&e)))?;
                                hermes_instance::worlds::backup_world(
                                    &dir.join(&folder),
                                    &dest,
                                    usize::MAX,
                                    &|done, total| sink.bytes(done, Some(total)),
                                    &|| !cancel.is_cancelled(),
                                )
                                .map_err(|e| Box::new(user_error(&e)))
                            })
                            .await
                            .map_err(crate::services::errors::internal_error)?
                            .map_err(|e| *e)
                        }
                    },
                    move |zip: PathBuf, cx| {
                        let name = zip.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        toast_ok(Message::new("local-worlds-export-done").arg("file", name), cx);
                    },
                    cx,
                );
            });
        });
    })
    .detach();
}

fn import_paths(server: &LocalServerHandle, st: &Entity<WorldsState>, paths: Vec<PathBuf>, cx: &mut App) {
    if server.mock(cx) || paths.is_empty() {
        return;
    }
    if server.is_running(cx) {
        toast_err(&hermes_local_servers::LocalServerError::Running, cx);
        return;
    }
    let dir = server.dir(cx);
    let s2 = server.clone();
    st.update(cx, |s, cx| {
        s.run(
            &s2,
            move || {
                let mut out = Vec::new();
                for p in paths {
                    let folder =
                        if p.is_dir() { lw::import_folder(&dir, &p, false)? } else { lw::import_zip(&dir, &p, false)? };
                    out.push(folder);
                }
                Ok(out)
            },
            |folders: Vec<String>, s, cx| {
                if let Some(f) = folders.last() {
                    s.selected = Some(f.clone());
                    toast_ok(Message::new("local-worlds-imported").arg("name", f.clone()), cx);
                }
            },
            cx,
        )
    });
}

fn pick_import(server: &LocalServerHandle, st: &Entity<WorldsState>, folder: bool, cx: &mut App) {
    let title = t(cx, "local-worlds-import-dialog").to_string();
    let filter = t(cx, "local-worlds-zip-filter").to_string();
    let (server, st) = (server.clone(), st.clone());
    cx.spawn(async move |cx| {
        let dlg = rfd::AsyncFileDialog::new().set_title(title);
        let picked = if folder {
            dlg.pick_folder().await.map(|f| vec![f.path().to_path_buf()])
        } else {
            dlg.add_filter(filter, &["zip"])
                .pick_files()
                .await
                .map(|v| v.iter().map(|f| f.path().to_path_buf()).collect())
        };
        if let Some(paths) = picked {
            cx.update(|cx| import_paths(&server, &st, paths, cx));
        }
    })
    .detach();
}

fn restore(server: &LocalServerHandle, st: &Entity<WorldsState>, zip: PathBuf, cx: &mut App) {
    let dir = server.dir(cx);
    let running = server.is_running(cx);
    let s2 = server.clone();
    st.update(cx, |s, cx| {
        s.run(
            &s2,
            move || lw::restore_backup(&dir, &zip, running),
            |folder: String, s, cx| {
                toast_ok(Message::new("local-worlds-restored").arg("name", folder.clone()), cx);
                s.selected = Some(folder);
            },
            cx,
        )
    });
}

fn delete(server: &LocalServerHandle, st: &Entity<WorldsState>, folder: String, backup_first: bool, cx: &mut App) {
    let pending = st.read(cx).rows.iter().any(|r| r.world.folder == folder && r.pending.is_some());
    st.update(cx, |s, cx| {
        s.modal = None;
        cx.notify();
    });
    if server.mock(cx) {
        st.update(cx, |s, cx| {
            s.rows.retain(|r| r.world.folder != folder);
            cx.notify();
        });
        return;
    }
    let dir = server.dir(cx);
    let trash = server.trash(cx);
    let running = server.is_running(cx);
    if pending {
        let s2 = server.clone();
        st.update(cx, |s, cx| s.run(&s2, move || lw::discard_pending_world(&dir, &folder), |_, _, _| {}, cx));
        return;
    }
    let do_delete = {
        let (server, st, folder) = (server.clone(), st.clone(), folder.clone());
        move |cx: &mut App| {
            let (dir, trash, f2) = (dir.clone(), trash.clone(), folder.clone());
            let s2 = server.clone();
            st.update(cx, |s, cx| {
                s.run(
                    &s2,
                    move || lw::delete_world(&dir, &f2, &trash, running),
                    |_, s, cx| {
                        s.selected = None;
                        toast_ok(Message::new("local-worlds-deleted"), cx);
                    },
                    cx,
                )
            });
        }
    };
    if backup_first {
        backup_job(server, st, folder, Some(Box::new(do_delete)), cx);
    } else {
        do_delete(cx);
    }
}

fn create_world(server: &LocalServerHandle, st: &Entity<WorldsState>, cx: &mut App) {
    let game = st.read(cx).game.clone();
    let Some(form) = st.read(cx).create.as_ref().map(|f| {
        (
            f.folder.read(cx).value().trim().to_owned(),
            f.seed.read(cx).value().trim().to_owned(),
            f.level_type,
            f.structures,
            f.activate,
            f.feature_packs.iter().cloned().collect::<Vec<_>>(),
        )
    }) else {
        return;
    };
    let (folder, seed, ty, structures, activate, packs) = form;
    let types = level_types(&game);
    let pw = PendingWorld {
        folder: folder.clone(),
        seed,
        level_type: types.get(ty).map(|(v, _, _)| (*v).to_owned()),
        generate_structures: Some(structures),
        feature_packs: if feature_packs_supported(&game) { packs } else { Vec::new() },
    };
    st.update(cx, |s, cx| {
        s.modal = None;
        s.create = None;
        cx.notify();
    });
    if server.mock(cx) {
        st.update(cx, |s, cx| {
            s.rows.push(WorldRow {
                world: ServerWorld {
                    folder: folder.clone(),
                    info: placeholder_info(&folder),
                    active: false,
                    dimensions: Vec::new(),
                    total_size_bytes: 0,
                    last_modified: None,
                },
                pending: Some(pw),
                backups: 0,
                datapacks: 0,
                imported: false,
            });
            cx.notify();
        });
        return;
    }
    let dir = server.dir(cx);
    let running = server.is_running(cx);
    let s2 = server.clone();
    let st2 = st.clone();
    st.update(cx, |s, cx| {
        s.run(
            &s2.clone(),
            move || lw::create_world(&dir, pw),
            move |_, s, cx| {
                s.selected = Some(folder.clone());
                toast_ok(Message::new("local-worlds-created").arg("name", folder.clone()), cx);
                if activate {
                    let f = folder.clone();
                    let (s3, st3) = (s2.clone(), st2.clone());
                    cx.defer(move |cx| {
                        if running {
                            switch_running(&s3, &st3, f, cx);
                        } else {
                            set_active(&s3, &st3, f, cx);
                        }
                    });
                }
            },
            cx,
        )
    });
}

fn rename(server: &LocalServerHandle, st: &Entity<WorldsState>, from: String, to: String, cx: &mut App) {
    st.update(cx, |s, cx| {
        s.modal = None;
        cx.notify();
    });
    if server.mock(cx) || from == to {
        return;
    }
    let dir = server.dir(cx);
    let s2 = server.clone();
    st.update(cx, |s, cx| {
        s.run(&s2, move || rename_world(&dir, &from, &to).map(|_| to), |to: String, s, _| s.selected = Some(to), cx)
    });
}

/// Data pack toggle: `level.dat` when stopped, staged while running.
fn toggle_pack(
    server: &LocalServerHandle,
    st: &Entity<WorldsState>,
    file: String,
    server_state: bool,
    want: bool,
    cx: &mut App,
) {
    if server.is_running(cx) || server.mock(cx) {
        st.update(cx, |s, cx| {
            s.pending.toggle(&file, server_state, want);
            cx.notify();
        });
        return;
    }
    let Some(folder) = st.read(cx).selected.clone() else { return };
    let dir = server.dir(cx);
    let s2 = server.clone();
    st.update(cx, |s, cx| {
        s.run(&s2, move || lw::set_datapack_enabled(&dir, &folder, &file, want, false), |_, _, _| {}, cx)
    });
}

fn apply_pending(server: &LocalServerHandle, st: &Entity<WorldsState>, cx: &mut App) {
    let pending = st.read(cx).pending.clone();
    if pending.is_empty() {
        return;
    }
    if server.is_running(cx) {
        for c in pending.commands() {
            server.send_command(&c, cx);
        }
        st.update(cx, |s, cx| {
            // The server now has the wanted state (it writes level.dat on its next save).
            if let Some(list) = s.datapacks.as_mut() {
                for p in list.iter_mut() {
                    if let Some(on) = s.pending.changes.get(&p.file_name) {
                        p.enabled = *on;
                    }
                }
            }
            s.pending.clear();
            cx.notify();
        });
        toast_ok(Message::new("local-dp-applied"), cx);
        return;
    }
    if server.mock(cx) {
        st.update(cx, |s, cx| {
            s.pending.clear();
            cx.notify();
        });
        return;
    }
    // Stopped since the changes were staged: write them to level.dat.
    let Some(folder) = st.read(cx).selected.clone() else { return };
    let dir = server.dir(cx);
    let s2 = server.clone();
    st.update(cx, |s, cx| {
        s.pending.clear();
        s.run(
            &s2,
            move || {
                for (f, on) in &pending.changes {
                    lw::set_datapack_enabled(&dir, &folder, f, *on, false)?;
                }
                Ok(())
            },
            |_, _, _| {},
            cx,
        )
    });
}

fn remove_pack(server: &LocalServerHandle, st: &Entity<WorldsState>, file: String, cx: &mut App) {
    if server.mock(cx) {
        st.update(cx, |s, cx| {
            if let Some(l) = s.datapacks.as_mut() {
                l.retain(|p| p.file_name != file);
            }
            cx.notify();
        });
        return;
    }
    let Some(folder) = st.read(cx).selected.clone() else { return };
    let dir = server.dir(cx);
    let trash = server.trash(cx);
    let running = server.is_running(cx);
    let s2 = server.clone();
    st.update(cx, |s, cx| {
        s.run(&s2, move || lw::remove_datapack(&dir, &folder, &file, &trash, running), |_, _, _| {}, cx)
    });
}

/// Copies library packs into the ticked worlds (packs added while running are staged).
fn add_from_library(server: &LocalServerHandle, st: &Entity<WorldsState>, cx: &mut App) {
    let (files, worlds): (Vec<String>, Vec<String>) = {
        let s = st.read(cx);
        (s.lib_packs.iter().cloned().collect(), s.lib_worlds.iter().cloned().collect())
    };
    st.update(cx, |s, cx| {
        s.panel = Panel::DataPacks;
        cx.notify();
    });
    if files.is_empty() || worlds.is_empty() || server.mock(cx) {
        return;
    }
    let dir = server.dir(cx);
    let lib = lw::shared_library_dir(&crate::services::Services::get(cx).dirs);
    let running = server.is_running(cx);
    let s2 = server.clone();
    st.update(cx, |s, cx| {
        s.run(
            &s2,
            move || lw::add_library_packs_to_worlds(&dir, &lib, &files, &worlds, running),
            |r, s, cx| {
                if !r.apply_commands.is_empty() {
                    for f in &r.files {
                        s.pending.added(f);
                    }
                }
                toast_ok(Message::new("local-dp-added").arg("count", r.copies as i64), cx);
            },
            cx,
        )
    });
}

fn add_from_disk(server: &LocalServerHandle, st: &Entity<WorldsState>, cx: &mut App) {
    let Some(folder) = st.read(cx).selected.clone() else { return };
    let title = t(cx, "local-dp-disk-dialog").to_string();
    let filter = t(cx, "local-worlds-zip-filter").to_string();
    let (server, st) = (server.clone(), st.clone());
    cx.spawn(async move |cx| {
        let Some(files) = rfd::AsyncFileDialog::new().set_title(title).add_filter(filter, &["zip"]).pick_files().await
        else {
            return;
        };
        let paths: Vec<PathBuf> = files.iter().map(|f| f.path().to_path_buf()).collect();
        cx.update(|cx| install_zips(&server, &st, paths, vec![folder], None, cx));
    })
    .detach();
}

/// Installs data pack zips (checked, kept in the library) into `worlds`.
pub fn install_zips(
    server: &LocalServerHandle,
    st: &Entity<WorldsState>,
    zips: Vec<PathBuf>,
    worlds: Vec<String>,
    expected: Option<(hermes_net::Hash, hermes_instance::datapack_library::LibraryEntry)>,
    cx: &mut App,
) {
    if server.mock(cx) {
        return;
    }
    let dir = server.dir(cx);
    let lib = lw::shared_library_dir(&crate::services::Services::get(cx).dirs);
    let running = server.is_running(cx);
    let title = Message::new("local-dp-job-install").arg("count", zips.len() as i64);
    let (s2, st2) = (server.clone(), st.clone());
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::Refresh, title).instance(server.id.to_string()),
            move |_ctx| {
                let (dir, lib, zips, worlds, expected) =
                    (dir.clone(), lib.clone(), zips.clone(), worlds.clone(), expected.clone());
                async move {
                    let mut out = Vec::new();
                    for z in &zips {
                        let (hash, entry) = match &expected {
                            Some((h, e)) => (Some(h), Some(e.clone())),
                            None => (None, None),
                        };
                        let r = lw::install_datapack_zip(&dir, &lib, z, hash, entry, &worlds, running)
                            .await
                            .map_err(|e| user_error(&e))?;
                        out.push(r);
                    }
                    Ok(out)
                }
            },
            move |installs: Vec<lw::DatapackInstall>, cx| {
                st2.update(cx, |s, cx| {
                    for r in &installs {
                        if !r.apply_commands.is_empty() {
                            for f in &r.files {
                                s.pending.added(f);
                            }
                        }
                    }
                    s.reload(&s2, cx);
                });
                s2.changed(cx);
                toast_ok(
                    Message::new("local-dp-added").arg("count", installs.iter().map(|r| r.copies as i64).sum::<i64>()),
                    cx,
                );
            },
            cx,
        );
    });
}

// ---------------------------------------------------------------------------
// Rendering

fn last_played(ms: Option<i64>, cx: &App) -> SharedString {
    match ms {
        None => t(cx, "local-worlds-never-played"),
        Some(ms) => {
            let secs = time::OffsetDateTime::now_utc().unix_timestamp() - ms / 1000;
            if secs < 3600 {
                t(cx, "local-worlds-played-now")
            } else {
                ta(
                    cx,
                    "local-worlds-played-ago",
                    crate::args![("when", crate::ui::server_hub::ago(ms / 1000, cx).to_string())],
                )
            }
        }
    }
}

fn backup_when(b: &BackupInfo, cx: &App) -> SharedString {
    match b.created.and_then(|s| time::OffsetDateTime::from_unix_timestamp(s).ok()) {
        Some(at) => crate::ui::server_hub::when(
            &at.format(&time::format_description::well_known::Rfc3339).unwrap_or_default(),
            false,
            cx,
        ),
        None => SharedString::from(b.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
    }
}

fn world_tile(row: &WorldRow, size: f32, cx: &App) -> AnyElement {
    let c = colors(cx);
    let (glyph, bg) = if row.pending.is_some() {
        (IconName::Sprout, c.surface3)
    } else if row.world.active {
        (IconName::Mountain, c.success)
    } else if row.world.info.game_mode == Some(GameMode::Creative) {
        (IconName::Palette, c.warning)
    } else {
        (IconName::Footprints, c.accent)
    };
    if let Some(p) = row.world.info.icon.clone().filter(|p| p.is_file()) {
        return div()
            .flex_none()
            .w(px(size * 1.6))
            .h(px(size))
            .rounded(px(8.))
            .overflow_hidden()
            .child(gpui_kit::img(p).size_full())
            .into_any_element();
    }
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(size * 1.6))
        .h(px(size))
        .rounded(px(8.))
        .bg(bg)
        .child(icon(glyph, size * 0.42, c.accent_fg))
        .into_any_element()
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
    // Mock mode only: `HERMES_MOCK_LOCAL_WORLDS=create` opens "Create world" once (frame 49).
    // `HERMES_MOCK_LOCAL_WORLDS=search` opens the data pack search once.
    if server.mock(cx) && !st.read(cx).mock_create_done {
        match std::env::var("HERMES_MOCK_LOCAL_WORLDS").as_deref() {
            Ok("create") => {
                st.update(cx, |s, _| s.mock_create_done = true);
                open_create(server, &st, window, cx);
            }
            Ok("search") => {
                st.update(cx, |s, _| s.mock_create_done = true);
                super::plugins::open_datapack_search(app, server, &st, window, cx);
            }
            _ => {}
        }
    }
    let running = server.is_running(cx);
    let (rows, selected, panel, modal) = {
        let s = st.read(cx);
        (s.rows.clone(), s.selected.clone(), s.panel, s.modal.clone())
    };
    let generated: Vec<&WorldRow> = rows.iter().filter(|r| r.pending.is_none()).collect();
    let total: u64 = generated.iter().map(|r| r.world.total_size_bytes).sum();
    let compact = panel != Panel::Backups;

    // Header: count, open folder, import menu, create.
    let dir = server.dir(cx);
    let mock = server.mock(cx);
    let (st_imp, srv_imp) = (st.clone(), server.clone());
    let (st_new, srv_new) = (st.clone(), server.clone());
    let header = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(ta(
            cx,
            "local-worlds-count",
            crate::args![("count", generated.len() as i64)],
        )))
        .child(
            div()
                .text_size(px(12.))
                .text_color(c.subtle)
                .child(SharedString::from(format!("· {}", format_bytes(total, cx)))),
        )
        .child(div().flex_1())
        .child(icon_btn(
            "local-worlds-open-dir",
            IconName::FolderOpen,
            t(cx, "action-open-folder"),
            cx,
            move |_, _, cx| {
                if !mock && dir.is_dir() {
                    cx.open_with_system(&dir);
                }
            },
        ))
        .child(
            crate::ui::widgets::button(
                "local-worlds-import",
                ButtonKind::Secondary,
                Some(IconName::FolderInput),
                t(cx, "local-worlds-import"),
                false,
                cx,
            )
            .child(icon(IconName::ChevronDown, 14., c.muted))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    let (a, b) = (st_imp.clone(), srv_imp.clone());
                    let (a2, b2) = (st_imp.clone(), srv_imp.clone());
                    let entries = vec![
                        MenuEntry::item(IconName::FileArchive, t(cx, "local-worlds-import-zip"), move |_, _, cx| {
                            pick_import(&b, &a, false, cx)
                        }),
                        MenuEntry::item(IconName::Folder, t(cx, "local-worlds-import-folder"), move |_, _, cx| {
                            pick_import(&b2, &a2, true, cx)
                        }),
                    ];
                    this.open_menu(point(ev.position.x - px(120.), ev.position.y + px(16.)), entries, cx);
                }),
            ),
        )
        .child(btn(
            "local-worlds-create",
            ButtonKind::Primary,
            Some(IconName::Plus),
            t(cx, "local-worlds-create"),
            cx,
            move |_, window, cx| open_create(&srv_new, &st_new, window, cx),
        ));

    // Rows.
    let mut list: Vec<AnyElement> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        list.push(world_row(&st, server, r, i, selected.as_deref() == Some(r.folder()), running, compact, cx));
    }
    if st.read(cx).loaded && rows.is_empty() {
        list.push(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .py(px(40.))
                .child(icon(IconName::Globe, 28., c.muted))
                .child(div().text_color(c.muted).child(t(cx, "local-worlds-empty")))
                .into_any_element(),
        );
    }
    let (st_drop, srv_drop) = (st.clone(), server.clone());
    let drop_zone = div()
        .id("local-worlds-drop")
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(44.))
        .rounded(px(10.))
        .border_1()
        .border_dashed()
        .border_color(c.border_strong)
        .text_size(px(12.))
        .text_color(c.muted)
        .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(c.accent).bg(c.accent_soft))
        .on_drop(cx.listener(move |_, paths: &ExternalPaths, _, cx| {
            cx.stop_propagation();
            import_paths(&srv_drop, &st_drop, paths.paths().to_vec(), cx);
        }))
        .child(icon(IconName::Upload, 14., c.muted))
        .child(t(cx, "local-worlds-drop"));
    let left = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(12.))
        .child(header)
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(px(12.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border)
                .overflow_hidden()
                .children(list),
        )
        .child(if compact {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(c.subtle)
                .child(icon(IconName::Info, 13., c.subtle))
                .child(t(cx, "local-worlds-select-hint"))
                .into_any_element()
        } else {
            drop_zone.into_any_element()
        });

    let right = match panel {
        Panel::Backups => backups_panel(&st, server, cx),
        Panel::Library => library_panel(&st, server, cx),
        Panel::DataPacks => datapacks_column(&st, server, cx),
    };
    let body = div()
        .id("local-worlds")
        .relative()
        .flex()
        .flex_1()
        .min_h_0()
        .items_start()
        .gap(px(20.))
        .px(px(28.))
        .py(px(16.))
        .overflow_y_scroll()
        .child(left)
        .child(div().flex().flex_col().flex_none().w(px(if compact { 430. } else { 300. })).gap(px(12.)).child(right));
    if st.read(cx).loaded {
        TabCounts::set(&server.id, super::LocalTab::Worlds, generated.len(), cx);
    }
    let mut root = div().relative().flex().flex_col().flex_1().min_h_0().child(body);
    if let Some(m) = modal {
        root = root.child(render_modal(&st, server, m, window, cx));
    }
    if let Some(search) = super::plugins::render_datapack_search(app, server, cx) {
        root = root.child(search);
    }
    root.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn world_row(
    st: &Entity<WorldsState>,
    server: &LocalServerHandle,
    r: &WorldRow,
    i: usize,
    selected: bool,
    running: bool,
    compact: bool,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let w = &r.world;
    let actions = world_actions(running, w.active, r.pending.is_some());
    let (st_sel, srv_sel, folder_sel) = (st.clone(), server.clone(), w.folder.clone());
    let name_line = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_w_0()
        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(w.info.name.clone())))
        .when(w.info.name != w.folder, |d| {
            d.child(div().text_size(px(12.)).text_color(c.subtle).child(SharedString::from(w.folder.clone())))
        })
        .when(w.active, |d| {
            d.child(
                tag(t(cx, "local-worlds-active"), Some(IconName::CircleCheck), c.success, c.success_soft).h(px(20.)),
            )
        })
        .when(r.imported, |d| {
            d.child(
                tag(t(cx, "local-worlds-imported-tag"), Some(IconName::FolderInput), c.muted, c.surface2).h(px(20.)),
            )
        })
        .when(r.pending.is_some(), |d| {
            d.child(
                tag(t(cx, "local-worlds-pending-tag"), Some(IconName::Sprout), c.warning, c.warning_soft).h(px(20.)),
            )
        });
    let played = last_played(w.info.last_played_ms, cx);
    let detail: AnyElement = if r.pending.is_some() {
        let p = r.pending.as_ref().map(|p| p.seed.clone()).unwrap_or_default();
        div()
            .text_size(px(12.))
            .text_color(c.muted)
            .child(if p.is_empty() {
                t(cx, "local-worlds-pending-detail")
            } else {
                ta(cx, "local-worlds-pending-seed", crate::args![("seed", p)])
            })
            .into_any_element()
    } else if compact {
        let packs = if r.datapacks == 0 {
            t(cx, "local-worlds-no-packs")
        } else {
            ta(cx, "local-worlds-packs", crate::args![("count", r.datapacks as i64)])
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(c.muted)
            .child(played)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(20.))
                    .px(px(6.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(c.border)
                    .child(icon(IconName::Package, 11., c.muted))
                    .child(packs),
            )
            .into_any_element()
    } else {
        let dims =
            if w.dimensions.is_empty() { t(cx, "local-worlds-overworld") } else { t(cx, "local-worlds-all-dims") };
        let version = w.info.version.clone().unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .text_size(px(12.))
            .text_color(c.muted)
            .child(played)
            .child(SharedString::from(format!(
                "{dims}{}",
                if version.is_empty() { String::new() } else { format!(" · {version}") }
            )))
            .into_any_element()
    };
    let size_col = div()
        .flex()
        .flex_col()
        .items_end()
        .w(px(90.))
        .child(div().font_weight(FontWeight::MEDIUM).child(if r.pending.is_some() {
            SharedString::from("—")
        } else {
            format_bytes(w.total_size_bytes, cx).into()
        }))
        .child(div().text_size(px(11.)).text_color(c.subtle).child(if r.backups == 0 {
            t(cx, "local-worlds-no-backup")
        } else {
            ta(cx, "local-worlds-backups", crate::args![("count", r.backups as i64)])
        }));
    let (st_act, srv_act, f_act) = (st.clone(), server.clone(), w.folder.clone());
    let activate: AnyElement = if w.active {
        if compact {
            div().into_any_element()
        } else {
            div()
                .px(px(8.))
                .h(px(30.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(c.border)
                .text_size(px(11.))
                .text_color(c.muted)
                .child(SharedString::from(format!("level-name = {}", w.folder)))
                .into_any_element()
        }
    } else if compact {
        div().into_any_element()
    } else {
        btn(
            ("local-world-activate", i),
            ButtonKind::Secondary,
            Some(IconName::CircleCheck),
            t(cx, "local-worlds-make-active"),
            cx,
            move |_, _, cx| request_activate(&srv_act, &st_act, f_act.clone(), cx),
        )
        .into_any_element()
    };
    let (st_m, srv_m, row_m) = (st.clone(), server.clone(), r.clone());
    let more = icon_button(("local-world-more", i), IconName::Ellipsis, 30., false, cx).on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            let entries = world_menu(&srv_m, &st_m, &row_m, actions, cx);
            this.open_menu(point(ev.position.x - px(210.), ev.position.y + px(16.)), entries, cx);
        }),
    );
    div()
        .id(("local-world-row", i))
        .flex()
        .items_center()
        .gap(px(14.))
        .px(px(16.))
        .py(px(12.))
        .border_b_1()
        .border_color(c.border)
        .cursor_pointer()
        .when(selected, |d| d.bg(c.surface2).border_l_2().border_color(c.accent))
        .on_click(move |_, _, cx| st_sel.update(cx, |s, cx| s.select(folder_sel.clone(), &srv_sel, cx)))
        .child(world_tile(r, 46., cx))
        .child(div().flex().flex_col().flex_1().min_w_0().gap(px(3.)).child(name_line).child(detail))
        .child(size_col)
        .child(activate)
        .child(more)
        .into_any_element()
}

fn request_activate(server: &LocalServerHandle, st: &Entity<WorldsState>, folder: String, cx: &mut App) {
    if server.is_running(cx) && !server.mock(cx) {
        st.update(cx, |s, cx| {
            s.modal = Some(Modal::SwitchRunning { folder });
            cx.notify();
        });
    } else {
        set_active(server, st, folder, cx);
    }
}

fn world_menu(
    server: &LocalServerHandle,
    st: &Entity<WorldsState>,
    r: &WorldRow,
    a: WorldActions,
    cx: &App,
) -> Vec<MenuEntry> {
    let folder = r.world.folder.clone();
    let mut v = Vec::new();
    if a.set_active != Avail::No {
        let (s, st, f) = (server.clone(), st.clone(), folder.clone());
        v.push(MenuEntry::item(IconName::CircleCheck, t(cx, "local-worlds-make-active"), move |_, _, cx| {
            request_activate(&s, &st, f.clone(), cx)
        }));
    }
    let (s, st1, f) = (server.clone(), st.clone(), folder.clone());
    v.push(
        MenuEntry::item(IconName::Archive, t(cx, "local-worlds-backup-now"), move |_, _, cx| {
            backup_job(&s, &st1, f.clone(), None, cx)
        })
        .disabled(a.backup != Avail::Yes),
    );
    let (st2, s2, f2) = (st.clone(), server.clone(), folder.clone());
    v.push(
        MenuEntry::item(IconName::ArchiveRestore, t(cx, "local-worlds-restore"), move |_, _, cx| {
            st2.update(cx, |s, cx| {
                s.selected = Some(f2.clone());
                s.panel = Panel::Backups;
                s.load_selected(&s2, cx);
                cx.notify();
            })
        })
        .disabled(a.backup != Avail::Yes),
    );
    let (st3, f3) = (st.clone(), folder.clone());
    v.push(
        MenuEntry::item(IconName::Pencil, t(cx, "local-worlds-rename"), move |_, window, cx| {
            let f = f3.clone();
            let input = st3.read(cx).rename.clone();
            input.update(cx, |i, cx| i.set_value(f.clone(), window, cx));
            st3.update(cx, |s, cx| {
                s.modal = Some(Modal::Rename { folder: f });
                cx.notify();
            })
        })
        .disabled(a.rename != Avail::Yes),
    );
    let (s4, f4) = (server.clone(), folder.clone());
    v.push(
        MenuEntry::item(IconName::FileArchive, t(cx, "local-worlds-export"), move |_, _, cx| {
            export_job(&s4, f4.clone(), cx)
        })
        .disabled(a.export != Avail::Yes),
    );
    let path = server.dir(cx).join(&folder);
    let mock = server.mock(cx);
    v.push(
        MenuEntry::item(IconName::FolderOpen, t(cx, "action-open-folder"), move |_, _, cx| {
            if !mock && path.is_dir() {
                cx.open_with_system(&path);
            }
        })
        .disabled(a.open_folder != Avail::Yes),
    );
    v.push(MenuEntry::Separator);
    let (st5, f5) = (st.clone(), folder.clone());
    let pending = r.pending.is_some();
    v.push(
        MenuEntry::item(
            IconName::Trash,
            t(cx, if pending { "local-worlds-discard" } else { "local-worlds-delete" }),
            move |_, _, cx| {
                st5.update(cx, |s, cx| {
                    s.modal = Some(Modal::Delete { folder: f5.clone(), backup_first: !pending });
                    cx.notify();
                })
            },
        )
        .danger()
        .disabled(a.delete != Avail::Yes),
    );
    v
}

fn panel_card(cx: &App) -> gpui_kit::Div {
    let c = colors(cx);
    div().flex().flex_col().rounded(px(12.)).bg(c.surface).border_1().border_color(c.border).overflow_hidden()
}

fn info_note(text: SharedString, cx: &App) -> AnyElement {
    let c = colors(cx);
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(10.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .text_size(px(12.))
        .text_color(c.muted)
        .child(icon(IconName::Info, 13., c.accent))
        .child(div().flex_1().min_w_0().child(text))
        .into_any_element()
}

fn backups_panel(st: &Entity<WorldsState>, server: &LocalServerHandle, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let (backups, selected) = {
        let s = st.read(cx);
        (s.backups.clone(), s.selected.clone().unwrap_or_default())
    };
    let running = server.is_running(cx);
    let dir = lw::backups_dir(&server.dir(cx));
    let mock = server.mock(cx);
    let st_close = st.clone();
    let mut rows: Vec<AnyElement> = Vec::new();
    for (i, b) in backups.iter().enumerate() {
        let (st2, s2, zip) = (st.clone(), server.clone(), b.path.clone());
        rows.push(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(14.))
                .py(px(10.))
                .border_t_1()
                .border_color(c.border)
                .child(icon(IconName::Clock, 14., c.muted))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(backup_when(b, cx)))
                        .child(div().text_size(px(11.)).text_color(c.subtle).child(format_bytes(b.size_bytes, cx))),
                )
                .child(if running && !mock {
                    btn_disabled(
                        ("local-backup-restore-off", i),
                        Some(IconName::ArchiveRestore),
                        t(cx, "local-worlds-restore-short"),
                        cx,
                    )
                    .into_any_element()
                } else {
                    btn(
                        ("local-backup-restore", i),
                        ButtonKind::Ghost,
                        Some(IconName::ArchiveRestore),
                        t(cx, "local-worlds-restore-short"),
                        cx,
                        move |_, _, cx| restore(&s2, &st2, zip.clone(), cx),
                    )
                    .into_any_element()
                })
                .into_any_element(),
        );
    }
    if rows.is_empty() {
        rows.push(
            div()
                .px(px(14.))
                .py(px(16.))
                .border_t_1()
                .border_color(c.border)
                .text_color(c.muted)
                .child(t(cx, "local-worlds-no-backups"))
                .into_any_element(),
        );
    }
    let (s_b, st_b, f_b) = (server.clone(), st.clone(), selected.clone());
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            panel_card(cx)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(14.))
                        .h(px(48.))
                        .child(icon(IconName::Archive, 15., c.muted))
                        .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(ta(
                            cx,
                            "local-worlds-backups-of",
                            crate::args![("name", selected.clone())],
                        )))
                        .child(
                            div()
                                .id("local-backups-folder")
                                .text_color(c.accent)
                                .cursor_pointer()
                                .child(t(cx, "local-worlds-folder-link"))
                                .on_click(move |_, _, cx| {
                                    if !mock {
                                        let _ = std::fs::create_dir_all(&dir);
                                        cx.open_with_system(&dir);
                                    }
                                }),
                        )
                        .child(icon_btn(
                            "local-backups-close",
                            IconName::X,
                            t(cx, "local-close"),
                            cx,
                            move |_, _, cx| {
                                st_close.update(cx, |s, cx| {
                                    s.panel = Panel::DataPacks;
                                    cx.notify();
                                })
                            },
                        )),
                )
                .child(div().px(px(14.)).py(px(10.)).border_t_1().border_color(c.border).child(btn(
                    "local-backups-now",
                    ButtonKind::Secondary,
                    Some(IconName::Archive),
                    t(cx, "local-worlds-backup-now"),
                    cx,
                    move |_, _, cx| backup_job(&s_b, &st_b, f_b.clone(), None, cx),
                )))
                .children(rows),
        )
        .child(info_note(t(cx, "local-worlds-restore-note"), cx))
        .into_any_element()
}

fn datapacks_column(st: &Entity<WorldsState>, server: &LocalServerHandle, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let (game, selected, backups, sel_pending) = {
        let s = st.read(cx);
        (
            s.game.clone(),
            s.selected.clone().unwrap_or_default(),
            s.backups.clone(),
            s.selected_row().is_some_and(|r| r.pending.is_some()),
        )
    };
    let unsupported = std::env::var("HERMES_MOCK_LOCAL_WORLDS").is_ok_and(|v| v == "legacy") && server.mock(cx);
    let supported = lw::supports_datapacks(&game, None) && !unsupported;
    let packs_el = if !supported {
        datapacks_unsupported(&selected, if unsupported { "1.12.2" } else { &game }, cx)
    } else if sel_pending {
        panel_card(cx)
            .child(dp_header(st, server, &selected, None, false, cx))
            .child(div().p(px(16.)).text_size(px(12.)).text_color(c.muted).child(t(cx, "local-dp-pending-world")))
            .into_any_element()
    } else {
        datapacks_panel(st, server, cx)
    };
    let last = backups.first().map(|b| backup_when(b, cx));
    let st_v = st.clone();
    let backups_card = panel_card(cx).child(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(14.))
            .h(px(46.))
            .child(icon(IconName::Archive, 15., c.muted))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-worlds-backups-title")))
            .child(div().flex_1().text_size(px(12.)).text_color(c.subtle).child(match last {
                Some(l) => SharedString::from(format!(
                    "{} · {}",
                    backups.len(),
                    ta(cx, "local-worlds-last-backup", crate::args![("when", l.to_string())])
                )),
                None => t(cx, "local-worlds-no-backup"),
            }))
            .child(
                div()
                    .id("local-backups-view")
                    .text_color(c.accent)
                    .cursor_pointer()
                    .child(t(cx, "local-worlds-view"))
                    .on_click(move |_, _, cx| {
                        st_v.update(cx, |s, cx| {
                            s.panel = Panel::Backups;
                            cx.notify();
                        })
                    }),
            ),
    );
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(packs_el)
        .when(supported, |d| d.child(backups_card).child(info_note(t(cx, "local-dp-note"), cx)))
        .into_any_element()
}

fn dp_header(
    st: &Entity<WorldsState>,
    server: &LocalServerHandle,
    folder: &str,
    counts: Option<(usize, usize)>,
    enabled: bool,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let (st_a, s_a) = (st.clone(), server.clone());
    let lib_count = st.read(cx).library.as_ref().map(|l| l.len());
    let game = st.read(cx).game.clone();
    let add: AnyElement = if enabled {
        crate::ui::widgets::button(
            "local-dp-add",
            ButtonKind::Secondary,
            Some(IconName::Plus),
            t(cx, "local-dp-add"),
            true,
            cx,
        )
        .child(icon(IconName::ChevronDown, 14., c.muted))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                let (st1, s1) = (st_a.clone(), s_a.clone());
                let (st2, s2) = (st_a.clone(), s_a.clone());
                let (st3, s3) = (st_a.clone(), s_a.clone());
                let lib = match lib_count {
                    Some(n) => ta(cx, "local-dp-from-library", crate::args![("count", n as i64)]),
                    None => t(cx, "local-dp-from-library-plain"),
                };
                let g = game.clone();
                let entries = vec![
                    MenuEntry::item(IconName::Upload, t(cx, "local-dp-from-disk"), move |_, _, cx| {
                        add_from_disk(&s1, &st1, cx)
                    }),
                    MenuEntry::item(IconName::Library, lib, move |_, _, cx| {
                        st2.update(cx, |s, cx| s.open_library(&s2, cx))
                    }),
                    MenuEntry::item(
                        IconName::Search,
                        ta(cx, "local-dp-search", crate::args![("version", g.clone())]),
                        move |app, window, cx| super::plugins::open_datapack_search(app, &s3, &st3, window, cx),
                    ),
                ];
                this.open_menu(point(ev.position.x - px(200.), ev.position.y + px(16.)), entries, cx);
            }),
        )
        .into_any_element()
    } else {
        btn_disabled("local-dp-add-off", Some(IconName::Plus), t(cx, "local-dp-add"), cx).into_any_element()
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(14.))
        .h(px(52.))
        .child(icon(IconName::Package, 15., c.muted))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-dp-title")))
        .child(div().flex_1().truncate().text_size(px(12.)).text_color(c.subtle).child(match counts {
            Some((on, all)) => SharedString::from(format!(
                "{folder} · {}",
                ta(cx, "local-dp-active-count", crate::args![("on", on as i64), ("count", all as i64)])
            )),
            None => SharedString::from(folder.to_owned()),
        }))
        .child(add)
        .into_any_element()
}

fn datapacks_unsupported(folder: &str, game: &str, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let st = div();
    panel_card(cx)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .h(px(52.))
                .border_b_1()
                .border_color(c.border)
                .child(icon(IconName::Package, 15., c.muted))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-dp-title")))
                .child(
                    div().flex_1().text_size(px(12.)).text_color(c.subtle).child(SharedString::from(folder.to_owned())),
                )
                .child(btn_disabled("local-dp-add-locked", Some(IconName::Plus), t(cx, "local-dp-add"), cx)),
        )
        .child(
            st.flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .px(px(24.))
                .py(px(24.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(40.))
                        .rounded(px(10.))
                        .bg(c.surface2)
                        .child(icon(IconName::Lock, 18., c.muted)),
                )
                .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
                    cx,
                    "local-dp-unsupported-title",
                    crate::args![("version", game.to_owned())],
                )))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .text_center()
                        .child(t(cx, "local-dp-unsupported-body")),
                ),
        )
        .into_any_element()
}

fn datapacks_panel(st: &Entity<WorldsState>, server: &LocalServerHandle, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let (packs, pending, folder) = {
        let s = st.read(cx);
        (s.datapacks.clone(), s.pending.clone(), s.selected.clone().unwrap_or_default())
    };
    let running = server.is_running(cx) || (server.mock(cx) && server.state(cx) == RunState::Running);
    let Some(packs) = packs else {
        return panel_card(cx)
            .child(dp_header(st, server, &folder, None, false, cx))
            .child(div().flex().justify_center().py(px(20.)).child(crate::ui::widgets::spinner(18., c.muted)))
            .into_any_element();
    };
    let on = packs.iter().filter(|p| pending.effective(&p.file_name, p.enabled)).count() + 1;
    let mut card = panel_card(cx).child(dp_header(st, server, &folder, Some((on, packs.len() + 1)), true, cx));
    if !pending.is_empty() {
        let (s1, st1) = (server.clone(), st.clone());
        let (s2, st2) = (server.clone(), st.clone());
        let st3 = st.clone();
        let n = pending.changes.len();
        card = card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .px(px(14.))
                .py(px(12.))
                .bg(c.warning_soft)
                .border_t_1()
                .border_b_2()
                .border_color(c.warning.opacity(0.6))
                .child(div().flex().items_center().gap(px(8.)).child(icon(IconName::Clock, 14., c.warning)).child(
                    div().font_weight(FontWeight::SEMIBOLD).child(ta(
                        cx,
                        if running { "local-dp-pending-running" } else { "local-dp-pending-stopped" },
                        crate::args![("count", n as i64)],
                    )),
                ))
                .child(div().text_size(px(12.)).text_color(c.muted).child(ta(
                    cx,
                    "local-dp-pending-body",
                    crate::args![("count", n as i64)],
                )))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .pt(px(4.))
                        .child(btn(
                            "local-dp-apply",
                            ButtonKind::Primary,
                            Some(IconName::SquareTerminal),
                            t(cx, "local-dp-apply-now"),
                            cx,
                            move |_, _, cx| apply_pending(&s1, &st1, cx),
                        ))
                        .when(running, |d| {
                            d.child(btn(
                                "local-dp-restart",
                                ButtonKind::Secondary,
                                Some(IconName::RotateCcw),
                                t(cx, "local-dp-restart"),
                                cx,
                                move |_, _, cx| {
                                    // Restarting reads level.dat: write the staged state first... the
                                    // server rewrites it on stop, so send the commands, then restart.
                                    apply_pending(&s2, &st2, cx);
                                    let id = s2.id.clone();
                                    s2.model.update(cx, |m, cx| m.restart(&id, cx));
                                },
                            ))
                        })
                        .child(btn(
                            "local-dp-undo",
                            ButtonKind::Ghost,
                            None,
                            t(cx, "local-dp-undo"),
                            cx,
                            move |_, _, cx| {
                                st3.update(cx, |s, cx| {
                                    s.pending.clear();
                                    cx.notify();
                                })
                            },
                        )),
                ),
        );
    }
    // vanilla (built in) first.
    card = card.child(
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .py(px(10.))
            .border_t_1()
            .border_color(c.border)
            .child(
                div().flex().items_center().justify_center().size(px(30.)).rounded(px(8.)).bg(c.surface2).child(icon(
                    IconName::Box,
                    14.,
                    c.muted,
                )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().font_weight(FontWeight::MEDIUM).child("vanilla"))
                            .child(
                                tag(t(cx, "local-dp-builtin"), Some(IconName::Lock), c.muted, c.surface2).h(px(20.)),
                            ),
                    )
                    .child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-dp-vanilla-desc"))),
            ),
    );
    let locked_remove = server.is_running(cx) && !server.mock(cx);
    for (i, p) in packs.iter().enumerate() {
        let eff = pending.effective(&p.file_name, p.enabled);
        let staged = pending.changes.contains_key(&p.file_name);
        let state_tag = if staged {
            Some(
                tag(
                    t(cx, if eff { "local-dp-will-enable" } else { "local-dp-will-disable" }),
                    Some(IconName::Clock),
                    c.warning,
                    c.warning_soft,
                )
                .h(px(20.)),
            )
        } else if p.enabled {
            Some(tag(t(cx, "local-dp-active"), None, c.success, c.success_soft).h(px(20.)))
        } else {
            None
        };
        let (s_t, st_t, f_t, cur) = (server.clone(), st.clone(), p.file_name.clone(), p.enabled);
        let (s_r, st_r, f_r) = (server.clone(), st.clone(), p.file_name.clone());
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(14.))
                .py(px(10.))
                .border_t_1()
                .border_color(c.border)
                .when(staged, |d| d.bg(c.surface2))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(30.))
                        .rounded(px(8.))
                        .bg(c.surface2)
                        .child(icon(if p.is_zip { IconName::FileArchive } else { IconName::Folder }, 14., c.muted)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(SharedString::from(p.file_name.clone())),
                                )
                                .when_some(state_tag, |d, tg| d.child(tg)),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(c.subtle)
                                .child(SharedString::from(p.description.clone().unwrap_or_default())),
                        ),
                )
                .child(
                    toggle_switch(("local-dp-toggle", i))
                        .checked(eff)
                        .on_click(move |v, _, cx| toggle_pack(&s_t, &st_t, f_t.clone(), cur, *v, cx)),
                )
                .child(if locked_remove {
                    div().size(px(30.)).into_any_element()
                } else {
                    icon_btn(("local-dp-remove", i), IconName::Trash, t(cx, "local-dp-remove"), cx, move |_, _, cx| {
                        remove_pack(&s_r, &st_r, f_r.clone(), cx)
                    })
                    .into_any_element()
                }),
        );
    }
    card.into_any_element()
}

fn library_panel(st: &Entity<WorldsState>, server: &LocalServerHandle, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let (library, picked, worlds_ticked, rows, filter, packs_in_world, selected) = {
        let s = st.read(cx);
        (
            s.library.clone(),
            s.lib_packs.clone(),
            s.lib_worlds.clone(),
            s.rows.clone(),
            s.lib_filter.clone(),
            s.datapacks.clone().unwrap_or_default(),
            s.selected.clone().unwrap_or_default(),
        )
    };
    let q = filter.read(cx).value().to_lowercase();
    let mut list: Vec<AnyElement> = Vec::new();
    match &library {
        None => list.push(
            div()
                .flex()
                .justify_center()
                .py(px(20.))
                .child(crate::ui::widgets::spinner(18., c.muted))
                .into_any_element(),
        ),
        Some(l) if l.is_empty() => {
            list.push(div().p(px(14.)).text_color(c.muted).child(t(cx, "local-dp-library-empty")).into_any_element())
        }
        Some(l) => {
            for (i, p) in l.iter().enumerate() {
                let title = p.title.clone().unwrap_or_else(|| p.file_name.clone());
                if !q.is_empty() && !title.to_lowercase().contains(&q) && !p.file_name.to_lowercase().contains(&q) {
                    continue;
                }
                let in_world = packs_in_world.iter().find(|w| w.file_name == p.file_name);
                let checked = picked.contains(&p.file_name);
                let st2 = st.clone();
                let file = p.file_name.clone();
                let mut row = div()
                    .id(("local-lib-pack", i))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(14.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(c.border)
                    .child(check_box(checked && in_world.is_none(), &c))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if in_world.is_some() { c.muted } else { c.text })
                                            .child(SharedString::from(title)),
                                    )
                                    .when_some(in_world, |d, w| {
                                        d.child(pill(
                                            t(
                                                cx,
                                                if w.enabled { "local-dp-in-world" } else { "local-dp-in-world-off" },
                                            ),
                                            if w.enabled { c.success } else { c.muted },
                                            if w.enabled { c.success_soft } else { c.surface2 },
                                        ))
                                    }),
                            )
                            .child(
                                div().truncate().text_size(px(11.)).text_color(c.subtle).child(SharedString::from(
                                    format!("{} · {}", p.file_name, format_bytes(p.size, cx)),
                                )),
                            ),
                    );
                if in_world.is_none() {
                    row = row.cursor_pointer().on_click(move |_, _, cx| {
                        st2.update(cx, |s, cx| {
                            if !s.lib_packs.remove(&file) {
                                s.lib_packs.insert(file.clone());
                            }
                            cx.notify();
                        })
                    });
                }
                list.push(row.into_any_element());
            }
        }
    }
    let generated: Vec<&WorldRow> = rows.iter().filter(|r| r.pending.is_none()).collect();
    let mut world_rows: Vec<AnyElement> = Vec::new();
    for (i, r) in generated.iter().enumerate() {
        let f = r.world.folder.clone();
        let st2 = st.clone();
        let ticked = worlds_ticked.contains(&f);
        world_rows.push(
            div()
                .id(("local-lib-world", i))
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(14.))
                .h(px(30.))
                .cursor_pointer()
                .child(check_box(ticked, &c))
                .child(div().flex_1().truncate().child(SharedString::from(if r.world.info.name != r.world.folder {
                    format!("{} · {}", r.world.info.name, r.world.folder)
                } else {
                    r.world.folder.clone()
                })))
                .when(r.world.active, |d| {
                    d.child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-worlds-active-lower")))
                })
                .on_click(move |_, _, cx| {
                    st2.update(cx, |s, cx| {
                        if !s.lib_worlds.remove(&f) {
                            s.lib_worlds.insert(f.clone());
                        }
                        cx.notify();
                    })
                })
                .into_any_element(),
        );
    }
    let n_packs = picked.len();
    let n_worlds = worlds_ticked.len();
    let (s_add, st_add) = (server.clone(), st.clone());
    let st_cancel = st.clone();
    let (s_search, st_search) = (server.clone(), st.clone());
    let _ = selected;
    panel_card(cx)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .h(px(52.))
                .child(icon(IconName::Library, 15., c.muted))
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-dp-library-title")))
                .child(div().w(px(130.)).child(Input::new(&filter).prefix(icon(IconName::Search, 13., c.muted)))),
        )
        .children(list)
        .child(
            div()
                .px(px(14.))
                .pt(px(12.))
                .pb(px(4.))
                .border_t_1()
                .border_color(c.border)
                .child(crate::ui::widgets::section_label(t(cx, "local-dp-add-to-worlds"), &c)),
        )
        .children(world_rows)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(14.))
                .py(px(8.))
                .text_size(px(11.))
                .text_color(c.subtle)
                .child(icon(IconName::Info, 12., c.subtle))
                .child(t(cx, "local-dp-running-note")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .py(px(10.))
                .border_t_1()
                .border_color(c.border)
                .child(
                    div()
                        .id("local-dp-search-more")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(c.accent)
                        .cursor_pointer()
                        .child(icon(IconName::Search, 13., c.accent))
                        .child(t(cx, "local-dp-search-more"))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            super::plugins::open_datapack_search(app, &s_search, &st_search, window, cx)
                        })),
                )
                .child(div().flex_1())
                .child(btn(
                    "local-dp-lib-cancel",
                    ButtonKind::Ghost,
                    None,
                    t(cx, "action-cancel"),
                    cx,
                    move |_, _, cx| {
                        st_cancel.update(cx, |s, cx| {
                            s.panel = Panel::DataPacks;
                            cx.notify();
                        })
                    },
                ))
                .child(if n_packs > 0 && n_worlds > 0 {
                    btn(
                        "local-dp-lib-add",
                        ButtonKind::Primary,
                        Some(IconName::Plus),
                        ta(cx, "local-dp-add-n", crate::args![("packs", n_packs as i64), ("worlds", n_worlds as i64)]),
                        cx,
                        move |_, _, cx| add_from_library(&s_add, &st_add, cx),
                    )
                    .into_any_element()
                } else {
                    btn_disabled(
                        "local-dp-lib-add-off",
                        Some(IconName::Plus),
                        ta(cx, "local-dp-add-n", crate::args![("packs", n_packs as i64), ("worlds", n_worlds as i64)]),
                        cx,
                    )
                    .into_any_element()
                }),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Modals

fn open_create(server: &LocalServerHandle, st: &Entity<WorldsState>, window: &mut Window, cx: &mut App) {
    let taken: Vec<String> = st.read(cx).rows.iter().map(|r| r.world.folder.clone()).collect();
    let name_val = t(cx, "local-worlds-new-name").to_string();
    let folder_val = folder_from_name(&name_val, &taken);
    let seed_ph = t(cx, "local-worlds-seed-random").to_string();
    let running = server.is_running(cx);
    st.update(cx, |s, cx| {
        let name = cx.new(|cx| {
            let mut i = InputState::new(window, cx);
            i.set_value(name_val.clone(), window, cx);
            i
        });
        let folder = cx.new(|cx| {
            let mut i = InputState::new(window, cx);
            i.set_value(folder_val.clone(), window, cx);
            i
        });
        let seed = cx.new(|cx| InputState::new(window, cx).placeholder(seed_ph.clone()));
        let taken2 = taken.clone();
        let folder2 = folder.clone();
        s.subs.push(cx.subscribe_in(&name, window, move |s, inp, ev: &InputEvent, window, cx| {
            if !matches!(ev, InputEvent::Change) {
                return;
            }
            if s.create.as_ref().is_some_and(|f| !f.folder_edited) {
                let v = folder_from_name(&inp.read(cx).value(), &taken2);
                folder2.update(cx, |i, cx| i.set_value(v, window, cx));
            }
            cx.notify();
        }));
        s.subs.push(cx.subscribe(&folder, |s, inp, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                if let Some(f) = s.create.as_mut() {
                    let auto = folder_from_name(&f.name.read(cx).value(), &[]);
                    if inp.read(cx).value().as_ref() != auto {
                        f.folder_edited = true;
                    }
                }
                cx.notify();
            }
        }));
        s.subs.push(cx.subscribe(&seed, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        }));
        s.create = Some(CreateForm {
            name,
            folder,
            seed,
            folder_edited: false,
            level_type: 0,
            structures: true,
            activate: !running || std::env::var("HERMES_MOCK_LOCAL_WORLDS").is_ok_and(|v| v == "create"),
            feature_packs: BTreeSet::new(),
        });
        s.modal = Some(Modal::Create);
        cx.notify();
    });
}

#[allow(clippy::too_many_arguments)]
fn modal_shell(
    id: &'static str,
    width: f32,
    title: SharedString,
    subtitle: Option<SharedString>,
    lead: Option<AnyElement>,
    body: AnyElement,
    footer: AnyElement,
    st: &Entity<WorldsState>,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let st_x = st.clone();
    let st_scrim = st.clone();
    let st_esc = st.clone();
    let content = div()
        .id(SharedString::from(format!("{id}-body")))
        .flex()
        .flex_col()
        .on_key_down(move |ev: &gpui_kit::KeyDownEvent, _, cx| {
            if ev.keystroke.key == "escape" {
                cx.stop_propagation();
                st_esc.update(cx, |s, cx| {
                    s.modal = None;
                    cx.notify();
                });
            }
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(20.))
                .py(px(16.))
                .border_b_1()
                .border_color(c.border)
                .when_some(lead, |d, l| d.child(l))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(title))
                        .when_some(subtitle, |d, s| d.child(div().text_size(px(12.)).text_color(c.muted).child(s))),
                )
                .child(keycap("Esc", &c))
                .child(icon_btn(
                    SharedString::from(format!("{id}-close")),
                    IconName::X,
                    t(cx, "local-close"),
                    cx,
                    move |_, _, cx| {
                        st_x.update(cx, |s, cx| {
                            s.modal = None;
                            cx.notify();
                        })
                    },
                )),
        )
        .child(div().id(SharedString::from(format!("{id}-scroll"))).flex_1().min_h_0().overflow_y_scroll().child(body))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .px(px(20.))
                .py(px(14.))
                .border_t_1()
                .border_color(c.border)
                .child(footer),
        );
    div()
        .id(SharedString::from(format!("{id}-scrim")))
        .absolute()
        .inset_0()
        .p(px(16.))
        .bg(c.overlay)
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .on_click(move |_, _, cx| {
            st_scrim.update(cx, |s, cx| {
                s.modal = None;
                cx.notify();
            })
        })
        .child(
            div()
                .id(SharedString::from(format!("{id}-dialog")))
                .occlude()
                .on_click(|_, _, cx| cx.stop_propagation())
                .flex()
                .flex_col()
                .w(px(width))
                .max_h_full()
                .rounded(px(14.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border_strong)
                .overflow_hidden()
                .child(content.flex_1().min_h_0()),
        )
        .into_any_element()
}

fn render_modal(
    st: &Entity<WorldsState>,
    server: &LocalServerHandle,
    m: Modal,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let st_cancel = st.clone();
    let cancel = move |label: SharedString, cx: &mut Context<HermesApp>| {
        let st = st_cancel.clone();
        btn("local-worlds-modal-cancel", ButtonKind::Ghost, None, label, cx, move |_, _, cx| {
            st.update(cx, |s, cx| {
                s.modal = None;
                cx.notify();
            })
        })
    };
    match m {
        Modal::Create => create_modal(st, server, window, cx),
        Modal::Delete { folder, backup_first } => {
            let Some(row) = st.read(cx).rows.iter().find(|r| r.world.folder == folder).cloned() else {
                return div().into_any_element();
            };
            let pending = row.pending.is_some();
            let path = server.dir(cx).join(&folder);
            let short = path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| format!("…\\{}\\{}", n.to_string_lossy(), folder))
                .unwrap_or_else(|| folder.clone());
            let st_t = st.clone();
            let (s_d, st_d, f_d) = (server.clone(), st.clone(), folder.clone());
            let size = format_bytes(row.world.total_size_bytes, cx);
            let body = div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .px(px(20.))
                .py(px(16.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .p(px(10.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(c.border)
                        .bg(c.bg)
                        .child(world_tile(&row, 40., cx))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(SharedString::from(row.world.info.name.clone())),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(c.muted)
                                        .child(SharedString::from(format!("{short} · {size}"))),
                                ),
                        ),
                )
                .child(div().text_color(c.muted).child(if pending {
                    t(cx, "local-worlds-discard-body")
                } else if row.backups == 0 {
                    t(cx, "local-worlds-delete-body-nobackup")
                } else {
                    t(cx, "local-worlds-delete-body")
                }))
                .when(!pending, |d| {
                    d.child(crate::ui::kit::checkbox(
                        "local-worlds-delete-backup",
                        ta(cx, "local-worlds-delete-backup", crate::args![("size", size.clone())]),
                        backup_first,
                        None,
                        cx,
                        move |_, on, _, cx| {
                            st_t.update(cx, |s, cx| {
                                if let Some(Modal::Delete { backup_first, .. }) = s.modal.as_mut() {
                                    *backup_first = on;
                                }
                                cx.notify();
                            })
                        },
                    ))
                });
            let footer = div()
                .flex()
                .flex_1()
                .justify_end()
                .gap(px(10.))
                .child(cancel(t(cx, "action-cancel"), cx).child(keycap("Esc", &c)))
                .child(btn(
                    "local-worlds-delete-ok",
                    ButtonKind::Danger,
                    Some(IconName::Trash),
                    t(cx, if pending { "local-worlds-discard" } else { "local-worlds-delete-ok" }),
                    cx,
                    move |_, _, cx| delete(&s_d, &st_d, f_d.clone(), backup_first, cx),
                ));
            let lead = div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(36.))
                .rounded(px(8.))
                .bg(c.danger_soft)
                .child(icon(IconName::Trash, 18., c.danger))
                .into_any_element();
            modal_shell(
                "local-worlds-delete",
                500.,
                ta(cx, "local-worlds-delete-title", crate::args![("name", row.world.info.name.clone())]),
                None,
                Some(lead),
                body.into_any_element(),
                footer.into_any_element(),
                st,
                cx,
            )
        }
        Modal::Rename { folder } => {
            let input = st.read(cx).rename.clone();
            let value = input.read(cx).value().trim().to_owned();
            let ok = lw::check_world_folder(&value).is_ok()
                && !st
                    .read(cx)
                    .rows
                    .iter()
                    .any(|r| r.world.folder.eq_ignore_ascii_case(&value) && r.world.folder != folder);
            let (s_r, st_r, f_r) = (server.clone(), st.clone(), folder.clone());
            let body = div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .px(px(20.))
                .py(px(16.))
                .child(crate::ui::kit::field_label(t(cx, "local-worlds-folder"), &c))
                .child(Input::new(&input))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(if ok { c.subtle } else { c.danger })
                        .child(t(cx, "local-worlds-rename-hint")),
                );
            let footer =
                div().flex().flex_1().justify_end().gap(px(10.)).child(cancel(t(cx, "action-cancel"), cx)).child(
                    if ok {
                        btn(
                            "local-worlds-rename-ok",
                            ButtonKind::Primary,
                            Some(IconName::Check),
                            t(cx, "local-worlds-rename"),
                            cx,
                            move |_, _, cx| rename(&s_r, &st_r, f_r.clone(), value.clone(), cx),
                        )
                        .into_any_element()
                    } else {
                        btn_disabled("local-worlds-rename-off", Some(IconName::Check), t(cx, "local-worlds-rename"), cx)
                            .into_any_element()
                    },
                );
            modal_shell(
                "local-worlds-rename",
                440.,
                t(cx, "local-worlds-rename"),
                Some(SharedString::from(folder.clone())),
                None,
                body.into_any_element(),
                footer.into_any_element(),
                st,
                cx,
            )
        }
        Modal::SwitchRunning { folder } => {
            let players = server.model.read(cx).runtime(&server.id).map(|r| r.players.len()).unwrap_or(0);
            let (s_s, st_s, f_s) = (server.clone(), st.clone(), folder.clone());
            let body = div().px(px(20.)).py(px(16.)).text_color(c.muted).child(ta(
                cx,
                "local-worlds-switch-body",
                crate::args![("name", folder.clone()), ("players", players as i64)],
            ));
            let footer =
                div().flex().flex_1().justify_end().gap(px(10.)).child(cancel(t(cx, "action-cancel"), cx)).child(btn(
                    "local-worlds-switch-ok",
                    ButtonKind::Primary,
                    Some(IconName::RotateCcw),
                    t(cx, "local-worlds-switch-ok"),
                    cx,
                    move |_, _, cx| {
                        st_s.update(cx, |s, cx| {
                            s.modal = None;
                            cx.notify();
                        });
                        switch_running(&s_s, &st_s, f_s.clone(), cx)
                    },
                ));
            modal_shell(
                "local-worlds-switch",
                460.,
                t(cx, "local-worlds-switch-title"),
                None,
                None,
                body.into_any_element(),
                footer.into_any_element(),
                st,
                cx,
            )
        }
    }
}

fn create_modal(
    st: &Entity<WorldsState>,
    server: &LocalServerHandle,
    _window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let game = st.read(cx).game.clone();
    let Some((name, folder, seed, level_type, structures, activate, packs)) = st.read(cx).create.as_ref().map(|f| {
        (
            f.name.clone(),
            f.folder.clone(),
            f.seed.clone(),
            f.level_type,
            f.structures,
            f.activate,
            f.feature_packs.clone(),
        )
    }) else {
        return div().into_any_element();
    };
    let folder_val = folder.read(cx).value().trim().to_owned();
    let taken = st.read(cx).rows.iter().any(|r| r.world.folder.eq_ignore_ascii_case(&folder_val));
    let folder_ok = lw::check_world_folder(&folder_val).is_ok() && !taken;
    let running = server.is_running(cx) || (server.mock(cx) && server.state(cx) == RunState::Running);
    let players = server.model.read(cx).runtime(&server.id).map(|r| r.players.len()).unwrap_or(0);
    let label = |text: SharedString, hint: Option<&str>| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(text))
            .when_some(hint.map(|h| SharedString::from(h.to_owned())), |d, h| {
                d.child(div().text_size(px(11.)).text_color(c.subtle).child(h))
            })
    };
    let st_seed = st.clone();
    let types = level_types(&game);
    let mut cards: Vec<AnyElement> = Vec::new();
    for (i, (_, id, glyph)) in types.iter().enumerate() {
        let st2 = st.clone();
        cards.push(
            radio_card(
                ("local-create-type", i),
                Some(*glyph),
                t(cx, &format!("local-worlds-type-{id}")),
                t(cx, &format!("local-worlds-type-{id}-desc")),
                i == level_type,
                96.,
                cx,
                move |_, _, cx| {
                    st2.update(cx, |s, cx| {
                        if let Some(f) = s.create.as_mut() {
                            f.level_type = i;
                        }
                        cx.notify();
                    })
                },
            )
            .into_any_element(),
        );
    }
    let toggle_row = |id: &'static str, title: SharedString, desc: SharedString, on: bool, last: bool, f: ToggleFn| {
        let st2 = st.clone();
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(14.))
            .py(px(10.))
            .when(!last, |d| d.border_b_1().border_color(c.border))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(desc)),
            )
            .child(toggle_switch(id).checked(on).on_click(move |v, _, cx| {
                let v = *v;
                st2.update(cx, |s, cx| {
                    f(s, v);
                    cx.notify();
                })
            }))
    };
    let activate_desc = if running {
        ta(cx, "local-worlds-activate-running", crate::args![("players", players as i64)])
    } else {
        t(cx, "local-worlds-activate-stopped")
    };
    let toggles = div()
        .flex()
        .flex_col()
        .rounded(px(10.))
        .border_1()
        .border_color(c.border)
        .child(toggle_row(
            "local-create-structures",
            t(cx, "local-worlds-structures"),
            t(cx, "local-worlds-structures-desc"),
            structures,
            false,
            Box::new(|s, v| {
                if let Some(f) = s.create.as_mut() {
                    f.structures = v;
                }
            }),
        ))
        .child(toggle_row(
            "local-create-activate",
            t(cx, "local-worlds-activate-now"),
            activate_desc,
            activate,
            true,
            Box::new(|s, v| {
                if let Some(f) = s.create.as_mut() {
                    f.activate = v;
                }
            }),
        ));
    let features: Option<AnyElement> = feature_packs_supported(&game).then(|| {
        let mut chips: Vec<AnyElement> = Vec::new();
        for (i, p) in lw::KNOWN_FEATURE_PACKS.iter().enumerate() {
            let on = packs.contains(*p);
            let st2 = st.clone();
            let name = (*p).to_owned();
            chips.push(
                activatable(crate::ui::widgets::chip(("local-create-feature", i), *p, on, cx), cx, move |_, _, cx| {
                    st2.update(cx, |s, cx| {
                        if let Some(f) = s.create.as_mut()
                            && !f.feature_packs.remove(&name)
                        {
                            f.feature_packs.insert(name.clone());
                        }
                        cx.notify();
                    })
                })
                .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(label(t(cx, "local-worlds-features"), Some("initial-enabled-packs")))
            .child(div().flex().flex_wrap().gap(px(6.)).children(chips))
            .child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-worlds-features-hint")))
            .into_any_element()
    });
    let (s_key, st_key) = (server.clone(), st.clone());
    let body = div()
        .id("local-create-scroll")
        .on_key_down(move |ev: &gpui_kit::KeyDownEvent, _, cx| {
            if ev.keystroke.key == "enter" && ev.keystroke.modifiers.control && folder_ok {
                cx.stop_propagation();
                create_world(&s_key, &st_key, cx);
            }
        })
        .flex()
        .flex_col()
        .gap(px(14.))
        .px(px(20.))
        .py(px(16.))
        .child(
            div()
                .flex()
                .gap(px(14.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(6.))
                        .child(label(t(cx, "local-worlds-name"), None))
                        .child(Input::new(&name)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(6.))
                        .child(label(t(cx, "local-worlds-folder"), None))
                        .child(Input::new(&folder))
                        .child(div().text_size(px(12.)).text_color(if folder_ok { c.subtle } else { c.danger }).child(
                            t(cx, if folder_ok { "local-worlds-folder-hint" } else { "local-worlds-folder-invalid" }),
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(label(t(cx, "local-worlds-seed"), Some("level-seed")))
                .child(div().flex().gap(px(8.)).child(div().flex_1().child(Input::new(&seed))).child(btn(
                    "local-create-seed",
                    ButtonKind::Secondary,
                    Some(IconName::Dices),
                    t(cx, "local-worlds-seed-roll"),
                    cx,
                    move |_, window, cx| {
                        let input = st_seed.read(cx).create.as_ref().map(|f| f.seed.clone());
                        if let Some(i) = input {
                            i.update(cx, |i, cx| i.set_value(random_seed(), window, cx));
                        }
                    },
                )))
                .child(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "local-worlds-seed-hint"))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(label(t(cx, "local-worlds-type"), Some("level-type")))
                .child(div().flex().gap(px(8.)).children(cards)),
        )
        .child(toggles)
        .when_some(features, |d, f| d.child(f));
    let (s_c, st_c) = (server.clone(), st.clone());
    let st_cancel = st.clone();
    let create_label =
        if activate && running { t(cx, "local-worlds-create-restart") } else { t(cx, "local-worlds-create-ok") };
    let footer = div()
        .flex()
        .flex_1()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(c.subtle)
                .child(icon(IconName::Clock, 13., c.subtle))
                .child(t(cx, "local-worlds-gen-time")),
        )
        .child(div().flex_1())
        .child(btn("local-create-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), cx, move |_, _, cx| {
            st_cancel.update(cx, |s, cx| {
                s.modal = None;
                s.create = None;
                cx.notify();
            })
        }))
        .child(if folder_ok {
            btn("local-create-ok", ButtonKind::Primary, Some(IconName::Plus), create_label, cx, move |_, _, cx| {
                create_world(&s_c, &st_c, cx)
            })
            .child(keycap("Ctrl Enter", &c))
            .into_any_element()
        } else {
            btn_disabled("local-create-off", Some(IconName::Plus), create_label, cx).into_any_element()
        });
    let kind = server.kind(cx).map(|k| k.display_name()).unwrap_or_default();
    modal_shell(
        "local-worlds-create",
        680.,
        t(cx, "local-worlds-create"),
        Some(SharedString::from(format!("{} · {kind} {game}", server.name(cx)))),
        None,
        body.into_any_element(),
        footer.into_any_element(),
        st,
        cx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_action_availability() {
        let a = world_actions(false, false, false);
        assert_eq!(a.set_active, Avail::Yes);
        assert_eq!(a.delete, Avail::Yes);
        assert_eq!(a.rename, Avail::Yes);
        let a = world_actions(true, false, false);
        assert_eq!(a.set_active, Avail::NeedsStop, "running: stop → switch → start");
        assert_eq!(a.delete, Avail::NeedsStop);
        assert_eq!(a.restore, Avail::NeedsStop);
        assert_eq!(a.backup, Avail::Yes, "live backups use save-off");
        assert_eq!(a.export, Avail::Yes);
        let a = world_actions(false, true, false);
        assert_eq!(a.set_active, Avail::No);
        assert_eq!(a.delete, Avail::No, "the active world is never deleted");
        let a = world_actions(true, false, true);
        assert_eq!(a.backup, Avail::No, "nothing to back up before generation");
        assert_eq!(a.delete, Avail::Yes, "a pending world is only forgotten");
        assert_eq!(a.open_folder, Avail::No);
        assert_eq!(a.rename, Avail::No);
        assert_eq!(a.set_active, Avail::NeedsStop);
    }

    #[test]
    fn staged_datapack_changes() {
        let mut p = DpPending::default();
        p.toggle("a.zip", true, false);
        assert!(!p.effective("a.zip", true));
        assert_eq!(p.commands(), vec!["datapack disable \"file/a.zip\"".to_owned()]);
        // Back to the server's state: nothing pending.
        p.toggle("a.zip", true, true);
        assert!(p.is_empty());
        // Added while running: reload first, then enable.
        p.added("new.zip");
        p.toggle("b.zip", false, true);
        assert_eq!(
            p.commands(),
            vec![
                "reload".to_owned(),
                "datapack enable \"file/b.zip\"".to_owned(),
                "datapack enable \"file/new.zip\"".to_owned()
            ]
        );
        // Turning a new pack off keeps it staged (the server does not know it yet).
        p.toggle("new.zip", false, false);
        assert_eq!(p.changes.get("new.zip"), Some(&false));
        p.clear();
        assert!(p.is_empty() && p.commands().is_empty());
    }

    #[test]
    fn folder_names_from_world_names() {
        assert_eq!(folder_from_name("Survival 2027", &[]), "survival-2027");
        assert_eq!(folder_from_name("  Mundo   da Família!! ", &[]), "mundo-da-familia");
        assert_eq!(folder_from_name("world", &["World".into()]), "world-2");
        assert_eq!(folder_from_name("world", &["world".into(), "world-2".into()]), "world-3");
        assert_eq!(folder_from_name("!!!", &[]), "world");
        assert_eq!(folder_from_name("plugins", &[]), "world-plugins", "reserved names are prefixed");
        assert!(lw::check_world_folder(&folder_from_name(&"x".repeat(300), &[])).is_ok());
    }

    #[test]
    fn create_world_options_follow_the_version() {
        assert_eq!(level_types("1.21.4")[0].0, "minecraft:normal");
        assert_eq!(level_types("1.16.5")[3].0, "largeBiomes");
        assert!(feature_packs_supported("1.21.4"));
        assert!(!feature_packs_supported("1.19.2"));
        assert!(random_seed().parse::<i64>().is_ok());
    }

    #[test]
    fn rename_moves_dimensions_and_level_name() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        for f in ["old", "old_nether", "old_the_end"] {
            std::fs::create_dir_all(d.join(f)).unwrap();
        }
        std::fs::write(d.join("old").join("level.dat"), b"x").unwrap();
        std::fs::write(d.join("server.properties"), "level-name=old\n").unwrap();
        rename_world(d, "old", "new").unwrap();
        assert!(d.join("new").join("level.dat").is_file());
        assert!(d.join("new_nether").is_dir() && d.join("new_the_end").is_dir());
        assert_eq!(lw::active_level(d).unwrap(), "new");
        assert!(rename_world(d, "new", "../x").is_err());
        std::fs::create_dir_all(d.join("taken")).unwrap();
        assert!(rename_world(d, "new", "taken").is_err());
    }

    #[test]
    fn mock_data_is_consistent() {
        let rows = mock_rows();
        assert_eq!(rows.iter().filter(|r| r.world.active).count(), 1);
        assert!(mock_backups().iter().all(|b| b.world_folder == "world"));
        assert!(mock_library().iter().any(|p| mock_datapacks().iter().any(|d| d.file_name == p.file_name)));
    }
}
