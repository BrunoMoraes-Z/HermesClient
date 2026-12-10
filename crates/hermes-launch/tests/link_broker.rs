//! The link broker's Java agent (`hermes_launch::broker`) inside the real AppContainer, for
//! every Hermes-managed runtime in the e2e data root (Java 8/17/21/25 when installed). Gated:
//! `#[ignore]` **and** `HERMES_E2E=1`; needs a JDK (`javac`) to compile the probe
//! (`HERMES_JAVAC`, else the newest under `C:\Program Files\Java`).
//!
//! ```text
//! $env:HERMES_E2E="1"; cargo test -p hermes-launch --test link_broker -- --ignored --nocapture
//! ```
#![cfg(windows)]

use std::path::{Path, PathBuf};

use hermes_core::InstanceId;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
use hermes_launch::broker::{BrokerContext, GameRequest, request_target};
use hermes_sandbox::{Sandbox, SpawnOptions, VirtualDrive};
use hermes_store::DataDirs;
use tokio::io::AsyncReadExt;

fn enabled() -> bool {
    std::env::var("HERMES_E2E").is_ok_and(|v| v == "1")
}

fn data_root() -> PathBuf {
    std::env::var_os("HERMES_E2E_ROOT").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("hermes-e2e"))
}

fn javac() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("HERMES_JAVAC") {
        return Some(PathBuf::from(p));
    }
    let major = |p: &Path| {
        let name = p.file_name()?.to_str()?;
        name.strip_prefix("jdk-")?.split('.').next()?.parse::<u32>().ok()
    };
    std::fs::read_dir(r"C:\Program Files\Java")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|home| home.join("bin").join("javac.exe").is_file())
        .filter_map(|home| major(&home).map(|m| (m, home)))
        .max_by_key(|(m, _)| *m)
        .map(|(_, home)| home.join("bin").join("javac.exe"))
}

fn managed_runtimes(dirs: &DataDirs) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dirs.java())
        .map(|rd| rd.flatten().map(|e| e.path().join("bin").join("java.exe")).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

#[tokio::test]
#[ignore = "needs HERMES_E2E=1, a JDK (javac) and managed runtimes in the e2e data root"]
async fn game_requests_reach_the_launcher_from_the_appcontainer() {
    if !enabled() {
        eprintln!("HERMES_E2E != 1; skipping");
        return;
    }
    let dirs = DataDirs::at(data_root());
    dirs.ensure().unwrap();
    let Some(javac) = javac() else {
        eprintln!("no javac found; skipping");
        return;
    };
    let runtimes = managed_runtimes(&dirs);
    assert!(!runtimes.is_empty(), "no managed runtimes under {}", dirs.java().display());

    let instance = dirs.root.join("instances").join("hermes-broker-probe");
    let _ = std::fs::remove_dir_all(&instance);
    let (classes, home, shots) = (instance.join("classes"), instance.join("home"), instance.join("screenshots"));
    for d in [&classes, &home, &shots] {
        std::fs::create_dir_all(d).unwrap();
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/BrokerProbe.java");
    let st = std::process::Command::new(&javac)
        .args(["--release", "8", "-nowarn", "-d"])
        .arg(&classes)
        .arg(&source)
        .status()
        .unwrap();
    assert!(st.success(), "javac failed");
    let jar = hermes_launch::shim::ensure_shim_jar(&dirs).unwrap();

    let drive = VirtualDrive::acquire(&dirs.root).unwrap();
    let drives: Vec<_> = drive.mapping().into_iter().cloned().collect();
    let m = |p: &Path| drive.map(p);
    let broker = BrokerContext::new(drives.clone(), &instance);
    let mut policy = SandboxPolicy::for_profile(SandboxProfile::Balanced);
    policy.network = NetworkPolicy::Blocked;
    let shots_real = std::fs::canonicalize(&shots).unwrap();
    for java in &runtimes {
        let mut jvm = hermes_launch::shim::shim_jvm_args(&m(&jar), &drives);
        jvm.extend(hermes_launch::shim::broker_jvm_args(&m(&jar), false));
        let mut jvm: Vec<Arg> = jvm.into_iter().map(Arg::Plain).collect();
        jvm.push(Arg::Plain(format!("-Djava.io.tmpdir={}", m(&home).display())));
        jvm.extend([Arg::plain("-cp"), Arg::Plain(m(&classes).display().to_string())]);
        let mut env = hermes_launch::plan::base_env(&m(&home).display().to_string(), &m(&home).display().to_string());
        env.insert("LOCALAPPDATA".into(), m(&home).display().to_string());
        let plan = LaunchPlan {
            instance: InstanceId::parse("hermes-test-link-broker").unwrap(),
            java: m(java),
            jvm_args: jvm,
            main_class: "BrokerProbe".into(),
            game_args: vec![Arg::Plain(m(&shots).display().to_string())],
            cwd: m(&home),
            env,
            fs: FsGrants { read_only: vec![m(&classes), m(&dirs.libraries())], read_write: vec![m(&home), m(&shots)] },
            network: NetworkIntent::default(),
            log_format: LogFormat::PlainText,
        };
        let opts = SpawnOptions { virtual_drive: drive.mapping().cloned(), ..SpawnOptions::default() };
        let mut p = Sandbox::spawn(&plan, &policy, &opts).unwrap();
        let (mut so, mut se) = (Vec::new(), Vec::new());
        let (mut out, mut err) = (p.take_stdout().unwrap(), p.take_stderr().unwrap());
        let (_, _, status) = tokio::join!(out.read_to_end(&mut so), err.read_to_end(&mut se), p.wait());
        let (stdout, stderr) = (String::from_utf8_lossy(&so).into_owned(), String::from_utf8_lossy(&se).into_owned());
        eprintln!("== {} (exit {:?})\n{stdout}{stderr}", java.display(), status.as_ref().map(|s| s.code));
        let requests: Vec<GameRequest> =
            stderr.lines().filter_map(request_target).map(|t| broker.resolve(t).unwrap()).collect();
        assert_eq!(
            requests,
            [
                GameRequest::OpenUrl {
                    url: "https://example.com/from-the-game?a=1".into(),
                    host: "example.com".into()
                },
                GameRequest::ShowPath(shots_real.clone()),
                GameRequest::OpenUrl { url: "https://example.org/desktop".into(), host: "example.org".into() },
            ],
            "{}",
            java.display()
        );
        assert!(stdout.contains("rundll32.url=exit 0"), "{stdout}");
        assert!(stdout.contains("desktop.browse=ok"), "{stdout}");
        // The agent takes over only link/folder commands: the rest is still blocked.
        assert!(stdout.contains("other=blocked"), "{stdout}");
    }
    drop(drive);
    let _ = std::fs::remove_dir_all(&instance);
}
