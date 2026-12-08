//! Game log lines: parsing of the vanilla/log4j text layout and the session history in
//! `.minecraft/logs/`.

use std::io::Read as _;
use std::path::{Path, PathBuf};

/// Level of a log line (the Logs tab filters on it). `Sandbox` marks broker/policy events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogKind {
    Debug,
    Info,
    Warn,
    Error,
    Sandbox,
}

impl LogKind {
    pub const ALL: [LogKind; 5] = [LogKind::Info, LogKind::Warn, LogKind::Error, LogKind::Sandbox, LogKind::Debug];

    pub fn label(self) -> &'static str {
        match self {
            LogKind::Debug => "DEBUG",
            LogKind::Info => "INFO",
            LogKind::Warn => "WARN",
            LogKind::Error => "ERROR",
            LogKind::Sandbox => "SANDBOX",
        }
    }

    pub fn parse(s: &str) -> Option<LogKind> {
        match s.trim().to_ascii_uppercase().as_str() {
            "TRACE" | "DEBUG" => Some(LogKind::Debug),
            "INFO" => Some(LogKind::Info),
            "WARN" | "WARNING" => Some(LogKind::Warn),
            "ERROR" | "FATAL" | "SEVERE" => Some(LogKind::Error),
            "SANDBOX" => Some(LogKind::Sandbox),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogLine {
    /// `HH:MM:SS` (empty for continuation lines such as stack traces).
    pub time: String,
    pub kind: LogKind,
    pub thread: String,
    pub text: String,
    /// Launcher-generated line (sandbox event, exit summary) localized at render time.
    pub message: Option<hermes_core::Message>,
}

impl LogLine {
    pub fn new(time: impl Into<String>, kind: LogKind, thread: impl Into<String>, text: impl Into<String>) -> Self {
        Self { time: time.into(), kind, thread: thread.into(), text: text.into(), message: None }
    }

    /// A launcher line whose text is a Fluent message (`text` keeps the id for search/copy).
    pub fn localized(
        time: impl Into<String>,
        kind: LogKind,
        thread: impl Into<String>,
        message: hermes_core::Message,
    ) -> Self {
        Self { time: time.into(), kind, thread: thread.into(), text: message.id.clone(), message: Some(message) }
    }

    /// Parses `[12:41:02] [Render thread/INFO]: text` (vanilla layout) or
    /// `[12:41:02] [main/INFO] [Loader/]: text` (Forge). Anything else becomes an INFO line that
    /// inherits `prev_kind` (stack traces keep the ERROR colour).
    pub fn parse(raw: &str, prev_kind: Option<LogKind>) -> LogLine {
        let line = raw.trim_end_matches(['\r', '\n']);
        if let Some(rest) = line.strip_prefix('[')
            && let Some((time, rest)) = rest.split_once(']')
            && time.len() <= 12
            && time.chars().all(|c| c.is_ascii_digit() || c == ':' || c == '.')
            && let Some(rest) = rest.trim_start().strip_prefix('[')
            && let Some((tl, rest)) = rest.split_once(']')
            && let Some((thread, level)) = tl.rsplit_once('/')
            && let Some(kind) = LogKind::parse(level)
        {
            let text = rest.split_once(": ").map(|(_, t)| t).unwrap_or(rest.trim_start_matches(':')).trim_start();
            return LogLine::new(time.get(..8).unwrap_or(time), kind, thread, text);
        }
        let kind = match prev_kind {
            Some(LogKind::Error) if line.starts_with(['\t', ' ']) || line.starts_with("Caused by") => LogKind::Error,
            _ if line.contains("Exception") && !line.contains(' ') => LogKind::Error,
            _ => LogKind::Info,
        };
        LogLine::new("", kind, "", line)
    }
}

/// A past session log (`logs/latest.log` or `logs/<date>-<n>.log.gz`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFile {
    pub path: PathBuf,
    pub name: String,
    pub modified: Option<std::time::SystemTime>,
    pub compressed: bool,
}

/// Lists `.minecraft/logs/*.log[.gz]`, newest first.
pub fn list_log_files(game_dir: &Path) -> Vec<LogFile> {
    let dir = game_dir.join("logs");
    let Ok(rd) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut out: Vec<LogFile> = rd
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let compressed = name.ends_with(".log.gz");
            (name.ends_with(".log") || compressed).then(|| LogFile {
                modified: e.metadata().and_then(|m| m.modified()).ok(),
                path: e.path(),
                name,
                compressed,
            })
        })
        .collect();
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.name.cmp(&a.name)));
    out
}

/// Maximum bytes read from one log file (untrusted size).
pub const MAX_LOG_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum lines kept for a past session.
pub const MAX_LOG_LINES: usize = 100_000;

/// Reads and parses a log file. `.gz` files are not decompressed (no gzip dependency in the app):
/// they return a single explanatory line id `None` and the caller shows a localized notice.
pub fn read_log_file(file: &LogFile) -> std::io::Result<Option<Vec<LogLine>>> {
    if file.compressed {
        return Ok(None);
    }
    let f = std::fs::File::open(&file.path)?;
    let mut bytes = Vec::new();
    f.take(MAX_LOG_BYTES).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut out = Vec::new();
    let mut prev = None;
    for raw in text.lines() {
        let line = LogLine::parse(raw, prev);
        prev = Some(line.kind);
        out.push(line);
        if out.len() >= MAX_LOG_LINES {
            break;
        }
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vanilla_layout() {
        let l = LogLine::parse("[12:41:07] [Render thread/WARN]: Detected outdated driver", None);
        assert_eq!(l.time, "12:41:07");
        assert_eq!(l.kind, LogKind::Warn);
        assert_eq!(l.thread, "Render thread");
        assert_eq!(l.text, "Detected outdated driver");
    }

    #[test]
    fn parses_forge_layout_and_continuations() {
        let l = LogLine::parse("[12:41:02] [main/ERROR] [mixin/]: boom", None);
        assert_eq!(l.kind, LogKind::Error);
        assert_eq!(l.thread, "main");
        assert_eq!(l.text, "boom");
        let c = LogLine::parse("\tat net.minecraft.Foo.bar(Foo.java:1)", Some(LogKind::Error));
        assert_eq!(c.kind, LogKind::Error);
        assert!(c.time.is_empty());
        let plain = LogLine::parse("hello world", Some(LogKind::Warn));
        assert_eq!(plain.kind, LogKind::Info);
    }

    #[test]
    fn lists_and_reads_logs() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("logs")).unwrap();
        std::fs::write(d.path().join("logs/latest.log"), "[10:00:00] [main/INFO]: a\n[10:00:01] [main/ERROR]: b\n")
            .unwrap();
        std::fs::write(d.path().join("logs/2026-12-01-1.log.gz"), b"x").unwrap();
        std::fs::write(d.path().join("logs/notes.txt"), b"x").unwrap();
        let files = list_log_files(d.path());
        assert_eq!(files.len(), 2);
        let latest = files.iter().find(|f| f.name == "latest.log").unwrap();
        let lines = read_log_file(latest).unwrap().unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].kind, LogKind::Error);
        let gz = files.iter().find(|f| f.compressed).unwrap();
        assert!(read_log_file(gz).unwrap().is_none());
    }
}
