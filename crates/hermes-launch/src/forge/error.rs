//! Errors of the Forge/NeoForge installer, with localized explanations (`launch-forge-*`).

use std::path::PathBuf;

use hermes_core::{LoaderKind, Localize, Message};
use hermes_meta::MetaError;
use hermes_net::NetError;
use hermes_sandbox::SandboxError;

#[derive(Debug, thiserror::Error)]
pub enum ForgeError {
    /// Forge for Minecraft ≤ 1.5.2 patches `minecraft.jar` directly (jar mod); not supported.
    #[error("Forge for Minecraft {game} is a jar mod (≤ 1.5.2) and is not supported")]
    LegacyJarMod { game: String },
    /// The loader does not exist for this game version (e.g. NeoForge before 1.20.1).
    #[error("{kind} is not available for Minecraft {game}")]
    UnsupportedGameVersion { kind: LoaderKind, game: String },
    /// The loader kind is not Forge-like (Vanilla, Fabric, Quilt).
    #[error("{0} is not installed through a Forge-style installer")]
    NotForgeLike(LoaderKind),
    #[error("installer for {kind} {version} not found on the Maven repository")]
    InstallerNotFound { kind: LoaderKind, version: String },
    /// The installer jar or one of its files is malformed or uses an unknown format.
    #[error("invalid installer ({what}): {detail}")]
    InvalidInstaller { what: String, detail: String },
    /// An installer entry or metadata path tries to escape its directory (zip-slip).
    #[error("unsafe path in installer: {0}")]
    UnsafePath(String),
    #[error("installer entry {name} exceeds the {limit} byte limit")]
    TooLarge { name: String, limit: u64 },
    #[error("hash mismatch for {what}: expected {expected}, got {actual}")]
    HashMismatch {
        what: String,
        expected: String,
        actual: String,
    },
    /// `{KEY}` used by a processor but defined neither in `data` nor as a built-in.
    #[error("processor references unknown data key {0}")]
    MissingData(String),
    #[error("processor jar {0} declares no Main-Class")]
    NoMainClass(String),
    #[error("processor {index} ({jar}) failed with exit code {code:?}: {detail}")]
    ProcessorFailed {
        index: usize,
        jar: String,
        code: Option<i64>,
        detail: String,
    },
    #[error("processor {index} ({jar}) timed out")]
    ProcessorTimeout { index: usize, jar: String },
    #[error("processor {jar} produced {path} with hash {actual}, expected {expected}")]
    ProcessorOutputMismatch {
        jar: String,
        path: PathBuf,
        expected: String,
        actual: String,
    },
    /// A library has no download URL and was neither bundled in the installer nor produced by
    /// a processor.
    #[error("library {0} is missing and has no download URL")]
    MissingLibrary(String),
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Meta(#[from] MetaError),
    #[error(transparent)]
    Sandbox(#[from] SandboxError),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("installation cancelled")]
    Cancelled,
}

pub type Result<T, E = ForgeError> = std::result::Result<T, E>;

impl ForgeError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    pub(crate) fn invalid(what: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::InvalidInstaller {
            what: what.into(),
            detail: detail.into(),
        }
    }
}

impl Localize for ForgeError {
    /// Fluent ids live in `locales/*/hermes-launch.ftl`.
    fn message(&self) -> Message {
        match self {
            Self::LegacyJarMod { game } => {
                Message::new("launch-forge-jar-mod-unsupported").arg("game", game.as_str())
            }
            Self::UnsupportedGameVersion { kind, game } => {
                Message::new("launch-forge-unsupported-game-version")
                    .arg("loader", kind.display_name())
                    .arg("game", game.as_str())
            }
            Self::NotForgeLike(kind) => {
                Message::new("launch-forge-not-forge-like").arg("loader", kind.display_name())
            }
            Self::InstallerNotFound { kind, version } => {
                Message::new("launch-forge-installer-not-found")
                    .arg("loader", kind.display_name())
                    .arg("version", version.as_str())
            }
            Self::InvalidInstaller { what, .. } => {
                Message::new("launch-forge-invalid-installer").arg("what", what.as_str())
            }
            Self::UnsafePath(path) => {
                Message::new("launch-forge-unsafe-installer").arg("path", path.as_str())
            }
            Self::TooLarge { name, .. } => {
                Message::new("launch-forge-unsafe-installer").arg("path", name.as_str())
            }
            Self::HashMismatch { what, .. } => {
                Message::new("launch-forge-integrity-failed").arg("what", what.as_str())
            }
            Self::MissingData(key) => {
                Message::new("launch-forge-invalid-installer").arg("what", key.as_str())
            }
            Self::NoMainClass(jar) => {
                Message::new("launch-forge-invalid-installer").arg("what", jar.as_str())
            }
            Self::ProcessorFailed { jar, .. } => {
                Message::new("launch-forge-processor-failed").arg("processor", jar.as_str())
            }
            Self::ProcessorTimeout { jar, .. } => {
                Message::new("launch-forge-processor-timeout").arg("processor", jar.as_str())
            }
            Self::ProcessorOutputMismatch { jar, .. } => {
                Message::new("launch-forge-processor-output-mismatch")
                    .arg("processor", jar.as_str())
            }
            Self::MissingLibrary(name) => {
                Message::new("launch-forge-missing-library").arg("library", name.as_str())
            }
            Self::Net(e) => e.message(),
            Self::Meta(e) => e.message(),
            Self::Sandbox(e) => e.message(),
            Self::Io { path, .. } => {
                Message::new("launch-forge-disk-error").arg("path", path.display().to_string())
            }
            Self::Cancelled => Message::new("launch-forge-cancelled"),
        }
    }
}

/// Every Fluent id emitted by [`ForgeError`] (checked against the `.ftl` files by a test).
#[cfg(test)]
pub(crate) const EMITTED_IDS: &[&str] = &[
    "launch-forge-jar-mod-unsupported",
    "launch-forge-unsupported-game-version",
    "launch-forge-not-forge-like",
    "launch-forge-installer-not-found",
    "launch-forge-invalid-installer",
    "launch-forge-unsafe-installer",
    "launch-forge-integrity-failed",
    "launch-forge-processor-failed",
    "launch-forge-processor-timeout",
    "launch-forge-processor-output-mismatch",
    "launch-forge-missing-library",
    "launch-forge-disk-error",
    "launch-forge-cancelled",
];
