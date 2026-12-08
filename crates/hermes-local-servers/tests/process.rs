//! Process management against a fake server: this test binary re-executes itself with
//! `HERMES_FAKE_SERVER` set and then behaves like a tiny Paper server (reads commands from
//! stdin, prints Paper-style log lines). No Java, no network.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::Path;
use std::time::Duration;

use hermes_core::InstanceId;
use hermes_local_servers::java::ServerRuntime;
use hermes_local_servers::process::{RunningServer, ServerEvent, ServerManager, ServerState, start_command};
use hermes_local_servers::spawn::SpawnRequest;
use hermes_local_servers::{
    LaunchTarget, LocalServerError, NewServer, ServerIsolation, ServerJava, ServerKind, ServerRepo,
};

/// The fake server. Ignored in normal runs; executed only as a child process.
#[test]
#[ignore]
fn fake_server_main() {
    let Ok(mode) = std::env::var("HERMES_FAKE_SERVER") else { return };
    let out = |s: &str| {
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "{s}");
        let _ = o.flush();
    };
    // The test harness printed `test fake_server_main ... ` without a newline.
    out("");
    out("[12:00:00 INFO]: Starting minecraft server version 1.21.4");
    out("[12:00:00 INFO]: Preparing level \"world\"");
    if mode == "crash" {
        eprintln!("[12:00:01 ERROR]: Encountered an unexpected exception");
        eprintln!("java.lang.IllegalStateException: boom");
        eprintln!("\tat net.minecraft.server.Main.main(Main.java:1)");
        std::process::exit(3);
    }
    out("[12:00:01 INFO]: Done (1.234s)! For help, type \"help\"");
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match line.trim() {
            "list" => out("[12:00:02 INFO]: There are 0 of a max of 20 players online: "),
            "stop" if mode != "hang" => {
                out("[12:00:03 INFO]: Stopping the server");
                out("[12:00:03 INFO]: Saving worlds");
                std::process::exit(0);
            }
            "stop" => out("[12:00:03 INFO]: (ignoring stop)"),
            other => out(&format!("[12:00:02 INFO]: Unknown command \"{other}\"")),
        }
    }
    std::process::exit(0);
}

fn fake_request(dir: &Path, mode: &str) -> SpawnRequest {
    let exe = std::env::current_exe().unwrap();
    let mut env = BTreeMap::new();
    env.insert("HERMES_FAKE_SERVER".into(), mode.into());
    SpawnRequest {
        identity: InstanceId::parse("fake-server").unwrap(),
        program: exe,
        args: vec![
            "fake_server_main".into(),
            "--exact".into(),
            "--ignored".into(),
            "--nocapture".into(),
            "--test-threads=1".into(),
        ],
        cwd: dir.to_path_buf(),
        read_write: vec![dir.to_path_buf()],
        read_only: Vec::new(),
        env,
        isolation: ServerIsolation::JobOnly,
        network: true,
        inbound: false,
        stdin: true,
        memory_limit_mb: None,
        data_root: dir.to_path_buf(),
        java_major: None,
    }
}

async fn next_matching(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<ServerEvent>,
    mut f: impl FnMut(&ServerEvent) -> bool,
) -> Vec<ServerEvent> {
    let mut seen = Vec::new();
    loop {
        let e = tokio::time::timeout(Duration::from_secs(30), rx.recv()).await.expect("timed out").expect("closed");
        let hit = f(&e);
        seen.push(e);
        if hit {
            return seen;
        }
    }
}

