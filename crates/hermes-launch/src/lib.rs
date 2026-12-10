//! Launch pipeline: resolves, downloads, verifies and builds the `LaunchPlan`,
//! then runs it in the sandbox and supervises the session
//! (`docs/01-architecture.md` §6, `README.md`).
//!
//! ```text
//! let ctx = LaunchContext::new(dirs, http).with_forge_installer();
//! let creds = Credentials::for_account(&accounts, &account_id).await?;   // or Credentials::offline("Steve")
//! let prepared = prepare(&ctx, LaunchRequest::new(instance_id, creds), progress, &cancel).await?;
//! let mut session = launch(prepared, LaunchOptions::default()).await?;
//! let mut events = session.take_events().unwrap();                       // GameEvent::{Log, Sandbox, Request, Exited}
//! session.kill()?;                                                        // or wait()
//! ```
//!
//! - [`prepare`]: loads the instance (holding its lock), resolves the version JSON and the
//!   loader profile (Fabric/Quilt via `hermes-meta`; Forge/NeoForge via a [`LoaderInstaller`]),
//!   downloads and verifies the client, libraries (TOFU pins for hashless ones), log4j
//!   config and assets, extracts natives, selects/installs Java and prepares the arguments.
//! - [`launch`]: when sandboxed on Windows, maps the data root to a virtual drive
//!   (`hermes_sandbox::VirtualDrive`), builds the `LaunchPlan` with drive paths (classpath
//!   `@argfile` for Java 9+), spawns it through `hermes-sandbox`, streams parsed and redacted
//!   [`LogLine`]s and sandbox events, tracks play time and detects crashes.
//!
//! User-facing text: [`LaunchError`], [`LaunchWarning`] and [`ExitInfo`] implement
//! [`hermes_core::Localize`] (Fluent ids `launch-*` in `locales/`).

pub mod account;
pub mod args;
pub mod broker;
pub mod error;
pub mod files;
pub mod java;
pub mod loader;
pub mod logparse;
pub mod natives;
pub mod plan;
pub mod prepare;
pub mod session;
pub mod shim;

pub mod forge;
pub mod legacy;

use std::sync::Arc;

use hermes_meta::MetaClient;
use hermes_net::{Downloader, DownloaderOptions, HttpClient};
use hermes_store::DataDirs;
use hermes_store::config::{GlobalConfig, JavaDefaults};

pub use account::{Credentials, OFFLINE_TOKEN, UserType};
pub use broker::{BrokerContext, BrokerRejection, GameRequest};
pub use error::{LaunchAction, LaunchError, LaunchWarning, Result, SystemJavaStage};
pub use java::{JAVA_HOME_DRIVE_MIN_MAJOR, SelectedJava, import_system_java};
pub use loader::{LoaderInstallRequest, LoaderInstaller};
pub use logparse::{LogLine, LogParser, LogStream, Redactor};
pub use plan::{BuiltPlan, InstanceLayout, PreparedLaunch, QuickPlay};
pub use prepare::{LaunchRequest, prepare};
pub use session::{ExitInfo, GameEvent, GameSession, LaunchOptions, SessionControl, launch};

/// `Err(Cancelled)` once `cancel` fired. A function, not a closure borrowing the token:
/// closures holding references across `.await` make `prepare` fail `tokio::spawn`.
pub(crate) fn check_cancelled(cancel: &tokio_util::sync::CancellationToken) -> Result<()> {
    if cancel.is_cancelled() { Err(LaunchError::Cancelled) } else { Ok(()) }
}

/// Boxes a dependency's future as `Send`. Proving `Send` here, on the concrete future,
/// sidesteps the compiler's "`Send` is not general enough" limitation (rust-lang/rust#110338)
/// that appears when some `async fn`s taking references are nested inside `prepare`/`launch`,
/// which the UI spawns as ordinary tokio tasks.
pub(crate) fn send_boxed<'a, T>(
    fut: impl std::future::Future<Output = T> + Send + 'a,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>> {
    Box::pin(fut)
}

/// Fluent resources shipped by this crate.
pub const FLUENT_EN_US: &str = include_str!("../locales/en-US/hermes-launch.ftl");
pub const FLUENT_PT_BR: &str = include_str!("../locales/pt-BR/hermes-launch.ftl");

