//! MOTD (server list message) helpers: `§` codes ⇄ styled spans, 2-line limit.
//!
//! Parsing reuses [`hermes_servers::text::StyledText`] (legacy codes and the `§x§R§R§G§G§B§B`
//! hex form). Serialization writes the shortest legacy form: a span that drops a formatting
//! flag starts with `§r`; colours are written before formats (a colour code resets formats in
//! game). RGB colours are written in the `§x` form, which only Paper-family servers render; use
//! [`StyledText`] with named colours for vanilla.
//!
//! In `server.properties` the value goes through [`crate::properties::escape`], so `§` is
//! stored as `§` and the line break as `\n`.

use hermes_core::{Localize, Message};
pub use hermes_servers::text::{NamedColor, Span, StyledText, TextColor, TextStyle};

/// Lines shown by the client.
pub const MAX_LINES: usize = 2;
/// Characters per line that fit the server list at the default GUI scale (advisory).
pub const RECOMMENDED_LINE_WIDTH: usize = 59;
/// Hard cap for the raw value (the server truncates the status response anyway).
pub const MAX_RAW_CHARS: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MotdIssue {
    TooManyLines {
        lines: usize,
    },
    TooLong {
        max: usize,
    },
    /// Control characters other than the line break.
    ControlCharacters,
}

impl Localize for MotdIssue {
    fn message(&self) -> Message {
        match self {
            Self::TooManyLines { lines } => {
                Message::new("localserver-motd-too-many-lines").arg("lines", *lines as u64).arg("max", MAX_LINES as u64)
            }
            Self::TooLong { max } => Message::new("localserver-motd-too-long").arg("max", *max as u64),
            Self::ControlCharacters => Message::new("localserver-motd-control"),
        }
    }
}

/// Parses a raw MOTD (`§` codes, `\n`) into spans.
pub fn parse(raw: &str) -> StyledText {
    StyledText::parse(raw)
}

/// Checks the raw value: at most [`MAX_LINES`] lines, [`MAX_RAW_CHARS`] characters, no control
/// characters except `\n`.
pub fn validate(raw: &str) -> Result<(), MotdIssue> {
    if raw.chars().count() > MAX_RAW_CHARS {
        return Err(MotdIssue::TooLong { max: MAX_RAW_CHARS });
    }
    if raw.chars().any(|c| c.is_control() && c != '\n') {
        return Err(MotdIssue::ControlCharacters);
    }
    let lines = raw.split('\n').count();
    if lines > MAX_LINES {
        return Err(MotdIssue::TooManyLines { lines });
    }
    Ok(())
}

/// Visible width of each line (formatting codes excluded), for "line too long" hints.
pub fn line_widths(raw: &str) -> Vec<usize> {
    parse(raw).plain().split('\n').map(|l| l.chars().count()).collect()
}

/// Keeps the first [`MAX_LINES`] lines and drops control characters.
pub fn normalize(raw: &str) -> String {
    let cleaned: String = raw.replace("\r\n", "\n").chars().filter(|c| !c.is_control() || *c == '\n').collect();
    cleaned.split('\n').take(MAX_LINES).collect::<Vec<_>>().join("\n")
}

fn color_code(c: NamedColor) -> char {
    const ORDER: [NamedColor; 16] = [
        NamedColor::Black,
        NamedColor::DarkBlue,
        NamedColor::DarkGreen,
        NamedColor::DarkAqua,
        NamedColor::DarkRed,
        NamedColor::DarkPurple,
        NamedColor::Gold,
        NamedColor::Gray,
        NamedColor::DarkGray,
        NamedColor::Blue,
        NamedColor::Green,
        NamedColor::Aqua,
        NamedColor::Red,
        NamedColor::LightPurple,
        NamedColor::Yellow,
        NamedColor::White,
    ];
    let i = ORDER.iter().position(|o| *o == c).unwrap_or(15);
    char::from_digit(i as u32, 16).unwrap_or('f')
}

