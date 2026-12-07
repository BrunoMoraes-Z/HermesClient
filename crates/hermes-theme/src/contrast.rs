//! WCAG contrast validator for theme tokens (design system §2).

use std::fmt;

use crate::ThemeColors;

/// `text` on `bg`/`surface` (WCAG AAA for normal text).
pub const MIN_TEXT_CONTRAST: f64 = 7.0;
/// `muted` on `bg`/`surface` (WCAG AA for normal text).
pub const MIN_MUTED_CONTRAST: f64 = 4.5;
/// `accentFg` on `accent` (primary button labels; WCAG AA for components/large text).
pub const MIN_ACCENT_FG_CONTRAST: f64 = 3.0;

/// A token pair that misses the minimum contrast.
#[derive(Debug, Clone, PartialEq)]
pub struct ContrastIssue {
    pub foreground: &'static str,
    pub background: &'static str,
    pub ratio: f64,
    pub required: f64,
}

impl fmt::Display for ContrastIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "contrast of '{}' on '{}' is {:.2}:1 (minimum {:.1}:1)",
            self.foreground, self.background, self.ratio, self.required
        )
    }
}

/// Checks the required pairs. Returns an empty list when the theme passes.
/// `subtle` is not checked: it is only for non-essential metadata.
pub fn validate_contrast(c: &ThemeColors) -> Vec<ContrastIssue> {
    let checks = [
        ("text", c.text, "bg", c.bg, MIN_TEXT_CONTRAST),
        ("text", c.text, "surface", c.surface, MIN_TEXT_CONTRAST),
        ("muted", c.muted, "bg", c.bg, MIN_MUTED_CONTRAST),
        ("muted", c.muted, "surface", c.surface, MIN_MUTED_CONTRAST),
        ("accentFg", c.accent_fg, "accent", c.accent, MIN_ACCENT_FG_CONTRAST),
    ];
    checks
        .into_iter()
        .filter_map(|(fg_name, fg, bg_name, bg, required)| {
            // A translucent background is composited over `bg` (always treated as opaque).
            let bg = if bg.a < 255 { bg.over(c.bg) } else { bg };
            let ratio = fg.contrast_ratio(bg);
            (ratio + 1e-9 < required).then_some(ContrastIssue {
                foreground: fg_name,
                background: bg_name,
                ratio,
                required,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rgba, builtin_theme};

    #[test]
    fn detects_low_text_contrast() {
        let mut c = builtin_theme("hermes").unwrap().colors;
        c.text = Rgba::hex(0x5A6270);
        let issues = validate_contrast(&c);
        assert!(issues.iter().any(|i| i.foreground == "text" && i.background == "bg"));
        assert!(issues.iter().all(|i| i.ratio < i.required));
        assert!(issues[0].to_string().contains("minimum 7.0:1"));
    }

    #[test]
    fn detects_low_muted_contrast() {
        let mut c = builtin_theme("light").unwrap().colors;
        c.muted = Rgba::hex(0xA0A8B4);
        let issues = validate_contrast(&c);
        assert_eq!(
            issues.iter().filter(|i| i.foreground == "muted").count(),
            2,
            "{issues:?}"
        );
    }

    #[test]
    fn subtle_is_not_validated() {
        let mut c = builtin_theme("hermes").unwrap().colors;
        c.subtle = c.bg;
        assert!(validate_contrast(&c).is_empty());
    }
}
