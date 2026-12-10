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
const READY: &[&str] = &["Sound engine started", "OpenAL initialized", "successfully loaded"];
const FATAL: &[&str] = &[
    "There were errors during initial FML setup",
    "A CRITICAL PROBLEM OCCURED",
    "Minecraft has crashed!",
    "#@!@# Game crashed!",
    "Exception in thread \"Minecraft main thread\"",
    "java.lang.ExceptionInInitializerError",
];

/// `clicks`: `(x, y)` in client pixels of an 854x480 window, clicked in order (2.5 s apart);
/// `then_keys`: virtual-key codes pressed after `settle_secs` (e.g. F5 = 0x74).
fn screenshot(pid: u32, name: &str) -> Option<PathBuf> {
    screenshot_after(pid, name, &[], 0, &[])
}

fn screenshot_after(
    pid: u32,
    name: &str,
    clicks: &[(i32, i32)],
    settle_secs: u32,
    then_keys: &[u8],
) -> Option<PathBuf> {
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
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr h, EnumProc f, IntPtr p);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, System.Text.StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  // Input goes to the game's own window (LWJGL's, a child in applet mode) as window messages,
  // never as global input: nothing else on the desktop receives it.
  public static IntPtr Target(IntPtr top) {{
    IntPtr found = top;
    EnumChildWindows(top, (h, p) => {{ var sb = new System.Text.StringBuilder(64); GetClassName(h, sb, 64);
      if (sb.ToString() == "LWJGL") {{ found = h; }} return true; }}, IntPtr.Zero);
    return found; }}
  public static void Click(IntPtr h, int x, int y) {{ IntPtr l = (IntPtr)((y << 16) | (x & 0xFFFF));
    PostMessage(h, 0x200, IntPtr.Zero, l); System.Threading.Thread.Sleep(150);
    PostMessage(h, 0x201, (IntPtr)1, l); System.Threading.Thread.Sleep(100); PostMessage(h, 0x202, IntPtr.Zero, l); }}
  public static void Activate(IntPtr h) {{ PostMessage(h, 0x0006, (IntPtr)1, IntPtr.Zero); PostMessage(h, 0x0007, IntPtr.Zero, IntPtr.Zero); }}
  public static void Key(IntPtr h, byte k, int scan) {{ PostMessage(h, 0x100, (IntPtr)k, (IntPtr)(1 | (scan << 16)));
    System.Threading.Thread.Sleep(120); PostMessage(h, 0x101, (IntPtr)k, (IntPtr)(1 | (scan << 16) | (3 << 30))); }}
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
$t = [W]::Target($h)
Start-Sleep -Milliseconds 1500
{actions}
$r = New-Object W+R; [W]::GetWindowRect($h, [ref]$r) | Out-Null
$w = $r.Ri - $r.L; $hh = $r.B - $r.T
$bmp = New-Object System.Drawing.Bitmap $w, $hh
$g = [System.Drawing.Graphics]::FromImage($bmp)
$dc = $g.GetHdc(); [W]::PrintWindow($h, $dc, 2) | Out-Null; $g.ReleaseHdc($dc)
$bmp.Save('{}', [System.Drawing.Imaging.ImageFormat]::Png)
Write-Output "OK $w x $hh"
"#,
        out.display(),
        actions = {
            let mut a = String::new();
            for (x, y) in clicks {
                a.push_str(&format!("[W]::Click($t, {x}, {y}); Start-Sleep -Milliseconds 2500\n"));
            }
            if settle_secs > 0 {
                a.push_str(&format!("Start-Sleep -Seconds {settle_secs}\n"));
                // Versions that pause when the window is not active (1.2.5): mark it active and
                // press "Back to Game".
                a.push_str(
                    "[W]::Activate($t); Start-Sleep -Milliseconds 500
[W]::Click($t, 427, 155); Start-Sleep -Milliseconds 1500
[W]::Activate($t)
",
                );
            }
            for k in then_keys {
                a.push_str(&format!("[W]::Key($t, {k}, 0x3F); Start-Sleep -Milliseconds 2500\n"));
            }
            a
        }
    );
    let o = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&o.stdout);
    eprintln!("[screenshot] {} {}", text.trim(), String::from_utf8_lossy(&o.stderr).trim());
    text.contains("OK").then_some(out)
}

