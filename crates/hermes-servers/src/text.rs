//! Styled console text: Minecraft `§` formatting codes and ANSI SGR escapes (Pterodactyl/Wings
//! console) converted into spans the UI can render, or stripped to plain text.
//!
//! Only formatting is interpreted. Every other control character (except `\n` and `\t`) and
//! every non-SGR escape sequence is dropped, so untrusted server output cannot inject anything.

use serde::{Deserialize, Serialize};

/// The 16 Minecraft chat colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NamedColor {
    Black,
    DarkBlue,
    DarkGreen,
    DarkAqua,
    DarkRed,
    DarkPurple,
    Gold,
    Gray,
    DarkGray,
    Blue,
    Green,
    Aqua,
    Red,
    LightPurple,
    Yellow,
    White,
}

impl NamedColor {
    const ALL: [NamedColor; 16] = [
        Self::Black,
        Self::DarkBlue,
        Self::DarkGreen,
        Self::DarkAqua,
        Self::DarkRed,
        Self::DarkPurple,
        Self::Gold,
        Self::Gray,
        Self::DarkGray,
        Self::Blue,
        Self::Green,
        Self::Aqua,
        Self::Red,
        Self::LightPurple,
        Self::Yellow,
        Self::White,
    ];

    /// Color for a legacy code (`0`-`9`, `a`-`f`, case-insensitive).
    pub fn from_code(c: char) -> Option<Self> {
        c.to_digit(16).map(|d| Self::ALL[d as usize])
    }

