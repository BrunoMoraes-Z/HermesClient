//! Real end-to-end launches of LEGACY versions (Windows, network, GPU). Gated: `#[ignore]`
//! **and** `HERMES_E2E=1`. Run one at a time:
//!
//! ```text
//! $env:HERMES_E2E="1"; cargo test -p hermes-launch --test legacy_e2e -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! Data root: `HERMES_E2E_ROOT` or `%TEMP%\hermes-e2e` (a download cache, never the user's real
//! data folder). Each case creates a fresh instance with an offline account and the Balanced
//! sandbox profile, launches it (through the virtual drive), waits until the log shows the
//! game reached the main menu (sound system / FML loaded / title screen), screenshots it into
//! `design/impl/legacy-<name>.png`, then kills the game.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hermes_core::{LoaderKind, LogLevel, ProgressSink, SandboxProfile, Stage};
use hermes_instance::{InstanceRepo, NewInstance};
use hermes_launch::{Credentials, GameEvent, LaunchContext, LaunchOptions, LaunchRequest, launch, prepare};
use hermes_net::{HttpClient, HttpClientConfig};
use hermes_store::DataDirs;
use tokio_util::sync::CancellationToken;

fn enabled() -> bool {
    std::env::var("HERMES_E2E").is_ok_and(|v| v == "1")
}

fn data_root() -> PathBuf {
    std::env::var_os("HERMES_E2E_ROOT").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("hermes-e2e"))
}

struct PrintProgress;
impl ProgressSink for PrintProgress {
    fn stage(&self, stage: Stage) {
        eprintln!("[progress] stage {stage:?}");
    }
    fn bytes(&self, _: u64, _: Option<u64>) {}
    fn items(&self, done: u32, total: u32) {
        if total > 50 && (done == total || done.is_multiple_of(500)) {
            eprintln!("[progress] {done}/{total}");
        }
    }
    fn log(&self, level: LogLevel, msg: &str) {
        eprintln!("[progress] {level:?} {msg}");
    }
}

/// Log fragments that mean "the main menu is up" for old versions.
const READY: &[&str] = &[
    "Sound engine started",
    "OpenAL initialized",
    "successfully loaded",
];
const FATAL: &[&str] = &[
    "There were errors during initial FML setup",
    "A CRITICAL PROBLEM OCCURED",
    "Minecraft has crashed!", "#@!@# Game crashed!"];

fn screenshot(pid: u32, name: &str) -> Option<PathBuf> {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../design/impl").join(format!("legacy-{name}.png"));
    std::fs::create_dir_all(out.parent()?).ok()?;
    let script = format!(
        r#"
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {{
  [StructLayout(LayoutKind.Sequential)] public struct R {{ public int L, T, Ri, B; }}
  public delegate bool EnumProc(IntPtr h, IntPtr p);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr p);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public static IntPtr Find(uint want) {{
    IntPtr found = IntPtr.Zero; long best = 0;
    EnumWindows((h, p) => {{ uint pid; GetWindowThreadProcessId(h, out pid);
      if (pid == want && IsWindowVisible(h)) {{ R r; GetWindowRect(h, out r); long a = (long)(r.Ri-r.L)*(r.B-r.T); if (a > best) {{ best = a; found = h; }} }}
      return true; }}, IntPtr.Zero);
    return found; }}
}}
"@
[W]::SetProcessDPIAware() | Out-Null
$h = [W]::Find({pid})
if ($h -eq [IntPtr]::Zero) {{ Write-Output "NOWINDOW"; exit 1 }}
[W]::ShowWindow($h, 9) | Out-Null
[W]::SetForegroundWindow($h) | Out-Null
Start-Sleep -Milliseconds 1500
$r = New-Object W+R; [W]::GetWindowRect($h, [ref]$r) | Out-Null
$w = $r.Ri - $r.L; $hh = $r.B - $r.T
$bmp = New-Object System.Drawing.Bitmap $w, $hh
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size)
$bmp.Save('{}', [System.Drawing.Imaging.ImageFormat]::Png)
Write-Output "OK $w x $hh"
"#,
        out.display()
    );
    let o = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().ok()?;
    let text = String::from_utf8_lossy(&o.stdout);
    eprintln!("[screenshot] {} {}", text.trim(), String::from_utf8_lossy(&o.stderr).trim());
    text.contains("OK").then_some(out)
}

