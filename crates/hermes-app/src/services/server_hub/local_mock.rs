//! Mock local servers (`--mock`): real folders in a scratch directory (frames 36, 44, 58, 59,
//! 60) and simulated processes. `HERMES_MOCK_LOCAL=none` starts without servers (frame 57);
//! `HERMES_MOCK_LOCAL=all` adds an imported server waiting for the EULA (frame 60).

use std::path::Path;
use std::time::{Duration, Instant};

use gpui_kit::Context;
use hermes_core::{InstanceId, Message};
use hermes_local_servers::server::CONFIG_SCHEMA_VERSION;
use hermes_local_servers::{ExitReport, LaunchTarget, ServerConfig, ServerIsolation, ServerJava, ServerKind};

use super::local::{
    CreateRequest, InstallStep, InstallVm, LocalServers, LogEntry, OnClose, PortConflict, RunState, Runtime,
    ServerPrefs, StepState,
};
use super::local_logic::CrashCause;

struct Spec {
    id: &'static str,
    name: &'static str,
    kind: ServerKind,
    game: &'static str,
    build: &'static str,
    port: u16,
    max_mb: u32,
    max_players: u32,
    icon: &'static str,
    eula: bool,
    imported: bool,
}

const SPECS: [Spec; 5] = [
    Spec {
        id: "survival-familia",
        name: "Survival Família",
        kind: ServerKind::Paper,
        game: "1.21.4",
        build: "232",
        port: 25565,
        max_mb: 4096,
        max_players: 10,
        icon: "builtin/grass",
        eula: true,
        imported: false,
    },
    Spec {
        id: "create-amigos",
        name: "Create com amigos",
        kind: ServerKind::NeoForge,
        game: "1.21.1",
        build: "21.1.77",
        port: 25566,
        max_mb: 6144,
        max_players: 8,
        icon: "builtin/gear",
        eula: true,
        imported: false,
    },
    Spec {
        id: "lobby-folia",
        name: "Lobby Folia",
        kind: ServerKind::Folia,
        game: "1.21.4",
        build: "6",
        port: 25567,
        max_mb: 4096,
        max_players: 50,
        icon: "builtin/castle",
        eula: true,
        imported: false,
    },
    Spec {
        id: "snapshots",
        name: "Snapshots",
        kind: ServerKind::Vanilla,
        game: "25w03a",
        build: "",
        port: 25565,
        max_mb: 2048,
        max_players: 10,
        icon: "builtin/ore",
        eula: true,
        imported: false,
    },
    Spec {
        id: "servidor-do-rafa",
        name: "Servidor do Rafa",
        kind: ServerKind::Forge,
        game: "1.20.1",
        build: "47.3.0",
        port: 25569,
        max_mb: 6144,
        max_players: 10,
        icon: "builtin/stone",
        eula: false,
        imported: true,
    },
];

fn mode() -> String {
    std::env::var("HERMES_MOCK_LOCAL").unwrap_or_default()
}

/// Writes the mock server folders (fresh on every start).
pub fn populate(m: &mut LocalServers, cx: &mut Context<LocalServers>) {
    let repo = m.repo();
    let root = repo.root().to_path_buf();
    let _ = std::fs::remove_dir_all(&root);
    let mode = mode();
    if mode == "none" {
        return;
    }
    for spec in SPECS.iter().filter(|s| mode == "all" || !s.imported) {
        if let Err(e) = write_spec(&repo, spec) {
            tracing::warn!("mock local server: {e}");
        }
    }
    for spec in SPECS.iter().filter(|s| mode == "all" || !s.imported) {
        let Some(id) = InstanceId::parse(spec.id) else { continue };
        let rt = m.runtime.entry(id.clone()).or_default();
        match spec.id {
            "survival-familia" => running(rt, spec),
            "create-amigos" => {
                rt.state = RunState::Starting;
                rt.progress = Some(62);
                rt.started_at = Some(Instant::now() - Duration::from_secs(95));
                rt.mem_bytes = 3_650_000_000;
                rt.pid = Some(20412);
                for l in ["Loading NeoForge 21.1.77", "Loading 214 mods", "Preparing spawn area: 62%"] {
                    server_line(rt, "21:41:10", l);
                }
            }
            "lobby-folia" => crashed(rt),
            "snapshots" => port_in_use(rt),
            "servidor-do-rafa" => {
                rt.hermes(Message::new("local-log-starting").arg("command", "run.bat (Forge 47.3.0)"));
                for l in [
                    "[19:02:43 INFO]: Loading properties",
                    "[19:02:43 WARN]: Failed to load eula.txt",
                    "[19:02:43 INFO]: You need to agree to the EULA in order to run the server. Go to eula.txt for more info.",
                ] {
                    raw_line(rt, l);
                }
                rt.hermes(Message::new("local-log-eula"));
                rt.state = RunState::NeedsEula;
            }
            _ => {}
        }
    }
    let _ = cx;
}