type Setup = Box<dyn FnOnce(&Path, &mut hermes_core::instance::InstanceConfig) + Send>;

/// One real launch.
struct Case {
    name: &'static str,
    game: &'static str,
    loader: LoaderKind,
    loader_version: Option<&'static str>,
    /// Versions that log nothing at the title screen count as ready after this long without
    /// exiting (the screenshot is the evidence).
    alive_ok: Option<Duration>,
    player: &'static str,
    /// Changes the new instance (jar mods...) before launching; gets the instance folder.
    setup: Option<Setup>,
    /// Click through "Singleplayer → Create New World → Create New World", wait, press F5 and
    /// screenshot the player in third person (skins).
    in_world: bool,
    /// Log fragments that must all appear.
    expect: &'static [&'static str],
    /// Use this existing instance instead of creating one.
    existing: Option<hermes_core::InstanceId>,
}

impl Case {
    fn new(
        name: &'static str,
        game: &'static str,
        loader: LoaderKind,
        loader_version: Option<&'static str>,
        alive_ok: Option<Duration>,
    ) -> Self {
        Self {
            name,
            game,
            loader,
            loader_version,
            alive_ok,
            player: "HermesE2E",
            setup: None,
            in_world: false,
            expect: &[],
            existing: None,
        }
    }
}

fn context() -> (DataDirs, HttpClient, LaunchContext) {
    let _ =
        tracing_subscriber::fmt().with_env_filter("hermes=debug,hermes_launch=debug,hermes_sandbox=info").try_init();
    let dirs = DataDirs::at(data_root());
    dirs.ensure().unwrap();
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let ctx = LaunchContext::new(dirs.clone(), http.clone()).with_forge_installer();
    (dirs, http, ctx)
}

/// Creates the instance, launches it, waits for the main menu, screenshots and kills.
async fn run_case(
    name: &'static str,
    game: &'static str,
    loader: LoaderKind,
    loader_version: Option<&'static str>,
    alive_ok: Option<Duration>,
) {
    run(Case::new(name, game, loader, loader_version, alive_ok)).await;
}

