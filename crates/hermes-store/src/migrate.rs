//! Versioned TOML file migrations — `docs/01-architecture.md` §8.3.
//!
//! Every file has `schema_version` (integer; missing = 1). A chain of steps where `steps[i]`
//! migrates version `i + 1` to `i + 2`, operating on [`toml::Value`] (not on the current
//! structs, which change over time). The current version is `steps.len() + 1`.
//!
//! Before rewriting a migrated file, a backup is written to `<file>.bak-v<old version>`.
//! A file with a newer version than supported (app downgrade) is opened read-only and never
//! rewritten.

use std::path::{Path, PathBuf};

use hermes_core::{Localize, Message};
use serde::de::DeserializeOwned;

use crate::StoreError;

/// Name of the version field.
pub const SCHEMA_VERSION_KEY: &str = "schema_version";

/// One migration step (`vN → vN+1`).
pub type MigrationFn = fn(toml::Value) -> Result<toml::Value, MigrationError>;

#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error("invalid schema_version: {0}")]
    InvalidVersion(String),
    #[error("migration from version {from} failed: {message}")]
    Step { from: u32, message: String },
    #[error("{path} was written by a newer Hermes version (schema {found}, supported up to {supported})")]
    TooNew { path: PathBuf, found: u32, supported: u32 },
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl MigrationError {
    /// Shorthand for migration step errors.
    pub fn step(from: u32, message: impl Into<String>) -> Self {
        Self::Step { from, message: message.into() }
    }
}

impl Localize for MigrationError {
    fn message(&self) -> Message {
        match self {
            MigrationError::TooNew { path, .. } => {
                Message::new("store-file-too-new").arg("path", path.display().to_string())
            }
            MigrationError::InvalidVersion(_) | MigrationError::Step { .. } => Message::new("store-migration-failed"),
            MigrationError::Store(e) => e.message(),
        }
    }
}

/// Current version for a chain of steps.
pub fn current_version(steps: &[MigrationFn]) -> u32 {
    u32::try_from(steps.len()).unwrap_or(u32::MAX - 1) + 1
}

/// Reads the root `schema_version`. Missing → `Ok(1)`.
pub fn schema_version(value: &toml::Value) -> Result<u32, MigrationError> {
    match value.get(SCHEMA_VERSION_KEY) {
        None => Ok(1),
        Some(toml::Value::Integer(n)) if *n >= 1 => {
            u32::try_from(*n).map_err(|_| MigrationError::InvalidVersion(n.to_string()))
        }
        Some(other) => Err(MigrationError::InvalidVersion(other.to_string())),
    }
}

fn set_schema_version(value: &mut toml::Value, v: u32) -> Result<(), MigrationError> {
    match value {
        toml::Value::Table(t) => {
            t.insert(SCHEMA_VERSION_KEY.to_owned(), toml::Value::Integer(i64::from(v)));
            Ok(())
        }
        _ => Err(MigrationError::InvalidVersion("document root is not a table".into())),
    }
}

/// Applies the required steps (pure function). Returns the migrated value and the source version.
/// Values already at the current version are returned unchanged (idempotent).
pub fn migrate_value(mut value: toml::Value, steps: &[MigrationFn]) -> Result<(toml::Value, u32), MigrationError> {
    let from = schema_version(&value)?;
    let current = current_version(steps);
    if from > current {
        return Err(MigrationError::TooNew { path: PathBuf::new(), found: from, supported: current });
    }
    for v in from..current {
        let step = steps[(v - 1) as usize];
        value = step(value)?;
        set_schema_version(&mut value, v + 1)?;
    }
    if from == current && value.get(SCHEMA_VERSION_KEY).is_none() {
        set_schema_version(&mut value, current)?;
    }
    Ok((value, from))
}

/// Result of [`load_toml_migrated`].
#[derive(Debug)]
pub struct Migrated<T> {
    pub value: T,
    /// Version found on disk.
    pub from_version: u32,
    /// Backup written before migrating, if a migration happened.
    pub backup: Option<PathBuf>,
    /// `true` when the file has a newer version: it must not be rewritten.
    pub read_only: bool,
}

/// Backup path: `<file>.bak-v<version>`.
pub fn backup_path(path: &Path, version: u32) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(format!(".bak-v{version}"));
    PathBuf::from(s)
}

