use std::path::PathBuf;

use hermes_core::{Localize, Message};
use hermes_store::StoreError;

/// Why a display name was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    TooLong,
    ControlChars,
}

/// Errors of `hermes-instance`. Display strings are technical (English); the UI uses
/// [`Localize::message`].
#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("instance not found: {0}")]
    NotFound(String),
    #[error("the instance is running")]
    Running,
    /// Another process holds the file open without delete sharing (on Windows the running game
    /// keeps its loaded mod jars and active resource packs open).
    #[error("{0} is in use by another process")]
    InUse(PathBuf),
    #[error("an instance named \"{0}\" already exists")]
    DuplicateName(String),
    #[error("invalid name: {0:?}")]
    InvalidName(NameProblem),
    #[error("{path} has schema_version {found}, newer than supported ({supported}); read-only")]
    SchemaTooNew { path: PathBuf, found: u32, supported: u32 },
    #[error("invalid instance.toml at {path}: {message}")]
    InvalidConfig { path: PathBuf, message: String },
    #[error("group not found: {0}")]
    GroupNotFound(String),
    #[error("a group named \"{0}\" already exists")]
    DuplicateGroupName(String),
    #[error("the group name has more than {max} characters")]
    GroupNameTooLong { max: usize },
    #[error("conflict: both \"{0}\" and its .disabled variant exist")]
    EnableConflict(PathBuf),
    #[error("invalid zip at {path}: {message}")]
    Zip { path: PathBuf, message: String },
    #[error("limit exceeded: {0}")]
    LimitExceeded(String),
    #[error("invalid NBT: {0}")]
    Nbt(String),
    #[error("options.txt has no `version` field; the game would discard it")]
    OptionsWithoutVersion,
    #[error("image rejected: {0}")]
    Image(String),
    #[error("invalid icon key: {0}")]
    InvalidIconKey(String),
    #[error("invalid path: {0}")]
    InvalidPath(String),
    #[error("ping failed: {0}")]
    Ping(String),
    #[error("timed out")]
    Timeout,
}

impl Localize for InstanceError {
    fn message(&self) -> Message {
        match self {
            Self::NotFound(id) => Message::new("instance-error-not-found").arg("id", id.as_str()),
            Self::Running => Message::new("instance-error-running"),
            Self::DuplicateName(n) => Message::new("instance-error-duplicate-name").arg("name", n.as_str()),
            Self::InvalidName(NameProblem::Empty) => Message::new("instance-error-name-empty"),
            Self::InvalidName(NameProblem::TooLong) => Message::new("instance-error-name-too-long").arg("max", 128u32),
            Self::InvalidName(NameProblem::ControlChars) => Message::new("instance-error-name-control-chars"),
            Self::SchemaTooNew { found, supported, .. } => {
                Message::new("instance-error-schema-too-new").arg("found", *found).arg("supported", *supported)
            }
            Self::InvalidConfig { .. } => Message::new("instance-error-invalid-config"),
            Self::GroupNotFound(g) => Message::new("instance-error-group-not-found").arg("group", g.as_str()),
            Self::DuplicateGroupName(n) => Message::new("instance-error-duplicate-group-name").arg("name", n.as_str()),
            Self::GroupNameTooLong { max } => {
                Message::new("instance-error-group-name-too-long").arg("max", u32::try_from(*max).unwrap_or(u32::MAX))
            }
            Self::InUse(p) => Message::new("instance-error-in-use")
                .arg("file", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
            Self::EnableConflict(p) => Message::new("instance-error-enable-conflict")
                .arg("file", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
            Self::OptionsWithoutVersion => Message::new("instance-error-options-without-version"),
            Self::Image(_) => Message::new("instance-error-image-rejected"),
            Self::Timeout => Message::new("instance-error-timeout"),
            Self::Ping(_) => Message::new("instance-error-ping"),
            Self::Store(_)
            | Self::Io { .. }
            | Self::Zip { .. }
            | Self::LimitExceeded(_)
            | Self::Nbt(_)
            | Self::InvalidIconKey(_)
            | Self::InvalidPath(_) => Message::new("instance-error-internal").arg("detail", self.to_string()),
        }
    }
}

pub type Result<T, E = InstanceError> = std::result::Result<T, E>;

pub(crate) fn io_err(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> InstanceError {
    let path = path.into();
    move |source| if is_in_use(&source) { InstanceError::InUse(path) } else { InstanceError::Io { path, source } }
}

/// Whether the error means another process has the file open (`ERROR_SHARING_VIOLATION`,
/// `ERROR_LOCK_VIOLATION`). Unix lets open files be renamed and deleted, so it never happens there.
pub(crate) fn is_in_use(e: &std::io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33))
}
