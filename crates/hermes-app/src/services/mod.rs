//! Services layer: the bridge between the GPUI views and the domain crates.
//!
//! Two GPUI globals form the stable extension point used by every screen:
//!
//! - [`Services`] — immutable handles to the domain services (`InstanceRepo`, `AccountManager`,
//!   `MetaClient`, `ModrinthClient`, icon library, data directories, HTTP client) plus the tokio
//!   handle. Read it with `Services::get(cx)`. Domain calls are async/blocking: run them through
//!   [`crate::rt::spawn`] / [`crate::rt::spawn_blocking`] (or as a job, see below), never on the UI
//!   thread.
//! - [`AppModels`] — observable GPUI entities with the app state. Read with `AppModels::get(cx)`,
//!   observe with `cx.observe(&models.instances, ...)` to re-render on change:
//!   - [`InstanceList`]: instances + groups + play-time totals, mutations (rename, move to group,
//!     duplicate, delete with undo, create...);
//!   - [`JobManager`]: background jobs (queue, per-instance lock, throttled progress, cancel, retry,
//!     failures as `UserFacingError`). Submit long work with [`JobManager::submit`];
//!   - [`AccountStore`]: accounts (`hermes-auth`), default account, offline accounts;
//!   - [`RunningSessions`]: running games, their log buffers and stop;
//!   - [`Settings`]: the global `config.toml` (`GlobalConfig`) with persistence;
//!   - [`Toasts`]: transient notifications (errors, "Undo");
//!   - [`content_watch::ContentRevisions`]: per-instance content revision (bumped by installs and
//!     every other content change; the Content tab reloads when it moves).
//!
//! Launcher self-update state lives in its own global ([`updates::UpdatesModel`]).
//!
//! Mock mode (`--mock` or `HERMES_MOCK=1`) fills the models with [`crate::mock`] data and never
//! touches the domain services (screenshots, UI work).

// `UserFacingError` (hermes-core) is the error contract of every job and UI-facing call; it is
// moved once per failure, so its size does not matter here.
#![allow(clippy::result_large_err)]

pub mod accounts;
pub mod bedrock;
pub mod content;
pub mod content_icons;
pub mod content_watch;
pub mod controls;
pub mod data_location;
pub mod datapacks;
pub mod errors;
pub mod game_links;
pub mod instances;
pub mod jarmods;
pub mod java;
pub mod jobs;
pub mod launch;
pub mod loader_change;
pub mod logs;
pub mod manual;
pub mod missing_files;
pub mod pack_apply;
pub mod pack_reinstall;
pub mod pack_updates;
pub mod quick_join;
pub mod server_hub;
pub mod servers;
pub mod sessions;
pub mod settings;
pub mod share_world;
pub mod shortcuts;
pub mod toasts;
pub mod tokens;
pub mod updates;

use std::sync::Arc;

use anyhow::Context as _;
use gpui_kit::{App, AppContext as _, Entity, Global};
use hermes_auth::{AccountManager, AuthConfig, MemoryTokenStore, TokenStore};
use hermes_instance::{IconLibrary, InstanceRepo};
use hermes_meta::MetaClient;
use hermes_net::{Downloader, HttpClient, HttpClientConfig};
use hermes_platforms::modrinth::ModrinthClient;
use hermes_store::DataDirs;
use tokio::runtime::Handle;

pub use accounts::AccountStore;
pub use errors::{user_error, user_error_from};
pub use instances::InstanceList;
pub use jobs::{JobCtx, JobEvent, JobManager, JobRequest};
pub use sessions::RunningSessions;
pub use settings::Settings;
pub use toasts::{ToastKind, Toasts};

/// Environment variable overriding the data root (tests, screenshots, development).
pub const DATA_DIR_ENV: &str = hermes_store::location::DATA_DIR_ENV;
/// Environment variable enabling mock data (`1`/`true`); same as the `--mock` argument.
pub const MOCK_ENV: &str = "HERMES_MOCK";

