//! `servers.dat` (`docs/04` §7.1–7.2): the Multiplayer server list.
//!
//! The whole NBT tree is kept; each [`ServerEntry`] wraps its compound, so unknown fields
//! (`acceptedCodeOfConduct`, future ones) survive the roundtrip.

use std::path::Path;

use base64::Engine;

use crate::error::{InstanceError, Result, io_err};
use crate::lock::ensure_not_running;
use crate::nbt::{self, Compound, List, NbtRoot, Tag};

pub const SERVERS_FILE: &str = "servers.dat";
pub const SERVERS_BACKUP: &str = "servers.dat.hermes-bak";
/// Legit `servers.dat` files are a few KB (+ icons); anything larger is refused.
pub const MAX_SERVERS_DAT: u64 = 32 * 1024 * 1024;

/// Server resource pack policy (`acceptTextures`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TexturePolicy {
    /// Field missing: the game asks.
    Prompt,
    Enabled,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ServerEntry {
    pub tag: Compound,
}

impl ServerEntry {
    pub fn new(name: &str, ip: &str) -> Self {
        let mut tag = Compound::new();
        tag.insert("name", Tag::String(name.into()));
        tag.insert("ip", Tag::String(ip.into()));
        Self { tag }
    }

    pub fn name(&self) -> &str {
        self.tag.get_str("name").unwrap_or("")
    }
    pub fn set_name(&mut self, v: &str) {
        self.tag.insert("name", Tag::String(v.into()));
    }
    pub fn ip(&self) -> &str {
        self.tag.get_str("ip").unwrap_or("")
    }
    pub fn set_ip(&mut self, v: &str) {
        self.tag.insert("ip", Tag::String(v.into()));
    }

    /// PNG icon decoded from Base64 (no `data:` prefix).
    pub fn icon_png(&self) -> Option<Vec<u8>> {
        let b64 = self.tag.get_str("icon")?;
        base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()
    }
    pub fn set_icon_png(&mut self, png: Option<&[u8]>) {
        match png {
            Some(bytes) => {
                self.tag.insert("icon", Tag::String(base64::engine::general_purpose::STANDARD.encode(bytes)))
            }
            None => {
                self.tag.remove("icon");
            }
        }
    }

    pub fn accept_textures(&self) -> TexturePolicy {
        match self.tag.get_byte("acceptTextures") {
            None => TexturePolicy::Prompt,
            Some(0) => TexturePolicy::Disabled,
            Some(_) => TexturePolicy::Enabled,
        }
    }
    pub fn set_accept_textures(&mut self, p: TexturePolicy) {
        match p {
            TexturePolicy::Prompt => {
                self.tag.remove("acceptTextures");
            }
            TexturePolicy::Enabled => self.tag.insert("acceptTextures", Tag::Byte(1)),
            TexturePolicy::Disabled => self.tag.insert("acceptTextures", Tag::Byte(0)),
        }
    }

    pub fn hidden(&self) -> bool {
        self.tag.get_byte("hidden").is_some_and(|b| b != 0)
    }
    pub fn set_hidden(&mut self, hidden: bool) {
        self.tag.insert("hidden", Tag::Byte(i8::from(hidden)));
    }
}

/// Result of [`ServerList::merge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MergeReport {
    /// Servers appended to the list.
    pub added: usize,
    /// Servers skipped because the list already had their address.
    pub duplicates: usize,
}

