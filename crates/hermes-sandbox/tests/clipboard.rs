//! Clipboard from inside the sandbox: what GLFW (LWJGL 3) does for Ctrl+V / Ctrl+C
//! (`OpenClipboard(window)` + `GetClipboardData(CF_UNICODETEXT)` / `SetClipboardData`). This
//! test binary copies itself into a temporary instance folder and runs its own
//! `clipboard_probe_helper` unsandboxed, inside a plain Job Object with each relevant
//! `JOB_OBJECT_UILIMIT_*` flag alone, and in the sandbox with the `Off` and `Balanced` profiles.
//!
//! Ignored by default: it needs an interactive desktop and overwrites the clipboard (the previous
//! text is restored). Run with
//! `cargo test -p hermes-sandbox --test clipboard -- --include-ignored --nocapture`.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use hermes_core::InstanceId;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
use hermes_sandbox::{Sandbox, SpawnOptions};
use tokio::io::AsyncReadExt;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_UILIMIT, JOBOBJECT_BASIC_UI_RESTRICTIONS,
    JobObjectBasicUIRestrictions, SetInformationJobObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcess, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
    GetForegroundWindow, GetWindowThreadProcessId, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOW,
    SetForegroundWindow, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::w;

const PROBE_ENV: &str = "HERMES_CLIPBOARD_PROBE";
const JOB_ENV: &str = "HERMES_CLIPBOARD_PROBE_JOB";
/// "1": the probe does not try to take the foreground.
const NOFOCUS_ENV: &str = "HERMES_CLIPBOARD_PROBE_NOFOCUS";
const CF_UNICODETEXT: u32 = 13;
const WRITTEN: &str = "written-by-the-probe";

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

