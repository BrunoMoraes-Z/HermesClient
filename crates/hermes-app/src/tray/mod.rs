//! System tray (notification area): with Settings → Behavior → "Minimize to system tray on close"
//! on, the launcher shows a tray icon whose left click restores the window and whose right-click
//! menu opens the launcher, plays an instance, switches the account, stops running games and local
//! servers, and quits. The menu is rebuilt whenever instances, accounts, sessions or the language change.
//!
//! Windows only for now (`tray-icon`); elsewhere [`is_active`] is always `false`, so the close
//! button keeps its default behaviour (`crate::lifecycle`).

pub mod model;
#[cfg(windows)]
mod windows;

use gpui_kit::{App, AsyncApp, Global, Subscription};
use hermes_core::AccountKind;

use crate::i18n::I18n;
use crate::lifecycle;
use crate::model::InstanceStatus;
use crate::services::AppModels;
use crate::services::launch::LaunchOptions;
use crate::settings::AppSettings;
pub use model::{TrayAction, TrayEntry, TrayState, TrayText};

impl TrayText for I18n {
    fn text(&self, id: &str) -> String {
        self.t(id)
    }

    fn text_name(&self, id: &str, name: &str) -> String {
        self.t_args(id, crate::args![("name", name)])
    }
}

/// Tray controller (GPUI global).
#[derive(Default)]
pub struct Tray {
    #[cfg(windows)]
    platform: Option<windows::PlatformTray>,
    /// What the current menu shows (with its locale): rebuilt only when this changes.
    shown: Option<(TrayState, hermes_core::Locale)>,
    _subscriptions: Vec<Subscription>,
}

impl Global for Tray {}

/// The tray can exist on this platform.
pub const SUPPORTED: bool = cfg!(windows);

/// A tray icon is shown (the close button may hide the window).
pub fn is_active(cx: &App) -> bool {
    #[cfg(windows)]
    {
        cx.try_global::<Tray>().is_some_and(|t| t.platform.is_some())
    }
    #[cfg(not(windows))]
    {
        let _ = cx;
        false
    }
}

/// Creates the controller, keeps the tray in sync with the setting and the app state, and handles
/// its events. Requires [`AppModels`] and the lifecycle global.
pub fn init(cx: &mut App) {
    let m = AppModels::get(cx);
    let subscriptions = vec![
        cx.observe(&m.settings, |_, cx| sync(cx)),
        cx.observe(&m.instances, |_, cx| sync(cx)),
        cx.observe(&m.accounts, |_, cx| sync(cx)),
        cx.observe(&m.sessions, |_, cx| sync(cx)),
        cx.observe(&m.jobs, |_, cx| sync(cx)),
        cx.observe_global::<I18n>(sync),
    ];
    cx.set_global(Tray { _subscriptions: subscriptions, ..Default::default() });
    #[cfg(windows)]
    {
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        windows::install_event_handlers(tx);
        cx.spawn(async move |cx: &mut AsyncApp| {
            use futures::StreamExt as _;
            while let Some(ev) = rx.next().await {
                cx.update(|cx| on_platform_event(ev, cx));
            }
        })
        .detach();
    }
    sync(cx);
}

#[cfg(windows)]
fn on_platform_event(ev: windows::PlatformEvent, cx: &mut App) {
    match ev {
        windows::PlatformEvent::Activate => lifecycle::show_main_window(cx),
        windows::PlatformEvent::Menu(id) => {
            let action = cx.global::<Tray>().platform.as_ref().and_then(|p| p.action(&id));
            if let Some(action) = action {
                run(action, cx);
            }
        }
    }
}

/// Snapshot of what the tray shows.
pub fn state(cx: &App) -> TrayState {
    let m = AppModels::get(cx);
    let sessions = m.sessions.read(cx);
    let jobs = m.jobs.read(cx);
    let instances = m
        .instances
        .read(cx)
        .instances
        .iter()
        .map(|i| model::TrayInstance {
            id: i.id.clone(),
            name: i.name.clone(),
            last_played: i.last_played_ts,
            running: sessions.is_running(&i.id),
            available: !matches!(i.status, InstanceStatus::Installing { .. }) && !jobs.is_locked(&i.id),
        })
        .collect();
    let accounts = m.accounts.read(cx);
    TrayState {
        instances,
        accounts: accounts
            .accounts
            .iter()
            .map(|a| model::TrayAccount {
                id: a.id.clone(),
                name: a.profile.name.clone(),
                offline: a.kind == AccountKind::Offline,
            })
            .collect(),
        active_account: accounts.default.clone(),
        running: lifecycle::running_games(cx),
        servers: lifecycle::running_servers(cx),
        share: crate::services::share_world::tray_state(cx),
    }
}

