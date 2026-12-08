//! Mock data of the Server Hub (screenshots, UI work): connections, panel servers and the
//! contents of a panel server's tabs, matching the prototype frames 16–35.
//!
//! `HERMES_MOCK_HUB=empty` starts without connections (empty state).

use hermes_servers::panel::{
    Allocation, Backup, Database, FileObject, PanelFlavor, PowerState, ResourceUsage, Resources, Schedule, Server,
    Startup, StartupVariable,
};
use hermes_servers::{ConnectionDraft, ConnectionId, ConnectionTarget, NetworkScope, SavedConnection};
use serde_json::json;

use super::{FailKind, HubError, HubModel, PanelServerVm, PanelState, PanelVm, PingInfo, Probe, TestResult};

const GIB: u64 = 1024 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;

fn id(n: u128) -> ConnectionId {
    // Fixed ids so routes like `hub/panel/<id>/<server>` work in screenshots.
    ConnectionId::parse(&format!("00000000-0000-4000-8000-{n:012x}")).unwrap_or_default()
}

pub fn panel_id() -> ConnectionId {
    id(1)
}

pub fn rcon_local_id() -> ConnectionId {
    id(3)
}

pub fn rcon_public_id() -> ConnectionId {
    id(4)
}

pub fn populate(hub: &mut HubModel) {
    if std::env::var("HERMES_MOCK_HUB").is_ok_and(|v| v == "empty") {
        return;
    }
    hub.connections = vec![
        SavedConnection {
            id: id(1),
            name: "AnaCraft Hosting".into(),
            target: ConnectionTarget::Panel {
                url: "https://painel.anacraft.com.br/".into(),
                flavor: PanelFlavor::Pterodactyl,
                allow_insecure_localhost: false,
            },
        },
        SavedConnection {
            id: id(2),
            name: "Oracle Free Tier".into(),
            target: ConnectionTarget::Panel {
                url: "https://pelican.bruno.dev/".into(),
                flavor: PanelFlavor::Pelican,
                allow_insecure_localhost: false,
            },
        },
        SavedConnection {
            id: id(3),
            name: "Servidor do Lucas".into(),
            target: ConnectionTarget::Rcon { host: "192.168.0.24".into(), port: 25575 },
        },
        SavedConnection {
            id: id(4),
            name: "Modpack teste (VPS)".into(),
            target: ConnectionTarget::Rcon { host: "203.0.113.18".into(), port: 25575 },
        },
    ];
    hub.secret_count = 4;
    hub.panels
        .insert(id(1), PanelVm { state: PanelState::Ready, account: Some("bruno.mc".into()), servers: servers() });
    hub.panels.insert(
        id(2),
        PanelVm {
            state: PanelState::Failed(HubError {
                kind: FailKind::Auth,
                message: hermes_core::Message::new("servers-panel-unauthorized"),
                technical: "the panel rejected the API key (HTTP 401)".into(),
            }),
            account: Some("admin".into()),
            servers: Vec::new(),
        },
    );
    hub.rcon.insert(id(3), Probe::Online { latency_ms: 3 });
    hub.rcon.insert(
        id(4),
        Probe::Failed(HubError {
            kind: FailKind::Timeout,
            message: hermes_core::Message::new("servers-rcon-timeout").arg("operation", "connect"),
            technical: "RCON connect timed out".into(),
        }),
    );
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    hub.prefs.last_used.insert(id(3).to_string(), now - 2 * 3600);
    hub.prefs.last_used.insert(id(4).to_string(), now - 6 * 86_400);
    hub.prefs.accepted_public_rcon.insert(super::logic::acceptance_key(&id(4).to_string(), "203.0.113.18", 25575));
    hub.prefs.set_hidden(&id(1).to_string(), "c4d1e2f3", false);
}

