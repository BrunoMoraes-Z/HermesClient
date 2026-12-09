//! The writability shim (`hermes_launch::shim`) inside the real AppContainer, for every
//! Hermes-managed runtime in the e2e data root (Java 8/17/21/25 when installed). Gated:
//! `#[ignore]` **and** `HERMES_E2E=1`; needs a JDK (`javac`) to compile the probe
//! (`HERMES_JAVAC`, else the newest under `C:\Program Files\Java`).
//!
//! ```text
//! $env:HERMES_E2E="1"; cargo test -p hermes-launch --test nio_shim -- --ignored --nocapture
//! ```
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hermes_core::InstanceId;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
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
    // `jdk-<major>` folders (JDK 9+, which understand `--release 8`), newest first.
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

/// `java.exe` of every managed runtime (`<data>/java/<name>/bin/java.exe`).
fn managed_runtimes(dirs: &DataDirs) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dirs.java())
        .map(|rd| rd.flatten().map(|e| e.path().join("bin").join("java.exe")).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn parse(out: &str) -> BTreeMap<String, String> {
    out.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect()
}

#[tokio::test]
#[ignore = "needs HERMES_E2E=1, a JDK (javac) and managed runtimes in the e2e data root"]
async fn shim_fixes_is_writable_in_the_appcontainer() {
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

    // Probe compiled for Java 8 into a read-only folder of the data root.
    let work = dirs.root.join("instances").join("hermes-shim-probe");
    let _ = std::fs::remove_dir_all(&work);
    let (classes, ro, home) = (work.join("classes"), work.join("ro"), work.join("home"));
    for d in [&classes, &ro, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ShimProbe.java");
    let st = std::process::Command::new(&javac)
        .args(["--release", "8", "-nowarn", "-d"])
        .arg(&classes)
        .arg(&source)
        .status()
        .unwrap();
    assert!(st.success(), "javac failed");
    std::fs::write(ro.join("readonly.txt"), "r").unwrap();
    // A reparse point inside the data root (a junction; OneDrive/Dropbox placeholders and
    // other cloud files are reparse points too): the JDK's `toRealPath` then returns
    // `GetFinalPathNameByHandle`, i.e. the *host* path, and resolving that one again
    // needs list rights on the user profile (Fabric `LibClassifier` regression).
    let target = ro.join("target");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("linked.txt"), "l").unwrap();
    let junction = ro.join("junction");
    let st = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&target)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(st.success(), "mklink /J failed");
    let jar = hermes_launch::shim::ensure_shim_jar(&dirs).unwrap();

    let drive = VirtualDrive::acquire(&dirs.root).unwrap();
    let m = |p: &Path| drive.map(p);
    let mut policy = SandboxPolicy::for_profile(SandboxProfile::Balanced);
    policy.network = NetworkPolicy::Blocked;
    let mut failures = Vec::new();
    for java in &runtimes {
        for with_shim in [false, true] {
            let rw = work.join(format!(
                "rw-{}-{with_shim}",
                java.parent().unwrap().parent().unwrap().file_name().unwrap().to_string_lossy()
            ));
            let _ = std::fs::remove_dir_all(&rw);
            std::fs::create_dir_all(&rw).unwrap();
            let mut jvm = vec![Arg::Plain(format!("-Djava.io.tmpdir={}", m(&rw).display()))];
            if with_shim {
                jvm.extend(
                    hermes_launch::shim::shim_jvm_args(
                        &m(&jar),
                        &drive.mapping().into_iter().cloned().collect::<Vec<_>>(),
                    )
                    .into_iter()
                    .map(Arg::Plain),
                );
                jvm.push(Arg::plain("-Dhermesclient.nio.debug=true"));
            }
            jvm.extend([Arg::plain("-cp"), Arg::Plain(m(&classes).display().to_string())]);
            let mut env = hermes_launch::plan::base_env(&m(&home).display().to_string(), &m(&rw).display().to_string());
            env.insert("LOCALAPPDATA".into(), m(&home).display().to_string());
            let plan = LaunchPlan {
                instance: InstanceId::parse("hermes-test-nio-shim").unwrap(),
                java: m(java),
                jvm_args: jvm,
                main_class: "ShimProbe".into(),
                game_args: vec![
                    Arg::Plain(m(&rw).display().to_string()),
                    Arg::Plain(m(&ro.join("readonly.txt")).display().to_string()),
                    // `toRealPath` on a read-only file and on a jar under `libraries/`.
                    Arg::Plain(m(&ro.join("readonly.txt")).display().to_string()),
                    Arg::Plain(m(&jar).display().to_string()),
                    Arg::Plain(m(&junction.join("linked.txt")).display().to_string()),
                    // A *host* path (what the application class loader hands Fabric when a
                    // class path entry crosses a reparse point and Windows resolves it).
                    Arg::Plain(jar.display().to_string()),
                ],
                cwd: m(&rw),
                env,
                fs: FsGrants {
                    read_only: vec![m(&classes), m(&ro), m(&dirs.libraries()), m(&home)],
                    read_write: vec![m(&rw)],
                },
                network: NetworkIntent::default(),
                log_format: LogFormat::PlainText,
            };
            let opts = SpawnOptions { virtual_drive: drive.mapping().cloned(), ..SpawnOptions::default() };
            let mut p = Sandbox::spawn(&plan, &policy, &opts).unwrap();
            let (mut so, mut se) = (Vec::new(), Vec::new());
            let (mut out, mut err) = (p.take_stdout().unwrap(), p.take_stderr().unwrap());
            let (_, _, status) = tokio::join!(out.read_to_end(&mut so), err.read_to_end(&mut se), p.wait());
            let (stdout, stderr) =
                (String::from_utf8_lossy(&so).into_owned(), String::from_utf8_lossy(&se).into_owned());
            let kv = parse(&stdout);
            let get = |k: &str| kv.get(k).map(String::as_str).unwrap_or("?");
            eprintln!(
                "[shim={with_shim}] java {} exit {:?}: provider {} isReadable dir/ro {}/{} isWritable dir/file/ro {}/{}/{} canWrite dir/file/ro {}/{}/{} zipfs.readOnly {} zipfs.written {} toRealPath {} temp {} walk {} watch {} leftovers-clean {}",
                get("java"),
                status.as_ref().map(|s| s.code),
                get("provider"),
                get("isReadable.dir"),
                get("isReadable.readOnly"),
                get("isWritable.dir"),
                get("isWritable.file"),
                get("isWritable.readOnly"),
                get("canWrite.dir"),
                get("canWrite.file"),
                get("canWrite.readOnly"),
                get("zipfs.readOnly"),
                get("zipfs.written"),
                get("toRealPath"),
                get("tempFile"),
                get("walk"),
                get("watch"),
                get("probeLeftovers"),
            );
            eprintln!(
                "    toRealPath file: {} / jar: {} / through a junction: {} (again: {}) / host path: {}",
                get("toRealPath.2"),
                get("toRealPath.3"),
                get("toRealPath.4"),
                get("toRealPathTwice.4"),
                get("toRealPath.5")
            );
            eprintln!("    java.io temp file: {} / file store: {}", get("ioTempFile"), get("fileStore"));
            if !stderr.trim().is_empty() {
                eprintln!("{}", stderr.trim_end());
            }
            let expect: &[(&str, &str)] = if with_shim {
                &[
                    ("provider", hermes_launch::shim::SHIM_PROVIDER_CLASS),
                    ("isWritable.dir", "true"),
                    ("isWritable.file", "true"),
                    ("isWritable.readOnly", "false"),
                    ("isReadable.readOnly", "true"),
                    ("isReadable.dir", "true"),
                    ("zipfs.readOnly", "false"),
                    ("zipfs.written", "true"),
                    ("probeLeftovers", "true"),
                    ("watch", "true"),
                    // The launcher lets the container query the drive link (hermes-sandbox
                    // `allow_query`) and the shim answers `getFileStore` on the drive.
                    ("ioTempFile", "true"),
                    ("fileStore", "true"),
                    ("done", "true"),
                ]
            } else {
                // The JDK limitation the shim exists for.
                &[("isWritable.dir", "false"), ("zipfs.readOnly", "true")]
            };
            if with_shim {
                for k in [
                    "toRealPath.2",
                    "toRealPath.3",
                    "toRealPath.4",
                    "toRealPath.5",
                    "toRealPathTwice.2",
                    "toRealPathTwice.3",
                    "toRealPathTwice.4",
                    "toRealPathTwice.5",
                ] {
                    if !get(k).starts_with(&format!("{}:\\", drive.letter().unwrap_or('?'))) {
                        failures.push(format!("{} shim=true: {k}={}", get("java"), get(k)));
                    }
                }
            }
            for (k, v) in expect {
                if get(k) != *v {
                    failures.push(format!("{} shim={with_shim}: {k}={} (expected {v})", get("java"), get(k)));
                }
            }
        }
    }
    drop(drive);
    assert!(failures.is_empty(), "{failures:#?}");
}