fn open(hwnd: Option<HWND>) -> Result<(), String> {
    // GLFW retries `OpenClipboard` a few times.
    let mut last = String::new();
    for _ in 0..3 {
        // SAFETY: plain Win32 call.
        match unsafe { OpenClipboard(hwnd) } {
            Ok(()) => return Ok(()),
            Err(e) => last = format!("{:#x}", e.code().0),
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(last)
}

/// Reads `CF_UNICODETEXT` (`Err` holds the failing step).
fn read_text(hwnd: Option<HWND>) -> Result<String, String> {
    open(hwnd).map_err(|e| format!("open({e})"))?;
    // SAFETY: clipboard opened above; the data handle is only used while it stays open.
    let r = unsafe {
        match GetClipboardData(CF_UNICODETEXT) {
            Err(e) => Err(format!("get({:#x})", e.code().0)),
            Ok(h) => {
                let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
                if p.is_null() {
                    Err("lock".to_owned())
                } else {
                    let mut n = 0;
                    while *p.add(n) != 0 {
                        n += 1;
                    }
                    let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                    let _ = GlobalUnlock(HGLOBAL(h.0));
                    Ok(s)
                }
            }
        }
    };
    // SAFETY: opened above.
    let _ = unsafe { CloseClipboard() };
    r
}

fn write_text(hwnd: Option<HWND>, text: &str) -> Result<(), String> {
    open(hwnd).map_err(|e| format!("open({e})"))?;
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    // SAFETY: clipboard opened above; ownership of the global passes to the system on success.
    let r = unsafe {
        (|| {
            EmptyClipboard().map_err(|e| format!("empty({:#x})", e.code().0))?;
            let g = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2).map_err(|e| format!("alloc({e})"))?;
            let p = GlobalLock(g) as *mut u16;
            std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
            let _ = GlobalUnlock(g);
            SetClipboardData(CF_UNICODETEXT, Some(HANDLE(g.0))).map_err(|e| format!("set({:#x})", e.code().0))?;
            Ok(())
        })()
    };
    // SAFETY: opened above.
    let _ = unsafe { CloseClipboard() };
    r
}

fn clipboard_probe() -> String {
    // SAFETY: Win32 calls on this thread; every pointer is to a local.
    unsafe {
        if let Some(mask) = std::env::var(JOB_ENV).ok().and_then(|v| v.parse::<u32>().ok()) {
            let job = CreateJobObjectW(None, None).unwrap();
            let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictionsClass: JOB_OBJECT_UILIMIT(mask) };
            let set = SetInformationJobObject(
                job,
                JobObjectBasicUIRestrictions,
                (&ui as *const JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            );
            if let Err(e) = set.and_then(|()| AssignProcessToJobObject(job, GetCurrentProcess())) {
                return format!("CLIP job=assign-failed({e})");
            }
        }
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: w!("HermesClipboardProbe"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("HermesClipboardProbe"),
            w!("Hermes clipboard probe"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            200,
            200,
            320,
            200,
            None,
            None,
            Some(instance.into()),
            None,
        ) {
            Ok(h) => h,
            Err(e) => return format!("CLIP window=failed({e})"),
        };
        let _ = ShowWindow(hwnd, SW_SHOW);
        if std::env::var(NOFOCUS_ENV).as_deref() != Ok("1") {
            let _ = SetForegroundWindow(hwnd);
            let deadline = Instant::now() + Duration::from_secs(2);
            while GetForegroundWindow() != hwnd && Instant::now() < deadline {
                pump(Instant::now() + Duration::from_millis(50));
            }
        }
        pump(Instant::now() + Duration::from_millis(200));
        let fg = GetForegroundWindow() == hwnd;
        let read = match read_text(Some(hwnd)) {
            Ok(s) => format!("ok({s})"),
            Err(e) => format!("err({e})"),
        };
        let write = match write_text(Some(hwnd), WRITTEN) {
            Ok(()) => "ok".to_owned(),
            Err(e) => format!("err({e})"),
        };
        let _ = DestroyWindow(hwnd);
        format!("CLIP fg={fg} read={read} write={write}")
    }
}

#[test]
#[ignore = "helper: runs only with HERMES_CLIPBOARD_PROBE=1"]
fn clipboard_probe_helper() {
    if std::env::var(PROBE_ENV).as_deref() == Ok("1") {
        println!("{}", clipboard_probe());
    }
}

fn probe_args() -> Vec<&'static str> {
    vec!["--exact", "clipboard_probe_helper", "--include-ignored", "--nocapture", "--test-threads=1"]
}

fn probe_line(stdout: &str) -> String {
    stdout.lines().find_map(|l| l.find("CLIP ").map(|i| &l[i..])).unwrap_or("CLIP missing").to_owned()
}

fn focus_probe_window() -> std::thread::JoinHandle<()> {
    std::thread::spawn(|| {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            // SAFETY: plain Win32 calls with constant arguments.
            unsafe {
                if let Ok(hwnd) = FindWindowW(w!("HermesClipboardProbe"), None) {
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

fn sandboxed_plan(exe: &Path, inst: &Path, focus: bool) -> LaunchPlan {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut env = BTreeMap::new();
    env.insert("SystemRoot".into(), root.clone());
    env.insert("windir".into(), root.clone());
    env.insert("PATH".into(), format!(r"{root}\System32"));
    for k in ["USERPROFILE", "LOCALAPPDATA", "APPDATA", "TEMP", "TMP"] {
        env.insert(k.into(), inst.display().to_string());
    }
    env.insert(PROBE_ENV.into(), "1".into());
    if !focus {
        env.insert(NOFOCUS_ENV.into(), "1".into());
    }
    let mut args = probe_args();
    let main = args.remove(0);
    LaunchPlan {
        instance: InstanceId::parse("hermes-test-clipboard").unwrap(),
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

async fn run_sandboxed(profile: SandboxProfile, focus: bool) -> String {
    let inst = tempfile::tempdir().unwrap();
    let exe = inst.path().join("probe.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let mut policy = SandboxPolicy::for_profile(profile);
    policy.network = NetworkPolicy::Blocked;
    let opts = SpawnOptions { grant_java_home: false, ..SpawnOptions::default() };
    let focuser = focus.then(focus_probe_window);
    let mut p = Sandbox::spawn(&sandboxed_plan(&exe, inst.path(), focus), &policy, &opts).unwrap();
    let mut out = p.take_stdout().unwrap();
    let mut err = p.take_stderr().unwrap();
    let (mut so, mut se) = (Vec::new(), Vec::new());
    let (r1, r2, status) = tokio::join!(out.read_to_end(&mut so), err.read_to_end(&mut se), p.wait());
    r1.unwrap();
    r2.unwrap();
    let status = status.unwrap();
    if let Some(f) = focuser {
        let _ = f.join();
    }
    if status.code != 0 {
        eprintln!("{profile:?}: exit {} stderr {}", status.code, String::from_utf8_lossy(&se));
    }
    probe_line(&String::from_utf8_lossy(&so))
}

#[tokio::test]
#[ignore = "needs an interactive desktop (overwrites the clipboard)"]
async fn clipboard_inside_the_sandbox() {
    let saved = read_text(None).ok();
    let set = |s: &str| write_text(None, s).unwrap();

    set("host-text");
    eprintln!("unsandboxed:            {}", run_host(None));
    for (name, mask) in [("handles", 0x1u32), ("globalatoms", 0x20), ("desktop", 0x40)] {
        set("host-text");
        eprintln!("job {name:<19} {}", run_host(Some(mask)));
    }
    let mut lines = Vec::new();
    for (profile, focus) in [
        (SandboxProfile::Off, true),
        (SandboxProfile::Balanced, true),
        (SandboxProfile::Balanced, false),
        (SandboxProfile::Strict, true),
    ] {
        set("host-text");
        let line = run_sandboxed(profile, focus).await;
        let after = read_text(None).unwrap_or_else(|e| format!("<{e}>"));
        eprintln!("sandbox {profile:?} focus={focus}: {line}  (clipboard after: {after})");
        lines.push((profile, focus, line));
    }
    if let Some(s) = saved {
        set(&s);
    }
    for (profile, focus, line) in &lines {
        if *profile == SandboxProfile::Strict {
            assert!(!line.contains("read=ok(host-text)"), "Strict must not read the clipboard: {line}");
        } else if *focus && line.contains("fg=true") {
            assert!(line.contains("read=ok(host-text)"), "{profile:?}: paste must work: {line}");
            assert!(line.contains("write=ok"), "{profile:?}: copy must work: {line}");
        }
    }
}
