//! Hermes Client UI (GPUI). The `hermes` binary only calls [`run`].

// GPUI's derive macros emit `gpui::...` paths; GPUI Kit documents aliasing itself as `gpui`.
extern crate gpui_kit as gpui;

pub mod app;
pub mod assets;
pub mod i18n;
pub mod mock;
pub mod model;
pub mod rt;
pub mod services;
pub mod settings;
pub mod theme;
pub mod ui;

use anyhow::Context as _;
use gpui_kit::{
    App, AppContext as _, Bounds, TaskExt as _, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, point,
    px, size,
};

use crate::app::HermesApp;
use crate::i18n::{I18n, t};
use crate::settings::AppSettings;

const WINDOW_SIZE: (f32, f32) = (1280., 800.);
const WINDOW_MIN_SIZE: (f32, f32) = (1024., 640.);

/// Starts the tokio runtime and the GPUI application; returns when the last window closes.
pub fn run() -> anyhow::Result<()> {
    load_dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let tokio = rt::Tokio::build().context("failed to start the tokio runtime")?;
    let mock = services::mock_requested();
    let services = services::Services::init(tokio.handle_ref().clone(), mock)?;
    if mock {
        tracing::info!("running on mock data");
    } else {
        tracing::info!("data root: {}", services.dirs.root.display());
    }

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

        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1)),
                cx,
            ))),
            window_min_size: Some(size(px(WINDOW_MIN_SIZE.0), px(WINDOW_MIN_SIZE.1))),
            // Custom title bar (see `ui::window_controls`): no OS caption, our top bar is the drag region.
            titlebar: Some(TitlebarOptions {
                title: Some(t(cx, "app-title")),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.), px(14.))),
            }),
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("hermes-client".into()),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| HermesApp::new(window, cx))).detach_and_log_err(cx);
        cx.activate(true);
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
