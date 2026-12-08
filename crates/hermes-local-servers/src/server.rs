//! Local server instances on disk: `<data>/servers/<id>/` holds `hermes-server.toml` next to
//! the server's own files (`server.properties`, worlds, `plugins/`, `mods/`, ...).

use std::path::{Path, PathBuf};

use hermes_core::InstanceId;
use hermes_core::instance::JavaMode;
use hermes_instance::Trash;
use hermes_store::DataDirs;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::error::{LocalServerError, Result, io_err};
use crate::kind::ServerKind;

pub const CONFIG_FILE: &str = "hermes-server.toml";
pub const CONFIG_SCHEMA_VERSION: u32 = 1;
pub const NAME_MAX_CHARS: usize = 64;
/// Hermes' own per-server folder (backups, data pack library, logs of installs).
pub const HERMES_DIR: &str = ".hermes";

/// How the server is started once installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum LaunchTarget {
    /// `java <flags> -jar <jar> nogui` (path relative to the server folder).
    Jar { jar: String },
    /// Forge/NeoForge 1.17+: `java <flags> @<args_file> nogui` (the `win_args.txt` /
    /// `unix_args.txt` written by the installer; `user_jvm_args.txt` is ignored, Hermes passes
    /// the memory flags itself).
    ArgsFile { windows: String, unix: String },
}

/// Network isolation of the running server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ServerIsolation {
    /// Job Object only (killed with Hermes, memory limit, accounting). **Default**: an
    /// AppContainer blocks loopback in both directions, so neither the player on this PC nor a
    /// sandboxed Hermes game could join (measured, see `README.md`).
    #[default]
    JobOnly,
    /// AppContainer with `internetClientServer` + `privateNetworkClientServer`. Only remote
    /// players can join (they need a firewall rule for Java); this PC cannot.
    AppContainer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerJava {
    #[serde(default)]
    pub mode: JavaMode,
    /// `JavaMode::Path`: the `java`/`javaw` executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    pub min_memory_mb: u32,
    pub max_memory_mb: u32,
    /// Extra JVM flags (validated with `hermes_java::sanitize_jvm_args` at start).
    #[serde(default)]
    pub extra_args: Vec<String>,
    /// Extra server arguments after `nogui` (e.g. `--forceUpgrade`).
    #[serde(default)]
    pub server_args: Vec<String>,
}

impl Default for ServerJava {
    fn default() -> Self {
        Self {
            mode: JavaMode::Managed,
            path: None,
            min_memory_mb: 1024,
            max_memory_mb: 2048,
            extra_args: Vec::new(),
            server_args: Vec::new(),
        }
    }
}

/// `hermes-server.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerConfig {
    pub schema_version: u32,
    pub id: InstanceId,
    pub name: String,
    pub kind: ServerKind,
    /// Minecraft version id (`1.21.4`, `26.1`).
    pub game_version: String,
    /// Build/loader version (`232` for Paper, `0.16.10` for Fabric, `47.3.0` for Forge...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// Java major the server needs (from the catalog; `None` until installed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java_major: Option<u32>,
    #[serde(default)]
    pub java: ServerJava,
    /// `server-port` mirrored here for listing (the properties file is authoritative).
    pub port: u16,
    #[serde(default)]
    pub isolation: ServerIsolation,
    /// `server-icon.png` present.
    #[serde(default)]
    pub has_icon: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "time::serde::rfc3339::option")]
    pub last_started_at: Option<OffsetDateTime>,
    /// When the user accepted the Minecraft EULA for this server (never set implicitly).
    #[serde(default, skip_serializing_if = "Option::is_none", with = "time::serde::rfc3339::option")]
    pub eula_accepted_at: Option<OffsetDateTime>,
    /// Filled by the installer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<LaunchTarget>,
    /// Seconds to wait after `stop` before killing.
    #[serde(default = "default_stop_timeout")]
    pub stop_timeout_secs: u32,
}

fn default_stop_timeout() -> u32 {
    60
}

impl ServerConfig {
    pub fn is_installed(&self) -> bool {
        self.launch.is_some()
    }
}

