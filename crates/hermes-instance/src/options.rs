//! `options.txt` parser/writer (`docs/04` §8.5–8.6).
//!
//! Preserves every line byte for byte (unknown options, mod `key_` lines, comments, blank lines)
//! and their order; only lines changed through [`OptionsFile::set`] are re-rendered. The detected
//! line ending is kept.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{InstanceError, Result, io_err};
use crate::keys::{Binding, KeyCodec, compare_versions};
use crate::lock::ensure_not_running;

pub const OPTIONS_FILE: &str = "options.txt";
pub const OPTIONS_BACKUP: &str = "options.txt.hermes-bak";
/// Keybinds waiting for the first launch (`docs/04` §8.6, strategy A).
pub const PENDING_OPTIONS_FILE: &str = ".hermes/pending-options.json";
const MAX_OPTIONS_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    /// `key:value` split on the first `:`. `raw` is `None` once modified.
    Entry {
        key: String,
        value: String,
        raw: Option<String>,
    },
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionsFile {
    lines: Vec<Line>,
    crlf: bool,
    trailing_newline: bool,
}

impl Default for OptionsFile {
    fn default() -> Self {
        Self { lines: Vec::new(), crlf: false, trailing_newline: true }
    }
}

impl OptionsFile {
    pub fn parse(text: &str) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let crlf = text.contains("\r\n");
        let trailing_newline = text.is_empty() || text.ends_with('\n');
        let body = text.strip_suffix('\n').map(|t| t.strip_suffix('\r').unwrap_or(t)).unwrap_or(text);
        let lines = if body.is_empty() && text.is_empty() {
            Vec::new()
        } else {
            body.split('\n')
                .map(|l| {
                    let l = l.strip_suffix('\r').unwrap_or(l);
                    match l.split_once(':') {
                        Some((k, v)) if !k.is_empty() => {
                            Line::Entry { key: k.to_owned(), value: v.to_owned(), raw: Some(l.to_owned()) }
                        }
                        _ => Line::Other(l.to_owned()),
                    }
                })
                .collect()
        };
        Self { lines, crlf, trailing_newline }
    }

    pub fn render(&self) -> String {
        let nl = if self.crlf { "\r\n" } else { "\n" };
        let mut out = String::new();
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push_str(nl);
            }
            match line {
                Line::Entry { raw: Some(raw), .. } => out.push_str(raw),
                Line::Entry { key, value, raw: None } => {
                    out.push_str(key);
                    out.push(':');
                    out.push_str(value);
                }
                Line::Other(raw) => out.push_str(raw),
            }
        }
        if self.trailing_newline && !self.lines.is_empty() {
            out.push_str(nl);
        }
        out
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.lines.iter().find_map(|l| match l {
            Line::Entry { key: k, value, .. } if k == key => Some(value.as_str()),
            _ => None,
        })
    }

    /// Sets the value in place (keeping position) or appends at the end.
    pub fn set(&mut self, key: &str, value: &str) {
        for l in &mut self.lines {
            if let Line::Entry { key: k, value: v, raw } = l
                && k == key
            {
                if v != value {
                    *v = value.to_owned();
                    *raw = None;
                }
                return;
            }
        }
        self.lines.push(Line::Entry { key: key.to_owned(), value: value.to_owned(), raw: None });
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.lines.iter().filter_map(|l| match l {
            Line::Entry { key, value, .. } => Some((key.as_str(), value.as_str())),
            Line::Other(_) => None,
        })
    }

    /// `version` (DataVersion). Without it the game replaces the file with defaults.
    pub fn data_version(&self) -> Option<i32> {
        self.get("version")?.trim().parse().ok()
    }

    /// Codec detected from existing keybind values (`key.` prefix ⇒ named 1.13+ format).
    pub fn detect_codec(&self) -> Option<KeyCodec> {
        let mut any = false;
        for (k, v) in self.entries() {
            if k.starts_with("key_") {
                any = true;
                if v.starts_with("key.") || v.starts_with("scancode.") {
                    return Some(KeyCodec::Named);
                }
            }
        }
        any.then_some(KeyCodec::Lwjgl2Numeric)
    }

    /// All `key_*` lines as `(action id, parsed binding)`. Unparseable values yield `None`.
    pub fn bindings(&self, codec: KeyCodec) -> Vec<(String, Option<Binding>)> {
        self.entries()
            .filter_map(|(k, v)| {
                let action = k.strip_prefix("key_")?;
                Some((action.to_owned(), Binding::decode(v, codec)))
            })
            .collect()
    }

    pub fn set_binding(&mut self, action: &str, binding: &Binding, codec: KeyCodec) {
        self.set(&format!("key_{action}"), &binding.encode(codec));
    }

    /// Reads `<gameDir>/options.txt` (`None` if missing).
    pub fn load(game_dir: &Path) -> Result<Option<Self>> {
        let path = game_dir.join(OPTIONS_FILE);
        if !path.exists() {
            return Ok(None);
        }
        let len = std::fs::metadata(&path).map_err(io_err(&path))?.len();
        if len > MAX_OPTIONS_BYTES {
            return Err(InstanceError::LimitExceeded(format!("options.txt is {len} bytes")));
        }
        let bytes = std::fs::read(&path).map_err(io_err(&path))?;
        Ok(Some(Self::parse(&String::from_utf8_lossy(&bytes))))
    }

    /// Writes safely: refuses while the game runs or when `version` is missing (the game would
    /// discard the file); backs up to `options.txt.hermes-bak`; atomic write.
    pub fn save(&self, instance_dir: &Path, game_dir: &Path) -> Result<()> {
        self.write(instance_dir, game_dir, true)
    }

    /// Gives a file without `version` the one `game_version` needs (see [`needs_data_version`]),
    /// as the first line: a file Hermes creates before the first launch, or an incomplete one.
    pub fn prepare_for(&mut self, game_version: &str) {
        if self.data_version().is_some() {
            return;
        }
        if let Some(dv) = minimum_data_version(game_version) {
            let value = dv.to_string();
            self.lines.insert(0, Line::Entry { key: "version".into(), value, raw: None });
        }
    }

    /// [`Self::save`] for an instance of `game_version`: `version` is only required by the
    /// versions that read it (1.13+); older ones keep files without it.
    pub fn save_for(&self, instance_dir: &Path, game_dir: &Path, game_version: &str) -> Result<()> {
        self.write(instance_dir, game_dir, needs_data_version(game_version))
    }

    fn write(&self, instance_dir: &Path, game_dir: &Path, require_version: bool) -> Result<()> {
        ensure_not_running(instance_dir)?;
        if require_version && self.data_version().is_none() {
            return Err(InstanceError::OptionsWithoutVersion);
        }
        let path = game_dir.join(OPTIONS_FILE);
        if path.exists() {
            let bak = game_dir.join(OPTIONS_BACKUP);
            std::fs::copy(&path, &bak).map_err(io_err(&bak))?;
        }
        hermes_store::write_atomic(&path, self.render().as_bytes())?;
        Ok(())
    }
}

