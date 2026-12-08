//! Real launch of an instance that already exists in the e2e data root, e.g. a CurseForge
//! modpack installed through the app's import path (`hermes-app` test `live_curseforge_pack_install`
//! with `HERMES_LIVE_DIR` set to the same root). Gated: `#[ignore]` **and** `HERMES_E2E=1`:
//!
//! ```text
//! $env:HERMES_E2E="1"; $env:HERMES_E2E_ROOT="<temp root>"; $env:HERMES_E2E_INSTANCE="<instance id>"
//! cargo test -p hermes-launch --test pack_e2e -- --ignored --nocapture
//! ```
//!
//! Waits for the main menu like `e2e.rs`, screenshots into `design/impl/launch-<name>.png`
//! (`HERMES_E2E_NAME`, default `pack`), then kills the game. Never uses the user's data root.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hermes_core::{InstanceId, LogLevel, NullProgress, ProgressSink, SandboxProfile};
use hermes_instance::InstanceRepo;
use hermes_launch::{Credentials, GameEvent, LaunchContext, LaunchOptions, LaunchRequest, launch, prepare};
use hermes_net::{HttpClient, HttpClientConfig};
use hermes_store::DataDirs;
use tokio_util::sync::CancellationToken;

const READY: &[&str] = &["Sound engine started", "OpenAL initialized"];
const FATAL: &[&str] = &[
    "error remapping game jars",
    "Exception in thread \"main\"",
    "Exception in thread \"Render thread\"",
    "Incompatible mods found",
];

fn screenshot(pid: u32, name: &str) -> Option<PathBuf> {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../design/impl").join(format!("launch-{name}.png"));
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
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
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
# PW_RENDERFULLCONTENT (2): renders the window itself even if covered (works for GL/Vulkan).
$dc = $g.GetHdc(); $ok = [W]::PrintWindow($h, $dc, 2); $g.ReleaseHdc($dc)
if (-not $ok) {{ $g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size) }}
$bmp.Save('{}', [System.Drawing.Imaging.ImageFormat]::Png)
Write-Output "OK $w x $hh"
"#,
        out.display()
    );
    let o = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&o.stdout);
    eprintln!("[screenshot] {} {}", text.trim(), String::from_utf8_lossy(&o.stderr).trim());
    text.contains("OK").then_some(out)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, HERMES_E2E_ROOT, HERMES_E2E_INSTANCE, network, a GPU and an interactive desktop"]
async fn e2e_existing_instance() {
    if std::env::var("HERMES_E2E").as_deref() != Ok("1") {
        eprintln!("HERMES_E2E != 1; skipping");
        return;
    }
    let (Some(root), Ok(id)) = (std::env::var_os("HERMES_E2E_ROOT"), std::env::var("HERMES_E2E_INSTANCE")) else {
        eprintln!("HERMES_E2E_ROOT / HERMES_E2E_INSTANCE not set; skipping");
        return;
    };
    let name = std::env::var("HERMES_E2E_NAME").unwrap_or_else(|_| "pack".into());
    let dirs = DataDirs::at(PathBuf::from(root));
    dirs.ensure().unwrap();
    hermes_sandbox::VirtualDrive::cleanup_stale(&dirs.root).unwrap();
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let ctx = LaunchContext::new(dirs.clone(), http).with_forge_installer();
    let repo = InstanceRepo::new(dirs.clone());
    let id = InstanceId::parse(&id).expect("instance id");
    let inst = repo.load(&id).unwrap();
    let mut cfg = inst.config.clone();
    // `HERMES_E2E_PROFILE=off|strict`: compare the same launch with another sandbox profile.
    cfg.sandbox.profile = match std::env::var("HERMES_E2E_PROFILE").as_deref() {
        Ok("off") => SandboxProfile::Off,
        Ok("strict") => SandboxProfile::Strict,
        _ => SandboxProfile::Balanced,
    };
    cfg.java.max_memory_mb = Some(4096);
    repo.save(&cfg).unwrap();
    eprintln!(
        "[e2e] {name}: {} (Minecraft {} {:?} {:?})",
        cfg.instance.name, cfg.game.version, cfg.loader.kind, cfg.loader.version
    );

    let t0 = Instant::now();
    let progress: Arc<dyn ProgressSink> = Arc::new(NullProgress);
    let prepared = prepare(
        &ctx,
        LaunchRequest::new(id.clone(), Credentials::offline("HermesE2E")),
        progress,
        &CancellationToken::new(),
    )
    .await
    .unwrap_or_else(|e| panic!("prepare failed: {e} ({e:?})"));
    eprintln!("[e2e] prepared in {:?}: java {}, warnings {:?}", t0.elapsed(), prepared.java.major, prepared.warnings);
    let mut session =
        launch(prepared, LaunchOptions::default()).await.unwrap_or_else(|e| panic!("launch failed: {e} ({e:?})"));
    let mut events = session.take_events().unwrap();
    let started = Instant::now();
    let mut ready = None;
    let mut errors = Vec::new();
    let mut exited = None;
    while started.elapsed() < Duration::from_secs(420) {
        match tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
            Ok(Some(GameEvent::Log(l))) => {
                let first = l.message.lines().next().unwrap_or("").to_owned();
                if l.level >= LogLevel::Warn || first.contains("Loading") {
                    eprintln!("[game {:?}] {first}", l.level);
                }
                if l.level == LogLevel::Error {
                    errors.push(first.clone());
                }
                if FATAL.iter().any(|p| l.message.contains(p)) {
                    eprintln!("[e2e] FATAL: {first}");
                    break;
                }
                if READY.iter().any(|p| l.message.contains(p)) {
                    eprintln!("[e2e] READY after {:?}: {first}", started.elapsed());
                    ready = Some(first);
                    break;
                }
            }
            Ok(Some(GameEvent::Exited(info))) => {
                exited = Some(info);
                break;
            }
            Ok(Some(_)) | Err(_) => {}
            Ok(None) => break,
        }
    }
    if ready.is_some() {
        tokio::time::sleep(Duration::from_secs(15)).await;
        if std::env::var("HERMES_E2E_NO_SCREENSHOT").is_err() {
            eprintln!("[e2e] screenshot: {:?}", screenshot(session.pid(), &name));
        }
    }
    if exited.is_none() {
        session.kill().unwrap();
    }
    let info = session.wait().await;
    assert!(
        ready.is_some(),
        "{name}: game did not reach the main menu; exit {exited:?}; errors {errors:#?}; log {}",
        info.log_file.display()
    );
}
