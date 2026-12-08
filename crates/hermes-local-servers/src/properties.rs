//! Lossless `.properties` reader/writer (`server.properties`), following the
//! `java.util.Properties` format (public Java SE API documentation):
//!
//! - a logical line may span several natural lines: a line ending in an **odd** number of
//!   backslashes continues on the next one, whose leading whitespace is dropped;
//! - `#`/`!` as the first non-blank character start a comment; blank lines are ignored;
//! - the key ends at the first unescaped `=`, `:` or whitespace; whitespace and one `=`/`:`
//!   separate it from the value;
//! - escapes: `\t \n \r \f \uXXXX`, and `\x` → `x` for any other character.
//!
//! [`Properties`] keeps every line it read: comments, blank lines, order, unknown keys and the
//! exact text (escapes, continuations) of entries that were not modified are written back
//! byte-for-byte. Modified and new entries are written the way `Properties.store` does,
//! escaping `= : # !`, leading spaces and **every non-ASCII character as `\uXXXX`**, so `§`
//! colour codes and accents survive whatever charset the server reads the file with
//! (ISO-8859-1 before 1.18, UTF-8 later).

use std::fmt::Write as _;
use std::path::Path;

use crate::error::{Result, io_err};

/// Upper bound for a properties file read from disk.
pub const MAX_PROPERTIES_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    /// Comment, blank or anything kept verbatim (natural lines joined with the file newline).
    Raw(String),
    Entry(Entry),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    key: String,
    value: String,
    /// Original text (natural lines joined with the file newline); `None` once modified.
    raw: Option<String>,
}

/// A parsed properties file. See the module docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Properties {
    lines: Vec<Line>,
    newline: &'static str,
    trailing_newline: bool,
}

impl Default for Properties {
    fn default() -> Self {
        Self { lines: Vec::new(), newline: "\n", trailing_newline: true }
    }
}

impl Properties {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses text (already decoded).
    pub fn parse(text: &str) -> Self {
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let trailing_newline = text.is_empty() || text.ends_with('\n');
        let body = text.strip_suffix('\n').map(|t| t.strip_suffix('\r').unwrap_or(t)).unwrap_or(text);
        let natural: Vec<&str> = if text.is_empty() {
            Vec::new()
        } else {
            body.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect()
        };
        let mut lines = Vec::new();
        let mut i = 0;
        while i < natural.len() {
            let first = natural[i];
            let trimmed = first.trim_start_matches([' ', '\t', '\x0c']);
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
                lines.push(Line::Raw(first.to_owned()));
                i += 1;
                continue;
            }
            // Join continuation lines.
            let mut raw = first.to_owned();
            let mut logical = trimmed.to_owned();
            while ends_with_odd_backslashes(&logical) && i + 1 < natural.len() {
                logical.pop();
                i += 1;
                raw.push_str(newline);
                raw.push_str(natural[i]);
                logical.push_str(natural[i].trim_start_matches([' ', '\t', '\x0c']));
            }
            if ends_with_odd_backslashes(&logical) {
                // A dangling continuation at EOF is dropped by Java.
                logical.pop();
            }
            let (key, value) = split_key_value(&logical);
            lines.push(Line::Entry(Entry { key: unescape(key), value: unescape(value), raw: Some(raw) }));
            i += 1;
        }
        Self { lines, newline, trailing_newline }
    }

    /// Decodes bytes as UTF-8, falling back to ISO-8859-1 (what pre-1.18 servers wrote).
    pub fn parse_bytes(bytes: &[u8]) -> Self {
        let text = match std::str::from_utf8(bytes) {
            Ok(s) => s.to_owned(),
            Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
        };
        Self::parse(text.strip_prefix('\u{feff}').unwrap_or(&text))
    }

    /// Reads a file (missing file → empty properties).
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::metadata(path) {
            Ok(m) if m.len() > MAX_PROPERTIES_BYTES => {
                return Err(crate::LocalServerError::LimitExceeded(format!(
                    "{} is larger than {MAX_PROPERTIES_BYTES} bytes",
                    path.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::new()),
            Err(e) => return Err(io_err(path)(e)),
        }
        let bytes = std::fs::read(path).map_err(io_err(path))?;
        Ok(Self::parse_bytes(&bytes))
    }

    /// Writes atomically (ASCII only, see the module docs).
    pub fn save(&self, path: &Path) -> Result<()> {
        hermes_store::write_atomic(path, self.to_string().as_bytes())?;
        Ok(())
    }

    /// Value of `key` (the last occurrence wins, as in Java).
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries_rev().find(|e| e.key == key).map(|e| e.value.as_str())
    }

    pub fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Sets `key`: updates its last occurrence in place (keeping its position), or appends it.
    pub fn set(&mut self, key: &str, value: &str) {
        for line in self.lines.iter_mut().rev() {
            if let Line::Entry(e) = line
                && e.key == key
            {
                if e.value != value {
                    e.value = value.to_owned();
                    e.raw = None;
                }
                return;
            }
        }
        self.lines.push(Line::Entry(Entry { key: key.to_owned(), value: value.to_owned(), raw: None }));
    }

    /// Removes every occurrence of `key`. Returns whether it existed.
    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.lines.len();
        self.lines.retain(|l| !matches!(l, Line::Entry(e) if e.key == key));
        before != self.lines.len()
    }

    /// `(key, value)` in file order (duplicates included).
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.lines.iter().filter_map(|l| match l {
            Line::Entry(e) => Some((e.key.as_str(), e.value.as_str())),
            Line::Raw(_) => None,
        })
    }

    /// Distinct keys in file order.
    pub fn keys(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for (k, _) in self.iter() {
            if !out.contains(&k) {
                out.push(k);
            }
        }
        out
    }

    fn entries_rev(&self) -> impl Iterator<Item = &Entry> {
        self.lines.iter().rev().filter_map(|l| match l {
            Line::Entry(e) => Some(e),
            Line::Raw(_) => None,
        })
    }
}

