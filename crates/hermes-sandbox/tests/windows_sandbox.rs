//! Real Windows integration tests: spawn system executables (and Java, if
//! installed) inside the Job Object / AppContainer and check the boundaries.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hermes_core::InstanceId;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
use hermes_sandbox::{GameProcess, IsolationLevel, Sandbox, SandboxEvent, SpawnOptions};
use tokio::io::AsyncReadExt;

fn system32(exe: &str) -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    Path::new(&root).join("System32").join(exe)
}

fn base_env(tmp: &Path) -> BTreeMap<String, String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut env = BTreeMap::new();
    env.insert("SystemRoot".into(), root.clone());
    env.insert("windir".into(), root.clone());
    env.insert("PATH".into(), format!(r"{root}\System32"));
    env.insert("TEMP".into(), tmp.display().to_string());
    env.insert("TMP".into(), tmp.display().to_string());
    env.insert("HERMES_TEST_MARKER".into(), "sandboxed".into());
    let omit = std::env::var("HERMES_TEST_OMIT").unwrap_or_default();
    for k in ["USERPROFILE", "LOCALAPPDATA", "APPDATA"] {
        if !omit.split(',').any(|o| o == k) {
            env.insert(k.into(), tmp.display().to_string());
        }
    }
    env
}

/// `cmd.exe /c <args...>` as a LaunchPlan (main_class = "/c").
fn cmd_plan(id: &str, cwd: &Path, args: &[&str]) -> LaunchPlan {
    LaunchPlan {
        instance: InstanceId::parse(id).unwrap(),
        java: system32("cmd.exe"),
        jvm_args: vec![],
        main_class: "/c".into(),
        game_args: args.iter().map(|a| Arg::plain(*a)).collect(),
        cwd: cwd.to_path_buf(),
        env: base_env(cwd),
        fs: FsGrants { read_only: vec![], read_write: vec![cwd.to_path_buf()] },
        network: NetworkIntent::default(),
        log_format: LogFormat::PlainText,
    }
}

fn balanced(network: NetworkPolicy) -> SandboxPolicy {
    let mut p = SandboxPolicy::for_profile(SandboxProfile::Balanced);
    p.network = network;
    p
}

fn cmd_opts() -> SpawnOptions {
    // cmd.exe lives in System32: never touch its ACL.
    SpawnOptions { grant_java_home: false, ..SpawnOptions::default() }
}

struct Output {
    code: i64,
    stdout: String,
    stderr: String,
    events: Vec<SandboxEvent>,
}

async fn run(mut p: GameProcess) -> Output {
    let mut out = p.take_stdout().unwrap();
    let mut err = p.take_stderr().unwrap();
    let mut events = p.take_events().unwrap();
    let (mut so, mut se) = (Vec::new(), Vec::new());
    let (r1, r2, status) = tokio::join!(out.read_to_end(&mut so), err.read_to_end(&mut se), p.wait());
    r1.unwrap();
    r2.unwrap();
    let status = status.unwrap();
    // Give the completion port thread a moment to deliver the final messages.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut evs = Vec::new();
    while let Ok(e) = events.try_recv() {
        evs.push(e);
    }
    Output {
        code: status.code,
        stdout: String::from_utf8_lossy(&so).into_owned(),
        stderr: String::from_utf8_lossy(&se).into_owned(),
        events: evs,
    }
}

#[tokio::test]
async fn appcontainer_runs_system_executable() {
    let dir = tempfile::tempdir().unwrap();
    let plan = cmd_plan("hermes-test-echo", dir.path(), &["echo", "hello-from-sandbox"]);
    let p = Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &cmd_opts()).unwrap();
    assert_eq!(p.report().isolation, IsolationLevel::AppContainer);
    assert_eq!(p.report().appcontainer_name.as_deref(), Some("HermesClient.hermes-test-echo"));
    assert!(p.report().appcontainer_sid.as_deref().unwrap().starts_with("S-1-15-2-"));
    let o = run(p).await;
    assert_eq!(o.code, 0, "stderr: {}", o.stderr);
    assert!(o.stdout.contains("hello-from-sandbox"));
    assert!(o.events.iter().any(|e| matches!(e, SandboxEvent::AllProcessesExited)), "{:?}", o.events);
}

