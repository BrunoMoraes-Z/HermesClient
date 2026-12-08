//! Real import of a system Java into a temporary managed folder (`import_runtime`).
//! Gated: `#[ignore]` and `HERMES_E2E=1`. Source: `HERMES_IMPORT_JAVA_HOME`, or the
//! newest JDK found by discovery outside the temporary folder.
//!
//! ```text
//! $env:HERMES_E2E="1"; cargo test -p hermes-java --test import_real -- --ignored --nocapture
//! ```

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use hermes_core::{LogLevel, ProgressSink, Stage};
use hermes_java::{
    DiscoverOptions, RuntimeProvider, detect_installs, import_runtime, list_managed, read_import_manifest,
    verify_import,
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Counter {
    bytes: AtomicU64,
    items: AtomicU64,
}

impl ProgressSink for Counter {
    fn stage(&self, _: Stage) {}
    fn bytes(&self, done: u64, _: Option<u64>) {
        self.bytes.store(done, Ordering::Relaxed);
    }
    fn items(&self, done: u32, _: u32) {
        self.items.store(u64::from(done), Ordering::Relaxed);
    }
    fn log(&self, _: LogLevel, _: &str) {}
}

#[tokio::test]
#[ignore = "copies a real Java installation (HERMES_E2E=1)"]
async fn imports_a_system_jdk() {
    if std::env::var("HERMES_E2E").as_deref() != Ok("1") {
        eprintln!("HERMES_E2E != 1; skipping");
        return;
    }
    let java_dir = tempfile::tempdir().unwrap();
    let source = match std::env::var_os("HERMES_IMPORT_JAVA_HOME") {
        Some(p) => PathBuf::from(p),
        None => {
            let installs =
                detect_installs(&DiscoverOptions::from_env(java_dir.path()), &java_dir.path().join("detected.json"))
                    .await;
            for i in &installs {
                eprintln!("found Java {} {} at {}", i.major, i.vendor, i.home.display());
            }
            let Some(best) = installs.into_iter().max_by_key(|i| i.major) else {
                eprintln!("no Java found; skipping");
                return;
            };
            best.home
        }
    };
    eprintln!("importing {}", source.display());
    let progress = Counter::default();
    let started = std::time::Instant::now();
    let rt = import_runtime(java_dir.path(), &source, &progress, &CancellationToken::new()).await.unwrap();
    eprintln!(
        "imported into {} in {:.1} s ({} files, {} MB)",
        rt.dir.display(),
        started.elapsed().as_secs_f64(),
        progress.items.load(Ordering::Relaxed),
        progress.bytes.load(Ordering::Relaxed) / (1024 * 1024)
    );
    assert!(rt.dir.file_name().unwrap().to_string_lossy().starts_with("imported-"));
    assert_eq!(rt.meta.provider, RuntimeProvider::Imported);
    assert!(rt.java_bin.is_file());
    let manifest = read_import_manifest(&rt.dir).unwrap();
    assert_eq!(manifest.major, rt.meta.major);
    assert!(manifest.files.iter().any(|f| f.path == "release" || f.path.starts_with("bin/")));
    assert!(verify_import(&rt.dir).unwrap().is_empty());
    // Listed as a managed runtime.
    assert!(list_managed(java_dir.path()).iter().any(|(d, m)| *d == rt.dir && m.provider == RuntimeProvider::Imported));
    // Re-importing replaces the previous copy atomically.
    let again =
        import_runtime(java_dir.path(), &source, &hermes_core::NullProgress, &CancellationToken::new()).await.unwrap();
    assert_eq!(again.dir, rt.dir);
    assert_eq!(list_managed(java_dir.path()).len(), 1);
}
