//! Discover (prototype frame "Descobrir"): source segmented control (Modrinth / CurseForge / Technic /
//! FTB), project type tabs, debounced search, sort, filters sidebar (game version, loader,
//! categories, environment, hide installed), result list with remote icons, install button states
//! (Install / Downloading x% / Installed) and an "Installing into <instance>" context card that
//! locks the version and loader filters. Mods install with their required Modrinth/CurseForge
//! dependencies (hash verified, `hermes.lock` updated; CurseForge files with third-party downloads
//! disabled are picked up from the Downloads folder or reported with a link to their page);
//! modpacks are downloaded and handed to the new-instance
//! import flow. A detail panel shows the project description and its versions.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, Subscription, Task,
    WeakEntity, Window, div, img, px,
};
use hermes_core::jobs::{JobId, JobKind, JobState};
use hermes_core::{LoaderKind, Locale, Localize as _, Message};
use hermes_meta::CachePolicy;
use hermes_platforms::curseforge::{CurseForgeClient, CurseForgeConfig};
use hermes_platforms::ftb::FtbClient;
use hermes_platforms::technic::TechnicClient;
use hermes_platforms::{
    ContentProvider, Platform, ProjectDetails, ProjectType, ProjectVersion, SearchQuery, SearchSort, VersionFilter,
};

use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::services::{AppModels, JobRequest, Services, user_error, user_error_from};
use crate::theme::colors;
use crate::ui::content_install::{self, InstallTarget};
use crate::ui::kit::{
    Tone, activatable, banner, checkbox, dropdown_menu, dropdown_trigger, float, format_count, pill, segmented,
    tab_strip,
};
use crate::ui::new_instance_view::Load;
use crate::ui::remote_image::remote_image;
use crate::ui::technic_install::{self, TechnicDeps, TechnicDetails, TechnicRequest};
use crate::ui::widgets::{ButtonKind, button, icon, icon_button, progress_bar, section_label};

const PAGE: u32 = 20;
const DEBOUNCE: Duration = Duration::from_millis(350);
/// Height of the search row's controls (search field, refresh button, sort dropdown).
const CONTROL_HEIGHT: f32 = 36.;

const PLATFORMS: [Platform; 4] = [Platform::Modrinth, Platform::CurseForge, Platform::Technic, Platform::Ftb];
const TYPES: [ProjectType; 5] =
    [ProjectType::Modpack, ProjectType::Mod, ProjectType::ResourcePack, ProjectType::Shader, ProjectType::DataPack];
const SORTS: [SearchSort; 5] =
    [SearchSort::Relevance, SearchSort::Downloads, SearchSort::Follows, SearchSort::Newest, SearchSort::Updated];
const LOADERS: [Option<LoaderKind>; 5] =
    [None, Some(LoaderKind::Fabric), Some(LoaderKind::Quilt), Some(LoaderKind::Forge), Some(LoaderKind::NeoForge)];

/// Instance the content goes into (filters locked to it).
#[derive(Debug, Clone)]
pub struct InstanceContext {
    pub id: String,
    pub name: String,
    pub game_version: String,
    pub loader: LoaderKind,
    pub dir: Option<PathBuf>,
    /// Data packs: the world they go into ("Browse data packs" in the Worlds tab). Without one, a
    /// data pack is saved to the instance's data-pack library only.
    pub world: Option<WorldTarget>,
}

/// Where a content install goes: the instance, plus the world for data packs.
fn install_scope(ctx: &InstanceContext) -> String {
    match &ctx.world {
        Some(w) => format!("{}/{}", ctx.id, w.folder),
        None => ctx.id.clone(),
    }
}

/// A world of the target instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldTarget {
    /// Folder name in `saves/`.
    pub folder: String,
    /// Display name (`level.dat`).
    pub name: String,
}

/// A result row, whatever the platform.
#[derive(Debug, Clone)]
pub struct Row {
    pub platform: Platform,
    pub id: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub icon_url: Option<String>,
    pub downloads: Option<u64>,
    pub updated: Option<String>,
    pub categories: Vec<String>,
    pub page_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Menu {
    Sort,
    GameVersion,
    InstallTarget(usize),
}

struct Detail {
    row: Row,
    project: Load<Arc<ProjectDetails>>,
    versions: Load<Arc<Vec<ProjectVersion>>>,
    /// Technic: platform details + Solder builds.
    technic: Load<Arc<TechnicDetails>>,
    /// Technic: Solder build picked in the version list (`None` = recommended).
    build: Option<String>,
}

pub struct DiscoverState {
    app: WeakEntity<HermesApp>,
    platform: Platform,
    ptype: ProjectType,
    query: Entity<InputState>,
    sort: SearchSort,
    menu: Option<Menu>,
    game_version: Option<String>,
    loader: Option<LoaderKind>,
    categories: BTreeSet<String>,
    category_list: HashMap<ProjectType, Load<Arc<Vec<String>>>>,
    show_all_categories: bool,
    client_only: bool,
    hide_installed: bool,
    context: Option<InstanceContext>,
    installed: HashSet<String>,
    releases: Load<Arc<Vec<String>>>,
    results: Load<Arc<Vec<Row>>>,
    total: Option<u64>,
    offset: u32,
    loading_more: bool,
    /// Install jobs by (target scope, project id): finishing in one instance must not mark the
    /// project installed in another (see [`install_scope`]).
    installs: HashMap<(String, String), JobId>,
    /// Failed installs by (scope the install was started from, project id).
    failed: HashMap<(String, String), SharedString>,
    detail: Option<Detail>,
    search_task: Option<Task<()>>,
    debounce: Option<Task<()>>,
    placeholder: Option<(Locale, Platform)>,
    _subs: Vec<Subscription>,
}

fn curseforge_enabled() -> bool {
    CurseForgeConfig::from_env().api_key.is_some()
}

fn type_label_id(t: ProjectType) -> &'static str {
    match t {
        ProjectType::Modpack => "discover-type-modpacks",
        ProjectType::Mod => "discover-type-mods",
        ProjectType::ResourcePack => "discover-type-resourcepacks",
        ProjectType::Shader => "discover-type-shaders",
        ProjectType::DataPack => "discover-type-datapacks",
    }
}

fn sort_label_id(s: SearchSort) -> &'static str {
    match s {
        SearchSort::Relevance => "discover-sort-relevance",
        SearchSort::Downloads => "discover-sort-downloads",
        SearchSort::Follows => "discover-sort-follows",
        SearchSort::Newest => "discover-sort-newest",
        SearchSort::Updated => "discover-sort-updated",
    }
}

/// Technic and FTB only list modpacks.
fn platform_types(p: Platform) -> &'static [ProjectType] {
    match p {
        Platform::Modrinth | Platform::CurseForge => &TYPES,
        Platform::Technic | Platform::Ftb => &TYPES[..1],
    }
}

/// `"2026-12-01T…"` → whole days before now.
pub fn days_since(iso: &str) -> Option<i64> {
    let ts = time::OffsetDateTime::parse(iso, &time::format_description::well_known::Rfc3339).ok()?;
    Some((time::OffsetDateTime::now_utc() - ts).whole_days().max(0))
}

