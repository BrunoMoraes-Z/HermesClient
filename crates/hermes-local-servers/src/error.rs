//! Errors of this crate. `Display` is technical English; the UI uses [`Localize`].

use std::path::{Path, PathBuf};

use hermes_core::{Localize, Message};

use crate::kind::ServerKind;

#[derive(Debug, thiserror::Error)]
pub enum LocalServerError {
    #[error(transparent)]
    Net(#[from] hermes_net::NetError),
    #[error(transparent)]
    Meta(#[from] hermes_meta::MetaError),
    #[error(transparent)]
    Store(#[from] hermes_store::StoreError),
    #[error(transparent)]
    Java(#[from] hermes_java::JavaError),
    #[error(transparent)]
    Sandbox(#[from] hermes_sandbox::SandboxError),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("server not found: {0}")]
    NotFound(String),
    #[error("invalid server name: {0:?}")]
    InvalidName(String),
    #[error("invalid {what}: {message}")]
    Invalid { what: &'static str, message: String },
    #[error("invalid response from {source_name}: {message}")]
    BadMetadata { source_name: &'static str, message: String },
    #[error("{kind} has no build for Minecraft {game}")]
    UnsupportedVersion { kind: ServerKind, game: String },
    #[error("build {build} of {kind} for Minecraft {game} not found")]
    BuildNotFound { kind: ServerKind, game: String, build: String },
    #[error("Minecraft {game} has no official server jar")]
    NoServerJar { game: String },
    #[error("{url}: content changed since it was first downloaded (pinned SHA-256 {pinned}, got {actual})")]
    PinMismatch { url: String, pinned: String, actual: String },
    #[error("{url}: checksum mismatch (expected {expected}, got {actual})")]
    ChecksumMismatch { url: String, expected: String, actual: String },
    #[error("the server is running")]
    Running,
    #[error("the server is not running")]
    NotRunning,
    #[error("the Minecraft EULA must be accepted before starting this server")]
    EulaNotAccepted,
    #[error("port {port} is already in use")]
    PortInUse { port: u16 },
    #[error("the server is not installed (run the installation first)")]
    NotInstalled,
    #[error("installer failed with exit code {code}")]
    InstallerFailed { code: i64, log_tail: String },
    #[error("no Java {major} runtime available")]
    JavaMissing { major: u32 },
    #[error("unsafe archive entry {0:?}")]
    UnsafeArchive(String),
    #[error("limit exceeded: {0}")]
    LimitExceeded(String),
    #[error("conflict: {0} already exists")]
    AlreadyExists(String),
    #[error("{0} is not supported")]
    Unsupported(String),
    #[error("image rejected: {0}")]
    Image(String),
    #[error("operation cancelled")]
    Cancelled,
    #[error(transparent)]
    Instance(#[from] hermes_instance::InstanceError),
    #[error(transparent)]
    Legacy(#[from] hermes_launch::legacy::LegacyError),
}

pub type Result<T, E = LocalServerError> = std::result::Result<T, E>;

pub(crate) fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> LocalServerError + '_ {
    move |source| LocalServerError::Io { path: path.to_owned(), source }
}

impl LocalServerError {
    pub(crate) fn invalid(what: &'static str, message: impl Into<String>) -> Self {
        Self::Invalid { what, message: message.into() }
    }

    pub(crate) fn bad_meta(source_name: &'static str, message: impl ToString) -> Self {
        Self::BadMetadata { source_name, message: message.to_string() }
    }
}

impl Localize for LocalServerError {
    fn message(&self) -> Message {
        match self {
            Self::Net(e) => e.message(),
            Self::Meta(e) => e.message(),
            Self::Store(e) => e.message(),
            Self::Java(e) => e.message(),
            Self::Sandbox(e) => e.message(),
            Self::Instance(e) => e.message(),
            Self::Legacy(e) => e.message(),
            Self::Io { path, .. } => Message::new("localserver-error-io").arg("path", path.display().to_string()),
            Self::NotFound(id) => Message::new("localserver-error-not-found").arg("id", id.as_str()),
            Self::InvalidName(_) => Message::new("localserver-error-invalid-name"),
            Self::Invalid { what, .. } => Message::new("localserver-error-invalid").arg("what", *what),
            Self::BadMetadata { source_name, .. } => {
                Message::new("localserver-error-bad-metadata").arg("source", *source_name)
            }
            Self::UnsupportedVersion { kind, game } => Message::new("localserver-error-unsupported-version")
                .arg("kind", kind.display_name())
                .arg("game", game.as_str()),
            Self::BuildNotFound { kind, game, build } => Message::new("localserver-error-build-not-found")
                .arg("kind", kind.display_name())
                .arg("game", game.as_str())
                .arg("build", build.as_str()),
            Self::NoServerJar { game } => Message::new("localserver-error-no-server-jar").arg("game", game.as_str()),
            Self::PinMismatch { .. } => Message::new("localserver-error-pin-mismatch"),
            Self::ChecksumMismatch { .. } => Message::new("localserver-error-checksum"),
            Self::Running => Message::new("localserver-error-running"),
            Self::NotRunning => Message::new("localserver-error-not-running"),
            Self::EulaNotAccepted => Message::new("localserver-error-eula"),
            Self::PortInUse { port } => Message::new("localserver-error-port-in-use").arg("port", u32::from(*port)),
            Self::NotInstalled => Message::new("localserver-error-not-installed"),
            Self::InstallerFailed { code, .. } => Message::new("localserver-error-installer").arg("code", *code),
            Self::JavaMissing { major } => Message::new("localserver-error-java-missing").arg("major", *major),
            Self::UnsafeArchive(_) => Message::new("localserver-error-unsafe-archive"),
            Self::LimitExceeded(_) => Message::new("localserver-error-limit"),
            Self::AlreadyExists(name) => Message::new("localserver-error-exists").arg("name", name.as_str()),
            Self::Unsupported(_) => Message::new("localserver-error-unsupported"),
            Self::Image(_) => Message::new("localserver-error-image"),
            Self::Cancelled => Message::new("localserver-error-cancelled"),
        }
    }
}
