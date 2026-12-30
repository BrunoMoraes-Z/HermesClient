//! Java runtime selection for a launch (docs/01 §6.6, docs/04 §2).
//!
//! Default (`JavaMode::Managed`): a Hermes-managed runtime under `<data>/java`
//! (installed on demand). Managed runtimes live inside the data root, so they
//! are reachable through the virtual drive and work in the AppContainer for
//! every JDK version. System Java (`Auto`/`Path`) outside the data root is
//! flagged; sandboxed, JDK 24+ runs from a second virtual drive mapped to its
//! home ([`JAVA_HOME_DRIVE_MIN_MAJOR`], see `session::launch`), and
//! [`import_system_java`] copies it into the data root when that fails.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hermes_core::ProgressSink;
use hermes_core::instance::{JavaMode, JavaSettings};
use hermes_java::{
    Arch, DiscoverOptions, OsKind, PROBE_TIMEOUT, RuntimeInstaller, RuntimeRequest, SelectPrefs, VmKind,
    detect_installs, launch_binary_for, list_managed_preferred, locate_java_home, probe_binary_for, probe_java,
    select_for,
};
use tokio_util::sync::CancellationToken;

use crate::LaunchContext;
use crate::error::{LaunchError, LaunchWarning, Result};

/// From this major on, a system Java outside the data root is run sandboxed
/// from its own virtual drive (JDK 24+ loads `java.security` through
/// `toRealPath()`, which the AppContainer cannot do on host paths like
/// `C:\Program Files\...`).
pub const JAVA_HOME_DRIVE_MIN_MAJOR: u32 = 24;

/// The Java a launch will use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedJava {
    /// Launch binary (`javaw.exe` on Windows when present).
    pub path: PathBuf,
    /// `JAVA_HOME`.
    pub home: PathBuf,
    pub major: u32,
    pub vm: VmKind,
    /// Installed by Hermes under `<data>/java`.
    pub managed: bool,
}

impl SelectedJava {
    /// Whether the runtime lives inside `root` (reachable through the virtual drive).
    pub fn inside(&self, root: &Path) -> bool {
        self.home.starts_with(root)
    }

    /// Whether a sandboxed launch must expose the Java home through its own
    /// virtual drive (system JDK 24+ outside `root`).
    pub fn needs_home_drive(&self, root: &Path) -> bool {
        self.major >= JAVA_HOME_DRIVE_MIN_MAJOR && !self.inside(root)
    }
}

/// "Import into managed runtimes": copies the system Java at `home` into
/// `<data>/java/imported-<vendor>-<major>-<arch>/` (SHA-256 manifest, progress
/// through `progress`) and returns it as a managed [`SelectedJava`]. `Auto`
/// instances pick the copy automatically (managed runtimes rank first);
/// `Path` instances should store the returned `path`.
pub async fn import_system_java(
    ctx: &LaunchContext,
    home: &Path,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<SelectedJava> {
    let rt = hermes_java::import_runtime(&ctx.dirs.java(), home, progress, cancel)
        .await
        .map_err(|e| LaunchError::from(e).normalize())?;
    let vm = match probe_java(&rt.java_bin, PROBE_TIMEOUT).await {
        Ok(p) => VmKind::from_vm_name(&p.vm_name),
        Err(_) => VmKind::HotSpot,
    };
    Ok(SelectedJava { path: rt.launch_bin, home: rt.home, major: rt.meta.major, vm, managed: true })
}

fn java_in(home: &Path) -> PathBuf {
    home.join("bin").join(if cfg!(windows) { "java.exe" } else { "java" })
}

/// Already-installed managed runtime for `major` on this OS/arch.
pub fn find_managed(java_dir: &Path, major: u32) -> Option<SelectedJava> {
    let (os, arch) = (OsKind::current(), Arch::current());
    list_managed_preferred(java_dir).into_iter().find_map(|(dir, meta)| {
        if meta.major != major || meta.os != os || meta.arch != arch {
            return None;
        }
        let home = locate_java_home(&dir)?;
        Some(SelectedJava { path: launch_binary_for(&java_in(&home)), home, major, vm: VmKind::HotSpot, managed: true })
    })
}

async fn managed(
    ctx: &LaunchContext,
    major: u32,
    component: Option<String>,
    progress: &Arc<dyn ProgressSink>,
    cancel: &CancellationToken,
) -> Result<SelectedJava> {
    if let Some(j) = find_managed(&ctx.dirs.java(), major) {
        return Ok(j);
    }
    let installer = RuntimeInstaller::new(ctx.http.clone(), ctx.dirs.java());
    let request = RuntimeRequest::native(major, component);
    let rt = crate::send_boxed(installer.install(&request, progress.as_ref(), cancel))
        .await
        .map_err(|e| LaunchError::from(e).normalize())?;
    Ok(SelectedJava { path: rt.launch_bin, home: rt.home, major, vm: VmKind::HotSpot, managed: true })
}

/// Picks (or installs) the Java for `required` according to the instance settings.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn select_java(
    ctx: &LaunchContext,
    settings: &JavaSettings,
    required: u32,
    component: Option<String>,
    java8_only: bool,
    progress: &Arc<dyn ProgressSink>,
    cancel: &CancellationToken,
    warnings: &mut Vec<LaunchWarning>,
) -> Result<SelectedJava> {
    let selected = match settings.mode {
        JavaMode::Managed => managed(ctx, required, component, progress, cancel).await?,
        JavaMode::Auto => {
            let java_dir = ctx.dirs.java();
            let installs =
                detect_installs(&DiscoverOptions::from_env(&java_dir), &java_dir.join("detected.json")).await;
            let prefs = SelectPrefs { java8_only, ..SelectPrefs::default() };
            match select_for(required, &installs, &prefs) {
                Some(j) => SelectedJava {
                    path: launch_binary_for(&j.path),
                    home: j.home.clone(),
                    major: j.major,
                    vm: j.vm,
                    managed: j.home.starts_with(&java_dir),
                },
                None => managed(ctx, required, component, progress, cancel).await?,
            }
        }
        JavaMode::Path => {
            let Some(path) = settings.path.clone() else {
                return Err(LaunchError::JavaNotFound { major: required });
            };
            let probe = probe_java(&probe_binary_for(&path), PROBE_TIMEOUT).await?;
            let vm = VmKind::from_vm_name(&probe.vm_name);
            SelectedJava {
                path: launch_binary_for(&path),
                home: probe.home.clone(),
                major: probe.major,
                vm,
                managed: false,
            }
        }
    };
    if selected.major < required || (java8_only && selected.major != 8) {
        return Err(LaunchError::JavaIncompatible { path: selected.path, required, actual: selected.major });
    }
    if selected.major > required {
        warnings.push(LaunchWarning::JavaNewer { required, actual: selected.major });
    }
    if !selected.inside(&ctx.dirs.root) {
        warnings.push(LaunchWarning::JavaOutsideDataRoot { path: selected.home.clone(), major: selected.major });
    }
    Ok(selected)
}
