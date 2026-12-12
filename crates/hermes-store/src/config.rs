//! Global launcher configuration (`config.toml`, in the config folder).
//!
//! Every field has `#[serde(default)]`: a partial or old file loads with defaults for whatever
//! is missing. Incompatible changes go in as steps in [`GlobalConfig::MIGRATIONS`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hermes_core::instance::GcPreset;
use hermes_core::{Locale, SandboxProfile, UpdateChannel};
use serde::{Deserialize, Serialize};

use crate::DataDirs;
use crate::migrate::{self, Migrated, MigrationError, MigrationFn};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalConfig {
    pub schema_version: u32,
    /// UI language. `None` = follow the OS (negotiated, falling back to `en-US`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<Locale>,
    pub appearance: AppearanceConfig,
    pub java: JavaDefaults,
    pub sandbox: SandboxDefaults,
    pub downloads: DownloadConfig,
    pub updates: UpdatesConfig,
    pub library: LibraryConfig,
    /// Opt-in features (all off by default).
    pub features: FeaturesConfig,
    /// Window and process behaviour (close button, system tray).
    pub behavior: BehaviorConfig,
    /// Diagnostics (`[advanced]`): the log level chosen in Settings → Advanced.
    pub advanced: AdvancedConfig,
    /// Launcher keyboard shortcuts changed by the user (`[shortcuts]`): action id → chords in GPUI
    /// keystroke format (`"ctrl-k"`, `"alt-left"`). Actions not listed keep their defaults; an empty
    /// list unbinds the action. Ids and chords are validated by the app (unknown ones are ignored).
    #[serde(skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "lenient_shortcuts")]
    pub shortcuts: BTreeMap<String, Vec<String>>,
}

/// How the library groups its instances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LibraryGroupBy {
    /// The user's groups (collapsible, drag and drop between them).
    #[default]
    Group,
    Loader,
    GameVersion,
    None,
}

/// Order of the instances inside each library section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LibrarySort {
    Name,
    #[default]
    LastPlayed,
    PlayTime,
    /// Creation (or import) date.
    Created,
    GameVersion,
}

impl LibrarySort {
    /// The natural direction of each sort: A→Z for names, newest/most first for the others.
    pub fn default_descending(self) -> bool {
        !matches!(self, Self::Name)
    }
}

/// Library view preferences. Unknown values (a newer launcher) fall back to the defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryConfig {
    #[serde(deserialize_with = "lenient")]
    pub group_by: LibraryGroupBy,
    #[serde(deserialize_with = "lenient")]
    pub sort: LibrarySort,
    pub descending: bool,
}

impl Default for LibraryConfig {
    fn default() -> Self {
        Self { group_by: LibraryGroupBy::default(), sort: LibrarySort::default(), descending: true }
    }
}

/// Deserializes a value, using its default when it is not understood.
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let v = toml::Value::deserialize(d)?;
    Ok(T::deserialize(v).unwrap_or_default())
}

/// Deserializes `[shortcuts]` leniently: a single string counts as a one-chord list, and entries of
/// any other shape (or non-string chords) are dropped with a warning instead of failing the file.
fn lenient_shortcuts<'de, D>(d: D) -> Result<BTreeMap<String, Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut out = BTreeMap::new();
    let toml::Value::Table(table) = toml::Value::deserialize(d)? else {
        tracing::warn!("config: [shortcuts] is not a table; ignored");
        return Ok(out);
    };
    for (action, value) in table {
        let chords = match value {
            toml::Value::String(s) => vec![s],
            toml::Value::Array(items) => items
                .into_iter()
                .filter_map(|i| match i {
                    toml::Value::String(s) => Some(s),
                    other => {
                        tracing::warn!("config: shortcut '{action}': ignored non-string chord {other}");
                        None
                    }
                })
                .collect(),
            other => {
                tracing::warn!("config: shortcut '{action}': ignored value {other}");
                continue;
            }
        };
        out.insert(action, chords);
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// Theme id (`hermes-theme`): `hermes`, `light`, `dracula`, ... or a user theme.
    pub theme: String,
    /// `#RRGGBB` accent color overriding the theme's `accent*`. `None` = theme's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    pub reduce_motion: bool,
}