/// `"world-generation"` → `"World generation"` (category slugs are platform data, not UI text).
pub fn humanize_slug(s: &str) -> String {
    let s = s.replace(['-', '_'], " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

impl DiscoverState {
    pub fn new(app: WeakEntity<HermesApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx));
        let subs = vec![
            cx.subscribe(&query, |this, _, ev: &InputEvent, cx| match ev {
                InputEvent::Change => this.schedule_search(cx),
                InputEvent::PressEnter { .. } => this.search(false, cx),
                _ => {}
            }),
            cx.observe_global::<I18n>(|_, cx| cx.notify()),
            cx.observe(&AppModels::get(cx).content, |this, _, cx| this.refresh_installed(cx)),
        ];
        let mut this = Self {
            app,
            platform: Platform::Modrinth,
            ptype: ProjectType::Mod,
            query,
            sort: SearchSort::Relevance,
            menu: None,
            game_version: None,
            loader: None,
            categories: BTreeSet::new(),
            category_list: HashMap::new(),
            show_all_categories: false,
            client_only: true,
            hide_installed: false,
            context: None,
            installed: HashSet::new(),
            releases: Load::Idle,
            results: Load::Idle,
            total: None,
            offset: 0,
            loading_more: false,
            installs: HashMap::new(),
            failed: HashMap::new(),
            detail: None,
            search_task: None,
            debounce: None,
            placeholder: None,
            _subs: subs,
        };
        this.load_releases(cx);
        this.apply_start_env();
        this.search(false, cx);
        if let Some(row) = this.start_detail_row() {
            this.open_detail(row, cx);
        }
        this
    }

    /// Screenshot helper: `HERMES_START_DISCOVER=<technic|ftb>[/<slug or id>]` picks the source (and
    /// opens a pack's details).
    fn apply_start_env(&mut self) {
        let raw = std::env::var("HERMES_START_DISCOVER").unwrap_or_default();
        let platform = match raw.split('/').next().unwrap_or("") {
            "technic" => Platform::Technic,
            "ftb" => Platform::Ftb,
            "curseforge" => Platform::CurseForge,
            _ => return,
        };
        self.platform = platform;
        self.ptype = ProjectType::Modpack;
    }

    fn start_detail_row(&self) -> Option<Row> {
        let raw = std::env::var("HERMES_START_DISCOVER").ok()?;
        let (_, id) = raw.split_once('/')?;
        Some(Row {
            platform: self.platform,
            id: id.to_owned(),
            title: humanize_slug(id),
            author: String::new(),
            description: String::new(),
            icon_url: None,
            downloads: None,
            updated: None,
            categories: Vec::new(),
            page_url: (self.platform == Platform::Ftb)
                .then(|| id.parse().ok().map(|n| hermes_platforms::ftb::website_url(n, None)))
                .flatten(),
        })
    }

    fn mock(cx: &App) -> bool {
        Services::get(cx).mock
    }

    /// Locks the filters to an instance ("Installing into …"); `None` clears it.
    pub fn set_context(&mut self, ctx: Option<InstanceContext>, cx: &mut Context<Self>) {
        self.installed.clear();
        if let Some(c) = &ctx {
            self.game_version = Some(c.game_version.clone());
            self.loader = (c.loader != LoaderKind::Vanilla).then_some(c.loader);
            if self.ptype == ProjectType::Modpack {
                self.ptype = ProjectType::Mod;
            }
            if c.world.is_some() {
                self.ptype = ProjectType::DataPack;
            }
            // Technic and FTB only list modpacks: instance content comes from Modrinth/CurseForge.
            if !platform_types(self.platform).contains(&self.ptype) {
                self.platform = Platform::Modrinth;
            }
            if c.dir.is_none() && Self::mock(cx) {
                self.installed.insert("AANobbMI".into());
            }
        } else {
            self.game_version = None;
            self.loader = None;
        }
        self.context = ctx;
        self.refresh_installed(cx);
        self.search(false, cx);
    }

    /// Re-reads the target instance's installed projects ("Installed" badges, "Hide installed").
    /// Also runs whenever that instance's content revision moves (an install finished, files were
    /// removed in the Content tab...).
    fn refresh_installed(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.context.as_ref().and_then(|c| c.dir.clone()) else { return };
        let read_dir = dir.clone();
        let task = crate::rt::spawn_blocking(cx, move || content_install::installed_projects(&read_dir));
        cx.spawn(async move |this, cx| {
            if let Ok(set) = task.await {
                let _ = this.update(cx, |this, cx| {
                    // The target may have changed while reading: never show another instance's set.
                    if this.context.as_ref().and_then(|c| c.dir.as_ref()) != Some(&dir) {
                        return;
                    }
                    this.installed = set;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn set_platform_and_type(
        &mut self,
        platform: Option<Platform>,
        ptype: Option<ProjectType>,
        cx: &mut Context<Self>,
    ) {
        if let Some(p) = platform {
            self.platform = p;
        }
        if let Some(t) = ptype {
            self.ptype = t;
        }
        if !platform_types(self.platform).contains(&self.ptype) {
            self.ptype = ProjectType::Modpack;
        }
        if self.ptype == ProjectType::Modpack && self.context.is_some() {
            self.context = None;
            self.game_version = None;
            self.loader = None;
        }
        self.categories.clear();
        self.search(false, cx);
    }

    fn load_releases(&mut self, cx: &mut Context<Self>) {
        if Self::mock(cx) {
            self.releases = Load::Ready(Arc::new(
                ["1.21.4", "1.21.1", "1.20.1", "1.19.2", "1.18.2", "1.16.5", "1.12.2"].map(String::from).to_vec(),
            ));
            return;
        }
        self.releases = Load::Loading;
        let meta = Services::get(cx).meta.clone();
        let task = crate::rt::spawn(cx, async move { meta.manifest(CachePolicy::Normal).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.releases = match r {
                    Ok(Ok(m)) => Load::Ready(Arc::new(
                        m.filter(&[hermes_meta::VersionType::Release]).map(|v| v.id.clone()).take(60).collect(),
                    )),
                    _ => Load::Failed(SharedString::default()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn load_categories(&mut self, cx: &mut Context<Self>) {
        if self.platform != Platform::Modrinth || self.category_list.contains_key(&self.ptype) {
            return;
        }
        let ptype = self.ptype;
        if Self::mock(cx) {
            let list =
                ["optimization", "utility", "technology", "adventure", "decoration", "library", "magic", "storage"];
            self.category_list.insert(ptype, Load::Ready(Arc::new(list.map(String::from).to_vec())));
            return;
        }
        self.category_list.insert(ptype, Load::Loading);
        let client = Services::get(cx).modrinth.clone();
        let task = crate::rt::spawn(cx, async move { client.categories().await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                let v = match r {
                    Ok(Ok(all)) => {
                        let slug = ptype.modrinth_slug();
                        let mut names: Vec<String> = all
                            .into_iter()
                            .filter(|c| c.project_type == slug && c.header == "categories")
                            .map(|c| c.name)
                            .collect();
                        names.sort();
                        names.dedup();
                        Load::Ready(Arc::new(names))
                    }
                    _ => Load::Failed(SharedString::default()),
                };
                this.category_list.insert(ptype, v);
                cx.notify();
            });
        })
        .detach();
    }

    fn schedule_search(&mut self, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(DEBOUNCE);
        self.debounce = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| this.search(false, cx));
        }));
    }

    fn query_for(&self, offset: u32, cx: &App) -> SearchQuery {
        SearchQuery {
            text: self.query.read(cx).value().trim().to_string(),
            project_type: self.ptype,
            game_version: self.game_version.clone(),
            loader: if self.ptype == ProjectType::Mod || self.ptype == ProjectType::Modpack {
                self.loader
            } else {
                None
            },
            categories: self.categories.iter().cloned().collect(),
            client_side: self.client_only,
            sort: self.sort,
            offset,
            limit: PAGE,
        }
    }

    /// "Refresh": runs the current search again from the first page, retries a category list that
    /// failed to load and re-reads what the target instance has installed.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if matches!(self.results, Load::Loading) {
            return;
        }
        if matches!(self.category_list.get(&self.ptype), Some(Load::Failed(_))) {
            self.category_list.remove(&self.ptype);
        }
        self.refresh_installed(cx);
        self.search(false, cx);
    }

    /// Runs the search (`more` = next page appended).
    fn search(&mut self, more: bool, cx: &mut Context<Self>) {
        self.debounce = None;
        self.load_categories(cx);
        let offset = if more { self.offset + PAGE } else { 0 };
        if !more {
            self.results = Load::Loading;
            self.total = None;
        } else {
            self.loading_more = true;
        }
        if Self::mock(cx) {
            let rows = mock_rows(self.platform, self.ptype, &self.query.read(cx).value().to_lowercase());
            self.total = Some(if rows.is_empty() { 0 } else { 12_483 });
            self.results = Load::Ready(Arc::new(rows));
            self.loading_more = false;
            cx.notify();
            return;
        }
        if self.platform == Platform::CurseForge && !curseforge_enabled() {
            self.results = Load::Ready(Arc::new(Vec::new()));
            self.total = Some(0);
            cx.notify();
            return;
        }
        let q = self.query_for(offset, cx);
        let http = Services::get(cx).http.clone();
        let modrinth = Services::get(cx).modrinth.clone();
        let platform = self.platform;
        let task = crate::rt::spawn(cx, async move { run_search(platform, q, http, modrinth).await });
        self.search_task = Some(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.loading_more = false;
                match r {
                    Ok(Ok((rows, total))) => {
                        this.total = total;
                        this.offset = offset;
                        let rows = if more {
                            let mut all: Vec<Row> =
                                this.results.ready().map(|r| r.as_ref().clone()).unwrap_or_default();
                            all.extend(rows);
                            all
                        } else {
                            rows
                        };
                        this.results = Load::Ready(Arc::new(rows));
                    }
                    Ok(Err(e)) => this.results = Load::Failed(cx.global::<I18n>().message(&e.message()).into()),
                    Err(e) => this.results = Load::Failed(e.to_string().into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn provider(&self, cx: &App) -> Option<Arc<dyn ContentProvider>> {
        self.provider_for(self.platform, cx)
    }

    fn provider_for(&self, platform: Platform, cx: &App) -> Option<Arc<dyn ContentProvider>> {
        let s = Services::get(cx);
        match platform {
            Platform::Modrinth => Some(s.modrinth.clone() as Arc<dyn ContentProvider>),
            Platform::CurseForge if curseforge_enabled() => {
                Some(Arc::new(CurseForgeClient::new(s.http.clone(), CurseForgeConfig::from_env())))
            }
            _ => None,
        }
    }

    fn open_detail(&mut self, row: Row, cx: &mut Context<Self>) {
        let mut d = Detail {
            row: row.clone(),
            project: Load::Loading,
            versions: Load::Loading,
            technic: Load::Idle,
            build: None,
        };
        if Self::mock(cx) {
            let (p, v) = mock_detail(&row);
            d.project = Load::Ready(Arc::new(p));
            d.versions = Load::Ready(Arc::new(v));
            if row.platform == Platform::Technic {
                d.technic = Load::Ready(Arc::new(mock_technic(&row)));
            }
            self.detail = Some(d);
            cx.notify();
            return;
        }
        if matches!(row.platform, Platform::Technic | Platform::Ftb) {
            self.open_pack_detail(d, cx);
            return;
        }
        let provider = if Self::mock(cx) { None } else { self.provider(cx) };
        let Some(provider) = provider else {
            d.project = Load::Failed(t(cx, "discover-detail-unavailable"));
            d.versions = Load::Ready(Arc::new(Vec::new()));
            self.detail = Some(d);
            cx.notify();
            return;
        };
        self.detail = Some(d);
        let filter = VersionFilter {
            game_version: self.game_version.clone(),
            loader: if self.ptype == ProjectType::Mod { self.loader } else { None },
        };
        let id = row.id.clone();
        let task = crate::rt::spawn(cx, async move {
            let p = provider.project(&id).await;
            let v = provider.versions(&id, &filter).await;
            (p, v)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(d) = this.detail.as_mut().filter(|d| d.row.id == row.id) else { return };
                let i18n = cx.global::<I18n>();
                match r {
                    Ok((p, v)) => {
                        d.project = match p {
                            Ok(p) => Load::Ready(Arc::new(p)),
                            Err(e) => Load::Failed(i18n.message(&e.message()).into()),
                        };
                        d.versions = match v {
                            Ok(v) => Load::Ready(Arc::new(v)),
                            Err(e) => Load::Failed(i18n.message(&e.message()).into()),
                        };
                    }
                    Err(e) => d.project = Load::Failed(e.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Key of a project in [`Self::installs`]/[`Self::failed`] for the current target: modpacks
    /// create new instances (no scope), content goes into the context instance (and world).
    fn key(&self, id: &str) -> (String, String) {
        let scope = match (&self.context, self.ptype) {
            (Some(ctx), t) if t != ProjectType::Modpack => install_scope(ctx),
            _ => String::new(),
        };
        (scope, id.to_owned())
    }

    /// Install state of a row: `None` = not installed; `Some(None)` = installed; `Some(Some(f))` = in progress.
    fn install_state(&self, row: &Row, cx: &App) -> InstallState {
        if self.context.is_some() && self.installed.contains(&row.id) {
            return InstallState::Installed;
        }
        let key = self.key(&row.id);
        if let Some(e) = self.failed.get(&key) {
            return InstallState::Failed(e.clone());
        }
        let jobs = AppModels::get(cx).jobs.read(cx);
        if self.context.is_none() && self.ptype != ProjectType::Modpack {
            // No target selected: the project can go into any instance, so a finished install never
            // shows as "Installed"; one still running into some instance shows its progress.
            return self
                .installs
                .iter()
                .filter(|((_, id), _)| *id == row.id)
                .filter_map(|(_, job)| jobs.get(*job))
                .find(|j| !matches!(j.state, JobState::Succeeded | JobState::Failed { .. } | JobState::Cancelled))
                .map_or(InstallState::Idle, |j| InstallState::Downloading(j.fraction()));
        }
        if let Some(job) = self.installs.get(&key) {
            return match jobs.get(*job).map(|j| j.state.clone()) {
                Some(JobState::Succeeded) => {
                    if self.ptype == ProjectType::Modpack {
                        InstallState::Idle
                    } else {
                        InstallState::Installed
                    }
                }
                Some(JobState::Failed { .. }) | Some(JobState::Cancelled) | None => InstallState::Idle,
                Some(_) => InstallState::Downloading(jobs.get(*job).and_then(|j| j.fraction())),
            };
        }
        InstallState::Idle
    }

    fn install(&mut self, row: Row, target: Option<InstanceContext>, cx: &mut Context<Self>) {
        self.menu = None;
        self.failed.remove(&self.key(&row.id));
        if Self::mock(cx) {
            self.installed.insert(row.id.clone());
            if self.ptype != ProjectType::Modpack
                && let Some(ctx) = target.or_else(|| self.context.clone())
            {
                match (self.ptype, &ctx.world) {
                    (ProjectType::DataPack, Some(w)) => mock_install_datapack(&ctx.id, w, &row.title, cx),
                    _ => mock_install(&ctx.id, &ctx.name, &row.title, &row.author, self.ptype, cx),
                }
            }
            cx.notify();
            return;
        }
        if row.platform == Platform::Ftb {
            self.install_ftb(row, cx);
            return;
        }
        if row.platform == Platform::Technic {
            self.install_technic(row, cx);
            return;
        }
        let provider = match row.platform {
            Platform::Modrinth | Platform::CurseForge => self.provider_for(row.platform, cx),
            _ => None,
        };
        let Some(provider) = provider else {
            self.failed.insert(self.key(&row.id), t(cx, "discover-install-unsupported"));
            cx.notify();
            return;
        };
        let services = Services::get(cx);
        let client = services.modrinth.clone();
        let http = services.http.clone();
        let platform = row.platform;
        let parallel = cx.global::<crate::settings::AppSettings>().config.downloads.max_parallel;
        let title = Message::new("discover-job-install").arg("name", row.title.clone());
        if self.ptype == ProjectType::Modpack {
            // Download the .mrpack / CurseForge zip, then hand it to the new-instance import flow.
            let cache = services.dirs.cache.join("packs");
            let project = row.id.clone();
            let app = self.app.clone();
            // The pack's icon is known here: the import dialog saves it as the instance icon.
            let icon = crate::ui::pack_import::icon::from_discover(platform, &row.id, row.icon_url.as_deref());
            let job = AppModels::get(cx).jobs.update(cx, |jobs, cx| {
                jobs.submit(
                    JobRequest::new(JobKind::ImportPack, title),
                    move |ctx| {
                        let (provider, http, cache, project, icon) =
                            (provider.clone(), http.clone(), cache.clone(), project.clone(), icon.clone());
                        async move {
                            let versions = provider
                                .versions(&project, &VersionFilter::default())
                                .await
                                .map_err(|e| e.to_user_error())?;
                            let v = content_install::pick_version(&versions).cloned().ok_or_else(|| {
                                user_error_from(
                                    Message::new("discover-install-failed"),
                                    Message::new("discover-error-no-compatible").arg("project", project.as_str()),
                                    "no version",
                                )
                            })?;
                            let file = v.primary_file().cloned().ok_or_else(|| {
                                user_error_from(
                                    Message::new("discover-install-failed"),
                                    Message::new("discover-error-no-hash").arg("project", project.as_str()),
                                    "no file",
                                )
                            })?;
                            let url = file.download_url().map_err(|e| e.to_user_error())?.to_owned();
                            let name = hermes_platforms::pack::sanitize_file_name(&file.filename).map_err(|e| {
                                user_error_from(
                                    Message::new("discover-install-failed"),
                                    Message::new("discover-error-bad-file").arg("file", file.filename.as_str()),
                                    e.to_string(),
                                )
                            })?;
                            let dest = cache.join(name);
                            let spec = hermes_net::DownloadSpec {
                                url,
                                dest: dest.clone(),
                                hash: file.hashes.best_download_hash(),
                                size: file.size,
                            };
                            content_install::download_all(http, parallel, vec![spec], ctx.sink(), ctx.cancel.clone())
                                .await
                                .map_err(|e| user_error(&e))?;
                            let source = match platform {
                                Platform::Modrinth => Some(hermes_core::instance::Platform::Modrinth),
                                Platform::CurseForge => Some(hermes_core::instance::Platform::Curseforge),
                                _ => None,
                            }
                            .map(|platform| hermes_core::instance::SourceSpec {
                                platform,
                                project_id: project.clone(),
                                version_id: Some(v.id.clone()),
                            });
                            let identity = crate::ui::pack_import::icon::PackIdentity { icon, source };
                            Ok((dest, identity))
                        }
                    },
                    move |(path, identity): (PathBuf, crate::ui::pack_import::icon::PackIdentity), cx| {
                        let _ = app.update(cx, |app, cx| {
                            crate::ui::new_instance::open_import_with(app, path, Some(identity), cx)
                        });
                    },
                    cx,
                )
            });
            self.installs.insert((String::new(), row.id.clone()), job);
            cx.notify();
            return;
        }
        let Some(ctx) = target.or_else(|| self.context.clone()) else { return };
        if self.ptype == ProjectType::DataPack {
            self.install_datapack(row, ctx, cx);
            return;
        }
        let Some(kind) = content_install::content_kind(self.ptype) else {
            self.failed.insert(self.key(&row.id), t(cx, "discover-install-unsupported"));
            cx.notify();
            return;
        };
        let Some(dir) = ctx.dir.clone() else { return };
        let target = InstallTarget {
            game_dir: dir.join(hermes_instance::repo::GAME_DIR),
            instance_dir: dir,
            game_version: ctx.game_version.clone(),
            loader: ctx.loader,
        };
        let project = row.id.clone();
        let target_instance = ctx.id.clone();
        let target_name = ctx.name.clone();
        let root_title = row.title.clone();
        let root_title_for_toast = row.title.clone();
        let curseforge = (platform == Platform::CurseForge)
            .then(|| CurseForgeClient::new(http.clone(), CurseForgeConfig::from_env()));
        let job = AppModels::get(cx).jobs.update(cx, |jobs, cx| {
            jobs.submit(
                JobRequest::new(JobKind::UpdateContent, title).instance(ctx.id.clone()),
                move |jctx| {
                    let (client, curseforge, http, target, project, root_title) = (
                        client.clone(),
                        curseforge.clone(),
                        http.clone(),
                        target.clone(),
                        project.clone(),
                        root_title.clone(),
                    );
                    async move {
                        let plan = match &curseforge {
                            Some(cf) => {
                                content_install::resolve_curseforge_with_dependencies(cf, &project, kind, &target).await
                            }
                            None => content_install::resolve_with_dependencies(&client, &project, kind, &target).await,
                        }
                        .map_err(|e| install_error(&e))?;
                        jctx.detail(install_message(
                            "discover-job-installing",
                            &root_title,
                            &plan.dependency_titles(),
                            None,
                        ));
                        let dirs = content_install::manual_search_dirs();
                        let outcome = content_install::install_versions(
                            http,
                            parallel,
                            &plan.versions,
                            kind,
                            &target,
                            dirs,
                            jctx.sink(),
                            &jctx.cancel,
                        )
                        .await
                        .map_err(|e| install_error(&e))?;
                        Ok((plan, outcome))
                    }
                },
                move |(plan, outcome): (content_install::InstallPlan, content_install::InstallOutcome), cx| {
                    let summary = InstallSummary::from_plan(&plan);
                    notify_installed(&root_title_for_toast, &target_name, &summary, !outcome.manual.is_empty(), cx);
                    notify_manual(&target_instance, &outcome.manual, cx)
                },
                cx,
            )
        });
        self.installs.insert((install_scope(&ctx), row.id.clone()), job);
        cx.notify();
    }

    /// Data pack → the instance's data-pack library, then into the context world (if any), with
    /// its required data-pack dependencies.
    fn install_datapack(&mut self, row: Row, ctx: InstanceContext, cx: &mut Context<Self>) {
        let Some(dir) = ctx.dir.clone() else { return };
        let services = Services::get(cx);
        let (client, http) = (services.modrinth.clone(), services.http.clone());
        let parallel = cx.global::<crate::settings::AppSettings>().config.downloads.max_parallel;
        let world = ctx.world.clone();
        let target = crate::services::datapacks::DatapackTarget {
            game_dir: dir.join(hermes_instance::repo::GAME_DIR),
            instance_dir: dir,
            game_version: ctx.game_version.clone(),
            worlds: world.iter().map(|w| w.folder.clone()).collect(),
        };
        let curseforge = (row.platform == Platform::CurseForge)
            .then(|| CurseForgeClient::new(http.clone(), CurseForgeConfig::from_env()));
        let (project, root_title) = (row.id.clone(), row.title.clone());
        let title = Message::new("discover-job-install").arg("name", row.title.clone());
        let place = world.map(|w| w.name).unwrap_or_else(|| ctx.name.clone());
        let in_world = !target.worlds.is_empty();
        let root_for_toast = row.title.clone();
        let job = AppModels::get(cx).jobs.update(cx, |jobs, cx| {
            jobs.submit(
                JobRequest::new(JobKind::UpdateContent, title).instance(ctx.id.clone()),
                move |jctx| {
                    let (client, curseforge, http, target, project, root_title) = (
                        client.clone(),
                        curseforge.clone(),
                        http.clone(),
                        target.clone(),
                        project.clone(),
                        root_title.clone(),
                    );
                    async move {
                        use crate::services::datapacks;
                        let plan = match &curseforge {
                            Some(cf) => datapacks::resolve(cf, &project, &target).await,
                            None => datapacks::resolve(client.as_ref(), &project, &target).await,
                        }
                        .map_err(|e| install_error(&e))?;
                        jctx.detail(install_message(
                            "discover-job-installing",
                            &root_title,
                            &plan.dependency_titles(),
                            None,
                        ));
                        let outcome = datapacks::install(http, parallel, &plan, &target, jctx.sink(), &jctx.cancel)
                            .await
                            .map_err(|e| install_error(&e))?;
                        Ok((plan, outcome))
                    }
                },
                move |(plan, outcome): (content_install::InstallPlan, crate::services::datapacks::DatapackOutcome),
                      cx| {
                    let mut summary = InstallSummary::from_plan(&plan);
                    summary.unavailable.extend(outcome.manual.iter().map(|m| m.file_name.clone()));
                    if in_world {
                        notify_installed(&root_for_toast, &place, &summary, false, cx);
                    } else {
                        let msg = install_message(
                            "discover-toast-datapack-library",
                            &root_for_toast,
                            &summary.dependencies,
                            Some(&place),
                        );
                        AppModels::get(cx)
                            .toasts
                            .update(cx, |t, cx| t.push(crate::services::ToastKind::Success, msg, None, cx));
                    }
                },
                cx,
            )
        });
        self.installs.insert((install_scope(&ctx), row.id.clone()), job);
        cx.notify();
    }

    /// Technic (Platform API + Solder) and FTB (read-only) details.
    fn open_pack_detail(&mut self, mut d: Detail, cx: &mut Context<Self>) {
        let row = d.row.clone();
        let http = Services::get(cx).http.clone();
        d.versions = Load::Ready(Arc::new(Vec::new()));
        if row.platform == Platform::Technic {
            d.project = Load::Idle;
            d.technic = Load::Loading;
            self.detail = Some(d);
            let slug = row.id.clone();
            let task = crate::rt::spawn(cx, async move { technic_install::load_details(http, &slug).await });
            cx.spawn(async move |this, cx| {
                let r = task.await;
                let _ = this.update(cx, |this, cx| {
                    let Some(d) = this.detail.as_mut().filter(|d| d.row.id == row.id) else { return };
                    d.technic = match r {
                        Ok(Ok(t)) => {
                            if !t.pack.display_name.trim().is_empty() {
                                d.row.title = t.pack.display_name.clone();
                            }
                            if d.row.icon_url.is_none() {
                                d.row.icon_url = t.pack.icon_url().map(str::to_owned);
                            }
                            Load::Ready(Arc::new(t))
                        }
                        Ok(Err(e)) => Load::Failed(cx.global::<I18n>().message(&e.message()).into()),
                        Err(e) => Load::Failed(e.to_string().into()),
                    };
                    cx.notify();
                });
            })
            .detach();
        } else {
            // FTB: the search already returned the pack; versions come from the same endpoint.
            d.project = Load::Idle;
            d.versions = Load::Loading;
            self.detail = Some(d);
            let Ok(id) = row.id.parse::<i64>() else { return };
            let task = crate::rt::spawn(cx, async move { FtbClient::new(http).modpack(id).await });
            cx.spawn(async move |this, cx| {
                let r = task.await;
                let _ = this.update(cx, |this, cx| {
                    let Some(d) = this.detail.as_mut().filter(|d| d.row.id == row.id) else { return };
                    d.versions = match r {
                        Ok(Ok(p)) => {
                            d.row.title = p.name.clone();
                            d.row.page_url = Some(p.website_url());
                            if d.row.icon_url.is_none() {
                                d.row.icon_url = p.icon_url().map(str::to_owned);
                            }
                            if d.row.description.is_empty() {
                                d.row.description = p.synopsis.clone().unwrap_or_default();
                            }
                            if d.row.author.is_empty() {
                                d.row.author = p.authors.first().map(|a| a.name.clone()).unwrap_or_default();
                            }
                            Load::Ready(Arc::new(ftb_versions(&p)))
                        }
                        Ok(Err(e)) => Load::Failed(cx.global::<I18n>().message(&e.message()).into()),
                        Err(e) => Load::Failed(e.to_string().into()),
                    };
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Technic pack → new instance (job with progress).
    fn install_technic(&mut self, row: Row, cx: &mut Context<Self>) {
        if self.ptype != ProjectType::Modpack {
            return;
        }
        let build = self.detail.as_ref().filter(|d| d.row.id == row.id).and_then(|d| d.build.clone());
        let services = Services::get(cx);
        let settings = &cx.global::<crate::settings::AppSettings>().config;
        let deps = TechnicDeps {
            repo: services.repo.clone(),
            icons: services.icons.clone(),
            http: services.http.clone(),
            cache: services.dirs.cache.clone(),
            parallel: settings.downloads.max_parallel,
        };
        let req =
            TechnicRequest { slug: row.id.clone(), build, name: row.title.clone(), sandbox: settings.sandbox.profile };
        let title = Message::new("discover-job-install").arg("name", row.title.clone());
        let app = self.app.clone();
        let job = AppModels::get(cx).jobs.update(cx, |jobs, cx| {
            jobs.submit(
                JobRequest::new(JobKind::ImportPack, title),
                move |ctx| {
                    let (deps, req) = (deps.clone(), req.clone());
                    async move {
                        technic_install::install(deps, req, ctx).await.map_err(|e| {
                            user_error_from(Message::new("discover-install-failed"), e.message(), e.to_string())
                        })
                    }
                },
                move |id: String, cx| {
                    AppModels::get(cx).instances.update(cx, |l, cx| l.refresh(cx));
                    let _ = app.update(cx, |app, cx| {
                        app.navigate(crate::app::Route::Instance { id, tab: crate::app::InstanceTab::Content }, cx)
                    });
                },
                cx,
            )
        });
        self.installs.insert((String::new(), row.id.clone()), job);
        cx.notify();
    }

    /// FTB pack → new instance (newest release; experimental source, decision D11).
    fn install_ftb(&mut self, row: Row, cx: &mut Context<Self>) {
        let Ok(pack_id) = row.id.parse::<i64>() else { return };
        if self.ptype != ProjectType::Modpack {
            return;
        }
        let services = Services::get(cx);
        let settings = &cx.global::<crate::settings::AppSettings>().config;
        let deps = crate::ui::pack_import::ImportDeps {
            repo: services.repo.clone(),
            icons: services.icons.clone(),
            http: services.http.clone(),
            parallel: settings.downloads.max_parallel,
        };
        let req = crate::ui::pack_import::FtbRequest {
            pack_id,
            version_id: None,
            icon_url: row.icon_url.clone(),
            sandbox: settings.sandbox.profile,
        };
        let title = Message::new("discover-job-install").arg("name", row.title.clone());
        let app = self.app.clone();
        let job = AppModels::get(cx).jobs.update(cx, |jobs, cx| {
            jobs.submit(
                JobRequest::new(JobKind::ImportPack, title),
                move |ctx| {
                    let (deps, req) = (deps.clone(), req.clone());
                    async move {
                        crate::ui::pack_import::install_ftb(deps, req, ctx).await.map_err(|e| {
                            user_error_from(Message::new("discover-install-failed"), e.message(), e.to_string())
                        })
                    }
                },
                move |id: String, cx| {
                    AppModels::get(cx).instances.update(cx, |l, cx| l.refresh(cx));
                    let _ = app.update(cx, |app, cx| {
                        app.navigate(crate::app::Route::Instance { id, tab: crate::app::InstanceTab::Content }, cx)
                    });
                },
                cx,
            )
        });
        self.installs.insert((String::new(), row.id.clone()), job);
        cx.notify();
    }

    fn sync_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = (cx.global::<I18n>().locale(), self.platform);
        if self.placeholder == Some(key) {
            return;
        }
        self.placeholder = Some(key);
        let p = ta(cx, "discover-search-placeholder", crate::args![("platform", self.platform.display_name())]);
        self.query.update(cx, |s, cx| s.set_placeholder(p, window, cx));
    }
}

/// Job error for a content install: blocked downloads keep their "download manually" action.
fn install_error(e: &content_install::InstallError) -> hermes_core::jobs::UserFacingError {
    match e {
        content_install::InstallError::Platform(p @ hermes_platforms::PlatformError::ManualDownload(_)) => {
            p.to_user_error()
        }
        other => user_error(other),
    }
}

/// Dependencies the user has to download by hand (already recorded in the instance's pending
/// list): one toast with "Show" (the Content tab's "Missing files") and the first file page.
/// Dependency names of a finished (or mock) install, for the end-of-install toasts.
#[derive(Debug, Clone, Default)]
pub struct InstallSummary {
    /// Dependencies installed with the picked project.
    pub dependencies: Vec<String>,
    /// Required dependencies with no compatible version (not installed).
    pub unavailable: Vec<String>,
    /// Installed projects the new content is incompatible with.
    pub incompatible: Vec<String>,
    /// Optional dependencies (suggestions, not installed).
    pub optional: Vec<String>,
}

impl InstallSummary {
    pub fn from_plan(plan: &content_install::InstallPlan) -> Self {
        let titles = |ids: &[String]| ids.iter().map(|i| plan.title(i)).collect();
        Self {
            dependencies: plan.dependency_titles(),
            unavailable: titles(&plan.unavailable),
            incompatible: titles(&plan.incompatible),
            optional: titles(&plan.optional),
        }
    }
}

/// `"<root> + 2 dependencies: A, B"`-style message (`id` picks the wording); `instance` is passed
/// as the `$instance` argument when given.
pub fn install_message(id: &str, root: &str, deps: &[String], instance: Option<&str>) -> Message {
    let mut m = Message::new(id).arg("name", root).arg("count", deps.len() as u64).arg("list", deps.join(", "));
    if let Some(i) = instance {
        m = m.arg("instance", i);
    }
    m
}

/// End-of-install toasts: what was installed (with the dependencies it pulled in), then warnings
/// for required dependencies that could not be installed and declared incompatibilities, and the
/// optional add-ons as a suggestion (skipped when the "missing files" toast follows).
pub fn notify_installed(root: &str, instance: &str, summary: &InstallSummary, manual_pending: bool, cx: &mut App) {
    let done = install_message("discover-toast-installed", root, &summary.dependencies, Some(instance));
    let unavailable = (!summary.unavailable.is_empty()).then(|| {
        Message::new("discover-toast-deps-unavailable")
            .arg("name", root)
            .arg("count", summary.unavailable.len() as u64)
            .arg("list", summary.unavailable.join(", "))
    });
    let incompatible = (!summary.incompatible.is_empty()).then(|| {
        Message::new("discover-toast-incompatible").arg("name", root).arg("list", summary.incompatible.join(", "))
    });
    let optional = (!summary.optional.is_empty() && !manual_pending)
        .then(|| Message::new("discover-toast-optional").arg("name", root).arg("list", summary.optional.join(", ")));
    AppModels::get(cx).toasts.update(cx, |t, cx| {
        t.push(crate::services::ToastKind::Success, done, None, cx);
        for m in [unavailable, incompatible].into_iter().flatten() {
            t.push(crate::services::ToastKind::Warning, m, None, cx);
        }
        if let Some(m) = optional {
            t.info(m, cx);
        }
    });
}

/// Mock mode: "installs" a data pack into a world (the Worlds tab lists it right away).
pub fn mock_install_datapack(instance_id: &str, world: &WorldTarget, title: &str, cx: &mut App) {
    let file = format!("{}.zip", title.to_lowercase().replace(' ', "-"));
    AppModels::get(cx).content.update(cx, |r, cx| r.add_mock_datapack(instance_id, &world.folder, &file, title, cx));
    notify_installed(title, &world.name, &InstallSummary::default(), false, cx);
}

/// Mock mode: "installs" a project (plus two made-up dependencies for mods) into an instance's
/// mock content list and shows the same toasts as a real install (screenshots, UI work).
pub fn mock_install(
    instance_id: &str,
    instance_name: &str,
    title: &str,
    author: &str,
    ptype: ProjectType,
    cx: &mut App,
) {
    let deps: Vec<(&str, &str)> = if ptype == ProjectType::Mod {
        vec![("Cloth Config API", "shedaniel"), ("Architectury API", "shedaniel")]
    } else {
        Vec::new()
    };
    let mut mods = vec![crate::mock::installed_mod(title, author)];
    mods.extend(deps.iter().map(|(n, a)| crate::mock::installed_mod(n, a)));
    AppModels::get(cx).content.update(cx, |r, cx| r.add_mock(instance_id, mods, cx));
    let summary = InstallSummary {
        dependencies: deps.iter().map(|(n, _)| (*n).to_owned()).collect(),
        optional: if ptype == ProjectType::Mod { vec!["Mod Menu".to_owned()] } else { Vec::new() },
        ..InstallSummary::default()
    };
    notify_installed(title, instance_name, &summary, false, cx);
}

fn notify_manual(instance_id: &str, manual: &[hermes_platforms::ManualDownload], cx: &mut App) {
    use crate::services::missing_files;
    let Some(first) = manual.first() else { return };
    let mut actions = vec![missing_files::show_action(instance_id)];
    actions.extend(missing_files::open_url_action("discover-manual-open-page", first.page_url.clone()));
    let message = Message::new("missing-toast-install-pending").arg("count", manual.len() as u64);
    AppModels::get(cx).toasts.update(cx, |t, cx| {
        t.push_actions(crate::services::ToastKind::Warning, message, actions, cx);
    });
}

#[derive(Debug, Clone)]
enum InstallState {
    Idle,
    Downloading(Option<f32>),
    Installed,
    Failed(SharedString),
}

async fn run_search(
    platform: Platform,
    q: SearchQuery,
    http: hermes_net::HttpClient,
    modrinth: Arc<hermes_platforms::modrinth::ModrinthClient>,
) -> Result<(Vec<Row>, Option<u64>), hermes_platforms::PlatformError> {
    match platform {
        Platform::Modrinth | Platform::CurseForge => {
            let r = if platform == Platform::Modrinth {
                modrinth.search(&q).await?
            } else {
                CurseForgeClient::new(http, CurseForgeConfig::from_env()).search(&q).await?
            };
            let rows = r
                .hits
                .into_iter()
                .map(|h| Row {
                    platform: h.platform,
                    id: h.id,
                    title: h.title,
                    author: h.author,
                    description: h.description,
                    icon_url: h.icon_url,
                    downloads: Some(h.downloads),
                    updated: h.date_modified,
                    categories: h.categories,
                    page_url: Some(h.page_url),
                })
                .collect();
            Ok((rows, Some(r.total)))
        }
        Platform::Technic => {
            let text = if q.text.is_empty() { "modpack".to_owned() } else { q.text.clone() };
            let hits = TechnicClient::new(http).search(&text).await?;
            let rows: Vec<Row> = hits
                .into_iter()
                .take(50)
                .map(|h| Row {
                    platform: Platform::Technic,
                    id: h.slug.clone(),
                    title: h.name,
                    author: String::new(),
                    description: String::new(),
                    icon_url: h.icon_url,
                    downloads: None,
                    updated: None,
                    categories: Vec::new(),
                    page_url: h.url,
                })
                .collect();
            let n = rows.len() as u64;
            Ok((rows, Some(n)))
        }
        Platform::Ftb => {
            let client = FtbClient::new(http);
            let ids =
                if q.text.is_empty() { client.popular(PAGE).await? } else { client.search(&q.text, PAGE).await? };
            let mut rows = Vec::new();
            for id in ids.into_iter().take(PAGE as usize) {
                if let Ok(p) = client.modpack(id).await {
                    let page_url = Some(p.website_url());
                    rows.push(Row {
                        platform: Platform::Ftb,
                        id: p.id.to_string(),
                        icon_url: p.icon_url().map(str::to_owned),
                        title: p.name,
                        author: p.authors.first().map(|a| a.name.clone()).unwrap_or_default(),
                        description: p.synopsis.unwrap_or_default(),
                        downloads: Some(p.installs),
                        updated: None,
                        categories: p.tags.into_iter().take(3).map(|t| t.name).collect(),
                        page_url,
                    });
                }
            }
            let n = rows.len() as u64;
            Ok((rows, Some(n)))
        }
    }
}

/// `(id, title, author, description, downloads, categories)`.
type MockRow = (&'static str, &'static str, &'static str, &'static str, u64, &'static [&'static str]);

fn mock_rows(platform: Platform, ptype: ProjectType, q: &str) -> Vec<Row> {
    let data: &[MockRow] = match ptype {
        ProjectType::Modpack => &[
            (
                "cobblemon",
                "Cobblemon Official",
                "Cobblemon Team",
                "Pokémon in Minecraft, fully integrated with the survival experience.",
                4_120_000,
                &["adventure"],
            ),
            (
                "atm10",
                "All the Mods 10",
                "ATMTeam",
                "Kitchen-sink pack with 400+ mods, quests and an endgame.",
                2_900_000,
                &["technology", "magic"],
            ),
            (
                "prominence",
                "Prominence II",
                "Elocindev",
                "RPG adventure with bosses, classes and dungeons.",
                1_700_000,
                &["adventure"],
            ),
        ],
        _ => &[
            (
                "AANobbMI",
                "Sodium",
                "jellysquid3",
                "Modern rendering engine that drastically improves performance.",
                58_200_000,
                &["optimization", "client"],
            ),
            (
                "gvQqBUqZ",
                "Lithium",
                "jellysquid3",
                "Optimizes physics, mob AI and chunk ticking without changing gameplay.",
                31_400_000,
                &["optimization", "client-server"],
            ),
            (
                "NcUtCpym",
                "Xaero's World Map",
                "xaero96",
                "Full-screen world map, waypoints and minimap compatibility.",
                24_900_000,
                &["utility", "client"],
            ),
            (
                "LNytGWDc",
                "Create Fabric",
                "Fabricators of Create",
                "Gadgets, trains and automation with animated mechanical parts.",
                9_800_000,
                &["technology", "decoration"],
            ),
            (
                "9eGKb6K1",
                "Simple Voice Chat",
                "henkelmax",
                "Proximity voice chat. Needs microphone permission in the sandbox.",
                12_100_000,
                &["social", "client-server"],
            ),
        ],
    };
    data.iter()
        .filter(|(_, title, ..)| q.is_empty() || title.to_lowercase().contains(q))
        .enumerate()
        .map(|(i, (id, title, author, desc, dl, cats))| Row {
            platform,
            id: (*id).into(),
            title: (*title).into(),
            author: (*author).into(),
            description: (*desc).into(),
            icon_url: None,
            downloads: Some(*dl),
            updated: Some(
                (time::OffsetDateTime::now_utc() - time::Duration::days([2, 7, 5, 21, 4][i % 5]))
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap_or_default(),
            ),
            categories: cats.iter().map(|c| (*c).into()).collect(),
            page_url: None,
        })
        .collect()
}

fn mock_detail(row: &Row) -> (ProjectDetails, Vec<ProjectVersion>) {
    let p = ProjectDetails {
        platform: row.platform,
        id: row.id.clone(),
        slug: row.id.to_lowercase(),
        title: row.title.clone(),
        description: row.description.clone(),
        body: Some(format!(
            "{}

Mock data: the real description comes from the platform API.",
            row.description
        )),
        project_type: Some(ProjectType::Mod),
        authors: vec![row.author.clone()],
        icon_url: None,
        gallery: Vec::new(),
        categories: row.categories.clone(),
        game_versions: vec!["1.21.1".into(), "1.20.1".into()],
        loaders: vec!["fabric".into(), "quilt".into()],
        downloads: row.downloads.unwrap_or(0),
        follows: 0,
        license: Some("LGPL-3.0-only".into()),
        client_side: hermes_platforms::SideSupport::Required,
        server_side: hermes_platforms::SideSupport::Unsupported,
        page_url: "https://modrinth.com/mod/sodium".into(),
        source_url: Some("https://github.com/CaffeineMC/sodium".into()),
        issues_url: Some("https://github.com/CaffeineMC/sodium/issues".into()),
        wiki_url: None,
        allow_distribution: None,
        date_updated: None,
    };
    let v = |n: &str, ch: hermes_platforms::ReleaseChannel, gv: &str| ProjectVersion {
        platform: row.platform,
        id: n.into(),
        project_id: row.id.clone(),
        name: n.into(),
        version_number: n.into(),
        channel: ch,
        game_versions: vec![gv.into()],
        loaders: vec!["fabric".into()],
        date: String::new(),
        files: Vec::new(),
        dependencies: Vec::new(),
        changelog: None,
    };
    use hermes_platforms::ReleaseChannel as Ch;
    (
        p,
        vec![
            v("0.6.5", Ch::Release, "1.21.1"),
            v("0.6.4", Ch::Release, "1.21.1"),
            v("0.6.0-beta.3", Ch::Beta, "1.21.1"),
            v("0.5.11", Ch::Release, "1.20.1"),
        ],
    )
}

/// FTB versions as rows of the version list.
fn ftb_versions(p: &hermes_platforms::ftb::FtbModpack) -> Vec<ProjectVersion> {
    use hermes_platforms::ReleaseChannel as Ch;
    let mut v: Vec<&hermes_platforms::ftb::FtbVersion> = p.versions.iter().collect();
    v.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.id.cmp(&a.id)));
    v.into_iter()
        .map(|ver| ProjectVersion {
            platform: Platform::Ftb,
            id: ver.id.to_string(),
            project_id: p.id.to_string(),
            name: ver.name.clone(),
            version_number: ver.name.clone(),
            channel: match ver.kind.to_ascii_lowercase().as_str() {
                "beta" => Ch::Beta,
                "alpha" => Ch::Alpha,
                _ => Ch::Release,
            },
            game_versions: ver.targets.iter().filter(|t| t.kind == "game").map(|t| t.version.clone()).collect(),
            loaders: ver.targets.iter().filter(|t| t.kind == "modloader").map(|t| t.name.clone()).collect(),
            date: String::new(),
            files: Vec::new(),
            dependencies: Vec::new(),
            changelog: None,
        })
        .collect()
}

/// Technic details for mock mode (screenshots).
fn mock_technic(row: &Row) -> TechnicDetails {
    let pack = hermes_platforms::technic::TechnicModpack {
        id: "552547".into(),
        name: row.id.clone(),
        display_name: row.title.clone(),
        user: Some(row.author.clone()),
        url: None,
        platform_url: Some("https://www.technicpack.net/modpack/tekkitmain.552547".into()),
        minecraft: Some("1.12.2".into()),
        description: Some(row.description.clone()),
        version: Some("1.2.9".into()),
        solder: Some("https://solder.technicpack.net/api/".into()),
        icon: None,
        logo: None,
        background: None,
        is_official: true,
        installs: row.downloads.unwrap_or(0),
    };
    let solder = hermes_platforms::technic::SolderModpack {
        name: row.id.clone(),
        display_name: Some(row.title.clone()),
        recommended: Some("1.2.9".into()),
        latest: Some("1.2.10".into()),
        builds: ["1.2.10", "1.2.9", "1.2.8", "1.1.0", "1.0.4"].map(String::from).to_vec(),
    };
    TechnicDetails { pack, solder: Some(solder), solder_error: None }
}

/// Notice of the FTB source: experimental (decision D11), unofficial API, CurseForge-only files.
fn ftb_notice(cx: &mut Context<DiscoverState>) -> AnyElement {
    let c = colors(cx);
    div()
        .flex()
        .items_start()
        .gap(px(10.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(10.))
        .bg(c.accent_soft)
        .border_1()
        .border_color(c.accent)
        .child(icon(IconName::Info, 15., c.accent))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .flex_1()
                .min_w_0()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "discover-ftb-notice-title")))
                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "discover-ftb-notice"))),
        )
        .into_any_element()
}

/// Gradient placeholder for rows without an icon (art is exempt from theme tokens).
fn placeholder_icon(id: &str, size: f32) -> AnyElement {
    let a = crate::services::instances::art_for(id, None, None);
    crate::ui::widgets::art(&a, size, 12.).into_any_element()
}

fn row_icon(row: &Row, size: f32, cx: &mut Context<DiscoverState>) -> AnyElement {
    if let Some(url) = &row.icon_url
        && let Some(image) = remote_image(url, cx)
    {
        return img(image).size(px(size)).rounded(px(12.)).object_fit(ObjectFit::Cover).into_any_element();
    }
    placeholder_icon(&row.id, size)
}

impl DiscoverState {
    fn ago(&self, iso: &str, cx: &App) -> Option<SharedString> {
        let d = days_since(iso)?;
        Some(match d {
            0 => t(cx, "discover-ago-today"),
            1..=6 => ta(cx, "discover-ago-days", crate::args![("count", d)]),
            7..=59 => ta(cx, "discover-ago-weeks", crate::args![("count", d / 7)]),
            _ => ta(cx, "discover-ago-months", crate::args![("count", d / 30)]),
        })
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let mut col = div().flex().flex_col().gap(px(8.));
        if let Some(ctx) = &self.context {
            let loader = if ctx.loader == LoaderKind::Vanilla {
                "Vanilla".to_owned()
            } else {
                ctx.loader.display_name().to_owned()
            };
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(12.))
                    .mb(px(8.))
                    .rounded(px(10.))
                    .bg(c.accent_soft)
                    .border_1()
                    .border_color(c.accent)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(c.accent)
                            .child(icon(IconName::Target, 13., c.accent))
                            .child(t(cx, "discover-context-title")),
                    )
                    .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(ctx.name.clone()))
                    .when_some(ctx.world.clone().filter(|_| self.ptype == ProjectType::DataPack), |d, w| {
                        d.child(div().text_size(px(12.)).truncate().child(ta(
                            cx,
                            "discover-context-world",
                            crate::args![("world", w.name)],
                        )))
                    })
                    .child(div().text_size(px(12.)).text_color(c.muted).child(ta(
                        cx,
                        "discover-context-meta",
                        crate::args![("loader", loader), ("version", ctx.game_version.clone())],
                    )))
                    .child(activatable(
                        div()
                            .id("discover-context-clear")
                            .mt(px(4.))
                            .text_size(px(12.))
                            .text_color(c.accent)
                            .cursor_pointer()
                            .border_1()
                            .border_color(gpui_kit::transparent_black())
                            .child(t(cx, "discover-context-clear")),
                        cx,
                        |this, _, cx| this.set_context(None, cx),
                    )),
            );
        }
        if matches!(self.platform, Platform::Technic | Platform::Ftb) {
            // The Technic and FTB searches have no filters.
            return div()
                .id("discover-sidebar")
                .flex_none()
                .w(px(250.))
                .h_full()
                .px(px(20.))
                .py(px(20.))
                .border_r_1()
                .border_color(c.border)
                .child(col.child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "discover-no-filters"))))
                .into_any_element();
        }
        // Game version.
        let locked = self.context.is_some();
        col = col.child(section_label(t(cx, "discover-filter-version"), &c));
        if locked {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(34.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .bg(c.surface2)
                    .child(icon(IconName::Lock, 13., c.muted))
                    .child(self.game_version.clone().unwrap_or_default()),
            );
        } else {
            let label: SharedString =
                self.game_version.clone().map(Into::into).unwrap_or_else(|| t(cx, "discover-filter-any"));
            let open = self.menu == Some(Menu::GameVersion);
            col = col.child(
                div()
                    .relative()
                    .child(dropdown_trigger("discover-version", None, label, open, cx, |this, _, cx| {
                        this.menu = if this.menu == Some(Menu::GameVersion) { None } else { Some(Menu::GameVersion) };
                        cx.notify();
                    }))
                    .when(open, |d| {
                        let releases = self.releases.ready().cloned().unwrap_or_default();
                        let mut items = vec![(t(cx, "discover-filter-any"), self.game_version.is_none())];
                        items.extend(
                            releases
                                .iter()
                                .map(|v| (SharedString::from(v.clone()), self.game_version.as_ref() == Some(v))),
                        );
                        d.child(float(dropdown_menu("discover-version-items", items, cx, move |this, i, _, cx| {
                            this.game_version = if i == 0 { None } else { releases.get(i - 1).cloned() };
                            this.menu = None;
                            this.search(false, cx);
                        })))
                    }),
            );
        }
        // Loader (mods / modpacks).
        if matches!(self.ptype, ProjectType::Mod | ProjectType::Modpack) {
            col = col.child(section_label(t(cx, "discover-filter-loader"), &c).pt(px(10.)));
            if locked {
                col = col.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(34.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .bg(c.surface2)
                        .child(icon(IconName::Lock, 13., c.muted))
                        .child(self.loader.map(|l| l.display_name()).unwrap_or("Vanilla")),
                );
            } else {
                let items: Vec<AnyElement> = LOADERS
                    .iter()
                    .enumerate()
                    .map(|(i, l)| {
                        let label: SharedString = l
                            .map(|l| SharedString::from(l.display_name()))
                            .unwrap_or_else(|| t(cx, "discover-filter-any"));
                        let on = self.loader == *l;
                        checkbox(("discover-loader", i), label, on, None, cx, move |this, _, _, cx| {
                            this.loader = LOADERS[i];
                            this.search(false, cx);
                        })
                        .into_any_element()
                    })
                    .collect();
                col = col.children(items);
            }
        }
        // Categories (Modrinth).
        if self.platform == Platform::Modrinth
            && let Some(Load::Ready(list)) = self.category_list.get(&self.ptype)
        {
            col = col.child(section_label(t(cx, "discover-filter-categories"), &c).pt(px(10.)));
            let n = if self.show_all_categories { list.len() } else { list.len().min(6) };
            let items: Vec<AnyElement> = list
                .iter()
                .take(n)
                .enumerate()
                .map(|(i, cat)| {
                    let on = self.categories.contains(cat);
                    let cat2 = cat.clone();
                    checkbox(("discover-cat", i), humanize_slug(cat).into(), on, None, cx, move |this, v, _, cx| {
                        if v {
                            this.categories.insert(cat2.clone());
                        } else {
                            this.categories.remove(&cat2);
                        }
                        this.search(false, cx);
                    })
                    .into_any_element()
                })
                .collect();
            col = col.children(items);
            if list.len() > 6 {
                col = col.child(activatable(
                    div()
                        .id("discover-cat-more")
                        .px(px(4.))
                        .text_size(px(12.))
                        .text_color(c.accent)
                        .cursor_pointer()
                        .border_1()
                        .border_color(gpui_kit::transparent_black())
                        .child(if self.show_all_categories {
                            t(cx, "discover-show-less")
                        } else {
                            t(cx, "discover-show-more")
                        }),
                    cx,
                    |this, _, cx| {
                        this.show_all_categories = !this.show_all_categories;
                        cx.notify();
                    },
                ));
            }
        }
        // Environment filter: CurseForge search has no client/server facet.
        if self.platform == Platform::Modrinth {
            col = col.child(section_label(t(cx, "discover-filter-environment"), &c).pt(px(10.))).child(checkbox(
                "discover-env-client",
                t(cx, "discover-env-client"),
                self.client_only,
                None,
                cx,
                |this, v, _, cx| {
                    this.client_only = v;
                    this.search(false, cx);
                },
            ));
        }
        if self.context.is_some() {
            col = col.child(div().h(px(10.))).child(checkbox(
                "discover-hide-installed",
                t(cx, "discover-hide-installed"),
                self.hide_installed,
                None,
                cx,
                |this, v, _, cx| {
                    this.hide_installed = v;
                    cx.notify();
                },
            ));
        }
        div()
            .id("discover-sidebar")
            .flex_none()
            .w(px(250.))
            .h_full()
            .overflow_y_scroll()
            .px(px(20.))
            .py(px(20.))
            .border_r_1()
            .border_color(c.border)
            .child(col)
            .into_any_element()
    }

    fn render_install_button(&self, i: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let state = self.install_state(row, cx);
        match state {
            InstallState::Installed => div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .w(px(130.))
                .h(px(34.))
                .rounded(px(8.))
                .bg(c.success_soft)
                .text_color(c.success)
                .font_weight(FontWeight::MEDIUM)
                .child(icon(IconName::Check, 15., c.success))
                .child(t(cx, "discover-installed"))
                .into_any_element(),
            InstallState::Downloading(f) => div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .w(px(130.))
                .child(div().text_size(px(12.)).text_color(c.accent).text_center().child(match f {
                    Some(f) => ta(cx, "discover-downloading", crate::args![("percent", (f * 100.).round() as i64)]),
                    None => t(cx, "discover-queued"),
                }))
                .child(progress_bar(f.unwrap_or(0.), 130., &c))
                .into_any_element(),
            InstallState::Idle | InstallState::Failed(_) => {
                // Data packs install through `install_datapack` (into the target world, or the
                // instance's data pack library when no world is selected).
                let supported = matches!(row.platform, Platform::Modrinth | Platform::CurseForge)
                    || (matches!(row.platform, Platform::Technic | Platform::Ftb)
                        && self.ptype == ProjectType::Modpack);
                let needs_target = self.ptype != ProjectType::Modpack && self.context.is_none();
                let failed = if let InstallState::Failed(e) = &state { Some(e.clone()) } else { None };
                let btn = button(
                    ("discover-install", i),
                    ButtonKind::Primary,
                    Some(IconName::Download),
                    if failed.is_some() { t(cx, "discover-retry") } else { t(cx, "discover-install") },
                    false,
                    cx,
                )
                .w(px(130.))
                .justify_center()
                .border_1()
                .border_color(gpui_kit::transparent_black());
                if !supported {
                    let tip = t(cx, "discover-install-unsupported");
                    return btn
                        .opacity(0.5)
                        .cursor_default()
                        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
                        .into_any_element();
                }
                let row2 = row.clone();
                let open = self.menu == Some(Menu::InstallTarget(i));
                let el = activatable(btn, cx, move |this, _, cx| {
                    if needs_target {
                        this.menu =
                            if this.menu == Some(Menu::InstallTarget(i)) { None } else { Some(Menu::InstallTarget(i)) };
                        cx.notify();
                    } else {
                        this.install(row2.clone(), None, cx);
                    }
                })
                .when_some(failed, |d, e| {
                    d.tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(e.clone()).build(w, cx))
                });
                let menu = open.then(|| {
                    let instances: Vec<InstanceContext> = AppModels::get(cx)
                        .instances
                        .read(cx)
                        .instances
                        .iter()
                        .filter(|vm| vm.bedrock.is_none())
                        .map(|vm| InstanceContext {
                            id: vm.id.clone(),
                            name: vm.name.clone(),
                            game_version: vm.mc_version.clone(),
                            loader: vm.loader,
                            dir: vm.dir.clone(),
                            world: None,
                        })
                        .collect();
                    let items: Vec<(SharedString, bool)> = if instances.is_empty() {
                        vec![(t(cx, "discover-no-instances"), false)]
                    } else {
                        instances
                            .iter()
                            .map(|ic| {
                                (
                                    format!("{} · {} {}", ic.name, ic.loader.display_name(), ic.game_version).into(),
                                    false,
                                )
                            })
                            .collect()
                    };
                    let row3 = row.clone();
                    dropdown_menu(format!("discover-target-{i}"), items, cx, move |this, k, _, cx| {
                        if let Some(target) = instances.get(k).cloned() {
                            this.install(row3.clone(), Some(target), cx);
                        } else {
                            this.menu = None;
                            cx.notify();
                        }
                    })
                    .left_auto()
                    .w(px(280.))
                });
                div().relative().child(el).when_some(menu, |d, m| d.child(float(m))).into_any_element()
            }
        }
    }

    fn render_row(&self, i: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let icon_el = row_icon(row, 56., cx);
        let by = (!row.author.is_empty()).then(|| ta(cx, "discover-by", crate::args![("author", row.author.clone())]));
        let ago = row.updated.as_deref().and_then(|d| self.ago(d, cx));
        let mic = row.description.to_lowercase().contains("microphone") || row.categories.iter().any(|c| c == "social");
        let install = self.render_install_button(i, row, cx);
        let row2 = row.clone();
        div()
            .id(("discover-row", i))
            .flex()
            .items_center()
            .gap(px(16.))
            .h(px(90.))
            .px(px(14.))
            .rounded(px(12.))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .child(icon_el)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .min_w_0()
                            .child(activatable(
                                div()
                                    .id(("discover-title", i))
                                    .flex_none()
                                    .max_w(px(360.))
                                    .truncate()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(gpui_kit::transparent_black())
                                    .hover(move |s| s.text_color(c.accent))
                                    .child(row.title.clone()),
                                cx,
                                move |this, _, cx| this.open_detail(row2.clone(), cx),
                            ))
                            .when_some(by, |d, b| {
                                d.child(div().truncate().text_size(px(12.)).text_color(c.subtle).child(b))
                            }),
                    )
                    .child(div().truncate().text_color(c.muted).child(row.description.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .children(
                                row.categories.iter().take(3).map(|cat| pill(humanize_slug(cat), c.muted, c.surface2)),
                            )
                            .when(mic, |d| d.child(pill(t(cx, "discover-tag-microphone"), c.warning, c.warning_soft))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .w(px(96.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .when_some(row.downloads, |d, n| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(icon(IconName::Download, 13., c.muted))
                                .child(format_count(n, cx)),
                        )
                    })
                    .when_some(ago, |d, a| {
                        d.child(
                            div().flex().items_center().gap(px(6.)).child(icon(IconName::Clock, 13., c.muted)).child(a),
                        )
                    }),
            )
            .child(install)
            .into_any_element()
    }

    fn render_results(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        if self.platform == Platform::CurseForge && !curseforge_enabled() && !Self::mock(cx) {
            return banner(Tone::Warning, t(cx, "discover-curseforge-disabled"), None, &c).into_any_element();
        }
        let ftb_notice = (self.platform == Platform::Ftb).then(|| ftb_notice(cx));
        let list = self.render_result_list(cx);
        div().flex().flex_col().gap(px(10.)).when_some(ftb_notice, |d, n| d.child(n)).child(list).into_any_element()
    }

    fn render_result_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        match &self.results {
            Load::Ready(rows) => {
                let rows: Vec<Row> =
                    rows.iter().filter(|r| !(self.hide_installed && self.installed.contains(&r.id))).cloned().collect();
                if rows.is_empty() {
                    return div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .py(px(60.))
                        .child(icon(IconName::SearchX, 28., c.muted))
                        .child(div().text_color(c.muted).child(t(cx, "discover-empty")))
                        .into_any_element();
                }
                let more = self.total.is_some_and(|t| u64::from(self.offset + PAGE) < t)
                    && matches!(self.platform, Platform::Modrinth | Platform::CurseForge)
                    && !Self::mock(cx);
                let els: Vec<AnyElement> = rows.iter().enumerate().map(|(i, r)| self.render_row(i, r, cx)).collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .children(els)
                    .when(more, |d| {
                        d.child(div().flex().justify_center().py(px(8.)).child(activatable(
                            button(
                                "discover-more",
                                ButtonKind::Secondary,
                                None,
                                if self.loading_more { t(cx, "discover-loading") } else { t(cx, "discover-load-more") },
                                false,
                                cx,
                            ),
                            cx,
                            |this, _, cx| this.search(true, cx),
                        )))
                    })
                    .into_any_element()
            }
            Load::Failed(m) => banner(Tone::Danger, m.clone(), None, &c).into_any_element(),
            _ => div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .children(
                    (0..4).map(|_| div().h(px(90.)).rounded(px(12.)).bg(c.surface).border_1().border_color(c.border)),
                )
                .into_any_element(),
        }
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.detail.as_ref()?;
        let c = colors(cx);
        let row = d.row.clone();
        let icon_el = row_icon(&row, 64., cx);
        let technic_body = (row.platform == Platform::Technic).then(|| self.render_technic_detail(d, cx));
        let ftb_body = (row.platform == Platform::Ftb).then(|| {
            let url = row.page_url.clone();
            let install = self.render_install_button(usize::MAX, &row, cx);
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(ftb_notice(cx))
                .when(!row.description.is_empty(), |d| d.child(div().text_color(c.text).child(row.description.clone())))
                .child(div().flex().gap(px(10.)).child(install).when_some(url, |d, u| {
                    d.child(
                        div().flex().child(activatable(
                            button(
                                "discover-ftb-detail-open",
                                ButtonKind::Secondary,
                                Some(IconName::ExternalLink),
                                t(cx, "discover-ftb-open"),
                                false,
                                cx,
                            )
                            .border_1()
                            .border_color(gpui_kit::transparent_black()),
                            cx,
                            move |_, _, cx| cx.open_url(&u),
                        )),
                    )
                }))
                .into_any_element()
        });
        let body: AnyElement = match &d.project {
            _ if technic_body.is_some() || ftb_body.is_some() => {
                technic_body.or(ftb_body).unwrap_or_else(|| div().into_any_element())
            }
            Load::Ready(p) => {
                let links: Vec<(SharedString, String)> = [
                    (t(cx, "discover-link-page"), Some(p.page_url.clone())),
                    (t(cx, "discover-link-source"), p.source_url.clone()),
                    (t(cx, "discover-link-issues"), p.issues_url.clone()),
                    (t(cx, "discover-link-wiki"), p.wiki_url.clone()),
                ]
                .into_iter()
                .filter_map(|(l, u)| u.filter(|u| u.starts_with("https://")).map(|u| (l, u)))
                .collect();
                let body_text: String =
                    p.body.clone().unwrap_or_else(|| p.description.clone()).chars().take(2500).collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child(format!("{} · {}", format_count(p.downloads, cx), t(cx, "discover-downloads")))
                            .when_some(p.license.clone(), |d, l| d.child(format!("· {l}"))),
                    )
                    .child(div().flex().flex_wrap().gap(px(8.)).children(links.into_iter().enumerate().map(
                        |(i, (l, u))| {
                            let u2 = u.clone();
                            activatable(
                                div()
                                    .id(("discover-link", i))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(12.))
                                    .text_color(c.accent)
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(gpui_kit::transparent_black())
                                    .child(icon(IconName::ExternalLink, 12., c.accent))
                                    .child(l),
                                cx,
                                move |_, _, cx| cx.open_url(&u2),
                            )
                        },
                    )))
                    .child(div().text_color(c.text).child(body_text))
                    .into_any_element()
            }
            Load::Failed(m) => banner(Tone::Warning, m.clone(), None, &c).into_any_element(),
            _ => div().text_color(c.muted).child(t(cx, "discover-loading")).into_any_element(),
        };
        let technic_builds = (row.platform == Platform::Technic).then(|| self.render_technic_builds(d, cx));
        let versions: AnyElement = match &d.versions {
            _ if technic_builds.is_some() => technic_builds.unwrap_or_else(|| div().into_any_element()),
            Load::Ready(vs) if vs.is_empty() => {
                div().text_color(c.muted).child(t(cx, "discover-versions-empty")).into_any_element()
            }
            Load::Ready(vs) => div()
                .flex()
                .flex_col()
                .children(vs.iter().take(40).map(|v| {
                    let ch = match v.channel {
                        hermes_platforms::ReleaseChannel::Release => {
                            (t(cx, "discover-channel-release"), c.success, c.success_soft)
                        }
                        hermes_platforms::ReleaseChannel::Beta => {
                            (t(cx, "discover-channel-beta"), c.warning, c.warning_soft)
                        }
                        hermes_platforms::ReleaseChannel::Alpha => {
                            (t(cx, "discover-channel-alpha"), c.danger, c.danger_soft)
                        }
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(40.))
                        .border_b_1()
                        .border_color(c.border)
                        .child(pill(ch.0, ch.1, ch.2))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(v.version_number.clone()),
                        )
                        .child(div().w(px(150.)).truncate().text_size(px(12.)).text_color(c.muted).child(format!(
                            "{} · {}",
                            v.loaders.join(", "),
                            v.game_versions.iter().rev().take(2).cloned().collect::<Vec<_>>().join(", ")
                        )))
                }))
                .into_any_element(),
            Load::Failed(m) => banner(Tone::Warning, m.clone(), None, &c).into_any_element(),
            _ => div().text_color(c.muted).child(t(cx, "discover-loading")).into_any_element(),
        };
        Some(
            div()
                .id("discover-detail")
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .w(px(460.))
                .flex()
                .flex_col()
                .bg(c.surface)
                .border_l_1()
                .border_color(c.border_strong)
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .p(px(18.))
                        .border_b_1()
                        .border_color(c.border)
                        .child(icon_el)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(17.))
                                        .font_weight(FontWeight::BOLD)
                                        .truncate()
                                        .child(row.title.clone()),
                                )
                                .child(
                                    div().text_size(px(12.)).text_color(c.muted).truncate().child(row.author.clone()),
                                ),
                        )
                        .child(
                            icon_button("discover-detail-close", IconName::X, 30., false, cx).tab_index(0).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.detail = None;
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .child(
                    div()
                        .id("discover-detail-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(18.))
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .child(body)
                        .child(section_label(t(cx, "discover-versions"), &c))
                        .child(versions),
                )
                .into_any_element(),
        )
    }
}

