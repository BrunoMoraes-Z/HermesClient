//! Real Windows test of a **second** virtual drive for a system JDK home
//! (e.g. `C:\Program Files\Java\jdk-25` → `Y:\`), next to the data-root drive.
//!
//! JDK 24+ loads `conf\security\java.security` through `toRealPath()`, which
//! lists every ancestor folder; an AppContainer cannot list `C:\`. With the JDK
//! home as a drive root only the JDK folder itself must be listable, which
//! `ALL APPLICATION PACKAGES` already allows under `Program Files`.
//!
//! Ignored by default; run with
//! `$env:HERMES_E2E="1"; cargo test -p hermes-sandbox --test java_home_drive -- --ignored --nocapture`.
//! Optional `HERMES_JDK_HOMES="C:\a;C:\b"` adds JDK homes to the ones found
//! under `Program Files`.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hermes_core::InstanceId;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
use hermes_sandbox::{AclLedger, Sandbox, SpawnOptions, VirtualDrive};
use tokio::io::AsyncReadExt;

fn system_root() -> String {
    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())
}

fn env_for(home: &Path, tmp: &Path) -> BTreeMap<String, String> {
    let root = system_root();
    let mut env = BTreeMap::new();
    env.insert("SystemRoot".into(), root.clone());
    env.insert("windir".into(), root.clone());
    env.insert("PATH".into(), format!(r"{root}\System32"));
    for k in ["USERPROFILE", "LOCALAPPDATA", "APPDATA"] {
        env.insert(k.into(), home.display().to_string());
    }
    for k in ["TEMP", "TMP"] {
        env.insert(k.into(), tmp.display().to_string());
    }
    env
}

const PROBE: &str = r#"
import java.nio.file.*;
public class Probe {
    public static void main(String[] a) throws Exception {
        System.out.println("JAVA=" + System.getProperty("java.version") + " HOME=" + System.getProperty("java.home"));
        try { System.out.println("SECURITY=ok " + java.security.Security.getProperty("securerandom.source")); }
        catch (Throwable e) { System.out.println("SECURITY=fail " + e); }
        try { new java.security.SecureRandom().nextInt(); System.out.println("SECURERANDOM=ok"); }
        catch (Throwable e) { System.out.println("SECURERANDOM=fail " + e); }
        try { javax.net.ssl.SSLSocketFactory f = javax.net.ssl.SSLContext.getDefault().getSocketFactory(); System.out.println("TLS=ok " + f.getDefaultCipherSuites().length); }
        catch (Throwable e) { System.out.println("TLS=fail " + e); }
        try { System.out.println("REALPATH_GAME=ok " + Paths.get(".").toRealPath()); }
        catch (Exception e) { System.out.println("REALPATH_GAME=fail " + e); }
        try { System.out.println("REALPATH_INSTANCE=ok " + Paths.get("..").toRealPath()); }
        catch (Exception e) { System.out.println("REALPATH_INSTANCE=fail " + e); }
        try { System.out.println("REALPATH_JAVA=ok " + Paths.get(System.getProperty("java.home"), "conf", "security", "java.security").toRealPath()); }
        catch (Exception e) { System.out.println("REALPATH_JAVA=fail " + e); }
        try { Path t = Files.createTempFile("hermes", ".tmp"); System.out.println("TEMPFILE=ok " + t); }
        catch (Exception e) { System.out.println("TEMPFILE=fail " + e); }
    }
}
"#;

fn release_major(home: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(home.join("release")).ok()?;
    let line = text.lines().find(|l| l.starts_with("JAVA_VERSION="))?;
    let v = line.trim_start_matches("JAVA_VERSION=").trim_matches('"');
    let v = v.strip_prefix("1.").unwrap_or(v);
    v.split(['.', '_', '+', '-']).next()?.parse().ok()
}

/// JDK homes ≥ 24 (with `bin\javac.exe`, needed for the probe's source launcher).
fn system_jdks() -> Vec<(PathBuf, u32)> {
    let mut homes: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramW6432"] {
        let Ok(pf) = std::env::var(var) else { continue };
        for vendor in std::fs::read_dir(&pf).into_iter().flatten().flatten() {
            let name = vendor.file_name().to_string_lossy().to_lowercase();
            if !["java", "eclipse adoptium", "microsoft", "zulu", "bellsoft", "amazon corretto", "semeru", "graalvm"]
                .iter()
                .any(|v| name.contains(v))
            {
                continue;
            }
            homes.extend(std::fs::read_dir(vendor.path()).into_iter().flatten().flatten().map(|e| e.path()));
        }
    }
    if let Ok(extra) = std::env::var("HERMES_JDK_HOMES") {
        homes.extend(extra.split(';').filter(|s| !s.is_empty()).map(PathBuf::from));
    }
    let mut out: Vec<(PathBuf, u32)> = homes
        .into_iter()
        .filter(|h| h.join("bin").join("javac.exe").is_file())
        .filter_map(|h| release_major(&h).map(|m| (h, m)))
        .filter(|(_, m)| *m >= 24)
        .collect();
    out.sort();
    out.dedup_by(|a, b| a.0.as_os_str().eq_ignore_ascii_case(b.0.as_os_str()));
    out
}

async fn run(plan: &LaunchPlan, opts: &SpawnOptions) -> (i64, String, String) {
    let mut policy = SandboxPolicy::for_profile(SandboxProfile::Balanced);
    policy.network = NetworkPolicy::Blocked;
    let mut p = Sandbox::spawn(plan, &policy, opts).expect("spawn");
    let mut out = p.take_stdout().unwrap();
    let mut err = p.take_stderr().unwrap();
    let (mut so, mut se) = (Vec::new(), Vec::new());
    let (r1, r2, st) = tokio::join!(out.read_to_end(&mut so), err.read_to_end(&mut se), p.wait());
    r1.unwrap();
    r2.unwrap();
    (st.unwrap().code, String::from_utf8_lossy(&so).into_owned(), String::from_utf8_lossy(&se).into_owned())
}

