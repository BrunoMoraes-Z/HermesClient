//! Incremental parser for the game's console output (docs/01 §6.12).
//!
//! - log4j2 XML events (`<log4j:Event logger=".." timestamp=".." level=".." thread="..">`
//!   with `<log4j:Message>`/`<log4j:Throwable>`, CDATA or escaped text), possibly
//!   split across lines/reads;
//! - plain lines (`[12:34:56] [main/INFO]: msg`, Forge `[..] [main/INFO] [FML]: msg`,
//!   stack traces, `System.out` prints), with a level heuristic.
//!
//! Every message goes through a [`Redactor`] before it leaves the parser.

use hermes_core::{LogLevel, SecretString};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// Which pipe a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogStream {
    Stdout,
    Stderr,
}

/// A parsed log entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    /// Event time (log4j XML) when known.
    #[serde(with = "time::serde::rfc3339::option")]
    pub time: Option<OffsetDateTime>,
    pub level: LogLevel,
    pub thread: Option<String>,
    pub logger: Option<String>,
    /// Redacted message (may span several lines, e.g. with a stack trace).
    pub message: String,
    pub stream: LogStream,
}

/// Replaces secrets (access token...) with a mask.
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    secrets: Vec<SecretString>,
}

impl Redactor {
    pub fn new(secrets: impl IntoIterator<Item = SecretString>) -> Self {
        // Very short values (offline dummy tokens such as "0") would mangle normal text.
        Self { secrets: secrets.into_iter().filter(|s| s.expose().len() >= 8).collect() }
    }

    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for s in &self.secrets {
            if out.contains(s.expose()) {
                out = out.replace(s.expose(), SecretString::MASK);
            }
        }
        out
    }
}

/// Line-oriented incremental parser. Feed complete lines (without the newline).
#[derive(Debug)]
pub struct LogParser {
    stream: LogStream,
    redactor: Redactor,
    /// Pending XML event text.
    event: Option<String>,
}

const EVENT_OPEN: &str = "<log4j:Event";
const EVENT_CLOSE: &str = "</log4j:Event>";
/// Defensive cap for an unterminated XML event.
const MAX_EVENT_BYTES: usize = 1024 * 1024;

impl LogParser {
    pub fn new(stream: LogStream, redactor: Redactor) -> Self {
        Self { stream, redactor, event: None }
    }

    /// Parses one line; returns zero or more finished entries.
    pub fn push_line(&mut self, line: &str) -> Vec<LogLine> {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut out = Vec::new();
        if let Some(buf) = &mut self.event {
            buf.push('\n');
            buf.push_str(line);
            if line.contains(EVENT_CLOSE) || buf.len() > MAX_EVENT_BYTES {
                let text = self.event.take().unwrap_or_default();
                out.extend(self.finish_event(&text));
            }
            return out;
        }
        if let Some(pos) = line.find(EVENT_OPEN) {
            let before = &line[..pos];
            if !before.trim().is_empty() {
                out.push(self.plain(before));
            }
            let rest = &line[pos..];
            if rest.contains(EVENT_CLOSE) {
                out.extend(self.finish_event(rest));
            } else {
                self.event = Some(rest.to_owned());
            }
            return out;
        }
        if line.trim().is_empty() {
            return out;
        }
        out.push(self.plain(line));
        out
    }

    /// Flushes a pending (unterminated) event at end of stream.
    pub fn finish(&mut self) -> Vec<LogLine> {
        match self.event.take() {
            Some(text) => vec![self.plain(&text)],
            None => Vec::new(),
        }
    }

    fn finish_event(&self, text: &str) -> Option<LogLine> {
        let head_end = text.find('>')?;
        let head = &text[..head_end];
        let attr = |name: &str| attribute(head, name).map(|v| unescape(&v));
        let level = attr("level").map_or(LogLevel::Info, |l| parse_level(&l).unwrap_or(LogLevel::Info));
        let time = attr("timestamp")
            .and_then(|t| t.parse::<i128>().ok())
            .and_then(|ms| OffsetDateTime::from_unix_timestamp_nanos(ms * 1_000_000).ok());
        let mut message = element(text, "log4j:Message").unwrap_or_default();
        if let Some(t) = element(text, "log4j:Throwable") {
            if !message.is_empty() {
                message.push('\n');
            }
            message.push_str(t.trim_end());
        }
        Some(LogLine {
            time,
            level,
            thread: attr("thread"),
            logger: attr("logger"),
            message: self.redactor.redact(&message),
            stream: self.stream,
        })
    }

