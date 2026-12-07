use std::path::PathBuf;

use hermes_core::{Localize, Message};
use hermes_net::NetError;
use hermes_store::StoreError;

#[derive(Debug, thiserror::Error)]
pub enum MetaError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("invalid metadata ({what}): {source}")]
    Json {
        what: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("invalid metadata ({what}): {message}")]
    Invalid { what: String, message: String },
    #[error("hash mismatch for {what}: expected {expected}, got {actual}")]
    HashMismatch {
        what: String,
        expected: String,
        actual: String,
    },
    #[error("unknown version: {0}")]
    UnknownVersion(String),
    #[error("circular inheritsFrom chain at: {0}")]
    InheritanceCycle(String),
    #[error("inheritsFrom chain too deep starting at {0}")]
    InheritanceTooDeep(String),
    #[error("invalid library name: {0}")]
    InvalidLibraryName(String),
    #[error("unsafe path in metadata: {0}")]
    UnsafePath(String),
    #[error("no local cache and no network access for {0}")]
    NotCached(String),
    #[error("not supported yet: {0}")]
    Unsupported(String),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub type Result<T, E = MetaError> = std::result::Result<T, E>;

impl MetaError {
    pub(crate) fn json(what: impl Into<String>, source: serde_json::Error) -> Self {
        Self::Json {
            what: what.into(),
            source,
        }
    }
}

impl Localize for MetaError {
    /// Localized explanation for the user. Fluent ids live in `locales/*/hermes-meta.ftl`.
    fn message(&self) -> Message {
        match self {
            Self::Net(_) => Message::new("meta-network-error"),
            Self::Store(_) | Self::Io { .. } => Message::new("meta-disk-error"),
            Self::Json { what, .. } | Self::Invalid { what, .. } => {
                Message::new("meta-invalid-metadata").arg("what", what.as_str())
            }
            Self::HashMismatch { what, .. } => {
                Message::new("meta-hash-mismatch").arg("what", what.as_str())
            }
            Self::UnknownVersion(id) => {
                Message::new("meta-version-not-found").arg("version", id.as_str())
            }
            Self::InheritanceCycle(id) | Self::InheritanceTooDeep(id) => {
                Message::new("meta-inheritance-broken").arg("version", id.as_str())
            }
            Self::InvalidLibraryName(name) => {
                Message::new("meta-invalid-library").arg("library", name.as_str())
            }
            Self::UnsafePath(path) => Message::new("meta-unsafe-path").arg("path", path.as_str()),
            Self::NotCached(_) => Message::new("meta-offline-not-cached"),
            Self::Unsupported(what) => Message::new("meta-unsupported").arg("what", what.as_str()),
        }
    }
}
