//! The 6 built-in themes. Values copied from the `HermesClient.pen` variables (`variables` section).

use crate::{Rgba, Theme, ThemeColors};

/// Default theme.
pub const DEFAULT_THEME_ID: &str = "hermes";

/// Accent colors offered on the Appearance screen (blue, violet, green, amber, red, pink, cyan).
pub const ACCENT_PRESETS: [Rgba; 7] = [
    Rgba::hex(0x4F8CFF),
    Rgba::hex(0x8B6CF0),
    Rgba::hex(0x3DBE7E),
    Rgba::hex(0xE8A93A),
    Rgba::hex(0xF0605D),
    Rgba::hex(0xE0559F),
    Rgba::hex(0x3BBFC9),
];

#[allow(clippy::too_many_arguments)]
const fn colors(
    bg: u32,
    rail: u32,
    surface: u32,
    surface2: u32,
    surface3: u32,
    border: u32,
    border_strong: u32,
    text: u32,
    muted: u32,
    subtle: u32,
    accent: u32,
    accent_hover: u32,
    accent_soft: u32,
    accent_fg: u32,
    success: u32,
    success_soft: u32,
    warning: u32,
    warning_soft: u32,
    danger: u32,
    danger_soft: u32,
    overlay: u32,
) -> ThemeColors {
    ThemeColors {
        bg: Rgba::hex(bg),
        rail: Rgba::hex(rail),
        surface: Rgba::hex(surface),
        surface2: Rgba::hex(surface2),
        surface3: Rgba::hex(surface3),
        border: Rgba::hex(border),
        border_strong: Rgba::hex(border_strong),
        text: Rgba::hex(text),
        muted: Rgba::hex(muted),
        subtle: Rgba::hex(subtle),
        accent: Rgba::hex(accent),
        accent_hover: Rgba::hex(accent_hover),
        accent_soft: Rgba::hexa(accent_soft),
        accent_fg: Rgba::hex(accent_fg),
        success: Rgba::hex(success),
        success_soft: Rgba::hexa(success_soft),
        warning: Rgba::hex(warning),
        warning_soft: Rgba::hexa(warning_soft),
        danger: Rgba::hex(danger),
        danger_soft: Rgba::hexa(danger_soft),
        overlay: Rgba::hexa(overlay),
    }
}

const HERMES: ThemeColors = colors(
    0x0E1217, 0x0A0D11, 0x151A21, 0x1B222B, 0x232B36, 0x252D38, 0x334050, 0xE5E9EF, 0x98A3B3,
    0x677385, 0x4F8CFF, 0x6A9EFF, 0x4F8CFF1F, 0xFFFFFF, 0x3DBE7E, 0x3DBE7E1F, 0xE8A93A, 0xE8A93A1F,
    0xF0605D, 0xF0605D1F, 0x05070ACC,
);

const LIGHT: ThemeColors = colors(
    0xF4F6F9, 0xE9EDF2, 0xFFFFFF, 0xF1F3F6, 0xE6EAF0, 0xDCE1E8, 0xC5CDD8, 0x141A22, 0x556170,
    0x8792A2, 0x2D6BE4, 0x2459C2, 0x2D6BE41A, 0xFFFFFF, 0x1E9A5C, 0x1E9A5C1A, 0xB97A0C, 0xB97A0C1A,
    0xD33F3C, 0xD33F3C1A, 0x141A2299,
);

const DRACULA: ThemeColors = colors(
    0x282A36, 0x21222C, 0x2E303E, 0x363949, 0x44475A, 0x3B3E50, 0x4E5269, 0xF8F8F2, 0xC0C3D6,
    0x7D88B8, 0xBD93F9, 0xCBA6FB, 0xBD93F926, 0x1E1F29, 0x50FA7B, 0x50FA7B1F, 0xFFB86C, 0xFFB86C1F,
    0xFF5555, 0xFF55551F, 0x14151CCC,
);

