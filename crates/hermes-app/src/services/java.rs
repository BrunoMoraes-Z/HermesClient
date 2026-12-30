//! Java helpers for the instance and settings screens (detection and downloads through
//! `hermes-java`).

use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::App;
use hermes_core::Message;
use hermes_core::jobs::JobKind;
use hermes_java::{RuntimeInstaller, RuntimeProvider, RuntimeRequest};

use crate::services::errors::user_error;
use crate::services::{AppModels, JobRequest, Services};

/// Bumped after a download, so screens holding a list of installed Javas detect again.
static INSTALLS_EPOCH: AtomicU64 = AtomicU64::new(0);

pub fn installs_epoch() -> u64 {
    INSTALLS_EPOCH.load(Ordering::Relaxed)
}

/// A distribution the user can download from the Java settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Distribution {
    pub provider: RuntimeProvider,
    /// Product name (not translated).
    pub name: &'static str,
    /// Java majors offered.
    pub majors: &'static [u32],
}

pub const DISTRIBUTIONS: [Distribution; 3] = [
    Distribution { provider: RuntimeProvider::Mojang, name: "Mojang", majors: &[8, 16, 17, 21, 25] },
    Distribution { provider: RuntimeProvider::Adoptium, name: "Eclipse Temurin", majors: &[8, 11, 17, 21, 25] },
    Distribution { provider: RuntimeProvider::Azul, name: "Azul Zulu", majors: &[8, 11, 17, 21, 25] },
];

/// Display name of a managed runtime's origin (`None` for imported copies).
pub fn distribution_name(provider: RuntimeProvider) -> Option<&'static str> {
    DISTRIBUTIONS.iter().find(|d| d.provider == provider).map(|d| d.name)
}

/// Whether a Java download is queued or running.
pub fn download_active(cx: &App) -> bool {
    AppModels::get(cx).jobs.read(cx).jobs().any(|j| j.is_active() && j.request.kind == JobKind::InstallJava)
}

/// Downloads (or updates) a managed runtime as a background job.
pub fn download(dist: Distribution, major: u32, cx: &mut App) {
    let services = Services::get(cx);
    if services.mock || download_active(cx) {
        return;
    }
    let (http, java_dir) = (services.http.clone(), services.dirs.java());
    let title = Message::new("job-install-java").arg("major", major).arg("vendor", dist.name);
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::InstallJava, title),
            move |ctx| {
                let installer = RuntimeInstaller::new(http.clone(), java_dir.clone());
                async move {
                    let request = RuntimeRequest::native(major, None);
                    let sink = ctx.sink();
                    // Boxed: the installer's future is not `Send` for every lifetime otherwise.
                    let install: std::pin::Pin<Box<dyn Future<Output = _> + Send + '_>> =
                        Box::pin(installer.install_from(dist.provider, &request, sink.as_ref(), &ctx.cancel));
                    install.await.map(|_| ()).map_err(|e| user_error(&e))
                }
            },
            |(), cx| {
                INSTALLS_EPOCH.fetch_add(1, Ordering::Relaxed);
                cx.refresh_windows();
            },
            cx,
        );
    });
}

/// Java major the game version most likely needs, without the version JSON (header chip,
/// recommendations). The launcher uses `javaVersion.majorVersion` from the version JSON.
pub fn guess_java_major(game_version: &str) -> u32 {
    let mut parts = game_version.split(['.', '-', ' ']);
    let first = parts.next().unwrap_or("");
    let second = parts.next().and_then(|p| p.parse::<u32>().ok());
    let third = parts.next().and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
    match (first, second) {
        ("1", Some(minor)) if minor >= 21 => 21,
        ("1", Some(20)) if third >= 5 => 21,
        ("1", Some(minor)) if minor >= 18 => 17,
        ("1", Some(17)) => 16,
        ("1", Some(_)) => 8,
        // New year-based versions (26.x) and snapshots: newest LTS.
        (y, _) if y.parse::<u32>().is_ok_and(|y| y >= 26) => 25,
        _ => 8,
    }
}

/// Detected Javas for mock mode (screenshots).
pub fn mock_installs() -> Vec<hermes_java::JavaInstall> {
    use hermes_java::{Arch, JavaInstall, JavaSource, VmKind};
    let j = |home: &str, major: u32, version: &str, vendor: &str, source: JavaSource| JavaInstall {
        path: std::path::PathBuf::from(format!("{home}\\bin\\javaw.exe")),
        home: std::path::PathBuf::from(home),
        major,
        version: version.into(),
        vendor: vendor.into(),
        arch: Arch::X64,
        vm: VmKind::default(),
        source,
        other_sources: Vec::new(),
    };
    vec![
        j("C:\\HermesClient\\java\\temurin-21", 21, "21.0.5", "Eclipse Adoptium", JavaSource::Managed),
        j("C:\\Program Files\\Zulu\\zulu-17", 17, "17.0.13", "Azul Systems, Inc.", JavaSource::Registry),
        j("C:\\Program Files\\Microsoft\\jdk-21.0.4", 21, "21.0.4", "Microsoft", JavaSource::Path),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_major() {
        assert_eq!(guess_java_major("1.21.1"), 21);
        assert_eq!(guess_java_major("1.20.6"), 21);
        assert_eq!(guess_java_major("1.20.1"), 17);
        assert_eq!(guess_java_major("1.17.1"), 16);
        assert_eq!(guess_java_major("1.12.2"), 8);
        assert_eq!(guess_java_major("b1.7.3"), 8);
        assert_eq!(guess_java_major("26.3"), 25);
    }
}