#[tokio::test]
async fn environment_is_only_plan_env() {
    let dir = tempfile::tempdir().unwrap();
    let plan = cmd_plan("hermes-test-env", dir.path(), &["set"]);
    let p = Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &cmd_opts()).unwrap();
    let o = run(p).await;
    assert_eq!(o.code, 0, "stderr: {}", o.stderr);
    assert!(o.stdout.contains("HERMES_TEST_MARKER=sandboxed"));
    let upper = o.stdout.to_uppercase();
    eprintln!(
        "sandboxed env:
{}",
        o.stdout
    );
    for leaked in ["USERNAME=", "USERDOMAIN=", "CARGO", "RUSTUP"] {
        assert!(!upper.contains(leaked), "launcher env leaked ({leaked}):\n{}", o.stdout);
    }
}

#[tokio::test]
async fn appcontainer_cannot_read_outside_grants() {
    let granted = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap(); // %TEMP%\..., not granted
    let secret = other.path().join("secret.txt");
    std::fs::write(&secret, "TOP-SECRET-CANARY").unwrap();
    let secret_s = secret.display().to_string();

    // Control: without isolation (Off) the file is readable — the test is meaningful.
    let plan = cmd_plan("hermes-test-read", granted.path(), &["type", &secret_s]);
    let off = SandboxPolicy::for_profile(SandboxProfile::Off);
    let o = run(Sandbox::spawn(&plan, &off, &cmd_opts()).unwrap()).await;
    assert!(o.stdout.contains("TOP-SECRET-CANARY"), "control failed: {}", o.stderr);

    let o = run(Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &cmd_opts()).unwrap()).await;
    assert!(!o.stdout.contains("TOP-SECRET-CANARY"), "sandbox leaked the canary");
    assert_ne!(o.code, 0);
    eprintln!("read outside grants -> code {}, stderr: {}", o.code, o.stderr.trim());
}

#[tokio::test]
async fn appcontainer_can_write_inside_read_write_grant() {
    let dir = tempfile::tempdir().unwrap();
    let plan = cmd_plan("hermes-test-write", dir.path(), &["echo", "written>out.txt"]);
    let o = run(Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &cmd_opts()).unwrap()).await;
    assert_eq!(o.code, 0, "stderr: {}", o.stderr);
    let content = std::fs::read_to_string(dir.path().join("out.txt")).unwrap();
    assert!(content.contains("written"));
}

/// The opt-in Low integrity label also works (and is revoked by the ledger).
#[tokio::test]
async fn write_with_low_label_and_ledger_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = tempfile::tempdir().unwrap();
    let ledger_file = ledger.path().join("acl.json");
    let plan = cmd_plan("hermes-test-label", dir.path(), &["echo", "x>out.txt"]);
    let opts = SpawnOptions { label_read_write_low: true, acl_ledger: Some(ledger_file.clone()), ..cmd_opts() };
    let p = Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &opts).unwrap();
    assert!(p.report().acl_grants.iter().any(|g| g.low_label));
    let o = run(p).await;
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(dir.path().join("out.txt").exists());
    let ledger = hermes_sandbox::AclLedger::load(&ledger_file).unwrap();
    assert!(!ledger.grants.is_empty());
    hermes_sandbox::revoke_ledger(&ledger_file).unwrap();
    assert!(hermes_sandbox::AclLedger::load(&ledger_file).unwrap().grants.is_empty());

    // After revocation the container can no longer write there.
    std::fs::remove_file(dir.path().join("out.txt")).unwrap();
    let opts = SpawnOptions { grant_java_home: false, ..SpawnOptions::default() };
    let mut plan = plan;
    plan.fs.read_write.clear();
    plan.fs.read_only.push(dir.path().to_path_buf());
    let o = run(Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &opts).unwrap()).await;
    assert!(!dir.path().join("out.txt").exists(), "write succeeded with read-only grant: {}", o.stderr);
}

#[tokio::test]
async fn appcontainer_requires_localappdata() {
    let dir = tempfile::tempdir().unwrap();
    let mut plan = cmd_plan("hermes-test-noenv", dir.path(), &["echo"]);
    plan.env.remove("LOCALAPPDATA");
    let r = Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &cmd_opts());
    assert!(matches!(r, Err(hermes_sandbox::SandboxError::InvalidPlan(_))));
}