impl DiscoverState {
    fn render_technic_detail(&self, d: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        match &d.technic {
            Load::Ready(tp) => {
                let p = &tp.pack;
                let mut facts: Vec<String> = Vec::new();
                if let Some(mc) = &p.minecraft {
                    facts.push(format!("Minecraft {mc}"));
                }
                if p.installs > 0 {
                    facts.push(format!("{} · {}", format_count(p.installs, cx), t(cx, "discover-technic-installs")));
                }
                let kind = if tp.solder.is_some() {
                    t(cx, "discover-technic-solder")
                } else if tp.solder_error.is_some() {
                    t(cx, "discover-technic-solder-down")
                } else {
                    t(cx, "discover-technic-zip")
                };
                let page = p.platform_url.clone().filter(|u| u.starts_with("https://"));
                let installable = tp.installable();
                let state = self.install_state(&d.row, cx);
                let busy = matches!(state, InstallState::Downloading(_));
                let row = d.row.clone();
                let build_label: SharedString = match (&d.build, tp.solder.as_ref()) {
                    (Some(b), _) => ta(cx, "discover-technic-install-build", crate::args![("build", b.clone())]),
                    (None, Some(s)) => match technic_install::pick_build(s, None) {
                        Some(b) => ta(cx, "discover-technic-install-build", crate::args![("build", b)]),
                        None => t(cx, "discover-install"),
                    },
                    _ => t(cx, "discover-install"),
                };
                let install_btn = button(
                    "discover-technic-install",
                    ButtonKind::Primary,
                    Some(IconName::Download),
                    build_label,
                    false,
                    cx,
                )
                .border_1()
                .border_color(gpui_kit::transparent_black());
                let install_el: AnyElement = if installable && !busy {
                    activatable(install_btn, cx, move |this, _, cx| this.install(row.clone(), None, cx))
                        .into_any_element()
                } else {
                    install_btn.opacity(0.5).cursor_default().into_any_element()
                };
                let err = tp.solder_error.as_ref().map(|m| SharedString::from(cx.global::<I18n>().message(m)));
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .children(facts.into_iter().map(|f| pill(f, c.muted, c.surface2)))
                            .child(pill(kind, c.accent, c.accent_soft)),
                    )
                    .when_some(page, |el, u| {
                        el.child(activatable(
                            div()
                                .id("discover-technic-page")
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_size(px(12.))
                                .text_color(c.accent)
                                .cursor_pointer()
                                .border_1()
                                .border_color(gpui_kit::transparent_black())
                                .child(icon(IconName::ExternalLink, 12., c.accent))
                                .child(t(cx, "discover-link-page")),
                            cx,
                            move |_, _, cx| cx.open_url(&u),
                        ))
                    })
                    .when_some(p.description.clone().filter(|s| !s.is_empty()), |el, text| {
                        el.child(div().text_color(c.text).child(text.chars().take(2500).collect::<String>()))
                    })
                    .when_some(err, |el, e| el.child(banner(Tone::Warning, e, None, &c)))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "discover-technic-install-note")))
                    .child(div().flex().child(install_el))
                    .into_any_element()
            }
            Load::Failed(m) => banner(Tone::Warning, m.clone(), None, &c).into_any_element(),
            _ => div().text_color(c.muted).child(t(cx, "discover-loading")).into_any_element(),
        }
    }

    /// Solder builds (click to choose the one to install).
    fn render_technic_builds(&self, d: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let Load::Ready(tp) = &d.technic else {
            return div().text_color(c.muted).child(t(cx, "discover-loading")).into_any_element();
        };
        let Some(s) = tp.solder.as_ref() else {
            let v = tp.pack.version.clone().unwrap_or_default();
            return div()
                .text_color(c.muted)
                .child(ta(cx, "discover-technic-zip-version", crate::args![("version", v)]))
                .into_any_element();
        };
        if s.builds.is_empty() {
            return div().text_color(c.muted).child(t(cx, "discover-versions-empty")).into_any_element();
        }
        let chosen = d.build.clone().or_else(|| technic_install::pick_build(s, None));
        let rows: Vec<AnyElement> = s
            .builds
            .iter()
            .take(60)
            .enumerate()
            .map(|(i, b)| {
                let selected = chosen.as_deref() == Some(b.as_str());
                let rec = s.recommended.as_deref() == Some(b.as_str());
                let latest = s.latest.as_deref() == Some(b.as_str());
                let b2 = b.clone();
                activatable(
                    div()
                        .id(("technic-build", i))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(40.))
                        .px(px(8.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .border_1()
                        .border_color(if selected { c.accent } else { gpui_kit::transparent_black() })
                        .when(selected, |d| d.bg(c.accent_soft))
                        .hover(move |s| s.bg(c.surface2))
                        .child(icon(
                            if selected { IconName::CircleCheck } else { IconName::Circle },
                            14.,
                            if selected { c.accent } else { c.subtle },
                        ))
                        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(b.clone()))
                        .when(rec, |d| d.child(pill(t(cx, "discover-technic-recommended"), c.success, c.success_soft)))
                        .when(latest, |d| d.child(pill(t(cx, "discover-technic-latest"), c.warning, c.warning_soft))),
                    cx,
                    move |this, _, cx| {
                        if let Some(d) = this.detail.as_mut() {
                            d.build = Some(b2.clone());
                        }
                        cx.notify();
                    },
                )
                .into_any_element()
            })
            .collect();
        div().flex().flex_col().gap(px(2.)).children(rows).into_any_element()
    }
}