/// What to create.
#[derive(Debug, Clone)]
pub struct NewServer {
    pub name: String,
    pub kind: ServerKind,
    pub game_version: String,
    pub build: Option<String>,
    pub port: u16,
    pub java: ServerJava,
}

/// A server folder found by [`ServerRepo::list`].
#[derive(Debug, Clone)]
pub struct ListedServer {
    pub dir: PathBuf,
    /// `Err` when `hermes-server.toml` is unreadable (still listed so the UI can offer repair/delete).
    pub config: std::result::Result<ServerConfig, String>,
}

/// Repository of local servers under `<data>/servers/`.
#[derive(Debug, Clone)]
pub struct ServerRepo {
    root: PathBuf,
    trash: Trash,
}

/// Validates a display name.
pub fn validate_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > NAME_MAX_CHARS || n.chars().any(char::is_control) {
        return Err(LocalServerError::InvalidName(name.to_owned()));
    }
    Ok(n.to_owned())
}

fn random_suffix() -> String {
    const ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let bytes = uuid::Uuid::new_v4().into_bytes();
    bytes.iter().take(4).map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char).collect()
}

impl ServerRepo {
    pub fn new(dirs: &DataDirs) -> Self {
        Self { root: dirs.root.join("servers"), trash: Trash::for_data(dirs) }
    }

