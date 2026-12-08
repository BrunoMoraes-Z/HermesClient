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
}

/// Removes `§` codes and ANSI escapes.
pub fn strip_formatting(input: &str) -> String {
    StyledText::parse(input).plain()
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
}