/// Address used to spot the same server twice: lowercase, default port (`:25565`) and a trailing
/// dot of the host removed (`MC.Example.com.:25565` = `mc.example.com`).
pub fn server_key(ip: &str) -> String {
    let ip = ip.trim().to_ascii_lowercase();
    let ip = ip.strip_suffix(":25565").unwrap_or(&ip);
    ip.trim_end_matches('.').to_owned()
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ServerList {
    /// Root tree (kept for the other fields).
    root: NbtRoot,
    pub servers: Vec<ServerEntry>,
}

impl ServerList {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut root = nbt::read(bytes)?;
        let servers = match root.compound.get("servers") {
            Some(Tag::List(l)) => l
                .items
                .iter()
                .map(|t| match t {
                    Tag::Compound(c) => Ok(ServerEntry { tag: c.clone() }),
                    _ => Err(InstanceError::Nbt("`servers` item is not a compound".into())),
                })
                .collect::<Result<Vec<_>>>()?,
            Some(_) => return Err(InstanceError::Nbt("`servers` is not a list".into())),
            None => Vec::new(),
        };
        // keep the position of `servers` inside the root
        if root.compound.get("servers").is_none() {
            root.compound.insert("servers", Tag::List(List { elem_type: 10, items: vec![] }));
        }
        Ok(Self { root, servers })
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut root = self.root.clone();
        let items = self.servers.iter().map(|s| Tag::Compound(s.tag.clone())).collect();
        root.compound.insert("servers", Tag::List(List { elem_type: 10, items }));
        nbt::write(&root)
    }

    /// Reads a `servers.dat` picked by the user (from another instance, another launcher or a
    /// `.minecraft` folder). The file must exist and stay under [`MAX_SERVERS_DAT`].
    pub fn load_file(path: &Path) -> Result<Self> {
        let len = std::fs::metadata(path).map_err(io_err(path))?.len();
        if len > MAX_SERVERS_DAT {
            return Err(InstanceError::LimitExceeded(format!("servers.dat is {len} bytes")));
        }
        let bytes = std::fs::read(path).map_err(io_err(path))?;
        Self::from_bytes(&bytes)
    }

    /// Appends the servers of `other` whose address is not in the list yet (see [`server_key`]),
    /// keeping their order and every field (icon, resource pack policy, unknown fields). Entries
    /// without an address are ignored.
    pub fn merge(&mut self, other: &ServerList) -> MergeReport {
        let mut seen: std::collections::HashSet<String> = self.servers.iter().map(|s| server_key(s.ip())).collect();
        let mut report = MergeReport::default();
        for entry in &other.servers {
            let key = server_key(entry.ip());
            if key.is_empty() {
                continue;
            }
            if seen.insert(key) {
                self.servers.push(entry.clone());
                report.added += 1;
            } else {
                report.duplicates += 1;
            }
        }
        report
    }

    /// Reads `<gameDir>/servers.dat`; missing = empty list.
    pub fn load(game_dir: &Path) -> Result<Self> {
        let path = game_dir.join(SERVERS_FILE);
        if !path.exists() {
            return Ok(Self::default());
        }
        let len = std::fs::metadata(&path).map_err(io_err(&path))?.len();
        if len > MAX_SERVERS_DAT {
            return Err(InstanceError::LimitExceeded(format!("servers.dat is {len} bytes")));
        }
        let bytes = std::fs::read(&path).map_err(io_err(&path))?;
        Self::from_bytes(&bytes)
    }

    /// Saves with a backup (`servers.dat.hermes-bak`) and an atomic write. Refuses while the game runs.
    pub fn save(&self, instance_dir: &Path, game_dir: &Path) -> Result<()> {
        ensure_not_running(instance_dir)?;
        let path = game_dir.join(SERVERS_FILE);
        if path.exists() {
            let bak = game_dir.join(SERVERS_BACKUP);
            std::fs::copy(&path, &bak).map_err(io_err(&bak))?;
        }
        hermes_store::write_atomic(&path, &self.to_bytes()?)?;
        Ok(())
    }

    pub fn add(&mut self, entry: ServerEntry) {
        self.servers.push(entry);
    }

    pub fn remove(&mut self, index: usize) -> Option<ServerEntry> {
        (index < self.servers.len()).then(|| self.servers.remove(index))
    }

    /// Moves the item from `from` to `to` (order shown in game).
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        if from >= self.servers.len() || to >= self.servers.len() {
            return false;
        }
        let item = self.servers.remove(from);
        self.servers.insert(to, item);
        true
    }

    /// Applies the texture policy to all servers (vulnerability advisory, `docs/02` §6.7).
    pub fn set_accept_textures_all(&mut self, p: TexturePolicy) {
        for s in &mut self.servers {
            s.set_accept_textures(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fixture generated in the test, in the layout the game writes.
    fn fixture() -> Vec<u8> {
        let mut a = Compound::new();
        a.insert("ip", Tag::String("mc.example.com".into()));
        a.insert("name", Tag::String("Example".into()));
        a.insert("icon", Tag::String("iVBORw0KGgo=".into()));
        a.insert("acceptTextures", Tag::Byte(1));
        a.insert("acceptedCodeOfConduct", Tag::Int(123456));
        let mut b = Compound::new();
        b.insert("hidden", Tag::Byte(0));
        b.insert("ip", Tag::String("[::1]:25566".into()));
        b.insert("name", Tag::String("Local".into()));
        let mut root = Compound::new();
        root.insert("servers", Tag::List(List { elem_type: 10, items: vec![Tag::Compound(a), Tag::Compound(b)] }));
        root.insert("futureField", Tag::Long(7));
        nbt::write(&NbtRoot { name: String::new(), compound: root }).unwrap()
    }

    #[test]
    fn roundtrip_preserves_unknown() {
        let bytes = fixture();
        let list = ServerList::from_bytes(&bytes).unwrap();
        assert_eq!(list.servers.len(), 2);
        assert_eq!(list.servers[0].name(), "Example");
        assert_eq!(list.servers[0].accept_textures(), TexturePolicy::Enabled);
        assert_eq!(list.servers[1].accept_textures(), TexturePolicy::Prompt);
        assert_eq!(list.servers[0].icon_png().unwrap()[..4], [0x89, b'P', b'N', b'G']);
        assert_eq!(list.to_bytes().unwrap(), bytes);
    }

    #[test]
    fn crud_and_save() {
        let d = tempfile::tempdir().unwrap();
        let g = d.path().join(".minecraft");
        std::fs::create_dir_all(&g).unwrap();
        std::fs::write(g.join(SERVERS_FILE), fixture()).unwrap();
        let mut list = ServerList::load(&g).unwrap();
        list.add(ServerEntry::new("New", "new.net"));
        assert!(list.move_item(2, 0));
        list.remove(2);
        list.set_accept_textures_all(TexturePolicy::Disabled);
        list.save(d.path(), &g).unwrap();
        assert!(g.join(SERVERS_BACKUP).exists());
        let back = ServerList::load(&g).unwrap();
        let names: Vec<_> = back.servers.iter().map(|s| s.name()).collect();
        assert_eq!(names, ["New", "Example"]);
        assert!(back.servers.iter().all(|s| s.accept_textures() == TexturePolicy::Disabled));
        assert_eq!(back.servers[1].tag.get("acceptedCodeOfConduct"), Some(&Tag::Int(123456)));
        assert_eq!(back.root.compound.get("futureField"), Some(&Tag::Long(7)));

        let _lock = crate::lock::InstanceLock::acquire(d.path()).unwrap();
        assert!(matches!(back.save(d.path(), &g), Err(InstanceError::Running)));
    }

    #[test]
    fn merge_skips_known_addresses() {
        let mut mine = ServerList::default();
        mine.add(ServerEntry::new("Mine", "MC.Example.com:25565"));
        let theirs = ServerList::from_bytes(&fixture()).unwrap();
        let mut extra = theirs.clone();
        extra.add(ServerEntry::new("No address", "  "));
        extra.add(ServerEntry::new("Again", "[::1]:25566"));
        let report = mine.merge(&extra);
        assert_eq!(report, MergeReport { added: 1, duplicates: 2 });
        let names: Vec<_> = mine.servers.iter().map(|s| s.name()).collect();
        assert_eq!(names, ["Mine", "Local"]);
        assert_eq!(server_key("Play.Net.:25565"), "play.net");
        assert_eq!(server_key("play.net:25566"), "play.net:25566");
    }

    #[test]
    fn load_file_reads_a_picked_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("servers.dat_old");
        std::fs::write(&p, fixture()).unwrap();
        assert_eq!(ServerList::load_file(&p).unwrap().servers.len(), 2);
        std::fs::write(&p, b"not nbt").unwrap();
        assert!(ServerList::load_file(&p).is_err());
        assert!(ServerList::load_file(&d.path().join("missing.dat")).is_err());
    }

    #[test]
    fn missing_file_is_empty() {
        let d = tempfile::tempdir().unwrap();
        assert!(ServerList::load(d.path()).unwrap().servers.is_empty());
    }
}
