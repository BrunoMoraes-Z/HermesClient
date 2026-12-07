//! Real installation against the official Maven repositories, with processors running in the
//! sandbox (AppContainer, network blocked). Needs internet and installed JDKs:
//!
//! ```text
//! $env:HERMES_E2E="1"; cargo test -p hermes-launch --lib forge::e2e -- --ignored --nocapture
//! ```
//!
//! Java: `HERMES_E2E_JAVA17` / `HERMES_E2E_JAVA21` (default `C:\Program Files\Java\jdk-{17,21}`).
//! `HERMES_E2E_KEEP=1` keeps the temporary data root. `HERMES_E2E_NO_VDRIVE=1` runs without the
//! virtual drive (diagnostics).

use std::time::Instant;

use hermes_core::LogLevel;
use hermes_meta::{CachePolicy, MetaClient};
use hermes_net::HttpClientConfig;

use super::*;

struct PrintProgress;

impl ProgressSink for PrintProgress {
    fn stage(&self, stage: Stage) {
        eprintln!("[stage] {stage:?}");
    }
    fn bytes(&self, _: u64, _: Option<u64>) {}
    fn items(&self, _: u32, _: u32) {}
    fn log(&self, level: LogLevel, msg: &str) {
        eprintln!("[{level:?}] {msg}");
    }
}

fn java(env: &str, default: &str) -> PathBuf {
    std::env::var_os(env)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

async fn install_real(
    meta: &MetaClient,
    installer: &ForgeInstaller,
    dirs: &DataDirs,
    kind: LoaderKind,
    game: &str,
    java: PathBuf,
) -> std::result::Result<InstalledLoader, String> {
    let versions = meta
        .loader_versions(kind, game, CachePolicy::Normal)
        .await
        .map_err(|e| e.to_string())?;
    let chosen = versions
        .iter()
        .find(|v| v.recommended)
        .or_else(|| versions.iter().find(|v| v.stable))
        .ok_or("no loader version")?;
    eprintln!(
        "== {kind} {} for {game} (java {})",
        chosen.maven_version,
        java.display()
    );
    let vanilla = meta
        .version_json_by_id(game, CachePolicy::Normal)
        .await
        .map_err(|e| e.to_string())?;
    let req = ForgeInstallRequest {
        kind,
        game_version: game.into(),
        loader_version: chosen.maven_version.clone(),
        vanilla,
        minecraft_jar: dirs.versions().join(game).join(format!("{game}.jar")),
        java,
    };
    let started = Instant::now();
    let result = installer
        .install(&req, Arc::new(PrintProgress), &CancellationToken::new())
        .await;
    let elapsed = started.elapsed();
    match result {
        Ok(out) => {
            eprintln!(
                "== OK {kind} {} in {elapsed:.1?}: {} files, profile {}",
                out.maven_version,
                out.files.len(),
                out.profile_path.display()
            );
            // The cached profile is what hermes-meta serves, merged on top of vanilla.
            let merged = meta
                .resolved_loader_version(kind, game, &chosen.maven_version)
                .await
                .map_err(|e| e.to_string())?;
            eprintln!(
                "   merged: mainClass={:?} libraries={}",
                merged.main_class,
                merged.libraries.len()
            );
            let again = Instant::now();
            let cached = installer
                .install(&req, Arc::new(PrintProgress), &CancellationToken::new())
                .await
                .map_err(|e| e.to_string())?;
            assert!(cached.from_cache);
            eprintln!("   reinstall skipped (cache) in {:.1?}", again.elapsed());
            Ok(out)
        }
        Err(e) => {
            eprintln!("== FAILED {kind} after {elapsed:.1?}: {e}");
            if let ForgeError::ProcessorFailed { detail, .. } = &e {
                eprintln!("--- processor log tail ---\n{detail}\n---");
            }
            Err(e.to_string())
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real installation: needs internet, JDK 17/21 and HERMES_E2E=1"]
async fn real_forge_and_neoforge_install_in_sandbox() {
    if std::env::var("HERMES_E2E").as_deref() != Ok("1") {
        eprintln!("HERMES_E2E != 1; skipping");
        return;
    }
    let _ = tracing_subscriber::fmt()
        .with_env_filter("info,hermes_sandbox=info,hermes_launch=info")
        .with_test_writer()
        .try_init();
    let tmp = tempfile::Builder::new()
        .prefix("hermes-forge-e2e-")
        .tempdir()
        .unwrap();
    let root = tmp.path().to_owned();
    eprintln!("data root: {}", root.display());
    let dirs = DataDirs::at(&root);
    dirs.ensure().unwrap();
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let meta = MetaClient::new(http.clone(), dirs.clone());
    let mut runner = SandboxedProcessorRunner::for_data_root(&root);
    if std::env::var("HERMES_E2E_NO_VDRIVE").as_deref() == Ok("1") {
        runner.virtual_drive_root = None;
    }
    runner.options.acl_ledger = Some(root.join("acl-ledger.json"));
    let installer = ForgeInstaller::new(http, dirs.clone(), Arc::new(runner));

    let total = Instant::now();
    let forge = install_real(
        &meta,
        &installer,
        &dirs,
        LoaderKind::Forge,
        "1.20.1",
        java(
            "HERMES_E2E_JAVA17",
            r"C:\Program Files\Java\jdk-17\bin\java.exe",
        ),
    )
    .await;
    let neo = install_real(
        &meta,
        &installer,
        &dirs,
        LoaderKind::NeoForge,
        "1.21.1",
        java(
            "HERMES_E2E_JAVA21",
            r"C:\Program Files\Java\jdk-21\bin\java.exe",
        ),
    )
    .await;
    eprintln!("total: {:.1?}", total.elapsed());

    #[cfg(windows)]
    if let Err(e) = hermes_sandbox::revoke_ledger(&root.join("acl-ledger.json")) {
        eprintln!("revoke ledger: {e}");
    }
    if std::env::var("HERMES_E2E_KEEP").as_deref() == Ok("1") {
        let kept = tmp.keep();
        eprintln!("kept data root at {}", kept.display());
    }
    assert!(forge.is_ok(), "Forge: {forge:?}");
    assert!(neo.is_ok(), "NeoForge: {neo:?}");
}