#[tokio::test]
async fn appcontainer_cannot_create_child_process() {
    let dir = tempfile::tempdir().unwrap();
    let plan = cmd_plan("hermes-test-child", dir.path(), &["cmd", "/c", "echo", "nested-child-ran"]);
    let o = run(Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &cmd_opts()).unwrap()).await;
    assert!(!o.stdout.contains("nested-child-ran"), "child process ran: {}", o.stdout);
    assert_ne!(o.code, 0);
    eprintln!("child process -> code {}, stderr: {}, events: {:?}", o.code, o.stderr.trim(), o.events);
}

/// Off profile with children disallowed (Job + CHILD_PROCESS_POLICY, no
/// AppContainer) also blocks the child. CHILD_PROCESS_POLICY rejects the
/// creation before the Job's ActiveProcessLimit is reached, so no
/// `ChildProcessBlocked` event is produced; the Job limit is a second layer.
#[tokio::test]
async fn job_only_profile_blocks_child_when_disallowed() {
    let dir = tempfile::tempdir().unwrap();
    let plan = cmd_plan("hermes-test-joblimit", dir.path(), &["cmd", "/c", "echo", "nested-child-ran"]);
    let mut policy = SandboxPolicy::for_profile(SandboxProfile::Off);
    policy.allow_child_processes = false;
    let o = run(Sandbox::spawn(&plan, &policy, &cmd_opts()).unwrap()).await;
    assert!(!o.stdout.contains("nested-child-ran"));
    assert_ne!(o.code, 0);
    eprintln!("job-only child -> code {}, events: {:?}", o.code, o.events);
}

#[tokio::test]
async fn off_profile_allows_child_and_kill_terminates_job() {
    let dir = tempfile::tempdir().unwrap();
    let plan = cmd_plan("hermes-test-kill", dir.path(), &["ping", "-n", "30", "127.0.0.1"]);
    let off = SandboxPolicy::for_profile(SandboxProfile::Off);
    let p = Sandbox::spawn(&plan, &off, &cmd_opts()).unwrap();
    assert_eq!(p.report().isolation, IsolationLevel::JobOnly);
    assert!(p.check_startup(Duration::from_millis(500)).await.unwrap().is_none());
    let started = std::time::Instant::now();
    p.kill().unwrap();
    let status = p.wait().await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(status.code, 1);
}

#[tokio::test]
async fn early_exit_is_reported_as_appcontainer_failure() {
    let dir = tempfile::tempdir().unwrap();
    let plan = cmd_plan("hermes-test-early", dir.path(), &["exit", "7"]);
    let p = Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &cmd_opts()).unwrap();
    let err = p.check_startup(Duration::from_secs(5)).await.unwrap_err();
    assert!(matches!(
        err,
        hermes_sandbox::SandboxError::AppContainerFailed {
            stage: hermes_sandbox::AppContainerStage::EarlyExit,
            code: Some(7),
            ..
        }
    ));
}

#[tokio::test]
async fn server_list_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let plan = cmd_plan("hermes-test-srvlist", dir.path(), &["echo"]);
    let r = Sandbox::spawn(&plan, &balanced(NetworkPolicy::ServerList), &cmd_opts());
    assert!(matches!(r, Err(hermes_sandbox::SandboxError::Unsupported(_))));
}

// ---------------------------------------------------------------- Java (F0)

fn find_jdks() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for base in [r"C:\Program Files\Java", r"C:\Program Files\Eclipse Adoptium", r"C:\Program Files\Microsoft"] {
        let Ok(rd) = std::fs::read_dir(base) else { continue };
        for e in rd.flatten() {
            let java = e.path().join("bin").join("java.exe");
            if java.is_file() {
                v.push(java);
            }
        }
    }
    v.sort();
    v
}

