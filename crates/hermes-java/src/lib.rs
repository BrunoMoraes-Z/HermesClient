//! Java runtime discovery, validation and installation (see `docs/04-java-and-instances.md`, part A).
//!
//! Public API overview:
//! - **Model:** [`JavaInstall`], [`JavaSource`], [`Arch`], [`VmKind`], [`OsKind`], [`parse_major`].
//! - **Discovery:** [`DiscoverOptions`] + [`discover_candidates`] (cheap scan) and
//!   [`detect_installs`] (validation by running Java, cached in `<data>/java/detected.json`).
//! - **Validation:** [`read_release`]/[`parse_release`] (the `release` file), [`probe_java`] and
//!   [`parse_show_settings`] (`java -XshowSettings:properties -version`).
//! - **Selection:** [`select_for`], [`check_compatibility`], [`required_major`], [`requires_java8_only`].
//! - **Managed download:** [`RuntimeInstaller`] (Mojang with Adoptium fallback, or a chosen distribution)
//!   and safe extraction.
//! - **Import:** [`import_runtime`] copies a system Java into `<data>/java/imported-<vendor>-<major>-<arch>/`
//!   with a SHA-256 manifest ([`ImportManifest`], [`verify_import`]), so it runs from inside the data root.
//! - **Arguments:** [`memory_flags`], [`gc_flags`], [`recommend_memory`], [`system_ram_mb`],
//!   [`validate_memory`].
//! - **Flags:** [`validate_jvm_args`], [`parse_jvm_errors`], [`sanitize_jvm_args`], [`find_conflicts`].
//!
//! This crate never builds user-facing text: problems are typed enums implementing
//! [`hermes_core::Localize`]; the Fluent resources live in `locales/<locale>/hermes-java.ftl`.

mod args;
mod cache;
mod discover;
mod extract;
mod flags;
mod import;
mod model;
mod probe;
#[cfg(windows)]
mod registry;
mod release;
mod runtime;
mod select;

use std::path::PathBuf;

pub use args::{
    DEFAULT_PERMGEN_MB, GcFlags, GcNote, MemoryIssue, MemoryIssueKind, Severity, default_min_memory, gc_flags,
    gc_flags_for, memory_flags, recommend_memory, system_ram_mb, validate_memory,
};
pub use cache::{CacheEntry, DetectCache, Fingerprint};
pub use discover::{
    Candidate, DiscoverOptions, dedupe_installs, detect_installs, discover_candidates, parse_java_home_v,
};
pub use extract::{ExtractLimits, ExtractStats, extract_tar_gz, extract_zip, safe_relative_path};
pub use flags::{
    ConflictKind, FlagConflict, FlagProblem, InvalidFlag, RemovalReason, RemovedArg, SanitizeReport, find_conflicts,
    parse_jvm_errors, sanitize_jvm_args, validate_jvm_args,
};
pub use import::{
    IMPORT_MANIFEST_FILE, IMPORT_MAX_BYTES, IMPORT_MAX_FILES, ImportManifest, ImportNotice, ImportedFile,
    import_dir_name, import_runtime, read_import_manifest, vendor_slug, verify_import,
};
pub use model::{Arch, JavaInstall, JavaSource, OsKind, VmKind, launch_binary_for, parse_major, probe_binary_for};
pub use probe::{PROBE_TIMEOUT, ProbeResult, parse_properties, parse_show_settings, probe_java};
pub use release::{ReleaseInfo, parse_release, read_release};
pub use runtime::{
    ADOPTIUM_API, AZUL_API, InstalledRuntime, MOJANG_RUNTIME_INDEX, ProviderUrls, RuntimeInstaller, RuntimeMeta,
    RuntimeProvider, RuntimeRequest, list_managed, list_managed_preferred, locate_java_home, mojang_platform,
};
pub use select::{
    CompatIssue, Compatibility, SelectPrefs, check_compatibility, no_java_message, required_major, requires_java8_only,
    select_for,
};

/// Fluent resources shipped by this crate (`hermes-app` loads them).
pub const FTL_EN_US: &str = include_str!("../locales/en-US/hermes-java.ftl");
pub const FTL_PT_BR: &str = include_str!("../locales/pt-BR/hermes-java.ftl");

/// Technical errors of this crate (English; the UI maps them via [`hermes_core::Localize`]).
#[derive(Debug, thiserror::Error)]
pub enum JavaError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not run {path}: {source}")]
    Spawn {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Java at {path} did not respond within {secs} s")]
    Timeout { path: PathBuf, secs: u64 },
    #[error("unexpected output from {path}: {reason}")]
    BadOutput { path: PathBuf, reason: String },
    #[error(transparent)]
    Net(#[from] hermes_net::NetError),
    #[error(transparent)]
    Store(#[from] hermes_store::StoreError),
    #[error("unsafe path in package: {0}")]
    UnsafePath(String),
    #[error("package exceeds limit: {0}")]
    LimitExceeded(String),
    #[error("invalid archive: {0}")]
    Archive(String),
    #[error("invalid runtime manifest: {0}")]
    Manifest(String),
    #[error("no Java {major} runtime available for {platform}")]
    NoRuntime { major: u32, platform: String },
    #[error("operation cancelled")]
    Cancelled,
}

impl hermes_core::Localize for JavaError {
    fn message(&self) -> hermes_core::Message {
        use hermes_core::Message;
        match self {
            JavaError::Timeout { path, secs } => {
                Message::new("java-error-timeout").arg("path", path.display().to_string()).arg("secs", *secs)
            }
            JavaError::Spawn { path, .. } | JavaError::BadOutput { path, .. } => {
                Message::new("java-error-not-runnable").arg("path", path.display().to_string())
            }
            JavaError::Net(_) => Message::new("java-error-network"),
            JavaError::UnsafePath(_) | JavaError::LimitExceeded(_) | JavaError::Archive(_) | JavaError::Manifest(_) => {
                Message::new("java-error-bad-package")
            }
            JavaError::NoRuntime { major, platform } => {
                Message::new("java-error-no-runtime").arg("major", *major).arg("platform", platform.as_str())
            }
            JavaError::Cancelled => Message::new("java-error-cancelled"),
            JavaError::Io { .. } | JavaError::Store(_) => Message::new("java-error-io"),
        }
    }
}

pub type Result<T, E = JavaError> = std::result::Result<T, E>;

pub(crate) fn io_err(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> JavaError {
    let path = path.into();
    move |source| JavaError::Io { path, source }
}
