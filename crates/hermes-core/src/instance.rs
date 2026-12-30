//! Schema of `instance.toml` (see `docs/01-architecture.md` §5.4).
//! Disk I/O and migrations live in `hermes-store`/`hermes-instance`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::sandbox::{ExtraMount, NetworkPolicy, Permission, SandboxPolicy};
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
    /// Jar mods merged over the client jar, in order (later wins). `[[jar_mods]]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jar_mods: Vec<JarMod>,
    /// Present on Bedrock Edition instances: a shortcut to the Windows install of the game.
    /// Java-only tables (`loader`, `java`, `sandbox`...) do not apply to them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bedrock: Option<BedrockSpec>,
}

/// `game.version` of Bedrock instances. The game updates itself through the Microsoft Store, so
/// the installed version is detected and never stored; launchers that predate Bedrock support
/// find no Java version with this id.
pub const BEDROCK_GAME_VERSION: &str = "bedrock";

/// `[bedrock]` in `instance.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BedrockSpec {
    /// What "Play" does.
    #[serde(default)]
    pub target: BedrockTarget,
}

/// Where a Bedrock instance lands when played.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum BedrockTarget {
    /// The game's main menu.
    #[default]
    Menu,
    /// A local world: `id` is its folder under `minecraftWorlds`, `name` is for display.
    World { id: String, name: String },
    /// A server, joined as soon as the game is up.
    Server { name: String, host: String, port: u16 },
}

/// A zip/jar whose entries are merged over the vanilla client jar (legacy "jar mod":
/// ModLoader, old Forge, Technic `bin/modpack.jar`, OptiFine for old versions).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JarMod {
    /// Path relative to the instance folder (e.g. `jarmods/ModLoader.zip`, `.minecraft/bin/modpack.jar`).
    pub path: String,
    /// Where it came from (free text: URL, `technic`, `user`), for display only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Expected SHA-1; verified before every patch when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Applied before the loader's own jar mod (e.g. ModLoader under early Forge 1.2.5).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before_loader: bool,
}

fn default_true() -> bool {
    true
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
    /// Turns off the launcher's fixes for versions before 1.6 (skins/capes through the current
    /// services, offline resource loading, legacy online-mode join). On by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disable_legacy_fixes: bool,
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
    /// Per-permission overrides on top of the profile (`None` = profile default).
    #[serde(default, skip_serializing_if = "PermissionOverrides::is_empty")]
    pub overrides: PermissionOverrides,
    /// Host folders mapped into the game directory.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_mounts: Vec<ExtraMount>,
    #[serde(default)]
    pub scanner: ScannerSettings,
}

impl SandboxSettings {
    /// Effective policy: the profile's defaults with the overrides and extra folders applied.
    /// Child processes always follow the profile (never overridable).
    pub fn resolve(&self) -> SandboxPolicy {
        let mut p = SandboxPolicy::for_profile(self.profile);
        let o = &self.overrides;
        if let Some(v) = &o.network {
            p.network = v.clone();
        }
        if let Some(v) = o.microphone {
            p.microphone = v;
        }
        if let Some(v) = o.server_resource_packs {
            p.server_resource_packs = v;
        }
        if let Some(v) = o.clipboard {
            p.clipboard = v;
        }
        if let Some(v) = o.open_links {
            p.open_links = v;
        }
        if let Some(v) = o.loopback {
            p.loopback = v;
        }
        p.extra_mounts = self.extra_mounts.clone();
        p
    }
}

/// Individual permission overrides of an instance (`None` = inherit from the profile).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PermissionOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microphone: Option<Permission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_resource_packs: Option<Permission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipboard: Option<Permission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_links: Option<Permission>,
    /// Servers on this PC (loopback), see [`SandboxPolicy::loopback`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loopback: Option<Permission>,
}

impl PermissionOverrides {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Number of permissions overridden for the instance (e.g. the "+1" on the Sandbox chip).
    pub fn count(&self) -> usize {
        usize::from(self.network.is_some())
            + [self.microphone, self.server_resource_packs, self.clipboard, self.open_links, self.loopback]
                .iter()
                .filter(|p| p.is_some())
                .count()
    }
}

/// Pre-launch content scan of the instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScannerSettings {
    /// Scan new or changed jars and packs before launching.
    pub enabled: bool,
    /// Refuse to launch when a critical finding exists.
    pub block_on_critical: bool,
    /// Move suspicious files to the quarantine folder.
    pub quarantine: bool,
}