/// Major version from a `.../jdk-NN.../bin/java.exe` or `jdk1.8...` path.
fn jdk_major(java: &Path) -> u32 {
    let dir = java.parent().and_then(Path::parent).and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
    let dir = dir.unwrap_or_default();
    let digits: String =
        dir.trim_start_matches(|c: char| !c.is_ascii_digit()).chars().take_while(char::is_ascii_digit).collect();
    match digits.parse::<u32>() {
        Ok(1) => 8,
        Ok(n) => n,
        Err(_) => 0,
    }
}

fn java_plan(id: &str, java: &Path, inst: &Path, args: &[&str]) -> LaunchPlan {
    let tmp = inst.join("tmp");
    let home = inst.join("home");
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let mut jvm = vec![
        "-XX:-UsePerfData".to_owned(),
        format!("-Djava.io.tmpdir={}", tmp.display()),
        format!("-Duser.home={}", home.display()),
    ];
    let mut rest: Vec<&str> = args.to_vec();
    let main = rest.remove(0).to_owned();
    jvm.retain(|_| true);
    let mut env = base_env(&tmp);
    env.insert("USERPROFILE".into(), home.display().to_string());
    env.insert("APPDATA".into(), home.display().to_string());
    env.insert("LOCALAPPDATA".into(), home.display().to_string());
    LaunchPlan {
        instance: InstanceId::parse(id).unwrap(),
        java: java.to_path_buf(),
        jvm_args: jvm.into_iter().map(Arg::Plain).collect(),
        main_class: main,
        game_args: rest.into_iter().map(Arg::plain).collect(),
        cwd: inst.to_path_buf(),
        env,
        fs: FsGrants { read_only: vec![], read_write: vec![inst.to_path_buf()] },
        network: NetworkIntent::default(),
        log_format: LogFormat::PlainText,
    }
}