async fn run(case: Case) {
    if !enabled() {
        eprintln!("HERMES_E2E != 1; skipping");
        return;
    }
    let Case { name, game, loader, loader_version, alive_ok, player, setup, in_world, expect, existing } = case;
    let (dirs, _http, ctx) = context();
    let removed = hermes_sandbox::VirtualDrive::cleanup_stale(&dirs.root).unwrap();
    eprintln!("[e2e] data root {} (stale drives removed: {removed:?})", dirs.root.display());

    let repo = InstanceRepo::new(dirs.clone());
    let inst = match existing {
        Some(id) => repo.load(&id).unwrap(),
        None => {
            let mut spec =
                NewInstance::vanilla(format!("legacy {name} {}", uuid::Uuid::new_v4().simple()), game.to_owned());
            spec.loader = loader;
            spec.loader_version = loader_version.map(str::to_owned);
            repo.create(spec).unwrap()
        }
    };
    let mut cfg = inst.config.clone();
    cfg.sandbox.profile = match std::env::var("HERMES_E2E_SANDBOX").as_deref() {
        Ok("off") => SandboxProfile::Off,
        _ => SandboxProfile::Balanced,
    };
    cfg.java.max_memory_mb = Some(2048);
    if let Some(setup) = setup {
        setup(&inst.dir, &mut cfg);
    }
    if in_world {
        // The window does not get focus (input is posted to it): do not pause on lost focus.
        let gd = inst.dir.join(".minecraft");
        std::fs::create_dir_all(&gd).unwrap();
        std::fs::write(
            gd.join("options.txt"),
            "pauseOnLostFocus:false
music:0.0
",
        )
        .unwrap();
    }
    repo.save(&cfg).unwrap();
    eprintln!(
        "[e2e] {name}: Minecraft {} {:?} {:?} instance {} ({:?}) jar mods {:?}",
        cfg.game.version, cfg.loader.kind, cfg.loader.version, inst.id, cfg.sandbox.profile, cfg.jar_mods
    );

    let t0 = Instant::now();
    let progress: Arc<dyn ProgressSink> = Arc::new(PrintProgress);
    let prepared = prepare(
        &ctx,
        LaunchRequest::new(inst.id.clone(), Credentials::offline(player)),
        progress,
        &CancellationToken::new(),
    )
    .await
    .unwrap_or_else(|e| panic!("{name}: prepare failed: {e} ({e:?})"));
    eprintln!(
        "[e2e] prepared in {:?}: java {} ({}), warnings {:?}",
        t0.elapsed(),
        prepared.java.major,
        prepared.java.path.display(),
        prepared.warnings
    );
    let mut session = launch(prepared, LaunchOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{name}: launch failed: {e} ({e:?})"));
    eprintln!("[e2e] pid {} report {:?}", session.pid(), session.report());
    eprintln!("[e2e] command: {}", session.display_command());
    let mut events = session.take_events().unwrap();

    let started = Instant::now();
    let mut ready = None;
    let mut errors = Vec::new();
    let mut seen: Vec<String> = Vec::new();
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
                seen.push(l.message.clone());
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
            Ok(Some(GameEvent::Request(r))) => eprintln!("[broker] {r:?}"),
            Ok(Some(GameEvent::Exited(info))) => {
                exited = Some(info);
                break;
            }
            Ok(None) => break,
            Err(_) => {}
        }
    }
    // Drain the log while the screenshot (and the in-world automation) runs.
    let drain = |events: &mut tokio::sync::mpsc::UnboundedReceiver<GameEvent>,
                 seen: &mut Vec<String>,
                 exited: &mut Option<hermes_launch::ExitInfo>| {
        while let Ok(ev) = events.try_recv() {
            match ev {
                GameEvent::Log(l) => {
                    eprintln!("[game {:?}] {}", l.level, l.message.lines().next().unwrap_or(""));
                    seen.push(l.message);
                }
                GameEvent::Exited(info) => *exited = Some(info),
                GameEvent::Sandbox(e) => eprintln!("[sandbox] {e:?}"),
                GameEvent::Request(r) => eprintln!("[broker] {r:?}"),
            }
        }
    };
    if ready.is_some() {
        let settle = Instant::now();
        while settle.elapsed() < Duration::from_secs(15) && exited.is_none() {
            tokio::time::sleep(Duration::from_millis(500)).await;
            drain(&mut events, &mut seen, &mut exited);
        }
        if exited.is_none() {
            let pid = session.pid();
            let shot = if in_world {
                // 854x480 client, GUI scale 2: Singleplayer, Create New World, Create New World.
                let task = tokio::task::spawn_blocking(move || {
                    screenshot_after(pid, name, &[(427, 236), (584, 396), (266, 444)], 30, &[0x74])
                });
                loop {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    drain(&mut events, &mut seen, &mut exited);
                    if task.is_finished() {
                        break task.await.ok().flatten();
                    }
                }
            } else {
                screenshot(pid, name)
            };
            eprintln!("[e2e] screenshot: {shot:?}");
            drain(&mut events, &mut seen, &mut exited);
        }
    }
    if exited.is_none() {
        session.kill().unwrap();
    }
    let info = session.wait().await;
    eprintln!("[e2e] exit: {info:?}");
    assert!(
        ready.is_some() && exited.is_none(),
        "{name}: did not reach the main menu; exit {exited:?}; errors {errors:#?}; log {}",
        info.log_file.display()
    );
    assert!(info.killed, "{name}: game exited by itself: {info:?}");
    for e in expect {
        assert!(seen.iter().any(|l| l.contains(e)), "{name}: log never showed {e:?}");
    }
}