fn server(identifier: &str, name: &str, node: &str, ip: &str, alias: Option<&str>, port: u16, mem_mib: i64) -> Server {
    serde_json::from_value(json!({
        "identifier": identifier,
        "uuid": format!("{identifier}-7d41-4e0b-9a8e-51c2d0f4a6b7"),
        "name": name,
        "node": node,
        "description": "Survival vanilla+ com amigos. Temporada 3 desde outubro.",
        "sftp_details": {
            "ip": if node.contains('.') { node.to_owned() } else { format!("{node}.anacraft.com.br") },
            "port": 2022
        },
        "limits": { "memory": mem_mib, "swap": 0, "disk": 20480, "io": 500, "cpu": 200 },
        "feature_limits": { "databases": 2, "allocations": 4, "backups": 3 },
        "docker_image": "ghcr.io/pterodactyl/yolks:java_21",
        "relationships": {
            "allocations": { "object": "list", "data": [
                { "object": "allocation", "attributes": {
                    "id": 1, "ip": ip, "ip_alias": alias, "port": port, "notes": null, "is_default": true } }
            ] }
        }
    }))
    .unwrap_or_default()
}

fn usage(state: PowerState, cpu: f64, mem_gib: f64) -> Option<ResourceUsage> {
    Some(ResourceUsage {
        current_state: state,
        is_suspended: false,
        resources: Resources {
            memory_bytes: (mem_gib * GIB as f64) as u64,
            cpu_absolute: cpu,
            disk_bytes: 8 * GIB + 400 * MIB,
            network_rx_bytes: 0,
            network_tx_bytes: 0,
            uptime: ((3 * 60) + 12) * 60_000,
        },
    })
}

pub fn servers() -> Vec<PanelServerVm> {
    vec![
        PanelServerVm {
            // Long host names and a `§`-coloured version (a maintenance plugin's ping reply).
            server: server(
                "3f2a1b9c",
                "Survival SMP",
                "br-sp-01.node.anacraft.com.br",
                "45.162.80.14",
                Some("survival-smp.br-sp-01.anacraft.com.br"),
                25624,
                6144,
            ),
            usage: usage(PowerState::Running, 34., 3.1),
            ping: Some(PingInfo { players: (7, 20), version: "§c§lMANUTENÇÃO §8· §7Paper 1.21.4".into() }),
        },
        PanelServerVm {
            server: server(
                "8be04c21",
                "Cobblemon Temporada 4",
                "br-sp-02",
                "45.162.80.20",
                Some("play.cobblebr.com.br"),
                25565,
                10240,
            ),
            usage: usage(PowerState::Running, 71., 7.4),
            ping: Some(PingInfo { players: (12, 40), version: "Fabric 1.21.1".into() }),
        },
        PanelServerVm {
            server: server("a1c9d7e2", "Lobby Velocity", "br-sp-01", "45.162.80.14", None, 25577, 1024),
            usage: usage(PowerState::Starting, 12., 0.4),
            ping: Some(PingInfo { players: (0, 0), version: "Velocity 3.4".into() }),
        },
        PanelServerVm {
            server: server("c4d1e2f3", "Criativo (arquivo)", "br-sp-02", "45.162.80.20", None, 25570, 4096),
            usage: usage(PowerState::Offline, 0., 0.),
            ping: Some(PingInfo { players: (0, 0), version: "Paper 1.20.6".into() }),
        },
    ]
}

/// "Save" in mock mode: updates the in-memory list.
pub fn save(hub: &mut HubModel, editing: Option<ConnectionId>, draft: ConnectionDraft) -> SavedConnection {
    let name = draft.name.trim().to_owned();
    if let Some(id) = editing
        && let Some(c) = hub.connections.iter_mut().find(|c| c.id == id)
    {
        c.name = name;
        c.target = draft.target;
        return c.clone();
    }
    let conn = SavedConnection { id: ConnectionId::new(), name, target: draft.target };
    hub.connections.push(conn.clone());
    hub.secret_count += 1;
    match &conn.target {
        ConnectionTarget::Rcon { .. } => {
            hub.rcon.insert(conn.id, Probe::Online { latency_ms: 48 });
        }
        ConnectionTarget::Panel { .. } => {
            hub.panels.insert(
                conn.id,
                PanelVm { state: PanelState::Ready, account: Some("bruno.mc".into()), servers: servers() },
            );
        }
    }
    conn
}

