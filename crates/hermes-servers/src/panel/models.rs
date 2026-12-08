//! Client API payloads. Every field has a default so that small differences between
//! Pterodactyl versions and Pelican do not break decoding.

use std::collections::BTreeMap;
use std::fmt;

use hermes_core::SecretString;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use url::Url;

use super::PanelError;

/// Which panel software (labels and API key hints only: the Client API is the same).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PanelFlavor {
    #[default]
    Pterodactyl,
    Pelican,
}

/// Server identifier: the short `identifier` (`1a7ce997`) or the full UUID.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ServerId(String);

impl ServerId {
    pub fn new(id: impl Into<String>) -> Result<Self, PanelError> {
        let id = id.into();
        validate_id(&id)?;
        Ok(Self(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Ids are interpolated into URL paths: only `[A-Za-z0-9-]`.
pub(crate) fn validate_id(id: &str) -> Result<(), PanelError> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(PanelError::InvalidId(id.chars().take(64).collect()));
    }
    Ok(())
}

impl fmt::Display for ServerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for ServerId {
    type Error = PanelError;
    fn try_from(v: String) -> Result<Self, Self::Error> {
        Self::new(v)
    }
}

impl From<ServerId> for String {
    fn from(v: ServerId) -> Self {
        v.0
    }
}

// ---------------------------------------------------------------------------
// Envelopes: `{"object": "...", "attributes": {...}}` and `{"object": "list", "data": [...]}`.

#[derive(Debug, Deserialize)]
pub(crate) struct Item<T> {
    pub attributes: T,
}

#[derive(Debug, Deserialize)]
pub(crate) struct List<T, M = ListMeta> {
    #[serde(default = "Vec::new")]
    pub data: Vec<Item<T>>,
    #[serde(default)]
    pub meta: Option<M>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ListMeta {
    #[serde(default)]
    pub pagination: Option<Pagination>,
}

/// `{"data": [{"attributes": T}]}` → `Vec<T>` (relationships).
fn de_relationship<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    let list: Option<List<T, serde::de::IgnoredAny>> = Option::deserialize(d)?;
    Ok(list.map(|l| l.data.into_iter().map(|i| i.attributes).collect()).unwrap_or_default())
}

/// `null` → default.
fn de_null_default<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Pagination {
    pub total: u64,
    pub count: u64,
    pub per_page: u64,
    pub current_page: u64,
    pub total_pages: u64,
}

/// One page of a paginated list.
#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Missing when the endpoint is not paginated.
    pub pagination: Option<Pagination>,
}

impl<T> Page<T> {
    pub fn has_next(&self) -> bool {
        self.pagination.as_ref().is_some_and(|p| p.current_page < p.total_pages)
    }
}

// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub id: u64,
    pub admin: bool,
    pub username: String,
    pub email: String,
    pub first_name: String,
    pub last_name: String,
    pub language: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub server_owner: bool,
    /// Short id (8 characters), used in API paths.
    pub identifier: String,
    pub internal_id: Option<u64>,
    pub uuid: String,
    pub name: String,
    pub node: String,
    pub is_node_under_maintenance: bool,
    pub sftp_details: SftpDetails,
    #[serde(deserialize_with = "de_null_default")]
    pub description: String,
    pub limits: Limits,
    pub invocation: String,
    pub docker_image: String,
    #[serde(deserialize_with = "de_null_default")]
    pub egg_features: Vec<String>,
    pub feature_limits: FeatureLimits,
    /// `installing`, `install_failed`, `suspended`, `restoring_backup`... or `None` when normal.
    pub status: Option<String>,
    pub is_suspended: bool,
    pub is_installing: bool,
    pub is_transferring: bool,
    #[serde(skip_serializing)]
    relationships: ServerRelationships,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
struct ServerRelationships {
    #[serde(deserialize_with = "de_relationship")]
    allocations: Vec<Allocation>,
    #[serde(deserialize_with = "de_relationship")]
    variables: Vec<StartupVariable>,
}

impl Server {
    /// Validated id for API calls.
    pub fn id(&self) -> Result<ServerId, PanelError> {
        ServerId::new(self.identifier.clone())
    }

    /// Allocations included with the server (`relationships.allocations`).
    pub fn allocations(&self) -> &[Allocation] {
        &self.relationships.allocations
    }

    /// Startup variables included with the server (`relationships.variables`).
    pub fn variables(&self) -> &[StartupVariable] {
        &self.relationships.variables
    }

