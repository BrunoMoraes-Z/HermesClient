//! Embedded assets: Lucide icons (from `gpui-kit-assets`, ISC/MIT) and fonts.
//!
//! Fonts: Inter 4.1 and JetBrains Mono 2.304, both SIL Open Font License 1.1
//! (`assets/fonts/*-OFL.txt`). They are embedded so the UI looks the same everywhere; if registration
//! fails we fall back to the platform UI font.

use std::borrow::Cow;

use gpui_kit::{App, AssetSource, Result, SharedString};

/// Asset source: the complete Lucide catalog (1.8k SVGs, ~1 MiB). Lets views use any
/// `gpui_kit::assets::IconName` without maintaining a hand-picked list.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}

const FONTS: [&[u8]; 5] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Inter-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
];

pub const UI_FONT: &str = "Inter";
pub const MONO_FONT: &str = "JetBrains Mono";
/// Used when the embedded fonts cannot be registered.
pub const FALLBACK_UI_FONT: &str = ".SystemUIFont";
pub const FALLBACK_MONO_FONT: &str = "Consolas";

/// Registers the embedded fonts. Returns the `(ui, mono)` families to use.
pub fn register_fonts(cx: &mut App) -> (SharedString, SharedString) {
    let fonts = FONTS.iter().map(|b| Cow::Borrowed(*b)).collect();
    match cx.text_system().add_fonts(fonts) {
        Ok(()) => (UI_FONT.into(), MONO_FONT.into()),
        Err(e) => {
            tracing::warn!("could not register embedded fonts, using system fonts: {e:#}");
            (FALLBACK_UI_FONT.into(), FALLBACK_MONO_FONT.into())
        }
    }
}
