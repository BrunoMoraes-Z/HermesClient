//! Real end-to-end launches (Windows, network, GPU). Gated: `#[ignore]` **and**
//! `HERMES_E2E=1`. Run one at a time:
//!
//! ```text
//! $env:HERMES_E2E="1"; cargo test -p hermes-launch --test e2e -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! Data root: `HERMES_E2E_ROOT` or `%TEMP%\hermes-e2e` (kept between runs as a download
//! cache; never the user's real data folder). Each case creates a fresh instance with an
//! offline account and the Balanced sandbox profile, launches it inside the AppContainer
//! through the virtual drive, waits until the log shows the game reached the main menu
//! (sound engine started / texture atlases created), takes a screenshot into
//! `design/impl/launch-<name>.png`, then kills the game.
//!
//! Switches: `HERMES_E2E_PROFILE=off|strict` (default Balanced), `HERMES_E2E_NO_SCREENSHOT=1`,
//! `HERMES_E2E_QUIET=1`, `HERMES_E2E_NO_SHIM=1`, `HERMES_E2E_NO_MITIGATIONS=1`,
//! `HERMES_E2E_LWJGL_DEBUG=1`, `HERMES_E2E_MODRINTH=controlify` (extra Fabric mods + required deps).
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hermes_core::{LoaderKind, LogLevel, NullProgress, ProgressSink, SandboxProfile, Stage};
use hermes_instance::{InstanceRepo, NewInstance};
use hermes_launch::{Credentials, GameEvent, LaunchContext, LaunchOptions, LaunchRequest, launch, prepare};
use hermes_meta::CachePolicy;
use hermes_net::{DownloadSpec, Hash, HttpClient, HttpClientConfig};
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

/// Log fragments that mean "the main menu is up" (OpenGL context + resources + sound; without
/// a usable audio device the game turns sound off and still shows the menu).
const READY: &[&str] = &["Sound engine started", "OpenAL initialized", "Turning off sounds & music"];
/// Fatal startup errors (the game may stay open behind an error window).
const FATAL: &[&str] =
    &["error remapping game jars", "Exception in thread \"main\"", "Exception in thread \"Render thread\""];
/// Lines worth reporting.
const INTERESTING: &[&str] = &[
    "OpenGL",
    "GL_RENDERER",
    "Backend library",
    "LWJGL",
    "Sound engine",
    "OpenAL",
    "toRealPath",
    "AccessDenied",
    "Access is denied",
    "Exception",
    "Failed",
    "Loading Minecraft",
    "Fabric",
    "Loading ",
    "Created:",
    "Reloading",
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

async fn install_fabric_api(http: &HttpClient, mods: &Path, game: &str) {
    let url = format!(
        "https://api.modrinth.com/v2/project/fabric-api/version?game_versions=%5B%22{game}%22%5D&loaders=%5B%22fabric%22%5D"
    );
    let versions: serde_json::Value = http.get_json(&url).await.expect("modrinth");
    let Some(file) = versions.get(0).map(|v| &v["files"][0]) else {
        eprintln!("[e2e] no Fabric API build for {game}; launching the loader alone");
        return;
    };
    let spec = DownloadSpec {
        url: file["url"].as_str().unwrap().to_owned(),
        dest: mods.join(file["filename"].as_str().unwrap()),
        hash: Some(Hash::Sha512(file["hashes"]["sha512"].as_str().unwrap().to_owned())),
        size: file["size"].as_u64(),
    };
    hermes_net::Downloader::new(http.clone(), 2).download(&spec, &CancellationToken::new()).await.unwrap();
    eprintln!("[e2e] Fabric API: {}", spec.dest.display());
}

/// `HERMES_E2E_MODRINTH=slug[,slug...]`: newest Fabric build of each project for `game`, plus
/// its required dependencies (e.g. `controlify`, a native-heavy mod that loads SDL).
async fn install_modrinth_mods(http: &HttpClient, mods: &Path, game: &str, slugs: &str) {
    let mut queue: Vec<String> = slugs.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
    let mut done = std::collections::HashSet::new();
    done.insert("fabric-api".to_owned());
    done.insert("P7dR8mSH".to_owned()); // Fabric API project id: installed by `install_fabric_api`.
    while let Some(project) = queue.pop() {
        if !done.insert(project.clone()) {
            continue;
        }
        let url = format!(
            "https://api.modrinth.com/v2/project/{project}/version?game_versions=%5B%22{game}%22%5D&loaders=%5B%22fabric%22%5D"
        );
        let versions: serde_json::Value = http.get_json(&url).await.expect("modrinth");
        let version = &versions[0];
        let file = version["files"]
            .as_array()
            .and_then(|f| f.iter().find(|f| f["primary"] == true).or(f.first()))
            .expect("file");
        let spec = DownloadSpec {
            url: file["url"].as_str().unwrap().to_owned(),
            dest: mods.join(file["filename"].as_str().unwrap()),
            hash: Some(Hash::Sha512(file["hashes"]["sha512"].as_str().unwrap().to_owned())),
            size: file["size"].as_u64(),
        };
        hermes_net::Downloader::new(http.clone(), 2).download(&spec, &CancellationToken::new()).await.unwrap();
        eprintln!("[e2e] mod {project}: {}", spec.dest.display());
        for dep in version["dependencies"].as_array().into_iter().flatten() {
            if dep["dependency_type"] == "required"
                && let Some(id) = dep["project_id"].as_str()
            {
                queue.push(id.to_owned());
            }
        }
    }
}

/// Creates the instance, launches it, waits for the main menu, screenshots and kills.
async fn run_case(name: &str, game: Option<&str>, loader: LoaderKind) {
    run_case_with(name, game, loader, None).await;
}

/// Which Java the case uses instead of the default managed runtime.
enum JavaChoice {
    /// A system Java (`JavaMode::Path`) used where it is installed.
    System(PathBuf),
    /// A system Java copied into the data root first (`import_system_java`).
    Imported(PathBuf),
}

/// Newest system JDK >= 24 outside the data root (`HERMES_E2E_SYSTEM_JAVA_HOME` overrides).
async fn system_jdk_24_plus(dirs: &DataDirs) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("HERMES_E2E_SYSTEM_JAVA_HOME") {
        return Some(PathBuf::from(p));
    }
    let java_dir = dirs.java();
    let installs = hermes_java::detect_installs(
        &hermes_java::DiscoverOptions::from_env(&java_dir),
        &java_dir.join("detected.json"),
    )
    .await;
    installs
        .into_iter()
        .filter(|i| i.major >= 24 && !i.home.starts_with(&dirs.root))
        .max_by_key(|i| i.major)
        .map(|i| i.home)
}

