//! Real Windows tests of the virtual drive (`VirtualDrive`): mapping lifetime,
//! reference counting, stale cleanup, listing the drive root from inside the
//! AppContainer and (ignored, heavy) JDK 25 + `Path.toRealPath()` through it.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hermes_core::InstanceId;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
use hermes_sandbox::{AclLedger, GrantAccess, Sandbox, SpawnOptions, VirtualDrive};
use tokio::io::AsyncReadExt;

fn system_root() -> String {
    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())
}

fn env_for(home: &Path) -> BTreeMap<String, String> {
    let root = system_root();
    let mut env = BTreeMap::new();
    env.insert("SystemRoot".into(), root.clone());
    env.insert("windir".into(), root.clone());
    env.insert("PATH".into(), format!(r"{root}\System32"));
    for k in ["TEMP", "TMP", "USERPROFILE", "LOCALAPPDATA", "APPDATA"] {
        env.insert(k.into(), home.display().to_string());
    }
    env
}

fn balanced() -> SandboxPolicy {
    let mut p = SandboxPolicy::for_profile(SandboxProfile::Balanced);
    p.network = NetworkPolicy::Blocked;
    p
}

async fn run(plan: &LaunchPlan, opts: &SpawnOptions) -> (i64, String, String) {
    let mut p = Sandbox::spawn(plan, &balanced(), opts).expect("spawn");
    let mut out = p.take_stdout().unwrap();
    let mut err = p.take_stderr().unwrap();
    let (mut so, mut se) = (Vec::new(), Vec::new());
    let (r1, r2, st) = tokio::join!(out.read_to_end(&mut so), err.read_to_end(&mut se), p.wait());
    r1.unwrap();
    r2.unwrap();
    (st.unwrap().code, String::from_utf8_lossy(&so).into_owned(), String::from_utf8_lossy(&se).into_owned())
}

fn drive_exists(letter: char) -> bool {
    Path::new(&format!("{letter}:\\")).exists()
}

#[test]
fn acquire_is_reference_counted_and_removed_on_last_drop() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("marker.txt"), "hi").unwrap();
    let a = VirtualDrive::acquire(root.path()).unwrap();
    let letter = a.letter().expect("letter on Windows");
    assert!(('D'..='Z').contains(&letter));
    let marker = a.map(&root.path().join("marker.txt"));
    assert_eq!(marker, PathBuf::from(format!(r"{letter}:\marker.txt")));
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "hi");
    // Second acquisition shares the letter.
    let b = VirtualDrive::acquire(root.path()).unwrap();
    assert_eq!(b.letter(), Some(letter));
    assert_eq!(VirtualDrive::current(root.path()).map(|m| m.letter), Some(letter));
    drop(a);
    assert!(drive_exists(letter), "still referenced by b");
    drop(b);
    assert!(!drive_exists(letter), "removed with the last guard");
    assert!(VirtualDrive::current(root.path()).is_none());
}

fn subst(letter: char, target: &Path) {
    let st = std::process::Command::new("subst").arg(format!("{letter}:")).arg(target).status().unwrap();
    assert!(st.success());
}

#[test]
fn stale_mapping_is_adopted_or_cleaned() {
    // Simulate a crashed launcher: a mapping to the root that this process does not track.
    let root = tempfile::tempdir().unwrap();
    let free = ('M'..='W').rev().find(|c| !drive_exists(*c)).expect("free letter");
    subst(free, root.path());
    // acquire() adopts it (same letter) and removes it with the last guard.
    let g = VirtualDrive::acquire(root.path()).unwrap();
    assert_eq!(g.letter(), Some(free));
    drop(g);
    assert!(!drive_exists(free));

    // cleanup_stale() removes untracked mappings, and leaves tracked roots alone.
    subst(free, root.path());
    assert_eq!(VirtualDrive::cleanup_stale(root.path()).unwrap(), vec![free]);
    assert!(!drive_exists(free));
    let g = VirtualDrive::acquire(root.path()).unwrap();
    assert!(VirtualDrive::cleanup_stale(root.path()).unwrap().is_empty());
    assert!(drive_exists(g.letter().unwrap()));
}

