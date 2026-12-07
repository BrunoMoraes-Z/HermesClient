//! Hook for loaders that need an installer (Forge/NeoForge).
//!
//! `prepare` resolves Fabric/Quilt through `hermes_meta::MetaClient::loader_profile`.
//! Forge and NeoForge need their installer (processors run in the sandbox), which
//! lives in [`crate::forge`]. The pipeline talks to it through the small
//! [`LoaderInstaller`] trait so the two can evolve independently; without an
//! installer configured in [`crate::LaunchContext`], Forge/NeoForge instances fail
//! with [`LaunchError::UnsupportedLoader`].

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use hermes_core::{LoaderKind, ProgressSink};
use hermes_meta::VersionJson;
use tokio_util::sync::CancellationToken;

use crate::error::{LaunchError, Result};

/// Input of [`LoaderInstaller::install`].
#[derive(Debug, Clone)]
pub struct LoaderInstallRequest {
    pub kind: LoaderKind,
    pub game_version: String,
    pub loader_version: String,
    /// Vanilla version JSON (unmerged).
    pub vanilla: VersionJson,
    /// `versions/<game>/<game>.jar` (downloaded by the installer if missing).
    pub minecraft_jar: PathBuf,
    /// Java selected for the game version (used to run processors).
    pub java: PathBuf,
}

/// Installs a loader and returns its profile (`inheritsFrom` = vanilla), to be
/// merged with `MetaClient::resolve`.
#[async_trait]
pub trait LoaderInstaller: Send + Sync {
    async fn install(
        &self,
        req: &LoaderInstallRequest,
        progress: Arc<dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Result<VersionJson>;
}

#[async_trait]
impl LoaderInstaller for crate::forge::ForgeInstaller {
    async fn install(
        &self,
        req: &LoaderInstallRequest,
        progress: Arc<dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Result<VersionJson> {
        let r = crate::forge::ForgeInstallRequest {
            kind: req.kind,
            game_version: req.game_version.clone(),
            loader_version: req.loader_version.clone(),
            vanilla: req.vanilla.clone(),
            minecraft_jar: req.minecraft_jar.clone(),
            java: req.java.clone(),
        };
        let installed = crate::forge::ForgeInstaller::install(self, &r, progress, cancel).await?;
        Ok(installed.version)
    }
}

pub(crate) fn unsupported(kind: LoaderKind) -> LaunchError {
    LaunchError::UnsupportedLoader { kind, detail: "no loader installer configured".into() }
}
