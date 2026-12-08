//! Pterodactyl Client API (`https://<panel>/api/client`, Bearer client API key).
//!
//! Pelican Panel (the Pterodactyl fork) keeps the same Client API paths and payloads, so the
//! same client works against both ([`PanelFlavor`] only changes labels and key hints).
//!
//! Security rules applied here:
//! - only `https`/`wss`, except `http`/`ws` to a loopback host when
//!   [`PanelConfig::allow_insecure_localhost`] is set (development panels);
//! - the API key is only ever sent to the panel; signed URLs (downloads/uploads) and the
//!   console websocket go to the node (Wings) with their own short-lived tokens;
//! - signed URLs and tokens are wrapped in [`hermes_core::SecretString`] and stripped from
//!   errors;
//! - every response body is size-limited and remote paths are validated ([`RemotePath`]).

mod client;
mod console;
mod error;
mod models;
mod path;
mod transport;

pub use client::{
    PanelClient, PanelConfig, SERVER_ICON_MAX_BYTES, png_dimensions, validate_api_key, validate_panel_url,
};
pub use console::{ConsoleConfig, ConsoleEvent, ConsoleHandle, ConsoleSender, ConsoleStats, NetworkStats};
pub use error::PanelError;
pub use models::{
    Account, Allocation, Backup, BackupRequest, Database, DatabaseHost, FeatureLimits, FileObject, Limits, Page,
    Pagination, PanelFlavor, PowerSignal, PowerState, ResourceUsage, Resources, Schedule, ScheduleCron, ScheduleTask,
    Server, ServerId, SftpDetails, SignedUrl, Startup, StartupVariable, WebsocketCredentials,
};
pub use path::{RemotePath, validate_file_name};