/// Shows, updates or removes the tray icon to match the setting and the app state.
pub fn sync(cx: &mut App) {
    let wanted = SUPPORTED && cx.global::<AppSettings>().config.behavior.close_to_tray;
    #[cfg(windows)]
    {
        if !wanted {
            if cx.global_mut::<Tray>().platform.take().is_some() {
                cx.global_mut::<Tray>().shown = None;
                // Never leave a hidden window without a way back.
                if cx.global::<lifecycle::Lifecycle>().hidden {
                    lifecycle::show_main_window(cx);
                }
            }
            return;
        }
        let state = state(cx);
        let i18n = cx.global::<I18n>();
        let locale = i18n.locale();
        let tip = model::tooltip(&state, i18n);
        let entries = model::build_menu(&state, i18n);
        let tray = cx.global_mut::<Tray>();
        if tray.platform.is_none() {
            match windows::PlatformTray::new(&tip) {
                Ok(p) => tray.platform = Some(p),
                Err(e) => {
                    tracing::warn!("could not create the tray icon: {e}");
                    return;
                }
            }
            tray.shown = None;
        }
        if tray.shown.as_ref().is_some_and(|(s, l)| *s == state && *l == locale) {
            return;
        }
        if let Some(p) = tray.platform.as_mut() {
            p.set_tooltip(&tip);
            p.set_menu(&entries);
        }
        tray.shown = Some((state, locale));
    }
    #[cfg(not(windows))]
    let _ = wanted;
}

/// Runs a tray menu action.
pub fn run(action: TrayAction, cx: &mut App) {
    match action {
        TrayAction::Open => lifecycle::show_main_window(cx),
        TrayAction::More => lifecycle::show_route(crate::app::Route::Library, cx),
        TrayAction::Play(id) => play(&id, cx),
        TrayAction::UseAccount(id) => {
            AppModels::get(cx).accounts.update(cx, |a, cx| a.set_default(&id, cx));
            // A check item toggles itself when clicked: redraw the menu from the state.
            cx.global_mut::<Tray>().shown = None;
            sync(cx);
        }
        TrayAction::Stop(id) => AppModels::get(cx).sessions.update(cx, |s, cx| s.stop(&id, cx)),
        TrayAction::StopServer(id) => {
            if let Some(m) = crate::services::server_hub::local::LocalServers::existing(cx)
                && let Some(id) = hermes_core::InstanceId::parse(&id)
            {
                m.update(cx, |m, cx| m.stop(&id, cx));
            }
        }
        TrayAction::OpenShare => lifecycle::show_route(crate::app::Route::ShareWorld, cx),
        TrayAction::StopShare => crate::services::share_world::stop_all(cx),
        TrayAction::Quit => lifecycle::request_quit(cx),
    }
}

/// Plays with the default account; an offline profile plays offline under its own name (no dialog:
/// the profile is already chosen). Without an account, or when the launch needs the user (missing
/// manual downloads), the window is shown so the prompt or error is visible.
fn play(id: &str, cx: &mut App) {
    let m = AppModels::get(cx);
    if m.instances.read(cx).get(id).is_some_and(|i| i.bedrock.is_some()) {
        m.sessions.update(cx, |s, cx| s.play(id, LaunchOptions::default(), cx));
        return;
    }
    let account = m.accounts.read(cx).default_account().map(|a| a.kind);
    let needs_window = account.is_none() || m.missing.read(cx).required_count(id) > 0;
    if needs_window {
        lifecycle::show_main_window(cx);
    }
    let opts = LaunchOptions { offline: account == Some(AccountKind::Offline), ..Default::default() };
    m.sessions.update(cx, |s, cx| s.play(id, opts, cx));
}