/// Java defaults inherited by instances (Global → Instance inheritance).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JavaDefaults {
    pub min_memory_mb: u32,
    pub max_memory_mb: u32,
    pub gc: GcPreset,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra_jvm_args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SandboxDefaults {
    /// Profile applied to new instances.
    pub profile: SandboxProfile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadConfig {
    /// Total concurrent downloads.
    pub max_parallel: usize,
    /// Concurrent downloads per host.
    pub max_per_host: usize,
}

/// Launcher self-update preferences (`hermes-update`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatesConfig {
    /// Check for a new version at startup.
    pub auto_check: bool,
    pub channel: UpdateChannel,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self { auto_check: true, channel: UpdateChannel::Stable }
    }
}

/// Opt-in features. Every flag defaults to off, and a missing `[features]` table (files written
/// by older versions) loads as all-off.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FeaturesConfig {
    /// "Server Hub": administer Minecraft servers through RCON and the Pterodactyl/Pelican
    /// panel (`hermes-servers`).
    pub server_hub: bool,
    /// "Share world": play with friends on a world opened to LAN through a peer-to-peer tunnel
    /// (`hermes-tunnel`), without opening router ports.
    pub share_world: bool,
}

/// Window and process behaviour (`[behavior]`). A missing table loads as the defaults.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BehaviorConfig {
    /// The window's close button hides the launcher to the system tray (notification area)
    /// instead of closing it. Off by default: closing the window then closes the launcher, but
    /// running games keep running (the process stays alive without a window until they exit).
    pub close_to_tray: bool,
}

/// Verbosity of the launcher's log (`tracing` level).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    /// Every level, least to most verbose.
    pub const ALL: [LogLevel; 5] = [Self::Error, Self::Warn, Self::Info, Self::Debug, Self::Trace];

    /// The directive `tracing_subscriber::EnvFilter` understands (`"info"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }
}

/// Diagnostics preferences (`[advanced]`). A missing table loads as the defaults.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AdvancedConfig {
    /// Log level picked by the user. `None` = the default: the `RUST_LOG` environment variable
    /// when set, else `info`. An unknown value (a newer launcher) loads as `None`.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub log_level: Option<LogLevel>,
}

impl Default for GlobalConfig {
    fn default() -> Self {
        Self {
            schema_version: Self::SCHEMA_VERSION,
            language: None,
            appearance: AppearanceConfig::default(),
            java: JavaDefaults::default(),
            sandbox: SandboxDefaults::default(),
            downloads: DownloadConfig::default(),
            updates: UpdatesConfig::default(),
            library: LibraryConfig::default(),
            features: FeaturesConfig::default(),
            behavior: BehaviorConfig::default(),
            advanced: AdvancedConfig::default(),
            shortcuts: BTreeMap::new(),
        }
    }
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self { theme: "hermes".to_owned(), accent_color: None, reduce_motion: false }
    }
}

impl Default for JavaDefaults {
    fn default() -> Self {
        Self { min_memory_mb: 512, max_memory_mb: 4096, gc: GcPreset::G1, extra_jvm_args: Vec::new() }
    }
}

impl Default for SandboxDefaults {
    fn default() -> Self {
        Self { profile: SandboxProfile::Balanced }
    }
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self { max_parallel: 16, max_per_host: 8 }
    }
}

impl GlobalConfig {
    pub const FILE_NAME: &'static str = "config.toml";
    /// Steps `v1 → v2`, ... (empty: version 1 is current).
    pub const MIGRATIONS: &'static [MigrationFn] = &[];
    pub const SCHEMA_VERSION: u32 = Self::MIGRATIONS.len() as u32 + 1;

    pub fn path(dirs: &DataDirs) -> PathBuf {
        dirs.config_file()
    }

    /// Effective UI locale: the configured one, or negotiated from the OS tag `os_locale`.
    pub fn effective_locale(&self, os_locale: Option<&str>) -> Locale {
        self.language.unwrap_or_else(|| os_locale.map(Locale::negotiate).unwrap_or_default())
    }