fn formats(s: &TextStyle) -> [(bool, char); 5] {
    [(s.obfuscated, 'k'), (s.bold, 'l'), (s.strikethrough, 'm'), (s.underlined, 'n'), (s.italic, 'o')]
}

/// Serializes spans back to a `§`-coded string (round-trips through [`parse`]).
pub fn to_legacy(text: &StyledText) -> String {
    let mut out = String::new();
    let mut cur = TextStyle::default();
    for span in &text.spans {
        let s = span.style;
        if s == cur {
            out.push_str(&span.text);
            continue;
        }
        let dropped = formats(&cur).iter().zip(formats(&s)).any(|((had, _), (has, _))| *had && !has);
        let color_changed = s.color != cur.color;
        // A colour code (or §r) resets the formats, so they must be re-applied after it.
        let reset_needed = dropped || (cur.color.is_some() && s.color.is_none());
        let mut applied = TextStyle::default();
        if reset_needed {
            out.push_str("§r");
        } else if !color_changed {
            applied = cur;
        }
        if reset_needed || color_changed {
            match s.color {
                Some(TextColor::Named(n)) => {
                    out.push('§');
                    out.push(color_code(n));
                }
                Some(TextColor::Rgb([r, g, b])) => {
                    out.push_str("§x");
                    for ch in format!("{r:02x}{g:02x}{b:02x}").chars() {
                        out.push('§');
                        out.push(ch);
                    }
                }
                None => {}
            }
        }
        for ((want, code), (have, _)) in formats(&s).iter().zip(formats(&applied)) {
            if *want && !have {
                out.push('§');
                out.push(*code);
            }
        }
        out.push_str(&span.text);
        cur = s;
    }
    out
}

/// Builds a two-line MOTD from spans (extra lines are dropped).
pub fn from_spans(spans: Vec<Span>) -> String {
    normalize(&to_legacy(&StyledText { spans }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str, style: TextStyle) -> Span {
        Span { text: text.into(), style }
    }

    #[test]
    fn parse_and_serialize_round_trip() {
        for raw in [
            "§aGreen §lbold§r plain",
            "§6§lGold bold\n§7second line",
            "plain only",
            "§x§f§f§0§0§8§8Pink rgb",
            "§cRed §o§nitalic underlined§r§c red again",
        ] {
            let parsed = parse(raw);
            let back = to_legacy(&parsed);
            assert_eq!(parse(&back), parsed, "{raw:?} -> {back:?}");
        }
    }

    #[test]
    fn serializes_minimal_codes() {
        let green = TextStyle { color: Some(TextColor::Named(NamedColor::Green)), ..TextStyle::default() };
        let green_bold = TextStyle { bold: true, ..green };
        let text = StyledText { spans: vec![span("Hi ", green), span("there", green_bold), span(" end", green)] };
        assert_eq!(to_legacy(&text), "§aHi §lthere§r§a end");
        let plain = StyledText { spans: vec![span("a", green), span("b", TextStyle::default())] };
        assert_eq!(to_legacy(&plain), "§aa§rb");
    }

    #[test]
    fn line_limit_and_control_chars() {
        assert!(validate("one\ntwo").is_ok());
        assert_eq!(validate("1\n2\n3"), Err(MotdIssue::TooManyLines { lines: 3 }));
        assert_eq!(validate("tab\there"), Err(MotdIssue::ControlCharacters));
        assert_eq!(normalize("a\r\nb\nc\u{7}"), "a\nb");
        assert_eq!(line_widths("§aab\n§lcde"), vec![2, 3]);
    }

    #[test]
    fn accents_survive_the_properties_file() {
        let motd = from_spans(vec![span(
            "Olá, mundo! ação",
            TextStyle { color: Some(TextColor::Named(NamedColor::Gold)), ..TextStyle::default() },
        )]);
        let mut p = crate::properties::Properties::new();
        p.set("motd", &motd);
        let file = p.to_string();
        assert_eq!(file, "motd=\\u00A76Ol\\u00E1, mundo\\! a\\u00E7\\u00E3o\n");
        assert_eq!(crate::properties::Properties::parse(&file).get("motd"), Some(motd.as_str()));
    }
}