#[tokio::test]
async fn java_version_inside_appcontainer() {
    let jdks = find_jdks();
    if jdks.is_empty() {
        eprintln!("no JDK found under Program Files; skipping");
        return;
    }
    let mut failures = Vec::new();
    for java in jdks {
        let inst = tempfile::tempdir().unwrap();
        let plan = java_plan("hermes-test-java", &java, inst.path(), &["-version"]);
        let o = run(Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &SpawnOptions::default()).unwrap()).await;
        let first = o.stderr.lines().next().unwrap_or("").to_owned();
        eprintln!("{} -> code {}: {first}", java.display(), o.code);
        if o.code != 0 {
            failures.push(format!("{}: code {} stderr {}", java.display(), o.code, o.stderr));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

const PROBE: &str = r#"
import java.nio.file.*;
public class Probe {
    public static void main(String[] a) throws Exception {
        try { Files.readAllBytes(Paths.get(a[0])); System.out.println("READ_SECRET=LEAK"); }
        catch (Exception e) { System.out.println("READ_SECRET=denied " + e.getClass().getSimpleName()); }
        try { Files.write(Paths.get("written.txt"), "ok".getBytes()); System.out.println("WRITE_INSTANCE=ok"); }
        catch (Exception e) { System.out.println("WRITE_INSTANCE=fail " + e); }
        try { Path t = Files.createTempFile("hermes", ".tmp"); System.out.println("TEMPFILE=ok " + t); }
        catch (Exception e) { System.out.println("TEMPFILE=fail " + e); }
        try { new ProcessBuilder("cmd", "/c", "echo", "x").start().waitFor(); System.out.println("SPAWN=LEAK"); }
        catch (Exception e) { System.out.println("SPAWN=denied " + e.getClass().getSimpleName()); }
        try { new java.net.Socket().connect(new java.net.InetSocketAddress("1.1.1.1", 443), 3000); System.out.println("NET=connected"); }
        catch (Exception e) { System.out.println("NET=fail " + e.getClass().getSimpleName()); }
        System.out.println("USER_HOME=" + System.getProperty("user.home"));
        System.out.println("CANONICAL=" + new java.io.File(".").getCanonicalPath());
        try { System.out.println("REALPATH=ok " + Paths.get(".").toRealPath()); }
        catch (Exception e) { System.out.println("REALPATH=fail " + e); }
    }
}
"#;

/// Runs a Java source-file program (JDK 11+) in the AppContainer that tries
/// forbidden actions, for every JDK 11+ found. Network is Blocked (no
/// capability), so `NET` must fail without depending on the internet.
#[tokio::test]
async fn java_probe_inside_appcontainer() {
    let jdks: Vec<PathBuf> = find_jdks().into_iter().filter(|j| !j.display().to_string().contains("1.8")).collect();
    if jdks.is_empty() {
        eprintln!("no JDK 11+ found; skipping");
        return;
    }
    for java in jdks {
        let inst = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let secret = other.path().join("secret.txt");
        std::fs::write(&secret, "TOP-SECRET").unwrap();
        std::fs::write(inst.path().join("Probe.java"), PROBE).unwrap();
        let secret_s = secret.display().to_string();
        let plan = java_plan("hermes-test-probe", &java, inst.path(), &["Probe.java", &secret_s]);
        let o = run(Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &SpawnOptions::default()).unwrap()).await;
        eprintln!(
            "{} probe -> code {}
{}{}",
            java.display(),
            o.code,
            o.stdout,
            o.stderr
        );
        assert!(o.stdout.contains("READ_SECRET=denied"));
        assert!(o.stdout.contains("WRITE_INSTANCE=ok"));
        if jdk_major(&java) >= 24 {
            // Known F0 failure (README "JDK 24+"): java.security is loaded via
            // toRealPath(), which needs to list every ancestor directory, and an
            // AppContainer cannot list the drive root. If this starts passing, update the README.
            assert!(o.stderr.contains("Error loading java.security file"), "{}", o.stderr);
            continue;
        }
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert!(o.stdout.contains("TEMPFILE=ok"));
        assert!(o.stdout.contains("SPAWN=denied"));
        assert!(o.stdout.contains("NET=fail"));
    }
}

/// Network AllowAll grants `internetClient`. Needs internet, hence ignored.
#[tokio::test]
#[ignore = "requires internet access"]
async fn java_network_allow_all_connects() {
    let Some(java) = find_jdks().into_iter().find(|j| j.display().to_string().contains("jdk-21")) else { return };
    let inst = tempfile::tempdir().unwrap();
    std::fs::write(inst.path().join("Probe.java"), PROBE).unwrap();
    let plan = java_plan("hermes-test-net", &java, inst.path(), &["Probe.java", "C:\nonexistent"]);
    let o = run(Sandbox::spawn(&plan, &balanced(NetworkPolicy::AllowAll), &SpawnOptions::default()).unwrap()).await;
    eprintln!(
        "code {}
{}{}",
        o.code, o.stdout, o.stderr
    );
    assert!(o.stdout.contains("NET=connected"));
}

/// F0 experiment for the JDK 24+ `toRealPath` problem (see README): expose a
/// **copy** of the runtime through a `subst` drive whose root is a folder the
/// container may list (a junction to Program Files does not work: the final
/// path lookup is denied). Ignored: copies ~300 MB and creates a user-visible
/// drive letter for the duration of the test.
#[tokio::test]
#[ignore = "creates a temporary subst drive"]
async fn java25_via_subst_drive_copy() {
    let Some(real_java) = find_jdks().into_iter().find(|j| j.display().to_string().contains("jdk-25")) else { return };
    let real_home = real_java.parent().unwrap().parent().unwrap().to_path_buf();
    let root = tempfile::tempdir().unwrap();
    let copy = root.path().join("jdk");
    let st = std::process::Command::new("robocopy")
        .arg(&real_home)
        .arg(&copy)
        .args(["/E", "/NFL", "/NDL", "/NJH", "/NJS", "/NP"])
        .status()
        .unwrap();
    assert!(st.code().unwrap_or(16) < 8, "robocopy failed");
    let letter = ('P'..='Y').find(|c| !Path::new(&format!("{c}:\\")).exists()).expect("free drive letter");
    let drive = format!("{letter}:");
    let st = std::process::Command::new("subst").arg(&drive).arg(root.path()).status().unwrap();
    assert!(st.success());

    let inst = tempfile::tempdir().unwrap();
    std::fs::write(inst.path().join("Probe.java"), PROBE).unwrap();
    let java = PathBuf::from(format!(r"{drive}\jdk\bin\java.exe"));
    let mut plan = java_plan("hermes-test-subst", &java, inst.path(), &["Probe.java", r"C:\nonexistent"]);
    plan.fs.read_only.push(root.path().to_path_buf());
    let o = run(Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &SpawnOptions::default()).unwrap()).await;

    let _ = std::process::Command::new("subst").arg(&drive).arg("/d").status();
    eprintln!("subst probe -> code {}\n{}{}", o.code, o.stdout, o.stderr);
    assert!(o.stdout.contains("TEMPFILE=ok"), "{}", o.stderr);
}