/// Downloads a test fixture once into `<data root>/e2e-fixtures/` (SHA-256 verified): the test
/// plays the user who obtained the file and adds it through the "Add jar mod" flow.
async fn fixture(url: &str, sha256: &str, file: &str) -> PathBuf {
    let (dirs, http, _) = context();
    let dest = dirs.root.join("e2e-fixtures").join(file);
    let downloader = hermes_net::Downloader::new(http, 2);
    let spec = hermes_net::DownloadSpec {
        url: url.into(),
        dest: dest.clone(),
        hash: Some(hermes_net::Hash::Sha256(sha256.into())),
        size: None,
    };
    downloader.download(&spec, &CancellationToken::new()).await.unwrap();
    dest
}

fn add_jar(file: PathBuf) -> impl FnOnce(&Path, &mut hermes_core::instance::InstanceConfig) {
    move |dir, cfg| {
        let added = hermes_launch::legacy::modloader::add_jar_mod(dir, cfg, &file, None).unwrap();
        eprintln!("[e2e] added {:?}: {:?} {:?}", added.jar_mod.path, added.info, added.notices);
    }
}

const ML_125: (&str, &str) = (
    "https://b2.mcarchive.net/file/mcarchive/219370a86a15bfef8ff91f51fdd151e99391b771759183b19f72197452a28b79/ModLoader%201.2.5.zip",
    "219370a86a15bfef8ff91f51fdd151e99391b771759183b19f72197452a28b79",
);
const ML_B173: (&str, &str) = (
    "https://b2.mcarchive.net/file/mcarchive/78bc1107a2ae78334d1086c7f372601c141b53345f23ce73931ef318df5cf83e/ModLoader%20B1.7.3.zip",
    "78bc1107a2ae78334d1086c7f372601c141b53345f23ce73931ef318df5cf83e",
);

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

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_modloader_1_2_5() {
    if !enabled() {
        return;
    }
    let ml = fixture(ML_125.0, ML_125.1, "ModLoader 1.2.5.zip").await;
    let mut case = Case::new("modloader-1.2.5", "1.2.5", LoaderKind::Vanilla, None, Some(Duration::from_secs(45)));
    case.setup = Some(Box::new(add_jar(ml)));
    case.expect = &["[hermes-legacyfix] legacy fixes active", "ModLoader 1.2.5 Initializing..."];
    run(case).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_modloader_b1_7_3() {
    if !enabled() {
        return;
    }
    let ml = fixture(ML_B173.0, ML_B173.1, "ModLoader B1.7.3.zip").await;
    let mut case = Case::new("modloader-b1.7.3", "b1.7.3", LoaderKind::Vanilla, None, Some(Duration::from_secs(45)));
    case.setup = Some(Box::new(add_jar(ml)));
    case.expect = &["[hermes-legacyfix] legacy fixes active", "ModLoader Beta 1.7.3 Initializing..."];
    run(case).await;
}

/// Early Forge 1.2.5 (3.2.3.108, before ModLoader was bundled) over ModLoader and ModLoaderMP.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_forge_1_2_5_early_with_modloader() {
    if !enabled() {
        return;
    }
    let ml = fixture(ML_125.0, ML_125.1, "ModLoader 1.2.5.zip").await;
    let (_, http, _) = context();
    let mut case = Case::new(
        "forge-1.2.5-early-modloader",
        "1.2.5",
        LoaderKind::Forge,
        Some("3.2.3.108"),
        Some(Duration::from_secs(60)),
    );
    case.setup = Some(Box::new(move |dir: &Path, cfg: &mut hermes_core::instance::InstanceConfig| {
        add_jar(ml)(dir, cfg);
        let downloader = hermes_net::Downloader::new(http, 2);
        let rt = tokio::runtime::Handle::current();
        let added = tokio::task::block_in_place(|| {
            rt.block_on(hermes_launch::legacy::modloader::install_modloader_mp(
                &downloader,
                dir,
                cfg,
                &CancellationToken::new(),
            ))
        })
        .unwrap();
        eprintln!("[e2e] added {:?} {:?}", added.jar_mod, added.notices);
    }));
    case.expect = &["ModLoader 1.2.5 Initializing...", "mod_MinecraftForge"];
    run(case).await;
}