fn plain_logs(events: &[ServerEvent]) -> Vec<String> {
    events.iter().filter_map(|e| if let ServerEvent::Log(l) = e { Some(l.plain()) } else { None }).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn start_ready_command_and_graceful_stop() {
    let dir = tempfile::tempdir().unwrap();
    let server = RunningServer::spawn(fake_request(dir.path(), "normal"), dir.path()).unwrap();
    let mut rx = server.take_events().unwrap();
    assert!(server.take_events().is_none());
    let seen = next_matching(&mut rx, |e| matches!(e, ServerEvent::Ready { .. })).await;
    assert_eq!(server.state(), ServerState::Running);
    assert!(plain_logs(&seen).iter().any(|l| l.contains("Starting minecraft server")));
    let parsed = seen
        .iter()
        .find_map(|e| {
            if let ServerEvent::Log(l) = e { (l.plain().starts_with("Starting")).then(|| l.clone()) } else { None }
        })
        .unwrap();
    assert_eq!(parsed.time.as_deref(), Some("12:00:00"), "Paper prefix parsed by hermes-servers log_line");

    let sample = server.sample().unwrap();
    assert!(sample.working_set_bytes > 0);

    server.send_command("/list").await.unwrap();
    let seen =
        next_matching(&mut rx, |e| matches!(e, ServerEvent::Log(l) if l.plain().contains("players online"))).await;
    assert!(!seen.is_empty());
    assert!(server.send_command("a\nb").await.is_err(), "multi-line commands are refused");

    let report = server.stop(Duration::from_secs(20)).await;
    assert_eq!(report.code, 0);
    assert!(report.requested && !report.killed && !report.crashed && report.was_ready);
    assert!(report.log_tail.iter().any(|l| l.contains("Saving worlds")));
    assert_eq!(server.state(), ServerState::Stopped);
    assert!(matches!(server.send_command("list").await, Err(LocalServerError::NotRunning)));
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_is_detected_with_exit_code_and_log_tail() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("crash-reports")).unwrap();
    let server = RunningServer::spawn(fake_request(dir.path(), "crash"), dir.path()).unwrap();
    let report = server.wait().await;
    assert_eq!(report.code, 3);
    assert!(report.crashed && !report.requested && !report.was_ready);
    assert!(report.log_tail.iter().any(|l| l.contains("IllegalStateException")), "{:?}", report.log_tail);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_timeout_kills_and_manager_tracks_servers() {
    let dir = tempfile::tempdir().unwrap();
    let id = InstanceId::parse("hang-1").unwrap();
    let mgr = ServerManager::new();
    let server = mgr.start(&id, fake_request(dir.path(), "hang"), dir.path()).unwrap();
    let mut rx = server.take_events().unwrap();
    next_matching(&mut rx, |e| matches!(e, ServerEvent::Ready { .. })).await;
    assert!(mgr.is_running(&id));
    assert_eq!(mgr.running_count(), 1);
    assert!(matches!(mgr.start(&id, fake_request(dir.path(), "hang"), dir.path()), Err(LocalServerError::Running)));
    let report = mgr.stop(&id, Duration::from_secs(2)).await.unwrap();
    assert!(report.killed && report.requested && !report.crashed, "{report:?}");
    assert_eq!(mgr.running_count(), 0);
    // Restart works after a stop.
    let again = mgr.restart(&id, Duration::from_secs(2), fake_request(dir.path(), "normal"), dir.path()).await.unwrap();
    let mut rx = again.take_events().unwrap();
    next_matching(&mut rx, |e| matches!(e, ServerEvent::Ready { .. })).await;
    mgr.stop_all(Duration::from_secs(20)).await;
    assert_eq!(mgr.running_count(), 0);
    mgr.forget_stopped();
    assert!(mgr.get(&id).is_none());
}

#[test]
fn start_command_gates_eula_and_busy_ports() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = ServerRepo::with_root(tmp.path().join("servers"), hermes_instance::Trash::new(tmp.path().join("trash")));
    let mut cfg = repo
        .create(NewServer {
            name: "Gate".into(),
            kind: ServerKind::Vanilla,
            game_version: "1.21.4".into(),
            build: None,
            port: 25565,
            java: ServerJava {
                min_memory_mb: 512,
                max_memory_mb: 1024,
                extra_args: vec!["-javaagent:evil.jar".into(), "-XX:+UseG1GC".into()],
                ..ServerJava::default()
            },
        })
        .unwrap();
    let dir = repo.dir(&cfg.id);
    let rt =
        ServerRuntime { java: tmp.path().join("java.exe"), home: tmp.path().to_path_buf(), major: 21, managed: true };
    assert!(matches!(start_command(&cfg, &dir, &rt, tmp.path(), true), Err(LocalServerError::NotInstalled)));
    cfg.launch = Some(LaunchTarget::Jar { jar: "server.jar".into() });
    assert!(matches!(start_command(&cfg, &dir, &rt, tmp.path(), true), Err(LocalServerError::EulaNotAccepted)));
    // Pre-1.7.10 servers need no EULA.
    let busy = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let port = busy.local_addr().unwrap().port();
    let mut p = repo.properties(&cfg.id).unwrap();
    p.set("server-port", &port.to_string());
    repo.save_properties(&cfg.id, &p).unwrap();
    assert!(
        matches!(start_command(&cfg, &dir, &rt, tmp.path(), false), Err(LocalServerError::PortInUse { port: q }) if q == port)
    );
    drop(busy);
    repo.accept_eula(&cfg.id).unwrap();
    let req = start_command(&cfg, &dir, &rt, tmp.path(), true).unwrap();
    assert_eq!(req.args[..2], ["-Xms512m".to_owned(), "-Xmx1024m".to_owned()]);
    assert!(req.args.contains(&"-XX:+UseG1GC".to_owned()));
    assert!(!req.args.iter().any(|a| a.contains("javaagent")), "unsafe flags removed");
    assert_eq!(req.args.last().map(String::as_str), Some("nogui"));
    assert!(req.args.iter().any(|a| a == "-jar"));
    assert_eq!(req.isolation, ServerIsolation::JobOnly);
    cfg.launch = Some(LaunchTarget::ArgsFile {
        windows: "libraries/net/minecraftforge/forge/1.20.1-47.3.0/win_args.txt".into(),
        unix: "libraries/net/minecraftforge/forge/1.20.1-47.3.0/unix_args.txt".into(),
    });
    let req = start_command(&cfg, &dir, &rt, tmp.path(), true).unwrap();
    assert!(req.args.iter().any(|a| a.starts_with('@') && a.contains("args.txt")));
    cfg.launch = Some(LaunchTarget::Jar { jar: "../evil.jar".into() });
    assert!(start_command(&cfg, &dir, &rt, tmp.path(), true).is_err());
}