    fn plain(&self, line: &str) -> LogLine {
        let (thread, level, logger, msg) = parse_pattern_line(line);
        let level = level.unwrap_or_else(|| guess_level(line, self.stream));
        LogLine { time: None, level, thread, logger, message: self.redactor.redact(msg), stream: self.stream }
    }
}

fn parse_level(s: &str) -> Option<LogLevel> {
    Some(match s.trim().to_ascii_uppercase().as_str() {
        "TRACE" | "ALL" | "FINEST" | "FINER" => LogLevel::Trace,
        "DEBUG" | "FINE" | "CONFIG" => LogLevel::Debug,
        "INFO" => LogLevel::Info,
        "WARN" | "WARNING" => LogLevel::Warn,
        "ERROR" | "FATAL" | "SEVERE" => LogLevel::Error,
        _ => return None,
    })
}

/// `[12:34:56] [main/INFO]: msg` or `[12:34:56] [main/INFO] [FML]: msg`.
fn parse_pattern_line(line: &str) -> (Option<String>, Option<LogLevel>, Option<String>, &str) {
    let none = (None, None, None, line);
    let Some(rest) = line.strip_prefix('[') else { return none };
    let Some((_time, rest)) = rest.split_once("] [") else { return none };
    let Some((tl, rest)) = rest.split_once(']') else { return none };
    let Some((thread, level)) = tl.rsplit_once('/') else { return none };
    let Some(level) = parse_level(level) else { return none };
    let (logger, msg) = match rest.strip_prefix(" [").and_then(|r| r.split_once("]:")) {
        Some((logger, msg)) => (Some(logger.to_owned()), msg),
        None => (None, rest.strip_prefix(':').unwrap_or(rest)),
    };
    (Some(thread.to_owned()), Some(level), logger, msg.strip_prefix(' ').unwrap_or(msg))
}

/// Heuristic for lines without structure.
fn guess_level(line: &str, stream: LogStream) -> LogLevel {
    let t = line.trim_start();
    let upper_has = |w: &str| {
        line.contains(&format!("[{w}]")) || line.contains(&format!("/{w}]")) || line.contains(&format!(" {w} "))
    };
    if upper_has("ERROR") || upper_has("FATAL") || upper_has("SEVERE") {
        return LogLevel::Error;
    }
    if t.starts_with("at ")
        || t.starts_with("Caused by:")
        || t.starts_with("... ")
        || t.starts_with("Exception in thread")
    {
        return LogLevel::Error;
    }
    if (t.contains("Exception") || t.contains("Error:")) && !t.contains(' ') {
        return LogLevel::Error;
    }
    if t.split_whitespace().next().is_some_and(|w| w.ends_with("Exception:") || w.ends_with("Error:")) {
        return LogLevel::Error;
    }
    if upper_has("WARN") || upper_has("WARNING") {
        return LogLevel::Warn;
    }
    if upper_has("DEBUG") {
        return LogLevel::Debug;
    }
    match stream {
        LogStream::Stdout => LogLevel::Info,
        LogStream::Stderr => LogLevel::Warn,
    }
}

/// Value of `name="..."` in an XML start tag.
fn attribute(head: &str, name: &str) -> Option<String> {
    let mut search = head;
    let pat = format!("{name}=\"");
    loop {
        let i = search.find(&pat)?;
        let boundary = i == 0 || search.as_bytes()[i - 1].is_ascii_whitespace();
        let rest = &search[i + pat.len()..];
        if boundary {
            let end = rest.find('"')?;
            return Some(rest[..end].to_owned());
        }
        search = rest;
    }
}

