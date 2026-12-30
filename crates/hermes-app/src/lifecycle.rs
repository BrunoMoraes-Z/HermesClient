//! Process lifecycle: the main window, what its close button does, staying alive without a window
//! while games run, and quitting (`docs/01-architecture.md` §3.9).
//!
//! Games run in a kill-on-close Job Object owned by this process (`docs/02-sandbox.md`), so the
//! process must outlive the window while a game runs:
//!
//! - **Close to tray** (Settings → Behavior, Windows): the close button hides the window; the tray
//!   icon ([`crate::tray`]) restores it exactly as it was (same route, same bounds).
//! - **Default**: the close button closes the window. With no game running the launcher quits as
//!   before; otherwise the process stays alive *headless* (no window) and quits once the last game
//!   exits (play time and the session log are written by `hermes-launch` before the exit event).
//!   Starting `hermes.exe` again meanwhile reopens the window in this process
//!   ([`crate::single_instance`]).
//! - **Quit** (tray menu): asks for confirmation when games are running, stops them (so their play
//!   time is recorded) and quits.
//! - **Local servers** (Server Hub) count like games: a running server keeps the process alive
//!   headless when the window closes (unless its "When Hermes closes" setting stops it), is listed
//!   in the tray, and Quit stops it gracefully.

use std::time::Duration;

use gpui_kit::{
    App, AppContext as _, AsyncApp, Bounds, Global, TaskExt as _, TitlebarOptions, Window, WindowBounds,
    WindowDecorations, WindowOptions, point, px, size,
};
use hermes_core::jobs::JobKind;

use crate::app::{HermesApp, Route};
use crate::i18n::{t, ta};
use crate::services::{AppModels, Services};

const WINDOW_SIZE: (f32, f32) = (1280., 800.);
const WINDOW_MIN_SIZE: (f32, f32) = (1024., 640.);
/// Headless: the process quits this long after the last game exited (lets the post-exit work of
/// the session, such as applying pending `options.txt` edits, finish).
const HEADLESS_QUIT_GRACE: Duration = Duration::from_secs(2);
/// Quit: how long to wait for stopped games to report their exit before quitting anyway.
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
/// Quit with local servers running: they save their worlds before exiting.
const SERVER_STOP_TIMEOUT: Duration = Duration::from_secs(75);

fn servers_alive(cx: &App) -> bool {
    crate::services::server_hub::local::LocalServers::existing(cx).is_some_and(|s| s.read(cx).keeps_process_alive())
}

/// What the window's close button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    /// Hide the window; the tray icon brings it back.
    HideToTray,
    /// Close the window (the process may stay alive headless, see [`after_last_window`]).
    Close,
}

/// The close button hides to the tray only when the setting is on *and* a tray icon exists to
/// bring the window back (it may be unsupported on this platform or have failed to register).
pub fn close_action(close_to_tray: bool, tray_active: bool) -> CloseAction {
    if close_to_tray && tray_active { CloseAction::HideToTray } else { CloseAction::Close }
}

/// What happens when no window is left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterClose {
    Quit,
    /// Something needs the process (a running game): stay alive without a window.
    StayHeadless,
}

pub fn after_last_window(keeps_alive: bool) -> AfterClose {
    if keeps_alive { AfterClose::StayHeadless } else { AfterClose::Quit }
}

/// Whether the process is needed: real (non-mock) games running or being launched.
pub fn needs_process(mock: bool, running_games: usize, launching: bool) -> bool {
    !mock && (running_games > 0 || launching)
}

/// Headless: whether to (schedule a) quit now.
pub fn should_quit_headless(windows_open: usize, needs_process: bool, quit_scheduled: bool) -> bool {
    windows_open == 0 && !needs_process && !quit_scheduled
}

/// Lifecycle state (GPUI global).
#[derive(Default)]
pub struct Lifecycle {
    /// The main window is hidden in the tray.
    pub hidden: bool,
    /// A quit is in progress (stopping games): no second confirmation, no headless.
    quitting: bool,
    /// A headless quit is scheduled (grace timer running).
    quit_scheduled: bool,
}

impl Global for Lifecycle {}

/// Sets up the lifecycle: quits when the last window closes, unless a game still runs; then quits
/// when the last game exits. Requires [`AppModels`].
pub fn init(cx: &mut App) {
    cx.set_global(Lifecycle::default());
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            // Servers set to "Stop when Hermes closes" stop now (gracefully; the process waits).
            if let Some(m) = crate::services::server_hub::local::LocalServers::existing(cx) {
                m.update(cx, |m, cx| m.on_window_closed(cx));
            }
            match after_last_window(keeps_process_alive(cx)) {
                AfterClose::Quit => cx.quit(),
                AfterClose::StayHeadless => {
                    tracing::info!("window closed while games run: staying alive until they exit");
                }
            }
        }
    })
    .detach();
    let m = AppModels::get(cx);
    cx.observe(&m.sessions, |_, cx| maybe_quit_headless(cx)).detach();
    cx.observe(&m.jobs, |_, cx| maybe_quit_headless(cx)).detach();
}

