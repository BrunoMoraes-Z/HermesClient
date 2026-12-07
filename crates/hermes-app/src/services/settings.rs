//! Observable facade over the global configuration (`config.toml`).
//!
//! The configuration itself lives in the [`crate::settings::AppSettings`] global (the theme code
//! reads it on every frame). Screens that edit it go through this entity so observers re-render
//! and the file is saved (tokio blocking pool):
//!
//! ```ignore
//! AppModels::get(cx).settings.update(cx, |s, cx| s.edit(cx, |c| c.java.max_memory_mb = 8192));
//! ```

use gpui_kit::Context;
use hermes_store::GlobalConfig;

use crate::settings::AppSettings;

pub struct Settings {
    /// Bumped on every edit (cheap change detection for views that cache derived data).
    pub revision: u64,
}

impl Settings {
    pub fn new() -> Self {
        Self { revision: 0 }
    }

    /// Current configuration (a copy).
    pub fn config(&self, cx: &gpui_kit::App) -> GlobalConfig {
        cx.global::<AppSettings>().config.clone()
    }

    /// Applies `f` to the configuration, saves it and notifies observers.
    pub fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut GlobalConfig)) {
        f(&mut cx.global_mut::<AppSettings>().config);
        AppSettings::save(cx);
        self.revision += 1;
        cx.notify();
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self::new()
    }
}
