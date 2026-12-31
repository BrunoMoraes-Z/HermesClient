//! Read-only view of the game's data folder (`%APPDATA%\Minecraft Bedrock`). Everything in it is
//! untrusted: sizes are capped and unreadable entries are skipped.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAX_NAME_BYTES: u64 = 4 * 1024;
pub(crate) const MAX_SERVERS_BYTES: u64 = 256 * 1024;
const MAX_ICON_BYTES: u64 = 8 * 1024 * 1024;
const MAX_WORLDS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct World {
    /// Folder name under `minecraftWorlds` (the level id of `?load=`).
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
    /// `world_icon.jpeg`, when present and reasonably small.
    pub icon: Option<PathBuf>,
    pub last_played: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    pub host: String,
    pub port: u16,
}

/// The data of the player who used the game last.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BedrockData {
    /// `Users\<id>\games\com.mojang`, when the game has been opened at least once.
    pub root: Option<PathBuf>,
    /// Most recently played first.
    pub worlds: Vec<World>,
    pub servers: Vec<Server>,
    /// Recently joined, most recent first.
    pub experiences: Vec<crate::experiences::Experience>,
}

/// `%APPDATA%\Minecraft Bedrock`.
pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Minecraft Bedrock"))
}

/// Reads the current player's worlds and servers. Blocking.
pub fn read() -> BedrockData {
    data_dir().map(|d| read_from(&d)).unwrap_or_default()
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The game keeps one folder per signed-in player, plus `Shared`. The player who used it last is
/// taken; worlds of different players are never mixed.
fn current_user_root(data: &Path) -> Option<PathBuf> {
    fs::read_dir(data.join("Users"))
        .ok()?
        .flatten()
        .filter(|e| e.file_name() != "Shared" && e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path().join("games").join("com.mojang"))
        .filter(|p| p.is_dir())
        .max_by_key(|p| modified(&p.join("minecraftpe").join("options.txt")).or_else(|| modified(p)))
}

pub fn read_from(data: &Path) -> BedrockData {
    let Some(root) = current_user_root(data) else { return BedrockData::default() };
    let mut worlds: Vec<World> = fs::read_dir(root.join("minecraftWorlds"))
        .into_iter()
        .flatten()
        .flatten()
        .take(MAX_WORLDS)
        .filter_map(|e| world(&e.path()))
        .collect();
    worlds.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| a.name.cmp(&b.name)));
    let servers = read_capped(&root.join("minecraftpe").join("external_servers.txt"), MAX_SERVERS_BYTES)
        .map(|text| parse_servers(&text))
        .unwrap_or_default();
    let experiences = crate::experiences::read_from(&root);
    BedrockData { root: Some(root), worlds, servers, experiences }
}

fn read_capped(path: &Path, max: u64) -> Option<String> {
    let mut bytes = Vec::new();
    fs::File::open(path).ok()?.take(max).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn world(dir: &Path) -> Option<World> {
    let level = dir.join("level.dat");
    if !level.is_file() {
        return None;
    }
    let id = dir.file_name()?.to_str()?.to_owned();
    let name = read_capped(&dir.join("levelname.txt"), MAX_NAME_BYTES)
        .and_then(|t| t.lines().next().map(str::trim).map(str::to_owned))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| id.clone());
    let icon = Some(dir.join("world_icon.jpeg"))
        .filter(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() <= MAX_ICON_BYTES));
    Some(World { id, name, dir: dir.to_owned(), icon, last_played: modified(&level) })
}

/// `external_servers.txt`: one `index:name:host:port:timestamp` per line. The name may contain
/// `:`, so the fixed fields are taken from the right.
pub fn parse_servers(text: &str) -> Vec<Server> {
    text.lines()
        .filter_map(|line| {
            let (_, rest) = line.trim().split_once(':')?;
            let mut fields = rest.rsplitn(4, ':');
            let _timestamp = fields.next()?;
            let port: u16 = fields.next()?.parse().ok()?;
            let host = fields.next()?.to_owned();
            let name = fields.next()?.to_owned();
            crate::link::is_valid_host(&host).then_some(Server { name, host, port })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_lines() {
        let list = parse_servers(
            "1:SMP:play.example.com:19132:1700000000\n2:a: b:10.0.0.1:19133:0\nbroken\n3:x:h:notaport:0\n",
        );
        assert_eq!(
            list,
            vec![
                Server { name: "SMP".into(), host: "play.example.com".into(), port: 19132 },
                Server { name: "a: b".into(), host: "10.0.0.1".into(), port: 19133 },
            ]
        );
    }

    #[test]
    fn reads_one_players_worlds() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("Users/123/games/com.mojang");
        let w = root.join("minecraftWorlds/abc=");
        fs::create_dir_all(&w).unwrap();
        fs::write(w.join("level.dat"), b"x").unwrap();
        fs::write(w.join("levelname.txt"), "Village\n").unwrap();
        fs::create_dir_all(root.join("minecraftWorlds/not-a-world")).unwrap();
        fs::create_dir_all(d.path().join("Users/Shared/games/com.mojang")).unwrap();
        let data = read_from(d.path());
        assert_eq!(data.root.as_deref(), Some(root.as_path()));
        assert_eq!(data.worlds.len(), 1);
        assert_eq!((data.worlds[0].id.as_str(), data.worlds[0].name.as_str()), ("abc=", "Village"));
        assert!(read_from(&d.path().join("missing")).root.is_none());
    }
}