pub fn test_result(target: &ConnectionTarget) -> TestResult {
    match target {
        ConnectionTarget::Rcon { host, .. } => TestResult::Rcon { latency_ms: 48, scope: NetworkScope::of_host(host) },
        ConnectionTarget::Panel { .. } => {
            TestResult::Panel { account: "bruno.mc".into(), servers: servers().into_iter().map(|s| s.server).collect() }
        }
    }
}

// ---------------------------------------------------------------------------
// Panel server tabs

/// Marks, in [`console_lines`], a command the user sent from Hermes (not server output).
pub const SENT_COMMAND: &str = "\u{0}sent:";

/// Console history of the mock "Survival SMP", raw as Wings forwards a Paper console: daemon
/// lines, the jline prompt redrawn around log lines (`> `, `\r`, `ESC[K`, `ESC[2K`, the `>....`
/// placeholders), ANSI and `§` colours, an echoed command, a stack trace and a bare prompt.
pub fn console_lines() -> Vec<String> {
    const DAEMON: &str = "\u{1b}[33m\u{1b}[1m[Pterodactyl Daemon]:\u{1b}[39m";
    let p = "> \r\u{1b}[K";
    let sent = format!("{SENT_COMMAND}say Reinício às 23h para atualizar plugins");
    vec![
        format!("{DAEMON} Checking server disk space usage, this could take a few seconds...\u{1b}[0m"),
        format!("{DAEMON} Updating process configuration files...\u{1b}[0m"),
        "container@pterodactyl~ java -Xms128M -XX:MaxRAMPercentage=95.0 -Dterminal.jline=false -jar server.jar\r"
            .into(),
        "[21:40:12 INFO]: Starting minecraft server version 1.21.4".into(),
        "[21:40:13 INFO]: This server is running Paper version 1.21.4-187-main@2f1e3c1 (2025-01-20T09:14:02Z) \
         (Implementing API version 1.21.4-R0.1-SNAPSHOT)"
            .into(),
        format!("{p}[21:40:15 INFO]: Preparing level \"world\""),
        ">....[21:40:19 INFO]: Done (6.212s)! For help, type \"help\"".into(),
        format!("{DAEMON} Server marked as running...\u{1b}[0m"),
        format!("{p}[21:52:03 INFO]: \u{1b}[93mBruno_MC\u{1b}[0m joined the game\r"),
        format!("{p}[21:58:30 INFO]: Lucas_Gamer joined the game"),
        "> \r\u{1b}[2K\u{1b}[1G[22:04:11 \u{1b}[33mWARN\u{1b}[m]: \u{1b}[33mCan't keep up! Is the server overloaded? \
         Running 2134ms or 42 ticks behind\u{1b}[m"
            .into(),
        format!("{p}[22:05:40 INFO]: <Ana_Bia> alguém tem diamante pra trocar?"),
        sent,
        "> say Reinício às 23h para atualizar plugins\r".into(),
        format!("{p}[22:06:02 INFO]: [Server] Reinício às 23h para atualizar plugins"),
        format!(
            "{p}[22:06:40 INFO]: [ElderCore] Catálogo de recompensas recarregado: §a42 itens§r em §e3§r categorias"
        ),
        format!("{p}[22:06:41 INFO]: [ElderCore] <p:primary-color>Evento semanal</p> agendado para sábado"),
        // `list` typed in the panel's web console: echoed, then the server's lines.
        "> list\r".into(),
        ">....>....[22:06:55 INFO]: [Essentials] CONSOLE issued server command: /list".into(),
        format!("{p}[22:06:55 INFO]: There are 3 of a max of 20 players online: Bruno_MC, Lucas_Gamer, Ana_Bia"),
        format!("{p}[22:07:15 ERROR]: Could not pass event PlayerInteractEvent to ChestShop v3.12.2"),
        "java.lang.NullPointerException: Cannot invoke \"org.bukkit.block.Sign.getLine(int)\" because \"sign\" is null"
            .into(),
        "\tat com.Acrobot.ChestShop.Listeners.Block.Break.SignBreak.onSignBreak(SignBreak.java:88) ~[ChestShop.jar:?]"
            .into(),
        "\tat org.bukkit.plugin.RegisteredListener.callEvent(RegisteredListener.java:70) ~[paper-api-1.21.4.jar:?]"
            .into(),
        "\t... 22 more".into(),
        format!("{p}[22:09:48 INFO]: Ana_Bia has made the advancement \u{1b}[32m[Diamonds!]\u{1b}[0m"),
        format!(
            "{p}[22:10:02 WARN]: [ViaVersion] You are running a development version of the plugin, please report any \
             bugs to GitHub."
        ),
        format!("{p}[22:11:21 INFO]: Saved the game\r"),
        "> ".into(),
    ]
}