impl std::fmt::Display for Properties {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                f.write_str(self.newline)?;
            }
            match line {
                Line::Raw(s) => f.write_str(s)?,
                Line::Entry(Entry { raw: Some(raw), .. }) => f.write_str(raw)?,
                Line::Entry(Entry { key, value, raw: None }) => {
                    f.write_str(&escape(key, true))?;
                    f.write_char('=')?;
                    f.write_str(&escape(value, false))?;
                }
            }
        }
        if self.trailing_newline && !self.lines.is_empty() {
            f.write_str(self.newline)?;
        }
        Ok(())
    }
}

fn ends_with_odd_backslashes(s: &str) -> bool {
    s.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

/// Splits a logical line (leading whitespace already removed) into raw key and raw value.
fn split_key_value(line: &str) -> (&str, &str) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut key_end = bytes.len();
    let mut has_sep = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'=' | b':' => {
                key_end = i;
                has_sep = true;
                break;
            }
            b' ' | b'\t' | b'\x0c' => {
                key_end = i;
                break;
            }
            _ => i += 1,
        }
    }
    let key_end = key_end.min(bytes.len());
    let mut j = key_end;
    // Whitespace, then at most one '='/':' (unless it already ended the key), then whitespace.
    while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\x0c') {
        j += 1;
    }
    if !has_sep && j < bytes.len() && matches!(bytes[j], b'=' | b':') {
        j += 1;
    } else if has_sep {
        j = key_end + 1;
    }
    while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\x0c') {
        j += 1;
    }
    (&line[..key_end], &line[j.min(line.len())..])
}

/// Resolves escapes (`\uXXXX` included; a malformed `\u` keeps the text as is).
pub fn unescape(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut units: Vec<u16> = Vec::new();
    let flush = |units: &mut Vec<u16>, out: &mut String| {
        if !units.is_empty() {
            out.extend(char::decode_utf16(units.drain(..)).map(|r| r.unwrap_or('\u{fffd}')));
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' || i + 1 >= chars.len() {
            flush(&mut units, &mut out);
            out.push(c);
            i += 1;
            continue;
        }
        let n = chars[i + 1];
        if n == 'u' {
            let hex: String = chars.iter().skip(i + 2).take(4).collect();
            if hex.len() == 4
                && let Ok(v) = u16::from_str_radix(&hex, 16)
            {
                units.push(v);
                i += 6;
                continue;
            }
        }
        flush(&mut units, &mut out);
        out.push(match n {
            't' => '\t',
            'n' => '\n',
            'r' => '\r',
            'f' => '\x0c',
            other => other,
        });
        i += 2;
    }
    flush(&mut units, &mut out);
    out
}

