//! Server console lines as a console UI shows them: terminal noise removed, the server's own
//! `[time LEVEL]:` prefix parsed into a time and a [`LogLevel`] (and removed from the message),
//! multi-line messages (stack traces) attached to the line that started them.
//!
//! The raw input is one line of a server's interactive console as Wings forwards it (or a log
//! file line): it may carry the jline prompt (`> `) that the server redraws around every log line,
//! cursor/erase escapes, `\r` overwrites, ANSI colours and `§` codes. Colours are kept
//! ([`StyledText`]); everything else is reduced to the text a terminal would show
//! ([`sanitize_terminal`]).
//!
//! Recognised prefixes:
//!
//! | Software | Prefix |
//! | --- | --- |
//! | Paper, Spigot, Purpur, Folia, Velocity, Waterfall | `[14:18:19 INFO]: ` (Velocity: `[14:18:19 INFO] [plugin]: `) |
//! | Vanilla, Fabric, Quilt | `[14:18:19] [Server thread/INFO]: ` |
//! | Forge, NeoForge | `[14:18:19] [main/INFO] [net.minecraft.server.Main/]: `, `[14Dec2024 14:18:19.123] [main/INFO] [...]: ` |
//! | BungeeCord, old CraftBukkit | `14:18:19 [INFO] `, `2024-12-14 14:18:19 [INFO] ` |
//! | Wings / Pelican daemon | `[Pterodactyl Daemon]: `, `[Pelican Daemon]: ` |

use hermes_core::LogLevel;

use crate::text::{StyledText, sanitize_terminal};

/// What a console line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    /// Starts with the server's own log prefix (time and level parsed).
    Server,
    /// A line without prefix right after a [`LineKind::Server`] line (stack trace, multi-line
    /// message): inherits its time and level.
    Continuation,
    /// A message of the panel daemon (`[Pterodactyl Daemon]: ...`).
    Daemon,
    /// The server's console echoing a command typed at its prompt (`> list`); the text is the
    /// command.
    Echo,
    /// Anything else (output before the logger starts, scripts of the startup command...).
    Plain,
}

/// One console line, ready to display.
#[derive(Debug, Clone, PartialEq)]
pub struct LogLine {
    pub kind: LineKind,
    /// `HH:MM:SS` printed by the server (inherited by continuations). `None`: the UI shows the
    /// time the line was received.
    pub time: Option<String>,
    pub level: LogLevel,
    /// The message without the prefix (colours kept).
    pub text: StyledText,
}

impl LogLine {
    /// Plain text of the message.
    pub fn plain(&self) -> String {
        self.text.plain()
    }
}

/// Parses console lines in order, attaching prefix-less lines to the previous server line.
#[derive(Debug, Clone, Default)]
pub struct LogParser {
    /// Time and level of the last [`LineKind::Server`] line, while continuations may follow.
    last: Option<(String, LogLevel)>,
}

impl LogParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets the previous line (the console was cleared or reconnected).
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Parses the next raw line. `None` when nothing is left to show (a bare prompt, an empty
    /// line, pure terminal control output).
    pub fn push(&mut self, raw: &str) -> Option<LogLine> {
        let mut line = parse_line(raw)?;
        match line.kind {
            LineKind::Server => {
                self.last = line.time.clone().map(|t| (t, line.level));
            }
            LineKind::Plain => {
                if let Some((time, level)) = &self.last {
                    line.kind = LineKind::Continuation;
                    line.time = Some(time.clone());
                    line.level = *level;
                }
            }
            LineKind::Daemon | LineKind::Echo | LineKind::Continuation => self.last = None,
        }
        Some(line)
    }
}

