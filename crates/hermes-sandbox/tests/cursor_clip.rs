//! Cursor confinement (`ClipCursor`) and repositioning (`SetCursorPos`) from inside the sandbox:
//! what GLFW (LWJGL 3) and LWJGL 2 call when the game captures the mouse. This test binary copies
//! itself into a temporary instance folder and runs its own `cursor_probe_helper` (a visible
//! window that confines the cursor to its client area) unsandboxed, inside a plain Job Object
//! with each `JOB_OBJECT_UILIMIT_*` flag alone, and in the sandbox with the `Off` and `Balanced`
//! profiles.
//!
//! Ignored by default: it needs an interactive desktop (it moves the mouse cursor for a moment).
//! Run with `cargo test -p hermes-sandbox --test cursor_clip -- --include-ignored --nocapture`.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use hermes_core::InstanceId;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
use hermes_sandbox::{Sandbox, SpawnOptions};
use tokio::io::AsyncReadExt;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_UILIMIT, JOBOBJECT_BASIC_UI_RESTRICTIONS,
    JobObjectBasicUIRestrictions, SetInformationJobObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcess, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, ClipCursor, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
    GetClientRect, GetClipCursor, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, MSG, PM_REMOVE,
    PeekMessageW, RegisterClassW, SW_SHOW, SetCursorPos, SetForegroundWindow, ShowWindow, TranslateMessage,
    WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::w;

