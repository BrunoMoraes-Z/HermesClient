//! Saved Server Hub connections.
//!
//! The list lives in `<data>/server-hub/connections.toml` (versioned with `schema_version`,
//! migrated through `hermes_store::migrate`). Secrets (RCON passwords, panel API keys) never go
//! to that file: they are stored in a [`SecretStore`] (the encrypted vault in the app) under
//! `server-hub:<connection id>:secret`.
//!
//! Every method is synchronous (file and vault I/O): call them from `spawn_blocking` in async
//! code.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use hermes_core::{Localize, Message, SecretString};
use hermes_store::migrate::{self, MigrationError, MigrationFn};
use hermes_store::{DataDirs, SecretError, SecretStore, StoreError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::panel::{PanelError, PanelFlavor, validate_api_key, validate_panel_url};
use crate::rcon::RconConfig;
use crate::scope::NetworkScope;

const MAX_NAME_CHARS: usize = 64;
const MAX_SECRET_BYTES: usize = 4096;

/// Id of a saved connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConnectionId(Uuid);

impl ConnectionId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub fn parse(s: &str) -> Option<Self> {
        Uuid::parse_str(s).ok().map(Self)
    }

    /// Key of the connection's secret in the [`SecretStore`].
    pub fn secret_key(&self) -> String {
        format!("server-hub:{}:secret", self.0)
    }
}

impl Default for ConnectionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ConnectionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// What a connection points at. The secret is stored separately.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ConnectionTarget {
    /// RCON (secret: the password).
    Rcon { host: String, port: u16 },
    /// Pterodactyl/Pelican Client API (secret: the client API key).
    Panel {
        url: String,
        #[serde(default)]
        flavor: PanelFlavor,
        /// Allow `http://` when the panel runs on this machine.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        allow_insecure_localhost: bool,
    },
}

impl ConnectionTarget {
    /// RCON settings for this target (`None` for panels).
    pub fn rcon_config(&self) -> Option<RconConfig> {
        match self {
            Self::Rcon { host, port } => Some(RconConfig::new(host.clone(), *port)),
            Self::Panel { .. } => None,
        }
    }