const HELPER_ROOT_ENV: &str = "HERMES_VDRIVE_HELPER_ROOT";

/// Not a test: the "other launcher" of `drive_shared_with_another_live_process_is_never_removed`,
/// run in a child process (this test binary re-executed). Maps the root, prints the letter and
/// keeps the guard until stdin closes or the process is killed.
#[test]
#[ignore = "helper process for the cross-process virtual drive test"]
fn helper_other_launcher_holds_the_drive() {
    use std::io::{Read, Write};
    let Some(root) = std::env::var_os(HELPER_ROOT_ENV) else { return };
    let g = VirtualDrive::acquire(Path::new(&root)).unwrap();
    println!("HELPER-LETTER={}", g.letter().unwrap());
    std::io::stdout().flush().unwrap();
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    drop(g);
}

#[test]
fn drive_shared_with_another_live_process_is_never_removed() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let root = tempfile::tempdir().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "helper_other_launcher_holds_the_drive", "--nocapture", "--test-threads=1"])
        .env(HELPER_ROOT_ENV, root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let letter = lines
        .by_ref()
        .map_while(Result::ok)
        .find_map(|l| l.split("HELPER-LETTER=").nth(1).and_then(|s| s.trim().chars().next()))
        .expect("helper letter");
    assert!(drive_exists(letter));

    // Another launcher starting up must not break the live one.
    assert!(VirtualDrive::cleanup_stale(root.path()).unwrap().is_empty(), "owner alive → kept");
    assert!(drive_exists(letter));
    // Sharing it, then dropping our last guard, keeps it too.
    let g = VirtualDrive::acquire(root.path()).unwrap();
    assert_eq!(g.letter(), Some(letter), "adopts the live mapping");
    drop(g);
    assert!(drive_exists(letter), "still used by the other process");

    // The other launcher crashes (killed, no cleanup): its mapping is stale now.
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(drive_exists(letter), "DOS devices outlive their creator");
    assert_eq!(VirtualDrive::cleanup_stale(root.path()).unwrap(), vec![letter], "owner dead → removed");
    assert!(!drive_exists(letter));
}