/// Text content of `<tag>...</tag>` (CDATA sections unwrapped, entities decoded).
fn element(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close).map_or(text.len(), |e| start + e);
    let inner = &text[start..end];
    let mut out = String::new();
    let mut rest = inner;
    while let Some(cs) = rest.find("<![CDATA[") {
        out.push_str(&unescape(&rest[..cs]));
        let body = &rest[cs + 9..];
        match body.find("]]>") {
            Some(ce) => {
                out.push_str(&body[..ce]);
                rest = &body[ce + 3..];
            }
            None => {
                out.push_str(body);
                rest = "";
            }
        }
    }
    out.push_str(&unescape(rest));
    Some(out)
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser() -> LogParser {
        LogParser::new(LogStream::Stdout, Redactor::new([SecretString::new("secret-token-xyz")]))
    }

    fn feed(p: &mut LogParser, text: &str) -> Vec<LogLine> {
        let mut v: Vec<LogLine> = text.lines().flat_map(|l| p.push_line(l)).collect();
        v.extend(p.finish());
        v
    }

    #[test]
    fn parses_multiline_xml_event_with_cdata() {
        let mut p = parser();
        let out = feed(
            &mut p,
            r#"<log4j:Event logger="net.minecraft.client.Minecraft" timestamp="1700000000123" level="INFO" thread="Render thread">
  <log4j:Message><![CDATA[Setting user: Steve]]></log4j:Message>
</log4j:Event>"#,
        );
        assert_eq!(out.len(), 1);
        let l = &out[0];
        assert_eq!(l.level, LogLevel::Info);
        assert_eq!(l.thread.as_deref(), Some("Render thread"));
        assert_eq!(l.logger.as_deref(), Some("net.minecraft.client.Minecraft"));
        assert_eq!(l.message, "Setting user: Steve");
        assert_eq!(l.time.unwrap().unix_timestamp(), 1_700_000_000);
    }

    #[test]
    fn single_line_event_escaped_text_and_throwable() {
        let mut p = parser();
        let out = feed(
            &mut p,
            "<log4j:Event logger=\"a.b\" timestamp=\"1\" level=\"ERROR\" thread=\"main\"><log4j:Message>x &lt; y &amp; z</log4j:Message><log4j:Throwable><![CDATA[java.lang.RuntimeException: boom\n\tat a.b(c.java:1)\n]]></log4j:Throwable></log4j:Event>",
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].level, LogLevel::Error);
        assert_eq!(out[0].message, "x < y & z\njava.lang.RuntimeException: boom\n\tat a.b(c.java:1)");
    }

    #[test]
    fn interleaved_plain_lines_and_redaction() {
        let mut p = parser();
        let out = feed(
            &mut p,
            "Hello from a mod: secret-token-xyz\n<log4j:Event logger=\"x\" timestamp=\"2\" level=\"WARN\" thread=\"t\">\n<log4j:Message><![CDATA[token=secret-token-xyz]]></log4j:Message>\n</log4j:Event>\n\tat foo.Bar.baz(Bar.java:3)\n[12:34:56] [Server thread/WARN] [FML]: careful\n[12:00:00] [main/INFO]: plain info",
        );
        assert_eq!(out.len(), 5);
        assert_eq!(out[0].message, "Hello from a mod: ********");
        assert_eq!(out[0].level, LogLevel::Info);
        assert_eq!(out[1].message, "token=********");
        assert_eq!(out[1].level, LogLevel::Warn);
        assert_eq!(out[2].level, LogLevel::Error);
        assert_eq!(
            (out[3].thread.as_deref(), out[3].level, out[3].logger.as_deref()),
            (Some("Server thread"), LogLevel::Warn, Some("FML"))
        );
        assert_eq!(out[3].message, "careful");
        assert_eq!(
            (out[4].thread.as_deref(), out[4].level, out[4].message.as_str()),
            (Some("main"), LogLevel::Info, "plain info")
        );
    }

    #[test]
    fn unterminated_event_is_flushed_as_plain() {
        let mut p = parser();
        let out = feed(&mut p, "<log4j:Event logger=\"x\" level=\"INFO\" thread=\"t\">\n<log4j:Message>half");
        assert_eq!(out.len(), 1);
        assert!(out[0].message.contains("half"));
    }

    #[test]
    fn stderr_defaults_to_warn_and_short_secrets_are_ignored() {
        let mut p = LogParser::new(LogStream::Stderr, Redactor::new([SecretString::new("0")]));
        let out = feed(&mut p, "something 0 happened");
        assert_eq!(out[0].level, LogLevel::Warn);
        assert_eq!(out[0].message, "something 0 happened");
    }
}