    /// For the plain-text warning (RCON only; panels always use TLS unless on localhost).
    pub fn network_scope(&self) -> NetworkScope {
        match self {
            Self::Rcon { host, .. } => NetworkScope::of_host(host),
            Self::Panel { url, .. } => url::Url::parse(url)
                .ok()
                .and_then(|u| u.host_str().map(NetworkScope::of_host))
                .unwrap_or(NetworkScope::Unresolved),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedConnection {
    pub id: ConnectionId,
    pub name: String,
    pub target: ConnectionTarget,
}

/// Fields the user edits (create/update).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionDraft {
    pub name: String,
    pub target: ConnectionTarget,
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectionError {
    #[error("connection not found")]
    NotFound,
    #[error("connection name must have 1 to {MAX_NAME_CHARS} characters")]
    InvalidName,
    #[error("invalid host")]
    InvalidHost,
    #[error("invalid port")]
    InvalidPort,
    #[error("the password or API key is empty or too long")]
    InvalidSecret,
    #[error(transparent)]
    Panel(#[from] PanelError),
    #[error("the connections file was written by a newer Hermes version and is read-only")]
    ReadOnly,
    #[error(transparent)]
    Migration(#[from] MigrationError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Secret(#[from] SecretError),
}

impl Localize for ConnectionError {
    fn message(&self) -> Message {
        match self {
            Self::NotFound => Message::new("servers-connection-not-found"),
            Self::InvalidName => Message::new("servers-connection-invalid-name").arg("max", MAX_NAME_CHARS as u64),
            Self::InvalidHost => Message::new("servers-connection-invalid-host"),
            Self::InvalidPort => Message::new("servers-connection-invalid-port"),
            Self::InvalidSecret => Message::new("servers-connection-invalid-secret"),
            Self::Panel(e) => e.message(),
            Self::ReadOnly => Message::new("servers-connection-read-only"),
            Self::Migration(e) => e.message(),
            Self::Store(e) => e.message(),
            Self::Secret(e) => e.message(),
        }
    }
}

/// On-disk document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ConnectionsFile {
    schema_version: u32,
    #[serde(default)]
    connections: Vec<SavedConnection>,
}

struct State {
    list: Vec<SavedConnection>,
    read_only: bool,
}

/// CRUD over saved connections and their secrets.
pub struct ConnectionStore<S: SecretStore> {
    path: PathBuf,
    secrets: S,
    state: Mutex<State>,
}

impl<S: SecretStore> fmt::Debug for ConnectionStore<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionStore").field("path", &self.path).finish_non_exhaustive()
    }
}

impl<S: SecretStore> ConnectionStore<S> {
    /// Steps `v1 → v2`, ... (empty: version 1 is current).
    pub const MIGRATIONS: &'static [MigrationFn] = &[];
    pub const SCHEMA_VERSION: u32 = Self::MIGRATIONS.len() as u32 + 1;

    /// `<data>/server-hub/connections.toml`.
    pub fn default_path(dirs: &DataDirs) -> PathBuf {
        dirs.root.join("server-hub").join("connections.toml")
    }

    /// Loads (and migrates) the file; a missing file is an empty list.
    pub fn open(path: impl Into<PathBuf>, secrets: S) -> Result<Self, ConnectionError> {
        let path = path.into();
        let state = if path.exists() {
            let m = migrate::load_toml_migrated::<ConnectionsFile>(&path, Self::MIGRATIONS)?;
            State { list: m.value.connections, read_only: m.read_only }
        } else {
            State { list: Vec::new(), read_only: false }
        };
        Ok(Self { path, secrets, state: Mutex::new(state) })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        // Writes are atomic and the list is replaced only after a successful save.
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `true` when the file is from a newer version: it can be read but not changed.
    pub fn is_read_only(&self) -> bool {
        self.lock().read_only
    }

    pub fn list(&self) -> Vec<SavedConnection> {
        self.lock().list.clone()
    }

    pub fn get(&self, id: ConnectionId) -> Option<SavedConnection> {
        self.lock().list.iter().find(|c| c.id == id).cloned()
    }

    /// The connection's password/API key.
    pub fn secret(&self, id: ConnectionId) -> Result<Option<SecretString>, ConnectionError> {
        if self.get(id).is_none() {
            return Err(ConnectionError::NotFound);
        }
        Ok(self.secrets.get(&id.secret_key())?)
    }

    pub fn create(&self, draft: ConnectionDraft, secret: &SecretString) -> Result<SavedConnection, ConnectionError> {
        let draft = normalize(draft)?;
        let secret = normalize_secret(&draft.target, secret)?;
        let mut st = self.lock();
        if st.read_only {
            return Err(ConnectionError::ReadOnly);
        }
        let conn = SavedConnection { id: ConnectionId::new(), name: draft.name, target: draft.target };
        // Secret first: a crash in between leaves at most an orphan secret, never a
        // connection without its secret.
        self.secrets.set(&conn.id.secret_key(), &secret)?;
        let mut list = st.list.clone();
        list.push(conn.clone());
        if let Err(e) = self.save(&list) {
            let _ = self.secrets.delete(&conn.id.secret_key());
            return Err(e);
        }
        st.list = list;
        Ok(conn)
    }

    /// Updates name/target; `secret = None` keeps the stored one.
    pub fn update(
        &self,
        id: ConnectionId,
        draft: ConnectionDraft,
        secret: Option<&SecretString>,
    ) -> Result<SavedConnection, ConnectionError> {
        let draft = normalize(draft)?;
        let secret = secret.map(|s| normalize_secret(&draft.target, s)).transpose()?;
        let mut st = self.lock();
        if st.read_only {
            return Err(ConnectionError::ReadOnly);
        }
        let idx = st.list.iter().position(|c| c.id == id).ok_or(ConnectionError::NotFound)?;
        let mut list = st.list.clone();
        list[idx].name = draft.name;
        list[idx].target = draft.target;
        if let Some(s) = &secret {
            self.secrets.set(&id.secret_key(), s)?;
        }
        self.save(&list)?;
        let updated = list[idx].clone();
        st.list = list;
        Ok(updated)
    }

    /// Removes the connection and its secret.
    pub fn delete(&self, id: ConnectionId) -> Result<(), ConnectionError> {
        let mut st = self.lock();
        if st.read_only {
            return Err(ConnectionError::ReadOnly);
        }
        let list: Vec<SavedConnection> = st.list.iter().filter(|c| c.id != id).cloned().collect();
        if list.len() == st.list.len() {
            return Err(ConnectionError::NotFound);
        }
        self.save(&list)?;
        st.list = list;
        // After the file: an orphan secret is harmless, a connection without secret is not.
        self.secrets.delete(&id.secret_key())?;
        Ok(())
    }

    fn save(&self, list: &[SavedConnection]) -> Result<(), ConnectionError> {
        let doc = ConnectionsFile { schema_version: Self::SCHEMA_VERSION, connections: list.to_vec() };
        hermes_store::write_toml(&self.path, &doc)?;
        Ok(())
    }
}

fn normalize(draft: ConnectionDraft) -> Result<ConnectionDraft, ConnectionError> {
    let name = draft.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(ConnectionError::InvalidName);
    }
    let target = match draft.target {
        ConnectionTarget::Rcon { host, port } => {
            let host = host.trim().to_owned();
            if host.is_empty()
                || host.len() > 253
                || host.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@'))
            {
                return Err(ConnectionError::InvalidHost);
            }
            if port == 0 {
                return Err(ConnectionError::InvalidPort);
            }
            ConnectionTarget::Rcon { host, port }
        }
        ConnectionTarget::Panel { url, flavor, allow_insecure_localhost } => {
            let url = validate_panel_url(&url, allow_insecure_localhost)?;
            ConnectionTarget::Panel { url: url.into(), flavor, allow_insecure_localhost }
        }
    };
    Ok(ConnectionDraft { name, target })
}

fn normalize_secret(target: &ConnectionTarget, secret: &SecretString) -> Result<SecretString, ConnectionError> {
    match target {
        ConnectionTarget::Rcon { .. } => {
            // Passwords are taken verbatim (spaces may be intentional).
            let s = secret.expose();
            if s.is_empty() || s.len() > MAX_SECRET_BYTES || s.contains('\0') {
                return Err(ConnectionError::InvalidSecret);
            }
            Ok(secret.clone())
        }
        ConnectionTarget::Panel { .. } => {
            validate_api_key(secret)?;
            Ok(SecretString::new(secret.expose().trim()))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hermes_store::MemorySecretStore;

    use super::*;

    fn rcon(name: &str) -> ConnectionDraft {
        ConnectionDraft {
            name: name.into(),
            target: ConnectionTarget::Rcon { host: " 127.0.0.1 ".into(), port: 25575 },
        }
    }

    #[test]
    fn crud_keeps_secrets_out_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server-hub/connections.toml");
        let secrets = Arc::new(MemorySecretStore::new());
        let store = ConnectionStore::open(&path, secrets.clone()).unwrap();
        assert!(store.list().is_empty());

        let a = store.create(rcon("  Survival "), &SecretString::new("hunter2")).unwrap();
        assert_eq!(a.name, "Survival");
        assert_eq!(a.target, ConnectionTarget::Rcon { host: "127.0.0.1".into(), port: 25575 });
        let panel = ConnectionDraft {
            name: "Panel".into(),
            target: ConnectionTarget::Panel {
                url: "panel.example.com".into(),
                flavor: PanelFlavor::Pelican,
                allow_insecure_localhost: false,
            },
        };
        let b = store.create(panel, &SecretString::new(" ptlc_secretKEY \n")).unwrap();
        assert!(matches!(&b.target, ConnectionTarget::Panel { url, .. } if url == "https://panel.example.com/"));
        assert_eq!(store.secret(b.id).unwrap().unwrap().expose(), "ptlc_secretKEY");

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("schema_version = 1"), "{text}");
        assert!(!text.contains("hunter2") && !text.contains("ptlc_secretKEY"), "{text}");

        // Reopen: same data.
        let store2 = ConnectionStore::open(&path, secrets.clone()).unwrap();
        assert_eq!(store2.list(), store.list());

        let a2 = store2.update(a.id, rcon("Creative"), None).unwrap();
        assert_eq!(a2.name, "Creative");
        assert_eq!(store2.secret(a.id).unwrap().unwrap().expose(), "hunter2");
        store2.update(a.id, rcon("Creative"), Some(&SecretString::new("new"))).unwrap();
        assert_eq!(store2.secret(a.id).unwrap().unwrap().expose(), "new");

        store2.delete(a.id).unwrap();
        assert!(secrets.get(&a.id.secret_key()).unwrap().is_none());
        assert!(matches!(store2.delete(a.id), Err(ConnectionError::NotFound)));
        assert_eq!(store2.list().len(), 1);
    }

    #[test]
    fn validation() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConnectionStore::open(dir.path().join("c.toml"), MemorySecretStore::new()).unwrap();
        let pw = SecretString::new("pw");
        assert!(matches!(store.create(rcon(""), &pw), Err(ConnectionError::InvalidName)));
        let bad_host =
            ConnectionDraft { name: "x".into(), target: ConnectionTarget::Rcon { host: "a b".into(), port: 1 } };
        assert!(matches!(store.create(bad_host, &pw), Err(ConnectionError::InvalidHost)));
        let bad_port =
            ConnectionDraft { name: "x".into(), target: ConnectionTarget::Rcon { host: "h".into(), port: 0 } };
        assert!(matches!(store.create(bad_port, &pw), Err(ConnectionError::InvalidPort)));
        assert!(matches!(store.create(rcon("x"), &SecretString::new("")), Err(ConnectionError::InvalidSecret)));
        let insecure = ConnectionDraft {
            name: "x".into(),
            target: ConnectionTarget::Panel {
                url: "http://panel.example.com".into(),
                flavor: PanelFlavor::Pterodactyl,
                allow_insecure_localhost: true,
            },
        };
        assert!(matches!(
            store.create(insecure, &SecretString::new("ptlc_x")),
            Err(ConnectionError::Panel(PanelError::InsecureTransport { .. }))
        ));
        assert!(store.list().is_empty());
    }

    #[test]
    fn newer_file_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.toml");
        std::fs::write(&path, "schema_version = 99\nconnections = []\n").unwrap();
        let store = ConnectionStore::open(&path, MemorySecretStore::new()).unwrap();
        assert!(store.is_read_only());
        assert!(matches!(store.create(rcon("x"), &SecretString::new("pw")), Err(ConnectionError::ReadOnly)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "schema_version = 99\nconnections = []\n");
    }
}