/// Parses one raw line on its own (no continuation tracking; see [`LogParser`]).
pub fn parse_line(raw: &str) -> Option<LogLine> {
    let styled = StyledText::parse(&sanitize_terminal(raw));
    let plain = styled.plain();
    if plain.trim().is_empty() {
        return None;
    }
    let (prompt, had_prompt) = prompt_len(&plain);
    let rest: String = plain.chars().skip(prompt).collect();

    if let Some(skip) = daemon_prefix(&rest) {
        let text = styled.skip_chars(prompt + skip).trim();
        return Some(LogLine { kind: LineKind::Daemon, time: None, level: LogLevel::Info, text });
    }
    if let Some(p) = server_prefix(&rest) {
        let mut text = styled.skip_chars(prompt + p.len).trim();
        if let Some(tag) = p.tag {
            text.prepend_plain(&format!("[{tag}] "));
        }
        return Some(LogLine { kind: LineKind::Server, time: Some(p.time), level: p.level, text });
    }
    if had_prompt {
        // `> list`: the console echoing what was typed at its prompt. Only the first `>` and the
        // spaces after it belong to the prompt.
        let skip = plain.chars().take_while(|c| c.is_whitespace()).count() + 1;
        let text = styled.skip_chars(skip).trim();
        if text.is_empty() {
            return None;
        }
        return Some(LogLine { kind: LineKind::Echo, time: None, level: LogLevel::Info, text });
    }
    let level = if looks_like_stack_trace(&plain) { LogLevel::Error } else { LogLevel::Info };
    // Leading indentation (stack frames) is kept.
    Some(LogLine { kind: LineKind::Plain, time: None, level, text: styled.trim_end() })
}

/// Length in characters of the jline prompt(s) in front of a line (`>`, `> `, and the `.`
/// placeholders some consoles draw after it), and whether there was one. The prompt is only
/// counted when what follows is a log line or nothing (otherwise the line is an echo).
fn prompt_len(plain: &str) -> (usize, bool) {
    let chars: Vec<char> = plain.chars().collect();
    let mut i = 0;
    let mut end = 0;
    let mut had = false;
    loop {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if chars.get(i) != Some(&'>') {
            break;
        }
        had = true;
        i += 1;
        while i < chars.len() && matches!(chars[i], ' ' | '.' | '\u{b7}' | '\u{2026}') {
            i += 1;
        }
        end = i;
    }
    if !had {
        return (0, false);
    }
    let rest: String = chars[end..].iter().collect();
    if rest.trim().is_empty() || daemon_prefix(&rest).is_some() || server_prefix(&rest).is_some() {
        (end, true)
    } else {
        (0, true)
    }
}

/// `[Pterodactyl Daemon]: ` / `[Pelican Daemon]: ` → characters to skip.
fn daemon_prefix(s: &str) -> Option<usize> {
    let inner = s.strip_prefix('[')?;
    let close = inner.find(']')?;
    let name = &inner[..close];
    if !name.ends_with("Daemon") || name.len() > 32 {
        return None;
    }
    let after = &inner[close + 1..];
    let after_colon = after.strip_prefix(':').unwrap_or(after);
    let skip = s.len() - after_colon.trim_start().len();
    Some(s[..skip].chars().count())
}

struct Prefix {
    /// Characters to skip.
    len: usize,
    time: String,
    level: LogLevel,
    /// Logger tag kept in the message (`[luckperms]` on Velocity).
    tag: Option<String>,
}

fn level_of(word: &str) -> Option<LogLevel> {
    match word.to_ascii_uppercase().as_str() {
        "INFO" | "INFORMATION" => Some(LogLevel::Info),
        "WARN" | "WARNING" => Some(LogLevel::Warn),
        "ERROR" | "SEVERE" | "FATAL" => Some(LogLevel::Error),
        "DEBUG" | "FINE" => Some(LogLevel::Debug),
        "TRACE" | "FINER" | "FINEST" => Some(LogLevel::Trace),
        _ => None,
    }
}

/// `HH:MM:SS`, optionally followed by `.mmm`/`,mmm` → `HH:MM:SS`.
fn clock(word: &str) -> Option<String> {
    let base = word.split(['.', ',']).next().unwrap_or(word);
    let parts: Vec<&str> = base.split(':').collect();
    let ok = parts.len() == 3 && parts.iter().all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit()));
    if !ok {
        return None;
    }
    let ms = &word[base.len()..];
    if !ms.is_empty() && !(ms.len() > 1 && ms[1..].bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    Some(base.to_owned())
}

fn is_date(word: &str) -> bool {
    // `2024-12-14` or `14Dec2024`.
    let iso = word.len() == 10
        && word.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    let forge = (8..=9).contains(&word.len())
        && word.bytes().take(2).all(|b| b.is_ascii_digit() || b == b' ')
        && word.bytes().any(|b| b.is_ascii_alphabetic());
    iso || forge
}

/// Splits `[inner]rest` → (`inner`, `rest`).
fn bracket(s: &str) -> Option<(&str, &str)> {
    let inner = s.strip_prefix('[')?;
    let close = inner.find(']')?;
    Some((&inner[..close], &inner[close + 1..]))
}

