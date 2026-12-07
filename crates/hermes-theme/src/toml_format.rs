//! User themes in TOML (`<data>/themes/*.toml`) and the theme registry.
//!
//! ```toml
//! [meta]
//! name = "Dracula"
//! id = "dracula"
//! base = "dark"          # inherits any missing values
//! schema = 1
//!
//! [colors]
//! bg = "#282A36"
//! accent = "#BD93F9"
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{ContrastIssue, Rgba, Theme, ThemeColors, builtin_theme, builtin_themes, validate_contrast};

/// Largest accepted theme file (untrusted input).
pub const MAX_THEME_FILE_BYTES: u64 = 256 * 1024;
/// Supported format version.
pub const THEME_SCHEMA: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum ThemeError {
    #[error("invalid TOML: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("unsupported schema {0} (maximum {THEME_SCHEMA})")]
    UnsupportedSchema(u32),
    #[error("invalid theme id '{0}': use 1–64 characters a-z, 0-9, '-' or '_'")]
    InvalidId(String),
    #[error("unknown base theme '{0}'")]
    UnknownBase(String),
    #[error("id '{0}' belongs to a built-in theme")]
    ReservedId(String),
    #[error("color '{token}': {source}")]
    Color {
        token: String,
        #[source]
        source: crate::ParseColorError,
    },
    #[error("file too large ({0} bytes)")]
    TooLarge(u64),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTheme {
    meta: RawMeta,
    #[serde(default)]
    colors: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct RawMeta {
    name: String,
    id: String,
    #[serde(default = "default_base")]
    base: String,
    #[serde(default = "default_schema")]
    schema: u32,
}

fn default_base() -> String {
    "dark".to_string()
}

fn default_schema() -> u32 {
    THEME_SCHEMA
}

/// Load result: the (complete) theme and non-fatal warnings.
#[derive(Debug, Clone)]
pub struct LoadedTheme {
    pub theme: Theme,
    /// Unknown tokens (ignored).
    pub unknown_tokens: Vec<String>,
    /// Tokens inherited from `base`.
    pub inherited_tokens: Vec<&'static str>,
    /// Contrast issues. The theme loads anyway; the UI should warn.
    pub contrast: Vec<ContrastIssue>,
    pub path: Option<PathBuf>,
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Parses a TOML theme. Missing tokens come from the `base` theme.
pub fn parse_theme_toml(src: &str) -> Result<LoadedTheme, ThemeError> {
    let raw: RawTheme = toml::from_str(src)?;
    let meta = raw.meta;
    if meta.schema > THEME_SCHEMA || meta.schema == 0 {
        return Err(ThemeError::UnsupportedSchema(meta.schema));
    }
    if !valid_id(&meta.id) {
        return Err(ThemeError::InvalidId(meta.id));
    }
    if builtin_theme(&meta.id).is_some() || meta.id == "dark" {
        return Err(ThemeError::ReservedId(meta.id));
    }
    let base = builtin_theme(&meta.base).ok_or_else(|| ThemeError::UnknownBase(meta.base.clone()))?;

    let mut colors: ThemeColors = base.colors;
    let mut unknown = Vec::new();
    for (token, value) in &raw.colors {
        let parsed: Rgba = value.parse().map_err(|source| ThemeError::Color {
            token: token.clone(),
            source,
        })?;
        if !colors.set(token, parsed) {
            unknown.push(token.clone());
        }
    }
    let inherited = ThemeColors::TOKEN_NAMES
        .iter()
        .copied()
        .filter(|n| !raw.colors.contains_key(*n))
        .collect();
    let name = meta.name.trim();
    let theme = Theme {
        name: if name.is_empty() { meta.id.clone() } else { name.chars().take(64).collect() },
        id: meta.id,
        base: meta.base,
        colors,
    };
    Ok(LoadedTheme {
        contrast: validate_contrast(&theme.colors),
        theme,
        unknown_tokens: unknown,
        inherited_tokens: inherited,
        path: None,
    })
}

/// Reads a theme file, rejecting oversized files.
pub fn load_theme_file(path: &Path) -> Result<LoadedTheme, ThemeError> {
    let len = std::fs::metadata(path)?.len();
    if len > MAX_THEME_FILE_BYTES {
        return Err(ThemeError::TooLarge(len));
    }
    let src = std::fs::read_to_string(path)?;
    let mut loaded = parse_theme_toml(&src)?;
    loaded.path = Some(path.to_path_buf());
    Ok(loaded)
}

/// Built-in themes + user themes.
#[derive(Debug, Clone)]
pub struct ThemeRegistry {
    builtin: Vec<Theme>,
    user: Vec<LoadedTheme>,
}

impl Default for ThemeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ThemeRegistry {
    pub fn new() -> Self {
        Self { builtin: builtin_themes(), user: Vec::new() }
    }

    pub fn builtin(&self) -> &[Theme] {
        &self.builtin
    }

    pub fn user(&self) -> &[LoadedTheme] {
        &self.user
    }

    /// All themes: built-ins first, then user themes (sorted by id).
    pub fn all(&self) -> impl Iterator<Item = &Theme> {
        self.builtin.iter().chain(self.user.iter().map(|l| &l.theme))
    }

    /// Looks up by id. Unknown ids fall back to the default theme.
    pub fn get_or_default(&self, id: &str) -> Theme {
        self.get(id).cloned().unwrap_or_else(|| self.builtin[0].clone())
    }

    pub fn get(&self, id: &str) -> Option<&Theme> {
        self.all().find(|t| t.id == id)
    }

    /// Adds (or replaces, by id) a user theme.
    pub fn insert_user(&mut self, loaded: LoadedTheme) {
        self.user.retain(|t| t.theme.id != loaded.theme.id);
        self.user.push(loaded);
        self.user.sort_by(|a, b| a.theme.id.cmp(&b.theme.id));
    }

    /// Reloads every `*.toml` in `dir` (replacing user themes). A missing directory is not an error.
    /// Returns the files that failed, with the reason.
    pub fn reload_dir(&mut self, dir: &Path) -> Vec<(PathBuf, ThemeError)> {
        self.user.clear();
        let mut failures = Vec::new();
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return failures,
            Err(e) => {
                failures.push((dir.to_path_buf(), ThemeError::Io(e)));
                return failures;
            }
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("toml")))
            .collect();
        paths.sort();
        for p in paths {
            match load_theme_file(&p) {
                Ok(l) => self.insert_user(l),
                Err(e) => failures.push((p, e)),
            }
        }
        failures
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r##"
[meta]
name = "My Purple"
id = "my-purple"
base = "dark"
schema = 1

[colors]
bg = "#1A1426"
surface = "#221A31"
accent = "#BD93F9"
glow = "#FFFFFF"
"##;

    #[test]
    fn parses_and_inherits_from_base() {
        let l = parse_theme_toml(SAMPLE).unwrap();
        let hermes = builtin_theme("hermes").unwrap();
        assert_eq!(l.theme.id, "my-purple");
        assert_eq!(l.theme.name, "My Purple");
        assert_eq!(l.theme.colors.bg, Rgba::hex(0x1A1426));
        assert_eq!(l.theme.colors.accent, Rgba::hex(0xBD93F9));
        assert_eq!(l.theme.colors.text, hermes.colors.text);
        assert_eq!(l.unknown_tokens, vec!["glow".to_string()]);
        assert!(l.inherited_tokens.contains(&"text"));
        assert!(!l.inherited_tokens.contains(&"bg"));
    }

    #[test]
    fn light_base() {
        let l = parse_theme_toml("[meta]\nname='x'\nid='x'\nbase='light'\n").unwrap();
        assert_eq!(l.theme.colors, builtin_theme("light").unwrap().colors);
    }

    #[test]
    fn errors() {
        assert!(matches!(
            parse_theme_toml("[meta]\nname='x'\nid='hermes'\n"),
            Err(ThemeError::ReservedId(_))
        ));
        assert!(matches!(
            parse_theme_toml("[meta]\nname='x'\nid='Bad Id'\n"),
            Err(ThemeError::InvalidId(_))
        ));
        assert!(matches!(
            parse_theme_toml("[meta]\nname='x'\nid='x'\nbase='nope'\n"),
            Err(ThemeError::UnknownBase(_))
        ));
        assert!(matches!(
            parse_theme_toml("[meta]\nname='x'\nid='x'\nschema=2\n"),
            Err(ThemeError::UnsupportedSchema(2))
        ));
        assert!(matches!(
            parse_theme_toml("[meta]\nname='x'\nid='x'\n[colors]\nbg='red'\n"),
            Err(ThemeError::Color { .. })
        ));
        assert!(matches!(parse_theme_toml("nope = ["), Err(ThemeError::Toml(_))));
    }

    #[test]
    fn low_contrast_theme_still_loads_with_issues() {
        let l = parse_theme_toml("[meta]\nname='x'\nid='x'\n[colors]\ntext='#30343A'\n").unwrap();
        assert!(!l.contrast.is_empty());
    }

    #[test]
    fn registry_reload_dir() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.toml"), SAMPLE).unwrap();
        std::fs::write(dir.path().join("broken.toml"), "[meta]\n").unwrap();
        std::fs::write(dir.path().join("ignored.txt"), "x").unwrap();
        let mut reg = ThemeRegistry::new();
        let failures = reg.reload_dir(dir.path());
        assert_eq!(failures.len(), 1);
        assert_eq!(reg.user().len(), 1);
        assert_eq!(reg.all().count(), 7);
        assert_eq!(reg.get_or_default("my-purple").name, "My Purple");
        assert_eq!(reg.get_or_default("missing").id, "hermes");
        assert!(reg.user()[0].path.is_some());
        // A missing directory is not an error.
        assert!(reg.reload_dir(&dir.path().join("nope")).is_empty());
        assert!(reg.user().is_empty());
    }

    #[test]
    fn rejects_oversized_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.toml");
        std::fs::write(&p, vec![b'#'; (MAX_THEME_FILE_BYTES + 1) as usize]).unwrap();
        assert!(matches!(load_theme_file(&p), Err(ThemeError::TooLarge(_))));
    }
}