/// Running games (`(instance id, name)`), real or mock.
pub fn running_games(cx: &App) -> Vec<(String, String)> {
    AppModels::get(cx)
        .sessions
        .read(cx)
        .sessions
        .iter()
        .filter(|s| s.is_running())
        .map(|s| (s.instance_id.clone(), s.instance_name.clone()))
        .collect()
}

/// Games that quitting Hermes stops. Bedrock is started by Windows and keeps running.
fn games_stopped_on_quit(cx: &App) -> Vec<(String, String)> {
    AppModels::get(cx)
        .sessions
        .read(cx)
        .sessions
        .iter()
        .filter(|s| s.is_running() && !s.bedrock)
        .map(|s| (s.instance_id.clone(), s.instance_name.clone()))
        .collect()
}

/// Running local servers (`(server id, name)`), real or mock.
pub fn running_servers(cx: &App) -> Vec<(String, String)> {
    crate::services::server_hub::local::LocalServers::existing(cx)
        .map(|m| m.read(cx).running().into_iter().map(|(id, name)| (id.to_string(), name)).collect())
        .unwrap_or_default()
}

/// Whether the process must stay alive without a window: a game runs or is being launched, or a
/// local server runs (their Job Objects die with this process). Mock sessions have no process and
/// never keep it alive.
pub fn keeps_process_alive(cx: &App) -> bool {
    let m = AppModels::get(cx);
    let launching = m.jobs.read(cx).jobs().any(|j| j.is_active() && j.request.kind == JobKind::Launch);
    let servers = crate::services::server_hub::local::LocalServers::existing(cx)
        .is_some_and(|s| s.read(cx).keeps_process_alive());
    needs_process(Services::get(cx).mock, running_games(cx).len(), launching) || servers
}

/// The local servers changed (one started or exited): headless, quit once nothing runs.
pub fn on_servers_changed(cx: &mut App) {
    if cx.try_global::<Lifecycle>().is_some() {
        maybe_quit_headless(cx);
    }
}

/// Headless: quits (after a short grace period) once nothing needs the process any more.
fn maybe_quit_headless(cx: &mut App) {
    let scheduled = cx.global::<Lifecycle>().quit_scheduled;
    if !should_quit_headless(cx.windows().len(), keeps_process_alive(cx), scheduled) {
        return;
    }
    cx.global_mut::<Lifecycle>().quit_scheduled = true;
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(HEADLESS_QUIT_GRACE).await;
        cx.update(|cx| {
            cx.global_mut::<Lifecycle>().quit_scheduled = false;
            // A window reopened or a game started meanwhile.
            if should_quit_headless(cx.windows().len(), keeps_process_alive(cx), false) {
                tracing::info!("last game exited: quitting");
                cx.quit();
            }
        });
    })
    .detach();
}

/// Window options of the main window.
fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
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
    }
}

/// Opens the main window (startup, or reopening it after a headless period).
pub fn open_main_window(cx: &mut App) {
    let options = window_options(cx);
    gpui_kit::open_window(options, cx, |window, cx| {
        // Alt+F4, the taskbar's "Close window" and our caption button all go through here.
        window.on_window_should_close(cx, on_close_requested);
        cx.new(|cx| HermesApp::new(window, cx))
    })
    .detach_and_log_err(cx);
    cx.global_mut::<Lifecycle>().hidden = false;
    cx.activate(true);
}

/// Handles a request to close the main window. Returns `true` when the window should close,
/// `false` when it was hidden to the tray instead.
pub fn on_close_requested(window: &mut Window, cx: &mut App) -> bool {
    let close_to_tray = cx.global::<crate::settings::AppSettings>().config.behavior.close_to_tray;
    match close_action(close_to_tray, crate::tray::is_active(cx)) {
        CloseAction::HideToTray => {
            hide_window(window);
            cx.global_mut::<Lifecycle>().hidden = true;
            false
        }
        CloseAction::Close => true,
    }
}

/// Shows the main window where the user left it (from the tray or a second launch), or opens a
/// new one when the process runs headless.
pub fn show_main_window(cx: &mut App) {
    cx.global_mut::<Lifecycle>().hidden = false;
    let Some(handle) = cx.windows().into_iter().next() else {
        open_main_window(cx);
        return;
    };
    let _ = handle.update(cx, |_, window, _| show_window(window));
}

/// Shows the main window and navigates to `route`.
pub fn show_route(route: Route, cx: &mut App) {
    show_main_window(cx);
    // A freshly opened window registers its shell handle once it is built: navigate on the next
    // turn of the event loop.
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.update(|cx| {
            if let Some(shell) = cx.try_global::<crate::services::missing_files::ShellHandle>() {
                let shell = shell.0.clone();
                let _ = shell.update(cx, |app, cx| app.navigate(route, cx));
            }
        });
    })
    .detach();
}

