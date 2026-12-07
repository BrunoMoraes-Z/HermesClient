//! Cheap read of `<JAVA_HOME>/release` (not authoritative: used to pre-fill the UI).

use std::path::Path;

use crate::model::{Arch, parse_major};

/// Relevant fields of the `release` file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReleaseInfo {
    /// `JAVA_VERSION` (e.g. `21.0.5`, `1.8.0_431`).
    pub java_version: Option<String>,
    /// `IMPLEMENTOR` (e.g. `Eclipse Adoptium`). Missing in some Oracle 8 JREs.
    pub implementor: Option<String>,
    /// Raw `OS_ARCH` (`x86_64`, `amd64`, `aarch64`).
    pub os_arch: Option<String>,
    /// `OS_NAME` (`Windows`, `Linux`, `Darwin`).
    pub os_name: Option<String>,
    /// `JVM_VARIANT` (`Hotspot`, `Openj9`).
    pub jvm_variant: Option<String>,
}

impl ReleaseInfo {
    pub fn major(&self) -> Option<u32> {
        self.java_version.as_deref().and_then(parse_major)
    }

    pub fn arch(&self) -> Option<Arch> {
        self.os_arch.as_deref().map(Arch::from_os_arch)
    }
}

/// Parses the content of a `release` file (`KEY="value"` per line).
pub fn parse_release(text: &str) -> ReleaseInfo {
    let mut info = ReleaseInfo::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim().trim_matches('"').trim();
        if value.is_empty() {
            continue;
        }
        let slot = match key.trim() {
            "JAVA_VERSION" => &mut info.java_version,
            "IMPLEMENTOR" => &mut info.implementor,
            "OS_ARCH" => &mut info.os_arch,
            "OS_NAME" => &mut info.os_name,
            "JVM_VARIANT" => &mut info.jvm_variant,
            _ => continue,
        };
        *slot = Some(value.to_owned());
    }
    info
}

/// Reads `<home>/release`. Returns `None` if missing, too large (> 64 KiB) or without a version.
pub fn read_release(home: &Path) -> Option<ReleaseInfo> {
    let path = home.join("release");
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let info = parse_release(&String::from_utf8_lossy(&bytes));
    info.java_version.is_some().then_some(info)
}