fn write_spec(repo: &hermes_local_servers::ServerRepo, s: &Spec) -> Result<(), String> {
    let id = InstanceId::parse(s.id).ok_or("bad id")?;
    let dir = repo.dir(&id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let now = time::OffsetDateTime::now_utc();
    let cfg = ServerConfig {
        schema_version: CONFIG_SCHEMA_VERSION,
        id: id.clone(),
        name: s.name.into(),
        kind: s.kind,
        game_version: s.game.into(),
        build: (!s.build.is_empty()).then(|| s.build.to_owned()),
        java_major: Some(if s.game.starts_with("1.20") { 17 } else { 21 }),
        java: ServerJava {
            mode: hermes_core::instance::JavaMode::Auto,
            max_memory_mb: s.max_mb,
            min_memory_mb: 1024,
            ..ServerJava::default()
        },
        port: s.port,
        isolation: ServerIsolation::JobOnly,
        has_icon: false,
        created_at: now - time::Duration::days(30),
        last_started_at: Some(now - time::Duration::hours(2)),
        eula_accepted_at: s.eula.then_some(now - time::Duration::days(30)),
        launch: Some(LaunchTarget::Jar { jar: format!("{}-{}.jar", s.kind.slug(), s.game) }),
        stop_timeout_secs: 60,
    };
    repo.save(&cfg).map_err(|e| e.to_string())?;
    let mut props = hermes_local_servers::Properties::new();
    for (k, v) in [
        ("server-port", s.port.to_string()),
        ("max-players", s.max_players.to_string()),
        ("motd", "§aBem-vindos! §7Survival da família".to_owned()),
        ("difficulty", "normal".to_owned()),
        ("gamemode", "survival".to_owned()),
        ("level-name", "world".to_owned()),
        ("online-mode", "true".to_owned()),
        ("pvp", "true".to_owned()),
        ("view-distance", "10".to_owned()),
        ("white-list", "false".to_owned()),
    ] {
        props.set(k, &v);
    }
    props.save(&dir.join("server.properties")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("eula.txt"), format!("eula={}\n", s.eula)).map_err(|e| e.to_string())?;
    for w in ["world", "world_nether", "world_the_end"] {
        let _ = std::fs::create_dir_all(dir.join(w).join("datapacks"));
        let _ = std::fs::write(dir.join(w).join("level.dat"), b"");
    }
    let content = if s.kind.content().plugins { "plugins" } else { "mods" };
    let _ = std::fs::create_dir_all(dir.join(content));
    let _ = std::fs::create_dir_all(dir.join("logs"));
    let _ = std::fs::write(dir.join("logs").join("latest.log"), b"");
    let prefs = ServerPrefs {
        icon: Some(s.icon.into()),
        imported: s.imported,
        on_close: if s.id == "lobby-folia" { OnClose::Stop } else { OnClose::KeepRunning },
        stop_warning_secs: 30,
        ..ServerPrefs::default()
    };
    prefs.save(&dir);
    let _ = Path::new(&dir);
    Ok(())
}

fn raw_line(rt: &mut Runtime, raw: &str) {
    if let Some(l) = hermes_servers::log_line::parse_line(raw) {
        let time = l.time.clone();
        rt_push(rt, time, LogEntry::Server(l));
    }
}

fn rt_push(rt: &mut Runtime, time: Option<String>, entry: LogEntry) {
    rt.log.push_back(super::local::LogRow {
        seq: rt.next_seq,
        time: time.unwrap_or_else(crate::ui::server_hub::clock_now),
        entry,
    });
    rt.next_seq += 1;
}

fn server_line(rt: &mut Runtime, time: &str, text: &str) {
    raw_line(rt, &format!("[{time} INFO]: {text}"));
}

fn running(rt: &mut Runtime, spec: &Spec) {
    rt.state = RunState::Running;
    rt.pid = Some(18244);
    rt.started_at = Some(Instant::now() - Duration::from_secs(108 * 60));
    rt.ready_at = rt.started_at;
    rt.java_major = Some(21);
    rt.players = vec!["Bruno_MC".into(), "Ana_Bia".into(), "Pedrinho".into()];
    rt.tps = Some(19.8);
    rt.mem_bytes = 2_250_000_000;
    for i in 0..super::local::SAMPLES {
        let f = i as f32;
        rt.cpu.push(14. + (f * 0.7).sin() * 4. + if i == 22 { 20. } else { 0. });
        rt.mem.push(2.1e9 + (f * 0.3).sin() * 5e7);
    }
    rt.cpu_peak = 41.;
    rt_push(
        rt,
        Some("21:40:02".into()),
        LogEntry::Hermes(
            Message::new("local-log-starting")
                .arg("command", format!("java -Xms1G -Xmx{}G -jar paper-1.21.4-232.jar --nogui", spec.max_mb / 1024)),
        ),
    );
    for (t, l) in [
        ("21:40:03", "Starting minecraft server version 1.21.4"),
        ("21:40:03", "Loading properties"),
        ("21:40:04", "This server is running Paper version 1.21.4-232 (MC: 1.21.4)"),
        ("21:40:04", "Starting Minecraft server on *:25565"),
        ("21:40:06", "Preparing level \"world\""),
        ("21:40:11", "Done (6.874s)! For help, type \"help\""),
        ("21:52:40", "Bruno_MC joined the game"),
        ("21:58:30", "Ana_Bia joined the game"),
        ("22:03:12", "Pedrinho joined the game"),
    ] {
        server_line(rt, t, l);
    }
    raw_line(rt, "[22:04:11 WARN]: Can't keep up! Is the server overloaded? Running 2034ms or 40 ticks behind");
    rt_push(rt, Some("22:06:02".into()), LogEntry::Command("whitelist add Pedrinho".into()));
    for (t, l) in [
        ("22:06:02", "Added Pedrinho to the whitelist"),
        ("22:09:48", "Ana_Bia has made the advancement [Diamonds!]"),
        ("22:11:21", "Saved the game"),
    ] {
        server_line(rt, t, l);
    }
}

fn crashed(rt: &mut Runtime) {
    let now = Instant::now();
    rt.state = RunState::Crashed;
    rt.restarts = vec![now - Duration::from_secs(120), now - Duration::from_secs(60), now - Duration::from_secs(5)];
    rt.restart_paused = true;
    rt.last_mem_bytes = 1_290_000_000;
    rt.java_major = Some(21);
    let tail = [
        "[22:13:58 INFO]: [OldCombat] Enabling OldCombat v1.0.2",
        "[22:13:58 ERROR]: Error occurred while enabling OldCombat v1.0.2 (Is it up to date?)",
        "[22:13:58 ERROR]: java.lang.UnsupportedOperationException: Folia does not support BukkitScheduler",
        "\tat io.papermc.paper.threadedregions...FoliaScheduler.runTaskTimer(FoliaScheduler.java:41)",
        "\tat kernitus.oldcombat.OCMMain.onEnable(OCMMain.java:88)",
        "[22:14:02 ERROR]: Encountered an unexpected exception — server shutting down",
        "[22:14:02 INFO]: Stopping server",
    ];
    let mut parser = hermes_servers::log_line::LogParser::new();
    for l in tail {
        if let Some(line) = parser.push(l) {
            let time = line.time.clone();
            rt_push(rt, time, LogEntry::Server(line));
        }
    }
    rt_push(
        rt,
        Some("22:14:03".into()),
        LogEntry::Hermes(Message::new("local-log-exited").arg("code", 1_i64).arg("seconds", 5_i64)),
    );
    rt_push(rt, Some("22:14:03".into()), LogEntry::Hermes(Message::new("local-log-auto-restart-paused")));
    rt.cause = Some(CrashCause::Plugin("OldCombat".into()));
    rt.exit = Some(ExitReport {
        code: 1,
        requested: false,
        killed: false,
        crashed: true,
        was_ready: false,
        log_tail: tail.iter().map(|s| (*s).to_owned()).collect(),
        crash_report: None,
        uptime: Duration::from_secs(5),
    });
}

fn port_in_use(rt: &mut Runtime) {
    rt.state = RunState::PortInUse;
    rt_push(
        rt,
        Some("22:30:11".into()),
        LogEntry::Hermes(Message::new("local-log-starting").arg("command", "java -Xmx2G -jar server.jar nogui")),
    );
    server_line(rt, "22:30:12", "Starting minecraft server version 25w03a");
    server_line(rt, "22:30:12", "Starting Minecraft server on *:25565");
    for l in [
        "**** FAILED TO BIND TO PORT!",
        "The exception was: java.net.BindException: Address already in use: bind",
        "Perhaps a server is already running on that port?",
    ] {
        raw_line(rt, &format!("[22:30:12 WARN]: {l}"));
    }
    rt_push(rt, Some("22:30:13".into()), LogEntry::Hermes(Message::new("local-log-port-in-use").arg("port", "25565")));
    rt.port_conflict = Some(PortConflict {
        port: 25565,
        used_by: InstanceId::parse("survival-familia").map(|id| (id, "Survival Família".to_owned(), Some(18244))),
        suggested: Some(25568),
    });
}

/// Simulated start: straight to running.
pub fn start(m: &mut LocalServers, id: &InstanceId, cx: &mut Context<LocalServers>) {
    let Some(rt) = m.runtime.get_mut(id) else { return };
    rt.state = RunState::Running;
    rt.started_at = Some(Instant::now());
    rt.ready_at = Some(Instant::now());
    rt.pid = Some(30000 + (rt.next_seq % 1000) as u32);
    rt.hermes(Message::new("local-log-starting").arg("command", "java -Xmx4G -jar server.jar nogui"));
    rt.hermes(Message::new("local-log-ready").arg("seconds", "4.2"));
    cx.notify();
}

pub fn stop(m: &mut LocalServers, id: &InstanceId, cx: &mut Context<LocalServers>) {
    let Some(rt) = m.runtime.get_mut(id) else { return };
    rt.state = RunState::Stopped;
    rt.pid = None;
    rt.players.clear();
    rt.hermes(Message::new("local-log-exited").arg("code", 0_i64).arg("seconds", 60_i64));
    cx.notify();
}

/// Simulated create: the folder is written and the install screen shows its steps.
pub fn create(m: &mut LocalServers, req: CreateRequest, cx: &mut Context<LocalServers>) -> InstanceId {
    let slug: String = req
        .name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_owned();
    let id = InstanceId::parse(&format!("{}-mock", if slug.is_empty() { "server" } else { &slug }))
        .unwrap_or_else(|| InstanceId::from_name("server", "mock"));

    let repo = m.repo();
    let now = time::OffsetDateTime::now_utc();
    let cfg = ServerConfig {
        schema_version: CONFIG_SCHEMA_VERSION,
        id: id.clone(),
        name: req.name.clone(),
        kind: req.kind,
        game_version: req.game.clone(),
        build: req.build.clone(),
        java_major: Some(21),
        java: req.java.clone(),
        port: req.port,
        isolation: ServerIsolation::JobOnly,
        has_icon: false,
        created_at: now,
        last_started_at: None,
        eula_accepted_at: req.eula_accepted.then_some(now),
        launch: Some(LaunchTarget::Jar { jar: "server.jar".into() }),
        stop_timeout_secs: 60,
    };
    let dir = repo.dir(&id);
    let _ = std::fs::create_dir_all(&dir);
    let _ = repo.save(&cfg);
    ServerPrefs { icon: req.icon.clone(), ..ServerPrefs::default() }.save(&dir);
    m.servers.retain(|s| s.config.id != id);
    m.servers.push(super::local::vm_of(dir.clone(), cfg.clone()));
    let mut vm = InstallVm::default();
    for (step, state) in [
        (InstallStep::Download, StepState::Done),
        (InstallStep::Java, StepState::Done),
        (InstallStep::Eula, StepState::Done),
        (InstallStep::Apply, StepState::Done),
        (InstallStep::FirstStart, StepState::Running),
    ] {
        vm.set(step, state);
    }
    vm.elapsed = [
        Some(Duration::from_secs(3)),
        Some(Duration::from_secs(9)),
        Some(Duration::from_millis(200)),
        Some(Duration::from_millis(300)),
        None,
        None,
    ];
    vm.detail[0] = Some(
        Message::new("local-install-download-done").arg("build", req.build.clone().unwrap_or_else(|| "232".into())),
    );
    vm.detail[1] = Some(Message::new("local-install-java-done").arg("major", 21_i64));
    m.installs.insert(id.clone(), vm);
    let rt = m.runtime.entry(id.clone()).or_default();
    rt.state = RunState::Starting;
    rt.progress = Some(62);
    rt.started_at = Some(Instant::now());
    for (t, l) in [
        ("21:42:31", "Starting minecraft server version 1.21.4"),
        ("21:42:31", "Loading properties"),
        ("21:42:32", "This server is running Paper version 1.21.4-232"),
        ("21:42:33", "Preparing level \"world\""),
        ("21:42:36", "Preparing spawn area: 62%"),
    ] {
        server_line(rt, t, l);
    }
    cx.notify();
    id
}
