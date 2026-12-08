//! Typed schema of the known `server.properties` keys (vanilla; Bukkit-family servers read the
//! same file). Each [`PropertyDef`] has a type, a default, bounds/allowed values, the Fluent
//! id of its description (`localserver-prop-<key>`), whether a restart is needed and the
//! version range where the key exists. Sources: the vanilla `DedicatedServerProperties`
//! defaults as documented on the Minecraft Wiki's "server.properties" page; ranges are the
//! ones the server clamps to.
//!
//! Version ranges use release ids (`1.14`, `1.20.5`, `26.1`); snapshots and other ids that are
//! not `x.y[.z]` count as "newest" (every current key applies).

use hermes_core::{Localize, Message};
use serde::{Deserialize, Serialize};

use crate::motd::{self, MotdIssue};
use crate::properties::Properties;

/// Value type of a property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyType {
    Bool,
    Int {
        min: i64,
        max: i64,
    },
    /// Free text up to `max_len` characters (0 = unlimited).
    Text {
        max_len: usize,
    },
    /// One of the listed values (exact, case-sensitive).
    Enum(&'static [&'static str]),
    /// The server list message (`§` codes, at most 2 lines).
    Motd,
    /// A secret (RCON password): show masked; keep it in `SecretString` in the UI.
    Secret,
    /// 40 hex digits or empty.
    Sha1,
}

/// One known key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropertyDef {
    pub key: &'static str,
    pub ty: PropertyType,
    /// What the server writes when the key is missing.
    pub default: &'static str,
    /// Fluent id of the description (`localserver-prop-<key>` with `.` → `-`).
    pub description_id: &'static str,
    /// Changing it only takes effect after a restart (true for every vanilla key: the server
    /// reads the file once at startup).
    pub restart_required: bool,
    /// First version with this key (inclusive), `None` = always.
    pub since: Option<&'static str>,
    /// First version **without** it (exclusive), `None` = still present.
    pub until: Option<&'static str>,
    /// UI grouping.
    pub category: PropertyCategory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PropertyCategory {
    General,
    World,
    Players,
    Network,
    ResourcePack,
    Remote,
    Advanced,
}

/// Why a value is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropertyIssue {
    NotBool,
    NotInteger,
    OutOfRange {
        min: i64,
        max: i64,
    },
    NotAllowed {
        allowed: Vec<&'static str>,
    },
    TooLong {
        max: usize,
    },
    NotSha1,
    Motd(MotdIssue),
    /// The key does not exist in this Minecraft version (kept, but the server ignores it).
    NotInVersion,
}

impl Localize for PropertyIssue {
    fn message(&self) -> Message {
        match self {
            Self::NotBool => Message::new("localserver-prop-issue-bool"),
            Self::NotInteger => Message::new("localserver-prop-issue-integer"),
            Self::OutOfRange { min, max } => {
                Message::new("localserver-prop-issue-range").arg("min", *min).arg("max", *max)
            }
            Self::NotAllowed { allowed } => {
                Message::new("localserver-prop-issue-enum").arg("allowed", allowed.join(", "))
            }
            Self::TooLong { max } => Message::new("localserver-prop-issue-too-long").arg("max", *max as u64),
            Self::NotSha1 => Message::new("localserver-prop-issue-sha1"),
            Self::Motd(m) => m.message(),
            Self::NotInVersion => Message::new("localserver-prop-issue-version"),
        }
    }
}

const fn def(
    key: &'static str,
    ty: PropertyType,
    default: &'static str,
    description_id: &'static str,
    category: PropertyCategory,
) -> PropertyDef {
    PropertyDef { key, ty, default, description_id, restart_required: true, since: None, until: None, category }
}

const fn ranged(mut d: PropertyDef, since: Option<&'static str>, until: Option<&'static str>) -> PropertyDef {
    d.since = since;
    d.until = until;
    d
}

use PropertyCategory as C;
use PropertyType as T;

const BOOL: PropertyType = T::Bool;
const TEXT: PropertyType = T::Text { max_len: 0 };
const fn int(min: i64, max: i64) -> PropertyType {
    T::Int { min, max }
}
const I32_MAX: i64 = i32::MAX as i64;