/// Tekkit Classic (Technic, Minecraft 1.2.5, `bin/modpack.jar` jar mod) from the real Solder API.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_technic_tekkit_classic() {
    if !enabled() {
        return;
    }
    use hermes_platforms::technic::{SolderClient, TechnicClient, verify_md5};
    let (dirs, http, _) = context();
    let pack = TechnicClient::new(http.clone()).modpack("tekkit").await.unwrap();
    let solder = pack.solder_url().expect("Tekkit Classic is a Solder pack").to_owned();
    let client = SolderClient::new(http.clone());
    let info = client.modpack(&solder, "tekkit").await.unwrap();
    let recommended = info.recommended.clone().expect("recommended build");
    let build = client.build(&solder, "tekkit", &recommended).await.unwrap();
    eprintln!(
        "[e2e] Tekkit Classic {recommended} (platform says {:?}, Solder build says {}), {} mods",
        pack.minecraft,
        build.minecraft,
        build.mods.len()
    );

    let repo = InstanceRepo::new(dirs.clone());
    let li = repo
        .create(NewInstance::vanilla(
            format!("legacy tekkit {}", uuid::Uuid::new_v4().simple()),
            pack.minecraft.clone().unwrap_or_else(|| build.minecraft.clone()),
        ))
        .unwrap();
    let cache = dirs.root.join("e2e-fixtures").join("tekkit");
    let downloader = hermes_net::Downloader::new(http, 4);
    for m in &build.mods {
        let spec = m.to_download_spec(&cache).unwrap();
        downloader.download(&spec, &CancellationToken::new()).await.unwrap();
        assert!(verify_md5(&spec.dest, &m.md5).unwrap(), "{} md5", m.name);
        // Solder mods are zips extracted at the instance's game directory.
        let mut z = zip::ZipArchive::new(std::fs::File::open(&spec.dest).unwrap()).unwrap();
        for i in 0..z.len() {
            let mut e = z.by_index(i).unwrap();
            let Some(rel) = hermes_launch::legacy::jarmod::normalize_entry_name(e.name()) else {
                panic!("unsafe entry in {}", m.name)
            };
            if rel.ends_with('/') {
                continue;
            }
            let dest = li.game_dir().join(&rel);
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::io::copy(&mut e, &mut std::fs::File::create(&dest).unwrap()).unwrap();
        }
    }
    let found = hermes_launch::legacy::technic::finalize_technic_import(&repo, &li.id, Some(&build.minecraft)).unwrap();
    eprintln!("[e2e] Technic layout: {:?} {:?} jar mod {:?}", found.minecraft, found.loader, found.jar_mod);
    assert_eq!(found.minecraft.as_deref(), Some("1.2.5"));
    let mut case =
        Case::new("technic-tekkit-classic", "1.2.5", LoaderKind::Vanilla, None, Some(Duration::from_secs(120)));
    case.existing = Some(li.id.clone());
    case.expect = &["[hermes-legacyfix] legacy fixes active"];
    run(case).await;
}

