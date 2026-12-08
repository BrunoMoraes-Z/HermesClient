//! Local Server Hub preferences (`<data>/server-hub/hub.toml`): never sent to a panel and never
//! containing secrets. Saved connections themselves live in `connections.toml`
//! (`hermes_servers::ConnectionStore`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use hermes_store::DataDirs;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HubPrefs {
    pub schema_version: u32,
    /// Ask before stop, kill, deleting files and restoring backups.
    pub confirm_destructive: bool,
    /// Refresh panel status every 60 s while the Hub is open (never while a game runs).
    pub background_refresh: bool,
    /// RCON connections to public addresses the user accepted (see `logic::acceptance_key`).
    pub accepted_public_rcon: BTreeSet<String>,
    /// Panel servers hidden from the Hub: connection id → server identifiers.
    pub hidden_servers: BTreeMap<String, BTreeSet<String>>,
    /// Local names of panel servers: `"<connection id>/<identifier>"` → name.
    pub aliases: BTreeMap<String, String>,
    /// Last time a console was opened: connection id → Unix seconds.
    pub last_used: BTreeMap<String, i64>,
}

impl Default for HubPrefs {
    fn default() -> Self {
        Self {
            schema_version: 1,
            confirm_destructive: true,
            background_refresh: false,
            accepted_public_rcon: BTreeSet::new(),
            hidden_servers: BTreeMap::new(),
            aliases: BTreeMap::new(),
            last_used: BTreeMap::new(),
        }
    }
}

/// Largest accepted file (it only holds ids and short names).
const MAX_BYTES: u64 = 1024 * 1024;

impl HubPrefs {
    pub fn path(dirs: &DataDirs) -> PathBuf {
        dirs.root.join("server-hub").join("hub.toml")
    }

    /// Loads the file; a missing, oversized or unreadable file gives the defaults (logged).
    pub fn load(path: &Path) -> Self {
        match std::fs::metadata(path) {
            Ok(m) if m.len() > MAX_BYTES => {
                tracing::warn!("server hub preferences are too large; using defaults");
                return Self::default();
            }
            Ok(_) => {}
            Err(_) => return Self::default(),
        }
        match hermes_store::read_toml::<Self>(path) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("could not read the server hub preferences: {e}");
                Self::default()
            }
        }
    }

    pub fn save(&self, path: &Path) {
        if let Err(e) = hermes_store::write_toml(path, self) {
            tracing::warn!("could not save the server hub preferences: {e}");
        }
    }

    pub fn alias_key(connection: &str, server: &str) -> String {
        format!("{connection}/{server}")
    }

    pub fn alias(&self, connection: &str, server: &str) -> Option<&str> {
        self.aliases.get(&Self::alias_key(connection, server)).map(String::as_str)
    }

    /// Sets (or clears, when blank) the local name of a panel server.
    pub fn set_alias(&mut self, connection: &str, server: &str, name: &str) {
        let key = Self::alias_key(connection, server);
        let name = name.trim();
        if name.is_empty() {
            self.aliases.remove(&key);
        } else {
            self.aliases.insert(key, name.chars().take(64).collect());
        }
    }

    pub fn is_hidden(&self, connection: &str, server: &str) -> bool {
        self.hidden_servers.get(connection).is_some_and(|s| s.contains(server))
    }

    pub fn set_hidden(&mut self, connection: &str, server: &str, hidden: bool) {
        let set = self.hidden_servers.entry(connection.to_owned()).or_default();
        if hidden {
            set.insert(server.to_owned());
        } else {
            set.remove(server);
        }
        if set.is_empty() {
            self.hidden_servers.remove(connection);
        }
    }

    /// Forgets everything about a deleted connection.
    pub fn forget(&mut self, connection: &str) {
        self.accepted_public_rcon.retain(|k| !k.starts_with(&format!("{connection}@")));
        self.hidden_servers.remove(connection);
        self.aliases.retain(|k, _| !k.starts_with(&format!("{connection}/")));
        self.last_used.remove(connection);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_roundtrip_and_forget() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server-hub/hub.toml");
        assert_eq!(HubPrefs::load(&path), HubPrefs::default());
        let mut p = HubPrefs::default();
        assert!(p.confirm_destructive && !p.background_refresh);
        p.accepted_public_rcon.insert("c1@host:25575".into());
        p.set_hidden("c1", "abcd1234", true);
        p.set_alias("c1", "abcd1234", "  Survival  ");
        p.last_used.insert("c1".into(), 42);
        p.save(&path);
        let loaded = HubPrefs::load(&path);
        assert_eq!(loaded, p);
        assert_eq!(loaded.alias("c1", "abcd1234"), Some("Survival"));
        assert!(loaded.is_hidden("c1", "abcd1234"));
        p.set_alias("c1", "abcd1234", " ");
        assert_eq!(p.alias("c1", "abcd1234"), None);
        p.forget("c1");
        assert!(p.accepted_public_rcon.is_empty() && p.hidden_servers.is_empty() && p.last_used.is_empty());
    }

    #[test]
    fn broken_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hub.toml");
        std::fs::write(&path, "confirm_destructive = [").unwrap();
        assert_eq!(HubPrefs::load(&path), HubPrefs::default());
        std::fs::write(&path, "background_refresh = true\n").unwrap();
        let p = HubPrefs::load(&path);
        assert!(p.background_refresh && p.confirm_destructive, "missing keys keep their defaults");
    }
}