/// Every known key (some appear twice with disjoint version ranges and different types).
pub const PROPERTIES: &[PropertyDef] = &[
    ranged(
        def("accepts-transfers", BOOL, "false", "localserver-prop-accepts-transfers", C::Network),
        Some("1.20.5"),
        None,
    ),
    def("allow-flight", BOOL, "false", "localserver-prop-allow-flight", C::Players),
    def("allow-nether", BOOL, "true", "localserver-prop-allow-nether", C::World),
    def("broadcast-console-to-ops", BOOL, "true", "localserver-prop-broadcast-console-to-ops", C::Advanced),
    def("broadcast-rcon-to-ops", BOOL, "true", "localserver-prop-broadcast-rcon-to-ops", C::Remote),
    ranged(def("bug-report-link", TEXT, "", "localserver-prop-bug-report-link", C::General), Some("1.21"), None),
    ranged(
        def(
            "difficulty",
            T::Enum(&["peaceful", "easy", "normal", "hard"]),
            "easy",
            "localserver-prop-difficulty",
            C::General,
        ),
        Some("1.14"),
        None,
    ),
    ranged(def("difficulty", int(0, 3), "1", "localserver-prop-difficulty", C::General), None, Some("1.14")),
    def("enable-command-block", BOOL, "false", "localserver-prop-enable-command-block", C::World),
    ranged(
        def("enable-jmx-monitoring", BOOL, "false", "localserver-prop-enable-jmx-monitoring", C::Advanced),
        Some("1.16"),
        None,
    ),
    def("enable-query", BOOL, "false", "localserver-prop-enable-query", C::Remote),
    def("enable-rcon", BOOL, "false", "localserver-prop-enable-rcon", C::Remote),
    ranged(def("enable-status", BOOL, "true", "localserver-prop-enable-status", C::Network), Some("1.16"), None),
    ranged(
        def("enforce-secure-profile", BOOL, "true", "localserver-prop-enforce-secure-profile", C::Players),
        Some("1.19"),
        None,
    ),
    def("enforce-whitelist", BOOL, "false", "localserver-prop-enforce-whitelist", C::Players),
    ranged(
        def(
            "entity-broadcast-range-percentage",
            int(10, 1000),
            "100",
            "localserver-prop-entity-broadcast-range-percentage",
            C::Advanced,
        ),
        Some("1.16"),
        None,
    ),
    def("force-gamemode", BOOL, "false", "localserver-prop-force-gamemode", C::Players),
    ranged(
        def("function-permission-level", int(1, 4), "2", "localserver-prop-function-permission-level", C::Advanced),
        Some("1.14.4"),
        None,
    ),
    ranged(
        def(
            "gamemode",
            T::Enum(&["survival", "creative", "adventure", "spectator"]),
            "survival",
            "localserver-prop-gamemode",
            C::General,
        ),
        Some("1.14"),
        None,
    ),
    ranged(def("gamemode", int(0, 3), "0", "localserver-prop-gamemode", C::General), None, Some("1.14")),
    def("generate-structures", BOOL, "true", "localserver-prop-generate-structures", C::World),
    def("generator-settings", TEXT, "{}", "localserver-prop-generator-settings", C::World),
    def("hardcore", BOOL, "false", "localserver-prop-hardcore", C::General),
    ranged(
        def("hide-online-players", BOOL, "false", "localserver-prop-hide-online-players", C::Network),
        Some("1.18"),
        None,
    ),
    ranged(
        def("initial-disabled-packs", TEXT, "", "localserver-prop-initial-disabled-packs", C::World),
        Some("1.19.3"),
        None,
    ),
    ranged(
        def("initial-enabled-packs", TEXT, "vanilla", "localserver-prop-initial-enabled-packs", C::World),
        Some("1.19.3"),
        None,
    ),
    def("level-name", T::Text { max_len: 255 }, "world", "localserver-prop-level-name", C::World),
    def("level-seed", TEXT, "", "localserver-prop-level-seed", C::World),
    ranged(
        def(
            "level-type",
            T::Enum(&[
                "minecraft:normal",
                "minecraft:flat",
                "minecraft:large_biomes",
                "minecraft:amplified",
                "minecraft:single_biome_surface",
            ]),
            "minecraft:normal",
            "localserver-prop-level-type",
            C::World,
        ),
        Some("1.19"),
        None,
    ),
    ranged(
        def(
            "level-type",
            T::Enum(&["default", "flat", "largeBiomes", "amplified", "buffet", "customized", "default_1_1"]),
            "default",
            "localserver-prop-level-type",
            C::World,
        ),
        None,
        Some("1.19"),
    ),
    ranged(def("log-ips", BOOL, "true", "localserver-prop-log-ips", C::Advanced), Some("1.20.2"), None),
    ranged(
        def(
            "max-chained-neighbor-updates",
            int(-1, I32_MAX),
            "1000000",
            "localserver-prop-max-chained-neighbor-updates",
            C::Advanced,
        ),
        Some("1.19"),
        None,
    ),
    def("max-players", int(0, I32_MAX), "20", "localserver-prop-max-players", C::Players),
    def("max-tick-time", int(-1, i64::MAX), "60000", "localserver-prop-max-tick-time", C::Advanced),
    def("max-world-size", int(1, 29_999_984), "29999984", "localserver-prop-max-world-size", C::World),
    def("motd", T::Motd, "A Minecraft Server", "localserver-prop-motd", C::General),
    def(
        "network-compression-threshold",
        int(-1, I32_MAX),
        "256",
        "localserver-prop-network-compression-threshold",
        C::Network,
    ),
    def("online-mode", BOOL, "true", "localserver-prop-online-mode", C::Players),
    def("op-permission-level", int(0, 4), "4", "localserver-prop-op-permission-level", C::Players),
    ranged(
        def(
            "pause-when-empty-seconds",
            int(0, I32_MAX),
            "60",
            "localserver-prop-pause-when-empty-seconds",
            C::Advanced,
        ),
        Some("1.21.2"),
        None,
    ),
    def("player-idle-timeout", int(0, I32_MAX), "0", "localserver-prop-player-idle-timeout", C::Players),
    def("prevent-proxy-connections", BOOL, "false", "localserver-prop-prevent-proxy-connections", C::Network),
    def("pvp", BOOL, "true", "localserver-prop-pvp", C::General),
    def("query.port", int(1, 65535), "25565", "localserver-prop-query-port", C::Remote),
    def("rate-limit", int(0, I32_MAX), "0", "localserver-prop-rate-limit", C::Network),
    def("rcon.password", T::Secret, "", "localserver-prop-rcon-password", C::Remote),
    def("rcon.port", int(1, 65535), "25575", "localserver-prop-rcon-port", C::Remote),
    ranged(
        def(
            "region-file-compression",
            T::Enum(&["deflate", "lz4", "none"]),
            "deflate",
            "localserver-prop-region-file-compression",
            C::Advanced,
        ),
        Some("1.20.5"),
        None,
    ),
    def("require-resource-pack", BOOL, "false", "localserver-prop-require-resource-pack", C::ResourcePack),
    def("resource-pack", TEXT, "", "localserver-prop-resource-pack", C::ResourcePack),
    ranged(
        def("resource-pack-id", TEXT, "", "localserver-prop-resource-pack-id", C::ResourcePack),
        Some("1.20.3"),
        None,
    ),
    def("resource-pack-prompt", TEXT, "", "localserver-prop-resource-pack-prompt", C::ResourcePack),
    def("resource-pack-sha1", T::Sha1, "", "localserver-prop-resource-pack-sha1", C::ResourcePack),
    def("server-ip", TEXT, "", "localserver-prop-server-ip", C::Network),
    def("server-port", int(1, 65535), "25565", "localserver-prop-server-port", C::Network),
    ranged(
        def("simulation-distance", int(3, 32), "10", "localserver-prop-simulation-distance", C::World),
        Some("1.18"),
        None,
    ),
    def("spawn-animals", BOOL, "true", "localserver-prop-spawn-animals", C::World),
    def("spawn-monsters", BOOL, "true", "localserver-prop-spawn-monsters", C::World),
    def("spawn-npcs", BOOL, "true", "localserver-prop-spawn-npcs", C::World),
    def("spawn-protection", int(0, I32_MAX), "16", "localserver-prop-spawn-protection", C::World),
    ranged(
        def("sync-chunk-writes", BOOL, "true", "localserver-prop-sync-chunk-writes", C::Advanced),
        Some("1.16"),
        None,
    ),
    def("text-filtering-config", TEXT, "", "localserver-prop-text-filtering-config", C::Advanced),
    def("use-native-transport", BOOL, "true", "localserver-prop-use-native-transport", C::Network),
    def("view-distance", int(3, 32), "10", "localserver-prop-view-distance", C::World),
    def("white-list", BOOL, "false", "localserver-prop-white-list", C::Players),
];

