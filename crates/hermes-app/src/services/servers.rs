//! Server list (`servers.dat`) and server list ping for the Servers tab.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use gpui_kit::{App, Global};
use hermes_instance::ping::{self, NoSrv, SrvResolver};
use hermes_instance::{InstanceError, ServerEntry, ServerList, TexturePolicy};

/// Ping result shown on a server row.
#[derive(Debug, Clone, PartialEq)]
pub enum PingState {
    Pending,
    Online {
        players: (i64, i64),
        latency_ms: Option<u64>,
        motd: String,
        version: String,
        protocol: i32,
        favicon: Option<Arc<Vec<u8>>>,
    },
    Offline,
}

/// Server row data (decoupled from the NBT entry so mock data can use it).
#[derive(Debug, Clone, PartialEq)]
pub struct ServerVm {
    pub name: String,
    pub address: String,
    pub textures: TexturePolicy,
    pub icon: Option<Arc<Vec<u8>>>,
}

impl ServerVm {
    pub fn from_entry(e: &ServerEntry) -> Self {
        Self {
            name: e.name().to_owned(),
            address: e.ip().to_owned(),
            textures: e.accept_textures(),
            icon: e.icon_png().map(Arc::new),
        }
    }
}

pub fn load(game_dir: &Path) -> Result<ServerList, InstanceError> {
    ServerList::load(game_dir)
}

pub fn save(list: &ServerList, instance_dir: &Path, game_dir: &Path) -> Result<(), InstanceError> {
    list.save(instance_dir, game_dir)
}

fn resolver() -> &'static dyn SrvResolver {
    static R: OnceLock<Box<dyn SrvResolver>> = OnceLock::new();
    R.get_or_init(|| match ping::HickorySrvResolver::from_system() {
        Some(r) => Box::new(r),
        None => Box::new(NoSrv),
    })
    .as_ref()
}

/// Pings one address (SRV, modern then legacy protocol; 5 s timeout).
pub async fn ping_address(address: String) -> PingState {
    match ping::ping(&address, resolver(), ping::DEFAULT_TIMEOUT).await {
        Ok(s) => PingState::Online {
            players: (s.players_online, s.players_max),
            latency_ms: s.latency.map(|d| d.as_millis() as u64),
            motd: s.motd_plain(),
            version: s.version_name.clone(),
            protocol: s.protocol,
            favicon: s.favicon_png.map(Arc::new),
        },
        Err(e) => {
            tracing::debug!("ping {address} failed: {e}");
            PingState::Offline
        }
    }
}

/// Maximum MOTD lines shown on a server row (the game shows two).
pub const MOTD_MAX_LINES: usize = 2;

/// Display lines of a MOTD: leftover `§` formatting codes removed, each line trimmed (servers pad
/// lines with spaces to center them in the game's list), runs of inner whitespace collapsed, blank
/// lines dropped, at most [`MOTD_MAX_LINES`] lines.
pub fn motd_lines(motd: &str) -> Vec<String> {
    motd.lines()
        .map(|line| {
            let mut plain = String::with_capacity(line.len());
            let mut chars = line.chars();
            while let Some(c) = chars.next() {
                if c == '§' {
                    chars.next();
                } else if !c.is_control() {
                    plain.push(c);
                }
            }
            plain.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .filter(|l| !l.is_empty())
        .take(MOTD_MAX_LINES)
        .collect()
}

/// Validates a server address as typed (`host[:port]`).
pub fn validate_address(raw: &str) -> Result<(), hermes_core::Message> {
    use hermes_core::Localize as _;
    ping::ServerAddress::parse(raw.trim()).map(|_| ()).map_err(|e| e.message())
}

/// Server names per instance, for the Play menu ("Join server").
#[derive(Default)]
pub struct ServerCache(pub HashMap<String, Vec<(String, String)>>);

impl Global for ServerCache {}

pub fn cache_servers(instance_id: &str, servers: &[ServerVm], cx: &mut App) {
    let list = servers.iter().map(|s| (s.name.clone(), s.address.clone())).collect();
    cx.default_global::<ServerCache>().0.insert(instance_id.to_owned(), list);
}

pub fn cached(instance_id: &str, cx: &App) -> Vec<(String, String)> {
    cx.try_global::<ServerCache>().and_then(|c| c.0.get(instance_id).cloned()).unwrap_or_default()
}

/// Mock servers (screenshots).
pub fn mock() -> Vec<(ServerVm, PingState)> {
    let s = |name: &str, address: &str| ServerVm {
        name: name.into(),
        address: address.into(),
        textures: TexturePolicy::Prompt,
        icon: None,
    };
    let on = |p: (i64, i64), ms: u64, motd: &str| PingState::Online {
        players: p,
        latency_ms: Some(ms),
        motd: motd.into(),
        version: "1.21.1".into(),
        protocol: 767,
        favicon: None,
    };
    vec![
        (s("Hypixel", "mc.hypixel.net"), on((42_318, 200_000), 38, "Hypixel Network [1.8-1.21]")),
        (s("Cobble Brasil", "play.cobblebr.com.br"), on((412, 500), 12, "Season 4 has started! Cobblemon 1.6")),
        // Two-line MOTD padded with spaces for centering and leftover `§` codes, like real servers.
        (
            s("Aurora Network", "play.auroranetwork.example"),
            on(
                (0, 20),
                11,
                "§6§l              AURORA NETWORK §r§7[1.20-1.21]\n§c§l          UNDER MAINTENANCE   §8-   §7back soon",
            ),
        ),
        (s("Lucas's server", "192.168.0.24:25565"), on((3, 10), 2, "A Minecraft Server")),
        (s("Old SMP", "smp.example.net"), PingState::Offline),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motd_lines_trim_centering_and_codes() {
        let raw = "§6§l     AURORA  NETWORK §r§7[1.20]\n\n§c   UNDER MAINTENANCE  \nthird line";
        assert_eq!(motd_lines(raw), vec!["AURORA NETWORK [1.20]", "UNDER MAINTENANCE"]);
        assert_eq!(motd_lines("A Minecraft Server"), vec!["A Minecraft Server"]);
        assert!(motd_lines("   \n §r ").is_empty());
        assert!(motd_lines("").is_empty());
        // A trailing `§` with no code is dropped without panicking.
        assert_eq!(motd_lines("Hi§"), vec!["Hi"]);
    }

    #[test]
    fn roundtrip_servers_dat() {
        let d = tempfile::tempdir().unwrap();
        let game = d.path().join(".minecraft");
        std::fs::create_dir_all(&game).unwrap();
        let mut list = load(&game).unwrap();
        assert!(list.servers.is_empty());
        list.add(ServerEntry::new("A", "a.example:25566"));
        list.add(ServerEntry::new("B", "b.example"));
        assert!(list.move_item(1, 0));
        save(&list, d.path(), &game).unwrap();
        let back = load(&game).unwrap();
        let vms: Vec<ServerVm> = back.servers.iter().map(ServerVm::from_entry).collect();
        assert_eq!(vms[0].name, "B");
        assert_eq!(vms[1].address, "a.example:25566");
        assert_eq!(vms[0].textures, TexturePolicy::Prompt);
    }

    #[test]
    fn address_validation() {
        assert!(validate_address("play.example.com").is_ok());
        assert!(validate_address("127.0.0.1:25565").is_ok());
        assert!(validate_address("").is_err());
    }
}
