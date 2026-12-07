//! Asset index (`assets/indexes/<id>.json`).
//!
//! Layouts (`docs/01-architecture.md` §6.5):
//! - modern: objects used directly from `assets/objects/`;
//! - `virtual: true` (`legacy`, 1.6.x–1.7.2): materialize into `assets/virtual/<id>/<path>`;
//! - `map_to_resources: true` (`pre-1.6`): copy into `<gameDir>/resources/<path>`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{MetaError, Result};
use crate::util::{is_safe_relative_path, is_sha1_hex};

/// Mojang asset object server.
pub const RESOURCES_BASE: &str = "https://resources.download.minecraft.net/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AssetIndex {
    /// Logical path → object.
    pub objects: BTreeMap<String, AssetObject>,
    #[serde(
        default,
        rename = "virtual",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub is_virtual: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub map_to_resources: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetObject {
    pub hash: String,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetLayout {
    /// `${assets_root}` = `assets/`, `${assets_index_name}` = id.
    Modern,
    /// `${game_assets}` = `assets/virtual/<id>`.
    Virtual,
    /// `${game_assets}` = `<gameDir>/resources`.
    MapToResources,
}

impl AssetObject {
    /// `ab/abcdef...` (relative to `assets/objects/` and to the download base).
    pub fn object_path(&self) -> String {
        let prefix = self.hash.get(..2).unwrap_or("");
        format!("{prefix}/{}", self.hash)
    }

    pub fn url(&self) -> String {
        format!("{RESOURCES_BASE}{}", self.object_path())
    }
}

impl AssetIndex {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let index: Self =
            serde_json::from_slice(bytes).map_err(|e| MetaError::json("asset index", e))?;
        index.validate()?;
        Ok(index)
    }

    pub fn layout(&self) -> AssetLayout {
        if self.map_to_resources {
            AssetLayout::MapToResources
        } else if self.is_virtual {
            AssetLayout::Virtual
        } else {
            AssetLayout::Modern
        }
    }

    /// Sum of object sizes (for progress reporting).
    pub fn total_size(&self) -> u64 {
        self.objects.values().map(|o| o.size).sum()
    }

    /// Hashes must be hex SHA-1 and, in layouts that materialize files by logical path,
    /// paths must be relative and safe (no `..`).
    pub fn validate(&self) -> Result<()> {
        let check_paths = self.layout() != AssetLayout::Modern;
        for (path, obj) in &self.objects {
            if !is_sha1_hex(&obj.hash) {
                return Err(MetaError::Invalid {
                    what: "asset index".into(),
                    message: format!("invalid hash for {path}"),
                });
            }
            if check_paths && !is_safe_relative_path(path) {
                return Err(MetaError::UnsafePath(path.clone()));
            }
        }
        Ok(())
    }
}