/// `true` when the game data-fixes `options.txt` by its `version` line and needs it to read the
/// named (1.13+) keybind values; older versions read the file as is.
pub fn needs_data_version(game_version: &str) -> bool {
    KeyCodec::for_version(game_version) == KeyCodec::Named
}

/// A `version` (DataVersion) for a new `options.txt` of `game_version`: the first release of its
/// line (never above the real one, so the game at most re-runs fixers that do not touch keybinds).
/// `None` before 1.13, where the line is not needed.
pub fn minimum_data_version(game_version: &str) -> Option<i32> {
    use std::cmp::Ordering;
    const FIRST_RELEASES: [(&str, i32); 9] = [
        ("1.21", 3953),
        ("1.20", 3463),
        ("1.19", 3105),
        ("1.18", 2860),
        ("1.17", 2724),
        ("1.16", 2566),
        ("1.15", 2225),
        ("1.14", 1952),
        ("1.13", 1519),
    ];
    if !needs_data_version(game_version) {
        return None;
    }
    let dv = FIRST_RELEASES
        .iter()
        .find(|(v, _)| matches!(compare_versions(game_version, v), Some(Ordering::Greater | Ordering::Equal)))
        .map_or(1519, |(_, dv)| *dv);
    Some(dv)
}

/// Keybinds the user chose while `options.txt` could not be written (the game was running).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PendingOptions {
    /// `action id` → binding in the 1.13+ named form (converted by the codec on apply).
    pub bindings: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

impl PendingOptions {
    fn path(instance_dir: &Path) -> PathBuf {
        instance_dir.join(PENDING_OPTIONS_FILE)
    }

    pub fn load(instance_dir: &Path) -> Result<Option<Self>> {
        let p = Self::path(instance_dir);
        if !p.exists() {
            return Ok(None);
        }
        Ok(Some(hermes_store::read_json(&p)?))
    }

    pub fn save(&self, instance_dir: &Path) -> Result<()> {
        hermes_store::write_json(&Self::path(instance_dir), self)?;
        Ok(())
    }

    /// Writes these options into `opts` (bindings are stored in the named form and converted to
    /// the file's codec).
    pub fn apply_to(&self, opts: &mut OptionsFile, codec: KeyCodec) {
        for (action, value) in &self.bindings {
            if let Some(b) = Binding::decode(value, KeyCodec::Named) {
                opts.set_binding(action, &b, codec);
            }
        }
        if let Some(lang) = &self.lang {
            opts.set("lang", lang);
        }
    }