    /// Default Minecraft RGB value (the UI may map it to its theme instead).
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Black => [0x00, 0x00, 0x00],
            Self::DarkBlue => [0x00, 0x00, 0xAA],
            Self::DarkGreen => [0x00, 0xAA, 0x00],
            Self::DarkAqua => [0x00, 0xAA, 0xAA],
            Self::DarkRed => [0xAA, 0x00, 0x00],
            Self::DarkPurple => [0xAA, 0x00, 0xAA],
            Self::Gold => [0xFF, 0xAA, 0x00],
            Self::Gray => [0xAA, 0xAA, 0xAA],
            Self::DarkGray => [0x55, 0x55, 0x55],
            Self::Blue => [0x55, 0x55, 0xFF],
            Self::Green => [0x55, 0xFF, 0x55],
            Self::Aqua => [0x55, 0xFF, 0xFF],
            Self::Red => [0xFF, 0x55, 0x55],
            Self::LightPurple => [0xFF, 0x55, 0xFF],
            Self::Yellow => [0xFF, 0xFF, 0x55],
            Self::White => [0xFF, 0xFF, 0xFF],
        }
    }

    /// ANSI palette index 0-15 → closest Minecraft color.
    fn from_ansi_index(i: u8) -> Option<Self> {
        const MAP: [NamedColor; 16] = [
            NamedColor::Black,
            NamedColor::DarkRed,
            NamedColor::DarkGreen,
            NamedColor::Gold,
            NamedColor::DarkBlue,
            NamedColor::DarkPurple,
            NamedColor::DarkAqua,
            NamedColor::Gray,
            NamedColor::DarkGray,
            NamedColor::Red,
            NamedColor::Green,
            NamedColor::Yellow,
            NamedColor::Blue,
            NamedColor::LightPurple,
            NamedColor::Aqua,
            NamedColor::White,
        ];
        MAP.get(usize::from(i)).copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextColor {
    Named(NamedColor),
    Rgb([u8; 3]),
}

impl TextColor {
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Named(n) => n.rgb(),
            Self::Rgb(c) => c,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct TextStyle {
    /// `None` = the UI's default console color.
    pub color: Option<TextColor>,
    pub bold: bool,
    pub italic: bool,
    pub underlined: bool,
    pub strikethrough: bool,
    /// `§k` (rendered as random glyphs in game; the UI may just dim it).
    pub obfuscated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub text: String,
    pub style: TextStyle,
}

/// Text split into styled spans. Adjacent spans never share the same style.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StyledText {
    pub spans: Vec<Span>,
}

impl StyledText {
    /// Parses `§` codes (including the `§x§R§R§G§G§B§B` hex form) and ANSI SGR escapes.
    pub fn parse(input: &str) -> Self {
        let mut p = Parser::default();
        let chars: Vec<char> = input.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            match c {
                '§' => {
                    i += 1;
                    let Some(&code) = chars.get(i) else { break };
                    if code.eq_ignore_ascii_case(&'x')
                        && let Some(rgb) = parse_hex_sequence(&chars[i + 1..])
                    {
                        p.style = TextStyle { color: Some(TextColor::Rgb(rgb)), ..TextStyle::default() };
                        i += 13;
                        continue;
                    }
                    p.apply_legacy(code);
                    i += 1;
                }
                '\u{1b}' => {
                    i += 1;
                    if chars.get(i) == Some(&'[') {
                        i += 1;
                        let start = i;
                        // CSI: parameter/intermediate bytes, then one final byte in '@'..='~'.
                        while i < chars.len() && !('@'..='~').contains(&chars[i]) {
                            i += 1;
                        }
                        if i < chars.len() {
                            if chars[i] == 'm' {
                                let params: String = chars[start..i].iter().collect();
                                p.apply_sgr(&params);
                            }
                            i += 1;
                        }
                    } else if i < chars.len() {
                        i += 1; // two-character escape: drop it
                    }
                }
                '\n' | '\t' => {
                    p.push(c);
                    i += 1;
                }
                c if c.is_control() => i += 1,
                c => {
                    p.push(c);
                    i += 1;
                }
            }
        }
        p.finish()
    }

    /// Text without any formatting.
    pub fn plain(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// Number of characters of the plain text.
    pub fn char_count(&self) -> usize {
        self.spans.iter().map(|s| s.text.chars().count()).sum()
    }

    /// The text without its first `n` characters (styles kept).
    pub fn skip_chars(&self, mut n: usize) -> StyledText {
        let mut spans = Vec::with_capacity(self.spans.len());
        for s in &self.spans {
            let count = s.text.chars().count();
            if n >= count {
                n -= count;
                continue;
            }
            let text = if n == 0 { s.text.clone() } else { s.text.chars().skip(n).collect() };
            n = 0;
            spans.push(Span { text, style: s.style });
        }
        StyledText { spans }
    }

    /// The text without leading and trailing whitespace (styles kept).
    pub fn trim(&self) -> StyledText {
        self.trim_start().trim_end()
    }

    /// The text without leading whitespace (styles kept).
    pub fn trim_start(&self) -> StyledText {
        let mut spans: Vec<Span> = self.spans.clone();
        while let Some(first) = spans.first_mut() {
            let t = first.text.trim_start();
            if t.is_empty() {
                spans.remove(0);
            } else {
                first.text = t.to_owned();
                break;
            }
        }
        StyledText { spans }
    }

    /// The text without trailing whitespace (styles kept).
    pub fn trim_end(&self) -> StyledText {
        let mut spans: Vec<Span> = self.spans.clone();
        while let Some(last) = spans.last_mut() {
            let t = last.text.trim_end();
            if t.is_empty() {
                spans.pop();
            } else {
                last.text = t.to_owned();
                break;
            }
        }
        StyledText { spans }
    }

    /// Unformatted text in front of `self`.
    pub fn prepend_plain(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        match self.spans.first_mut() {
            Some(first) if first.style == TextStyle::default() => first.text.insert_str(0, text),
            _ => self.spans.insert(0, Span { text: text.to_owned(), style: TextStyle::default() }),
        }
    }
}

/// Removes `§` codes and ANSI escapes.
pub fn strip_formatting(input: &str) -> String {
    StyledText::parse(input).plain()
}

/// Applies the terminal semantics of one line of raw console output (a server's interactive
/// console, e.g. jline on Paper, forwarded verbatim by Wings) and returns what a terminal would
/// show, with the SGR colour sequences and `§` codes kept for [`StyledText::parse`]:
///
/// - `\r` returns to the start of the line: the text written after it replaces the line (a
///   trailing `\r`, as in CRLF, changes nothing);
/// - `ESC[2K`/`ESC[1K` (and `ESC[2J`) erase what was written before; `ESC[K` after a `\r` too;
///   `ESC[G`/`ESC[1G` behave like `\r`; backspace removes the previous character;
/// - every other CSI sequence (cursor movement, modes), OSC/DCS/APC strings and two-character
///   escapes are dropped, as are control and invisible formatting characters (zero-width
///   spaces, bidi overrides, BOM).
pub fn sanitize_terminal(input: &str) -> String {
    #[derive(Clone)]
    enum Tok {
        Char(char),
        Sgr(String),
    }
    let mut toks: Vec<Tok> = Vec::with_capacity(input.len());
    let mut pending_cr = false;
    let clear = |toks: &mut Vec<Tok>| toks.retain(|t| matches!(t, Tok::Sgr(_)));
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '\u{1b}' if chars.get(i) == Some(&'[') => i += 1,
            '\u{9b}' => {}
            '\u{1b}' => match chars.get(i) {
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    // String sequence: until BEL or ST (`ESC \`).
                    i += 1;
                    while i < chars.len() {
                        if chars[i] == '\u{7}' || chars[i] == '\u{9c}' {
                            i += 1;
                            break;
                        }
                        if chars[i] == '\u{1b}' && chars.get(i + 1) == Some(&'\\') {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                Some(_) => {
                    // `ESC` + intermediates + final byte (charset designation, keypad modes...).
                    while i < chars.len() && (' '..='/').contains(&chars[i]) {
                        i += 1;
                    }
                    i += 1;
                    continue;
                }
                None => continue,
            },
            '\r' => {
                pending_cr = true;
                continue;
            }
            '\u{8}' => {
                if let Some(pos) = toks.iter().rposition(|t| matches!(t, Tok::Char(_))) {
                    toks.remove(pos);
                }
                continue;
            }
            '\n' => {
                // CRLF: the `\r` before a line break erases nothing.
                pending_cr = false;
                toks.push(Tok::Char(c));
                continue;
            }
            c if (c.is_control() && c != '\t') || is_invisible_format(c) => continue,
            c => {
                if std::mem::take(&mut pending_cr) {
                    clear(&mut toks);
                }
                toks.push(Tok::Char(c));
                continue;
            }
        }
        // CSI: parameter/intermediate bytes, then one final byte in '@'..='~'.
        let start = i;
        while i < chars.len() && !('@'..='~').contains(&chars[i]) {
            i += 1;
        }
        let Some(&fin) = chars.get(i) else { break };
        let params: String = chars[start..i].iter().collect();
        i += 1;
        let num = params.parse::<u32>().unwrap_or(0);
        match fin {
            'm' if params.chars().all(|p| p.is_ascii_digit() || p == ';' || p == ':') => {
                toks.push(Tok::Sgr(format!("\u{1b}[{params}m")));
            }
            'K' if num == 0 => {
                if std::mem::take(&mut pending_cr) {
                    clear(&mut toks);
                }
            }
            'K' | 'J' if num == 1 || num == 2 || (fin == 'J' && num == 3) => {
                pending_cr = false;
                clear(&mut toks);
            }
            'G' if num <= 1 => pending_cr = true,
            _ => {}
        }
    }
    toks.into_iter().fold(String::with_capacity(input.len()), |mut out, t| {
        match t {
            Tok::Char(c) => out.push(c),
            Tok::Sgr(s) => out.push_str(&s),
        }
        out
    })
}

/// Invisible formatting characters that must not reach the UI (zero-width characters, bidi
/// controls, BOM, soft hyphen).
fn is_invisible_format(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

fn parse_hex_sequence(rest: &[char]) -> Option<[u8; 3]> {
    if rest.len() < 12 {
        return None;
    }
    let mut digits = [0u8; 6];
    for (n, d) in digits.iter_mut().enumerate() {
        if rest[n * 2] != '§' {
            return None;
        }
        *d = u8::try_from(rest[n * 2 + 1].to_digit(16)?).ok()?;
    }
    Some([digits[0] << 4 | digits[1], digits[2] << 4 | digits[3], digits[4] << 4 | digits[5]])
}

#[derive(Default)]
struct Parser {
    style: TextStyle,
    current: String,
    current_style: TextStyle,
    spans: Vec<Span>,
}

impl Parser {
    fn push(&mut self, c: char) {
        if self.style != self.current_style {
            self.flush();
            self.current_style = self.style;
        }
        self.current.push(c);
    }

    fn flush(&mut self) {
        if self.current.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.current);
        match self.spans.last_mut() {
            Some(last) if last.style == self.current_style => last.text.push_str(&text),
            _ => self.spans.push(Span { text, style: self.current_style }),
        }
    }

    fn finish(mut self) -> StyledText {
        self.flush();
        StyledText { spans: self.spans }
    }

    fn apply_legacy(&mut self, code: char) {
        if let Some(color) = NamedColor::from_code(code) {
            // A color code also resets the formatting flags (vanilla behavior).
            self.style = TextStyle { color: Some(TextColor::Named(color)), ..TextStyle::default() };
            return;
        }
        match code.to_ascii_lowercase() {
            'k' => self.style.obfuscated = true,
            'l' => self.style.bold = true,
            'm' => self.style.strikethrough = true,
            'n' => self.style.underlined = true,
            'o' => self.style.italic = true,
            'r' => self.style = TextStyle::default(),
            _ => {} // unknown code: ignored, like the game does
        }
    }

    fn apply_sgr(&mut self, params: &str) {
        let nums: Vec<u16> = if params.is_empty() {
            vec![0]
        } else {
            params.split([';', ':']).map(|p| p.parse::<u16>().unwrap_or(0)).collect()
        };
        let mut i = 0;
        while i < nums.len() {
            match nums[i] {
                0 => self.style = TextStyle::default(),
                1 => self.style.bold = true,
                3 => self.style.italic = true,
                4 => self.style.underlined = true,
                9 => self.style.strikethrough = true,
                22 => self.style.bold = false,
                23 => self.style.italic = false,
                24 => self.style.underlined = false,
                29 => self.style.strikethrough = false,
                n @ 30..=37 => self.style.color = ansi_named(n - 30),
                n @ 90..=97 => self.style.color = ansi_named(n - 90 + 8),
                39 => self.style.color = None,
                38 => match nums.get(i + 1) {
                    Some(5) => {
                        self.style.color = nums.get(i + 2).and_then(|&n| u8::try_from(n).ok()).map(ansi_256);
                        i += 2;
                    }
                    Some(2) => {
                        let c = |k: usize| nums.get(i + k).map(|&v| u8::try_from(v).unwrap_or(u8::MAX));
                        if let (Some(r), Some(g), Some(b)) = (c(2), c(3), c(4)) {
                            self.style.color = Some(TextColor::Rgb([r, g, b]));
                        }
                        i += 4;
                    }
                    _ => {}
                },
                48 => {
                    // Background colors are not rendered; skip their arguments.
                    match nums.get(i + 1) {
                        Some(5) => i += 2,
                        Some(2) => i += 4,
                        _ => {}
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}

fn ansi_named(index: u16) -> Option<TextColor> {
    u8::try_from(index).ok().and_then(NamedColor::from_ansi_index).map(TextColor::Named)
}

fn ansi_256(n: u8) -> TextColor {
    match n {
        0..=15 => NamedColor::from_ansi_index(n).map_or(TextColor::Rgb([0xAA; 3]), TextColor::Named),
        16..=231 => {
            let v = n - 16;
            let level = |x: u8| if x == 0 { 0 } else { 55 + x * 40 };
            TextColor::Rgb([level(v / 36), level((v / 6) % 6), level(v % 6)])
        }
        _ => {
            let g = 8 + (n - 232) * 10;
            TextColor::Rgb([g, g, g])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(c: NamedColor) -> Option<TextColor> {
        Some(TextColor::Named(c))
    }

    #[test]
    fn legacy_codes() {
        let t = StyledText::parse("§aThere are §l§c2§r of a max of 20 players online");
        assert_eq!(t.plain(), "There are 2 of a max of 20 players online");
        assert_eq!(t.spans.len(), 3);
        assert_eq!(t.spans[0].style.color, named(NamedColor::Green));
        assert_eq!(t.spans[1].text, "2");
        assert_eq!(t.spans[1].style.color, named(NamedColor::Red));
        assert!(!t.spans[1].style.bold, "a color code resets the formatting flags");
        assert_eq!(t.spans[2].style, TextStyle::default());

        let t = StyledText::parse("§c§lBold red");
        assert!(t.spans[0].style.bold);
        assert_eq!(t.spans[0].style.color, named(NamedColor::Red));
    }

    #[test]
    fn hex_colors_and_garbage() {
        let t = StyledText::parse("§x§f§f§0§0§8§0pink§");
        assert_eq!(
            t.spans,
            vec![Span {
                text: "pink".into(),
                style: TextStyle { color: Some(TextColor::Rgb([0xff, 0x00, 0x80])), ..Default::default() }
            }]
        );
        assert_eq!(strip_formatting("a§zb\u{7}c"), "abc");
    }

    #[test]
    fn ansi_sgr() {
        let line = "\u{1b}[33m\u{1b}[1m[Pterodactyl Daemon]:\u{1b}[39m Checking server disk space usage\u{1b}[0m";
        let t = StyledText::parse(line);
        assert_eq!(t.plain(), "[Pterodactyl Daemon]: Checking server disk space usage");
        assert_eq!(t.spans[0].style.color, named(NamedColor::Gold));
        assert!(t.spans[0].style.bold);
        assert_eq!(t.spans[1].style.color, None);
        assert!(t.spans[1].style.bold);

        let t = StyledText::parse("\u{1b}[38;2;1;2;3mx\u{1b}[38;5;196my\u{1b}[2Kz\u{1b}[m");
        assert_eq!(t.plain(), "xyz");
        assert_eq!(t.spans[0].style.color, Some(TextColor::Rgb([1, 2, 3])));
        assert_eq!(t.spans[1].style.color, Some(TextColor::Rgb([255, 0, 0])));
    }

    #[test]
    fn terminal_semantics() {
        // jline redraws the prompt, then returns and erases it before each log line.
        assert_eq!(sanitize_terminal("> \r\u{1b}[K[10:00:00 INFO]: hi"), "[10:00:00 INFO]: hi");
        assert_eq!(sanitize_terminal("> \u{1b}[2K\u{1b}[1G\u{1b}[33mwarn\u{1b}[0m"), "\u{1b}[33mwarn\u{1b}[0m");
        // SGR survives a `\r` (the colour state of a terminal does too).
        assert_eq!(sanitize_terminal("\u{1b}[31mold\rnew"), "\u{1b}[31mnew");
        // CRLF / trailing `\r` keep the text.
        assert_eq!(sanitize_terminal("done\r"), "done");
        assert_eq!(sanitize_terminal("done\r\n"), "done\n");
        // Cursor movement, private modes, OSC titles, charset switches: dropped.
        assert_eq!(sanitize_terminal("\u{1b}[?25l\u{1b}[3Da\u{1b}(Bb\u{1b}]0;title\u{7}c\u{1b}]2;t\u{1b}\\d"), "abcd");
        // Backspace, controls and invisible characters.
        assert_eq!(sanitize_terminal("ab\u{8}c\u{7}\u{200b}\u{202e}d\te§a"), "acd\te§a");
        // Unterminated sequences end the line.
        assert_eq!(sanitize_terminal("text\u{1b}[12"), "text");
    }

    #[test]
    fn styled_text_editing() {
        let t = StyledText::parse("  §aab§ccd  ");
        assert_eq!(t.trim().plain(), "abcd");
        assert_eq!(t.trim().spans.len(), 2);
        assert_eq!(t.trim_end().plain(), "  abcd");
        assert_eq!(t.trim().skip_chars(1).plain(), "bcd");
        assert_eq!(t.trim().skip_chars(3).spans[0].style.color, Some(TextColor::Named(NamedColor::Red)));
        assert_eq!(t.char_count(), 8);
        let mut x = t.trim();
        x.prepend_plain("[tag] ");
        assert_eq!(x.plain(), "[tag] abcd");
    }

    #[test]
    fn ansi_sgr_rest() {
        let t = StyledText::parse("\u{1b}[38;2;1;2;3mx\u{1b}[38;5;196my\u{1b}[2Kz\u{1b}[m");
        assert_eq!(t.plain(), "xyz");
        assert_eq!(t.spans[0].style.color, Some(TextColor::Rgb([1, 2, 3])));
        assert_eq!(t.spans[1].style.color, Some(TextColor::Rgb([255, 0, 0])));
    }
}
