//! New instance modal (prototype frame "Nova instância"): sources list, name, icon, group (with
//! inline creation), sandbox profile, game versions from the Mojang manifest (type filters + search),
//! loader segmented control limited to the loaders that support the version, loader version list
//! (recommended first) and the Java summary. "Import file" parses `.mrpack` / CurseForge zips into a
//! plan preview. Creating runs as a job in the [`JobManager`](crate::services::JobManager).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable as _, Size};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    div, px,
};
use hermes_core::jobs::JobKind;
use hermes_core::{GroupId, LoaderKind, Locale, Localize as _, Message, SandboxProfile};
use hermes_instance::NewInstance;
use hermes_meta::{CachePolicy, LoaderVersion, ManifestVersion, VersionType};
use hermes_platforms::Platform;

use crate::i18n::{I18n, t, ta};
use crate::services::manual::{DownloadsWatcher, POLL_INTERVAL};
use crate::services::{AppModels, JobRequest, Services, user_error, user_error_from};
use crate::theme::colors;
use crate::ui::icon_picker_view::{IconPickerView, icon_art};
use crate::ui::kit::{
    Tone, activatable, banner, check_box, dropdown_menu, dropdown_trigger, field_label, float, format_bytes, radio_dot,
    segmented,
};
use crate::ui::pack_import::icon::PackIdentity;
use crate::ui::pack_import::{self, ImportDeps, ImportPreview, ImportRequest};
use crate::ui::widgets::{ButtonKind, button, icon, icon_button};
use hermes_launch::legacy::mmc::{MmcFound, MmcInstall};

mod bedrock;

/// Where the new instance comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Custom,
    Import,
    /// Instances of an installed MultiMC / Prism Launcher (their instance folders).
    Launcher,
    Platform(Platform),
}

impl Source {
    const ALL: [Source; 7] = [
        Source::Custom,
        Source::Import,
        Source::Launcher,
        Source::Platform(Platform::Modrinth),
        Source::Platform(Platform::CurseForge),
        Source::Platform(Platform::Technic),
        Source::Platform(Platform::Ftb),
    ];

    fn meta(self) -> (IconName, &'static str) {
        match self {
            Source::Custom => (IconName::Box, "newinst-source-custom"),
            Source::Import => (IconName::FileArchive, "newinst-source-import"),
            Source::Launcher => (IconName::FolderInput, "newinst-source-launcher"),
            Source::Platform(Platform::Modrinth) => (IconName::Compass, "newinst-source-modrinth"),
            Source::Platform(Platform::CurseForge) => (IconName::Flame, "newinst-source-curseforge"),
            Source::Platform(Platform::Technic) => (IconName::Hammer, "newinst-source-technic"),
            Source::Platform(Platform::Ftb) => (IconName::Layers, "newinst-source-ftb"),
        }
    }
}

/// Async value.
#[derive(Debug, Clone)]
pub enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(SharedString),
}

impl<T> Load<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Menu {
    Group,
    Sandbox,
    LoaderVersion,
}

/// Callbacks into the shell.
#[derive(Clone)]
pub struct NewInstanceHooks {
    pub close: CloseHook,
    /// Open Discover on the modpack tab of a platform.
    pub discover_modpacks: PlatformHook,
}

pub type CloseHook = Rc<dyn Fn(&mut Window, &mut App)>;
pub type PlatformHook = Rc<dyn Fn(Platform, &mut Window, &mut App)>;

/// Version entry shown in the list.
#[derive(Debug, Clone)]
struct VersionRow {
    id: String,
    kind: VersionType,
    date: String,
}

/// Height of a default (medium) text input, for buttons placed next to one.
const INPUT_HEIGHT: f32 = 32.;

/// Icon of a new instance until the user (or the imported modpack) picks another.
const DEFAULT_ICON: &str = "builtin/grass";

const LOADERS: [LoaderKind; 5] =
    [LoaderKind::Vanilla, LoaderKind::Fabric, LoaderKind::Quilt, LoaderKind::Forge, LoaderKind::NeoForge];

pub struct NewInstanceView {
    focus: FocusHandle,
    hooks: NewInstanceHooks,
    source: Source,
    name: Entity<InputState>,
    name_edited: bool,
    version_search: Entity<InputState>,
    new_group: Entity<InputState>,
    icon: Option<String>,
    groups: Vec<(GroupId, String)>,
    group: Option<GroupId>,
    creating_group: bool,
    sandbox: SandboxProfile,
    menu: Option<Menu>,
    /// Creating a Bedrock Edition shortcut instead of a Java instance.
    bedrock: bool,
    bedrock_target: hermes_core::instance::BedrockTarget,
    /// The world/server list is open.
    bedrock_menu: bool,
    /// Release, Snapshot, Beta, Alpha.
    show_types: [bool; 4],
    manifest: Load<Arc<Vec<VersionRow>>>,
    version: Option<String>,
    loader: LoaderKind,
    loader_versions: HashMap<(String, LoaderKind), Load<Arc<Vec<LoaderVersion>>>>,
    loader_version: Option<String>,
    java_major: HashMap<String, Load<u32>>,
    import: Load<Arc<ImportPreview>>,
    import_path: Option<PathBuf>,
    /// The user picked an icon (otherwise imports use the modpack's own icon).
    icon_edited: bool,
    /// Platform identity of the imported file (icon, source): from Discover or looked up.
    identity: Load<Option<PackIdentity>>,
    /// The modpack icon saved to the icon library (`packs/<platform>-<id>`).
    pack_icon_key: Option<String>,
    /// Blocked files of the preview located in Downloads (index into `manual` → file).
    manual_found: HashMap<usize, PathBuf>,
    /// Watches Downloads while the preview lists blocked files (dropped with the dialog).
    manual_watch: Option<Task<()>>,
    identify_task: Option<Task<()>>,
    icon_task: Option<Task<()>>,
    error: Option<SharedString>,
    icon_picker: Option<Entity<IconPickerView>>,
    placeholders: Option<Locale>,
    /// "MultiMC / Prism": the installation read and the instances ticked for import.
    launcher: Load<Arc<MmcInstall>>,
    launcher_picked: BTreeSet<usize>,
    _subs: Vec<Subscription>,
}

