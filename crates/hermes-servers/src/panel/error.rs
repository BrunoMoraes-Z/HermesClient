use std::time::Duration;

use hermes_core::{Localize, Message};

/// Errors of the Pterodactyl/Pelican client.
#[derive(Debug, thiserror::Error)]
pub enum PanelError {
    #[error("invalid panel URL: {0}")]
    InvalidUrl(&'static str),
    #[error("refusing an unencrypted connection to {host} (only allowed for localhost when enabled)")]
    InsecureTransport { host: String },
    #[error("invalid API key format")]
    InvalidApiKey,
    #[error("this is an application API key; the Server Hub needs a client API key")]
    ApplicationApiKey,
    #[error("invalid identifier: {0:?}")]
    InvalidId(String),
    #[error("invalid remote path: {0}")]
    InvalidPath(&'static str),
    #[error("invalid console command (empty, multi-line or too long)")]
    InvalidCommand,
    #[error("the server must be running to receive commands")]
    ServerOffline,
    #[error("the panel rejected the API key (HTTP 401)")]
    Unauthorized,
    #[error("the API key has no permission for this action (HTTP 403)")]
    Forbidden,
    #[error("not found on the panel (HTTP 404)")]
    NotFound,
    #[error("the server is busy or in a conflicting state (HTTP 409){}", fmt_detail(.detail))]
    Conflict { detail: Option<String> },
    #[error("the panel rejected the request (HTTP {status}){}", fmt_detail(.detail))]
    Rejected { status: u16, detail: Option<String> },
    #[error("rate limited by the panel (HTTP 429)")]
    RateLimited { retry_after: Option<Duration> },
    #[error("the panel or node failed (HTTP {status})")]
    ServerError { status: u16 },
    #[error("could not connect to {host}")]
    Connect { host: String },
    #[error("the request timed out")]
    Timeout,
    #[error("request failed: {0}")]
    Request(#[source] reqwest::Error),
    #[error("invalid response from the panel: {0}")]
    Decode(String),
    #[error("response exceeds the {limit} byte limit")]
    TooLarge { limit: u64 },
    #[error("I/O error at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("console websocket error: {0}")]
    Websocket(String),
    #[error("the console rejected the token")]
    ConsoleAuth,
}

fn fmt_detail(d: &Option<String>) -> String {
    d.as_ref().map(|d| format!(": {d}")).unwrap_or_default()
}

impl PanelError {
    pub(crate) fn from_reqwest(e: reqwest::Error) -> Self {
        // Signed URLs carry tokens: never keep the URL in the error.
        let host = e.url().and_then(|u| u.host_str()).map(str::to_owned);
        let e = e.without_url();
        if e.is_timeout() {
            Self::Timeout
        } else if e.is_connect() {
            Self::Connect { host: host.unwrap_or_default() }
        } else {
            Self::Request(e)
        }
    }

    /// Transient errors worth retrying later.
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::RateLimited { .. } | Self::ServerError { .. } | Self::Connect { .. } | Self::Timeout)
    }
}

impl Localize for PanelError {
    fn message(&self) -> Message {
        match self {
            Self::InvalidUrl(_) => Message::new("servers-panel-invalid-url"),
            Self::InsecureTransport { host } => Message::new("servers-panel-insecure").arg("host", host.as_str()),
            Self::InvalidApiKey => Message::new("servers-panel-invalid-key"),
            Self::ApplicationApiKey => Message::new("servers-panel-application-key"),
            Self::InvalidId(_) | Self::InvalidPath(_) => Message::new("servers-panel-invalid-input"),
            Self::InvalidCommand => Message::new("servers-panel-invalid-command"),
            Self::ServerOffline => Message::new("servers-panel-server-offline"),
            Self::Unauthorized => Message::new("servers-panel-unauthorized"),
            Self::Forbidden => Message::new("servers-panel-forbidden"),
            Self::NotFound => Message::new("servers-panel-not-found"),
            Self::Conflict { .. } => Message::new("servers-panel-conflict"),
            Self::Rejected { status, detail } => Message::new("servers-panel-rejected")
                .arg("status", u32::from(*status))
                .arg("detail", detail.clone().unwrap_or_default()),
            Self::RateLimited { retry_after } => {
                Message::new("servers-panel-rate-limited").arg("seconds", retry_after.map_or(0, |d| d.as_secs().max(1)))
            }
            Self::ServerError { status } => {
                Message::new("servers-panel-server-error").arg("status", u32::from(*status))
            }
            Self::Connect { host } => Message::new("servers-panel-connect").arg("host", host.as_str()),
            Self::Timeout => Message::new("servers-panel-timeout"),
            Self::Request(_) => Message::new("servers-panel-request-failed"),
            Self::Decode(_) => Message::new("servers-panel-invalid-response"),
            Self::TooLarge { limit } => Message::new("servers-panel-too-large").arg("limit", *limit),
            Self::Io { path, .. } => Message::new("servers-panel-io").arg("path", path.as_str()),
            Self::Websocket(_) => Message::new("servers-panel-console-error"),
            Self::ConsoleAuth => Message::new("servers-panel-console-auth"),
        }
    }
}
