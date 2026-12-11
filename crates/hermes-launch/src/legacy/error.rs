//! Errors of the legacy support (jar mods, Forge ≤ 1.5.2, FML runtime files, Technic packs),
//! with localized explanations (`launch-legacy-*`).

use std::path::PathBuf;

use hermes_core::{Localize, Message};
use hermes_net::NetError;

#[derive(Debug, thiserror::Error)]
pub enum LegacyError {
    /// A jar mod listed in the instance does not exist.
    #[error("jar mod {} not found", path.display())]
    JarModMissing { path: PathBuf },
    /// A jar mod path is absolute or escapes the instance folder.
    #[error("jar mod path {path} is not inside the instance folder")]
    JarModUnsafePath { path: String },
    #[error("jar mod {} has SHA-1 {actual}, expected {expected}", path.display())]
    JarModHashMismatch { path: PathBuf, expected: String, actual: String },
    /// A zip/jar could not be read or contains unsafe entries.
    #[error("invalid archive {}: {detail}", path.display())]
    InvalidArchive { path: PathBuf, detail: String },
    #[error("archive {} exceeds the {limit} limit ({what})", path.display())]
    TooLarge { path: PathBuf, what: &'static str, limit: u64 },
    /// No jar-mod Forge artifact (`-universal.zip`/`-client.zip`) exists for this version.
    #[error("Forge {version} for Minecraft {game} was not found on the Forge Maven repository")]
    ForgeNotFound { game: String, version: String },
    /// Early Forge for 1.2.x does not bundle ModLoader and no jar mod provides it.
    #[error("Forge {version} for Minecraft {game} requires ModLoader, which is not installed")]
    ModLoaderRequired { game: String, version: String },
    /// FML asks for a runtime file Hermes has no verified source for.
    #[error("FML runtime file {file} has no verified download source")]
    FmlLibraryUnavailable { file: String },
    /// A Technic pack could not be interpreted.
    #[error("invalid Technic pack: {detail}")]
    TechnicInvalid { detail: String },
    /// No archived ModLoaderMP build exists for this Minecraft version.
    #[error("no archived ModLoaderMP build for Minecraft {game}")]
    ModLoaderMpUnavailable { game: String },
    /// A MultiMC/Prism instance export could not be interpreted.
    #[error("invalid MultiMC/Prism instance export: {detail}")]
    MmcInvalid { detail: String },
    /// A MultiMC/Prism instance folder could not be interpreted.
    #[error("invalid MultiMC/Prism instance folder: {detail}")]
    MmcFolderInvalid { detail: String },
    /// No MultiMC/Prism instance was found in the folder the user picked.
    #[error("no MultiMC/Prism instances in {}", path.display())]
    MmcNoInstances { path: PathBuf },
    #[error(transparent)]
    Net(#[from] NetError),
    #[error("I/O error at {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("operation cancelled")]
    Cancelled,
}

pub type Result<T, E = LegacyError> = std::result::Result<T, E>;

pub(crate) fn io_err(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> LegacyError {
    let path = path.into();
    move |source| LegacyError::Io { path, source }
}

pub(crate) fn net_err(e: NetError) -> LegacyError {
    match e {
        NetError::Cancelled => LegacyError::Cancelled,
        other => LegacyError::Net(other),
    }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

impl Localize for LegacyError {
    fn message(&self) -> Message {
        match self {
            Self::JarModMissing { path } => Message::new("launch-legacy-jar-mod-missing").arg("file", file_name(path)),
            Self::JarModUnsafePath { path } => Message::new("launch-legacy-jar-mod-unsafe").arg("file", path.as_str()),
            Self::JarModHashMismatch { path, .. } => {
                Message::new("launch-legacy-jar-mod-integrity").arg("file", file_name(path))
            }
            Self::InvalidArchive { path, .. } => {
                Message::new("launch-legacy-invalid-archive").arg("file", file_name(path))
            }
            Self::TooLarge { path, .. } => Message::new("launch-legacy-archive-too-large").arg("file", file_name(path)),
            Self::ForgeNotFound { game, version } => Message::new("launch-legacy-forge-not-found")
                .arg("game", game.as_str())
                .arg("version", version.as_str()),
            Self::ModLoaderRequired { game, version } => Message::new("launch-legacy-modloader-required")
                .arg("game", game.as_str())
                .arg("version", version.as_str()),
            Self::FmlLibraryUnavailable { file } => {
                Message::new("launch-legacy-fml-library-unavailable").arg("file", file.as_str())
            }
            Self::TechnicInvalid { .. } => Message::new("launch-legacy-technic-invalid"),
            Self::ModLoaderMpUnavailable { game } => {
                Message::new("launch-legacy-modloadermp-unavailable").arg("game", game.as_str())
            }
            Self::MmcInvalid { .. } => Message::new("launch-legacy-mmc-invalid"),
            Self::MmcFolderInvalid { .. } => Message::new("launch-legacy-mmc-folder-invalid"),
            Self::MmcNoInstances { path } => {
                Message::new("launch-legacy-mmc-no-instances").arg("path", path.display().to_string())
            }
            Self::Net(e) => e.message(),
            Self::Io { path, .. } => Message::new("launch-legacy-io").arg("path", path.display().to_string()),
            Self::Cancelled => Message::new("launch-legacy-cancelled"),
        }
    }
}

/// Fluent ids emitted by [`LegacyError`] (checked against the locales by the tests).
pub const EMITTED_IDS: &[&str] = &[
    "launch-legacy-jar-mod-missing",
    "launch-legacy-jar-mod-unsafe",
    "launch-legacy-jar-mod-integrity",
    "launch-legacy-invalid-archive",
    "launch-legacy-archive-too-large",
    "launch-legacy-forge-not-found",
    "launch-legacy-modloader-required",
    "launch-legacy-fml-library-unavailable",
    "launch-legacy-technic-invalid",
    "launch-legacy-modloadermp-unavailable",
    "launch-legacy-mmc-invalid",
    "launch-legacy-mmc-folder-invalid",
    "launch-legacy-mmc-no-instances",
    "launch-legacy-io",
    "launch-legacy-cancelled",
];