/// Quits, asking first when games are running (quitting stops them).
pub fn request_quit(cx: &mut App) {
    if cx.global::<Lifecycle>().quitting {
        return;
    }
    let mut running = games_stopped_on_quit(cx);
    let servers = if Services::get(cx).mock { Vec::new() } else { running_servers(cx) };
    running.extend(servers);
    if running.is_empty() {
        cx.quit();
        return;
    }
    let names = running.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", ");
    let title = t(cx, "app-title").to_string();
    let text = ta(cx, "tray-quit-confirm", crate::args![("games", names), ("count", running.len() as i64)]).to_string();
    let answer = confirm(title, text);
    cx.spawn(async move |cx: &mut AsyncApp| {
        if answer.await.unwrap_or(false) {
            cx.update(stop_all_and_quit);
        }
    })
    .detach();
}

/// Stops every game and pending launch, waits for the games to exit (play time is recorded on
/// exit), then quits.
fn stop_all_and_quit(cx: &mut App) {
    cx.global_mut::<Lifecycle>().quitting = true;
    let m = AppModels::get(cx);
    let launches: Vec<_> =
        m.jobs.read(cx).jobs().filter(|j| j.is_active() && j.request.kind == JobKind::Launch).map(|j| j.id).collect();
    m.jobs.update(cx, |jobs, cx| {
        for id in launches {
            jobs.cancel(id, cx);
        }
    });
    let running = games_stopped_on_quit(cx);
    m.sessions.update(cx, |s, cx| {
        for (id, _) in &running {
            s.stop(id, cx);
        }
    });
    if let Some(local) = crate::services::server_hub::local::LocalServers::existing(cx) {
        local.update(cx, |l, cx| l.stop_all(cx));
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let step = Duration::from_millis(100);
        let mut waited = Duration::ZERO;
        // Servers save their worlds on `stop`: give them their own (longer) timeout.
        let done = |cx: &App| Services::get(cx).mock || (games_stopped_on_quit(cx).is_empty() && !servers_alive(cx));
        let timeout = if cx.update(|cx| servers_alive(cx)) { SERVER_STOP_TIMEOUT } else { STOP_TIMEOUT };
        while waited < timeout && !cx.update(|cx| done(cx)) {
            cx.background_executor().timer(step).await;
            waited += step;
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Asks a yes/no question in a native message box (off the UI thread, so the event loop keeps
/// running). Resolves to `true` for "Yes".
fn confirm(title: String, text: String) -> futures::channel::oneshot::Receiver<bool> {
    let (tx, rx) = futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let answer = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Warning)
            .set_title(title)
            .set_description(text)
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        let _ = tx.send(answer == rfd::MessageDialogResult::Yes);
    });
    rx
}

#[cfg(windows)]
fn hwnd(window: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as _),
        _ => None,
    }
}

/// Hides the window (it keeps its route, state and bounds).
fn hide_window(window: &Window) {
    #[cfg(windows)]
    if let Some(hwnd) = hwnd(window) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
        // SAFETY: `hwnd` is the live top-level window owned by this GPUI `Window`.
        unsafe { ShowWindow(hwnd, SW_HIDE) };
        return;
    }
    window.minimize_window();
}

/// Shows a hidden (or minimized) window and brings it to the foreground.
fn show_window(window: &mut Window) {
    #[cfg(windows)]
    if let Some(hwnd) = hwnd(window) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SW_SHOW, ShowWindow};
        // SAFETY: `hwnd` is the live top-level window owned by this GPUI `Window`.
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                ShowWindow(hwnd, SW_SHOW);
            }
        }
    }
    // Restores a minimized window and takes the foreground.
    window.activate_window();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_hides_to_tray_only_when_enabled_and_the_tray_exists() {
        assert_eq!(close_action(true, true), CloseAction::HideToTray);
        assert_eq!(close_action(true, false), CloseAction::Close, "no tray icon to bring the window back");
        assert_eq!(close_action(false, true), CloseAction::Close);
        assert_eq!(close_action(false, false), CloseAction::Close);
    }

    /// A fake long-running session: the window closes while the game runs, the process stays
    /// headless through every state change until the game (and its launch) are gone.
    #[test]
    fn headless_process_waits_for_the_last_game() {
        // Window closed while one game runs and a second one is launching.
        let mut running = 1;
        let mut launching = true;
        assert_eq!(after_last_window(needs_process(false, running, launching)), AfterClose::StayHeadless);
        // The launch becomes a running session, the first game exits: still a game left.
        launching = false;
        running = 1;
        assert!(!should_quit_headless(0, needs_process(false, running, launching), false));
        // The last game exits: quit (once).
        running = 0;
        assert!(should_quit_headless(0, needs_process(false, running, launching), false));
        assert!(!should_quit_headless(0, needs_process(false, running, launching), true), "already scheduled");
        // A window reopened meanwhile (second launch): no quit.
        assert!(!should_quit_headless(1, false, false));
        // Mock sessions never hold the process.
        assert!(!needs_process(true, 3, true));
    }

    #[test]
    fn last_window_quits_only_when_nothing_needs_the_process() {
        assert_eq!(after_last_window(false), AfterClose::Quit);
        assert_eq!(after_last_window(true), AfterClose::StayHeadless);
    }
}
