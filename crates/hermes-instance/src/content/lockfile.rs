//! `hermes.lock`: generated content index (JSON, `docs/01` §5.4 and §8.1).

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{ContentKind, hash_file, list_content};
use crate::error::Result;

pub const CONTENT_LOCK_FILE: &str = "hermes.lock";
pub const CONTENT_LOCK_SCHEMA_VERSION: u32 = 1;

/// Where a content item came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ContentSource {
    Modrinth {
        project_id: String,
        version_id: String,
    },
    Curseforge {
        project_id: u64,
        file_id: u64,
    },
    Url {
        url: String,
    },
    /// Added by the user (drag and drop, folder) or unknown origin.
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockEntry {
    pub kind: ContentKind,
    /// Relative to `gameDir`, with `/` and **without** the `.disabled` suffix.
    pub path: String,
    pub sha1: String,
    pub sha512: String,
    pub size: u64,
    pub source: ContentSource,
    pub enabled: bool,
    /// `client` / `server` / `both` when known from the platform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentLock {
    pub schema_version: u32,
    #[serde(default)]
    pub entries: Vec<LockEntry>,
}

impl Default for ContentLock {
    fn default() -> Self {
        Self { schema_version: CONTENT_LOCK_SCHEMA_VERSION, entries: Vec::new() }
    }
}

impl ContentLock {
    /// Reads `<instance>/hermes.lock` (missing = empty).
    pub fn load(instance_dir: &Path) -> Result<Self> {
        let path = instance_dir.join(CONTENT_LOCK_FILE);
        if !path.exists() {
            return Ok(Self::default());
        }
        Ok(hermes_store::read_json(&path)?)
    }

    pub fn save(&self, instance_dir: &Path) -> Result<()> {
        hermes_store::write_json(&instance_dir.join(CONTENT_LOCK_FILE), self)?;
        Ok(())
    }

    pub fn get(&self, path: &str) -> Option<&LockEntry> {
        self.entries.iter().find(|e| e.path == path)
    }

    pub fn find_by_sha1(&self, sha1: &str) -> Option<&LockEntry> {
        self.entries.iter().find(|e| e.sha1.eq_ignore_ascii_case(sha1))
    }

    /// Inserts or replaces by `path`.
    pub fn upsert(&mut self, entry: LockEntry) {
        match self.entries.iter_mut().find(|e| e.path == entry.path) {
            Some(e) => *e = entry,
            None => self.entries.push(entry),
        }
    }

    pub fn remove(&mut self, path: &str) -> Option<LockEntry> {
        let pos = self.entries.iter().position(|e| e.path == path)?;
        Some(self.entries.remove(pos))
    }

    /// Rebuilds from disk: files are re-hashed; `source` and `env` are carried over from previous
    /// entries with the same SHA-1 (else [`ContentSource::Local`]). Folders (unpacked packs) are
    /// not indexed.
    pub fn rebuild(game_dir: &Path, previous: &ContentLock) -> Result<Self> {
        let by_sha: HashMap<String, &LockEntry> =
            previous.entries.iter().map(|e| (e.sha1.to_ascii_lowercase(), e)).collect();
        let mut out = Self::default();
        for kind in ContentKind::ALL {
            for item in list_content(game_dir, kind)? {
                if item.is_dir {
                    continue;
                }
                let h = hash_file(&item.path)?;
                let prev = by_sha.get(&h.sha1);
                out.entries.push(LockEntry {
                    kind,
                    path: format!("{}/{}", kind.folder(), item.file_name),
                    sha1: h.sha1,
                    sha512: h.sha512,
                    size: h.size,
                    source: prev.map(|p| p.source.clone()).unwrap_or(ContentSource::Local),
                    enabled: item.enabled,
                    env: prev.and_then(|p| p.env.clone()),
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuild_keeps_source() {
        let d = tempfile::tempdir().unwrap();
        let g = d.path().join(".minecraft");
        std::fs::create_dir_all(g.join("mods")).unwrap();
        std::fs::write(g.join("mods/a.jar"), b"abc").unwrap();
        std::fs::write(g.join("mods/b.jar.disabled"), b"b").unwrap();
        let mut prev = ContentLock::default();
        prev.upsert(LockEntry {
            kind: ContentKind::Mod,
            path: "mods/old-name.jar".into(),
            sha1: "a9993e364706816aba3e25717850c26c9cd0d89d".into(),
            sha512: String::new(),
            size: 3,
            source: ContentSource::Modrinth { project_id: "P".into(), version_id: "V".into() },
            enabled: true,
            env: Some("client".into()),
        });
        let lock = ContentLock::rebuild(&g, &prev).unwrap();
        lock.save(d.path()).unwrap();
        let back = ContentLock::load(d.path()).unwrap();
        assert_eq!(back, lock);
        let a = back.get("mods/a.jar").unwrap();
        assert!(matches!(a.source, ContentSource::Modrinth { .. }));
        let b = back.get("mods/b.jar").unwrap();
        assert!(!b.enabled);
        assert_eq!(b.source, ContentSource::Local);
    }
}
