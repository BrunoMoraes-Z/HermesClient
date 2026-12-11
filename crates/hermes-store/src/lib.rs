//! OS paths, atomic writes, TOML/JSON with migrations, secrets and CAS.
//!
//! Stable public API (other crates depend on it):
//! - [`DataDirs`]: resolves the data root and the layout subfolders (`docs/01-architecture.md` §5.2);
//! - [`write_atomic`], [`read_toml`], [`write_toml`], [`read_json`], [`write_json`].
//!
//! Additional modules:
//! - [`secrets`]: [`SecretStore`] (OS keyring, encrypted vault, in-memory);
//! - [`cas`]: SHA-256 content-addressed store with reflink/hardlink/copy materialization;
//! - [`migrate`]: versioned TOML migrations (`schema_version`);
//! - [`config`]: [`GlobalConfig`] (`config.toml`);
//! - [`location`]: where the data lives (next to the executable by default), the `hermes.toml`
//!   bootstrap file and moving the data to another location.

pub mod cas;
pub mod config;
pub mod location;
pub mod migrate;
pub mod secrets;

pub use cas::{Cas, CasError, MaterializeMethod};
pub use config::{
    AdvancedConfig, BehaviorConfig, FeaturesConfig, GlobalConfig, LibraryConfig, LibraryGroupBy, LibrarySort, LogLevel,
    UpdatesConfig,
};
pub use location::{Bootstrap, Location, Resolved};
pub use migrate::{Migrated, MigrationError, MigrationFn};
pub use secrets::{KeyringStore, MemorySecretStore, SecretError, SecretStore, VaultStore};

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid TOML in {path}: {message}")]
    Toml { path: PathBuf, message: String },
    #[error("invalid JSON in {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("could not determine the user data directory")]
    NoHomeDir,
}

pub type Result<T, E = StoreError> = std::result::Result<T, E>;

impl hermes_core::Localize for StoreError {
    fn message(&self) -> hermes_core::Message {
        use hermes_core::Message;
        match self {
            StoreError::Io { path, .. } => Message::new("store-io-error").arg("path", path.display().to_string()),
            StoreError::Toml { path, .. } | StoreError::Json { path, .. } => {
                Message::new("store-invalid-file").arg("path", path.display().to_string())
            }
            StoreError::NoHomeDir => Message::new("store-no-data-dir"),
        }
    }
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> StoreError + '_ {
    move |source| StoreError::Io { path: path.to_owned(), source }
}

/// Hermes directory layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDirs {
    /// Heavy data (instances, libraries, assets, java). Default: `<exe dir>/data`.
    pub root: PathBuf,
    /// Lightweight configuration. Default: `<exe dir>/config`.
    pub config: PathBuf,
    /// Default: `<exe dir>/cache`.
    pub cache: PathBuf,
}

impl DataDirs {
    /// Folders of this process: `HERMES_DATA_DIR`, the `hermes.toml` bootstrap file, next to the
    /// executable, or the OS folders (see [`location::resolve`], which also reports fallbacks and
    /// migration offers).
    pub fn discover() -> Result<Self> {
        location::resolve(&location::Environment::current()).map(|r| r.dirs)
    }

    /// OS folders (`directories` crate). Windows: `%LOCALAPPDATA%\HermesClient\data`,
    /// `%APPDATA%\HermesClient\config`, `%LOCALAPPDATA%\HermesClient\cache`.
    pub fn system() -> Result<Self> {
        let pd = directories::ProjectDirs::from("", "", "HermesClient").ok_or(StoreError::NoHomeDir)?;
        Ok(Self {
            root: pd.data_local_dir().to_owned(),
            config: pd.config_dir().to_owned(),
            cache: pd.cache_dir().to_owned(),
        })
    }

    /// `<base>/data`, `<base>/config` and `<base>/cache` (next to the executable, custom location).
    pub fn beside(base: impl AsRef<Path>) -> Self {
        let base = base.as_ref();
        Self { root: base.join("data"), config: base.join("config"), cache: base.join("cache") }
    }

    /// Everything under a single root (`HERMES_DATA_DIR`, tests, legacy portable copies).
    pub fn at(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self { config: root.join("config"), cache: root.join("cache"), root }
    }