const PROBE_ENV: &str = "HERMES_CURSOR_PROBE";
/// `JOB_OBJECT_UILIMIT_*` mask: the helper puts itself in a Job with these UI restrictions first.
const JOB_ENV: &str = "HERMES_CURSOR_PROBE_JOB";

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: default handling of every message.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn pump(until: Instant) {
    let mut msg = MSG::default();
    while Instant::now() < until {
        // SAFETY: plain message loop of this thread's windows.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// One `CURSOR ...` line: whether the window got the foreground, and whether `ClipCursor` and
/// `SetCursorPos` succeeded and took effect.
fn cursor_probe() -> String {
    // SAFETY: Win32 calls on this thread; every pointer is to a local.
    unsafe {
        if let Some(mask) = std::env::var(JOB_ENV).ok().and_then(|v| v.parse::<u32>().ok()) {
            let job = match CreateJobObjectW(None, None) {
                Ok(j) => j,
                Err(e) => return format!("CURSOR job=create-failed({e})"),
            };
            let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictionsClass: JOB_OBJECT_UILIMIT(mask) };
            let set = SetInformationJobObject(
                job,
                JobObjectBasicUIRestrictions,
                (&ui as *const JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            );
            if let Err(e) = set.and_then(|()| AssignProcessToJobObject(job, GetCurrentProcess())) {
                return format!("CURSOR job=assign-failed({e})");
            }
        }
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: w!("HermesCursorProbe"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("HermesCursorProbe"),
            w!("Hermes cursor probe"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            200,
            200,
            480,
            360,
            None,
            None,
            Some(instance.into()),
            None,
        ) {
            Ok(h) => h,
            Err(e) => return format!("CURSOR window=failed({e})"),
        };
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        // The test process brings the window to the foreground (see `focus_probe_window`), like
        // a user clicking the game: `SetCursorPos` from a Low-IL process is refused while a
        // higher-IL window (the terminal) has the focus.
        let deadline = Instant::now() + Duration::from_secs(2);
        while GetForegroundWindow() != hwnd && Instant::now() < deadline {
            pump(Instant::now() + Duration::from_millis(50));
        }
        pump(Instant::now() + Duration::from_millis(200));
        let fg = GetForegroundWindow() == hwnd;

        let mut original = POINT::default();
        let _ = GetCursorPos(&mut original);
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let mut tl = POINT { x: client.left, y: client.top };
        let mut br = POINT { x: client.right, y: client.bottom };
        let _ = ClientToScreen(hwnd, &mut tl);
        let _ = ClientToScreen(hwnd, &mut br);
        let rect = RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y };

        let clip = match ClipCursor(Some(&rect)) {
            Ok(()) => "ok".to_owned(),
            Err(e) => format!("err({:#x})", e.code().0),
        };
        let mut now = RECT::default();
        let _ = GetClipCursor(&mut now);
        let clip_effective = now == rect;

        let (cx, cy) = ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
        let setpos = match SetCursorPos(cx, cy) {
            Ok(()) => "ok".to_owned(),
            Err(e) => format!("err({:#x})", e.code().0),
        };
        let mut pos = POINT::default();
        let _ = GetCursorPos(&mut pos);
        let pos_effective = pos.x == cx && pos.y == cy;

        let _ = ClipCursor(None);
        let _ = SetCursorPos(original.x, original.y);
        let _ = DestroyWindow(hwnd);
        format!(
            "CURSOR fg={fg} clip={clip} clip_effective={clip_effective} setpos={setpos} pos_effective={pos_effective}"
        )
    }
}

/// Entry point used when this binary runs as the probe (does nothing otherwise).
#[test]
#[ignore = "helper: runs only with HERMES_CURSOR_PROBE=1"]
fn cursor_probe_helper() {
    if std::env::var(PROBE_ENV).as_deref() == Ok("1") {
        println!("{}", cursor_probe());
    }
}

fn probe_args() -> Vec<&'static str> {
    vec!["--exact", "cursor_probe_helper", "--include-ignored", "--nocapture", "--test-threads=1"]
}

fn probe_line(stdout: &str) -> String {
    // libtest may print `test cursor_probe_helper ... ` on the same line.
    stdout.lines().find_map(|l| l.find("CURSOR ").map(|i| &l[i..])).unwrap_or("CURSOR missing").to_owned()
}

/// Tries to bring the probe window to the foreground once it exists, standing in for the user
/// clicking the game window (Windows refuses it while another application holds the focus).
fn focus_probe_window() -> std::thread::JoinHandle<()> {
    std::thread::spawn(|| {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            // SAFETY: plain Win32 calls with constant arguments.
            unsafe {
                if let Ok(hwnd) = FindWindowW(w!("HermesCursorProbe"), None) {
                    // Share the input state of the current foreground thread, which may then
                    // hand the foreground over.
                    let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
                    let me = GetCurrentThreadId();
                    let attached =
                        fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
                    let _ = BringWindowToTop(hwnd);
                    let done = SetForegroundWindow(hwnd).as_bool();
                    if attached {
                        let _ = AttachThreadInput(me, fg_thread, false);
                    }
                    if done && GetForegroundWindow() == hwnd {
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    })
}

fn run_host(job_mask: Option<u32>) -> String {
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args(probe_args()).env(PROBE_ENV, "1");
    if let Some(m) = job_mask {
        cmd.env(JOB_ENV, m.to_string());
    }
    let focus = focus_probe_window();
    let out = cmd.output().unwrap();
    let _ = focus.join();
    probe_line(&String::from_utf8_lossy(&out.stdout))
}

fn sandboxed_plan(exe: &Path, inst: &Path) -> LaunchPlan {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut env = BTreeMap::new();
    env.insert("SystemRoot".into(), root.clone());
    env.insert("windir".into(), root.clone());
    env.insert("PATH".into(), format!(r"{root}\System32"));
    for k in ["USERPROFILE", "LOCALAPPDATA", "APPDATA", "TEMP", "TMP"] {
        env.insert(k.into(), inst.display().to_string());
    }
    env.insert(PROBE_ENV.into(), "1".into());
    let mut args = probe_args();
    let main = args.remove(0);
    LaunchPlan {
        instance: InstanceId::parse("hermes-test-cursor-clip").unwrap(),
        java: exe.to_path_buf(),
        jvm_args: vec![],
        main_class: main.into(),
        game_args: args.into_iter().map(Arg::plain).collect(),
        cwd: inst.to_path_buf(),
        env,
        fs: FsGrants { read_only: vec![], read_write: vec![inst.to_path_buf()] },
        network: NetworkIntent::default(),
        log_format: LogFormat::PlainText,
    }
}

async fn run_sandboxed(profile: SandboxProfile) -> String {
    let inst = tempfile::tempdir().unwrap();
    let exe = inst.path().join("probe.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let mut policy = SandboxPolicy::for_profile(profile);
    policy.network = NetworkPolicy::Blocked;
    let opts = SpawnOptions { grant_java_home: false, ..SpawnOptions::default() };
    let focus = focus_probe_window();
    let mut p = Sandbox::spawn(&sandboxed_plan(&exe, inst.path()), &policy, &opts).unwrap();
    eprintln!("{profile:?}: job UI limits {:?}", p.report().job_ui_restrictions);
    let mut out = p.take_stdout().unwrap();
    let mut err = p.take_stderr().unwrap();
    let (mut so, mut se) = (Vec::new(), Vec::new());
    let (r1, r2, status) = tokio::join!(out.read_to_end(&mut so), err.read_to_end(&mut se), p.wait());
    r1.unwrap();
    r2.unwrap();
    let status = status.unwrap();
    let _ = focus.join();
    if status.code != 0 {
        eprintln!("{profile:?}: exit {} stderr {}", status.code, String::from_utf8_lossy(&se));
    }
    probe_line(&String::from_utf8_lossy(&so))
}

/// DACL of this process' window station in SDDL form.
fn window_station_sddl() -> String {
    use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_WINDOW_OBJECT,
    };
    use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
    use windows::Win32::System::StationsAndDesktops::GetProcessWindowStation;
    // SAFETY: the window station handle is owned by the system; `sd` and `s` are LocalAlloc'd
    // by the APIs and freed below.
    unsafe {
        let ws = GetProcessWindowStation().unwrap();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let r = GetSecurityInfo(
            HANDLE(ws.0),
            SE_WINDOW_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            Some(&mut sd),
        );
        assert!(r.is_ok(), "GetSecurityInfo: {r:?}");
        let mut s = windows::core::PWSTR::null();
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut s,
            None,
        )
        .unwrap();
        let out = s.to_string().unwrap();
        LocalFree(Some(HLOCAL(s.0.cast())));
        LocalFree(Some(HLOCAL(sd.0)));
        out
    }
}

/// While a sandboxed game runs, the window station must hold no ACE for its AppContainer SID:
/// any such ACE makes Chromium-based apps (Edge, VS Code...) close at start-up (see
/// `windows::winsta`). The cursor right goes to a capability in the game's token instead, and
/// is removed when the game ends.
#[tokio::test]
#[ignore = "needs an interactive window station"]
async fn window_station_grants_the_cursor_capability_not_the_container() {
    let inst = tempfile::tempdir().unwrap();
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut plan = sandboxed_plan(&Path::new(&root).join("System32").join("cmd.exe"), inst.path());
    plan.instance = InstanceId::parse("hermes-test-winsta-ace").unwrap();
    plan.main_class = "/c".into();
    plan.game_args = ["for", "/l", "%i", "in", "(1,1,30000)", "do", "rem"].into_iter().map(Arg::plain).collect();
    let mut policy = SandboxPolicy::for_profile(SandboxProfile::Balanced);
    policy.network = NetworkPolicy::Blocked;
    let opts = SpawnOptions { grant_java_home: false, ..SpawnOptions::default() };
    let p = Sandbox::spawn(&plan, &policy, &opts).unwrap();
    let container = p.report().appcontainer_sid.clone().unwrap();
    let caps = p.token_capabilities().unwrap();
    let running = window_station_sddl();
    eprintln!("container {container}, token capabilities {caps:?}\nrunning: {running}");
    assert!(!running.contains(&container), "container SID on the window station: {running}");
    let cap = caps
        .iter()
        .find(|c| running.contains(&format!(";;;{c})")))
        .unwrap_or_else(|| panic!("no token capability is granted on the window station: {running}"))
        .clone();
    assert!(p.report().capabilities.contains(&"hermesClientCursorCapture".to_owned()), "{:?}", p.report());
    p.kill().unwrap();
    let _ = p.wait().await;
    drop(p);
    let after = window_station_sddl();
    assert!(!after.contains(&cap), "cursor capability left on the window station: {after}");
}

#[tokio::test]
#[ignore = "needs an interactive desktop (moves the mouse cursor)"]
async fn cursor_can_be_confined_inside_the_sandbox() {
    let host = run_host(None);
    eprintln!("unsandboxed:          {host}");
    assert!(host.contains("clip=ok") && host.contains("clip_effective=true"), "no usable desktop: {host}");
    for (name, mask) in [
        ("handles", 0x1u32),
        ("readclipboard", 0x2),
        ("writeclipboard", 0x4),
        ("systemparameters", 0x8),
        ("displaysettings", 0x10),
        ("globalatoms", 0x20),
        ("desktop", 0x40),
        ("exitwindows", 0x80),
    ] {
        eprintln!("job {name:<17} {}", run_host(Some(mask)));
    }
    let off = run_sandboxed(SandboxProfile::Off).await;
    let balanced = run_sandboxed(SandboxProfile::Balanced).await;
    let strict = run_sandboxed(SandboxProfile::Strict).await;
    eprintln!("sandbox off:          {off}\nsandbox balanced:     {balanced}\nsandbox strict:       {strict}");
    for (name, line) in [("off", &off), ("balanced", &balanced), ("strict", &strict)] {
        // Needs `WINSTA_WRITEATTRIBUTES` (granted by `spawn`, see `windows::winsta`).
        assert!(line.contains("clip=ok") && line.contains("clip_effective=true"), "{name}: {line}");
        // `SetCursorPos` from the Low-IL AppContainer is also refused (without an error code)
        // while a higher-IL window has the focus, so it is only checked when the probe got the
        // foreground, as the game window has while the player is playing.
        if line.contains("fg=true") {
            assert!(line.contains("setpos=ok") && line.contains("pos_effective=true"), "{name}: {line}");
        } else {
            assert!(!line.contains("setpos=err(0x80070005)"), "{name}: window station access missing: {line}");
        }
    }
}