/// Skins, capes and sounds on 1.5.2: the player is named like a real account with a cape, a world
/// is created and the player shown in third person.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_fixes_skins_1_5_2() {
    let mut case = Case::new("fixes-skins-1.5.2", "1.5.2", LoaderKind::Vanilla, None, Some(Duration::from_secs(30)));
    case.player = "jeb_";
    case.in_world = true;
    case.expect = &[
        "[hermes-legacyfix] legacy fixes active",
        "redirected http://s3.amazonaws.com/MinecraftResources/",
        "skin for jeb_: served",
        "cape for jeb_: served",
    ];
    run(case).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_fixes_skins_1_2_5() {
    let mut case = Case::new("fixes-skins-1.2.5", "1.2.5", LoaderKind::Vanilla, None, Some(Duration::from_secs(30)));
    case.player = "jeb_";
    case.in_world = true;
    case.expect = &["[hermes-legacyfix] legacy fixes active", "skin for jeb_: served", "cape for jeb_: served"];
    run(case).await;
}

/// A MultiMC/Prism-format export (ModLoader jar mod component listed before Forge 3.2.3.108),
/// imported with `legacy::mmc::import_mmc_zip` and launched.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "real launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
async fn legacy_mmc_import_forge_1_2_5() {
    if !enabled() {
        return;
    }
    use std::io::Write;
    let ml = fixture(ML_125.0, ML_125.1, "ModLoader 1.2.5.zip").await;
    let (dirs, _, _) = context();
    let zip_path = dirs.root.join("e2e-fixtures").join("Old Forge Pack.zip");
    {
        let id = "7fbd8336-4a1f-4d5a-aab3-875f5b6ad78f";
        let mut z = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        let mut put = |name: &str, data: &[u8]| {
            z.start_file(name, o).unwrap();
            z.write_all(data).unwrap();
        };
        put(
            "Old Forge Pack/instance.cfg",
            b"InstanceType=OneSix\nname=Old Forge Pack\nOverrideMemory=true\nMaxMemAlloc=2048\nMinMemAlloc=512\n",
        );
        let pack = format!(
            r#"{{"components":[{{"uid":"org.lwjgl","version":"2.9.0","dependencyOnly":true}},{{"uid":"net.minecraft","version":"1.2.5","important":true}},
            {{"cachedName":"ModLoader 1.2.5","uid":"org.multimc.jarmod.{id}"}},{{"uid":"net.minecraftforge","version":"3.2.3.108"}}],"formatVersion":1}}"#
        );
        put("Old Forge Pack/mmc-pack.json", pack.as_bytes());
        let patch = format!(
            r#"{{"formatVersion":1,"jarMods":[{{"MMC-displayname":"ModLoader 1.2.5","MMC-filename":"{id}.jar","MMC-hint":"local","name":"org.multimc.jarmods:{id}:1"}}],"name":"ModLoader 1.2.5","uid":"org.multimc.jarmod.{id}"}}"#
        );
        put(&format!("Old Forge Pack/patches/org.multimc.jarmod.{id}.json"), patch.as_bytes());
        put(&format!("Old Forge Pack/jarmods/{id}.jar"), &std::fs::read(&ml).unwrap());
        put("Old Forge Pack/.minecraft/options.txt", b"music:0.0\n");
        z.finish().unwrap();
    }
    let repo = InstanceRepo::new(dirs.clone());
    let imported = hermes_launch::legacy::mmc::import_mmc_zip(&repo, &zip_path, &Default::default()).unwrap();
    eprintln!("[e2e] imported {} {:?}", imported.id, imported.pack);
    let li = repo.load(&imported.id).unwrap();
    assert_eq!(li.config.loader.version.as_deref(), Some("3.2.3.108"));
    assert!(li.config.jar_mods[0].before_loader);
    let mut case = Case::new(
        "mmc-import-forge-1.2.5",
        "1.2.5",
        LoaderKind::Forge,
        Some("3.2.3.108"),
        Some(Duration::from_secs(60)),
    );
    case.existing = Some(imported.id);
    case.expect = &["ModLoader 1.2.5 Initializing...", "mod_MinecraftForge 3.2.3.108"];
    run(case).await;
}
