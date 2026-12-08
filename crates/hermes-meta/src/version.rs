//! Version JSON (vanilla and partial loader profiles with `inheritsFrom`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::manifest::VersionType;
use crate::rules::{Rule, RuleContext, rules_allow};

/// Java major used when the version JSON has no `javaVersion` (e.g. 1.6.4).
pub const DEFAULT_JAVA_MAJOR: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VersionJson {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherits_from: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<VersionType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_class: Option<String>,
    /// Legacy format (up to 1.12.2): a single space-separated string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minecraft_arguments: Option<String>,
    /// New format (17w43a/1.13+).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Arguments>,
    #[serde(default)]
    pub libraries: Vec<Library>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_index: Option<AssetIndexRef>,
    /// Asset index id (`legacy`, `pre-1.6`, `1.12`, `17`...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets: Option<String>,
    /// `client`, `server`, `client_mappings`...
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub downloads: BTreeMap<String, Download>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java_version: Option<JavaVersion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logging: Option<Logging>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_u32")]
    pub minimum_launcher_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_u32")]
    pub compliance_level: Option<u32>,
    /// Some old loader profiles name the version jar to use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jar: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Arguments {
    #[serde(default)]
    pub game: Vec<Argument>,
    #[serde(default)]
    pub jvm: Vec<Argument>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Argument {
    Plain(String),
    Conditional { rules: Vec<Rule>, value: ArgValue },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgValue {
    One(String),
    Many(Vec<String>),
}

impl ArgValue {
    pub fn as_slice(&self) -> &[String] {
        match self {
            Self::One(s) => std::slice::from_ref(s),
            Self::Many(v) => v,
        }
    }
}

/// Evaluates an argument list with rules. Placeholders (`${...}`) are NOT substituted
/// here: that is `hermes-launch`'s job.
pub fn evaluate_arguments(args: &[Argument], ctx: &RuleContext) -> Vec<String> {
    let mut out = Vec::new();
    for arg in args {
        match arg {
            Argument::Plain(s) => out.push(s.clone()),
            Argument::Conditional { rules, value } => {
                if rules_allow(rules, ctx) {
                    out.extend(value.as_slice().iter().cloned());
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetIndexRef {
    pub id: String,
    pub sha1: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_size: Option<u64>,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JavaVersion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    pub major_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Logging {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<LoggingConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggingConfig {
    /// E.g. `-Dlog4j.configurationFile=${path}`.
    pub argument: String,
    pub file: LoggingFile,
    /// E.g. `log4j2-xml`.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggingFile {
    pub id: String,
    pub sha1: String,
    #[serde(default)]
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Library {
    /// `group:artifact:version[:classifier][@ext]`.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloads: Option<LibraryDownloads>,
    /// Maven repository base (Fabric/Quilt profiles). Without `downloads` and `url`,
    /// `https://libraries.minecraft.net/` is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Library-level hash/size (recent Fabric profiles).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// LWJGL 2 / classic format: OS → classifier (may contain `${arch}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub natives: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract: Option<Extract>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<Rule>>,
}

impl Library {
    pub fn is_allowed(&self, ctx: &RuleContext) -> bool {
        self.rules.as_deref().is_none_or(|r| rules_allow(r, ctx))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LibraryDownloads {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<Artifact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifiers: Option<BTreeMap<String, Artifact>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Artifact {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// May be empty in loader profiles (artifact generated locally).
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Extract {
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl VersionJson {
    pub fn parse(bytes: &[u8]) -> crate::Result<Self> {
        serde_json::from_slice(bytes).map_err(|e| crate::MetaError::json("version JSON", e))
    }

    /// `true` if it uses the legacy argument format (`minecraftArguments`).
    pub fn is_legacy_arguments(&self) -> bool {
        self.arguments.is_none() && self.minecraft_arguments.is_some()
    }

    /// Game arguments (placeholders not substituted).
    /// Legacy format: `minecraftArguments` split on whitespace.
    /// If both exist (a new-format loader profile on top of legacy vanilla), the legacy
    /// arguments come first, followed by `arguments.game`.
    pub fn game_arguments(&self, ctx: &RuleContext) -> Vec<String> {
        match (&self.arguments, &self.minecraft_arguments) {
            (Some(args), None) => evaluate_arguments(&args.game, ctx),
            (None, Some(legacy)) => split_legacy_arguments(legacy),
            (Some(args), Some(legacy)) => {
                let mut out = split_legacy_arguments(legacy);
                out.extend(evaluate_arguments(&args.game, ctx));
                out
            }
            (None, None) => Vec::new(),
        }
    }

    /// JVM arguments declared in the JSON (empty in the legacy format). Not substituted.
    pub fn jvm_arguments(&self, ctx: &RuleContext) -> Vec<String> {
        self.arguments
            .as_ref()
            .map(|a| evaluate_arguments(&a.jvm, ctx))
            .unwrap_or_default()
    }

    /// Does the JSON already carry the essential JVM arguments (`-cp ${classpath}`)? When
    /// `false` (legacy format, or a new profile on top of legacy vanilla), `hermes-launch`
    /// must add its own (`-Djava.library.path=${natives_directory}`, `-cp ${classpath}`, §6.10).
    pub fn provides_jvm_arguments(&self) -> bool {
        self.arguments.as_ref().is_some_and(|a| {
            a.jvm.iter().any(|arg| match arg {
                Argument::Plain(s) => s.contains("${classpath}"),
                Argument::Conditional { value, .. } => {
                    value.as_slice().iter().any(|s| s.contains("${classpath}"))
                }
            })
        })
    }

    /// Asset index id: `assetIndex.id`, else `assets`, else `legacy`.
    pub fn asset_index_id(&self) -> &str {
        self.asset_index
            .as_ref()
            .map(|a| a.id.as_str())
            .or(self.assets.as_deref())
            .unwrap_or("legacy")
    }

    pub fn client_download(&self) -> Option<&Download> {
        self.downloads.get("client")
    }

    pub fn version_type(&self) -> VersionType {
        self.kind.unwrap_or_default()
    }
}

/// Splits `minecraftArguments` on whitespace (legacy format).
pub fn split_legacy_arguments(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_owned).collect()
}

/// Required Java major version (`javaVersion.majorVersion`); missing field → 8.
pub fn required_java_major(version: &VersionJson) -> u32 {
    version
        .java_version
        .as_ref()
        .map_or(DEFAULT_JAVA_MAJOR, |j| j.major_version)
}

/// Accepts integers, whole floats (`14.0`, written by some third-party tools such as old
/// Technic packs) and numeric strings; anything else is treated as absent.
fn lenient_u32<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(match v {
        Some(serde_json::Value::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0 && *f >= 0.0).map(|f| f as u64))
            .and_then(|n| u32::try_from(n).ok()),
        Some(serde_json::Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    })
}

#[cfg(test)]
mod lenient_tests {
    use super::*;

    #[test]
    fn minimum_launcher_version_accepts_float_and_string() {
        for raw in [r#"14"#, r#"14.0"#, r#""14""#] {
            let json = format!(r#"{{"id":"x","minimumLauncherVersion":{raw}}}"#);
            let v: VersionJson = serde_json::from_str(&json).unwrap();
            assert_eq!(v.minimum_launcher_version, Some(14), "{raw}");
        }
        let v: VersionJson = serde_json::from_str(r#"{"id":"x","minimumLauncherVersion":"abc"}"#).unwrap();
        assert_eq!(v.minimum_launcher_version, None);
    }
}
