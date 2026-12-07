//! Validation cache in `<data>/java/detected.json`, keyed by binary path + size + mtime.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::probe::ProbeResult;

pub(crate) const CACHE_VERSION: u32 = 1;
/// Entry limit (keeps the file bounded if the user points at many folders).
const MAX_ENTRIES: usize = 512;

/// Identity of a binary: when it changes, Java is validated again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub size: u64,
    pub mtime_secs: u64,
    pub mtime_nanos: u32,
}

impl Fingerprint {
    pub fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(Self { size: meta.len(), mtime_secs: mtime.as_secs(), mtime_nanos: mtime.subsec_nanos() })
    }
}

/// Stored outcome for a binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheEntry {
    pub fingerprint: Fingerprint,
    /// `Ok`: JVM data. `Err`: failure message (the candidate is not run again until it changes).
    pub outcome: Result<ProbeResult, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectCache {
    pub version: u32,
    /// Key: canonical path of the validation binary.
    pub entries: BTreeMap<String, CacheEntry>,
}

impl Default for DetectCache {
    fn default() -> Self {
        Self { version: CACHE_VERSION, entries: BTreeMap::new() }
    }
}

impl DetectCache {
    /// Loads the cache; a missing, corrupt or other-version file yields an empty cache.
    pub fn load(path: &Path) -> Self {
        match hermes_store::read_json::<DetectCache>(path) {
            Ok(c) if c.version == CACHE_VERSION => c,
            _ => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) -> crate::Result<()> {
        hermes_store::write_json(path, self)?;
        Ok(())
    }

    /// Cached outcome, if the binary identity did not change.
    pub fn get(&self, key: &Path, fp: &Fingerprint) -> Option<&Result<ProbeResult, String>> {
        self.entries
            .get(&key.to_string_lossy().into_owned())
            .filter(|e| &e.fingerprint == fp)
            .map(|e| &e.outcome)
    }

    pub fn put(&mut self, key: &Path, fingerprint: Fingerprint, outcome: Result<ProbeResult, String>) {
        if self.entries.len() >= MAX_ENTRIES {
            self.entries.clear();
        }
        self.entries.insert(key.to_string_lossy().into_owned(), CacheEntry { fingerprint, outcome });
    }

    /// Drops entries whose binaries no longer exist.
    pub fn prune(&mut self) {
        self.entries.retain(|k, _| Path::new(k).is_file());
    }
}
