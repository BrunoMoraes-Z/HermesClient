//! `install_profile.json` of Forge/NeoForge installers (public installer format).
//!
//! Two shapes exist:
//! - **legacy** (Forge 1.6 – 1.12.2 up to build ~2847): `{ "install": {...}, "versionInfo": {...} }`.
//!   `versionInfo` is the complete version JSON; `install.filePath` names the universal jar at
//!   the root of the installer and `install.path` its Maven coordinate;
//! - **modern** (`spec` 0 for the late 1.12.2 builds, `spec` 1 for 1.13+ and NeoForge):
//!   `{ "spec", "version", "minecraft", "json": "/version.json", "path", "data", "processors",
//!   "libraries" }`. Bundled artifacts live under `maven/` inside the installer.

use std::collections::BTreeMap;

use hermes_meta::{Library, VersionJson};
use serde::Deserialize;

use super::error::{ForgeError, Result};

/// Highest `spec` understood. Newer specs fail closed.
pub const MAX_SUPPORTED_SPEC: u32 = 1;

#[derive(Debug, Clone)]
pub enum InstallProfile {
    Legacy(Box<LegacyProfile>),
    Modern(ModernProfile),
}

#[derive(Debug, Clone)]
pub struct LegacyProfile {
    pub install: LegacyInstall,
    /// Raw `versionInfo` (kept to read `clientreq`/`checksums`, which [`VersionJson`] drops).
    pub version_info_raw: serde_json::Value,
    pub version_info: VersionJson,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyInstall {
    /// Maven coordinate of the universal jar (`net.minecraftforge:forge:1.7.10-…`).
    pub path: String,
    /// Name of the universal jar at the root of the installer.
    pub file_path: String,
    #[serde(default)]
    pub minecraft: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
}

/// Library entry of a legacy `versionInfo` (fields ignored by [`Library`]).
#[derive(Debug, Clone, Deserialize)]
pub struct LegacyLibrary {
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
    /// Accepted SHA-1s (any of them).
    #[serde(default)]
    pub checksums: Vec<String>,
    #[serde(default)]
    pub clientreq: Option<bool>,
    #[serde(default)]
    pub serverreq: Option<bool>,
    #[serde(default)]
    pub natives: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModernProfile {
    #[serde(default)]
    pub spec: u32,
    /// Version id of the produced profile (`1.20.1-forge-47.3.0`).
    #[serde(default)]
    pub version: Option<String>,
    pub minecraft: String,
    /// Installer path of the version JSON (`/version.json`).
    pub json: String,
    /// Maven coordinate of the main loader artifact (bundled under `maven/`).
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub data: BTreeMap<String, SidedData>,
    #[serde(default)]
    pub processors: Vec<Processor>,
    #[serde(default)]
    pub libraries: Vec<Library>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SidedData {
    #[serde(default)]
    pub client: Option<String>,
    #[serde(default)]
    pub server: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Processor {
    /// Maven coordinate of the processor jar.
    pub jar: String,
    #[serde(default)]
    pub classpath: Vec<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Output path → expected SHA-1 (both may use `{KEY}`/`[coord]`).
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
    /// `client`/`server`; absent = both.
    #[serde(default)]
    pub sides: Option<Vec<String>>,
}

impl Processor {
    pub fn runs_on_client(&self) -> bool {
        self.sides
            .as_ref()
            .is_none_or(|s| s.iter().any(|x| x == "client"))
    }

    /// Value following `--task` (installertools), if any.
    pub fn task(&self) -> Option<&str> {
        let i = self.args.iter().position(|a| a == "--task")?;
        self.args.get(i + 1).map(String::as_str)
    }

    /// Value following `flag` in the raw (unsubstituted) arguments.
    pub fn arg_after(&self, flag: &str) -> Option<&str> {
        let i = self.args.iter().position(|a| a == flag)?;
        self.args.get(i + 1).map(String::as_str)
    }
}

impl InstallProfile {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|e| ForgeError::invalid("install_profile.json", e.to_string()))?;
        let obj = value
            .as_object()
            .ok_or_else(|| ForgeError::invalid("install_profile.json", "not an object"))?;
        if obj.contains_key("install") && obj.contains_key("versionInfo") {
            let install: LegacyInstall =
                serde_json::from_value(obj["install"].clone()).map_err(|e| {
                    ForgeError::invalid("install_profile.json (install)", e.to_string())
                })?;
            let raw = obj["versionInfo"].clone();
            let version_info: VersionJson = serde_json::from_value(raw.clone()).map_err(|e| {
                ForgeError::invalid("install_profile.json (versionInfo)", e.to_string())
            })?;
            return Ok(Self::Legacy(Box::new(LegacyProfile {
                install,
                version_info_raw: raw,
                version_info,
            })));
        }
        let modern: ModernProfile = serde_json::from_value(value)
            .map_err(|e| ForgeError::invalid("install_profile.json", e.to_string()))?;
        if modern.spec > MAX_SUPPORTED_SPEC {
            return Err(ForgeError::invalid(
                "install_profile.json",
                format!("unsupported installer spec {}", modern.spec),
            ));
        }
        Ok(Self::Modern(modern))
    }
}

impl LegacyProfile {
    /// Library entries of `versionInfo` with their legacy-only fields.
    pub fn legacy_libraries(&self) -> Vec<LegacyLibrary> {
        self.version_info_raw
            .get("libraries")
            .and_then(|l| l.as_array())
            .map(|libs| {
                libs.iter()
                    .filter_map(|l| serde_json::from_value(l.clone()).ok())
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modern_and_legacy_shapes() {
        let modern = br#"{"spec":1,"profile":"forge","version":"1.20.1-forge-47.3.0","minecraft":"1.20.1",
            "json":"/version.json","path":"net.minecraftforge:forge:1.20.1-47.3.0",
            "data":{"BINPATCH":{"client":"/data/client.lzma","server":"/data/server.lzma"}},
            "processors":[{"sides":["server"],"jar":"a:b:1","args":[]},{"jar":"c:d:1","args":["--task","DOWNLOAD_MOJMAPS"]}],
            "libraries":[]}"#;
        let InstallProfile::Modern(p) = InstallProfile::parse(modern).unwrap() else {
            panic!("expected modern")
        };
        assert_eq!(p.spec, 1);
        assert!(!p.processors[0].runs_on_client());
        assert!(p.processors[1].runs_on_client());
        assert_eq!(p.processors[1].task(), Some("DOWNLOAD_MOJMAPS"));

        let legacy = br#"{"install":{"path":"net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10",
            "filePath":"forge-1.7.10-10.13.4.1614-1.7.10-universal.jar","minecraft":"1.7.10"},
            "versionInfo":{"id":"1.7.10-Forge10.13.4.1614-1.7.10","mainClass":"net.minecraft.launchwrapper.Launch",
            "minecraftArguments":"--tweakClass cpw.mods.fml.common.launcher.FMLTweaker",
            "libraries":[{"name":"org.scala-lang:scala-library:2.11.1","url":"http://files.minecraftforge.net/maven/",
            "checksums":["0a1b"],"clientreq":true,"serverreq":true}]}}"#;
        let InstallProfile::Legacy(l) = InstallProfile::parse(legacy).unwrap() else {
            panic!("expected legacy")
        };
        assert_eq!(l.legacy_libraries()[0].checksums, vec!["0a1b"]);
        assert_eq!(l.legacy_libraries()[0].clientreq, Some(true));

        let future = br#"{"spec":2,"minecraft":"1.30","json":"/version.json"}"#;
        assert!(InstallProfile::parse(future).is_err());
    }
}