/// Reads a TOML file, migrates it if needed (backup + atomic rewrite) and deserializes it.
///
/// Newer version than supported: tries to deserialize anyway and returns `read_only = true`;
/// if that fails, [`MigrationError::TooNew`].
pub fn load_toml_migrated<T: DeserializeOwned>(
    path: &Path,
    steps: &[MigrationFn],
) -> Result<Migrated<T>, MigrationError> {
    let text = std::fs::read_to_string(path).map_err(|e| StoreError::Io { path: path.to_owned(), source: e })?;
    let toml_err = |e: &dyn std::fmt::Display| StoreError::Toml { path: path.to_owned(), message: e.to_string() };
    let raw: toml::Value = toml::from_str(&text).map_err(|e| toml_err(&e))?;
    let found = schema_version(&raw)?;
    let current = current_version(steps);

    if found > current {
        return match raw.try_into::<T>() {
            Ok(value) => Ok(Migrated { value, from_version: found, backup: None, read_only: true }),
            Err(_) => Err(MigrationError::TooNew { path: path.to_owned(), found, supported: current }),
        };
    }

    let (migrated, from) = migrate_value(raw, steps)?;
    let mut backup = None;
    if from < current {
        let bak = backup_path(path, from);
        crate::write_atomic(&bak, text.as_bytes())?;
        let out = toml::to_string_pretty(&migrated).map_err(|e| toml_err(&e))?;
        crate::write_atomic(path, out.as_bytes())?;
        backup = Some(bak);
    }
    let value = migrated.try_into::<T>().map_err(|e| toml_err(&e))?;
    Ok(Migrated { value, from_version: from, backup, read_only: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v1_to_v2(mut v: toml::Value) -> Result<toml::Value, MigrationError> {
        let t = v.as_table_mut().ok_or_else(|| MigrationError::step(1, "root"))?;
        if let Some(name) = t.remove("title") {
            t.insert("name".into(), name);
        }
        Ok(v)
    }
    fn v2_to_v3(mut v: toml::Value) -> Result<toml::Value, MigrationError> {
        let t = v.as_table_mut().ok_or_else(|| MigrationError::step(2, "root"))?;
        t.entry("tags").or_insert_with(|| toml::Value::Array(vec![]));
        Ok(v)
    }
    const STEPS: &[MigrationFn] = &[v1_to_v2, v2_to_v3];

    #[derive(serde::Deserialize, Debug, PartialEq)]
    struct Doc {
        schema_version: u32,
        name: String,
        tags: Vec<String>,
    }

    #[test]
    fn reads_version() {
        assert_eq!(schema_version(&toml::from_str("a = 1").unwrap()).unwrap(), 1);
        assert_eq!(schema_version(&toml::from_str("schema_version = 4").unwrap()).unwrap(), 4);
        assert!(schema_version(&toml::from_str("schema_version = \"x\"").unwrap()).is_err());
        assert!(schema_version(&toml::from_str("schema_version = 0").unwrap()).is_err());
    }

    #[test]
    fn migrates_file_with_backup_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("instance.toml");
        std::fs::write(&p, "title = \"Test\"\n").unwrap();

        let m: Migrated<Doc> = load_toml_migrated(&p, STEPS).unwrap();
        assert_eq!(m.value, Doc { schema_version: 3, name: "Test".into(), tags: vec![] });
        assert_eq!(m.from_version, 1);
        assert!(!m.read_only);
        let bak = m.backup.unwrap();
        assert_eq!(bak, dir.path().join("instance.toml.bak-v1"));
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "title = \"Test\"\n");

        let again: Migrated<Doc> = load_toml_migrated(&p, STEPS).unwrap();
        assert_eq!(again.value, m.value);
        assert_eq!(again.from_version, 3);
        assert!(again.backup.is_none());
    }

    #[test]
    fn too_new_is_read_only_and_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.toml");
        let text = "schema_version = 9\nname = \"a\"\ntags = []\n";
        std::fs::write(&p, text).unwrap();
        let m: Migrated<Doc> = load_toml_migrated(&p, STEPS).unwrap();
        assert!(m.read_only);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text);

        std::fs::write(&p, "schema_version = 9\nother = 1\n").unwrap();
        assert!(matches!(load_toml_migrated::<Doc>(&p, STEPS), Err(MigrationError::TooNew { found: 9, .. })));
    }
}
