//! Schema of `instance.toml` (see `docs/01-architecture.md` §5.4).
//! Disk I/O and migrations live in `hermes-store`/`hermes-instance`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{GroupId, InstanceId, LoaderKind, SandboxProfile};

pub const INSTANCE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstanceConfig {
    pub schema_version: u32,
    pub instance: InstanceMeta,
    pub game: GameSpec,
    #[serde(default)]
    pub loader: LoaderSpec,
    #[serde(default)]
    pub java: JavaSettings,
    #[serde(default)]
    pub window: WindowSettings,
    #[serde(default)]
    pub launch: LaunchSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceSpec>,
    #[serde(default)]
    pub sandbox: SandboxSettings,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstanceMeta {
    pub id: InstanceId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<GroupId>,
    /// Icon key in the icon library: `builtin/grass`, `packs/modrinth-<id>`, `custom/<sha256>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created: OffsetDateTime,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameSpec {
    /// Id from `version_manifest_v2` (e.g. `1.21.1`, `26.3`, `b1.7.3`).
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_sha1: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LoaderSpec {
    #[serde(default)]
    pub kind: LoaderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum JavaMode {
    /// Runtime managed by Hermes (downloaded when needed).
    #[default]
    Managed,
    /// Best compatible detected JVM.
    Auto,
    /// Fixed path (`path`).
    Path,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum GcPreset {
    #[default]
    G1,
    ZgcGenerational,
    Shenandoah,
    /// No GC flags: only `extra_jvm_args`.
    Custom,
}

/// `Option` fields = inherit from global settings (Global → Instance inheritance).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct JavaSettings {
    #[serde(default)]
    pub mode: JavaMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub major: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gc: Option<GcPreset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_jvm_args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSettings {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub fullscreen: bool,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self { width: 854, height: 480, fullscreen: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LaunchSettings {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_game_args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Commands run INSIDE the sandbox and are disabled by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_launch_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapper_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_exit_command: Option<String>,
    /// Server to join directly (`host[:port]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_join_server: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Platform {
    Modrinth,
    Curseforge,
    Technic,
    Ftb,
    FtbLegacy,
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSpec {
    pub platform: Platform,
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SandboxSettings {
    #[serde(default)]
    pub profile: SandboxProfile,
}

/// Play time (`instances/<id>/playtime.toml`), see `docs/04-java-and-instances.md` §9.1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PlayTime {
    pub total_secs: u64,
    pub sessions: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_session: Option<SessionRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<SessionRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    #[serde(with = "time::serde::rfc3339")]
    pub start: OffsetDateTime,
    pub duration_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

impl PlayTime {
    /// Sessions shorter than this (startup crash) do not add to the total.
    pub const MIN_COUNTED_SECS: u64 = 10;
    pub const HISTORY_LIMIT: usize = 100;

    pub fn record(&mut self, session: SessionRecord) {
        if session.duration_secs >= Self::MIN_COUNTED_SECS {
            self.total_secs += session.duration_secs;
        }
        self.sessions += 1;
        self.history.push(session.clone());
        if self.history.len() > Self::HISTORY_LIMIT {
            let excess = self.history.len() - Self::HISTORY_LIMIT;
            self.history.drain(..excess);
        }
        self.last_session = Some(session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> InstanceConfig {
        InstanceConfig {
            schema_version: INSTANCE_SCHEMA_VERSION,
            instance: InstanceMeta {
                id: InstanceId::parse("cobblemon-7f3k").unwrap(),
                name: "Cobblemon Official".into(),
                group: Some(GroupId("aventura".into())),
                icon: Some("packs/modrinth-5FFgwNNP".into()),
                created: time::macros::datetime!(2026-12-07 15:20 UTC),
                notes: String::new(),
            },
            game: GameSpec { version: "1.21.1".into(), version_sha1: None },
            loader: LoaderSpec { kind: LoaderKind::Fabric, version: Some("0.16.9".into()) },
            java: JavaSettings { max_memory_mb: Some(8192), ..Default::default() },
            window: WindowSettings::default(),
            launch: LaunchSettings::default(),
            source: Some(SourceSpec { platform: Platform::Modrinth, project_id: "5FFgwNNP".into(), version_id: None }),
            sandbox: SandboxSettings::default(),
        }
    }

    #[test]
    fn toml_roundtrip() {
        let cfg = sample();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: InstanceConfig = toml::from_str(&text).unwrap();
        assert_eq!(cfg, back);
        assert!(text.contains("kind = \"fabric\""));
    }

    #[test]
    fn playtime_ignores_short_sessions() {
        let mut pt = PlayTime::default();
        let start = time::macros::datetime!(2026-12-07 15:20 UTC);
        pt.record(SessionRecord { start, duration_secs: 3, exit_code: Some(1) });
        pt.record(SessionRecord { start, duration_secs: 3600, exit_code: Some(0) });
        assert_eq!(pt.total_secs, 3600);
        assert_eq!(pt.sessions, 2);
    }
}