/// Skips `:` and the spaces after a prefix → the remaining message.
fn after_colon(s: &str) -> &str {
    let t = s.trim_start();
    t.strip_prefix(':').unwrap_or(t).trim_start()
}

fn server_prefix(s: &str) -> Option<Prefix> {
    let done = |rest: &str, time: String, level: LogLevel, tag: Option<String>| {
        let msg = after_colon(rest);
        Some(Prefix { len: s[..s.len() - msg.len()].chars().count(), time, level, tag })
    };
    if let Some((head, rest)) = bracket(s) {
        let words: Vec<&str> = head.split_whitespace().collect();
        let (time_at, time) = words.iter().enumerate().find_map(|(i, w)| clock(w).map(|t| (i, t)))?;
        if !words[..time_at].iter().all(|w| is_date(w)) {
            return None;
        }
        match &words[time_at + 1..] {
            // `[14:18:19 INFO]: msg` (Paper) / `[14:18:19 INFO] [plugin]: msg` (Velocity).
            [level] => {
                let level = level_of(level)?;
                if let Some((tag, rest2)) = bracket(rest.trim_start())
                    && rest2.trim_start().starts_with(':')
                    && !tag.is_empty()
                    && !tag.contains(' ')
                {
                    let tag = (!tag.contains('/')).then(|| tag.to_owned());
                    return done(rest2, time, level, tag);
                }
                done(rest, time, level, None)
            }
            // `[14:18:19] [Server thread/INFO]: msg` (vanilla), plus `[logger/marker]` (Forge).
            [] => {
                let Some((thread, rest2)) = bracket(rest.trim_start()) else {
                    // `[14:18:19] msg`
                    return done(rest, time, LogLevel::Info, None);
                };
                let level_word = thread.rsplit('/').next().unwrap_or(thread);
                let Some(level) = level_of(level_word) else {
                    return done(rest, time, LogLevel::Info, None);
                };
                let mut rest3 = rest2;
                if !rest2.trim_start().starts_with(':')
                    && let Some((logger, rest4)) = bracket(rest2.trim_start())
                    && !logger.contains(' ')
                    && rest4.trim_start().starts_with(':')
                {
                    rest3 = rest4;
                }
                done(rest3, time, level, None)
            }
            _ => None,
        }
    } else {
        // `14:18:19 [INFO] msg` (BungeeCord), `2024-12-14 14:18:19 [INFO] msg` (CraftBukkit).
        let mut words = s.splitn(3, ' ');
        let first = words.next()?;
        let (time, rest) = match clock(first) {
            Some(t) => (t, &s[first.len()..]),
            None if is_date(first) => {
                let second = words.next()?;
                (clock(second)?, &s[first.len() + 1 + second.len()..])
            }
            None => return None,
        };
        let (level, rest2) = bracket(rest.trim_start())?;
        let level = level_of(level)?;
        done(rest2, time, level, None)
    }
}