    /// Default allocation (`ip:port` players connect to).
    pub fn default_allocation(&self) -> Option<&Allocation> {
        self.allocations().iter().find(|a| a.is_default)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SftpDetails {
    pub ip: String,
    pub port: u16,
}

/// Server limits. `0` means unlimited for memory/disk/cpu; `swap = -1` is unlimited swap.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    /// MiB.
    pub memory: i64,
    /// MiB.
    pub swap: i64,
    /// MiB.
    pub disk: i64,
    pub io: i64,
    /// Percent of one core (`200` = 2 cores).
    pub cpu: i64,
    pub threads: Option<String>,
    pub oom_disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FeatureLimits {
    pub databases: u32,
    pub allocations: u32,
    pub backups: u32,
}

/// Power state reported by Wings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerState {
    #[default]
    Offline,
    Starting,
    Running,
    Stopping,
    #[serde(other)]
    Unknown,
}

impl PowerState {
    pub(crate) fn parse(s: &str) -> Self {
        match s {
            "offline" => Self::Offline,
            "starting" => Self::Starting,
            "running" => Self::Running,
            "stopping" => Self::Stopping,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerSignal {
    Start,
    Stop,
    Restart,
    Kill,
}

impl PowerSignal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Kill => "kill",
        }
    }
}

/// `GET /servers/{id}/resources`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ResourceUsage {
    pub current_state: PowerState,
    pub is_suspended: bool,
    pub resources: Resources,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Resources {
    pub memory_bytes: u64,
    /// Percent of one core.
    pub cpu_absolute: f64,
    pub disk_bytes: u64,
    pub network_rx_bytes: u64,
    pub network_tx_bytes: u64,
    /// Milliseconds.
    pub uptime: u64,
}

/// Entry of a directory listing.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FileObject {
    pub name: String,
    /// `-rw-r--r--`.
    pub mode: String,
    /// `644`.
    pub mode_bits: String,
    pub size: u64,
    pub is_file: bool,
    pub is_symlink: bool,
    pub mimetype: String,
    pub created_at: String,
    pub modified_at: String,
}

impl FileObject {
    pub fn is_directory(&self) -> bool {
        !self.is_file && !self.is_symlink
    }
}

/// Short-lived URL on the node (download/upload). The token inside is a credential.
#[derive(Clone)]
pub struct SignedUrl(pub(crate) SecretString);

impl SignedUrl {
    /// The full URL (contains a token: do not log it).
    pub fn expose(&self) -> &str {
        self.0.expose()
    }
}

impl fmt::Debug for SignedUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SignedUrl(********)")
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct SignedUrlRaw {
    pub url: String,
}

/// `GET /servers/{id}/websocket`.
#[derive(Debug, Clone)]
pub struct WebsocketCredentials {
    pub token: SecretString,
    pub socket: Url,
}

#[derive(Deserialize)]
pub(crate) struct WebsocketRaw {
    pub data: WebsocketRawData,
}

#[derive(Deserialize)]
pub(crate) struct WebsocketRawData {
    pub token: SecretString,
    pub socket: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Backup {
    pub uuid: String,
    pub name: String,
    #[serde(deserialize_with = "de_null_default")]
    pub ignored_files: Vec<String>,
    pub checksum: Option<String>,
    pub bytes: u64,
    pub created_at: String,
    pub completed_at: Option<String>,
    pub is_successful: bool,
    pub is_locked: bool,
}

/// `POST /servers/{id}/backups`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct BackupRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Newline-separated ignore patterns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignored: Option<String>,
    pub is_locked: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Database {
    pub id: String,
    pub host: DatabaseHost,
    pub name: String,
    pub username: String,
    pub connections_from: String,
    pub max_connections: u32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabaseHost {
    pub address: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Schedule {
    pub id: u64,
    pub name: String,
    pub cron: ScheduleCron,
    pub is_active: bool,
    pub is_processing: bool,
    pub only_when_online: bool,
    pub last_run_at: Option<String>,
    pub next_run_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(skip_serializing)]
    relationships: ScheduleRelationships,
}

impl Schedule {
    pub fn tasks(&self) -> &[ScheduleTask] {
        &self.relationships.tasks
    }
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
struct ScheduleRelationships {
    #[serde(deserialize_with = "de_relationship")]
    tasks: Vec<ScheduleTask>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleCron {
    pub day_of_week: String,
    pub day_of_month: String,
    pub month: String,
    pub hour: String,
    pub minute: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleTask {
    pub id: u64,
    pub sequence_id: u32,
    /// `command`, `power` or `backup`.
    pub action: String,
    pub payload: String,
    /// Seconds.
    pub time_offset: u32,
    pub is_queued: bool,
    pub continue_on_failure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Allocation {
    pub id: u64,
    pub ip: String,
    pub ip_alias: Option<String>,
    pub port: u16,
    pub notes: Option<String>,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StartupVariable {
    pub name: String,
    pub description: String,
    pub env_variable: String,
    pub default_value: String,
    pub server_value: Option<String>,
    pub is_editable: bool,
    /// Laravel validation rules (`required|string|max:20`).
    pub rules: String,
}

/// `GET /servers/{id}/startup`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Startup {
    pub variables: Vec<StartupVariable>,
    /// Startup command with variables replaced.
    pub startup_command: String,
    pub raw_startup_command: String,
    /// Display name → image.
    pub docker_images: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct StartupMeta {
    pub startup_command: String,
    pub raw_startup_command: String,
    #[serde(deserialize_with = "de_string_map")]
    pub docker_images: BTreeMap<String, String>,
}

/// PHP encodes an empty map as `[]`: accept any shape, keep only string → string entries.
fn de_string_map<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Object(m) => {
            m.into_iter().filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_owned()))).collect()
        }
        _ => BTreeMap::new(),
    })
}
