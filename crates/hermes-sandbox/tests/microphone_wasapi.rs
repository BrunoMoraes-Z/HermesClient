//! Microphone access from inside the AppContainer, measured with WASAPI (the API OpenAL Soft and
//! Java's sound stack end up on). This test binary copies itself into a temporary instance folder
//! and runs its own `wasapi_probe_helper` inside the sandbox, with the microphone allowed and
//! denied, plus once unsandboxed as a baseline.
//!
//! **Measured on Windows 11 26200 (2026-12):** the `microphone` capability is in the token only
//! when allowed (see `windows_sandbox.rs`), but Windows does not enforce it for an *unpackaged*
//! AppContainer process: capture opened and delivered packets in all three runs. What does gate
//! the sandboxed game is the Windows privacy switch "Let desktop apps access your microphone":
//! with it off, all three runs failed at `GetDefaultAudioEndpoint` (`0x80070490`). The assertions
//! pin that behaviour; if the "denied" run starts failing, Windows began enforcing the capability
//! and `docs/02-sandbox.md` and the UI note (`perm-microphone-windows-note`) must be updated.
//!
//! Ignored by default: it needs a capture device. Run with
//! `cargo test -p hermes-sandbox --test microphone_wasapi -- --include-ignored --nocapture`.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use hermes_core::InstanceId;
use hermes_core::Permission;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
use hermes_sandbox::{Sandbox, SpawnOptions};
use tokio::io::AsyncReadExt;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, eCapture, eConsole,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};

const PROBE_ENV: &str = "HERMES_WASAPI_PROBE";

/// Opens the default capture endpoint in shared mode for ~1.5 s and prints one `WASAPI ...` line:
/// the failing step and HRESULT, or the packet count, how many packets the audio engine flagged
/// as silent (what Windows does when microphone access is denied) and the peak sample.
fn wasapi_probe() -> String {
    // SAFETY: plain COM calls on this thread; every pointer comes from the API.
    unsafe {
        if let Err(e) = CoInitializeEx(None, COINIT_MULTITHREADED).ok() {
            return format!("WASAPI step=coinit hr={:#010x}", e.code().0);
        }
        let step = |name: &str, e: windows::core::Error| format!("WASAPI step={name} hr={:#010x}", e.code().0);
        let en: IMMDeviceEnumerator = match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
            Ok(v) => v,
            Err(e) => return step("enumerator", e),
        };
        let dev = match en.GetDefaultAudioEndpoint(eCapture, eConsole) {
            Ok(v) => v,
            Err(e) => return step("endpoint", e),
        };
        let client: IAudioClient = match dev.Activate(CLSCTX_ALL, None) {
            Ok(v) => v,
            Err(e) => return step("activate", e),
        };
        let fmt = match client.GetMixFormat() {
            Ok(v) => v,
            Err(e) => return step("mixformat", e),
        };
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 10_000_000, 0, fmt, None);
        let bits = (*fmt).wBitsPerSample;
        let channels = u32::from((*fmt).nChannels);
        CoTaskMemFree(Some(fmt.cast()));
        if let Err(e) = init {
            return step("initialize", e);
        }
        let capture: IAudioCaptureClient = match client.GetService() {
            Ok(v) => v,
            Err(e) => return step("service", e),
        };
        if let Err(e) = client.Start() {
            return step("start", e);
        }
        let (mut packets, mut silent, mut peak) = (0u32, 0u32, 0f32);
        let end = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
            while capture.GetNextPacketSize().unwrap_or(0) > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                if let Err(e) = capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) {
                    return step("getbuffer", e);
                }
                packets += 1;
                if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 {
                    silent += 1;
                } else if bits == 32 && !data.is_null() {
                    // Shared-mode mix format is 32-bit float on every current Windows build.
                    let samples = std::slice::from_raw_parts(data.cast::<f32>(), (frames * channels) as usize);
                    peak = samples.iter().fold(peak, |m, s| m.max(s.abs()));
                }
                let _ = capture.ReleaseBuffer(frames);
            }
        }
        let _ = client.Stop();
        format!("WASAPI step=done packets={packets} silent={silent} peak={peak:.6}")
    }
}

/// Entry point used when this binary runs inside the sandbox (does nothing otherwise).
#[test]
#[ignore = "helper: runs only with HERMES_WASAPI_PROBE=1"]
fn wasapi_probe_helper() {
    if std::env::var(PROBE_ENV).as_deref() == Ok("1") {
        println!("{}", wasapi_probe());
    }
}

fn probe_args() -> Vec<&'static str> {
    vec!["--exact", "wasapi_probe_helper", "--include-ignored", "--nocapture", "--test-threads=1"]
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
        instance: InstanceId::parse("hermes-test-mic-wasapi").unwrap(),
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

async fn run_sandboxed(perm: Permission) -> String {
    let inst = tempfile::tempdir().unwrap();
    let exe = inst.path().join("probe.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let mut policy = SandboxPolicy::for_profile(SandboxProfile::Balanced);
    policy.network = NetworkPolicy::Blocked;
    policy.microphone = perm;
    let opts = SpawnOptions { grant_java_home: false, ..SpawnOptions::default() };
    let mut p = Sandbox::spawn(&sandboxed_plan(&exe, inst.path()), &policy, &opts).unwrap();
    eprintln!("{perm:?}: report capabilities {:?}", p.report().capabilities);
    let mut out = p.take_stdout().unwrap();
    let mut err = p.take_stderr().unwrap();
    let (mut so, mut se) = (Vec::new(), Vec::new());
    let (r1, r2, status) = tokio::join!(out.read_to_end(&mut so), err.read_to_end(&mut se), p.wait());
    r1.unwrap();
    r2.unwrap();
    let status = status.unwrap();
    let stdout = String::from_utf8_lossy(&so).into_owned();
    eprintln!("{perm:?}: exit {} stderr {}", status.code, String::from_utf8_lossy(&se));
    probe_line(&stdout)
}

fn probe_line(stdout: &str) -> String {
    // libtest may print `test wasapi_probe_helper ... ` on the same line.
    stdout.lines().find_map(|l| l.find("WASAPI ").map(|i| &l[i..])).unwrap_or("WASAPI step=missing").to_owned()
}

#[tokio::test]
#[ignore = "requires a microphone"]
async fn wasapi_capture_follows_policy() {
    let host = std::process::Command::new(std::env::current_exe().unwrap())
        .args(probe_args())
        .env(PROBE_ENV, "1")
        .output()
        .unwrap();
    let host = probe_line(&String::from_utf8_lossy(&host.stdout));
    let allow = run_sandboxed(Permission::Allow).await;
    let deny = run_sandboxed(Permission::Deny).await;
    eprintln!("unsandboxed: {host}\nallow:       {allow}\ndeny:        {deny}");
    assert!(host.contains("step=done"), "no usable microphone on this machine: {host}");
    assert!(allow.contains("step=done"), "{allow}");
    let all_silent = |l: &str| {
        let n = |k: &str| l.split(' ').find_map(|f| f.strip_prefix(k)).and_then(|v| v.parse::<u32>().ok());
        matches!((n("packets="), n("silent=")), (Some(p), Some(s)) if p > 0 && p == s)
    };
    assert!(!all_silent(&allow), "allowed, but Windows fed silence: {allow}");
    // Known limitation (see the module docs): not enforced by Windows for unpackaged AppContainers.
    assert!(
        deny.contains("step=done") && !all_silent(&deny),
        "the denied run no longer captures: Windows now enforces the capability, update the docs: {deny}"
    );
}