/// `true` when the app runs on mock data (`--mock` or `HERMES_MOCK=1`).
pub fn mock_requested() -> bool {
    std::env::args().any(|a| a == "--mock")
        || std::env::var(MOCK_ENV).is_ok_and(|v| matches!(v.as_str(), "1" | "true" | "yes"))
}

/// Resolves the data directories (`hermes_store::location`): `HERMES_DATA_DIR` (everything under
/// one root), else the `hermes.toml` bootstrap file, else folders next to the executable, else the
/// OS folders.
pub fn data_location() -> anyhow::Result<hermes_store::Resolved> {
    let resolved = hermes_store::location::resolve(&hermes_store::location::Environment::current())
        .context("could not resolve the data directories")?;
    if let Some(e) = &resolved.bootstrap_error {
        tracing::warn!("ignoring the data location file: {e}");
    }
    Ok(resolved)
}

/// Handles to the domain services (GPUI global). Cheap to clone pieces out of it.
pub struct Services {
    pub dirs: DataDirs,
    /// How `dirs` was chosen (Settings → Folders, migration offer, fallback notice).
    pub location: hermes_store::Resolved,
    /// Data root overridden by `HERMES_DATA_DIR` (development/tests).
    pub custom_root: bool,
    pub mock: bool,
    pub tokio: Handle,
    pub http: HttpClient,
    /// Hash-verifying downloader (shared limits).
    pub downloader: Arc<Downloader>,
    pub repo: Arc<InstanceRepo>,
    pub icons: Arc<IconLibrary>,
    pub meta: Arc<MetaClient>,
    pub modrinth: Arc<ModrinthClient>,
    /// `None` when `accounts.json` could not be read (the error is logged; accounts are disabled).
    pub accounts: Option<Arc<AccountManager>>,
}

impl Global for Services {}

impl Services {
    /// Builds the services. Called once before the GPUI app starts.
    pub fn init(tokio: Handle, mock: bool) -> anyhow::Result<Self> {
        let location = data_location()?;
        let dirs = location.dirs.clone();
        let custom_root = matches!(location.location, hermes_store::Location::Override(_));
        if !mock && let Err(e) = dirs.ensure() {
            tracing::warn!("could not create the data directories: {e}");
        }
        let http = HttpClient::new(HttpClientConfig::default()).context("could not build the HTTP client")?;
        let downloader = Arc::new(Downloader::new(http.clone(), 8));
        let repo = Arc::new(InstanceRepo::new(dirs.clone()));
        let icons = Arc::new(IconLibrary::for_data(&dirs));
        let meta = Arc::new(MetaClient::new(http.clone(), dirs.clone()));
        let modrinth = Arc::new(ModrinthClient::new(http.clone()));
        let tokens: Arc<dyn TokenStore> = if mock {
            Arc::new(MemoryTokenStore::new())
        } else {
            Arc::new(tokens::VaultTokenStore::open(&dirs, custom_root))
        };
        let accounts = if mock {
            None
        } else {
            match AccountManager::open(&dirs, http.clone(), AuthConfig::from_env(), tokens) {
                Ok(m) => Some(Arc::new(m)),
                Err(e) => {
                    tracing::warn!("accounts unavailable: {e}");
                    None
                }
            }
        };
        Ok(Self { dirs, location, custom_root, mock, tokio, http, downloader, repo, icons, meta, modrinth, accounts })
    }

    pub fn get(cx: &App) -> &Services {
        cx.global::<Services>()
    }
}

/// Observable app state (GPUI global holding the entities).
#[derive(Clone)]
pub struct AppModels {
    pub instances: Entity<InstanceList>,
    pub jobs: Entity<JobManager>,
    pub accounts: Entity<AccountStore>,
    pub sessions: Entity<RunningSessions>,
    pub settings: Entity<Settings>,
    pub toasts: Entity<Toasts>,
    /// Pending manual downloads of every instance + the Downloads watcher.
    pub missing: Entity<missing_files::MissingFiles>,
    /// Per-instance content revisions (installed/removed/renamed content files).
    pub content: Entity<content_watch::ContentRevisions>,
    /// Bedrock Edition on this PC (install, worlds, servers, ownership).
    pub bedrock: Entity<bedrock::BedrockInfo>,
}