/// Escapes like `Properties.store`: `\\`, control characters, `= : # !`, leading space (and
/// every space in keys), non-ASCII as `\uXXXX` (UTF-16 units).
pub fn escape(s: &str, is_key: bool) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for (i, c) in s.chars().enumerate() {
        match c {
            ' ' if i == 0 || is_key => out.push_str("\\ "),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\x0c' => out.push_str("\\f"),
            '=' | ':' | '#' | '!' => {
                out.push('\\');
                out.push(c);
            }
            c if (' '..='~').contains(&c) => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    let _ = write!(out, "\\u{u:04X}");
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "#Minecraft server properties\n#Sun Dec 08 12:00:00 BRT 2026\n\n! bang comment\nenable-jmx-monitoring=false\nmotd=\\u00A7aHello \\u00A7lWorld\\nline two\nresource-pack=https\\://example.com/pack.zip\nlevel-name = world\nweird\\ key\\=x : value with spaces  \nlong=first \\\n    second \\\n  third\nmy-plugin-setting=kept\nempty=\n";

    #[test]
    fn round_trip_is_byte_exact() {
        let p = Properties::parse(SAMPLE);
        assert_eq!(p.to_string(), SAMPLE);
        let crlf = SAMPLE.replace('\n', "\r\n");
        assert_eq!(Properties::parse(&crlf).to_string(), crlf);
        let no_trailing = SAMPLE.trim_end_matches('\n');
        assert_eq!(Properties::parse(no_trailing).to_string(), no_trailing);
    }

    #[test]
    fn values_are_unescaped() {
        let p = Properties::parse(SAMPLE);
        assert_eq!(p.get("motd"), Some("§aHello §lWorld\nline two"));
        assert_eq!(p.get("resource-pack"), Some("https://example.com/pack.zip"));
        assert_eq!(p.get("level-name"), Some("world"));
        assert_eq!(p.get("weird key=x"), Some("value with spaces  "));
        assert_eq!(p.get("long"), Some("first second third"));
        assert_eq!(p.get("empty"), Some(""));
        assert_eq!(p.get("my-plugin-setting"), Some("kept"));
        assert_eq!(p.get("missing"), None);
    }

    #[test]
    fn set_preserves_everything_else() {
        let mut p = Properties::parse(SAMPLE);
        p.set("level-name", "Mundo Épico");
        p.set("motd", "§cRed\n§bBlue: ação");
        p.set("new-key", " leading");
        let out = p.to_string();
        assert!(out.is_ascii(), "{out}");
        assert!(out.contains("level-name=Mundo \\u00C9pico\n"), "{out}");
        assert!(out.contains("motd=\\u00A7cRed\\n\\u00A7bBlue\\: a\\u00E7\\u00E3o\n"), "{out}");
        assert!(out.ends_with("new-key=\\ leading\n"), "{out}");
        // Untouched lines are byte-identical, in the same order.
        assert!(out.starts_with("#Minecraft server properties\n#Sun Dec 08"));
        assert!(out.contains("long=first \\\n    second \\\n  third\n"));
        assert!(out.contains("weird\\ key\\=x : value with spaces  \n"));
        let back = Properties::parse(&out);
        assert_eq!(back.get("level-name"), Some("Mundo Épico"));
        assert_eq!(back.get("motd"), Some("§cRed\n§bBlue: ação"));
        assert_eq!(back.get("new-key"), Some(" leading"));
        assert_eq!(back.get("long"), Some("first second third"));
    }

    #[test]
    fn same_value_keeps_raw_text() {
        let mut p = Properties::parse(SAMPLE);
        p.set("resource-pack", "https://example.com/pack.zip");
        assert_eq!(p.to_string(), SAMPLE);
    }

    #[test]
    fn last_duplicate_wins_and_remove_drops_all() {
        let mut p = Properties::parse("a=1\nb=2\na=3\n");
        assert_eq!(p.get("a"), Some("3"));
        p.set("a", "4");
        assert_eq!(p.to_string(), "a=1\nb=2\na=4\n");
        assert!(p.remove("a"));
        assert_eq!(p.to_string(), "b=2\n");
        assert_eq!(p.keys(), vec!["b"]);
    }

    #[test]
    fn separators_and_escapes() {
        let p =
            Properties::parse("k1 v1\nk2:v2\nk3 = = v3\nk4\\:x=\\u0041\\t\\\\\nsurrogate=\\uD83D\\uDE00\nbad=\\u12\n");
        assert_eq!(p.get("k1"), Some("v1"));
        assert_eq!(p.get("k2"), Some("v2"));
        assert_eq!(p.get("k3"), Some("= v3"));
        assert_eq!(p.get("k4:x"), Some("A\t\\"));
        assert_eq!(p.get("surrogate"), Some("😀"));
        assert_eq!(p.get("bad"), Some("u12"));
        let mut q = Properties::new();
        q.set("emoji", "😀");
        assert_eq!(q.to_string(), "emoji=\\uD83D\\uDE00\n");
    }

    #[test]
    fn latin1_and_bom_fallbacks() {
        let p = Properties::parse_bytes(b"motd=Ol\xe1\n");
        assert_eq!(p.get("motd"), Some("Olá"));
        let p = Properties::parse_bytes("\u{feff}a=b\n".as_bytes());
        assert_eq!(p.get("a"), Some("b"));
    }

    #[test]
    fn empty_and_missing_files() {
        assert_eq!(Properties::parse("").to_string(), "");
        let dir = tempfile::tempdir().unwrap();
        let p = Properties::load(&dir.path().join("server.properties")).unwrap();
        assert_eq!(p, Properties::new());
        let mut p = p;
        p.set("server-port", "25565");
        p.save(&dir.path().join("server.properties")).unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("server.properties")).unwrap(), "server-port=25565\n");
    }
}
