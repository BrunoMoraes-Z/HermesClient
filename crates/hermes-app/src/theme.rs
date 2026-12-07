//! Applies a `hermes_theme::Theme` to the UI: our own views read [`Palette`] (GPUI colors of the design
//! tokens) and gpui-component widgets get the same tokens through its `Theme` global.

use gpui_kit::component::theme::{Theme as ComponentTheme, ThemeMode};
use gpui_kit::{App, Global, Hsla, SharedString, px};
use hermes_theme::{Appearance, Rgba, Theme};

/// Design tokens converted to GPUI colors.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: Hsla,
    pub rail: Hsla,
    pub surface: Hsla,
    pub surface2: Hsla,
    pub surface3: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub subtle: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_soft: Hsla,
    pub accent_fg: Hsla,
    pub success: Hsla,
    pub success_soft: Hsla,
    pub warning: Hsla,
    pub warning_soft: Hsla,
    pub danger: Hsla,
    pub danger_soft: Hsla,
    pub overlay: Hsla,
}

pub fn hsla(c: Rgba) -> Hsla {
    gpui_kit::rgba(c.to_u32()).into()
}

impl Palette {
    pub fn from_theme(t: &Theme) -> Self {
        let c = &t.colors;
        Self {
            bg: hsla(c.bg),
            rail: hsla(c.rail),
            surface: hsla(c.surface),
            surface2: hsla(c.surface2),
            surface3: hsla(c.surface3),
            border: hsla(c.border),
            border_strong: hsla(c.border_strong),
            text: hsla(c.text),
            muted: hsla(c.muted),
            subtle: hsla(c.subtle),
            accent: hsla(c.accent),
            accent_hover: hsla(c.accent_hover),
            accent_soft: hsla(c.accent_soft),
            accent_fg: hsla(c.accent_fg),
            success: hsla(c.success),
            success_soft: hsla(c.success_soft),
            warning: hsla(c.warning),
            warning_soft: hsla(c.warning_soft),
            danger: hsla(c.danger),
            danger_soft: hsla(c.danger_soft),
            overlay: hsla(c.overlay),
        }
    }
}

/// UI font family (embedded Inter, see `assets.rs`) and monospace family.
pub struct Fonts {
    pub ui: SharedString,
    pub mono: SharedString,
}

/// The active theme (after the accent override).
pub struct ActiveTheme {
    pub theme: Theme,
    pub palette: Palette,
    pub fonts: Fonts,
}

impl Global for ActiveTheme {}

/// Shortcut: `colors(cx).text`.
pub fn colors(cx: &App) -> Palette {
    cx.global::<ActiveTheme>().palette
}

/// Installs `theme` (with optional accent override) as the active theme and syncs gpui-component.
pub fn apply(theme: &Theme, accent: Option<Rgba>, fonts: Fonts, cx: &mut App) {
    let theme = match accent {
        Some(a) => theme.with_accent(a),
        None => theme.clone(),
    };
    let palette = Palette::from_theme(&theme);
    let mode = match theme.appearance() {
        Appearance::Dark => ThemeMode::Dark,
        Appearance::Light => ThemeMode::Light,
    };
    let ui_font = fonts.ui.clone();
    let mono_font = fonts.mono.clone();
    cx.set_global(ActiveTheme { theme, palette, fonts });

    // Switching mode reloads the registered base theme, so it must happen before our color edits.
    ComponentTheme::change(mode, None, cx);
    ComponentTheme::update(cx, |t| {
        let p = &palette;
        t.font_family = ui_font;
        t.mono_font_family = mono_font;
        t.font_size = px(13.);
        t.radius = px(8.);
        t.radius_lg = px(12.);
        t.shadow = false;
        let c = &mut t.colors;
        c.background = p.bg;
        c.foreground = p.text;
        c.border = p.border;
        c.input = p.border;
        c.ring = p.accent;
        c.caret = p.accent;
        c.selection = p.accent_soft;
        c.muted = p.surface2;
        c.muted_foreground = p.muted;
        c.accent = p.surface2;
        c.accent_foreground = p.text;
        c.primary = p.accent;
        c.primary_hover = p.accent_hover;
        c.primary_active = p.accent_hover;
        c.primary_foreground = p.accent_fg;
        c.secondary = p.surface2;
        c.secondary_hover = p.surface3;
        c.secondary_active = p.surface3;
        c.secondary_foreground = p.text;
        c.popover = p.surface;
        c.popover_foreground = p.text;
        c.success = p.success;
        c.warning = p.warning;
        c.danger = p.danger;
        c.switch = p.surface3;
        c.switch_thumb = gpui_kit::white();
        c.list = p.surface;
        c.list_hover = p.surface2;
        c.list_active = p.accent_soft;
        c.list_active_border = p.accent;
        c.table = p.surface;
        c.table_hover = p.surface2;
        c.table_active = p.accent_soft;
        c.table_head = p.surface;
        c.table_head_foreground = p.muted;
        c.table_row_border = p.border;
        c.scrollbar = Hsla::transparent_black();
        c.scrollbar_thumb = p.border_strong;
        c.scrollbar_thumb_hover = p.subtle;
        c.overlay = p.overlay;
        c.sidebar = p.rail;
        c.sidebar_foreground = p.text;
        c.sidebar_border = p.border;
        c.title_bar = p.bg;
        c.title_bar_border = p.border;
        c.window_border = p.border;
        c.link = p.accent;
        c.link_hover = p.accent_hover;
        c.progress_bar = p.accent;
        c.slider_bar = p.accent;
        c.slider_thumb = p.accent_fg;
        c.tab_bar = p.bg;
        c.tab_active = p.bg;
        c.tab_active_foreground = p.text;
        c.tab_foreground = p.muted;
    });
}
