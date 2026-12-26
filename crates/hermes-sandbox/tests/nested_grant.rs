//! Real Windows test of a read-write grant nested in a read-only one, as used for the game's
//! skin cache (`assets\skins` inside `assets`), through the virtual drive.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use hermes_core::InstanceId;
use hermes_core::launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
use hermes_sandbox::{AclLedger, GrantAccess, Sandbox, SpawnOptions, VirtualDrive};
use tokio::io::AsyncReadExt;

#[tokio::test]
async fn writable_folder_inside_a_read_only_one() {
    let root = tempfile::tempdir().unwrap();
    let game = root.path().join("instances").join("nested-1").join(".minecraft");
    let assets = root.path().join("assets");
    let skins = assets.join("skins");
    let objects = assets.join("objects");
    for d in [&game, &skins, &objects] {
        std::fs::create_dir_all(d).unwrap();
    }
    let ledger = root.path().join("ledger.json");
    let drive = VirtualDrive::acquire(root.path()).unwrap();
    let l = drive.letter().unwrap();

    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let env: BTreeMap<String, String> = [
        ("SystemRoot", system_root.clone()),
        ("PATH", format!(r"{system_root}\System32")),
        ("LOCALAPPDATA", drive.map(&game).display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    let script = format!(
        r"mkdir {l}:\assets\skins\ab && echo x> {l}:\assets\skins\ab\file && echo SKIN-OK & echo x> {l}:\assets\objects\file && echo OBJECTS-WRITTEN & echo x> {l}:\assets\file && echo ASSETS-WRITTEN & echo done"
    );
    let plan = LaunchPlan {
        instance: InstanceId::parse("hermes-test-nested-grant").unwrap(),
        java: PathBuf::from(&system_root).join("System32").join("cmd.exe"),
        jvm_args: vec![],
        main_class: "/c".into(),
        game_args: vec![Arg::Plain(script)],
        cwd: drive.map(&game),
        env,
        fs: FsGrants { read_only: vec![drive.map(&assets)], read_write: vec![drive.map(&game), drive.map(&skins)] },
        network: NetworkIntent::default(),
        log_format: LogFormat::PlainText,
    };
    let opts = SpawnOptions {
        grant_java_home: false,
        acl_ledger: Some(ledger.clone()),
        virtual_drive: drive.mapping().cloned(),
        ..SpawnOptions::default()
    };
    let mut policy = SandboxPolicy::for_profile(SandboxProfile::Balanced);
    policy.network = NetworkPolicy::Blocked;

    let mut p = Sandbox::spawn(&plan, &policy, &opts).expect("spawn");
    let mut out = p.take_stdout().unwrap();
    let mut err = p.take_stderr().unwrap();
    let (mut so, mut se) = (Vec::new(), Vec::new());
    let (r1, r2, status) = tokio::join!(out.read_to_end(&mut so), err.read_to_end(&mut se), p.wait());
    r1.unwrap();
    r2.unwrap();
    status.unwrap();
    let out = String::from_utf8_lossy(&so);
    let err = String::from_utf8_lossy(&se);

    let recorded = AclLedger::load(&ledger).unwrap();
    // The entries of `skins` naming the container, explicit (not inherited from `assets`) and
    // allowing modification.
    let explicit_modify = |sid: &str| {
        let acl = std::process::Command::new("icacls").arg(&skins).output().unwrap();
        String::from_utf8_lossy(&acl.stdout).lines().any(|l| l.contains(sid) && !l.contains("(I)") && l.contains("(M"))
    };
    let sid = recorded.grants[0].sid.clone();
    let granted = explicit_modify(&sid);
    hermes_sandbox::revoke_ledger(&ledger).unwrap();
    let left = explicit_modify(&sid);

    assert!(out.contains("done"), "{out}{err}");
    assert!(out.contains("SKIN-OK"), "the skin cache is writable: {out}{err}");
    assert!(skins.join("ab").join("file").is_file());
    assert!(!out.contains("OBJECTS-WRITTEN") && !objects.join("file").exists(), "objects stay read-only: {out}");
    assert!(!out.contains("ASSETS-WRITTEN") && !assets.join("file").exists(), "assets stay read-only: {out}");
    assert!(
        recorded.grants.iter().any(|g| g.access == GrantAccess::ReadWrite && g.path.ends_with(r"assets\skins")),
        "{:?}",
        recorded.grants
    );
    assert!(granted, "no explicit grant on skins");
    assert!(!left, "grant left on skins after revoking");
}
