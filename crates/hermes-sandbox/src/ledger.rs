//! Ledger of ACLs granted to an instance SID, so grants are idempotent and
//! reversible (docs §2.1.5).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::SandboxError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GrantAccess {
    /// Read + execute (list, read, load DLLs).
    ReadOnly,
    /// Read, write, execute and delete ("Modify", without WRITE_DAC/WRITE_OWNER).
    ReadWrite,
    /// Write/create only (no content read).
    WriteOnly,
    /// List + traverse + read attributes of **this directory only** (not
    /// inherited): what `toRealPath()` needs on the ancestors of a granted path
    /// on the virtual drive. Leaks child *names*, not contents.
    ListOnly,
}

/// An ACE granted by Hermes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AclGrant {
    pub path: PathBuf,
    /// SID in string form (`S-1-15-2-...`).
    pub sid: String,
    pub access: GrantAccess,
    /// Whether Hermes also applied a Low integrity label to the path.
    #[serde(default)]
    pub low_label: bool,
}

/// Persisted (JSON) list of grants.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AclLedger {
    pub version: u32,
    pub grants: Vec<AclGrant>,
}

impl AclLedger {
    const VERSION: u32 = 1;
    /// Defensive cap: the file is ours, but it lives on the user's disk.
    const MAX_BYTES: u64 = 4 * 1024 * 1024;

    pub fn load(path: &Path) -> Result<Self, SandboxError> {
        match std::fs::metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self { version: Self::VERSION, grants: vec![] });
            }
            Err(e) => return Err(e.into()),
            Ok(m) if m.len() > Self::MAX_BYTES => {
                return Err(SandboxError::InvalidPlan(format!("ACL ledger too large: {}", path.display())));
            }
            Ok(_) => {}
        }
        let bytes = std::fs::read(path)?;
        serde_json::from_slice(&bytes)
            .map_err(|e| SandboxError::InvalidPlan(format!("corrupt ACL ledger ({}): {e}", path.display())))
    }

    pub fn save(&self, path: &Path) -> Result<(), SandboxError> {
        let json = serde_json::to_vec_pretty(self).map_err(|e| SandboxError::Io(std::io::Error::other(e)))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Appends without duplicates (same path + SID + access).
    pub fn merge(&mut self, new: &[AclGrant]) {
        self.version = Self::VERSION;
        for g in new {
            if let Some(existing) =
                self.grants.iter_mut().find(|e| e.path == g.path && e.sid == g.sid && e.access == g.access)
            {
                existing.low_label |= g.low_label;
            } else {
                self.grants.push(g.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_is_idempotent_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("acl.json");
        let g = AclGrant {
            path: "C:/x".into(),
            sid: "S-1-15-2-1".into(),
            access: GrantAccess::ReadWrite,
            low_label: false,
        };
        let mut l = AclLedger::load(&file).unwrap();
        l.merge(std::slice::from_ref(&g));
        l.merge(&[AclGrant { low_label: true, ..g.clone() }]);
        assert_eq!(l.grants.len(), 1);
        assert!(l.grants[0].low_label);
        l.save(&file).unwrap();
        assert_eq!(AclLedger::load(&file).unwrap(), l);
    }
}
