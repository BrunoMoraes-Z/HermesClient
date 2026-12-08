//! Errors and warnings of the launch pipeline. Technical English `Display`;
//! user-facing text through [`hermes_core::Localize`] (Fluent ids `launch-*`,
//! wrapped errors delegate to their own crate's ids).

use std::path::PathBuf;

use hermes_core::{LoaderKind, Localize, Message};

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error(transparent)]
    Instance(#[from] hermes_instance::InstanceError),
    #[error(transparent)]
    Meta(#[from] hermes_meta::MetaError),
    #[error(transparent)]
    Net(#[from] hermes_net::NetError),
    #[error(transparent)]
    Java(#[from] hermes_java::JavaError),
    #[error(transparent)]
    Auth(#[from] hermes_auth::AuthError),
    #[error(transparent)]
    Sandbox(#[from] hermes_sandbox::SandboxError),
    #[error(transparent)]
    Store(#[from] hermes_store::StoreError),
    #[error(transparent)]
    Forge(#[from] crate::forge::ForgeError),
    #[error(transparent)]
    Legacy(#[from] crate::legacy::LegacyError),
    /// Loader not installable by this build (Forge/NeoForge without the installer hook).
    #[error("{kind} is not supported yet: {detail}")]
    UnsupportedLoader { kind: LoaderKind, detail: String },
    #[error("instance uses {kind} but no loader version is set")]
    LoaderVersionMissing { kind: LoaderKind },
    #[error("invalid version metadata for {version}: {detail}")]
    InvalidVersion { version: String, detail: String },
    #[error("library {name} has no download URL and is missing at {path}", path = path.display())]
    MissingLibrary { name: String, path: PathBuf },
    #[error("no Java {major} runtime available")]
    JavaNotFound { major: u32 },
    #[error("Java at {path} is version {actual}, the game needs {required}", path = path.display())]
    JavaIncompatible { path: PathBuf, required: u32, actual: u32 },
    /// JDK 24+ outside the data root cannot load `java.security` in the AppContainer
    /// (returned only when the virtual drives are disabled, see `LaunchOptions::virtual_drive`).
    #[error("Java {major} at {path} is outside the Hermes data folder; JDK 24+ only runs sandboxed from a Hermes-managed runtime", path = path.display())]
    JavaOutsideDataRoot { path: PathBuf, major: u32 },
    /// A system Java (outside the data root) could not run in the sandbox even
    /// through its own virtual drive. [`LaunchError::suggested_action`] offers
    /// [`LaunchAction::ImportJava`].
    #[error("Java {major} at {path} cannot run in the sandbox ({stage:?}): {detail}", path = path.display())]
    SystemJavaSandbox { path: PathBuf, major: u32, stage: SystemJavaStage, detail: String },
    #[error("failed to extract natives from {path}: {detail}", path = path.display())]
    Natives { path: PathBuf, detail: String },
    #[error("I/O error at {path}: {source}", path = path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the game command line is too long ({len} characters) for Java {major}")]
    CommandLineTooLong { len: usize, major: u32 },
    #[error("operation cancelled")]
    Cancelled,
}

pub type Result<T, E = LaunchError> = std::result::Result<T, E>;

/// Where running a system Java sandboxed failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemJavaStage {
    /// No drive letter could be mapped to the Java home.
    Drive,
    /// The sandbox refused to start the preflight process.
    Spawn,
    /// The preflight (`-XshowSettings:security:properties -version`) exited with an error,
    /// e.g. `InternalError: Error loading java.security file`.
    Startup,
}

/// Action the UI can offer next to an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchAction {
    /// Copy the system Java at `home` into the Hermes data folder
    /// ([`crate::java::import_system_java`]); the launch then uses the copy.
    ImportJava { home: PathBuf, major: u32 },
}

impl Localize for LaunchAction {
    fn message(&self) -> Message {
        match self {
            Self::ImportJava { major, .. } => Message::new("launch-action-import-java").arg("major", *major),
        }
    }
}

pub(crate) fn io_err(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> LaunchError {
    let path = path.into();
    move |source| LaunchError::Io { path, source }
}

impl LaunchError {
    /// What the UI can offer to fix this error, if anything.
    pub fn suggested_action(&self) -> Option<LaunchAction> {
        match self {
            Self::JavaOutsideDataRoot { path, major } | Self::SystemJavaSandbox { path, major, .. } => {
                Some(LaunchAction::ImportJava { home: path.clone(), major: *major })
            }
            _ => None,
        }
    }

    /// Maps network/Java cancellations to [`LaunchError::Cancelled`].
    pub(crate) fn normalize(self) -> Self {
        match self {
            Self::Net(hermes_net::NetError::Cancelled)
            | Self::Java(hermes_java::JavaError::Cancelled)
            | Self::Legacy(crate::legacy::LegacyError::Cancelled) => Self::Cancelled,
            other => other,
        }
    }
}

impl Localize for LaunchError {
    fn message(&self) -> Message {
        match self {
            Self::Instance(e) => e.message(),
            Self::Meta(e) => e.message(),
            Self::Net(e) => e.message(),
            Self::Java(e) => e.message(),
            Self::Auth(e) => e.message(),
            Self::Sandbox(e) => e.message(),
            Self::Store(e) => e.message(),
            Self::Forge(e) => e.message(),
            Self::Legacy(e) => e.message(),
            Self::UnsupportedLoader { kind, .. } => {
                Message::new("launch-error-unsupported-loader").arg("loader", kind.display_name())
            }
            Self::LoaderVersionMissing { kind } => {
                Message::new("launch-error-loader-version-missing").arg("loader", kind.display_name())
            }
            Self::InvalidVersion { version, .. } => {
                Message::new("launch-error-invalid-version").arg("version", version.as_str())
            }
            Self::MissingLibrary { name, .. } => {
                Message::new("launch-error-missing-library").arg("library", name.as_str())
            }
            Self::JavaNotFound { major } => Message::new("launch-error-java-not-found").arg("major", *major),
            Self::JavaIncompatible { required, actual, .. } => {
                Message::new("launch-error-java-incompatible").arg("required", *required).arg("actual", *actual)
            }
            Self::JavaOutsideDataRoot { major, path } => Message::new("launch-error-java-outside-data-root")
                .arg("major", *major)
                .arg("path", path.display().to_string()),
            Self::SystemJavaSandbox { major, path, .. } => Message::new("launch-error-system-java-sandbox")
                .arg("major", *major)
                .arg("path", path.display().to_string()),
            Self::Natives { .. } => Message::new("launch-error-natives"),
            Self::Io { path, .. } => Message::new("launch-error-io").arg("path", path.display().to_string()),
            Self::CommandLineTooLong { len, .. } => {
                Message::new("launch-error-command-line-too-long").arg("length", *len as u64)
            }
            Self::Cancelled => Message::new("launch-error-cancelled"),
        }
    }
}

/// Non-fatal problems found while preparing a launch (shown in the UI/console).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchWarning {
    /// System Java outside the data root. Sandboxed, JDK ≤ 23 runs from its host
    /// path and JDK 24+ from its own virtual drive (see `hermes-sandbox` README).
    JavaOutsideDataRoot { path: PathBuf, major: u32 },
    /// Java newer than the version requirement.
    JavaNewer { required: u32, actual: u32 },
    /// A JVM argument from the instance settings was removed by the sanitizer.
    JvmArgRemoved(hermes_java::RemovedArg),
    /// Unknown `${placeholder}` kept literally.
    UnknownPlaceholder { name: String },
    /// A library without a published hash was pinned on first download (TOFU).
    LibraryPinned { name: String },
    /// The profile asks for "only listed servers", which this platform cannot enforce yet: the
    /// game runs with the network blocked instead (stricter, never looser).
    ServerListUnavailable,
}

impl LaunchWarning {
    /// Warnings the user should see right away (as a notification), not only in the log.
    pub fn is_notable(&self) -> bool {
        matches!(self, Self::ServerListUnavailable)
    }
}

impl Localize for LaunchWarning {
    fn message(&self) -> Message {
        match self {
            Self::JavaOutsideDataRoot { path, major } => Message::new("launch-warning-java-outside-data-root")
                .arg("major", *major)
                .arg("path", path.display().to_string()),
            Self::JavaNewer { required, actual } => {
                Message::new("launch-warning-java-newer").arg("required", *required).arg("actual", *actual)
            }
            Self::JvmArgRemoved(r) => r.message(),
            Self::UnknownPlaceholder { name } => {
                Message::new("launch-warning-unknown-placeholder").arg("name", name.as_str())
            }
            Self::LibraryPinned { name } => Message::new("launch-warning-library-pinned").arg("library", name.as_str()),
            Self::ServerListUnavailable => Message::new("launch-warning-server-list-unavailable"),
        }
    }
}