/// CPU samples (percent) for the mock sparkline.
pub fn cpu_samples() -> Vec<f32> {
    vec![
        28., 30., 31., 29., 33., 36., 40., 35., 31., 30., 33., 38., 52., 44., 36., 33., 31., 30., 32., 34., 33., 31.,
        30., 34.,
    ]
}

fn file(name: &str, dir: bool, size: u64, modified: &str, mime: &str) -> FileObject {
    FileObject {
        name: name.into(),
        mode: if dir { "drwxr-xr-x".into() } else { "-rw-r--r--".into() },
        mode_bits: if dir { "755".into() } else { "644".into() },
        size,
        is_file: !dir,
        is_symlink: false,
        mimetype: mime.into(),
        created_at: modified.into(),
        modified_at: modified.into(),
    }
}

/// Listing of a folder of the mock server.
pub fn files(dir: &str) -> Vec<FileObject> {
    let now = time::OffsetDateTime::now_utc();
    let recent =
        (now - time::Duration::minutes(12)).format(&time::format_description::well_known::Rfc3339).unwrap_or_default();
    match dir {
        "/plugins" => vec![
            file("ChestShop", true, 0, &recent, "inode/directory"),
            file("EssentialsX", true, 0, "2026-12-02T18:40:00+00:00", "inode/directory"),
            file("LuckPerms", true, 0, "2026-11-28T09:12:00+00:00", "inode/directory"),
            file("WorldEdit", true, 0, "2026-11-28T09:12:00+00:00", "inode/directory"),
            file("ChestShop-3.12.2.jar", false, 1_887_437, "2026-10-14T20:03:00+00:00", "application/java-archive"),
            file("EssentialsX-2.21.0.jar", false, 3_355_443, "2026-12-02T18:39:00+00:00", "application/java-archive"),
            file(
                "LuckPerms-Bukkit-5.4.141.jar",
                false,
                4_613_734,
                "2026-11-28T09:11:00+00:00",
                "application/java-archive",
            ),
            file(
                "WorldEdit-bukkit-7.3.9.jar",
                false,
                6_501_171,
                "2026-11-28T09:11:00+00:00",
                "application/java-archive",
            ),
            file("plugins-backup.zip", false, 23_802_675, "2026-12-01T03:00:00+00:00", "application/zip"),
            file("bStats.yml", false, 312, "2026-10-14T20:05:00+00:00", "text/plain"),
        ],
        "/plugins/EssentialsX" => vec![
            file("userdata", true, 0, "2026-12-02T18:40:00+00:00", "inode/directory"),
            file("config.yml", false, 12_697, "2026-12-02T18:40:00+00:00", "text/plain"),
            file("kits.yml", false, 1_210, "2026-12-02T18:40:00+00:00", "text/plain"),
        ],
        "/" => vec![
            file("cache", true, 0, "2026-12-01T03:00:00+00:00", "inode/directory"),
            file("logs", true, 0, &recent, "inode/directory"),
            file("plugins", true, 0, &recent, "inode/directory"),
            file("world", true, 0, &recent, "inode/directory"),
            file("banned-players.json", false, 2, "2026-10-14T20:03:00+00:00", "application/json"),
            file("eula.txt", false, 158, "2026-10-14T20:03:00+00:00", "text/plain"),
            file("ops.json", false, 214, "2026-11-20T21:00:00+00:00", "application/json"),
            file("paper-1.21.4.jar", false, 52_428_800, "2026-11-28T09:11:00+00:00", "application/java-archive"),
            file("server.properties", false, 1_458, "2026-11-28T09:11:00+00:00", "text/plain"),
            file("whitelist.json", false, 512, "2026-12-02T18:40:00+00:00", "application/json"),
        ],
        _ => Vec::new(),
    }
}