    /// Loads `config.toml`; if missing, returns the default (without writing it).
    pub fn load(dirs: &DataDirs) -> Result<Migrated<Self>, MigrationError> {
        Self::load_from(&Self::path(dirs))
    }

    pub fn load_from(path: &Path) -> Result<Migrated<Self>, MigrationError> {
        if !path.exists() {
            return Ok(Migrated {
                value: Self::default(),
                from_version: Self::SCHEMA_VERSION,
                backup: None,
                read_only: false,
            });
        }
        let mut m: Migrated<Self> = migrate::load_toml_migrated(path, Self::MIGRATIONS)?;
        m.value.sanitize();
        Ok(m)
    }

    pub fn save(&self, dirs: &DataDirs) -> crate::Result<()> {
        self.save_to(&Self::path(dirs))
    }

    pub fn save_to(&self, path: &Path) -> crate::Result<()> {
        let mut out = self.clone();
        if out.schema_version < Self::SCHEMA_VERSION {
            out.schema_version = Self::SCHEMA_VERSION;
        }
        crate::write_toml(path, &out)
    }

    /// Fixes out-of-range values (hand-edited file).
    pub fn sanitize(&mut self) {
        let d = DownloadConfig::default();
        if self.downloads.max_parallel == 0 || self.downloads.max_parallel > 256 {
            self.downloads.max_parallel = d.max_parallel;
        }
        self.downloads.max_per_host = self.downloads.max_per_host.clamp(1, self.downloads.max_parallel);
        let j = &mut self.java;
        j.max_memory_mb = j.max_memory_mb.max(256);
        j.min_memory_mb = j.min_memory_mb.min(j.max_memory_mb);
        if let Some(c) = &self.appearance.accent_color
            && !is_hex_color(c)
        {
            self.appearance.accent_color = None;
        }
    }
}

fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_prefs_roundtrip_and_tolerate_unknown_values() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = DataDirs::at(dir.path());
        let cfg = GlobalConfig {
            library: LibraryConfig { group_by: LibraryGroupBy::Loader, sort: LibrarySort::Name, descending: false },
            ..GlobalConfig::default()
        };
        cfg.save(&dirs).unwrap();
        assert_eq!(GlobalConfig::load(&dirs).unwrap().value.library, cfg.library);

        let path = GlobalConfig::path(&dirs);
        std::fs::write(
            &path,
            "[library]
group_by = \"color\"
sort = \"game-version\"
descending = true
",
        )
        .unwrap();
        let lib = GlobalConfig::load(&dirs).unwrap().value.library;
        assert_eq!(lib.group_by, LibraryGroupBy::Group, "unknown value: default");
        assert_eq!(lib.sort, LibrarySort::GameVersion);
        assert!(LibrarySort::LastPlayed.default_descending());
        assert!(!LibrarySort::Name.default_descending());
    }

    #[test]
    fn default_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = DataDirs::at(dir.path());
        let loaded = GlobalConfig::load(&dirs).unwrap();
        assert_eq!(loaded.value, GlobalConfig::default());

        let mut cfg = GlobalConfig::default();
        cfg.appearance.theme = "dracula".into();
        cfg.appearance.accent_color = Some("#BD93F9".into());
        cfg.java.max_memory_mb = 8192;
        cfg.java.gc = GcPreset::ZgcGenerational;
        cfg.java.extra_jvm_args = vec!["-XX:+UseStringDeduplication".into()];
        cfg.sandbox.profile = SandboxProfile::Strict;
        cfg.downloads.max_parallel = 32;
        cfg.language = Some(Locale::PtBr);
        cfg.updates = UpdatesConfig { auto_check: false, channel: UpdateChannel::Prerelease };
        cfg.features.server_hub = true;
        cfg.behavior.close_to_tray = true;
        cfg.advanced.log_level = Some(LogLevel::Debug);
        cfg.save(&dirs).unwrap();

        let text = std::fs::read_to_string(GlobalConfig::path(&dirs)).unwrap();
        assert!(text.contains("schema_version = 1"), "{text}");
        assert!(text.contains("language = \"pt-BR\""), "{text}");
        let back = GlobalConfig::load(&dirs).unwrap();
        assert_eq!(back.value, cfg);
        assert!(!back.read_only);
    }

    #[test]
    fn partial_file_uses_defaults_and_sanitizes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        std::fs::write(
            &p,
            "[appearance]\naccent_color = \"red\"\n[downloads]\nmax_parallel = 0\nmax_per_host = 99\n[java]\nmin_memory_mb = 9000\nmax_memory_mb = 2048\n",
        )
        .unwrap();
        let c = GlobalConfig::load_from(&p).unwrap().value;
        assert_eq!(c.appearance.theme, "hermes");
        assert_eq!(c.appearance.accent_color, None);
        assert_eq!(c.downloads.max_parallel, 16);
        assert_eq!(c.downloads.max_per_host, 16);
        assert_eq!(c.java.min_memory_mb, 2048);
        assert_eq!(c.sandbox.profile, SandboxProfile::Balanced);
        assert_eq!(c.language, None);
        assert!(!c.features.server_hub, "opt-in features default to off");
        assert!(!c.features.share_world, "opt-in features default to off");
        assert!(!c.behavior.close_to_tray, "closing the window does not hide to the tray by default");
        assert_eq!(c.advanced.log_level, None, "the log level defaults to RUST_LOG");
    }

    #[test]
    fn unknown_log_level_falls_back_to_default() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        std::fs::write(&p, "[advanced]\nlog_level = \"verbose\"\n").unwrap();
        assert_eq!(GlobalConfig::load_from(&p).unwrap().value.advanced.log_level, None);
        std::fs::write(&p, "[advanced]\nlog_level = \"trace\"\n").unwrap();
        assert_eq!(GlobalConfig::load_from(&p).unwrap().value.advanced.log_level, Some(LogLevel::Trace));
    }

    #[test]
    fn shortcuts_roundtrip_and_old_files_load() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = DataDirs::at(dir.path());
        // A file written before `[shortcuts]` existed: no overrides.
        let path = GlobalConfig::path(&dirs);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "schema_version = 1