/// Creates the instance, launches it, waits for the main menu, screenshots and kills.
/// `alive_ok`: versions that log nothing at the title screen count as ready after this long
/// without exiting (the screenshot is the evidence).
async fn run_case(name: &str, game: &str, loader: LoaderKind, loader_version: Option<&str>, alive_ok: Option<Duration>) {
    if !enabled() {
        eprintln!("HERMES_E2E != 1; skipping");
        return;
    }
    let _ = tracing_subscriber::fmt().with_env_filter("hermes=debug,hermes_launch=debug,hermes_sandbox=info").try_init();
    let dirs = DataDirs::at(data_root());
    dirs.ensure().unwrap();
    let removed = hermes_sandbox::VirtualDrive::cleanup_stale(&dirs.root).unwrap();
    eprintln!("[e2e] data root {} (stale drives removed: {removed:?})", dirs.root.display());
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let ctx = LaunchContext::new(dirs.clone(), http.clone()).with_forge_installer();

    let repo = InstanceRepo::new(dirs.clone());
    let mut spec = NewInstance::vanilla(format!("legacy {name} {}", uuid::Uuid::new_v4().simple()), game.to_owned());
    spec.loader = loader;
    spec.loader_version = loader_version.map(str::to_owned);
    let inst = repo.create(spec).unwrap();
    let mut cfg = inst.config.clone();
    cfg.sandbox.profile = match std::env::var("HERMES_E2E_SANDBOX").as_deref() {
        Ok("off") => SandboxProfile::Off,
        _ => SandboxProfile::Balanced,
    };
    cfg.java.max_memory_mb = Some(2048);
    repo.save(&cfg).unwrap();
    eprintln!("[e2e] {name}: Minecraft {game} {loader:?} {loader_version:?} instance {} ({:?})", inst.id, cfg.sandbox.profile);

    let t0 = Instant::now();
    let progress: Arc<dyn ProgressSink> = Arc::new(PrintProgress);
    let prepared = prepare(&ctx, LaunchRequest::new(inst.id.clone(), Credentials::offline("HermesE2E")), progress, &CancellationToken::new())
        .await
        .unwrap_or_else(|e| panic!("{name}: prepare failed: {e} ({e:?})"));
    eprintln!("[e2e] prepared in {:?}: java {} ({}), warnings {:?}", t0.elapsed(), prepared.java.major, prepared.java.path.display(), prepared.warnings);
    let mut session = launch(prepared, LaunchOptions::default()).await.unwrap_or_else(|e| panic!("{name}: launch failed: {e} ({e:?})"));
    eprintln!("[e2e] pid {} report {:?}", session.pid(), session.report());
    eprintln!("[e2e] command: {}", session.display_command());
    let mut events = session.take_events().unwrap();

    let started = Instant::now();
    let mut ready = None;
    let mut errors = Vec::new();
    let mut exited = None;
    while started.elapsed() < Duration::from_secs(300) {
        if let Some(limit) = alive_ok
            && started.elapsed() >= limit
        {
            ready = Some(format!("alive for {limit:?} without crashing"));
            break;
        }
        match tokio::time::timeout(Duration::from_secs(2), events.recv()).await {
            Ok(Some(GameEvent::Log(l))) => {
                let first = l.message.lines().next().unwrap_or("").to_owned();
                eprintln!("[game {:?}] {}", l.level, first);
                if l.level == LogLevel::Error || first.contains("Exception") {
                    errors.push(first.clone());
                }
                if FATAL.iter().any(|p| l.message.contains(p)) {
                    eprintln!("[e2e] FATAL: {first}");
                    break;
                }
                if READY.iter().any(|p| first.contains(p)) {
                    eprintln!("[e2e] READY after {:?}: {first}", started.elapsed());
                    ready = Some(first);
                    break;
                }
            }
            Ok(Some(GameEvent::Sandbox(e))) => eprintln!("[sandbox] {e:?}"),
            Ok(Some(GameEvent::Exited(info))) => {
                exited = Some(info);
                break;
            }
            Ok(None) => break,
            Err(_) => {}
        }
    }
    if ready.is_some() {
        let settle = Instant::now();
        while settle.elapsed() < Duration::from_secs(15) {
            match tokio::time::timeout(Duration::from_secs(1), events.recv()).await {
                Ok(Some(GameEvent::Log(l))) => eprintln!("[game {:?}] {}", l.level, l.message.lines().next().unwrap_or("")),
                Ok(Some(GameEvent::Exited(info))) => {
                    exited = Some(info);
                    break;
                }
                _ => {}
            }
        }
        if exited.is_none() {
            let shot = screenshot(session.pid(), name);
            eprintln!("[e2e] screenshot: {shot:?}");
        }
    }
    if exited.is_none() {
        session.kill().unwrap();
    }
    let info = session.wait().await;
    eprintln!("[e2e] exit: {info:?}");
    assert!(ready.is_some() && exited.is_none(), "{name}: did not reach the main menu; exit {exited:?}; errors {errors:#?}; log {}", info.log_file.display());
    assert!(info.killed, "{name}: game exited by itself: {info:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_vanilla_1_2_5() {
    run_case("vanilla-1.2.5", "1.2.5", LoaderKind::Vanilla, None, Some(Duration::from_secs(45))).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_vanilla_1_5_2() {
    run_case("vanilla-1.5.2", "1.5.2", LoaderKind::Vanilla, None, Some(Duration::from_secs(45))).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_forge_1_2_5() {
    run_case("forge-1.2.5", "1.2.5", LoaderKind::Forge, Some("3.4.9.171"), Some(Duration::from_secs(60))).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_forge_1_4_7() {
    run_case("forge-1.4.7", "1.4.7", LoaderKind::Forge, Some("6.6.2.534"), Some(Duration::from_secs(90))).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_forge_1_5_2() {
    run_case("forge-1.5.2", "1.5.2", LoaderKind::Forge, Some("7.8.1.738"), Some(Duration::from_secs(90))).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_forge_1_6_4() {
    run_case("forge-1.6.4", "1.6.4", LoaderKind::Forge, Some("9.11.1.1345"), None).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_forge_1_7_10() {
    run_case("forge-1.7.10", "1.7.10", LoaderKind::Forge, Some("10.13.4.1614"), None).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_forge_1_12_2() {
    run_case("forge-1.12.2", "1.12.2", LoaderKind::Forge, Some("14.23.5.2859"), None).await;
}