async fn run_case_with(name: &str, game: Option<&str>, loader: LoaderKind, java: Option<JavaChoice>) {
    run_case_opts(name, game, loader, java, false).await;
}

/// `junction_mods`: `.minecraft/mods` is a junction to a folder of the instance, i.e. a reparse
/// point inside the data root. The JDK's `toRealPath` then asks Windows for the final path, which
/// the AppContainer is denied (or which comes back as a host path); Fabric resolves every mod
/// path. The writability shim keeps those real paths on the virtual drive.
async fn run_case_opts(
    name: &str,
    game: Option<&str>,
    loader: LoaderKind,
    java: Option<JavaChoice>,
    junction_mods: bool,
) {
    if !enabled() {
        eprintln!("HERMES_E2E != 1; skipping");
        return;
    }
    let _ =
        tracing_subscriber::fmt().with_env_filter("hermes=debug,hermes_launch=debug,hermes_sandbox=debug").try_init();
    let dirs = DataDirs::at(data_root());
    dirs.ensure().unwrap();
    let removed = hermes_sandbox::VirtualDrive::cleanup_stale(&dirs.root).unwrap();
    eprintln!("[e2e] data root {} (stale drives removed: {removed:?})", dirs.root.display());
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let ctx = LaunchContext::new(dirs.clone(), http.clone()).with_forge_installer();

    let game = match game {
        Some(g) => g.to_owned(),
        None => ctx.meta.manifest(CachePolicy::Refresh).await.unwrap().latest.release.clone(),
    };
    let repo = InstanceRepo::new(dirs.clone());
    let mut spec = NewInstance::vanilla(format!("e2e {name} {}", uuid::Uuid::new_v4().simple()), game.clone());
    spec.loader = loader;
    if loader != LoaderKind::Vanilla {
        let versions = ctx.meta.loader_versions(loader, &game, CachePolicy::Normal).await.unwrap();
        let v = versions
            .iter()
            .find(|v| v.recommended)
            .or_else(|| versions.iter().find(|v| v.stable))
            .or(versions.first())
            .unwrap();
        spec.loader_version = Some(v.version.clone());
    }
    let inst = repo.create(spec).unwrap();
    let mut cfg = inst.config.clone();
    // `HERMES_E2E_PROFILE=off|strict`: compare the same launch with another sandbox profile.
    cfg.sandbox.profile = match std::env::var("HERMES_E2E_PROFILE").as_deref() {
        Ok("off") => SandboxProfile::Off,
        Ok("strict") => SandboxProfile::Strict,
        _ => SandboxProfile::Balanced,
    };
    cfg.java.max_memory_mb = Some(3072);
    let mut expect_java_drive = false;
    match java {
        None => {}
        Some(JavaChoice::System(home)) => {
            cfg.java.mode = hermes_core::instance::JavaMode::Path;
            cfg.java.path = Some(home.join("bin").join("javaw.exe"));
            expect_java_drive = true;
        }
        Some(JavaChoice::Imported(home)) => {
            let t = Instant::now();
            let imported = hermes_launch::import_system_java(&ctx, &home, &NullProgress, &CancellationToken::new())
                .await
                .unwrap_or_else(|e| panic!("import failed: {e} ({e:?})"));
            eprintln!("[e2e] imported {} -> {} in {:?}", home.display(), imported.home.display(), t.elapsed());
            assert!(imported.home.starts_with(&dirs.root));
            cfg.java.mode = hermes_core::instance::JavaMode::Path;
            cfg.java.path = Some(imported.path.clone());
        }
    }
    if std::env::var("HERMES_E2E_LWJGL_DEBUG").is_ok() {
        cfg.java.extra_jvm_args =
            vec!["-Dorg.lwjgl.util.Debug=true".into(), "-Dorg.lwjgl.util.DebugLoader=true".into()];
    }
    repo.save(&cfg).unwrap();
    if matches!(loader, LoaderKind::Fabric | LoaderKind::Quilt) {
        let mods = inst.game_dir().join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        install_fabric_api(&http, &mods, &game).await;
        if let Ok(slugs) = std::env::var("HERMES_E2E_MODRINTH") {
            install_modrinth_mods(&http, &mods, &game, &slugs).await;
        }
        if junction_mods {
            let real = inst.game_dir().join("mods-real");
            std::fs::rename(&mods, &real).unwrap();
            let st = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&mods)
                .arg(&real)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(st.success(), "mklink /J failed");
            eprintln!("[e2e] mods folder is a junction to {}", real.display());
        }
    }
    eprintln!("[e2e] {name}: Minecraft {game} {loader:?} instance {}", inst.id);

    let t0 = Instant::now();
    let progress: Arc<dyn ProgressSink> =
        if std::env::var("HERMES_E2E_QUIET").is_ok() { Arc::new(NullProgress) } else { Arc::new(PrintProgress) };
    let prepared = prepare(
        &ctx,
        LaunchRequest::new(inst.id.clone(), Credentials::offline("HermesE2E")),
        progress,
        &CancellationToken::new(),
    )
    .await
    .unwrap_or_else(|e| panic!("prepare failed: {e} ({e:?})"));
    eprintln!(
        "[e2e] prepared in {:?}: java {} ({}), warnings {:?}",
        t0.elapsed(),
        prepared.java.major,
        prepared.java.path.display(),
        prepared.warnings
    );
    // `HERMES_E2E_NO_SHIM=1`: compare against a launch without the writability shim.
    // `HERMES_E2E_NO_MITIGATIONS=1`: AppContainer without process mitigations (diagnostics).
    let options = LaunchOptions {
        writability_shim: std::env::var("HERMES_E2E_NO_SHIM").is_err(),
        process_mitigations: std::env::var("HERMES_E2E_NO_MITIGATIONS").is_err(),
        ..LaunchOptions::default()
    };
    let mut session = launch(prepared, options).await.unwrap_or_else(|e| panic!("launch failed: {e} ({e:?})"));
    eprintln!("[e2e] pid {} report {:?}", session.pid(), session.report());
    assert_eq!(!session.report().extra_drives.is_empty(), expect_java_drive, "Java home drive");
    eprintln!("[e2e] command: {}", session.display_command());
    let mut events = session.take_events().unwrap();

    let started = Instant::now();
    let mut ready_line = None;
    let mut errors = Vec::new();
    let deadline = Duration::from_secs(300);
    let mut exited = None;
    while started.elapsed() < deadline {
        let ev = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
        match ev {
            Ok(Some(GameEvent::Log(l))) => {
                let first = l.message.lines().next().unwrap_or("");
                if l.level >= LogLevel::Warn || INTERESTING.iter().any(|p| l.message.contains(p)) {
                    eprintln!(
                        "[game {:?}] {}{}",
                        l.level,
                        l.logger.as_deref().map(|g| format!("({g}) ")).unwrap_or_default(),
                        first
                    );
                }
                if l.level == LogLevel::Error {
                    errors.push(l.message.clone());
                }
                if FATAL.iter().any(|p| l.message.contains(p)) {
                    eprintln!("[e2e] FATAL: {first}");
                    break;
                }
                if ready_line.is_none() && READY.iter().any(|p| l.message.contains(p)) {
                    eprintln!("[e2e] READY after {:?}: {first}", started.elapsed());
                    ready_line = Some(first.to_owned());
                    break;
                }
            }
            Ok(Some(GameEvent::Sandbox(e))) => eprintln!("[sandbox] {e:?}"),
            Ok(Some(GameEvent::Request(r))) => eprintln!("[broker] {r:?}"),
            Ok(Some(GameEvent::Exited(info))) => {
                exited = Some(info);
                break;
            }
            Ok(None) => break,
            Err(_) => {}
        }
    }
    if ready_line.is_some() {
        // Let the title screen render, then capture it.
        let settle = Instant::now();
        while settle.elapsed() < Duration::from_secs(12) {
            if let Ok(Some(GameEvent::Log(l))) = tokio::time::timeout(Duration::from_secs(1), events.recv()).await
                && (l.level >= LogLevel::Warn || INTERESTING.iter().any(|p| l.message.contains(p)))
            {
                eprintln!("[game {:?}] {}", l.level, l.message.lines().next().unwrap_or(""));
            }
        }
        // `HERMES_E2E_NO_SCREENSHOT=1`: repeated runs (crash-rate checks) keep `design/impl` untouched.
        if std::env::var("HERMES_E2E_NO_SCREENSHOT").is_err() {
            let shot = screenshot(session.pid(), name);
            eprintln!("[e2e] screenshot: {shot:?}");
        }
    }
    if exited.is_none() {
        session.kill().unwrap();
    }
    let info = session.wait().await;
    eprintln!("[e2e] exit: {info:?}");
    assert!(
        ready_line.is_some(),
        "{name}: game did not reach the main menu; exit {exited:?}; errors {errors:#?}; log {}",
        info.log_file.display()
    );
    assert!(info.killed, "{name}: game exited by itself: {info:?}");
    // The instance lock and virtual drive are released after the session.
    assert!(!hermes_instance::is_running(&inst.dir));
    assert!(hermes_sandbox::VirtualDrive::current(&dirs.root).is_none());
}