const ONEDARK: ThemeColors = colors(
    0x282C34, 0x21252B, 0x2C313A, 0x323842, 0x3A404B, 0x3A3F4B, 0x4B5263, 0xDCDFE4, 0x9DA5B4,
    0x6B7385, 0x61AFEF, 0x7DBEF2, 0x61AFEF1F, 0x1B1F25, 0x98C379, 0x98C3791F, 0xE5C07B, 0xE5C07B1F,
    0xE06C75, 0xE06C751F, 0x16181DCC,
);

const DARCULA: ThemeColors = colors(
    0x2B2B2B, 0x3C3F41, 0x313335, 0x3A3D40, 0x45494C, 0x45494C, 0x5A5F63, 0xDFE1E5, 0xA9B7C6,
    0x7F8B96, 0x3592C4, 0x4AA3D3, 0x3592C426, 0xFFFFFF, 0x6A8759, 0x6A875926, 0xD9A343, 0xD9A34326,
    0xC75450, 0xC7545026, 0x1E1F20CC,
);

const CLASSIC: ThemeColors = colors(
    0x1E1E1E, 0x252526, 0x2A2A2B, 0x323233, 0x3C3C3D, 0x3A3A3B, 0x4A4A4B, 0xE8E8E8, 0xA8A8A8,
    0x7A7A7A, 0x3FA34D, 0x4DB85B, 0x3FA34D26, 0xFFFFFF, 0x3FA34D, 0x3FA34D26, 0xD7A23B, 0xD7A23B26,
    0xD9534F, 0xD9534F26, 0x101010CC,
);

const BUILTINS: [(&str, &str, &str, ThemeColors); 6] = [
    ("hermes", "Hermes", "dark", HERMES),
    ("light", "Light", "light", LIGHT),
    ("dracula", "Dracula", "dark", DRACULA),
    ("onedark", "One Dark Pro", "dark", ONEDARK),
    ("darcula", "Darcula", "dark", DARCULA),
    ("classic", "Classic", "dark", CLASSIC),
];

/// The 6 built-in themes, in Appearance-screen order.
pub fn builtin_themes() -> Vec<Theme> {
    BUILTINS
        .iter()
        .map(|(id, name, base, colors)| Theme {
            id: (*id).to_string(),
            name: (*name).to_string(),
            base: (*base).to_string(),
            colors: *colors,
        })
        .collect()
}

/// A built-in theme by id. Also accepts the aliases `dark` (= hermes) and `light`.
pub fn builtin_theme(id: &str) -> Option<Theme> {
    let id = match id {
        "dark" => DEFAULT_THEME_ID,
        other => other,
    };
    builtin_themes().into_iter().find(|t| t.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_builtins_with_unique_ids() {
        let themes = builtin_themes();
        assert_eq!(themes.len(), 6);
        let mut ids: Vec<_> = themes.iter().map(|t| t.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 6);
    }

    #[test]
    fn pen_values_spot_check() {
        let h = builtin_theme("hermes").unwrap();
        assert_eq!(h.colors.bg.to_string(), "#0E1217");
        assert_eq!(h.colors.accent_soft.to_string(), "#4F8CFF1F");
        assert_eq!(h.colors.overlay.to_string(), "#05070ACC");
        let d = builtin_theme("dracula").unwrap();
        assert_eq!(d.colors.accent.to_string(), "#BD93F9");
        assert_eq!(d.colors.accent_fg.to_string(), "#1E1F29");
        assert_eq!(builtin_theme("dark").unwrap().id, "hermes");
    }

    #[test]
    fn all_builtins_pass_contrast_validation() {
        for t in builtin_themes() {
            let issues = t.contrast_issues();
            assert!(issues.is_empty(), "{}: {issues:?}", t.id);
        }
    }

    #[test]
    fn all_presets_produce_valid_accent_fg() {
        for t in builtin_themes() {
            for p in ACCENT_PRESETS {
                let o = t.with_accent(p);
                let ratio = o.colors.accent_fg.contrast_ratio(o.colors.accent);
                assert!(ratio >= 2.5, "{} {p}: {ratio}", t.id);
            }
        }
    }
}