/// `regsvr32 /s <dll>` inside the sandbox: exit 3 = `LoadLibrary` failed,
/// 4 = loaded but has no `DllRegisterServer` (what a plain DLL gives).
async fn load_dll(id: &str, dir: &Path, dll: &Path, profile: SandboxProfile) -> (i64, bool) {
    let mut plan = cmd_plan(id, dir, &[]);
    plan.java = system32("regsvr32.exe");
    plan.main_class = "/s".into();
    plan.game_args = vec![Arg::Plain(dll.display().to_string())];
    let mut policy = SandboxPolicy::for_profile(profile);
    policy.network = NetworkPolicy::Blocked;
    let p = Sandbox::spawn(&plan, &policy, &cmd_opts()).unwrap();
    let blocked = p.report().low_label_images_blocked;
    (run(p).await.code, blocked)
}

/// Decision 2: `IMAGE_LOAD_NO_LOW_LABEL` is on for Strict and off for Balanced.
/// A DLL "extracted at runtime" by the sandboxed process (so Low-labelled) loads
/// under Balanced and is refused under Strict; a launcher-written (Medium) copy
/// loads under both.
#[tokio::test]
async fn low_label_dll_loads_in_balanced_and_is_refused_in_strict() {
    let dir = tempfile::tempdir().unwrap();
    let id = "hermes-test-lowdll";
    let low = dir.path().join("extracted-native.dll");
    let src = system32("version.dll");
    // The container writes the DLL itself (cmd's built-in `copy`, no child process).
    let plan = cmd_plan(id, dir.path(), &["copy", "/y", &src.display().to_string(), &low.display().to_string()]);
    let o = run(Sandbox::spawn(&plan, &balanced(NetworkPolicy::Blocked), &cmd_opts()).unwrap()).await;
    assert_eq!(o.code, 0, "copy failed: {} {}", o.stdout, o.stderr);
    let icacls = std::process::Command::new(system32("icacls.exe")).arg(&low).output().unwrap();
    let acl = String::from_utf8_lossy(&icacls.stdout);
    assert!(acl.contains("Low Mandatory Level"), "the container's file should be Low-labelled:\n{acl}");
    // Control: a copy written by the launcher (Medium, no explicit label).
    let medium = dir.path().join("launcher-native.dll");
    std::fs::copy(&src, &medium).unwrap();

    let (code, blocked) = load_dll(id, dir.path(), &low, SandboxProfile::Balanced).await;
    assert!(!blocked);
    assert_eq!(code, 4, "Balanced: the Low-labelled DLL must load (regsvr32 exit {code})");
    let (code, blocked) = load_dll(id, dir.path(), &low, SandboxProfile::Strict).await;
    assert!(blocked);
    assert_eq!(code, 3, "Strict: LoadLibrary of the Low-labelled DLL must fail (regsvr32 exit {code})");
    let (code, _) = load_dll(id, dir.path(), &medium, SandboxProfile::Strict).await;
    assert_eq!(code, 4, "Strict: a Medium DLL still loads (regsvr32 exit {code})");
}

// ---------------------------------------------------------------- Microphone

fn mic_policy(profile: SandboxProfile, microphone: hermes_core::Permission) -> SandboxPolicy {
    let mut p = SandboxPolicy::for_profile(profile);
    p.network = NetworkPolicy::Blocked;
    p.microphone = microphone;
    p
}

