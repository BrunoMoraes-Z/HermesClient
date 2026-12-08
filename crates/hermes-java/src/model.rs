//! Data model of a Java installation and normalizations (version, architecture).

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Where a candidate was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JavaSource {
    /// Runtime downloaded by Hermes (`<data>/java/`).
    Managed,
    /// Windows registry.
    Registry,
    /// `JAVA_HOME` environment variable.
    JavaHome,
    /// Common OS folder (Program Files, `/usr/lib/jvm`, `/Library/Java/...`, official launcher runtimes).
    Common,
    /// User folders (`~/.jdks`, SDKMAN, asdf, Scoop) or `HERMES_JAVA_PATHS`.
    User,
    /// A `PATH` entry.
    Path,
}

impl hermes_core::Localize for JavaSource {
    fn message(&self) -> hermes_core::Message {
        hermes_core::Message::new(match self {
            Self::Managed => "java-source-managed",
            Self::Registry => "java-source-registry",
            Self::JavaHome => "java-source-java-home",
            Self::Common => "java-source-common",
            Self::User => "java-source-user",
            Self::Path => "java-source-path",
        })
    }
}

/// Normalized CPU architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Arch {
    X64,
    X86,
    Arm64,
    Arm32,
    Other,
}

impl Arch {
    /// Normalizes `os.arch` / `OS_ARCH` (`amd64`, `x86_64`, `i686`, `aarch64`...).
    pub fn from_os_arch(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "amd64" | "x86_64" | "x64" | "x86-64" => Self::X64,
            "x86" | "i386" | "i486" | "i586" | "i686" | "x32" => Self::X86,
            "aarch64" | "arm64" => Self::Arm64,
            s if s == "arm" || s.starts_with("armv7") || s.starts_with("armhf") || s == "aarch32" => Self::Arm32,
            _ => Self::Other,
        }
    }

    /// Architecture Hermes was compiled for. Limitation: on Windows ARM running an emulated x64
    /// Hermes build this returns `X64`.
    pub fn current() -> Self {
        Self::from_os_arch(std::env::consts::ARCH)
    }

    pub fn is_32bit(self) -> bool {
        matches!(self, Self::X86 | Self::Arm32)
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::X64 => "x64",
            Self::X86 => "x86",
            Self::Arm64 => "arm64",
            Self::Arm32 => "arm32",
            Self::Other => "other",
        }
    }
}

impl fmt::Display for Arch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

/// Target operating system of a runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OsKind {
    Windows,
    Linux,
    MacOs,
}

impl OsKind {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::MacOs => "macos",
        }
    }
}

/// JVM implementation (some `-XX` flags are HotSpot-only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum VmKind {
    #[default]
    HotSpot,
    OpenJ9,
    Other,
}

impl VmKind {
    /// From `java.vm.name` (e.g. `OpenJDK 64-Bit Server VM`, `Eclipse OpenJ9 VM`).
    pub fn from_vm_name(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        if lower.contains("openj9") || lower.contains("j9") {
            Self::OpenJ9
        } else if lower.contains("server vm") || lower.contains("client vm") || lower.contains("hotspot") {
            Self::HotSpot
        } else {
            Self::Other
        }
    }
}

/// A validated Java installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JavaInstall {
    /// Binary used to launch the game (`javaw.exe` on Windows when present, otherwise `java`).
    pub path: PathBuf,
    /// `java.home` reported by the JVM.
    pub home: PathBuf,
    /// Major version (8, 17, 21, 25...).
    pub major: u32,
    /// `java.version` (e.g. `21.0.5`, `1.8.0_431`).
    pub version: String,
    /// `java.vendor` (e.g. `Eclipse Adoptium`, `Oracle Corporation`).
    pub vendor: String,
    pub arch: Arch,
    #[serde(default)]
    pub vm: VmKind,
    /// Where this installation was found (the most specific source when several found it).
    pub source: JavaSource,
    /// Other sources that found the same installation (merged by [`crate::dedupe_installs`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_sources: Vec<JavaSource>,
}