impl Global for AppModels {}

impl AppModels {
    /// Creates the models and starts the initial loads. Requires the [`Services`] global.
    pub fn init(cx: &mut App) {
        let mock = Services::get(cx).mock;
        let settings = cx.new(|_| Settings::new());
        let toasts = cx.new(|_| Toasts::new());
        let jobs = cx.new(JobManager::new);
        let sessions = cx.new(|_| RunningSessions::new(mock));
        let instances = cx.new(|cx| InstanceList::new(mock, cx));
        let accounts = cx.new(|cx| AccountStore::new(mock, cx));
        let missing = cx.new(|cx| missing_files::MissingFiles::new(mock, instances.clone(), jobs.clone(), cx));
        // A job that just created its instance (new instance, modpack import): list it right away
        // so the library shows it as installing instead of waiting for the job to finish.
        let list = instances.clone();
        let content = cx.new(|_| content_watch::ContentRevisions::new());
        let revisions = content.clone();
        cx.subscribe(&jobs, move |_, ev: &JobEvent, cx| match ev {
            JobEvent::InstanceBound(_) => list.update(cx, |l, cx| l.refresh(cx)),
            // Installs, updates and loader changes: the Content tab and Discover reload.
            JobEvent::ContentChanged(id) => revisions.update(cx, |r, cx| r.bump(id, cx)),
        })
        .detach();
        let bedrock = cx.new(|_| bedrock::BedrockInfo::new(mock));
        cx.set_global(AppModels {
            bedrock,
            instances: instances.clone(),
            jobs,
            accounts,
            sessions,
            settings,
            toasts,
            missing,
            content,
        });
        instances.update(cx, |list, cx| list.refresh(cx));
        if mock {
            mock_jobs(&models_jobs(cx), cx);
        }
    }

    pub fn get(cx: &App) -> AppModels {
        cx.global::<AppModels>().clone()
    }
}

fn models_jobs(cx: &App) -> Entity<JobManager> {
    AppModels::get(cx).jobs
}

/// Jobs that never finish, so the tasks panel has content in mock mode.
fn mock_jobs(jobs: &Entity<JobManager>, cx: &mut App) {
    use hermes_core::jobs::JobKind;
    use hermes_core::{Message, Stage};
    let specs: [(&str, Stage, f32, Option<&str>); 2] = [
        ("Mekanism Solo", Stage::DownloadingLibraries, 0.62, Some("mekanism")),
        ("Xaero's World Map 24.6.1", Stage::DownloadingContent, 0.64, None),
    ];
    for (name, stage, fraction, instance) in specs {
        let mut request =
            JobRequest::new(JobKind::InstallInstance, Message::new("job-update-content").arg("name", name));
        if let Some(i) = instance {
            request = request.instance(i);
        }
        jobs.update(cx, |j, cx| {
            j.submit(
                request,
                move |ctx| {
                    let stage = stage.clone();
                    async move {
                        ctx.stage(stage);
                        ctx.fraction(fraction);
                        std::future::pending::<()>().await;
                        Ok(())
                    }
                },
                |_: (), _| {},
                cx,
            );
        });
    }
    // A content install that failed on a file its author only lets users download by hand (the
    // tasks panel renders the error's actions as buttons). Only with `HERMES_MOCK_MANUAL=job`.
    let wanted = std::env::var("HERMES_MOCK_MANUAL").is_ok_and(|v| v == "job");
    let blocked =
        crate::mock::pending_manual().remove("cobblemon").and_then(|v| v.into_iter().next()).filter(|_| wanted);
    if let Some(file) = blocked {
        let request = JobRequest::new(
            JobKind::UpdateContent,
            Message::new("job-update-content").arg("name", "Xaero's World Map"),
        )
        .instance("cobblemon");
        jobs.update(cx, |j, cx| {
            j.submit(
                request,
                move |_| {
                    let err = hermes_platforms::PlatformError::ManualDownload(Box::new(file.download.clone()))
                        .to_user_error();
                    async move { Err::<(), _>(err) }
                },
                |_: (), _| {},
                cx,
            );
        });
    }
}
