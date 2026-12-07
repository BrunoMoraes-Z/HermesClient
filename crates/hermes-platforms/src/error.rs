use hermes_core::jobs::{ErrorAction, UserFacingError};
use hermes_core::{Localize, Message};
use hermes_net::NetError;

use crate::model::{ManualDownload, Platform};
use crate::pack::PackError;

/// Errors from platform clients. `Display` is technical English; user-facing text comes from
/// [`Localize`] (Fluent ids in `locales/*/hermes-platforms.ftl`).
#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error(transparent)]
    Net(#[from] NetError),
    /// Provider disabled (e.g. CurseForge without an API key).
    #[error("{platform} is disabled: {reason}")]
    Disabled { platform: Platform, reason: String },
    #[error("not found on {platform}: {what}")]
    NotFound { platform: Platform, what: String },
    /// Well-formed JSON with unexpected content.
    #[error("invalid response from {platform}: {message}")]
    InvalidResponse { platform: Platform, message: String },
    /// Invalid request from the caller (e.g. missing hash for a lookup).
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// Third-party distribution blocked by the author: the user must download it manually.
    #[error("file {} must be downloaded manually from {}", .0.file_name, .0.page_url)]
    ManualDownload(Box<ManualDownload>),
    #[error(transparent)]
    Pack(#[from] PackError),
}

pub type Result<T, E = PlatformError> = std::result::Result<T, E>;

impl PlatformError {
    /// Server-side 404 (useful for optional lookups).
    pub fn is_not_found(&self) -> bool {
        matches!(self, PlatformError::NotFound { .. } | PlatformError::Net(NetError::Status { status: 404, .. }))
    }

    /// Error ready for the UI, with suggested actions.
    pub fn to_user_error(&self) -> UserFacingError {
        let (title, actions) = match self {
            PlatformError::ManualDownload(m) => ("platforms-manual-download-title", vec![m.to_error_action()]),
            PlatformError::Disabled { .. } => ("platforms-provider-disabled-title", vec![]),
            PlatformError::Pack(_) => ("platforms-pack-invalid-title", vec![]),
            PlatformError::Net(e) if e.is_transient() => ("platforms-error-title", vec![ErrorAction::Retry]),
            _ => ("platforms-error-title", vec![]),
        };
        UserFacingError { title: Message::new(title), message: self.message(), actions, technical: self.to_string() }
    }
}

impl Localize for PlatformError {
    fn message(&self) -> Message {
        match self {
            PlatformError::Net(_) => Message::new("platforms-network-error"),
            PlatformError::Disabled { platform: Platform::CurseForge, .. } => {
                Message::new("platforms-curseforge-key-missing").arg("env", crate::curseforge::API_KEY_ENV)
            }
            PlatformError::Disabled { platform, .. } => {
                Message::new("platforms-provider-disabled").arg("platform", platform.display_name())
            }
            PlatformError::NotFound { platform, what } => {
                Message::new("platforms-not-found").arg("platform", platform.display_name()).arg("what", what.as_str())
            }
            PlatformError::InvalidResponse { platform, .. } => {
                Message::new("platforms-invalid-response").arg("platform", platform.display_name())
            }
            PlatformError::InvalidInput(_) => Message::new("platforms-invalid-input"),
            PlatformError::ManualDownload(m) => Message::new("platforms-manual-download")
                .arg("file", m.file_name.as_str())
                .arg("url", m.page_url.as_str()),
            PlatformError::Pack(e) => e.message(),
        }
    }
}

impl Localize for PackError {
    fn message(&self) -> Message {
        match self {
            PackError::UnsafePath { path, .. } | PackError::Symlink(path) => {
                Message::new("platforms-pack-unsafe-path").arg("path", path.as_str())
            }
            PackError::TooManyEntries { .. } | PackError::TooLarge { .. } => Message::new("platforms-pack-too-large"),
            PackError::UnknownFormat => Message::new("platforms-pack-unknown-format"),
            PackError::Unsupported(what) => Message::new("platforms-pack-unsupported").arg("what", what.as_str()),
            PackError::DisallowedDomain { path, url } => {
                Message::new("platforms-pack-blocked-domain").arg("path", path.as_str()).arg("url", url.as_str())
            }
            PackError::Io { .. } => Message::new("platforms-pack-disk-error"),
            PackError::Zip(_) | PackError::MissingFile { .. } | PackError::InvalidManifest { .. } => {
                Message::new("platforms-pack-invalid")
            }
        }
    }
}