    /// Custom root (tests).
    pub fn with_root(root: impl Into<PathBuf>, trash: Trash) -> Self {
        Self { root: root.into(), trash }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn dir(&self, id: &InstanceId) -> PathBuf {
        self.root.join(id.as_str())
    }

    pub fn config_path(&self, id: &InstanceId) -> PathBuf {
        self.dir(id).join(CONFIG_FILE)
    }

    /// Creates the folder and `hermes-server.toml` (nothing is downloaded and the EULA is
    /// **not** accepted; see [`crate::install`] and [`ServerRepo::accept_eula`]).
    pub fn create(&self, new: NewServer) -> Result<ServerConfig> {
        let name = validate_name(&new.name)?;
        if self.find_by_name(&name)?.is_some() {
            return Err(LocalServerError::AlreadyExists(name));
        }
        let id = loop {
            let id = InstanceId::from_name(&name, &random_suffix());
            if !self.dir(&id).exists() {
                break id;
            }
        };
        let cfg = ServerConfig {
            schema_version: CONFIG_SCHEMA_VERSION,
            id: id.clone(),
            name,
            kind: new.kind,
            game_version: new.game_version,
            build: new.build,
            java_major: None,
            java: new.java,
            port: new.port,
            isolation: ServerIsolation::default(),
            has_icon: false,
            created_at: OffsetDateTime::now_utc(),
            last_started_at: None,
            eula_accepted_at: None,
            launch: None,
            stop_timeout_secs: default_stop_timeout(),
        };
        let dir = self.dir(&id);
        std::fs::create_dir_all(&dir).map_err(io_err(&dir))?;
        // Initial properties: only the port (the server fills in the rest on first start).
        let mut props = crate::properties::Properties::new();
        props.set("server-port", &cfg.port.to_string());
        props.save(&dir.join("server.properties"))?;
        self.save(&cfg)?;
        Ok(cfg)
    }

    pub fn load(&self, id: &InstanceId) -> Result<ServerConfig> {
        let path = self.config_path(id);
        if !path.is_file() {
            return Err(LocalServerError::NotFound(id.to_string()));
        }
        let cfg: ServerConfig = hermes_store::read_toml(&path)?;
        if cfg.schema_version > CONFIG_SCHEMA_VERSION {
            return Err(LocalServerError::invalid("hermes-server.toml", "written by a newer Hermes"));
        }
        if cfg.id != *id {
            return Err(LocalServerError::invalid("hermes-server.toml", "id does not match the folder"));
        }
        Ok(cfg)
    }

    pub fn save(&self, cfg: &ServerConfig) -> Result<()> {
        hermes_store::write_toml(&self.config_path(&cfg.id), cfg)?;
        Ok(())
    }

    /// Every folder with a `hermes-server.toml`, sorted by name.
    pub fn list(&self) -> Result<Vec<ListedServer>> {
        let rd = match std::fs::read_dir(&self.root) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err(&self.root)(e)),
        };
        let mut out: Vec<ListedServer> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let id = InstanceId::parse(&name)?;
                e.path()
                    .join(CONFIG_FILE)
                    .is_file()
                    .then(|| ListedServer { dir: e.path(), config: self.load(&id).map_err(|e| e.to_string()) })
            })
            .collect();
        out.sort_by_key(|s| s.config.as_ref().map(|c| c.name.to_lowercase()).unwrap_or_default());
        Ok(out)
    }

    fn find_by_name(&self, name: &str) -> Result<Option<ServerConfig>> {
        Ok(self
            .list()?
            .into_iter()
            .filter_map(|s| s.config.ok())
            .find(|c| c.name.to_lowercase() == name.to_lowercase()))
    }

    /// Renames (display name only; the folder/id is stable).
    pub fn rename(&self, id: &InstanceId, name: &str) -> Result<ServerConfig> {
        let name = validate_name(name)?;
        if let Some(other) = self.find_by_name(&name)?
            && other.id != *id
        {
            return Err(LocalServerError::AlreadyExists(name));
        }
        let mut cfg = self.load(id)?;
        cfg.name = name;
        self.save(&cfg)?;
        Ok(cfg)
    }

    /// Moves the server folder to the launcher trash. Returns the trashed path. Refuses while
    /// the server runs (`running` comes from the process manager).
    pub fn delete(&self, id: &InstanceId, running: bool) -> Result<PathBuf> {
        if running {
            return Err(LocalServerError::Running);
        }
        let dir = self.dir(id);
        if !dir.join(CONFIG_FILE).is_file() {
            return Err(LocalServerError::NotFound(id.to_string()));
        }
        Ok(self.trash.put(&dir)?)
    }

    /// Copies the whole server (worlds, plugins, configs) under a new id/name. The copy's EULA
    /// acceptance is **not** carried over (`eula.txt` is reset to `false`, `eula_accepted_at`
    /// cleared): the user accepts again for the new server.
    pub fn duplicate(&self, id: &InstanceId, new_name: &str, running: bool) -> Result<ServerConfig> {
        if running {
            return Err(LocalServerError::Running);
        }
        let src = self.load(id)?;
        let name = validate_name(new_name)?;
        if self.find_by_name(&name)?.is_some() {
            return Err(LocalServerError::AlreadyExists(name));
        }
        let new_id = loop {
            let id = InstanceId::from_name(&name, &random_suffix());
            if !self.dir(&id).exists() {
                break id;
            }
        };
        let from = self.dir(id);
        let to = self.dir(&new_id);
        copy_dir(&from, &to)?;
        // Session locks belong to the running original.
        for lock in walk_files(&to).into_iter().filter(|p| p.file_name().is_some_and(|n| n == "session.lock")) {
            let _ = std::fs::remove_file(lock);
        }
        crate::eula::revoke_eula(&to)?;
        let cfg = ServerConfig {
            id: new_id,
            name,
            created_at: OffsetDateTime::now_utc(),
            last_started_at: None,
            eula_accepted_at: None,
            ..src
        };
        self.save(&cfg)?;
        Ok(cfg)
    }

    /// Records the user's explicit EULA acceptance: writes `eula=true` and the timestamp.
    pub fn accept_eula(&self, id: &InstanceId) -> Result<ServerConfig> {
        let mut cfg = self.load(id)?;
        let now = OffsetDateTime::now_utc();
        crate::eula::accept_eula(&self.dir(id), now)?;
        cfg.eula_accepted_at = Some(now);
        self.save(&cfg)?;
        Ok(cfg)
    }

    /// Withdraws the acceptance (`eula=false`).
    pub fn revoke_eula(&self, id: &InstanceId) -> Result<ServerConfig> {
        let mut cfg = self.load(id)?;
        crate::eula::revoke_eula(&self.dir(id))?;
        cfg.eula_accepted_at = None;
        self.save(&cfg)?;
        Ok(cfg)
    }

    /// Reads `server.properties`.
    pub fn properties(&self, id: &InstanceId) -> Result<crate::properties::Properties> {
        crate::properties::Properties::load(&self.dir(id).join("server.properties"))
    }

    /// Writes `server.properties` and mirrors `server-port` into the config.
    pub fn save_properties(&self, id: &InstanceId, props: &crate::properties::Properties) -> Result<()> {
        props.save(&self.dir(id).join("server.properties"))?;
        if let Some(port) = props.get("server-port").and_then(|p| p.trim().parse::<u16>().ok()) {
            let mut cfg = self.load(id)?;
            if cfg.port != port {
                cfg.port = port;
                self.save(&cfg)?;
            }
        }
        Ok(())
    }
}

