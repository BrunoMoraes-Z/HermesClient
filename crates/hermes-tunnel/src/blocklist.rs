//! Persistent list of blocked peers (`blocklist.json`). Blocked peers are refused before the
//! handshake, whatever code they present.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::TunnelError;
use crate::peer::PeerId;

/// Largest blocklist file read (a larger file is not ours: it is ignored).
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedPeer {
    pub id: PeerId,
    /// Nickname the peer used when it was blocked.
    #[serde(default)]
    pub nickname: Option<String>,
    /// Unix time (seconds).
    #[serde(default)]
    pub blocked_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    blocked: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Default)]
pub struct Blocklist {
    path: Option<PathBuf>,
    entries: Vec<BlockedPeer>,
}

impl Blocklist {
    /// In memory only (tests, mock mode).
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Loads `path`. A missing, oversized or unreadable file gives an empty list; invalid
    /// entries are skipped.
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let entries = read_entries(&path).unwrap_or_else(|e| {
            tracing::warn!(path = %path.display(), error = %e, "share world: blocklist unreadable, starting empty");
            Vec::new()
        });
        Self { path: Some(path), entries }
    }

    pub fn entries(&self) -> &[BlockedPeer] {
        &self.entries
    }

    pub fn contains(&self, id: &PeerId) -> bool {
        self.entries.iter().any(|e| &e.id == id)
    }

    /// Adds (or refreshes) an entry and saves. Returns whether the list changed.
    pub fn add(&mut self, peer: BlockedPeer) -> Result<bool, TunnelError> {
        if let Some(existing) = self.entries.iter_mut().find(|e| e.id == peer.id) {
            if existing.nickname.is_none() {
                existing.nickname = peer.nickname;
            }
            return Ok(false);
        }
        if self.entries.len() >= MAX_ENTRIES {
            self.entries.remove(0);
        }
        self.entries.push(peer);
        self.save()?;
        Ok(true)
    }

    /// Removes an entry and saves. Returns whether it was there.
    pub fn remove(&mut self, id: &PeerId) -> Result<bool, TunnelError> {
        let before = self.entries.len();
        self.entries.retain(|e| &e.id != id);
        if self.entries.len() == before {
            return Ok(false);
        }
        self.save()?;
        Ok(true)
    }

    fn save(&self) -> Result<(), TunnelError> {
        let Some(path) = &self.path else { return Ok(()) };
        let file = File { blocked: self.entries.iter().filter_map(|e| serde_json::to_value(e).ok()).collect() };
        hermes_store::write_json(path, &file)?;
        Ok(())
    }
}

fn read_entries(path: &Path) -> std::io::Result<Vec<BlockedPeer>> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    if meta.len() > MAX_FILE_BYTES {
        return Err(std::io::Error::other("blocklist file too large"));
    }
    let text = std::fs::read_to_string(path)?;
    let file: File = serde_json::from_str(&text).map_err(std::io::Error::other)?;
    let mut entries: Vec<BlockedPeer> = Vec::new();
    for value in file.blocked.into_iter().take(MAX_ENTRIES) {
        if let Ok(e) = serde_json::from_value::<BlockedPeer>(value)
            && !entries.iter().any(|x| x.id == e.id)
        {
            entries.push(e);
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(n: u8) -> PeerId {
        PeerId(iroh::SecretKey::from_bytes(&[n; 32]).public())
    }

    #[test]
    fn persists_and_skips_invalid_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("share").join("blocklist.json");
        let mut list = Blocklist::load(&path);
        assert!(list.entries().is_empty());
        assert!(list.add(BlockedPeer { id: peer(1), nickname: Some("Griefer".into()), blocked_at: 10 }).unwrap());
        assert!(!list.add(BlockedPeer { id: peer(1), nickname: None, blocked_at: 11 }).unwrap());
        list.add(BlockedPeer { id: peer(2), nickname: None, blocked_at: 12 }).unwrap();

        let mut raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        raw["blocked"].as_array_mut().unwrap().push(serde_json::json!({"id": "not-a-key"}));
        std::fs::write(&path, raw.to_string()).unwrap();

        let mut again = Blocklist::load(&path);
        assert_eq!(again.entries().len(), 2);
        assert!(again.contains(&peer(1)));
        assert!(again.remove(&peer(1)).unwrap());
        assert!(!again.remove(&peer(1)).unwrap());
        assert!(!Blocklist::load(&path).contains(&peer(1)));
    }

    #[test]
    fn corrupt_file_gives_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blocklist.json");
        std::fs::write(&path, "{not json").unwrap();
        assert!(Blocklist::load(&path).entries().is_empty());
    }
}
