//! Persisted preferences (`config.toml` through `hermes-store`) and the theme registry.

use gpui_kit::{App, Global};
use hermes_store::{DataDirs, GlobalConfig};
use hermes_theme::{Rgba, Theme, ThemeRegistry};

use crate::i18n::{I18n, LanguagePref};
use crate::theme::{self, Fonts};

pub struct AppSettings {
    /// `None` when the data directories could not be resolved (settings then live in memory only).
    pub dirs: Option<DataDirs>,
    pub config: GlobalConfig,
    pub themes: ThemeRegistry,
    pub fonts: (gpui_kit::SharedString, gpui_kit::SharedString),
    /// Follow the OS light/dark appearance (Hermes ⇄ Light). Session-only for now.
    pub follow_system: bool,
}

impl Global for AppSettings {}

impl AppSettings {
    /// Loads `config.toml` and the user themes. Never fails: problems are logged and defaults used.
    pub fn load(fonts: (gpui_kit::SharedString, gpui_kit::SharedString)) -> Self {
        let dirs = match DataDirs::discover() {
            Ok(d) => Some(d),
            Err(e) => {
                tracing::warn!("could not resolve data directories: {e}");
                None
            }
        };
        let mut config = GlobalConfig::default();
        let mut themes = ThemeRegistry::new();
        if let Some(d) = &dirs {
            let path = GlobalConfig::path(d);
            match GlobalConfig::load(d) {
                Ok(m) => config = m.value,
                Err(e) => tracing::warn!("could not read {}: {e}", path.display()),
            }
            for (p, e) in themes.reload_dir(&d.themes()) {
                tracing::warn!("theme {} ignored: {e}", p.display());
            }
            for t in themes.user() {
                for issue in &t.contrast {
                    tracing::warn!("theme '{}': {issue}", t.theme.id);
                }
            }
        }
        Self { dirs, config, themes, fonts, follow_system: false }
    }

    pub fn language(&self) -> LanguagePref {
        LanguagePref::from_config(self.config.language)
    }

    pub fn accent(&self) -> Option<Rgba> {
        self.config.appearance.accent_color.as_deref().and_then(|s| s.parse().ok())
    }

    pub fn active_theme(&self) -> Theme {
        self.themes.get_or_default(&self.config.appearance.theme)
    }

    /// Writes `config.toml` on the tokio blocking pool.
    pub fn save(cx: &App) {
        let s = cx.global::<AppSettings>();
        let Some(dirs) = s.dirs.clone() else { return };
        let config = s.config.clone();
        crate::rt::spawn_blocking(cx, move || {
            if let Err(e) = config.save(&dirs) {
                tracing::warn!("could not save settings: {e}");
            }
        })
        .detach();
    }
}

fn fonts(cx: &App) -> Fonts {
    let (ui, mono) = cx.global::<AppSettings>().fonts.clone();
    Fonts { ui, mono }
}

/// Re-applies the configured theme + accent.
pub fn apply_theme(cx: &mut App) {
    let s = cx.global::<AppSettings>();
    let theme = s.active_theme();
    let accent = s.accent();
    let f = fonts(cx);
    theme::apply(&theme, accent, f, cx);
}

pub fn set_theme(id: &str, cx: &mut App) {
    cx.global_mut::<AppSettings>().config.appearance.theme = id.to_string();
    apply_theme(cx);
    AppSettings::save(cx);
}

pub fn set_accent(accent: Option<Rgba>, cx: &mut App) {
    cx.global_mut::<AppSettings>().config.appearance.accent_color = accent.map(|a| a.to_string());
    apply_theme(cx);
    AppSettings::save(cx);
}

pub fn set_reduce_motion(on: bool, cx: &mut App) {
    cx.global_mut::<AppSettings>().config.appearance.reduce_motion = on;
    AppSettings::save(cx);
    cx.refresh_windows();
}

/// Applies the language preference to the UI (our strings and gpui-component's).
pub fn apply_language(cx: &mut App) {
    let locale = cx.global::<AppSettings>().language().resolve();
    cx.global_mut::<I18n>().set_locale(locale);
    gpui_kit::component::set_locale(locale.tag());
    cx.refresh_windows();
}

pub fn set_language(pref: LanguagePref, cx: &mut App) {
    cx.global_mut::<AppSettings>().config.language = pref.to_config();
    apply_language(cx);
    AppSettings::save(cx);
}