/// A system JDK 24+ (e.g. `C:\Program Files\Java\jdk-25`) run sandboxed from its own
/// virtual drive (second drive letter), with the latest release.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU, an interactive desktop and a system JDK 24+"]
async fn e2e_system_jdk_latest_release() {
    let dirs = DataDirs::at(data_root());
    let Some(home) = system_jdk_24_plus(&dirs).await else {
        eprintln!("no system JDK >= 24; skipping");
        return;
    };
    eprintln!("[e2e] system JDK: {}", home.display());
    run_case_with("system-jdk-latest-release", None, LoaderKind::Vanilla, Some(JavaChoice::System(home))).await;
}

/// Fallback path: the same system JDK copied into the data root ("Import into managed runtimes").
#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU, an interactive desktop and a system JDK 24+"]
async fn e2e_imported_jdk_latest_release() {
    let dirs = DataDirs::at(data_root());
    let Some(home) = system_jdk_24_plus(&dirs).await else {
        eprintln!("no system JDK >= 24; skipping");
        return;
    };
    run_case_with("imported-jdk-latest-release", None, LoaderKind::Vanilla, Some(JavaChoice::Imported(home))).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn e2e_vanilla_1_21_1() {
    run_case("vanilla-1.21.1", Some("1.21.1"), LoaderKind::Vanilla).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn e2e_fabric_1_21_1() {
    run_case("fabric-1.21.1", Some("1.21.1"), LoaderKind::Fabric).await;
}

/// Fabric whose `mods` folder is a junction (a reparse point inside the data root, like cloud
/// placeholders): run it with the data root under the user profile (the default `%TEMP%`, or
/// `HERMES_E2E_ROOT=%USERPROFILE%\Desktop\Hermes\data`), whose ancestors the AppContainer
/// cannot list.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn e2e_fabric_1_21_1_reparse_point() {
    run_case_opts("fabric-1.21.1-junction", Some("1.21.1"), LoaderKind::Fabric, None, true).await;
}

/// Quilt Loader (with Fabric API, which Quilt runs) — same remapping path as Fabric.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn e2e_quilt_1_21_1() {
    run_case("quilt-1.21.1", Some("1.21.1"), LoaderKind::Quilt).await;
}

/// Fabric on the latest release (26.x: unobfuscated, no game-jar remapping).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn e2e_fabric_latest_release() {
    run_case("fabric-latest-release", None, LoaderKind::Fabric).await;
}

/// Java-8-era Fabric (Mojang runtime 8u51, LWJGL 3.2).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn e2e_fabric_1_16_5() {
    run_case("fabric-1.16.5", Some("1.16.5"), LoaderKind::Fabric).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn e2e_latest_release() {
    run_case("latest-release", None, LoaderKind::Vanilla).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn e2e_vanilla_1_12_2() {
    run_case("vanilla-1.12.2", Some("1.12.2"), LoaderKind::Vanilla).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn e2e_forge_1_20_1() {
    run_case("forge-1.20.1", Some("1.20.1"), LoaderKind::Forge).await;
}
