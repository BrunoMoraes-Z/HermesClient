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
    App, AppContext as _, Bounds, TaskExt as _, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, point, px, size,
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
        let settings = AppSettings::load(fonts, settings_dirs);
        let locale = settings.language().resolve();
        cx.set_global(settings);
        cx.set_global(I18n::new(locale));
        settings::apply_language(cx);
        settings::apply_theme(cx);
        app::bind_keys(cx);
        services::AppModels::init(cx);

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
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| HermesApp::new(window, cx)))
            .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}

/// Loads local configuration from a `.env` file (e.g. `HERMES_MSA_CLIENT_ID`), looking next to
/// the executable first and then in the current directory. Variables already set in the process
/// environment win. A missing file is not an error.
fn load_dotenv() {
    let exe_dir_env = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(".env")));
    if let Some(path) = exe_dir_env.filter(|p| p.is_file()) {
        let _ = dotenvy::from_path(path);
    }
    let _ = dotenvy::dotenv();
}