impl JavaInstall {
    /// Every source that found this installation, `source` first.
    pub fn sources(&self) -> impl Iterator<Item = JavaSource> + '_ {
        std::iter::once(self.source).chain(self.other_sources.iter().copied())
    }

    /// Binary used for validation (`java.exe`, whose output can be captured).
    pub fn probe_binary(&self) -> PathBuf {
        probe_binary_for(&self.path)
    }

    /// Numeric version components, to order by patch (`1.8.0_431` → `[8, 0, 431]`).
    pub fn version_key(&self) -> Vec<u32> {
        version_key(&self.version)
    }

    /// Known vendor (well-known OpenJDK distributions or the Mojang runtime).
    pub fn known_vendor(&self) -> bool {
        const KNOWN: [&str; 11] = [
            "oracle",
            "adoptium",
            "adoptopenjdk",
            "azul",
            "microsoft",
            "bellsoft",
            "ibm",
            "amazon",
            "red hat",
            "mojang",
            "eclipse",
        ];
        let v = self.vendor.to_ascii_lowercase();
        KNOWN.iter().any(|k| v.contains(k))
    }
}

/// Extracts the major version from `java.version`/`JAVA_VERSION`.
/// `1.8.0_402` → 8; `17.0.2` → 17; `21` → 21; `25-ea` → 25; `8u51` → 8.
pub fn parse_major(version: &str) -> Option<u32> {
    let v = version.trim().trim_matches('"');
    let rest = v.strip_prefix("1.").filter(|r| r.chars().next().is_some_and(|c| c.is_ascii_digit()));
    let s = rest.unwrap_or(v);
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    let major: u32 = digits.parse().ok()?;
    (major > 0).then_some(major)
}

pub(crate) fn version_key(version: &str) -> Vec<u32> {
    let mut out: Vec<u32> =
        version.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
    if out.first() == Some(&1) && out.len() > 1 {
        out.remove(0);
    }
    out
}

fn exe_name(base: &str) -> String {
    if cfg!(windows) { format!("{base}.exe") } else { base.to_owned() }
}

/// Given `java`/`javaw`, returns the validation binary (`java.exe` on Windows).
pub fn probe_binary_for(path: &Path) -> PathBuf {
    let is_javaw = path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("javaw"));
    if is_javaw {
        let candidate = path.with_file_name(exe_name("java"));
        if candidate.is_file() {
            return candidate;
        }
    }
    path.to_owned()
}

/// Given `java`/`java.exe`, returns the preferred launch binary (`javaw.exe` on Windows, if present).
pub fn launch_binary_for(path: &Path) -> PathBuf {
    if cfg!(windows) {
        let candidate = path.with_file_name("javaw.exe");
        if candidate.is_file() {
            return candidate;
        }
    }
    path.to_owned()
}

/// `java` (or `java.exe`) inside a `bin` directory.
pub(crate) fn java_in_bin(dir: &Path) -> PathBuf {
    dir.join(exe_name("java"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_major_versions() {
        assert_eq!(parse_major("1.8.0_402"), Some(8));
        assert_eq!(parse_major("1.7.0_80"), Some(7));
        assert_eq!(parse_major("17.0.2"), Some(17));
        assert_eq!(parse_major("21"), Some(21));
        assert_eq!(parse_major("25-ea"), Some(25));
        assert_eq!(parse_major("\"21.0.5\""), Some(21));
        assert_eq!(parse_major("8u51"), Some(8));
        assert_eq!(parse_major("abc"), None);
        assert_eq!(parse_major(""), None);
    }

    #[test]
    fn normalizes_architectures() {
        assert_eq!(Arch::from_os_arch("amd64"), Arch::X64);
        assert_eq!(Arch::from_os_arch("x86_64"), Arch::X64);
        assert_eq!(Arch::from_os_arch("i686"), Arch::X86);
        assert_eq!(Arch::from_os_arch("aarch64"), Arch::Arm64);
        assert_eq!(Arch::from_os_arch("arm"), Arch::Arm32);
        assert_eq!(Arch::from_os_arch("ppc64le"), Arch::Other);
    }

    #[test]
    fn orders_version_keys() {
        assert_eq!(version_key("1.8.0_431"), vec![8, 0, 431]);
        assert_eq!(version_key("21.0.5"), vec![21, 0, 5]);
        assert!(version_key("21.0.5") > version_key("21.0.2"));
    }

    #[test]
    fn detects_vm_kind() {
        assert_eq!(VmKind::from_vm_name("OpenJDK 64-Bit Server VM"), VmKind::HotSpot);
        assert_eq!(VmKind::from_vm_name("Eclipse OpenJ9 VM"), VmKind::OpenJ9);
    }
}
