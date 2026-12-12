//! Hermes Client UI (GPUI). The `hermes` binary only calls [`run`].

// GPUI's derive macros emit `gpui::...` paths; GPUI Kit documents aliasing itself as `gpui`.
extern crate gpui_kit as gpui;

pub mod app;
pub mod assets;
pub mod i18n;
pub mod lifecycle;
pub mod logging;
pub mod mock;
pub mod model;
pub mod rt;
pub mod services;
pub mod settings;
pub mod shortcuts;
pub mod single_instance;
pub mod theme;
pub mod tray;
pub mod ui;

use anyhow::Context as _;
use gpui_kit::{App, AsyncApp};

use crate::i18n::I18n;
use crate::settings::AppSettings;

/// Starts the tokio runtime and the GPUI application; returns when the launcher quits (the last
/// window closed and no game runs, or "Quit" in the tray; see [`lifecycle`]).
pub fn run() -> anyhow::Result<()> {
    load_dotenv();
    logging::init();

    let tokio = rt::Tokio::build().context("failed to start the tokio runtime")?;
    let mock = services::mock_requested();
    let services = services::Services::init(tokio.handle_ref().clone(), mock)?;
    if mock {
        tracing::info!("running on mock data");
    } else {
        tracing::info!("data root: {}", services.dirs.root.display());
    }
    // One launcher per data root: a second start shows the running launcher's window instead.
    // Mock mode (screenshots, several at once) always starts a new launcher.
    let activations = if mock {
        None
    } else {
        match single_instance::acquire(&services.dirs.root) {
            single_instance::Instance::Primary(rx) => Some(rx),
            single_instance::Instance::Secondary => {
                tracing::info!("Hermes Client is already running for this data root: showing its window");
                return Ok(());
            }
        }
    };

    gpui_kit::application().with_assets(assets::AppAssets).run(move |cx: &mut App| {
        cx.set_global(tokio);
        let fonts = assets::register_fonts(cx);
        gpui_kit::init(cx);

        // Mock mode keeps settings in memory (screenshots never touch the user's config).
        let settings_dirs = (!services.mock).then(|| services.dirs.clone());
        cx.set_global(services);
        let mut settings = AppSettings::load(fonts, settings_dirs);
        // Mock mode only: `HERMES_LANGUAGE=pt-BR` picks the UI language (screenshots).
        if mock && let Ok(tag) = std::env::var("HERMES_LANGUAGE") {
            settings.config.language = Some(hermes_core::Locale::negotiate(&tag));
        }
        // Mock mode only: `HERMES_MOCK_LIBRARY={"group_by":"loader"}` (JSON of `[library]`) sets the
        // library view preferences (screenshots).
        if mock
            && let Ok(src) = std::env::var("HERMES_MOCK_LIBRARY")
            && let Ok(lib) = serde_json::from_str::<hermes_store::LibraryConfig>(&src)
        {
            settings.config.library = lib;
        }
        // Mock mode only: `HERMES_MOCK_HUB=<anything>` turns the Server Hub on (screenshots).
        if mock && std::env::var_os("HERMES_MOCK_HUB").is_some() {
            settings.config.features.server_hub = true;
        }
        // Mock mode only: `HERMES_MOCK_SHARE=<anything>` turns Share world on (screenshots).
        if mock && std::env::var_os("HERMES_MOCK_SHARE").is_some() {
            settings.config.features.share_world = true;
        }
        // Mock mode only: `HERMES_MOCK_TRAY=1` turns "Minimize to system tray on close" on (screenshots).
        if mock && std::env::var("HERMES_MOCK_TRAY").is_ok_and(|v| v == "1") {
            settings.config.behavior.close_to_tray = true;
        }
        // The level saved in Settings → Advanced replaces the RUST_LOG default.
        if settings.config.advanced.log_level.is_some() {
            logging::set_level(settings.config.advanced.log_level);
        }
        let locale = settings.language().resolve();
        cx.set_global(settings);
        cx.set_global(I18n::new(locale));
        settings::apply_language(cx);
        settings::apply_theme(cx);
        app::bind_keys(cx);
        services::AppModels::init(cx);
        services::data_location::init(cx);
        services::updates::init(cx);
        services::pack_updates::init(cx);
        // Window close / headless / quit rules, then the tray icon (follows its setting live).
        lifecycle::init(cx);
        tray::init(cx);
        if let Some(mut rx) = activations {
            cx.spawn(async move |cx: &mut AsyncApp| {
                use futures::StreamExt as _;
                while rx.next().await.is_some() {
                    cx.update(lifecycle::show_main_window);
                }
            })
            .detach();
        }

        lifecycle::open_main_window(cx);
    });
    Ok(())
}

/// Loads local configuration from a `.env` file (e.g. `HERMES_MSA_CLIENT_ID`), looking next to
/// the executable first and then in the current directory and its parents. Variables already set
/// in the process environment win. A missing file is not an error.
fn load_dotenv() {
    let exe_dir_env = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(".env")));
    if let Some(path) = exe_dir_env.filter(|p| p.is_file()) {
        load_env_file(&path);
    }
    if let Ok(cwd) = std::env::current_dir()
        && let Some(path) = cwd.ancestors().map(|d| d.join(".env")).find(|p| p.is_file())
    {
        load_env_file(&path);
    }
}

/// Sets the variables of a `.env` file that are not set yet (see [`parse_env`]).
pub fn load_env_file(path: &std::path::Path) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    for (key, value) in parse_env(&text) {
        if std::env::var_os(&key).is_none() {
            // SAFETY: called at startup (and in tests) before any other thread reads or writes
            // the environment: the tokio runtime and the GPUI app are not running yet.
            unsafe { std::env::set_var(&key, value) };
        }
    }
}

/// Parses `.env` text **literally**: `KEY=VALUE` lines, `#` comment lines, an optional `export `
/// prefix and one pair of matching quotes around the value. There is no `$VAR` substitution:
/// secrets such as CurseForge API keys contain `$` (a `dotenv` loader with substitution silently
/// corrupted them, and every CurseForge request failed with 403).
pub fn parse_env(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (key, value) = line.split_once('=')?;
            let key = key.trim();
            if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            let value = value.trim();
            let unquoted = [('"', '"'), ('\'', '\'')]
                .iter()
                .find_map(|(a, b)| value.strip_prefix(*a).and_then(|v| v.strip_suffix(*b)))
                .unwrap_or(value);
            Some((key.to_owned(), unquoted.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::parse_env;

    #[test]
    fn env_values_are_literal() {
        let text =
            "# comment\nHERMES_CURSEFORGE_API_KEY=$2a$10$abc$def\nexport A = \"x y\" \nB='$HOME'\nbad line\n=x\nC=\n";
        assert_eq!(
            parse_env(text),
            vec![
                ("HERMES_CURSEFORGE_API_KEY".to_owned(), "$2a$10$abc$def".to_owned()),
                ("A".to_owned(), "x y".to_owned()),
                ("B".to_owned(), "$HOME".to_owned()),
                ("C".to_owned(), String::new()),
            ]
        );
    }
}