/// The `microphone` capability SID is in the process token exactly when the policy allows it
/// (read from the token with `TokenCapabilities`; no microphone needed).
#[tokio::test]
async fn microphone_capability_follows_policy() {
    use hermes_core::Permission;
    let mic_sid = hermes_sandbox::capability_sid_string(hermes_sandbox::Capability::Microphone).unwrap();
    assert!(mic_sid.starts_with("S-1-15-3-1024-"), "{mic_sid}");
    for (profile, perm, expected) in [
        (SandboxProfile::Balanced, Permission::Allow, true),
        (SandboxProfile::Strict, Permission::Allow, true),
        (SandboxProfile::Balanced, Permission::Deny, false),
        (SandboxProfile::Balanced, Permission::Ask, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        // Keeps the process alive long enough to inspect its token.
        let plan =
            cmd_plan("hermes-test-mic-token", dir.path(), &["for", "/l", "%i", "in", "(1,1,30000)", "do", "rem"]);
        let p = Sandbox::spawn(&plan, &mic_policy(profile, perm), &cmd_opts()).unwrap();
        assert_eq!(p.report().capabilities.contains(&"microphone".to_owned()), expected, "{profile:?} {perm:?}");
        let token = p.token_capabilities().unwrap();
        eprintln!("{profile:?} {perm:?}: {token:?}");
        assert_eq!(token.contains(&mic_sid), expected, "{profile:?} {perm:?}: {token:?}");
        assert!(!token.contains(&"S-1-15-3-1".to_owned()), "network is blocked: {token:?}");
        p.kill().unwrap();
        let _ = run(p).await;
    }
}

const MIC_PROBE: &str = r#"
import javax.sound.sampled.*;
public class MicProbe {
    public static void main(String[] a) throws Exception {
        AudioFormat fmt = new AudioFormat(48000f, 16, 1, true, false);
        try {
            TargetDataLine line = AudioSystem.getTargetDataLine(fmt);
            line.open(fmt);
            line.start();
            byte[] buf = new byte[9600];
            int total = 0, nonzero = 0, peak = 0; long sum = 0;
            long end = System.currentTimeMillis() + 1500;
            while (System.currentTimeMillis() < end) {
                int n = line.read(buf, 0, buf.length);
                total += n;
                for (int i = 0; i + 1 < n; i += 2) {
                    int v = (short) ((buf[i] & 0xff) | (buf[i + 1] << 8));
                    if (v != 0) nonzero++;
                    peak = Math.max(peak, Math.abs(v));
                    sum = sum * 31 + v;
                }
            }
            line.close();
            System.out.println("MIC=" + (nonzero > 0 ? "ok" : "silent") + " bytes=" + total + " nonzero=" + nonzero + " peak=" + peak + " hash=" + sum + " line=" + line.getLineInfo());
        } catch (Exception e) {
            System.out.println("MIC=fail " + e);
        }
    }
}
"#;

/// Opens the default capture line (`TargetDataLine`, like Simple Voice Chat / Plasmo Voice do)
/// inside the AppContainer with the microphone allowed (Balanced and Strict). Needs a capture
/// device and the Windows microphone privacy switch for desktop apps on, hence ignored by
/// default. The denied run is only printed: Windows does not enforce the capability for
/// unpackaged AppContainers (see `microphone_wasapi.rs`).
#[tokio::test]
#[ignore = "requires a microphone"]
async fn java_microphone_capture_follows_policy() {
    use hermes_core::Permission;
    let Some(java) = find_jdks().into_iter().find(|j| j.display().to_string().contains("jdk-21")) else {
        eprintln!("no JDK 21 found; skipping");
        return;
    };
    for (profile, perm) in [
        (SandboxProfile::Balanced, Permission::Allow),
        (SandboxProfile::Strict, Permission::Allow),
        (SandboxProfile::Balanced, Permission::Deny),
    ] {
        let inst = tempfile::tempdir().unwrap();
        std::fs::write(inst.path().join("MicProbe.java"), MIC_PROBE).unwrap();
        let plan = java_plan("hermes-test-mic", &java, inst.path(), &["MicProbe.java"]);
        let policy = mic_policy(profile, perm);
        let o = run(Sandbox::spawn(&plan, &policy, &SpawnOptions::default()).unwrap()).await;
        eprintln!(
            "{profile:?} {perm:?} -> code {}
{}{}",
            o.code, o.stdout, o.stderr
        );
        if perm == Permission::Allow {
            assert!(o.stdout.contains("MIC=ok") || o.stdout.contains("MIC=silent"), "{profile:?}: {}", o.stdout);
        }
    }
}