/// Java stack trace lines (`\tat ...`, `Caused by: ...`, `... 12 more`, exception headers).
fn looks_like_stack_trace(plain: &str) -> bool {
    let t = plain.trim_start();
    (t.starts_with("at ") && t.contains('(') && plain.starts_with(char::is_whitespace))
        || t.starts_with("Caused by: ")
        || (t.starts_with("... ") && t.ends_with(" more"))
        || ((t.starts_with("java.") || t.starts_with("javax.") || t.starts_with("net.minecraft."))
            && (t.contains("Exception") || t.contains("Error")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{NamedColor, TextColor};

    fn one(raw: &str) -> LogLine {
        parse_line(raw).unwrap_or_else(|| panic!("line dropped: {raw:?}"))
    }

    fn check(raw: &str, kind: LineKind, time: Option<&str>, level: LogLevel, text: &str) {
        let l = one(raw);
        assert_eq!((l.kind, l.time.as_deref(), l.level, l.plain().as_str()), (kind, time, level, text), "{raw:?}");
    }

    #[test]
    fn paper_and_purpur() {
        check(
            "[14:18:19 INFO]: [ElderCore] Catalogo de recompensas carregado",
            LineKind::Server,
            Some("14:18:19"),
            LogLevel::Info,
            "[ElderCore] Catalogo de recompensas carregado",
        );
        check(
            "[22:04:11 WARN]: Can't keep up! Is the server overloaded?",
            LineKind::Server,
            Some("22:04:11"),
            LogLevel::Warn,
            "Can't keep up! Is the server overloaded?",
        );
        check(
            "[22:07:15 ERROR]: Could not pass event PlayerInteractEvent to ChestShop v3.12.2",
            LineKind::Server,
            Some("22:07:15"),
            LogLevel::Error,
            "Could not pass event PlayerInteractEvent to ChestShop v3.12.2",
        );
        // Plugin MiniMessage tags are the plugin's own text.
        check(
            "[15:00:00 INFO]: <p:primary-color>Bem-vindo",
            LineKind::Server,
            Some("15:00:00"),
            LogLevel::Info,
            "<p:primary-color>Bem-vindo",
        );
    }

    #[test]
    fn vanilla_fabric_forge_neoforge() {
        check(
            "[14:18:19] [Server thread/INFO]: Done (6.212s)! For help, type \"help\"",
            LineKind::Server,
            Some("14:18:19"),
            LogLevel::Info,
            "Done (6.212s)! For help, type \"help\"",
        );
        check(
            "[14:18:20] [Server thread/WARN]: Can't keep up!",
            LineKind::Server,
            Some("14:18:20"),
            LogLevel::Warn,
            "Can't keep up!",
        );
        check(
            "[14:18:21] [main/INFO] [net.minecraftforge.server.loading.ServerModLoader/]: Loading mods",
            LineKind::Server,
            Some("14:18:21"),
            LogLevel::Info,
            "Loading mods",
        );
        check(
            "[14Dec2024 14:18:22.123] [main/ERROR] [net.neoforged.fml.loading.FMLLoader/CORE]: Failed",
            LineKind::Server,
            Some("14:18:22"),
            LogLevel::Error,
            "Failed",
        );
        check("[14:18:23] plain with time", LineKind::Server, Some("14:18:23"), LogLevel::Info, "plain with time");
    }

    #[test]
    fn proxies_and_old_bukkit() {
        check(
            "[14:18:19 INFO] [luckperms]: Loading configuration...",
            LineKind::Server,
            Some("14:18:19"),
            LogLevel::Info,
            "[luckperms] Loading configuration...",
        );
        check(
            "[14:18:19 INFO]: Listening on /0.0.0.0:25577",
            LineKind::Server,
            Some("14:18:19"),
            LogLevel::Info,
            "Listening on /0.0.0.0:25577",
        );
        check(
            "14:18:19 [INFO] Enabled plugin cmd_list version git:cmd_list:1.21",
            LineKind::Server,
            Some("14:18:19"),
            LogLevel::Info,
            "Enabled plugin cmd_list version git:cmd_list:1.21",
        );
        check(
            "2024-12-14 14:18:19 [SEVERE] Could not load 'plugins/x.jar'",
            LineKind::Server,
            Some("14:18:19"),
            LogLevel::Error,
            "Could not load 'plugins/x.jar'",
        );
    }

    #[test]
    fn wings_daemon_lines() {
        check(
            "\u{1b}[33m\u{1b}[1m[Pterodactyl Daemon]:\u{1b}[39m Checking server disk space usage\u{1b}[0m",
            LineKind::Daemon,
            None,
            LogLevel::Info,
            "Checking server disk space usage",
        );
        check(
            "[Pelican Daemon]: Server marked as running...",
            LineKind::Daemon,
            None,
            LogLevel::Info,
            "Server marked as running...",
        );
        // The container's startup command, echoed by the egg: a plain line.
        check(
            "container@pterodactyl~ java -Xms128M -jar server.jar",
            LineKind::Plain,
            None,
            LogLevel::Info,
            "container@pterodactyl~ java -Xms128M -jar server.jar",
        );
    }

    #[test]
    fn jline_prompt_and_erase_sequences() {
        let expected = "[ElderCore] Catalogo de recompensas";
        for raw in [
            "> \r\u{1b}[K[14:18:19 INFO]: [ElderCore] Catalogo de recompensas",
            "\r\u{1b}[2K[14:18:19 INFO]: [ElderCore] Catalogo de recompensas",
            ">....[14:18:19 INFO]: [ElderCore] Catalogo de recompensas",
            ">....>....[14:18:19 INFO]: [ElderCore] Catalogo de recompensas",
            "> \u{1b}[1G\u{1b}[K[14:18:19 INFO]: [ElderCore] Catalogo de recompensas\r",
            "\u{1b}[?1h\u{1b}=> \u{1b}[4D\u{1b}[2K[14:18:19 INFO]: [ElderCore] Catalogo de recompensas\r\n",
            "\u{1b}]0;Paper\u{7}> [14:18:19 INFO]: [ElderCore] Catalogo de recompensas",
        ] {
            check(raw, LineKind::Server, Some("14:18:19"), LogLevel::Info, expected);
        }
        // A bare prompt redrawn on its own line shows nothing.
        assert_eq!(parse_line("> "), None);
        assert_eq!(parse_line(">\r\u{1b}[K"), None);
        assert_eq!(parse_line("\u{1b}[K\r"), None);
        assert_eq!(parse_line(""), None);
    }

    #[test]
    fn echoed_commands() {
        check("> list", LineKind::Echo, None, LogLevel::Info, "list");
        check(">say hi...", LineKind::Echo, None, LogLevel::Info, "say hi...");
        check(
            ">....>....[15:39:02 INFO]: [Essentials] CONSOLE issued server command: /list",
            LineKind::Server,
            Some("15:39:02"),
            LogLevel::Info,
            "[Essentials] CONSOLE issued server command: /list",
        );
    }

    #[test]
    fn colours_survive_and_prefix_colours_go() {
        let l = one("> \r\u{1b}[K[14:18:19 \u{1b}[33mWARN\u{1b}[m]: \u{1b}[32mGreen §cred");
        assert_eq!(l.level, LogLevel::Warn);
        assert_eq!(l.plain(), "Green red");
        assert_eq!(l.text.spans[0].style.color, Some(TextColor::Named(NamedColor::DarkGreen)));
        assert_eq!(l.text.spans[1].style.color, Some(TextColor::Named(NamedColor::Red)));
    }

    #[test]
    fn stack_traces_inherit_the_level() {
        let mut p = LogParser::new();
        let lines: Vec<LogLine> = [
            "[22:07:15 INFO]: Saving chunks",
            "[22:07:15 ERROR]: Could not pass event PlayerInteractEvent to ChestShop v3.12.2",
            "java.lang.NullPointerException: Cannot invoke \"Sign.getLine(int)\" because \"sign\" is null",
            "\tat com.Acrobot.ChestShop.Listeners.Block.SignBreak.onSign(SignBreak.java:88) ~[?:?]",
            "\tat org.bukkit.plugin.java.JavaPluginLoader$1.execute(JavaPluginLoader.java:320) ~[paper-1.21.4.jar:1.21.4]",
            "Caused by: java.lang.IllegalStateException: boom",
            "\t... 12 more",
            "[22:07:16 INFO]: Back to normal",
            "\u{1b}[33m\u{1b}[1m[Pterodactyl Daemon]:\u{1b}[39m Server marked as offline...",
            "Some line after the daemon",
        ]
        .iter()
        .filter_map(|l| p.push(l))
        .collect();
        assert_eq!(lines.len(), 10);
        for l in &lines[2..7] {
            assert_eq!(
                (l.kind, l.level, l.time.as_deref()),
                (LineKind::Continuation, LogLevel::Error, Some("22:07:15"))
            );
        }
        assert!(lines[3].plain().starts_with("\tat com.Acrobot"), "indentation kept: {:?}", lines[3].plain());
        assert_eq!(lines[7].level, LogLevel::Info);
        assert_eq!(lines[8].kind, LineKind::Daemon);
        assert_eq!((lines[9].kind, lines[9].time.as_deref()), (LineKind::Plain, None));

        // Without a previous line a stack frame is still an error.
        let mut p = LogParser::new();
        assert_eq!(p.push("\tat a.b.C.d(C.java:1)").map(|l| l.level), Some(LogLevel::Error));
    }

    #[test]
    fn crlf_and_overwrites() {
        check("[10:00:00 INFO]: Done\r", LineKind::Server, Some("10:00:00"), LogLevel::Info, "Done");
        check("Loading 10%\rLoading 50%\rLoading 100%", LineKind::Plain, None, LogLevel::Info, "Loading 100%");
        check("abc\u{8}d", LineKind::Plain, None, LogLevel::Info, "abd");
        check("zero\u{200b}width\u{feff}", LineKind::Plain, None, LogLevel::Info, "zerowidth");
    }

    #[test]
    fn not_prefixes() {
        check("[Server] Restart at 23h", LineKind::Plain, None, LogLevel::Info, "[Server] Restart at 23h");
        check("[12:00 INFO]: short clock", LineKind::Plain, None, LogLevel::Info, "[12:00 INFO]: short clock");
        check("[12:00:00 NOTALEVEL]: x", LineKind::Plain, None, LogLevel::Info, "[12:00:00 NOTALEVEL]: x");
    }
}