/// Shared services for launching (cheap to clone).
#[derive(Clone)]
pub struct LaunchContext {
    pub dirs: DataDirs,
    pub http: HttpClient,
    pub meta: MetaClient,
    pub downloader: Downloader,
    /// Global Java defaults (memory, GC, extra args) inherited by instances.
    pub java_defaults: JavaDefaults,
    /// Forge/NeoForge installer; `None` → those loaders fail with `UnsupportedLoader`.
    pub loader_installer: Option<Arc<dyn LoaderInstaller>>,
}

impl std::fmt::Debug for LaunchContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchContext")
            .field("dirs", &self.dirs)
            .field("loader_installer", &self.loader_installer.is_some())
            .finish_non_exhaustive()
    }
}

impl LaunchContext {
    pub fn new(dirs: DataDirs, http: HttpClient) -> Self {
        let mut opts = DownloaderOptions::default();
        opts.host_limits.insert("resources.download.minecraft.net".into(), 16);
        Self {
            meta: MetaClient::new(http.clone(), dirs.clone()),
            downloader: Downloader::with_options(http.clone(), opts),
            dirs,
            http,
            java_defaults: JavaDefaults::default(),
            loader_installer: None,
        }
    }

    /// Applies the global configuration (Java defaults, download limits).
    pub fn with_global_config(mut self, cfg: &GlobalConfig) -> Self {
        self.java_defaults = cfg.java.clone();
        let mut opts = DownloaderOptions {
            max_parallel: cfg.downloads.max_parallel.max(1),
            max_per_host: cfg.downloads.max_per_host.max(1),
            ..DownloaderOptions::default()
        };
        opts.host_limits.insert("resources.download.minecraft.net".into(), cfg.downloads.max_parallel.max(1));
        self.downloader = Downloader::with_options(self.http.clone(), opts);
        self
    }

    pub fn with_loader_installer(mut self, installer: Arc<dyn LoaderInstaller>) -> Self {
        self.loader_installer = Some(installer);
        self
    }

    /// Wires the built-in Forge/NeoForge installer (processors run sandboxed).
    pub fn with_forge_installer(self) -> Self {
        let installer = forge::ForgeInstaller::new(
            self.http.clone(),
            self.dirs.clone(),
            Arc::new(forge::SandboxedProcessorRunner::for_data_root(self.dirs.root.clone())),
        );
        self.with_loader_installer(Arc::new(installer))
    }
}

#[cfg(test)]
mod locale_tests {
    use std::collections::BTreeSet;

    fn ids(ftl: &str) -> BTreeSet<&str> {
        ftl.lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with(' ') && !l.starts_with('['))
            .filter_map(|l| l.split_once(" = ").map(|(k, _)| k.trim()))
            .collect()
    }

    #[test]
    fn locales_have_the_same_ids_and_cover_emitted_messages() {
        let en = ids(super::FLUENT_EN_US);
        let pt = ids(super::FLUENT_PT_BR);
        assert_eq!(en, pt);
        for id in EMITTED {
            assert!(en.contains(id), "missing Fluent id {id}");
        }
        assert!(en.iter().all(|i| i.starts_with("launch-") || i.starts_with("forge-")), "{en:?}");
    }

    const EMITTED: &[&str] = &[
        "launch-error-unsupported-loader",
        "launch-error-loader-version-missing",
        "launch-error-invalid-version",
        "launch-error-missing-library",
        "launch-error-java-not-found",
        "launch-error-java-incompatible",
        "launch-error-java-outside-data-root",
        "launch-error-system-java-sandbox",
        "launch-action-import-java",
        "launch-error-natives",
        "launch-error-io",
        "launch-error-command-line-too-long",
        "launch-error-cancelled",
        "launch-warning-java-outside-data-root",
        "launch-warning-java-newer",
        "launch-warning-unknown-placeholder",
        "launch-warning-library-pinned",
        "launch-exit-killed",
        "launch-exit-crashed",
        "launch-exit-early",
        "launch-exit-error",
        "launch-exit-ok",
    ];
}

#[cfg(test)]
mod send_tests {
    use std::sync::Arc;

    use hermes_core::ProgressSink;
    use tokio_util::sync::CancellationToken;

    /// Compile-time check: the UI spawns `prepare` + `launch` as a normal tokio task.
    #[allow(dead_code)]
    fn prepare_and_launch_can_be_spawned(
        ctx: crate::LaunchContext,
        req: crate::LaunchRequest,
        progress: Arc<dyn ProgressSink>,
        cancel: CancellationToken,
    ) {
        drop(tokio::spawn(async move {
            let prepared = crate::prepare(&ctx, req, progress, &cancel).await?;
            crate::launch(prepared, crate::LaunchOptions::default()).await
        }));
    }
}
