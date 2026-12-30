//! Java runtime for a server (`hermes-java`): the major comes from the catalog
//! ([`crate::ResolvedServer::java_major`], stored as [`crate::ServerConfig::java_major`]).

use std::path::PathBuf;

use hermes_core::ProgressSink;
use hermes_core::instance::JavaMode;
use hermes_java::{
    Arch, DiscoverOptions, OsKind, PROBE_TIMEOUT, RuntimeInstaller, RuntimeRequest, SelectPrefs, detect_installs,
    list_managed_preferred, locate_java_home, probe_binary_for, probe_java, select_for,
};
use hermes_net::HttpClient;
use hermes_store::DataDirs;
use tokio_util::sync::CancellationToken;

use crate::error::{LocalServerError, Result};
use crate::server::ServerJava;

/// The Java a server runs with. Always the console binary (`java.exe`, not `javaw.exe`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerRuntime {
    pub java: PathBuf,
    pub home: PathBuf,
    pub major: u32,
    /// Installed by Hermes under `<data>/java`.
    pub managed: bool,
}

fn java_bin(home: &std::path::Path) -> PathBuf {
    home.join("bin").join(if cfg!(windows) { "java.exe" } else { "java" })
}

/// Picks (or installs) the runtime: `Managed` → a Hermes runtime for `required` (downloaded
/// when missing); `Auto` → the best detected install, else managed; `Path` → that binary,
/// which must be compatible. `java8_only`: Forge ≤ 1.16 era servers.
pub async fn select_runtime(
    dirs: &DataDirs,
    http: &HttpClient,
    settings: &ServerJava,
    required: u32,
    java8_only: bool,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<ServerRuntime> {
    let required = if java8_only { 8 } else { required.max(8) };
    let picked = match settings.mode {
        JavaMode::Managed => managed(dirs, http, required, progress, cancel).await?,
        JavaMode::Auto => {
            let java_dir = dirs.java();
            let installs =
                detect_installs(&DiscoverOptions::from_env(&java_dir), &java_dir.join("detected.json")).await;
            let prefs = SelectPrefs { java8_only, ..SelectPrefs::default() };
            match select_for(required, &installs, &prefs) {
                Some(j) => ServerRuntime {
                    java: java_bin(&j.home),
                    managed: j.home.starts_with(&java_dir),
                    home: j.home,
                    major: j.major,
                },
                None => managed(dirs, http, required, progress, cancel).await?,
            }
        }
        JavaMode::Path => {
            let path = settings.path.clone().ok_or(LocalServerError::JavaMissing { major: required })?;
            let probe = probe_java(&probe_binary_for(&path), PROBE_TIMEOUT).await?;
            ServerRuntime { java: java_bin(&probe.home), home: probe.home, major: probe.major, managed: false }
        }
    };
    if picked.major < required || (java8_only && picked.major != 8) {
        return Err(LocalServerError::JavaMissing { major: required });
    }
    Ok(picked)
}

/// Already-installed managed runtime for exactly `major`.
pub fn find_managed(dirs: &DataDirs, major: u32) -> Option<ServerRuntime> {
    let (os, arch) = (OsKind::current(), Arch::current());
    list_managed_preferred(&dirs.java()).into_iter().find_map(|(dir, meta)| {
        if meta.major != major || meta.os != os || meta.arch != arch {
            return None;
        }
        let home = locate_java_home(&dir)?;
        Some(ServerRuntime { java: java_bin(&home), home, major, managed: true })
    })
}

async fn managed(
    dirs: &DataDirs,
    http: &HttpClient,
    major: u32,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<ServerRuntime> {
    if let Some(r) = find_managed(dirs, major) {
        return Ok(r);
    }
    let installer = RuntimeInstaller::new(http.clone(), dirs.java());
    let rt = installer.install(&RuntimeRequest::native(major, None), progress, cancel).await?;
    Ok(ServerRuntime { java: rt.java_bin, home: rt.home, major, managed: true })
}