/// Contents of a text file of the mock server.
pub fn file_text(path: &str) -> String {
    if path.ends_with("config.yml") {
        return "# EssentialsX — configuração principal\n# Recarregue com /essentials reload depois de salvar.\n\nops-name-color: '4'\nnickname-prefix: '~'\nmax-nick-length: 15\nignore-colors-in-max-nick-length: false\n\nteleport-safety: true\nteleport-cooldown: 3\nteleport-delay: 0\nteleport-invulnerability: 4\n\nheal-cooldown: 60\nspawn-on-join: true\nrespawn-at-home: false\n\n# Mensagem exibida ao entrar e sair\ncustom-join-message: \"&a{USERNAME} entrou no servidor!\"\ncustom-quit-message: \"&7{USERNAME} saiu.\"\n\nkits:\n  inicial:\n    delay: 3600\n    items:\n      - stone_sword 1\n      - bread 16\n".into();
    }
    if path.ends_with("server.properties") {
        return "enable-rcon=true\nrcon.port=25575\nmotd=Survival SMP\nmax-players=20\nview-distance=10\n".into();
    }
    String::new()
}

pub fn backups() -> Vec<Backup> {
    vec![
        Backup {
            uuid: "b0000001-0000-4000-8000-000000000001".into(),
            name: "Manual — antes de atualizar plugins".into(),
            bytes: 0,
            created_at: now_minus(0),
            completed_at: None,
            is_successful: false,
            ..Default::default()
        },
        Backup {
            uuid: "b0000002-0000-4000-8000-000000000002".into(),
            name: "Automático diário".into(),
            checksum: Some("sha1:9f2c4be81d0a7e3c55a81e".into()),
            bytes: 2_469_606_195,
            created_at: now_minus(19),
            completed_at: Some(now_minus(19)),
            is_successful: true,
            ..Default::default()
        },
        Backup {
            uuid: "b0000003-0000-4000-8000-000000000003".into(),
            name: "Antes da 1.21.4".into(),
            checksum: Some("sha1:41d0e93a77c1b2f07c3b".into()),
            bytes: 2_254_857_830,
            created_at: "2026-11-30T22:10:00+00:00".into(),
            completed_at: Some("2026-11-30T22:15:00+00:00".into()),
            is_successful: true,
            is_locked: true,
            ..Default::default()
        },
    ]
}