impl Default for ScannerSettings {
    fn default() -> Self {
        Self { enabled: true, block_on_critical: true, quarantine: true }
    }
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
            jar_mods: Vec::new(),
            bedrock: None,
        }
    }

    #[test]
    fn toml_roundtrip() {
        let cfg = sample();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: InstanceConfig = toml::from_str(&text).unwrap();
        assert_eq!(cfg, back);
        assert!(text.contains("kind = \"fabric\""));
        assert!(!text.contains("jar_mods"));
    }

    #[test]
    fn bedrock_table_roundtrip_and_absent_on_java() {
        let mut cfg = sample();
        assert!(!toml::to_string_pretty(&cfg).unwrap().contains("[bedrock"));
        for target in [
            BedrockTarget::Menu,
            BedrockTarget::World { id: "ng-gtjiUVMo=".into(), name: "Village".into() },
            BedrockTarget::Server { name: "SMP".into(), host: "play.example.com".into(), port: 19132 },
        ] {
            cfg.bedrock = Some(BedrockSpec { target });
            let text = toml::to_string_pretty(&cfg).unwrap();
            assert_eq!(toml::from_str::<InstanceConfig>(&text).unwrap(), cfg, "{text}");
        }
    }

    #[test]
    fn jar_mods_roundtrip_and_defaults() {
        let mut cfg = sample();
        cfg.jar_mods = vec![
            JarMod {
                path: "jarmods/ModLoader.zip".into(),
                source: None,
                sha1: None,
                enabled: true,
                before_loader: true,
            },
            JarMod {
                path: ".minecraft/bin/modpack.jar".into(),
                source: Some("technic".into()),
                sha1: None,
                enabled: false,
                before_loader: false,
            },
        ];
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(text.contains("[[jar_mods]]"), "{text}");
        let back: InstanceConfig = toml::from_str(&text).unwrap();
        assert_eq!(cfg, back);
        let minimal: JarMod = toml::from_str("path = \"a.zip\"").unwrap();
        assert!(minimal.enabled && !minimal.before_loader && minimal.sha1.is_none());
    }

    #[test]
    fn sandbox_settings_are_backwards_compatible() {
        let old: SandboxSettings = toml::from_str("profile = \"strict\"").unwrap();
        assert_eq!(old.profile, SandboxProfile::Strict);
        assert!(old.overrides.is_empty() && old.extra_mounts.is_empty());
        assert!(old.scanner.enabled && old.scanner.block_on_critical);
        let text = toml::to_string(&SandboxSettings::default()).unwrap();
        assert!(!text.contains("overrides") && !text.contains("extra_mounts"));
        let mut s = SandboxSettings { profile: SandboxProfile::Balanced, ..Default::default() };
        s.overrides.microphone = Some(Permission::Allow);
        s.overrides.network = Some(NetworkPolicy::ServerList);
        assert_eq!(s.overrides.count(), 2);
        let p = s.resolve();
        assert_eq!(p.microphone, Permission::Allow);
        assert_eq!(p.network, NetworkPolicy::ServerList);
        assert!(!p.allow_child_processes);
    }

    #[test]
    fn microphone_override_applies_on_every_isolated_profile() {
        for profile in [SandboxProfile::Strict, SandboxProfile::Balanced] {
            let mut s = SandboxSettings { profile, ..Default::default() };
            assert_eq!(s.resolve().microphone, Permission::Deny, "{profile:?} default");
            s.overrides.microphone = Some(Permission::Allow);
            let p = s.resolve();
            assert_eq!(p.microphone, Permission::Allow, "{profile:?}");
            // Everything else still comes from the profile.
            let base = SandboxPolicy::for_profile(profile);
            assert_eq!((&p.network, p.clipboard, p.open_links), (&base.network, base.clipboard, base.open_links));
            assert!(!p.allow_child_processes);
            s.overrides = PermissionOverrides::default();
            assert_eq!(s.resolve(), base);
        }
        let text = toml::to_string(&SandboxSettings {
            overrides: PermissionOverrides { microphone: Some(Permission::Allow), ..Default::default() },
            ..Default::default()
        })
        .unwrap();
        assert!(text.contains("microphone = \"allow\""), "{text}");
    }

    #[test]
    fn loopback_follows_the_profile_and_its_override() {
        let strict = SandboxSettings { profile: SandboxProfile::Strict, ..Default::default() };
        assert_eq!(strict.resolve().loopback, Permission::Deny);
        let mut balanced = SandboxSettings::default();
        assert_eq!(balanced.resolve().loopback, Permission::Allow);
        balanced.overrides.loopback = Some(Permission::Deny);
        assert_eq!(balanced.resolve().loopback, Permission::Deny);
        assert_eq!(balanced.overrides.count(), 1);
        let text = toml::to_string(&balanced).unwrap();
        assert!(text.contains("loopback = \"deny\""), "{text}");
        // A policy serialized before the field existed fails closed.
        let mut json = serde_json::to_value(SandboxPolicy::for_profile(SandboxProfile::Balanced)).unwrap();
        json.as_object_mut().unwrap().remove("loopback");
        let old: SandboxPolicy = serde_json::from_value(json).unwrap();
        assert_eq!(old.loopback, Permission::Deny);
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
