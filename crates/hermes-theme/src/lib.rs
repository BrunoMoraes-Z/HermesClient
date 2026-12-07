//! Hermes Client theme model: semantic color tokens, the 6 built-in themes, user themes in TOML
//! (inheriting from `base`), accent color override and WCAG contrast validation.
//!
//! This crate does not depend on GPUI: mapping tokens to the UI lives in `hermes-app`.

mod builtin;
mod color;
mod contrast;
mod toml_format;

use serde::{Deserialize, Serialize};

pub use builtin::{ACCENT_PRESETS, DEFAULT_THEME_ID, builtin_theme, builtin_themes};
pub use color::{ParseColorError, Rgba};
pub use contrast::{
    ContrastIssue, MIN_ACCENT_FG_CONTRAST, MIN_MUTED_CONTRAST, MIN_TEXT_CONTRAST, validate_contrast,
};
pub use toml_format::{
    LoadedTheme, MAX_THEME_FILE_BYTES, THEME_SCHEMA, ThemeError, ThemeRegistry, load_theme_file,
    parse_theme_toml,
};

/// Generates the full token struct and the name list (camelCase, same as the `.pen` variables).
macro_rules! define_tokens {
    ($( $(#[$doc:meta])* $field:ident => $name:literal ),* $(,)?) => {
        /// Semantic color tokens. Every component uses only these values.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub struct ThemeColors {
            $( $(#[$doc])* #[serde(rename = $name)] pub $field: Rgba, )*
        }

        impl ThemeColors {
            /// Token names, spelled as in the `.pen` and the TOML files.
            pub const TOKEN_NAMES: &'static [&'static str] = &[$($name),*];

            /// Reads a token by name (camelCase).
            pub fn get(&self, name: &str) -> Option<Rgba> {
                match name {
                    $( $name => Some(self.$field), )*
                    _ => None,
                }
            }

            /// Sets a token by name. Returns `false` if the name does not exist.
            pub fn set(&mut self, name: &str, value: Rgba) -> bool {
                match name {
                    $( $name => { self.$field = value; true } )*
                    _ => false,
                }
            }
        }
    };
}

define_tokens! {
    /// Window/content background.
    bg => "bg",
    /// Side navigation rail, console.
    rail => "rail",
    /// Cards, tables, panels.
    surface => "surface",
    /// Hover, secondary buttons, chips.
    surface2 => "surface2",
    /// Selected segment, tracks.
    surface3 => "surface3",
    /// Dividers.
    border => "border",
    /// Modal borders and soft focus.
    border_strong => "borderStrong",
    /// Primary text.
    text => "text",
    /// Secondary text.
    muted => "muted",
    /// Tertiary text (non-essential metadata only).
    subtle => "subtle",
    /// Primary action, selection.
    accent => "accent",
    accent_hover => "accentHover",
    /// Selected/active item background.
    accent_soft => "accentSoft",
    /// Text on `accent`.
    accent_fg => "accentFg",
    success => "success",
    success_soft => "successSoft",
    warning => "warning",
    warning_soft => "warningSoft",
    danger => "danger",
    danger_soft => "dangerSoft",
    /// Modal scrim.
    overlay => "overlay",
}

/// Light or dark (derived from the background luminance).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Dark,
    Light,
}

/// A complete theme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    /// Stable identifier (`hermes`, `dracula`, or a user theme id).
    pub id: String,
    /// Display name (built-in names are localized by the app).
    pub name: String,
    /// Theme missing tokens come from: `dark`, `light` or a built-in theme id.
    pub base: String,
    pub colors: ThemeColors,
}

impl Theme {
    pub fn appearance(&self) -> Appearance {
        if self.colors.bg.is_light() { Appearance::Light } else { Appearance::Dark }
    }

    /// Returns a copy with the accent color replaced. Only the `accent*` tokens change:
    /// `accentHover` is derived (lighter on dark themes, darker on light themes), `accentSoft`
    /// keeps the theme's original opacity and `accentFg` is picked for contrast.
    pub fn with_accent(&self, accent: Rgba) -> Theme {
        let accent = accent.with_alpha(255);
        let mut t = self.clone();
        let c = &mut t.colors;
        c.accent = accent;
        c.accent_hover = match self.appearance() {
            Appearance::Dark => accent.mix(Rgba::rgb(255, 255, 255), 0.15),
            Appearance::Light => accent.mix(Rgba::rgb(0, 0, 0), 0.12),
        };
        c.accent_soft = accent.with_alpha(self.colors.accent_soft.a);
        let white = Rgba::rgb(255, 255, 255);
        let dark = Rgba::hex(0x14161C);
        // Prefer white (the design default) while it meets the minimum for button labels.
        c.accent_fg = if white.contrast_ratio(accent) >= MIN_ACCENT_FG_CONTRAST
            || white.contrast_ratio(accent) >= dark.contrast_ratio(accent)
        {
            white
        } else {
            dark
        };
        t
    }

    /// Contrast issues of this theme (empty = passes).
    pub fn contrast_issues(&self) -> Vec<ContrastIssue> {
        validate_contrast(&self.colors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_names_roundtrip() {
        let t = builtin_theme("hermes").unwrap();
        for name in ThemeColors::TOKEN_NAMES {
            let v = t.colors.get(name).unwrap();
            let mut c = t.colors;
            assert!(c.set(name, v));
        }
        assert_eq!(ThemeColors::TOKEN_NAMES.len(), 21);
        assert!(t.colors.get("nope").is_none());
    }

    #[test]
    fn accent_override_only_touches_accent_tokens() {
        let t = builtin_theme("hermes").unwrap();
        let purple = Rgba::hex(0x8B6CF0);
        let o = t.with_accent(purple);
        assert_eq!(o.colors.accent, purple);
        assert_eq!(o.colors.accent_soft, purple.with_alpha(t.colors.accent_soft.a));
        assert_ne!(o.colors.accent_hover, purple);
        for name in ThemeColors::TOKEN_NAMES.iter().filter(|n| !n.starts_with("accent")) {
            assert_eq!(o.colors.get(name), t.colors.get(name), "{name}");
        }
        assert_eq!(o.id, t.id);
    }

    #[test]
    fn accent_fg_picks_dark_on_very_light_accent() {
        let t = builtin_theme("hermes").unwrap();
        let o = t.with_accent(Rgba::hex(0xF5E663));
        assert_eq!(o.colors.accent_fg, Rgba::hex(0x14161C));
    }

    #[test]
    fn appearance_detection() {
        assert_eq!(builtin_theme("light").unwrap().appearance(), Appearance::Light);
        for id in ["hermes", "dracula", "onedark", "darcula", "classic"] {
            assert_eq!(builtin_theme(id).unwrap().appearance(), Appearance::Dark, "{id}");
        }
    }
}