impl NewInstanceView {
    pub fn new(hooks: NewInstanceHooks, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let version_search = cx.new(|cx| InputState::new(window, cx));
        let new_group = cx.new(|cx| InputState::new(window, cx));
        let mut subs = vec![
            cx.subscribe(&name, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.name_edited = true;
                    this.error = None;
                    cx.notify();
                }
            }),
            cx.subscribe(&version_search, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&new_group, window, |this, _, ev: &InputEvent, w, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.commit_new_group(w, cx);
                }
            }),
        ];
        subs.push(cx.observe_global::<I18n>(|_, cx| cx.notify()));
        let sandbox = cx.global::<crate::settings::AppSettings>().config.sandbox.profile;
        let focus = cx.focus_handle();
        let mut this = Self {
            focus,
            hooks,
            source: Source::Custom,
            name,
            name_edited: false,
            version_search,
            new_group,
            icon: Some(DEFAULT_ICON.into()),
            groups: Vec::new(),
            group: None,
            creating_group: false,
            sandbox,
            menu: None,
            bedrock: false,
            bedrock_target: Default::default(),
            bedrock_menu: false,
            show_types: [true, false, false, false],
            manifest: Load::Idle,
            version: None,
            loader: LoaderKind::Vanilla,
            loader_versions: HashMap::new(),
            loader_version: None,
            java_major: HashMap::new(),
            import: Load::Idle,
            import_path: None,
            icon_edited: false,
            identity: Load::Idle,
            pack_icon_key: None,
            manual_found: HashMap::new(),
            manual_watch: None,
            identify_task: None,
            icon_task: None,
            error: None,
            icon_picker: None,
            placeholders: None,
            launcher: Load::Idle,
            launcher_picked: BTreeSet::new(),
            _subs: subs,
        };
        let models = AppModels::get(cx);
        this._subs.push(cx.observe(&models.bedrock, |_, _, cx| cx.notify()));
        this._subs.push(cx.observe(&models.accounts, |_, _, cx| cx.notify()));
        // The Store is only watched while the dialog is open.
        this._subs.push(cx.on_release(|_, cx| {
            AppModels::get(cx).bedrock.update(cx, |b, _| b.stop_watching());
        }));
        this.load_groups(cx);
        this.load_manifest(cx);
        if Self::mock(cx) && std::env::var("HERMES_START_ROUTE").is_ok_and(|r| r == "new-instance/import") {
            // Screenshot of the import preview: 6 blocked files, 4 already in Downloads.
            this.source = Source::Import;
            this.import = Load::Ready(Arc::new(pack_import::mock_preview()));
            this.manual_found = [0, 1, 3, 4].into_iter().map(|i| (i, PathBuf::from(format!("mock-{i}.jar")))).collect();
        }
        if std::env::var("HERMES_START_ROUTE").is_ok_and(|r| r == "new-instance/bedrock") {
            this.select_edition(true, window, cx);
        }
        this
    }

    /// Opens directly on the "Import file" source with a file (drag and drop on the window, or a
    /// modpack downloaded from Discover, whose platform identity is already known).
    pub fn import_file(&mut self, path: PathBuf, identity: Option<PackIdentity>, cx: &mut Context<Self>) {
        self.source = Source::Import;
        self.start_import(path, cx);
        if let Some(i) = identity {
            self.identity = Load::Ready(Some(i));
        }
    }

    fn mock(cx: &App) -> bool {
        Services::get(cx).mock
    }

    fn load_groups(&mut self, cx: &mut Context<Self>) {
        let list = AppModels::get(cx).instances.read(cx);
        self.groups =
            list.groups.iter().filter(|g| !g.id.is_empty()).map(|g| (GroupId(g.id.clone()), g.name.clone())).collect();
    }

    fn load_manifest(&mut self, cx: &mut Context<Self>) {
        if Self::mock(cx) {
            let rows = mock_versions();
            self.version = rows.first().map(|r| r.id.clone());
            self.manifest = Load::Ready(Arc::new(rows));
            self.on_version_changed(cx);
            return;
        }
        self.manifest = Load::Loading;
        let meta = Services::get(cx).meta.clone();
        let task = crate::rt::spawn(cx, async move { meta.manifest(CachePolicy::Normal).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(Ok(m)) => {
                        let rows: Vec<VersionRow> = m
                            .versions
                            .iter()
                            .map(|v: &ManifestVersion| VersionRow {
                                id: v.id.clone(),
                                kind: v.kind,
                                date: v.release_time.get(..10).unwrap_or_default().to_owned(),
                            })
                            .collect();
                        this.version =
                            m.latest_release().map(|v| v.id.clone()).or_else(|| rows.first().map(|r| r.id.clone()));
                        this.manifest = Load::Ready(Arc::new(rows));
                        this.on_version_changed(cx);
                    }
                    Ok(Err(e)) => this.manifest = Load::Failed(cx.global::<I18n>().message(&e.message()).into()),
                    Err(e) => this.manifest = Load::Failed(e.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_version_changed(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.version.clone() else { return };
        self.loader_version = None;
        for loader in LOADERS.into_iter().skip(1) {
            self.load_loader_versions(version.clone(), loader, cx);
        }
        self.load_java(version, cx);
        self.pick_default_loader_version();
        cx.notify();
    }

    fn load_loader_versions(&mut self, game: String, loader: LoaderKind, cx: &mut Context<Self>) {
        let key = (game.clone(), loader);
        if self.loader_versions.contains_key(&key) {
            return;
        }
        if Self::mock(cx) {
            self.loader_versions.insert(key, Load::Ready(Arc::new(mock_loader_versions(&game, loader))));
            return;
        }
        self.loader_versions.insert(key.clone(), Load::Loading);
        let meta = Services::get(cx).meta.clone();
        let task = crate::rt::spawn(cx, async move { meta.loader_versions(loader, &game, CachePolicy::Normal).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                let v = match r {
                    Ok(Ok(v)) => Load::Ready(Arc::new(sort_recommended_first(v))),
                    Ok(Err(e)) => Load::Failed(cx.global::<I18n>().message(&e.message()).into()),
                    Err(e) => Load::Failed(e.to_string().into()),
                };
                this.loader_versions.insert(key, v);
                this.pick_default_loader_version();
                cx.notify();
            });
        })
        .detach();
    }

    fn load_java(&mut self, game: String, cx: &mut Context<Self>) {
        if self.java_major.contains_key(&game) {
            return;
        }
        if Self::mock(cx) {
            self.java_major.insert(game.clone(), Load::Ready(guess_java(&game)));
            return;
        }
        self.java_major.insert(game.clone(), Load::Loading);
        let meta = Services::get(cx).meta.clone();
        let id = game.clone();
        let task = crate::rt::spawn(cx, async move {
            let v = meta.version_json_by_id(&id, CachePolicy::Normal).await?;
            Ok::<u32, hermes_meta::MetaError>(hermes_meta::required_java_major(&v))
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                let v = match r {
                    Ok(Ok(m)) => Load::Ready(m),
                    // Fall back to the static table of hermes-java.
                    _ => Load::Ready(guess_java(&game)),
                };
                this.java_major.insert(game, v);
                cx.notify();
            });
        })
        .detach();
    }

    fn current_loader_versions(&self) -> Option<&Load<Arc<Vec<LoaderVersion>>>> {
        let v = self.version.clone()?;
        self.loader_versions.get(&(v, self.loader))
    }

    fn loader_supported(&self, loader: LoaderKind) -> Option<bool> {
        if loader == LoaderKind::Vanilla {
            return Some(true);
        }
        let v = self.version.clone()?;
        match self.loader_versions.get(&(v, loader))? {
            Load::Ready(list) => Some(!list.is_empty()),
            Load::Failed(_) => Some(false),
            _ => None,
        }
    }

    fn pick_default_loader_version(&mut self) {
        if self.loader_supported(self.loader) == Some(false) {
            self.loader = LoaderKind::Vanilla;
        }
        if let Some(Load::Ready(list)) = self.current_loader_versions() {
            let keep = self.loader_version.as_ref().is_some_and(|lv| list.iter().any(|l| &l.version == lv));
            if !keep {
                self.loader_version = list.first().map(|l| l.version.clone());
            }
        } else {
            self.loader_version = None;
        }
    }

    fn select_source(&mut self, s: Source, window: &mut Window, cx: &mut Context<Self>) {
        if let Source::Platform(p) = s {
            (self.hooks.discover_modpacks)(p, window, cx);
            return;
        }
        self.source = s;
        self.error = None;
        self.menu = None;
        // First visit: read the launcher installed in its default place, if any.
        if s == Source::Launcher
            && matches!(self.launcher, Load::Idle)
            && let Some(dir) = default_launcher_dirs().into_iter().find(|d| d.is_dir())
        {
            self.scan_launcher(dir, cx);
        }
        cx.notify();
    }

    fn choose_launcher_folder(&mut self, cx: &mut Context<Self>) {
        let title = t(cx, "newinst-launcher-dialog-title").to_string();
        cx.spawn(async move |this, cx| {
            let mut dlg = rfd::AsyncFileDialog::new().set_title(title);
            if let Some(d) = default_launcher_dirs().into_iter().find(|d| d.is_dir()) {
                dlg = dlg.set_directory(d);
            }
            let Some(f) = dlg.pick_folder().await else { return };
            let path = f.path().to_path_buf();
            let _ = this.update(cx, |this, cx| this.scan_launcher(path, cx));
        })
        .detach();
    }

    /// Lists the instances of the MultiMC/Prism installation at `dir` (all ticked).
    fn scan_launcher(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.launcher = Load::Loading;
        self.launcher_picked.clear();
        self.error = None;
        let task = crate::rt::spawn_blocking(cx, move || hermes_launch::legacy::mmc::find_mmc_instances(&dir));
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.launcher = match r {
                    Ok(Ok(install)) => {
                        this.launcher_picked = (0..install.instances.len()).collect();
                        Load::Ready(Arc::new(install))
                    }
                    Ok(Err(e)) => Load::Failed(cx.global::<I18n>().message(&e.message()).into()),
                    Err(e) => Load::Failed(e.to_string().into()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn effective_name(&self, cx: &App) -> String {
        let typed = self.name.read(cx).value().trim().to_string();
        if !typed.is_empty() {
            return typed;
        }
        match (&self.source, self.import.ready()) {
            (Source::Import, Some(p)) => p.name.clone(),
            _ => {
                let v = self.version.clone().unwrap_or_default();
                if self.loader == LoaderKind::Vanilla { v } else { format!("{} {v}", self.loader.display_name()) }
            }
        }
    }

    fn cancel_new_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_group.update(cx, |s, cx| s.set_value("", window, cx));
        self.creating_group = false;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn commit_new_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_group.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.creating_group = false;
            cx.notify();
            return;
        }
        self.new_group.update(cx, |s, cx| s.set_value("", window, cx));
        self.creating_group = false;
        if Self::mock(cx) {
            let id = GroupId(name.to_lowercase().replace(' ', "-"));
            self.groups.push((id.clone(), name));
            self.group = Some(id);
            cx.notify();
            return;
        }
        let repo = Services::get(cx).repo.clone();
        let task = crate::rt::spawn_blocking(cx, move || repo.create_group(&name).map(|id| (id, name)));
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(Ok((id, name))) => {
                        this.groups.push((id.clone(), name));
                        this.group = Some(id);
                        AppModels::get(cx).instances.update(cx, |l, cx| l.refresh(cx));
                    }
                    Ok(Err(e)) => this.error = Some(cx.global::<I18n>().message(&e.message()).into()),
                    Err(e) => this.error = Some(e.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_import_file(&mut self, cx: &mut Context<Self>) {
        let title = t(cx, "newinst-import-dialog-title").to_string();
        let filter_name = t(cx, "newinst-import-filter").to_string();
        cx.spawn(async move |this, cx| {
            let picked = rfd::AsyncFileDialog::new()
                .set_title(title)
                .add_filter(filter_name, &["mrpack", "zip"])
                .pick_file()
                .await;
            if let Some(f) = picked {
                let path = f.path().to_path_buf();
                let _ = this.update(cx, |this, cx| this.start_import(path, cx));
            }
        })
        .detach();
    }

    fn start_import(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.import = Load::Loading;
        self.import_path = Some(path.clone());
        self.error = None;
        self.identity = Load::Idle;
        self.identify_task = None;
        self.icon_task = None;
        self.manual_found.clear();
        self.manual_watch = None;
        if let Some(key) = self.pack_icon_key.take()
            && !self.icon_edited
            && self.icon.as_deref() == Some(key.as_str())
        {
            self.icon = Some(DEFAULT_ICON.into());
        }
        let http = Services::get(cx).http.clone();
        let task = crate::rt::spawn(cx, async move { pack_import::preview(http, path).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.import = match r {
                    Ok(Ok(p)) => Load::Ready(Arc::new(p)),
                    Ok(Err(e)) => Load::Failed(cx.global::<I18n>().message(&e.message()).into()),
                    Err(e) => Load::Failed(e.to_string().into()),
                };
                this.after_preview(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Preview ready: watch Downloads for its blocked files and find the modpack's icon.
    fn after_preview(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.import.ready().cloned() else { return };
        if Self::mock(cx) {
            return;
        }
        if !preview.manual.is_empty() {
            self.start_manual_watch(preview.clone(), cx);
        }
        if preview.kind == pack_import::ImportKind::Prism {
            return;
        }
        match self.identity.clone() {
            Load::Ready(identity) => self.fetch_pack_icon(identity, cx),
            _ => {
                let Some(path) = self.import_path.clone() else { return };
                self.identity = Load::Loading;
                let http = Services::get(cx).http.clone();
                let (kind, name) = (preview.kind, preview.name.clone());
                let task =
                    crate::rt::spawn(cx, async move { pack_import::icon::identify(http, path, kind, name).await });
                self.identify_task = Some(cx.spawn(async move |this, cx| {
                    let identity = task.await.ok().flatten();
                    let _ = this.update(cx, |this, cx| {
                        this.identity = Load::Ready(identity.clone());
                        this.fetch_pack_icon(identity, cx);
                        cx.notify();
                    });
                }));
            }
        }
    }

    /// Saves the modpack's logo to the "Modpacks" icon library and shows it (unless the user
    /// already picked an icon).
    fn fetch_pack_icon(&mut self, identity: Option<PackIdentity>, cx: &mut Context<Self>) {
        let Some(icon) = identity.and_then(|i| i.icon) else { return };
        let services = Services::get(cx);
        let (http, icons) = (services.http.clone(), services.icons.clone());
        let task = crate::rt::spawn(cx, async move { pack_import::icon::fetch(&http, icons, &icon).await });
        self.icon_task = Some(cx.spawn(async move |this, cx| {
            let key = task.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                if let Some(key) = key {
                    if !this.icon_edited {
                        this.icon = Some(key.clone());
                    }
                    this.pack_icon_key = Some(key);
                    cx.notify();
                }
            });
        }));
    }

    /// Looks for the preview's blocked files in Downloads (and next to the pack file) while the
    /// dialog is open: a full scan first, then the Downloads watcher's incremental polls.
    fn start_manual_watch(&mut self, preview: Arc<ImportPreview>, cx: &mut Context<Self>) {
        let dirs = pack_import::manual_dirs_for(self.import_path.as_deref());
        if dirs.is_empty() {
            return;
        }
        let watcher = Arc::new(Mutex::new(DownloadsWatcher::new()));
        self.manual_watch = Some(cx.spawn(async move |this, cx| {
            let mut full = true;
            loop {
                let pass = this.update(cx, |this, cx| {
                    let (manual, known, dirs, watcher) =
                        (preview.clone(), this.manual_found.clone(), dirs.clone(), watcher.clone());
                    crate::rt::spawn_blocking(cx, move || {
                        if full {
                            return pack_import::scan_manual(&manual.manual, &known, &dirs, None);
                        }
                        let mut w = watcher.lock().unwrap_or_else(|p| p.into_inner());
                        pack_import::scan_manual(&manual.manual, &known, &dirs, Some(&mut w))
                    })
                });
                let Ok(pass) = pass else { break };
                let Ok(found) = pass.await else { break };
                let alive = this.update(cx, |this, cx| {
                    if this.manual_found != found {
                        this.manual_found = found;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
                full = false;
                cx.background_executor().timer(POLL_INTERVAL).await;
            }
        }));
    }

    fn can_create(&self, cx: &App) -> bool {
        if self.bedrock {
            return Self::bedrock_installed(cx);
        }
        match self.source {
            Source::Custom => {
                self.version.is_some() && (self.loader == LoaderKind::Vanilla || self.loader_version.is_some())
            }
            Source::Import => matches!(self.import, Load::Ready(ref p) if p.supported),
            Source::Launcher => matches!(self.launcher, Load::Ready(_)) && !self.launcher_picked.is_empty(),
            Source::Platform(_) => false,
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_create(cx) {
            return;
        }
        if self.source == Source::Launcher {
            self.import_launcher_instances(window, cx);
            return;
        }
        let name = if self.bedrock { self.bedrock_name(cx) } else { self.effective_name(cx) };
        let name = match hermes_instance::repo::validate_name(&name) {
            Ok(n) => n,
            Err(e) => {
                self.error = Some(cx.global::<I18n>().message(&e.message()).into());
                cx.notify();
                return;
            }
        };
        if Self::mock(cx) {
            (self.hooks.close)(window, cx);
            return;
        }
        if self.bedrock {
            self.create_bedrock(name, window, cx);
            return;
        }
        let services = Services::get(cx);
        let repo = services.repo.clone();
        let http = services.http.clone();
        let parallel = cx.global::<crate::settings::AppSettings>().config.downloads.max_parallel;
        let sandbox = self.sandbox;
        let title = Message::new("newinst-job-create").arg("name", name.clone());
        let on_done = move |_id: String, cx: &mut App| {
            AppModels::get(cx).instances.update(cx, |l, cx| l.refresh(cx));
        };
        match self.source {
            Source::Custom => {
                let spec = NewInstance {
                    name,
                    group: self.group.clone(),
                    icon: self.icon.clone(),
                    game_version: self.version.clone().unwrap_or_default(),
                    loader: self.loader,
                    loader_version: (self.loader != LoaderKind::Vanilla).then(|| self.loader_version.clone()).flatten(),
                    source: None,
                };
                AppModels::get(cx).jobs.update(cx, |jobs, cx| {
                    jobs.submit(
                        JobRequest::new(JobKind::InstallInstance, title),
                        move |ctx| {
                            let repo = repo.clone();
                            let spec = spec.clone();
                            async move {
                                let id = tokio::task::spawn_blocking(move || {
                                    let mut li = repo.create(spec)?;
                                    li.config.sandbox.profile = sandbox;
                                    repo.save(&li.config)?;
                                    Ok::<_, hermes_instance::InstanceError>(li.id.as_str().to_owned())
                                })
                                .await
                                .map_err(crate::services::errors::internal_error)?
                                .map_err(|e| user_error(&e))?;
                                ctx.bind_instance(&id);
                                Ok(id)
                            }
                        },
                        on_done,
                        cx,
                    );
                });
            }
            Source::Import => {
                let (Some(path), Some(preview)) = (self.import_path.clone(), self.import.ready().cloned()) else {
                    return;
                };
                let deps = ImportDeps { repo, icons: services.icons.clone(), http, parallel };
                let req = ImportRequest {
                    path,
                    preview,
                    name,
                    group: self.group.clone(),
                    // The user's pick, else the modpack icon (found now or by the job).
                    icon: if self.icon_edited { self.icon.clone() } else { self.pack_icon_key.clone() },
                    identity: match &self.identity {
                        Load::Ready(i) => Some(i.clone().unwrap_or(PackIdentity { icon: None, source: None })),
                        _ => None,
                    },
                    sandbox,
                    found: self.manual_found.iter().map(|(i, p)| (*i, p.clone())).collect(),
                };
                AppModels::get(cx).jobs.update(cx, |jobs, cx| {
                    jobs.submit(
                        JobRequest::new(JobKind::ImportPack, title),
                        move |ctx| {
                            let (deps, req) = (deps.clone(), req.clone());
                            async move {
                                pack_import::install(deps, req, ctx).await.map_err(|e| {
                                    user_error_from(Message::new("newinst-import-failed"), e.message(), e.to_string())
                                })
                            }
                        },
                        on_done,
                        cx,
                    );
                });
            }
            Source::Launcher | Source::Platform(_) => return,
        }
        (self.hooks.close)(window, cx);
    }

    /// One import job per ticked instance: each copies the instance folder (game directory and
    /// jar mods) into a new Hermes instance; the source launcher's files are only read.
    fn import_launcher_instances(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Load::Ready(install) = &self.launcher else { return };
        if Self::mock(cx) {
            (self.hooks.close)(window, cx);
            return;
        }
        let picked: Vec<MmcFound> =
            self.launcher_picked.iter().filter_map(|&i| install.instances.get(i).cloned()).collect();
        let repo = Services::get(cx).repo.clone();
        for found in picked {
            let opts = hermes_launch::legacy::mmc::MmcImportOptions {
                name: Some(found.name.clone()),
                group: self.group.clone(),
                icon: None,
                sandbox: Some(self.sandbox),
            };
            let title = Message::new("newinst-job-create").arg("name", found.name.clone());
            let repo = repo.clone();
            AppModels::get(cx).jobs.update(cx, |jobs, cx| {
                jobs.submit(
                    JobRequest::new(JobKind::ImportPack, title),
                    move |ctx| {
                        let (repo, opts, dir) = (repo.clone(), opts.clone(), found.dir.clone());
                        async move {
                            ctx.stage(hermes_core::Stage::Custom("overrides".into()));
                            let imported = tokio::task::spawn_blocking(move || {
                                hermes_launch::legacy::mmc::import_mmc_dir(&repo, &dir, &opts)
                            })
                            .await
                            .map_err(crate::services::errors::internal_error)?
                            .map_err(|e| {
                                user_error_from(Message::new("newinst-import-failed"), e.message(), e.to_string())
                            })?;
                            ctx.bind_instance(imported.id.as_str());
                            Ok(imported.id.as_str().to_owned())
                        }
                    },
                    |_id: String, cx: &mut App| AppModels::get(cx).instances.update(cx, |l, cx| l.refresh(cx)),
                    cx,
                );
            });
        }
        (self.hooks.close)(window, cx);
    }

    fn open_icon_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let me2 = me.clone();
        let current = self.icon.clone();
        let picker = cx.new(|cx| {
            IconPickerView::new(
                None,
                current,
                None,
                Rc::new(move |key, _, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.icon = key;
                        this.icon_edited = true;
                        this.icon_picker = None;
                        cx.notify();
                    });
                }),
                Rc::new(move |_, cx| {
                    let _ = me2.update(cx, |this, cx| {
                        this.icon_picker = None;
                        cx.notify();
                    });
                }),
                window,
                cx,
            )
        });
        self.icon_picker = Some(picker);
        cx.notify();
    }

    fn sync_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = cx.global::<I18n>().locale();
        if self.placeholders == Some(locale) {
            return;
        }
        self.placeholders = Some(locale);
        let a = t(cx, if self.bedrock { "bedrock-name-placeholder" } else { "newinst-name-placeholder" });
        let b = t(cx, "newinst-version-search");
        let c = t(cx, "newinst-group-new-placeholder");
        self.name.update(cx, |s, cx| s.set_placeholder(a, window, cx));
        self.version_search.update(cx, |s, cx| s.set_placeholder(b, window, cx));
        self.new_group.update(cx, |s, cx| s.set_placeholder(c, window, cx));
    }

    // ------------------------------------------------------------------ render

    fn render_sources(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let items: Vec<AnyElement> = Source::ALL
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let (glyph, id) = s.meta();
                let active = s == self.source;
                let el = div()
                    .id(("newinst-source", i))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(36.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .cursor_pointer()
                    .when(active, |d| d.bg(c.accent_soft).font_weight(FontWeight::SEMIBOLD))
                    .when(!active, |d| d.text_color(c.muted).hover(move |s| s.bg(c.surface2)))
                    .child(icon(glyph, 16., if active { c.accent } else { c.muted }))
                    .child(div().flex_1().truncate().child(t(cx, id)))
                    .when(matches!(s, Source::Platform(_)), |d| d.child(icon(IconName::ArrowUpRight, 13., c.subtle)));
                activatable(el, cx, move |this, w, cx| this.select_source(s, w, cx)).into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(210.))
            .gap(px(2.))
            .p(px(14.))
            .bg(c.rail)
            .border_r_1()
            .border_color(c.border)
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::BOLD)
                    .pb(px(16.))
                    .pt(px(6.))
                    .child(t(cx, "newinst-title")),
            )
            .when(hermes_bedrock::is_supported(), |d| {
                let options = vec![("Java".into(), !self.bedrock, true), ("Bedrock".into(), self.bedrock, true)];
                d.child(crate::ui::widgets::section_label(t(cx, "bedrock-edition"), &c).pb(px(6.))).child(
                    segmented("newinst-edition", options, true, cx, |this, i, w, cx| {
                        this.select_edition(i == 1, w, cx)
                    })
                    .mb(px(12.)),
                )
            })
            .child(crate::ui::widgets::section_label(t(cx, "newinst-sources"), &c).pb(px(6.)))
            .map(|d| if self.bedrock { d.child(self.render_bedrock_source(cx)) } else { d.children(items) })
            .into_any_element()
    }

    fn render_header_fields(&self, cx: &mut Context<Self>) -> AnyElement {
        self.render_fields(true, cx)
    }

    /// Icon, name, group and sandbox; without `identity` only group and sandbox (several
    /// instances at once).
    fn render_fields(&self, identity: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let group_label: SharedString = match &self.group {
            Some(g) => self.groups.iter().find(|(id, _)| id == g).map(|(_, n)| n.clone()).unwrap_or_default().into(),
            None => t(cx, "newinst-group-none"),
        };
        let sandbox_label = t(cx, sandbox_label_id(self.sandbox));
        let icon_el = icon_art(self.icon.as_deref(), "new-instance", 64., 14., cx);
        let group_field = div()
            .relative()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(field_label(t(cx, "newinst-group"), &c))
            .map(|d| {
                if self.creating_group {
                    // Enter creates, Esc cancels (before the modal's own Esc closes the dialog).
                    d.child(
                        div()
                            .id("newinst-group-new")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .on_key_down(cx.listener(|this, ev: &gpui_kit::KeyDownEvent, w, cx| {
                                if ev.keystroke.key == "escape" {
                                    cx.stop_propagation();
                                    this.cancel_new_group(w, cx);
                                }
                            }))
                            .child(div().flex_1().child(Input::new(&self.new_group).with_size(Size::Medium)))
                            .child(
                                // Same height and radius as the input (32 px, 8 px).
                                icon_button("newinst-group-ok", IconName::Check, INPUT_HEIGHT, true, cx)
                                    .tooltip({
                                        let tip = t(cx, "newinst-group-create-tip");
                                        move |w, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                        }
                                    })
                                    .on_click(cx.listener(|this, _, w, cx| this.commit_new_group(w, cx))),
                            ),
                    )
                } else {
                    d.child(dropdown_trigger(
                        "newinst-group",
                        Some(IconName::Folder),
                        group_label,
                        self.menu == Some(Menu::Group),
                        cx,
                        |this, _, cx| {
                            this.menu = if this.menu == Some(Menu::Group) { None } else { Some(Menu::Group) };
                            cx.notify();
                        },
                    ))
                }
            })
            .when(self.menu == Some(Menu::Group), |d| {
                let mut items = vec![(t(cx, "newinst-group-none"), self.group.is_none())];
                items.extend(
                    self.groups.iter().map(|(id, n)| (SharedString::from(n.clone()), Some(id) == self.group.as_ref())),
                );
                items.push((t(cx, "newinst-group-create"), false));
                let n_groups = self.groups.len();
                d.child(float(
                    dropdown_menu("newinst-group-items", items, cx, move |this, i, w, cx| {
                        this.menu = None;
                        if i == 0 {
                            this.group = None;
                        } else if i <= n_groups {
                            this.group = this.groups.get(i - 1).map(|g| g.0.clone());
                        } else {
                            this.creating_group = true;
                            let input = this.new_group.clone();
                            w.defer(cx, move |w, cx| input.update(cx, |s, cx| s.focus(w, cx)));
                        }
                        cx.notify();
                    })
                    .top(px(60.)),
                ))
            });
        let sandbox_field = div()
            .relative()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(field_label(t(cx, "newinst-sandbox"), &c))
            .child(dropdown_trigger(
                "newinst-sandbox",
                Some(IconName::Shield),
                sandbox_label,
                self.menu == Some(Menu::Sandbox),
                cx,
                |this, _, cx| {
                    this.menu = if this.menu == Some(Menu::Sandbox) { None } else { Some(Menu::Sandbox) };
                    cx.notify();
                },
            ))
            .when(self.menu == Some(Menu::Sandbox), |d| {
                let profiles = [SandboxProfile::Strict, SandboxProfile::Balanced, SandboxProfile::Off];
                let items = profiles.iter().map(|p| (t(cx, sandbox_label_id(*p)), *p == self.sandbox)).collect();
                d.child(float(
                    dropdown_menu("newinst-sandbox-items", items, cx, move |this, i, _, cx| {
                        this.sandbox = profiles[i];
                        this.menu = None;
                        cx.notify();
                    })
                    .top(px(60.)),
                ))
            });
        if !identity {
            return div().flex().gap(px(12.)).child(group_field).child(sandbox_field).into_any_element();
        }
        let name_field = div()
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(6.))
            .child(field_label(t(cx, "newinst-name"), &c))
            .child(Input::new(&self.name));
        // Bedrock has no sandbox profile, so name and group share a row and the cards below fit.
        let fields = if self.bedrock {
            div().flex().flex_1().gap(px(12.)).child(name_field).child(group_field.flex_none().w(px(180.)))
        } else {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(12.))
                .child(name_field.flex_none())
                .child(div().flex().gap(px(12.)).child(group_field).child(sandbox_field))
        };
        div()
            .flex()
            .gap(px(18.))
            .child(
                div().flex().flex_col().items_center().gap(px(6.)).child(icon_el).child(activatable(
                    div()
                        .id("newinst-icon-change")
                        .px(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(gpui_kit::transparent_black())
                        .text_size(px(12.))
                        .text_color(c.accent)
                        .cursor_pointer()
                        .child(t(cx, "newinst-icon-change")),
                    cx,
                    |this, w, cx| this.open_icon_picker(w, cx),
                )),
            )
            .child(fields)
            .into_any_element()
    }

    fn render_versions(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let type_ids =
            ["newinst-filter-release", "newinst-filter-snapshot", "newinst-filter-beta", "newinst-filter-alpha"];
        let filters: Vec<AnyElement> = type_ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let on = self.show_types[i];
                activatable(
                    div()
                        .id(("newinst-type", i))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(gpui_kit::transparent_black())
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(if on { c.text } else { c.muted })
                        .child(check_box(on, &c))
                        .child(t(cx, id)),
                    cx,
                    move |this, _, cx| {
                        this.show_types[i] = !this.show_types[i];
                        cx.notify();
                    },
                )
                .into_any_element()
            })
            .collect();
        let query = self.version_search.read(cx).value().to_lowercase();
        let list: AnyElement = match &self.manifest {
            Load::Ready(rows) => {
                let types = [VersionType::Release, VersionType::Snapshot, VersionType::OldBeta, VersionType::OldAlpha];
                let rows: Vec<VersionRow> = rows
                    .iter()
                    .filter(|r| {
                        let idx = types.iter().position(|t| *t == r.kind);
                        idx.is_some_and(|i| self.show_types[i]) || (r.kind == VersionType::Other && self.show_types[1])
                    })
                    .filter(|r| query.is_empty() || r.id.to_lowercase().contains(&query))
                    .take(400)
                    .cloned()
                    .collect();
                if rows.is_empty() {
                    div().p(px(16.)).text_color(c.muted).child(t(cx, "newinst-version-empty")).into_any_element()
                } else {
                    let locale = cx.global::<I18n>().locale();
                    div()
                        .flex()
                        .flex_col()
                        .children(rows.into_iter().enumerate().map(|(i, r)| {
                            let active = self.version.as_deref() == Some(r.id.as_str());
                            let id = r.id.clone();
                            let kind_label = cx.global::<I18n>().message(&r.kind.label());
                            let el = div()
                                .id(("newinst-version", i))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .h(px(36.))
                                .px(px(12.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(gpui_kit::transparent_black())
                                .cursor_pointer()
                                .when(active, |d| d.bg(c.accent_soft))
                                .when(!active, |d| d.hover(move |s| s.bg(c.surface2)))
                                .child(radio_dot(active, &c))
                                .child(
                                    div()
                                        .flex_1()
                                        .truncate()
                                        .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                                        .child(r.id.clone()),
                                )
                                .child(div().w(px(110.)).text_size(px(12.)).text_color(c.muted).child(kind_label))
                                .child(
                                    div()
                                        .w(px(80.))
                                        .text_size(px(12.))
                                        .text_color(c.subtle)
                                        .child(format_date(&r.date, locale)),
                                );
                            activatable(el, cx, move |this, _, cx| {
                                this.version = Some(id.clone());
                                this.on_version_changed(cx);
                            })
                        }))
                        .into_any_element()
                }
            }
            Load::Failed(msg) => banner(Tone::Danger, msg.clone(), None, &c).m(px(8.)).into_any_element(),
            _ => div().p(px(16.)).text_color(c.muted).child(t(cx, "newinst-version-loading")).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().flex_1().child(field_label(t(cx, "newinst-game-version"), &c)))
                    .children(filters),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(10.))
                    .bg(c.bg)
                    .border_1()
                    .border_color(c.border)
                    .p(px(6.))
                    .gap(px(4.))
                    .child(Input::new(&self.version_search).prefix(icon(IconName::Search, 15., c.muted)))
                    .child(div().id("newinst-version-list").h(px(190.)).overflow_y_scroll().child(list)),
            )
            .into_any_element()
    }

    fn render_loader(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let options: Vec<(SharedString, bool, bool)> = LOADERS
            .iter()
            .map(|l| {
                let label: SharedString = match l {
                    LoaderKind::Vanilla => t(cx, "newinst-loader-none"),
                    other => other.display_name().into(),
                };
                (label, *l == self.loader, self.loader_supported(*l) == Some(true))
            })
            .collect();
        let seg = segmented("newinst-loader", options, true, cx, |this, i, _, cx| {
            this.loader = LOADERS[i];
            this.loader_version = None;
            this.pick_default_loader_version();
            this.menu = None;
            cx.notify();
        });
        let loader_field: AnyElement = if self.loader == LoaderKind::Vanilla {
            div()
                .flex()
                .items_center()
                .h(px(36.))
                .px(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(c.border)
                .text_color(c.muted)
                .child(t(cx, "newinst-loader-vanilla-note"))
                .into_any_element()
        } else {
            match self.current_loader_versions() {
                Some(Load::Ready(list)) => {
                    let label: SharedString = self
                        .loader_version
                        .as_ref()
                        .map(|v| loader_version_label(v, list, cx))
                        .unwrap_or_else(|| t(cx, "newinst-loader-version-none"));
                    let list = list.clone();
                    div()
                        .relative()
                        .child(dropdown_trigger(
                            "newinst-loader-version",
                            None,
                            label,
                            self.menu == Some(Menu::LoaderVersion),
                            cx,
                            |this, _, cx| {
                                this.menu = if this.menu == Some(Menu::LoaderVersion) {
                                    None
                                } else {
                                    Some(Menu::LoaderVersion)
                                };
                                cx.notify();
                            },
                        ))
                        .when(self.menu == Some(Menu::LoaderVersion), |d| {
                            let items = list
                                .iter()
                                .take(200)
                                .map(|l| {
                                    (
                                        loader_version_label(&l.version, &list, cx),
                                        Some(&l.version) == self.loader_version.as_ref(),
                                    )
                                })
                                .collect();
                            let list2 = list.clone();
                            d.child(float(
                                dropdown_menu("newinst-loader-items", items, cx, move |this, i, _, cx| {
                                    this.loader_version = list2.get(i).map(|l| l.version.clone());
                                    this.menu = None;
                                    cx.notify();
                                })
                                .top(auto_top()),
                            ))
                        })
                        .into_any_element()
                }
                Some(Load::Failed(m)) => banner(Tone::Danger, m.clone(), None, &c).into_any_element(),
                _ => div()
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .text_color(c.muted)
                    .child(t(cx, "newinst-loader-loading"))
                    .into_any_element(),
            }
        };
        let java: SharedString = match self.version.as_ref().and_then(|v| self.java_major.get(v)) {
            Some(Load::Ready(m)) => ta(cx, "newinst-java-auto", crate::args![("major", *m as i64)]),
            _ => t(cx, "newinst-java-detecting"),
        };
        let loader_title: SharedString = if self.loader == LoaderKind::Vanilla {
            t(cx, "newinst-loader-version")
        } else {
            ta(cx, "newinst-loader-version-of", crate::args![("loader", self.loader.display_name())])
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(field_label(t(cx, "newinst-mod-loader"), &c))
            .child(seg)
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(field_label(loader_title, &c))
                            .child(loader_field),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(field_label(t(cx, "newinst-java"), &c))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .h(px(36.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .bg(c.bg)
                                    .border_1()
                                    .border_color(c.border)
                                    .child(icon(IconName::Coffee, 15., c.muted))
                                    .child(div().flex_1().truncate().child(java)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_import(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        // Once a pack is loaded the drop zone shrinks to one row, so the plan (and its list of
        // blocked files) fits without scrolling.
        let compact = matches!(self.import, Load::Ready(_));
        let choose = activatable(
            button(
                "newinst-import-choose",
                if compact { ButtonKind::Secondary } else { ButtonKind::Primary },
                Some(IconName::FolderOpen),
                t(cx, "newinst-import-choose"),
                compact,
                cx,
            )
            .when(!compact, |b| b.border_1().border_color(gpui_kit::transparent_black())),
            cx,
            |this, _, cx| this.choose_import_file(cx),
        );
        let picker = div()
            .id("newinst-import-drop")
            .flex()
            .items_center()
            .rounded(px(12.))
            .border_1()
            .border_dashed()
            .border_color(c.border_strong)
            .bg(c.bg)
            .drag_over::<gpui_kit::ExternalPaths>(move |s, _, _, _| s.border_color(c.accent).bg(c.accent_soft))
            .on_drop(cx.listener(|this, paths: &gpui_kit::ExternalPaths, _, cx| {
                if let Some(p) = paths.paths().first() {
                    this.start_import(p.clone(), cx);
                }
            }))
            .map(|d| {
                if compact {
                    d.gap(px(10.))
                        .px(px(12.))
                        .py(px(8.))
                        .child(icon(IconName::FileArchive, 18., c.accent))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(c.muted)
                                .child(t(cx, "newinst-import-drop")),
                        )
                        .child(choose)
                } else {
                    d.flex_col()
                        .gap(px(8.))
                        .p(px(20.))
                        .child(icon(IconName::FileArchive, 26., c.accent))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "newinst-import-drop")))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "newinst-import-formats")))
                        .child(choose)
                }
            });
        let body: AnyElement = match &self.import {
            Load::Idle => div().into_any_element(),
            Load::Loading => div().text_color(c.muted).child(t(cx, "newinst-import-reading")).into_any_element(),
            Load::Failed(m) => banner(Tone::Danger, m.clone(), None, &c).into_any_element(),
            Load::Ready(p) => self.render_plan(p, cx),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.render_header_fields(cx))
            .child(picker)
            .child(body)
            .into_any_element()
    }

    fn render_launcher(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let choose = activatable(
            button(
                "newinst-launcher-choose",
                ButtonKind::Secondary,
                Some(IconName::FolderOpen),
                t(cx, "newinst-launcher-choose"),
                true,
                cx,
            ),
            cx,
            |this, _, cx| this.choose_launcher_folder(cx),
        );
        let (path, count): (Option<String>, usize) = match &self.launcher {
            Load::Ready(i) => (Some(i.instances_dir.display().to_string()), i.instances.len()),
            _ => (None, 0),
        };
        let picker = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(12.))
            .border_1()
            .border_dashed()
            .border_color(c.border_strong)
            .bg(c.bg)
            .child(icon(IconName::FolderInput, 18., c.accent))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div().font_weight(FontWeight::MEDIUM).text_size(px(13.)).child(t(cx, "newinst-launcher-title")),
                    )
                    .child(div().truncate().text_size(px(12.)).text_color(c.muted).child(match &path {
                        Some(p) => SharedString::from(p.clone()),
                        None => t(cx, "newinst-launcher-hint"),
                    })),
            )
            .child(choose);
        let body: AnyElement = match &self.launcher {
            Load::Idle => div()
                .text_size(px(12.))
                .text_color(c.muted)
                .child(t(cx, "newinst-launcher-none-found"))
                .into_any_element(),
            Load::Loading => div().text_color(c.muted).child(t(cx, "newinst-launcher-reading")).into_any_element(),
            Load::Failed(m) => banner(Tone::Danger, m.clone(), None, &c).into_any_element(),
            Load::Ready(install) => {
                let all = self.launcher_picked.len() == count;
                let rows: Vec<AnyElement> = install
                    .instances
                    .iter()
                    .enumerate()
                    .map(|(i, inst)| {
                        let on = self.launcher_picked.contains(&i);
                        let mut detail = inst
                            .game_version
                            .clone()
                            .unwrap_or_else(|| t(cx, "newinst-launcher-unknown-version").to_string());
                        if inst.loader != LoaderKind::Vanilla {
                            detail.push_str(&format!(" · {}", inst.loader.display_name()));
                            if let Some(v) = &inst.loader_version {
                                detail.push_str(&format!(" {v}"));
                            }
                        }
                        let row = div()
                            .id(("newinst-launcher-row", i))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(12.))
                            .py(px(8.))
                            .border_b_1()
                            .border_color(c.border)
                            .cursor_pointer()
                            .hover(move |s| s.bg(c.surface2))
                            .child(checkbox(on, &c))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(inst.name.clone()))
                                    .child(div().truncate().text_size(px(12.)).text_color(c.muted).child(detail)),
                            )
                            .when_some(inst.group.clone(), |d, g| {
                                d.child(crate::ui::kit::pill(SharedString::from(g), c.muted, c.surface2))
                            });
                        activatable(row, cx, move |this, _, cx| {
                            if !this.launcher_picked.remove(&i) {
                                this.launcher_picked.insert(i);
                            }
                            cx.notify();
                        })
                        .into_any_element()
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(div().flex_1().text_size(px(12.)).text_color(c.muted).child(ta(
                                cx,
                                "newinst-launcher-count",
                                crate::args![("picked", self.launcher_picked.len() as u64), ("count", count as u64)],
                            )))
                            .child(activatable(
                                div()
                                    .id("newinst-launcher-all")
                                    .px(px(4.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(gpui_kit::transparent_black())
                                    .text_size(px(12.))
                                    .text_color(c.accent)
                                    .cursor_pointer()
                                    .child(t(cx, if all { "newinst-launcher-none" } else { "newinst-launcher-all" })),
                                cx,
                                move |this, _, cx| {
                                    this.launcher_picked = if all { BTreeSet::new() } else { (0..count).collect() };
                                    cx.notify();
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("newinst-launcher-list")
                            .flex()
                            .flex_col()
                            .max_h(px(300.))
                            .overflow_y_scroll()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(c.border)
                            .bg(c.bg)
                            .children(rows),
                    )
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.render_fields(false, cx))
            .child(picker)
            .child(body)
            .into_any_element()
    }

    fn render_plan(&self, p: &ImportPreview, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let stat = |label: SharedString, value: String| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(2.))
                .p(px(12.))
                .rounded(px(10.))
                .bg(c.bg)
                .border_1()
                .border_color(c.border)
                .child(div().text_size(px(18.)).font_weight(FontWeight::BOLD).child(value))
                .child(div().text_size(px(12.)).text_color(c.muted).child(label))
        };
        let loader = if p.loader == LoaderKind::Vanilla {
            p.game_version.clone()
        } else {
            format!("{} · {} {}", p.game_version, p.loader.display_name(), p.loader_version.clone().unwrap_or_default())
        };
        let i18n = cx.global::<I18n>();
        let warnings: Vec<SharedString> = p.warnings.iter().map(|m| SharedString::from(i18n.message(m))).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div().flex().items_center().gap(px(10.)).child(icon(IconName::Package, 18., c.accent)).child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(p.name.clone()))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(format!(
                            "{} · {}",
                            t(cx, p.format_id()),
                            loader
                        ))),
                ),
            )
            .when(!p.supported, |d| d.child(banner(Tone::Warning, t(cx, "newinst-import-unsupported"), None, &c)))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(stat(t(cx, "newinst-plan-downloads"), p.downloads.to_string()))
                    .child(stat(t(cx, "newinst-plan-overrides"), p.overrides.to_string()))
                    .child(stat(t(cx, "newinst-plan-manual"), p.manual.len().to_string()))
                    .child(stat(t(cx, "newinst-plan-size"), format_bytes(p.bytes, cx))),
            )
            .when(!p.manual.is_empty(), |d| d.child(self.render_manual(p, cx)))
            .children(warnings.into_iter().map(|w| banner(Tone::Info, w, None, &c)))
            .into_any_element()
    }

    /// Blocked files of the pack: a counter, then one row per file with its live state (found in
    /// Downloads or still missing, with its download page). The list scrolls on its own.
    fn render_manual(&self, p: &ImportPreview, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let total = p.manual.len();
        let found = (0..total).filter(|i| self.manual_found.contains_key(i)).count();
        let all_found = found == total;
        let note: SharedString = if all_found {
            ta(cx, "newinst-plan-manual-all-found", crate::args![("count", total as i64)])
        } else {
            ta(cx, "newinst-plan-manual-note", crate::args![("count", total as i64)])
        };
        let counter = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(c.muted)
            .child(
                div().font_weight(FontWeight::SEMIBOLD).text_color(if all_found { c.success } else { c.text }).child(
                    ta(cx, "newinst-plan-manual-found", crate::args![("found", found as i64), ("count", total as i64)]),
                ),
            )
            .child(div().flex_1())
            .when(self.manual_watch.is_some() && !all_found, |d| {
                d.child(crate::ui::widgets::spinner(12., c.muted)).child(t(cx, "newinst-manual-watching"))
            });
        let rows: Vec<AnyElement> = p
            .manual
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let is_found = self.manual_found.contains_key(&i);
                let url = m.page_url.clone();
                let file_name: SharedString = m.file_name.clone().into();
                let tip = file_name.clone();
                div()
                    .id(("newinst-manual", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .h(px(40.))
                    .px(px(12.))
                    .when(i > 0, |d| d.border_t_1().border_color(c.border))
                    .child(if is_found {
                        icon(IconName::CircleCheck, 15., c.success)
                    } else {
                        icon(IconName::Clock, 15., c.warning)
                    })
                    .child(
                        div()
                            .id(("newinst-manual-name", i))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
                            .child(file_name),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(if is_found { c.success } else { c.muted })
                            .child(if is_found {
                                t(cx, "newinst-manual-status-found")
                            } else {
                                t(cx, "newinst-manual-status-missing")
                            }),
                    )
                    .when(!is_found && url.starts_with("https://"), |d| {
                        d.child(
                            button(
                                ("newinst-manual-open", i),
                                ButtonKind::Ghost,
                                Some(IconName::ExternalLink),
                                t(cx, "newinst-manual-download"),
                                true,
                                cx,
                            )
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(banner(if all_found { Tone::Success } else { Tone::Warning }, note, None, &c))
            .child(counter)
            .child(
                div()
                    .id("newinst-manual-list")
                    .flex()
                    .flex_col()
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(c.border)
                    .bg(c.bg)
                    .children(rows),
            )
            .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let can = self.can_create(cx);
        let note: SharedString = match self.source {
            _ if self.bedrock => t(cx, "bedrock-footer"),
            Source::Import => t(cx, "newinst-footer-import"),
            Source::Launcher => t(cx, "newinst-footer-launcher"),
            _ => t(cx, "newinst-footer-shared"),
        };
        let create_label = if self.source == Source::Launcher {
            ta(cx, "newinst-launcher-import", crate::args![("count", self.launcher_picked.len() as u64)])
        } else {
            t(cx, "newinst-create")
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(22.))
            .py(px(14.))
            .border_t_1()
            .border_color(c.border)
            .child(icon(IconName::Info, 15., c.muted))
            .child(div().flex_1().min_w_0().text_size(px(12.)).text_color(c.muted).child(note))
            .child(activatable(
                button("newinst-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), false, cx)
                    .border_1()
                    .border_color(gpui_kit::transparent_black()),
                cx,
                |this, w, cx| (this.hooks.close)(w, cx),
            ))
            .child({
                let b = button("newinst-create", ButtonKind::Primary, Some(IconName::Check), create_label, false, cx)
                    .border_1()
                    .border_color(gpui_kit::transparent_black());
                if can {
                    activatable(b, cx, |this, w, cx| this.create(w, cx)).into_any_element()
                } else {
                    b.opacity(0.5).cursor_default().into_any_element()
                }
            })
            .into_any_element()
    }
}

/// Where MultiMC-family launchers keep their data by default (Prism, PolyMC). MultiMC itself is
/// portable: its folder is wherever the user unpacked it, so it has to be picked.
fn default_launcher_dirs() -> Vec<PathBuf> {
    let names = ["PrismLauncher", "PolyMC"];
    let base: Option<PathBuf> = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    };
    let mut out: Vec<PathBuf> = base.map(|b| names.iter().map(|n| b.join(n)).collect()).unwrap_or_default();
    // Flatpak Prism on Linux.
    if cfg!(target_os = "linux")
        && let Some(h) = std::env::var_os("HOME")
    {
        out.push(PathBuf::from(h).join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"));
    }
    out
}

/// Small checkbox for list rows.
fn checkbox(on: bool, c: &crate::theme::Palette) -> gpui_kit::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(4.))
        .border_1()
        .border_color(if on { c.accent } else { c.border_strong })
        .when(on, |d| d.bg(c.accent).child(icon(IconName::Check, 11., c.accent_fg)))
}

/// Java major for a game version when its version JSON is unavailable (offline / mock).
pub fn guess_java(game: &str) -> u32 {
    let mut it = game.split(['.', '-']);
    let (Some("1"), Some(minor)) = (it.next(), it.next().and_then(|m| m.parse::<u32>().ok())) else {
        // Snapshots and the new year-based versions target the newest LTS.
        return 21;
    };
    let patch = it.next().and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
    match (minor, patch) {
        (21.., _) | (20, 5..) => 21,
        (18..=20, _) => 17,
        (17, _) => 16,
        _ => 8,
    }
}

fn auto_top() -> gpui_kit::Pixels {
    px(40.)
}

fn sandbox_label_id(p: SandboxProfile) -> &'static str {
    match p {
        SandboxProfile::Strict => "newinst-sandbox-strict",
        SandboxProfile::Balanced => "newinst-sandbox-balanced",
        SandboxProfile::Off => "newinst-sandbox-off",
    }
}

pub(crate) fn loader_version_label(v: &str, list: &[LoaderVersion], cx: &App) -> SharedString {
    let lv = list.iter().find(|l| l.version == v);
    let tag = match lv {
        Some(l) if l.recommended => Some(t(cx, "newinst-loader-recommended")),
        Some(l) if l.latest => Some(t(cx, "newinst-loader-latest")),
        Some(l) if !l.stable => Some(t(cx, "newinst-loader-unstable")),
        _ => None,
    };
    match tag {
        Some(tag) => format!("{v}  ·  {tag}").into(),
        None => v.to_string().into(),
    }
}

/// Recommended first, then stable, keeping the newest-first order inside each bucket.
pub fn sort_recommended_first(mut v: Vec<LoaderVersion>) -> Vec<LoaderVersion> {
    let any_recommended = v.iter().any(|l| l.recommended);
    v.sort_by_key(|l| if any_recommended { (!l.recommended, !l.stable) } else { (false, !l.stable) });
    v
}

/// `2026-11-04` → `04/11/2026` (pt-BR) or `11/04/2026` (en-US).
pub fn format_date(iso: &str, locale: Locale) -> String {
    let parts: Vec<&str> = iso.split('-').collect();
    if parts.len() != 3 {
        return iso.to_owned();
    }
    match locale {
        Locale::PtBr => format!("{}/{}/{}", parts[2], parts[1], parts[0]),
        Locale::EnUs => format!("{}/{}/{}", parts[1], parts[2], parts[0]),
    }
}

fn mock_versions() -> Vec<VersionRow> {
    [
        ("1.21.4", VersionType::Release, "2024-12-03"),
        ("1.21.3", VersionType::Release, "2024-10-23"),
        ("24w46a", VersionType::Snapshot, "2024-11-13"),
        ("1.21.1", VersionType::Release, "2024-08-08"),
        ("1.20.1", VersionType::Release, "2023-06-12"),
        ("1.16.5", VersionType::Release, "2021-01-15"),
        ("b1.7.3", VersionType::OldBeta, "2011-07-08"),
        ("a1.2.6", VersionType::OldAlpha, "2010-12-03"),
    ]
    .into_iter()
    .map(|(id, kind, date)| VersionRow { id: id.into(), kind, date: date.into() })
    .collect()
}

pub(crate) fn mock_loader_versions(game: &str, loader: LoaderKind) -> Vec<LoaderVersion> {
    let lv = |v: &str, rec: bool| LoaderVersion {
        version: v.into(),
        maven_version: v.into(),
        stable: true,
        recommended: rec,
        latest: false,
    };
    match loader {
        LoaderKind::Fabric => vec![lv("0.16.9", false), lv("0.16.8", false)],
        LoaderKind::Quilt => vec![lv("0.27.1", false)],
        LoaderKind::Forge if game.starts_with("1.2") => vec![lv("52.0.40", false), lv("52.0.28", true)],
        LoaderKind::NeoForge if game.starts_with("1.21") => vec![lv("21.1.77", false)],
        _ => Vec::new(),
    }
    .into_iter()
    .collect::<Vec<_>>()
    .pipe(sort_recommended_first)
}

trait Pipe: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> Pipe for T {}

impl Focusable for NewInstanceView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for NewInstanceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_placeholders(window, cx);
        let c = colors(cx);
        let sources = self.render_sources(cx);
        let body: AnyElement = match self.source {
            _ if self.bedrock => self.render_bedrock(cx),
            Source::Import => self.render_import(cx),
            Source::Launcher => self.render_launcher(cx),
            _ => div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(self.render_header_fields(cx))
                .child(self.render_versions(cx))
                .child(self.render_loader(cx))
                .into_any_element(),
        };
        let footer = self.render_footer(cx);
        let error = self.error.clone();
        let picker = self.icon_picker.clone();
        let hooks = self.hooks.clone();
        div()
            .id("new-instance-scrim")
            .absolute()
            .inset_0()
            .bg(c.overlay)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .track_focus(&self.focus)
            .on_click(move |_, w, cx| (hooks.close)(w, cx))
            .child(
                div()
                    .id("new-instance")
                    .occlude()
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if this.menu.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .flex()
                    .w(px(840.))
                    .h(px(660.))
                    .max_h_full()
                    .rounded(px(14.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border_strong)
                    .overflow_hidden()
                    .child(sources)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .id("new-instance-body")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .px(px(22.))
                                    .py(px(20.))
                                    .child(body)
                                    .when_some(error, |d, e| d.child(banner(Tone::Danger, e, None, &c).mt(px(12.)))),
                            )
                            .child(footer),
                    ),
            )
            .when_some(picker, |d, p| d.child(p))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lv(v: &str, stable: bool, rec: bool) -> LoaderVersion {
        LoaderVersion { version: v.into(), maven_version: v.into(), stable, recommended: rec, latest: false }
    }

    #[test]
    fn recommended_then_stable_first() {
        let v = sort_recommended_first(vec![lv("3", true, false), lv("2", true, true), lv("1-beta", false, false)]);
        assert_eq!(v.iter().map(|l| l.version.as_str()).collect::<Vec<_>>(), ["2", "3", "1-beta"]);
        let v = sort_recommended_first(vec![lv("3-beta", false, false), lv("2", true, false)]);
        assert_eq!(v[0].version, "2");
    }

    #[test]
    fn dates_follow_locale() {
        assert_eq!(format_date("2026-11-04", Locale::PtBr), "04/11/2026");
        assert_eq!(format_date("2026-11-04", Locale::EnUs), "11/04/2026");
        assert_eq!(format_date("bad", Locale::EnUs), "bad");
    }

    #[test]
    fn java_guess() {
        assert_eq!(guess_java("1.21.1"), 21);
        assert_eq!(guess_java("1.20.4"), 17);
        assert_eq!(guess_java("1.20.6"), 21);
        assert_eq!(guess_java("1.16.5"), 8);
        assert_eq!(guess_java("24w46a"), 21);
    }

    #[test]
    fn mock_data_has_releases() {
        assert!(mock_versions().iter().any(|v| v.kind == VersionType::Release));
        assert!(mock_loader_versions("1.20.1", LoaderKind::Forge)[0].recommended);
    }
}