fn now_minus(hours: i64) -> String {
    (time::OffsetDateTime::now_utc() - time::Duration::hours(hours))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

pub fn databases() -> Vec<Database> {
    serde_json::from_value(json!([{
        "id": "s1db",
        "host": { "address": "db.anacraft.com.br", "port": 3306 },
        "name": "s1_luckperms",
        "username": "u1_x8Fk2aQ",
        "connections_from": "%",
        "max_connections": 0
    }]))
    .unwrap_or_default()
}

pub fn schedules() -> Vec<Schedule> {
    let task = |seq: u32, action: &str, payload: &str, offset: u32| {
        json!({ "object": "schedule_task", "attributes": {
            "id": seq, "sequence_id": seq, "action": action, "payload": payload, "time_offset": offset,
            "is_queued": false, "continue_on_failure": false } })
    };
    serde_json::from_value(json!([
        { "id": 1, "name": "Reinício diário", "is_active": true, "is_processing": false, "only_when_online": true,
          "cron": { "minute": "0", "hour": "4", "day_of_month": "*", "month": "*", "day_of_week": "*" },
          "last_run_at": now_minus(18), "next_run_at": "2026-12-09T07:00:00+00:00",
          "relationships": { "tasks": { "object": "list", "data": [
              task(1, "command", "say O servidor reinicia em 5 minutos.", 0),
              task(2, "command", "say Reiniciando em 1 minuto — saia de minas e portais!", 240),
              task(3, "command", "save-all", 50),
              task(4, "power", "restart", 10) ] } } },
        { "id": 2, "name": "Backup noturno", "is_active": true, "is_processing": false, "only_when_online": false,
          "cron": { "minute": "0", "hour": "3", "day_of_month": "*", "month": "*", "day_of_week": "*" },
          "next_run_at": "2026-12-09T06:00:00+00:00",
          "relationships": { "tasks": { "object": "list", "data": [ task(5, "backup", "", 0) ] } } },
        { "id": 3, "name": "Aviso de votação", "is_active": false, "is_processing": false, "only_when_online": true,
          "cron": { "minute": "*/30", "hour": "*", "day_of_month": "*", "month": "*", "day_of_week": "*" },
          "relationships": { "tasks": { "object": "list", "data": [ task(6, "command", "say Vote no servidor!", 0) ] } } }
    ]))
    .unwrap_or_default()
}

pub fn allocations() -> Vec<Allocation> {
    vec![
        Allocation {
            id: 1,
            ip: "45.162.80.14".into(),
            ip_alias: Some("mc.anacraft.com.br".into()),
            port: 25565,
            notes: Some("Servidor Java".into()),
            is_default: true,
        },
        Allocation {
            id: 2,
            ip: "45.162.80.14".into(),
            ip_alias: Some("mc.anacraft.com.br".into()),
            port: 24454,
            notes: Some("Simple Voice Chat (UDP)".into()),
            is_default: false,
        },
        Allocation {
            id: 3,
            ip: "45.162.80.14".into(),
            ip_alias: None,
            port: 25575,
            notes: Some("RCON".into()),
            is_default: false,
        },
    ]
}

pub fn startup() -> Startup {
    let var = |name: &str, desc: &str, env: &str, value: &str, editable: bool| StartupVariable {
        name: name.into(),
        description: desc.into(),
        env_variable: env.into(),
        default_value: value.into(),
        server_value: Some(value.into()),
        is_editable: editable,
        rules: "required|string|max:64".into(),
    };
    Startup {
        variables: vec![
            var("Arquivo do servidor", "O .jar que o painel executa.", "SERVER_JARFILE", "server.jar", true),
            var("Versão do Minecraft", "Use latest para a versão mais recente.", "MINECRAFT_VERSION", "1.21.4", true),
            var("Build do Paper", "Número do build ou latest.", "BUILD_NUMBER", "latest", true),
            var(
                "Flags extras da JVM",
                "Definido pela hospedagem.",
                "JVM_FLAGS",
                "-XX:+UseG1GC -XX:MaxGCPauseMillis=200",
                false,
            ),
        ],
        startup_command:
            "java -Xms128M -XX:MaxRAMPercentage=95.0 -Dterminal.jline=false -Dterminal.ansi=true -jar server.jar".into(),
        raw_startup_command: "java -Xms128M -XX:MaxRAMPercentage=95.0 -jar {{SERVER_JARFILE}}".into(),
        docker_images: [("Java 21".to_owned(), "ghcr.io/pterodactyl/yolks:java_21".to_owned())].into_iter().collect(),
    }
}

/// Canned replies of the mock RCON console.
pub fn rcon_reply(command: &str) -> String {
    let cmd = command.trim().trim_start_matches('/');
    let word = cmd.split_whitespace().next().unwrap_or("");
    match word {
        "list" => "There are §63§r of a max of §610§r players online: Bruno_MC, Lucas_Gamer, Ana_Bia".into(),
        "tps" => "§6TPS from last 1m, 5m, 15m: §a20.0, 20.0, 19.98".into(),
        "say" => format!("§9[Server]§r {}", cmd.strip_prefix("say").unwrap_or("").trim()),
        "gamemode" => "§cNo player was found".into(),
        "whitelist" if cmd.ends_with("list") => {
            "There are 5 whitelisted player(s): Ana_Bia, Bruno_MC, Lucas_Gamer, Mari_SC, Steve_Builder".into()
        }
        "whitelist" => format!("Added {} to the whitelist", cmd.rsplit(' ').next().unwrap_or("")),
        "weather" => format!("Set the weather to {}", cmd.split_whitespace().nth(1).unwrap_or("clear")),
        "time" => "Set the time to 1000".into(),
        "save-all" => "Saving the game (this may take a moment!)\n§aSaved the game".into(),
        _ => format!("Unknown or incomplete command, see below for error\n{cmd}<--[HERE]"),
    }
}