    /// Removes the pending file (missing is fine).
    pub fn clear(instance_dir: &Path) -> Result<()> {
        let p = Self::path(instance_dir);
        match std::fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io_err(&p)(e)),
            _ => Ok(()),
        }
    }

    /// Applies pending options once the game is closed (after a session, or when the Controls tab
    /// opens), creating `options.txt` if the game has not written one yet. Returns `true` if
    /// applied; `false` when nothing was pending. Fails with [`InstanceError::Running`] while the
    /// game runs (the changes stay pending).
    pub fn apply_if_ready(instance_dir: &Path, game_dir: &Path, game_version: &str) -> Result<bool> {
        let Some(pending) = Self::load(instance_dir)? else { return Ok(false) };
        ensure_not_running(instance_dir)?;
        let mut opts = OptionsFile::load(game_dir)?.unwrap_or_default();
        let codec = opts.detect_codec().unwrap_or_else(|| KeyCodec::for_version(game_version));
        opts.prepare_for(game_version);
        pending.apply_to(&mut opts, codec);
        opts.save_for(instance_dir, game_dir, game_version)?;
        Self::clear(instance_dir)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeyRef;

    const SAMPLE: &str = "version:3955\r\nlang:pt_br\r\n# odd line\r\n\r\nkey_key.forward:key.keyboard.w\r\nkey_key.journeymap.map_toggle_alt:key.keyboard.j\r\nsomeModOption:a:b:c\r\n";

    #[test]
    fn preserves_everything_untouched() {
        let o = OptionsFile::parse(SAMPLE);
        assert_eq!(o.render(), SAMPLE);
        assert_eq!(o.get("someModOption"), Some("a:b:c"));
        assert_eq!(o.data_version(), Some(3955));
        let lf = "a:1\nb:2";
        assert_eq!(OptionsFile::parse(lf).render(), lf);
    }

    #[test]
    fn changes_only_touched_lines() {
        let mut o = OptionsFile::parse(SAMPLE);
        o.set_binding("key.forward", &Binding::key(KeyRef::keyboard("up")), KeyCodec::Named);
        o.set("newOption", "true");
        let out = o.render();
        assert_eq!(out, SAMPLE.replace("key.keyboard.w", "key.keyboard.up") + "newOption:true\r\n");
    }

    #[test]
    fn refuses_without_version_and_backs_up() {
        let d = tempfile::tempdir().unwrap();
        let g = d.path().join(".minecraft");
        std::fs::create_dir_all(&g).unwrap();
        let o = OptionsFile::parse("key_key.jump:57\n");
        assert!(matches!(o.save(d.path(), &g), Err(InstanceError::OptionsWithoutVersion)));
        std::fs::write(g.join(OPTIONS_FILE), SAMPLE).unwrap();
        let mut o = OptionsFile::load(&g).unwrap().unwrap();
        o.set("lang", "en_us");
        o.save(d.path(), &g).unwrap();
        assert_eq!(std::fs::read_to_string(g.join(OPTIONS_BACKUP)).unwrap(), SAMPLE);
        assert!(std::fs::read_to_string(g.join(OPTIONS_FILE)).unwrap().contains("lang:en_us\r\n"));
    }

    #[test]
    fn pending_applied_after_first_launch() {
        let d = tempfile::tempdir().unwrap();
        let g = d.path().join(".minecraft");
        std::fs::create_dir_all(&g).unwrap();
        let p =
            PendingOptions { bindings: vec![("key.jump".into(), "key.keyboard.j".into())], lang: Some("pt_br".into()) };
        p.save(d.path()).unwrap();
        std::fs::write(g.join(OPTIONS_FILE), "version:1343\nkey_key.jump:57\n").unwrap();
        assert!(PendingOptions::apply_if_ready(d.path(), &g, "1.12.2").unwrap());
        let text = std::fs::read_to_string(g.join(OPTIONS_FILE)).unwrap();
        assert_eq!(text, "version:1343\nkey_key.jump:36\nlang:pt_br\n");
        assert!(PendingOptions::load(d.path()).unwrap().is_none());
        // Nothing pending any more.
        assert!(!PendingOptions::apply_if_ready(d.path(), &g, "1.12.2").unwrap());
    }

    #[test]
    fn pending_creates_options_before_the_first_launch() {
        let d = tempfile::tempdir().unwrap();
        let g = d.path().join(".minecraft");
        std::fs::create_dir_all(&g).unwrap();
        let p = PendingOptions { bindings: vec![("key.jump".into(), "key.keyboard.j".into())], lang: None };
        p.save(d.path()).unwrap();
        assert!(PendingOptions::apply_if_ready(d.path(), &g, "1.20.1").unwrap());
        let text = std::fs::read_to_string(g.join(OPTIONS_FILE)).unwrap();
        assert_eq!(text, "version:3463\nkey_key.jump:key.keyboard.j\n");
        // Before 1.13: numeric codes and no `version` line.
        p.save(d.path()).unwrap();
        std::fs::remove_file(g.join(OPTIONS_FILE)).unwrap();
        assert!(PendingOptions::apply_if_ready(d.path(), &g, "1.7.10").unwrap());
        assert_eq!(std::fs::read_to_string(g.join(OPTIONS_FILE)).unwrap(), "key_key.jump:36\n");
    }

    #[test]
    fn data_version_per_release_line() {
        assert_eq!(minimum_data_version("1.12.2"), None);
        assert_eq!(minimum_data_version("1.13"), Some(1519));
        assert_eq!(minimum_data_version("1.16.5"), Some(2566));
        assert_eq!(minimum_data_version("1.21.4"), Some(3953));
        assert_eq!(minimum_data_version("26.3"), Some(3953));
        assert_eq!(minimum_data_version("24w14a"), Some(1519));
        assert!(!needs_data_version("b1.7.3"));
    }
}