/// Numeric form of a release id (`1.20.4` → `[1, 20, 4]`, `1.20.5-pre1` → `[1, 20, 5]`).
/// `None` for snapshots (`24w14a`) and anything else.
pub fn release_key(game: &str) -> Option<Vec<u32>> {
    let base = game.split(['-', ' ']).next().unwrap_or(game);
    let parts: Option<Vec<u32>> = base.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| (2..=4).contains(&p.len()))
}

/// Compares two release ids numerically (`None` when either is not a release id).
pub fn compare_releases(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    let (mut a, mut b) = (release_key(a)?, release_key(b)?);
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    Some(a.cmp(&b))
}

impl PropertyDef {
    /// Whether the key exists in `game` (unknown ids → newest era).
    pub fn applies_to(&self, game: &str) -> bool {
        use std::cmp::Ordering::*;
        let since_ok = self.since.is_none_or(|s| compare_releases(game, s).is_none_or(|o| o != Less));
        let until_ok = self.until.is_none_or(|u| compare_releases(game, u).is_some_and(|o| o == Less));
        since_ok && until_ok
    }

    /// Checks a raw value against the type and bounds.
    pub fn validate(&self, value: &str) -> Result<(), PropertyIssue> {
        match self.ty {
            T::Bool => matches!(value, "true" | "false").then_some(()).ok_or(PropertyIssue::NotBool),
            T::Int { min, max } => {
                let v: i64 = value.trim().parse().map_err(|_| PropertyIssue::NotInteger)?;
                (min..=max).contains(&v).then_some(()).ok_or(PropertyIssue::OutOfRange { min, max })
            }
            T::Text { max_len } => {
                if max_len > 0 && value.chars().count() > max_len {
                    Err(PropertyIssue::TooLong { max: max_len })
                } else {
                    Ok(())
                }
            }
            T::Enum(allowed) => {
                allowed.contains(&value).then_some(()).ok_or(PropertyIssue::NotAllowed { allowed: allowed.to_vec() })
            }
            T::Motd => motd::validate(value).map_err(PropertyIssue::Motd),
            T::Secret => Ok(()),
            T::Sha1 => (value.is_empty() || (value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())))
                .then_some(())
                .ok_or(PropertyIssue::NotSha1),
        }
    }
}