    pub fn instances(&self) -> PathBuf {
        self.root.join("instances")
    }
    pub fn instance(&self, id: &hermes_core::InstanceId) -> PathBuf {
        self.instances().join(id.as_str())
    }
    pub fn meta(&self) -> PathBuf {
        self.root.join("meta")
    }
    pub fn libraries(&self) -> PathBuf {
        self.root.join("libraries")
    }
    pub fn assets(&self) -> PathBuf {
        self.root.join("assets")
    }
    pub fn versions(&self) -> PathBuf {
        self.root.join("versions")
    }
    pub fn java(&self) -> PathBuf {
        self.root.join("java")
    }
    pub fn store(&self) -> PathBuf {
        self.root.join("store")
    }
    pub fn icons(&self) -> PathBuf {
        self.root.join("icons")
    }
    pub fn themes(&self) -> PathBuf {
        self.config.join("themes")
    }
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }
    pub fn quarantine(&self) -> PathBuf {
        self.root.join("quarantine")
    }
    /// `config.toml` global.
    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.toml")
    }
    /// Encrypted token vault (master key in the OS keyring).
    pub fn secrets_vault(&self) -> PathBuf {
        self.root.join("secrets.vault")
    }
    /// HTTP cache for API responses (`hermes-net`).
    pub fn http_cache(&self) -> PathBuf {
        self.cache.join("http")
    }

    /// Creates the base folders (idempotent).
    pub fn ensure(&self) -> Result<()> {
        for p in [&self.root, &self.config, &self.cache] {
            std::fs::create_dir_all(p).map_err(io_err(p))?;
        }
        for p in [
            self.instances(),
            self.meta(),
            self.libraries(),
            self.assets(),
            self.versions(),
            self.java(),
            self.icons(),
            self.logs(),
        ] {
            std::fs::create_dir_all(&p).map_err(io_err(&p))?;
        }
        Ok(())
    }
}

/// Writes `bytes` to `path` atomically: temp file in the same directory, `fsync` and rename.
/// Never leaves a half-written file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(io_err(dir))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(io_err(dir))?;
    tmp.write_all(bytes).map_err(io_err(path))?;
    tmp.as_file().sync_all().map_err(io_err(path))?;
    tmp.persist(path).map_err(|e| StoreError::Io { path: path.to_owned(), source: e.error })?;
    Ok(())
}

pub fn read_toml<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let text = std::fs::read_to_string(path).map_err(io_err(path))?;
    toml::from_str(&text).map_err(|e| StoreError::Toml { path: path.to_owned(), message: e.to_string() })
}

pub fn write_toml<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let text = toml::to_string_pretty(value)
        .map_err(|e| StoreError::Toml { path: path.to_owned(), message: e.to_string() })?;
    write_atomic(path, text.as_bytes())
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = std::fs::read(path).map_err(io_err(path))?;
    serde_json::from_slice(&bytes).map_err(|e| StoreError::Json { path: path.to_owned(), source: e })
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| StoreError::Json { path: path.to_owned(), source: e })?;
    write_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a/b/c.toml");
        #[derive(Serialize, serde::Deserialize, PartialEq, Debug)]
        struct X {
            n: u32,
        }
        write_toml(&p, &X { n: 7 }).unwrap();
        assert_eq!(read_toml::<X>(&p).unwrap(), X { n: 7 });
        write_toml(&p, &X { n: 8 }).unwrap();
        assert_eq!(read_toml::<X>(&p).unwrap(), X { n: 8 });
    }
}

#[cfg(test)]
mod locale_tests {
    fn ids(ftl: &str) -> Vec<&str> {
        let mut v: Vec<&str> = ftl
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with(' ') && l.contains(" = "))
            .filter_map(|l| l.split(" = ").next())
            .collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn locales_have_the_same_ids_and_cover_emitted_messages() {
        let en = ids(include_str!("../locales/en-US/hermes-store.ftl"));
        let pt = ids(include_str!("../locales/pt-BR/hermes-store.ftl"));
        assert_eq!(en, pt);
        for id in EMITTED {
            assert!(en.contains(id), "missing Fluent id {id}");
        }
    }

    const EMITTED: &[&str] = &[
        "store-io-error",
        "store-invalid-file",
        "store-no-data-dir",
        "store-file-too-new",
        "store-migration-failed",
        "store-secret-keyring-unavailable",
        "store-secret-vault-lost",
        "store-secret-internal",
        "store-cas-integrity",
        "store-cas-missing",
        "store-move-same-location",
        "store-move-nested",
        "store-move-not-empty",
        "store-move-not-writable",
        "store-move-cancelled",
    ];
}
