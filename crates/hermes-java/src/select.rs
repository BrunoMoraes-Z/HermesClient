//! Automatic Java selection and compatibility rules (`docs/04` §2.2–2.3).

use hermes_core::{LoaderKind, Localize, Message};

use crate::model::{Arch, JavaInstall, JavaSource};

/// Selection preferences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectPrefs {
    /// OS architecture (LWJGL natives must match the JVM architecture).
    pub os_arch: Arch,
    /// Requires exactly Java 8 (Forge ≤ 1.12.2 / LaunchWrapper).
    pub java8_only: bool,
    /// Without an exact major, accept a newer one (only when the requirement is ≥ 16).
    pub allow_newer: bool,
}

impl Default for SelectPrefs {
    fn default() -> Self {
        Self { os_arch: Arch::current(), java8_only: false, allow_newer: true }
    }
}

/// A compatibility problem between an instance and a Java installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatIssue {
    /// The JVM architecture cannot run on this OS.
    ArchUnsupported { java_arch: Arch, os_arch: Arch },
    /// The Java is older than required (`UnsupportedClassVersionError`).
    TooOld { required: u32, actual: u32 },
    /// Legacy Forge (≤ 1.12.2) only works on Java 8.
    Java8Only { actual: u32 },
    /// The game was built for Java 8 and a newer Java is selected (unsupported).
    NewerThanLegacy { actual: u32 },
    /// A newer Java than required (usually works; old mods may break).
    Newer { required: u32, actual: u32 },
    /// The JVM runs emulated (x64 on ARM64).
    Emulated { major: u32, java_arch: Arch },
    /// 32-bit JVM: heap is limited to ~1.4 GB.
    Bits32 { major: u32 },
}

impl Localize for CompatIssue {
    fn message(&self) -> Message {
        match *self {
            Self::ArchUnsupported { java_arch, os_arch } => Message::new("java-incompatible-arch")
                .arg("java_arch", java_arch.slug())
                .arg("os_arch", os_arch.slug()),
            Self::TooOld { required, actual } => {
                Message::new("java-incompatible-major").arg("required", required).arg("actual", actual)
            }
            Self::Java8Only { actual } => Message::new("java-legacy-forge-needs-8").arg("actual", actual),
            Self::NewerThanLegacy { actual } => Message::new("java-newer-than-legacy").arg("actual", actual),
            Self::Newer { required, actual } => {
                Message::new("java-newer-than-required").arg("required", required).arg("actual", actual)
            }
            Self::Emulated { major, java_arch } => {
                Message::new("java-emulated-arch").arg("major", major).arg("java_arch", java_arch.slug())
            }
            Self::Bits32 { major } => Message::new("java-32-bit").arg("major", major),
        }
    }
}

/// Result of a compatibility check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compatibility {
    Ok,
    /// Usable, with warnings to show.
    Warning(Vec<CompatIssue>),
    /// Must not be used.
    Blocked(CompatIssue),
}

impl Compatibility {
    pub fn is_blocked(&self) -> bool {
        matches!(self, Self::Blocked(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ArchFit {
    Unsupported,
    Emulated,
    Native,
}

fn arch_fit(os: Arch, jvm: Arch) -> ArchFit {
    match (os, jvm) {
        (a, b) if a == b => ArchFit::Native,
        // 32-bit JVM on a 64-bit OS (WoW64): runs, with a limited heap.
        (Arch::X64, Arch::X86) => ArchFit::Emulated,
        // Windows on ARM and macOS (Rosetta 2) emulate x64.
        (Arch::Arm64, Arch::X64 | Arch::X86) => ArchFit::Emulated,
        _ => ArchFit::Unsupported,
    }
}

/// Game requirement: `javaVersion.majorVersion` from the version JSON; 8 when the field is missing.
pub fn required_major(java_version_major: Option<u32>) -> u32 {
    java_version_major.filter(|m| *m > 0).unwrap_or(8)
}

/// Forge ≤ 1.12.2 (LaunchWrapper) only runs on Java 8.
pub fn requires_java8_only(loader: LoaderKind, game_version: &str) -> bool {
    if loader != LoaderKind::Forge {
        return false;
    }
    let mut parts = game_version.split(['.', '-', ' ']);
    match (parts.next(), parts.next().and_then(|m| m.parse::<u32>().ok())) {
        (Some("1"), Some(minor)) => minor <= 12,
        _ => false,
    }
}

/// Checks whether `java` fits an instance that requires `required`.
pub fn check_compatibility(required: u32, java: &JavaInstall, prefs: &SelectPrefs) -> Compatibility {
    let fit = arch_fit(prefs.os_arch, java.arch);
    if fit == ArchFit::Unsupported {
        return Compatibility::Blocked(CompatIssue::ArchUnsupported { java_arch: java.arch, os_arch: prefs.os_arch });
    }
    let mut warnings = match check_version(required, java.major, prefs) {
        Err(blocked) => return Compatibility::Blocked(blocked),
        Ok(w) => w,
    };
    if fit == ArchFit::Emulated {
        warnings.push(if java.arch.is_32bit() {
            CompatIssue::Bits32 { major: java.major }
        } else {
            CompatIssue::Emulated { major: java.major, java_arch: java.arch }
        });
    }
    if warnings.is_empty() { Compatibility::Ok } else { Compatibility::Warning(warnings) }
}

fn check_version(required: u32, actual: u32, prefs: &SelectPrefs) -> Result<Vec<CompatIssue>, CompatIssue> {
    if actual < required {
        return Err(CompatIssue::TooOld { required, actual });
    }
    if actual == required {
        return Ok(Vec::new());
    }
    if required == 8 {
        if prefs.java8_only {
            return Err(CompatIssue::Java8Only { actual });
        }
        return Ok(vec![CompatIssue::NewerThanLegacy { actual }]);
    }
    Ok(vec![CompatIssue::Newer { required, actual }])
}

/// Message shown when no compatible Java was found (offers the managed download).
pub fn no_java_message(required: u32) -> Message {
    Message::new("java-none-compatible").arg("required", required)
}

/// Picks the best Java for `required_major`.
///
/// Order: exact major > (if allowed) the lowest newer major; within that, Hermes-managed,
/// native architecture, known vendor and highest patch version. Never returns a Java that
/// [`check_compatibility`] blocks.
pub fn select_for(required_major: u32, installs: &[JavaInstall], prefs: &SelectPrefs) -> Option<JavaInstall> {
    let usable = |j: &&JavaInstall| !check_compatibility(required_major, j, prefs).is_blocked();
    let rank = |j: &JavaInstall| {
        (j.source == JavaSource::Managed, arch_fit(prefs.os_arch, j.arch), j.known_vendor(), j.version_key())
    };
    let best_of = |major: u32| {
        installs
            .iter()
            .filter(|j| j.major == major)
            .filter(usable)
            .max_by(|a, b| rank(a).cmp(&rank(b)))
            .cloned()
    };
    if let Some(j) = best_of(required_major) {
        return Some(j);
    }
    if !(prefs.allow_newer && !prefs.java8_only && required_major >= 16) {
        return None;
    }
    let min_newer = installs.iter().filter(|j| j.major > required_major).filter(usable).map(|j| j.major).min()?;
    best_of(min_newer)
}