impl Render for DiscoverState {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_placeholder(window, cx);
        let c = colors(cx);
        let cf = curseforge_enabled() || Self::mock(cx);
        let sources = segmented(
            "discover-source",
            PLATFORMS
                .iter()
                .map(|p| (SharedString::from(p.display_name()), *p == self.platform, *p != Platform::CurseForge || cf))
                .collect(),
            false,
            cx,
            |this, i, _, cx| this.set_platform_and_type(Some(PLATFORMS[i]), None, cx),
        );
        let types = platform_types(self.platform);
        let tabs = tab_strip(
            "discover-type",
            types.iter().map(|ty| (t(cx, type_label_id(*ty)), *ty == self.ptype)).collect(),
            cx,
            |this, i, _, cx| {
                let ty = platform_types(this.platform)[i];
                this.set_platform_and_type(None, Some(ty), cx);
            },
        );
        let sort_open = self.menu == Some(Menu::Sort);
        let sort = div()
            .relative()
            .w(px(220.))
            .child(dropdown_trigger(
                "discover-sort",
                None,
                format!("{} {}", t(cx, "discover-sort"), t(cx, sort_label_id(self.sort))).into(),
                sort_open,
                cx,
                |this, _, cx| {
                    this.menu = if this.menu == Some(Menu::Sort) { None } else { Some(Menu::Sort) };
                    cx.notify();
                },
            ))
            .when(sort_open, |d| {
                let items = SORTS.iter().map(|s| (t(cx, sort_label_id(*s)), *s == self.sort)).collect();
                d.child(float(dropdown_menu("discover-sort-items", items, cx, |this, i, _, cx| {
                    this.sort = SORTS[i];
                    this.menu = None;
                    this.search(false, cx);
                })))
            });
        let count: Option<SharedString> =
            self.total.map(|n| ta(cx, "discover-results", crate::args![("count", n as i64)]));
        let cf_note = (!cf).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(c.subtle)
                .child(icon(IconName::KeyRound, 12., c.subtle))
                .child(t(cx, "discover-curseforge-no-key"))
        });
        let sidebar = self.render_sidebar(cx);
        let results = self.render_results(cx);
        let detail = self.render_detail(cx);
        div()
            .id("discover")
            .on_key_down(cx.listener(|this, ev: &gpui_kit::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && (this.detail.is_some() || this.menu.is_some()) {
                    cx.stop_propagation();
                    this.detail = None;
                    this.menu = None;
                    cx.notify();
                }
            }))
            .relative()
            .flex()
            .size_full()
            .on_click(cx.listener(|this, _, _, cx| {
                if this.menu.take().is_some() {
                    cx.notify();
                }
            }))
            .child(sidebar)
            .child(
                div()
                    .id("discover-main")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .px(px(28.))
                    .py(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(sources)
                            .when_some(cf_note, |d, n| d.child(n))
                            .child(div().flex_1())
                            .child(tabs),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(div().flex_1().child(
                                // `Styled::h`: `Input::h` only sizes multi-line inputs.
                                Styled::h(Input::new(&self.query), px(CONTROL_HEIGHT)).prefix(icon(
                                    IconName::Search,
                                    16.,
                                    c.muted,
                                )),
                            ))
                            .child({
                                let loading = matches!(self.results, Load::Loading);
                                let tip: SharedString = crate::services::shortcuts::tooltip(
                                    &t(cx, "discover-refresh"),
                                    crate::shortcuts::ShortcutAction::Refresh,
                                    cx,
                                )
                                .into();
                                let b = icon_button("discover-refresh", IconName::RefreshCw, CONTROL_HEIGHT, true, cx)
                                    .tab_index(0)
                                    .tooltip(move |w, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                    });
                                if loading {
                                    b.opacity(0.5).cursor_default()
                                } else {
                                    b.on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                                }
                            })
                            .when(matches!(self.platform, Platform::Modrinth | Platform::CurseForge), |d| {
                                d.child(sort)
                            }),
                    )
                    .when_some(count, |d, n| d.child(div().text_size(px(12.)).text_color(c.muted).child(n)))
                    .child(results),
            )
            .when_some(detail, |d, e| d.child(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_humanized() {
        assert_eq!(humanize_slug("world-generation"), "World generation");
        assert_eq!(humanize_slug(""), "");
    }

    #[test]
    fn days_since_parses_rfc3339() {
        let now = time::OffsetDateTime::now_utc() - time::Duration::days(3);
        let s = now.format(&time::format_description::well_known::Rfc3339).unwrap();
        assert_eq!(days_since(&s), Some(3));
        assert_eq!(days_since("nope"), None);
    }

    #[test]
    fn technic_and_ftb_only_list_modpacks() {
        assert_eq!(platform_types(Platform::Technic), &[ProjectType::Modpack]);
        assert_eq!(platform_types(Platform::Modrinth).len(), 5);
    }

    #[test]
    fn mock_rows_filter_by_query() {
        assert_eq!(mock_rows(Platform::Modrinth, ProjectType::Mod, "sod").len(), 1);
        assert_eq!(mock_rows(Platform::Modrinth, ProjectType::Modpack, "").len(), 3);
    }
}