/// Definitions that apply to `game`, sorted by key.
pub fn schema_for(game: &str) -> Vec<&'static PropertyDef> {
    let mut v: Vec<&PropertyDef> = PROPERTIES.iter().filter(|d| d.applies_to(game)).collect();
    v.sort_by_key(|d| d.key);
    v
}

/// Definition of `key` for `game` (`None` = unknown key or not in this version).
pub fn lookup(key: &str, game: &str) -> Option<&'static PropertyDef> {
    PROPERTIES.iter().find(|d| d.key == key && d.applies_to(game))
}

/// Validates one value. Unknown keys (plugins, newer versions) are accepted as text; keys that
/// exist only in other versions report [`PropertyIssue::NotInVersion`].
pub fn validate_value(key: &str, value: &str, game: &str) -> Result<(), PropertyIssue> {
    match lookup(key, game) {
        Some(d) => d.validate(value),
        None if PROPERTIES.iter().any(|d| d.key == key) => Err(PropertyIssue::NotInVersion),
        None => Ok(()),
    }
}

/// Every problem of a properties file for `game`: `(key, issue)`.
pub fn validate_all(props: &Properties, game: &str) -> Vec<(String, PropertyIssue)> {
    let mut out = Vec::new();
    for key in props.keys() {
        let value = props.get(key).unwrap_or_default();
        if let Err(issue) = validate_value(key, value, game) {
            out.push((key.to_owned(), issue));
        }
    }
    out
}