#[tokio::test]
#[ignore = "runs system JDKs >= 24 in the AppContainer (HERMES_E2E=1)"]
async fn system_jdk_runs_from_its_own_drive() {
    if std::env::var("HERMES_E2E").as_deref() != Ok("1") {
        eprintln!("HERMES_E2E != 1; skipping");
        return;
    }
    let jdks = system_jdks();
    if jdks.is_empty() {
        eprintln!("no system JDK >= 24 found; skipping");
        return;
    }
    for (jdk, major) in jdks {
        eprintln!("=== {} (Java {major})", jdk.display());
        let root = tempfile::tempdir().unwrap();
        let inst = root.path().join("instances").join("jd-1");
        let game = inst.join(".minecraft");
        let home = inst.join("home");
        let tmp = inst.join("tmp");
        for d in [&game, &home, &tmp] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(game.join("Probe.java"), PROBE).unwrap();
        let ledger = root.path().join("ledger.json");

        let data = VirtualDrive::acquire(root.path()).unwrap();
        let java_drive = VirtualDrive::acquire(&jdk).unwrap();
        let (dl, jl) = (data.letter().unwrap(), java_drive.letter().unwrap());
        assert_ne!(dl, jl, "independent roots get distinct letters");
        let java = java_drive.map(&jdk.join("bin").join("java.exe"));
        assert_eq!(java, PathBuf::from(format!(r"{jl}:\bin\java.exe")));
        let plan = |main: &str| LaunchPlan {
            instance: InstanceId::parse("hermes-test-java-drive").unwrap(),
            java: java.clone(),
            jvm_args: [
                format!("-Djava.io.tmpdir={}", data.map(&tmp).display()),
                format!("-Duser.home={}", data.map(&home).display()),
            ]
            .into_iter()
            .map(Arg::Plain)
            .collect(),
            main_class: main.into(),
            game_args: vec![],
            cwd: data.map(&game),
            env: env_for(&data.map(&home), &data.map(&tmp)),
            fs: FsGrants { read_only: vec![], read_write: vec![data.map(&game), data.map(&home), data.map(&tmp)] },
            network: NetworkIntent::default(),
            log_format: LogFormat::PlainText,
        };
        let opts = SpawnOptions {
            acl_ledger: Some(ledger.clone()),
            virtual_drive: data.mapping().cloned(),
            extra_drives: java_drive.mapping().cloned().into_iter().collect(),
            ..SpawnOptions::default()
        };

        let (code, out, err) = run(&plan("-version"), &opts).await;
        eprintln!("java -version -> {code}\n{out}{err}");
        assert_eq!(code, 0, "{err}");

        let (code, out, err) = run(&plan("Probe.java"), &opts).await;
        eprintln!("probe -> {code}\n{out}{err}");
        assert_eq!(code, 0, "{err}");
        // The launcher derives `java.home` by stripping `\bin\java.exe`, so a JDK at a drive root
        // reports the bare `Y:` (drive-relative, resolved against `Y:\` since the process never
        // changes its current directory on that drive).
        assert!(out.contains(&format!("HOME={jl}:\r\n")) || out.contains(&format!("HOME={jl}:\n")), "{out}");
        for key in ["SECURITY=ok", "SECURERANDOM=ok", "TLS=ok", "TEMPFILE=ok", "REALPATH_JAVA=ok"] {
            assert!(out.contains(key), "{key}: {out}");
        }
        assert!(out.contains(&format!(r"REALPATH_GAME=ok {dl}:\instances\jd-1\.minecraft")), "{out}");
        assert!(out.contains(&format!(r"REALPATH_INSTANCE=ok {dl}:\instances\jd-1")), "{out}");

        // Cheap preflight used by hermes-launch: `-XshowSettings:security:properties` loads
        // `java.security`. Through the drive it succeeds...
        let mut pre = plan("-version");
        pre.jvm_args.push(Arg::plain("-XshowSettings:security:properties"));
        let (code, out, err) = run(&pre, &opts).await;
        eprintln!("preflight via drive -> {code}\n{}", err.lines().take(3).collect::<Vec<_>>().join("\n"));
        assert_eq!(code, 0, "{out}{err}");
        // ...and from the host path (control) it fails like the game would.
        pre.java = jdk.join("bin").join("java.exe");
        let host_opts = SpawnOptions { extra_drives: vec![], ..opts.clone() };
        let (code, out, err) = run(&pre, &host_opts).await;
        eprintln!("preflight via host path -> {code}\n{out}{}", err.lines().take(6).collect::<Vec<_>>().join("\n"));
        assert_ne!(code, 0, "JDK {major} from the host path is expected to fail in the AppContainer");

        // No grant was written under Program Files (ALL APPLICATION PACKAGES already reads it);
        // every recorded grant is a host path inside the data root.
        let host_root =
            PathBuf::from(root.path().canonicalize().unwrap().to_string_lossy().trim_start_matches(r"\\?\"));
        let grants = AclLedger::load(&ledger).unwrap().grants;
        assert!(grants.iter().all(|g| g.path.starts_with(&host_root)), "{grants:?}");
        hermes_sandbox::revoke_ledger(&ledger).unwrap();
        drop(java_drive);
        assert!(!Path::new(&format!("{jl}:\\")).exists(), "JDK drive removed with its guard");
    }
}