[appearance]
theme = \"light\"
",
        )
        .unwrap();
        let old = GlobalConfig::load(&dirs).unwrap().value;
        assert!(old.shortcuts.is_empty());
        assert_eq!(old.appearance.theme, "light");

        // Defaults are not written.
        GlobalConfig::default().save(&dirs).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("[shortcuts]"));

        let mut cfg = GlobalConfig::default();
        cfg.shortcuts.insert("go-back".into(), vec!["alt-left".into(), "escape".into()]);
        cfg.shortcuts.insert("new-instance".into(), Vec::new());
        cfg.save(&dirs).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[shortcuts]"), "{text}");
        assert_eq!(GlobalConfig::load(&dirs).unwrap().value.shortcuts, cfg.shortcuts);
    }

    #[test]
    fn malformed_shortcuts_are_dropped_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        std::fs::write(
            &p,
            "[shortcuts]
command-palette = \"ctrl-p\"
go-back = [\"alt-left\", 3, \"ctrl-escape\"]
bad = 7
future-action = [\"f6\"]
[downloads]
max_parallel = 4
",
        )
        .unwrap();
        let c = GlobalConfig::load_from(&p).unwrap().value;
        assert_eq!(c.shortcuts["command-palette"], vec!["ctrl-p".to_owned()]);
        assert_eq!(c.shortcuts["go-back"], vec!["alt-left".to_owned(), "ctrl-escape".to_owned()]);
        assert!(!c.shortcuts.contains_key("bad"));
        // Unknown ids are kept here (the app ignores them) so a newer launcher's entries survive.
        assert_eq!(c.shortcuts["future-action"], vec!["f6".to_owned()]);
        assert_eq!(c.downloads.max_parallel, 4);
    }

    #[test]
    fn effective_locale_falls_back_to_english() {
        let mut c = GlobalConfig::default();
        assert_eq!(c.effective_locale(None), Locale::EnUs);
        assert_eq!(c.effective_locale(Some("pt-BR")), Locale::PtBr);
        assert_eq!(c.effective_locale(Some("de-DE")), Locale::EnUs);
        c.language = Some(Locale::EnUs);
        assert_eq!(c.effective_locale(Some("pt-BR")), Locale::EnUs);
    }
}