/// Typed value read from the file (or the default), for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypedValue {
    Bool(bool),
    Int(i64),
    Text(String),
}

/// Typed value of `key` (falls back to the default when missing or invalid).
pub fn typed_value(props: &Properties, key: &str, game: &str) -> Option<TypedValue> {
    let d = lookup(key, game)?;
    let raw = props.get(key).filter(|v| d.validate(v).is_ok()).unwrap_or(d.default);
    Some(match d.ty {
        T::Bool => TypedValue::Bool(raw == "true"),
        T::Int { .. } => TypedValue::Int(raw.trim().parse().unwrap_or_default()),
        _ => TypedValue::Text(raw.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_ranges() {
        assert_eq!(lookup("difficulty", "1.12.2").unwrap().ty, int(0, 3));
        assert!(matches!(lookup("difficulty", "1.14").unwrap().ty, T::Enum(_)));
        assert!(matches!(lookup("difficulty", "26.1").unwrap().ty, T::Enum(_)));
        assert!(lookup("simulation-distance", "1.17.1").is_none());
        assert!(lookup("simulation-distance", "1.18").is_some());
        assert!(lookup("simulation-distance", "24w14a").is_some(), "snapshots count as newest");
        assert_eq!(lookup("level-type", "1.16.5").unwrap().default, "default");
        assert_eq!(lookup("level-type", "1.19.4").unwrap().default, "minecraft:normal");
        assert!(lookup("accepts-transfers", "1.20.5-pre1").is_some());
    }

    #[test]
    fn validation() {
        let g = "1.21.4";
        assert!(validate_value("pvp", "true", g).is_ok());
        assert_eq!(validate_value("pvp", "yes", g), Err(PropertyIssue::NotBool));
        assert_eq!(validate_value("server-port", "70000", g), Err(PropertyIssue::OutOfRange { min: 1, max: 65535 }));
        assert_eq!(validate_value("server-port", "abc", g), Err(PropertyIssue::NotInteger));
        assert!(matches!(validate_value("difficulty", "insane", g), Err(PropertyIssue::NotAllowed { .. })));
        assert!(validate_value("difficulty", "2", "1.12.2").is_ok());
        assert_eq!(validate_value("simulation-distance", "8", "1.16.5"), Err(PropertyIssue::NotInVersion));
        assert!(validate_value("my-plugin.key", "anything", g).is_ok());
        assert_eq!(validate_value("resource-pack-sha1", "xyz", g), Err(PropertyIssue::NotSha1));
        assert!(validate_value("resource-pack-sha1", &"a".repeat(40), g).is_ok());
        assert!(validate_value("motd", "a\nb\nc", g).is_err());
    }

    #[test]
    fn validate_whole_file_and_typed_values() {
        let p = Properties::parse("server-port=99999\npvp=false\nview-distance=12\nfoo=bar\n");
        let issues = validate_all(&p, "1.20.1");
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].0, "server-port");
        assert_eq!(typed_value(&p, "pvp", "1.20.1"), Some(TypedValue::Bool(false)));
        assert_eq!(typed_value(&p, "server-port", "1.20.1"), Some(TypedValue::Int(25565)));
        assert_eq!(typed_value(&p, "level-name", "1.20.1"), Some(TypedValue::Text("world".into())));
    }

    #[test]
    fn description_ids_are_derived_from_keys() {
        for d in PROPERTIES {
            assert_eq!(d.description_id, format!("localserver-prop-{}", d.key.replace('.', "-")));
        }
    }
}