/// Recursive copy (symlinks skipped: never followed out of the server folder).
pub(crate) fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(io_err(to))?;
    for e in std::fs::read_dir(from).map_err(io_err(from))?.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let dest = to.join(e.file_name());
        if ft.is_dir() {
            copy_dir(&e.path(), &dest)?;
        } else if ft.is_file() {
            std::fs::copy(e.path(), &dest).map_err(io_err(&dest))?;
        }
    }
    Ok(())
}

pub(crate) fn walk_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => out.push(e.path()),
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(dir: &Path) -> ServerRepo {
        ServerRepo::with_root(dir.join("servers"), Trash::new(dir.join("trash")))
    }

    fn new(name: &str) -> NewServer {
        NewServer {
            name: name.into(),
            kind: ServerKind::Paper,
            game_version: "1.21.4".into(),
            build: Some("232".into()),
            port: 25565,
            java: ServerJava::default(),
        }
    }

    #[test]
    fn create_list_rename_duplicate_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let r = repo(tmp.path());
        let a = r.create(new("My Server")).unwrap();
        assert!(a.id.as_str().starts_with("my-server-"));
        assert!(a.eula_accepted_at.is_none());
        assert!(!r.dir(&a.id).join("eula.txt").exists(), "never pre-accepted");
        assert_eq!(r.properties(&a.id).unwrap().get("server-port"), Some("25565"));
        assert!(matches!(r.create(new("my server")), Err(LocalServerError::AlreadyExists(_))));
        assert!(r.create(new("  ")).is_err());

        let a = r.accept_eula(&a.id).unwrap();
        assert!(a.eula_accepted_at.is_some());
        assert!(crate::eula::eula_accepted(&r.dir(&a.id)).unwrap());

        std::fs::create_dir_all(r.dir(&a.id).join("world")).unwrap();
        std::fs::write(r.dir(&a.id).join("world/session.lock"), b"x").unwrap();
        std::fs::write(r.dir(&a.id).join("world/level.dat"), b"x").unwrap();
        let b = r.duplicate(&a.id, "Copy", false).unwrap();
        assert_ne!(a.id, b.id);
        assert!(b.eula_accepted_at.is_none());
        assert!(!crate::eula::eula_accepted(&r.dir(&b.id)).unwrap(), "acceptance is not copied");
        assert!(r.dir(&b.id).join("world/level.dat").is_file());
        assert!(!r.dir(&b.id).join("world/session.lock").exists());
        assert_eq!(b.kind, ServerKind::Paper);

        let renamed = r.rename(&b.id, "Renamed").unwrap();
        assert_eq!(renamed.name, "Renamed");
        assert!(matches!(r.rename(&b.id, "My Server"), Err(LocalServerError::AlreadyExists(_))));
        let names: Vec<String> = r.list().unwrap().into_iter().map(|s| s.config.unwrap().name).collect();
        assert_eq!(names, vec!["My Server", "Renamed"]);

        assert!(matches!(r.delete(&a.id, true), Err(LocalServerError::Running)));
        let trashed = r.delete(&a.id, false).unwrap();
        assert!(trashed.starts_with(tmp.path().join("trash")) && trashed.join(CONFIG_FILE).is_file());
        assert_eq!(r.list().unwrap().len(), 1);
    }

    #[test]
    fn properties_port_is_mirrored() {
        let tmp = tempfile::tempdir().unwrap();
        let r = repo(tmp.path());
        let a = r.create(new("S")).unwrap();
        let mut p = r.properties(&a.id).unwrap();
        p.set("server-port", "25570");
        r.save_properties(&a.id, &p).unwrap();
        assert_eq!(r.load(&a.id).unwrap().port, 25570);
    }
}