/// The container can list the drive root and the folders leading to its grants
/// (ListOnly, non-inherited) but not read sibling content; the ledger records
/// host paths.
#[tokio::test]
async fn appcontainer_lists_drive_root_but_not_siblings() {
    let root = tempfile::tempdir().unwrap();
    let inst = root.path().join("instances").join("vd-list-1");
    let game = inst.join(".minecraft");
    let home = inst.join("home");
    let secret_dir = root.path().join("instances").join("other-instance");
    for d in [&game, &home, &secret_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(secret_dir.join("secret.txt"), "TOP").unwrap();
    let ledger = root.path().join("ledger.json");

    let g = VirtualDrive::acquire(root.path()).unwrap();
    let l = g.letter().unwrap();
    let plan = LaunchPlan {
        instance: InstanceId::parse("hermes-test-vdrive").unwrap(),
        java: PathBuf::from(system_root()).join("System32").join("cmd.exe"),
        jvm_args: vec![],
        main_class: "/c".into(),
        game_args: [format!(
            r"dir /b {l}:\ & dir /b {l}:\instances & type {l}:\instances\other-instance\secret.txt & echo done"
        )]
        .into_iter()
        .map(Arg::Plain)
        .collect(),
        cwd: g.map(&game),
        env: env_for(&g.map(&home)),
        fs: FsGrants { read_only: vec![], read_write: vec![g.map(&game), g.map(&home)] },
        network: NetworkIntent::default(),
        log_format: LogFormat::PlainText,
    };
    let opts = SpawnOptions {
        grant_java_home: false,
        acl_ledger: Some(ledger.clone()),
        virtual_drive: g.mapping().cloned(),
        ..SpawnOptions::default()
    };
    let (code, out, err) = run(&plan, &opts).await;
    eprintln!("code {code}\n{out}\n{err}");
    assert!(out.contains("instances"), "root listing: {out}");
    assert!(out.contains("vd-list-1") && out.contains("other-instance"), "instances listing: {out}");
    assert!(!out.contains("TOP"), "sibling content must stay unreadable");
    assert!(out.contains("done"));
    let ledger_data = AclLedger::load(&ledger).unwrap();
    let drive_prefix = format!("{l}:");
    let host_root = strip(root.path().canonicalize().unwrap());
    assert!(
        ledger_data.grants.iter().all(|g| !g.path.to_string_lossy().starts_with(&drive_prefix)),
        "ledger keeps host paths"
    );
    assert!(ledger_data.grants.iter().any(|g| g.access == GrantAccess::ListOnly && g.path == host_root));
    assert!(ledger_data.grants.iter().all(|g| g.path.starts_with(&host_root)));
    hermes_sandbox::revoke_ledger(&ledger).unwrap();
}

/// `GetVolumeInformationW` on the drive root works inside the AppContainer (it needs to query
/// the DOS device link, which spawning allows). Without it, JDK 21.0.2+'s
/// `File.createTempFile` fails there with `ERROR_DIR_NOT_ROOT` (JNA/SDL native extraction).
#[tokio::test]
async fn appcontainer_gets_volume_information_of_the_drive() {
    let root = tempfile::tempdir().unwrap();
    let inst = root.path().join("instances").join("vd-vol-1");
    let game = inst.join(".minecraft");
    let home = inst.join("home");
    for d in [&game, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    let g = VirtualDrive::acquire(root.path()).unwrap();
    let l = g.letter().unwrap();
    let plan = LaunchPlan {
        instance: InstanceId::parse("hermes-test-vdrive-vol").unwrap(),
        java: PathBuf::from(system_root()).join("System32").join("cmd.exe"),
        jvm_args: vec![],
        main_class: "/c".into(),
        // `vol` prints the label/serial from GetVolumeInformationW, or an error.
        game_args: vec![Arg::Plain(format!(r"vol {l}: && echo VOL-OK"))],
        cwd: g.map(&game),
        env: env_for(&g.map(&home)),
        fs: FsGrants { read_only: vec![], read_write: vec![g.map(&game), g.map(&home)] },
        network: NetworkIntent::default(),
        log_format: LogFormat::PlainText,
    };
    let opts = SpawnOptions { grant_java_home: false, virtual_drive: g.mapping().cloned(), ..SpawnOptions::default() };
    let (code, out, err) = run(&plan, &opts).await;
    eprintln!("code {code}\n{out}\n{err}");
    assert!(out.contains("VOL-OK"), "vol {l}: failed inside the AppContainer: {out}{err}");
}

fn strip(p: PathBuf) -> PathBuf {
    PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\"))
}

const PROBE: &str = r#"
import java.nio.file.*;
public class Probe {
    public static void main(String[] a) throws Exception {
        System.out.println("JAVA=" + System.getProperty("java.version"));
        try { System.out.println("REALPATH=ok " + Paths.get(".").toRealPath()); }
        catch (Exception e) { System.out.println("REALPATH=fail " + e); }
        try { System.out.println("REALPATH_INSTANCE=ok " + Paths.get("..").toRealPath()); }
        catch (Exception e) { System.out.println("REALPATH_INSTANCE=fail " + e); }
        try { Path t = Files.createTempFile("hermes", ".tmp"); System.out.println("TEMPFILE=ok " + t); }
        catch (Exception e) { System.out.println("TEMPFILE=fail " + e); }
        try { new java.security.SecureRandom().nextInt(); System.out.println("SECURERANDOM=ok"); }
        catch (Throwable e) { System.out.println("SECURERANDOM=fail " + e); }
        Path f = Paths.get("w.tmp"); Files.write(f, new byte[]{1});
        System.out.println("ISWRITABLE_DIR=" + Files.isWritable(Paths.get(".")) + " ISWRITABLE_FILE=" + Files.isWritable(f));
        System.out.println("ISEXEC_DIR=" + Files.isExecutable(Paths.get(".")) + " ISEXEC_JAVA=" + Files.isExecutable(Paths.get(System.getProperty("java.home"), "bin", "java.exe")));
        try { Paths.get(".").getFileSystem().provider().checkAccess(f, AccessMode.WRITE); System.out.println("CHECKACCESS=ok"); }
        catch (Exception e) { System.out.println("CHECKACCESS=fail " + e); }
        try (java.nio.file.FileSystem z = FileSystems.newFileSystem(java.net.URI.create("jar:" + Paths.get("z.jar").toAbsolutePath().toUri()), java.util.Map.of("create", "true"))) {
            System.out.println("ZIPFS_READONLY=" + z.isReadOnly());
        } catch (Exception e) { System.out.println("ZIPFS=fail " + e); }
    }
}
"#;

fn find_jdk(major: &str) -> Option<PathBuf> {
    for base in [r"C:\Program Files\Java", r"C:\Program Files\Eclipse Adoptium", r"C:\Program Files\Microsoft"] {
        for e in std::fs::read_dir(base).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.contains(&format!("jdk-{major}")) && e.path().join("bin").join("java.exe").is_file() {
                return Some(e.path());
            }
        }
    }
    None
}

/// Architecture decision A, validated for real: a JDK 25 that lives inside the
/// data root, run inside the AppContainer through the virtual drive:
/// `java -version` works and `toRealPath()` on the instance folders succeeds.
/// Ignored: copies a JDK (~300 MB) into a temporary data root.
#[tokio::test]
#[ignore = "copies a JDK into a temporary data root"]
async fn jdk25_to_real_path_via_virtual_drive() {
    let Some(real_home) = find_jdk("25") else {
        eprintln!("no JDK 25 under Program Files; skipping");
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let jdk = root.path().join("java").join("jdk-25");
    let st = std::process::Command::new("robocopy")
        .arg(&real_home)
        .arg(&jdk)
        .args(["/E", "/NFL", "/NDL", "/NJH", "/NJS", "/NP"])
        .status()
        .unwrap();
    assert!(st.code().unwrap_or(16) < 8, "robocopy failed");
    let inst = root.path().join("instances").join("vd-jdk25-1");
    let game = inst.join(".minecraft");
    let home = inst.join("home");
    let tmp = inst.join("tmp");
    for d in [&game, &home, &tmp] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(game.join("Probe.java"), PROBE).unwrap();

    let g = VirtualDrive::acquire(root.path()).unwrap();
    let java = g.map(&jdk.join("bin").join("java.exe"));
    let base = |main: &str, rest: Vec<String>| LaunchPlan {
        instance: InstanceId::parse("hermes-test-vdrive-jdk").unwrap(),
        java: java.clone(),
        jvm_args: [
            format!("-Djava.io.tmpdir={}", g.map(&tmp).display()),
            format!("-Duser.home={}", g.map(&home).display()),
        ]
        .into_iter()
        .map(Arg::Plain)
        .collect(),
        main_class: main.into(),
        game_args: rest.into_iter().map(Arg::Plain).collect(),
        cwd: g.map(&game),
        env: env_for(&g.map(&home)),
        fs: FsGrants { read_only: vec![], read_write: vec![g.map(&game), g.map(&home), g.map(&tmp)] },
        network: NetworkIntent::default(),
        log_format: LogFormat::PlainText,
    };
    let opts = SpawnOptions { virtual_drive: g.mapping().cloned(), ..SpawnOptions::default() };

    let (code, out, err) = run(&base("-version", vec![]), &opts).await;
    eprintln!("java -version -> {code}\n{out}{err}");
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("25"), "{err}");

    let (code, out, err) = run(&base("Probe.java", vec![]), &opts).await;
    eprintln!("probe -> {code}\n{out}{err}");
    assert_eq!(code, 0, "{err}");
    let l = g.letter().unwrap();
    assert!(out.contains(&format!(r"REALPATH=ok {l}:\instances\vd-jdk25-1\.minecraft")), "{out}");
    assert!(out.contains(&format!(r"REALPATH_INSTANCE=ok {l}:\instances\vd-jdk25-1")), "{out}");
    assert!(out.contains("TEMPFILE=ok"), "{out}");
    assert!(out.contains("SECURERANDOM=ok"), "{out}");
    // Known JDK limitation (README): `Files.isWritable()` evaluates the DACL with AccessCheck on a
    // security descriptor fetched without the integrity label, so the default Medium label denies
    // the Low-IL AppContainer token, although real writes succeed. `ZipFileSystem` therefore opens
    // read-only (breaks Fabric's game-jar remapping). If this starts passing, update the README.
    assert!(out.contains("ISWRITABLE_DIR=false ISWRITABLE_FILE=false"), "{out}");
    assert!(out.contains("ISEXEC_DIR=true"), "{out}");
    assert!(out.contains("ZIPFS_READONLY=true"), "{out}");
}

/// Paths spelled differently from the canonical root (here through a directory junction; on CI
/// the temp dir is an 8.3 short path such as `C:\Users\RUNNER~1\...`) still map onto the drive.
#[test]
fn paths_through_another_spelling_of_the_root_are_mapped() {
    let base = tempfile::tempdir().unwrap();
    let real = base.path().join("real");
    std::fs::create_dir_all(real.join("sub")).unwrap();
    std::fs::write(real.join("sub").join("marker.txt"), "hi").unwrap();
    let junction = base.path().join("alias");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&real)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "mklink /J failed");

    let drive = VirtualDrive::acquire(&real).unwrap();
    let letter = drive.letter().expect("letter on Windows");
    let via_alias = drive.map(&junction.join("sub").join("marker.txt"));
    assert_eq!(via_alias, PathBuf::from(format!(r"{letter}:\sub\marker.txt")));
    // A path that does not exist yet maps through its existing ancestor.
    let new_file = drive.map(&junction.join("sub").join("new").join("file.txt"));
    assert_eq!(new_file, PathBuf::from(format!(r"{letter}:\sub\new\file.txt")));
    assert!(drive.contains(&junction.join("sub")));
    drop(drive);
    std::fs::remove_dir(&junction).unwrap();
}

/// A stale mapping whose target spells the root differently (a junction here; 8.3 short names
/// on CI) is still recognized as the same root: adopted by `acquire`, removed by `cleanup_stale`.
#[test]
fn stale_mapping_with_another_spelling_is_adopted() {
    let base = tempfile::tempdir().unwrap();
    let real = base.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    let alias = base.path().join("alias");
    let st = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&alias)
        .arg(&real)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(st.success(), "mklink /J failed");
    // Not M..=W: `stale_mapping_is_adopted_or_cleaned` runs in parallel and picks from there.
    let free = ('H'..='L').rev().find(|c| !drive_exists(*c)).expect("free letter");
    subst(free, &alias);
    let g = VirtualDrive::acquire(&real).unwrap();
    assert_eq!(g.letter(), Some(free));
    drop(g);
    assert!(!drive_exists(free));
    subst(free, &alias);
    assert_eq!(VirtualDrive::cleanup_stale(&real).unwrap(), vec![free]);
    assert!(!drive_exists(free));
    std::fs::remove_dir(&alias).unwrap();
}
