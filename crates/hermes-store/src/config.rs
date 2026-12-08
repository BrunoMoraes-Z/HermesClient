//! Global launcher configuration (`config.toml`, in the config folder).
//!
//! Every field has `#[serde(default)]`: a partial or old file loads with defaults for whatever
//! is missing. Incompatible changes go in as steps in [`GlobalConfig::MIGRATIONS`].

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
