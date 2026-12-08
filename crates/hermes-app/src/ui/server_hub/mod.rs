//! Server Hub screens (prototype frames 16–35): home with the saved connections, the add/edit
//! connection dialog, the RCON console, a panel server's page (console, files, backups,
//! databases, schedules, network, startup, settings) and their confirmations.
//!
//! Hidden unless `[features] server_hub` is on (Settings → Experimental features): the rail icon,
//! the route, the palette commands and the shortcut only exist then, and no connection is opened
//! before the Hub is shown.

pub mod console;
pub mod dialog;
pub mod files;
pub mod home;
pub mod local;
pub mod panel;
pub mod rcon;
pub mod tabs;

use std::collections::HashSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, Styled, Subscription, Window, div, px,
};
use hermes_core::{Locale, Message};
use hermes_servers::ConnectionId;
use hermes_servers::panel::PowerState;

use crate::app::{HermesApp, Route};
use crate::i18n::{I18n, t, ta};
use crate::services::server_hub::{self as hub, HubError, HubModel};
use crate::theme::{Palette, colors};
use crate::ui::kit::activatable;
use crate::ui::widgets::{ButtonKind, button, icon};

gpui_kit::actions!(hermes, [OpenServerHub]);

/// Where in the Hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubRoute {
    Home,
    Rcon(ConnectionId),
    Panel {
        conn: ConnectionId,
        server: String,
        tab: PanelTab,
    },
    /// A local server's page (`id`: the server folder id).
    Local {
        id: String,
        tab: local::LocalTab,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelTab {
    Console,
    Files,
    Backups,
    Databases,
    Schedules,
    Network,
    Startup,
    Settings,
}

impl PanelTab {
    pub const ALL: [PanelTab; 8] = [
        PanelTab::Console,
        PanelTab::Files,
        PanelTab::Backups,
        PanelTab::Databases,
        PanelTab::Schedules,
        PanelTab::Network,
        PanelTab::Startup,
        PanelTab::Settings,
    ];

    pub fn label_id(self) -> &'static str {
        match self {
            PanelTab::Console => "hub-tab-console",
            PanelTab::Files => "hub-tab-files",
            PanelTab::Backups => "hub-tab-backups",
            PanelTab::Databases => "hub-tab-databases",
            PanelTab::Schedules => "hub-tab-schedules",
            PanelTab::Network => "hub-tab-network",
            PanelTab::Startup => "hub-tab-startup",
            PanelTab::Settings => "hub-tab-settings",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            PanelTab::Console => IconName::SquareTerminal,
            PanelTab::Files => IconName::Folder,
            PanelTab::Backups => IconName::Archive,
            PanelTab::Databases => IconName::Database,
            PanelTab::Schedules => IconName::CalendarClock,
            PanelTab::Network => IconName::Network,
            PanelTab::Startup => IconName::Rocket,
            PanelTab::Settings => IconName::Settings,
        }
    }

    pub fn parse(s: &str) -> Self {
        PanelTab::ALL.into_iter().find(|t| format!("{t:?}").eq_ignore_ascii_case(s)).unwrap_or(PanelTab::Console)
    }
}

impl HubRoute {
    /// Console and server pages fill the viewport (their regions scroll on their own).
    pub fn fills_viewport(&self) -> bool {
        !matches!(self, HubRoute::Home)
    }

    /// `HERMES_START_ROUTE=hub[/rcon/<id>|/panel/<id>/<server>[/<tab>]]` (screenshots).
    pub fn parse(parts: &[&str]) -> Self {
        match parts {
            ["rcon", id, ..] => ConnectionId::parse(id).map(HubRoute::Rcon).unwrap_or(HubRoute::Home),
            ["panel", id, server, rest @ ..] => match ConnectionId::parse(id) {
                Some(conn) => HubRoute::Panel {
                    conn,
                    server: (*server).to_owned(),
                    tab: rest.first().map(|s| PanelTab::parse(s)).unwrap_or(PanelTab::Console),
                },
                None => HubRoute::Home,
            },
            ["local", id, rest @ ..] => HubRoute::Local {
                id: (*id).to_owned(),
                tab: rest.first().map(|s| local::LocalTab::parse(s)).unwrap_or(local::LocalTab::Console),
            },
            _ => HubRoute::Home,
        }
    }
}

// ---------------------------------------------------------------------------
// Screen state

/// A dialog of the Hub, drawn over the whole window.
#[derive(Debug, Clone, PartialEq)]
pub enum Dialog {
    /// Add/edit connection (the form lives in [`HubUi::form`]).
    Connection,
    DeleteConnection(ConnectionId),
    /// First RCON connection to a public address: send the password in clear text?
    PublicRcon(ConnectionId),
    /// `stop` through RCON.
    StopRcon,
    /// Stop/restart/kill of a panel server.
    Power(hermes_servers::panel::PowerSignal),
    DeleteFiles(Vec<String>),
    Prompt(PromptKind),
    RestoreBackup {
        uuid: String,
        name: String,
        truncate: bool,
    },
    DeleteBackup {
        uuid: String,
        name: String,
    },
    /// The editor has unsaved changes.
    Unsaved(Pending),
    RemoveCredentials,
    /// Local servers: wizard, icon picker, power and delete confirmations.
    Local(local::LocalDialog),
}

/// Text prompts (one input).
#[derive(Debug, Clone, PartialEq)]
pub enum PromptKind {
    /// Rename or move (the new path, relative to the current folder or absolute).
    Rename(String),
    /// Move several entries to a folder.
    Move(Vec<String>),
    NewFolder,
    NewFile,
    CreateBackup,
}

/// What to do after the user discards unsaved editor changes.
#[derive(Debug, Clone, PartialEq)]
pub enum Pending {
    Navigate(Route),
    Back,
    Forward,
    CloseEditor,
    OpenDir(String),
    Tab(PanelTab),
}

/// Screen state of the local server pages and dialogs (one page at a time).
#[derive(Default)]
pub struct LocalUi {
    pub page: Option<Entity<local::page::LocalPage>>,
    pub wizard: Option<Entity<local::create::Wizard>>,
    pub icon: Option<Entity<local::icon::ServerIconPicker>>,
    /// Redraw the shell when the wizard / picker / page change.
    pub subs: Vec<Subscription>,
    pub icon_sub: Option<Subscription>,
    pub page_sub: Option<Subscription>,
}

pub struct HubUi {
    pub filter: Entity<InputState>,
    pub collapsed: HashSet<ConnectionId>,
    pub dialog: Option<Dialog>,
    /// Add/edit connection form (while [`Dialog::Connection`] is open).
    pub form: Option<Entity<dialog::ConnForm>>,
    /// Input of [`Dialog::Prompt`].
    pub prompt: Entity<InputState>,
    /// Extra option of a confirmation ("Create a backup first", "Delete every file first").
    pub option: bool,
    pub rcon: Option<Entity<rcon::RconConsole>>,
    pub panel: Option<Entity<panel::PanelPage>>,
    /// Keep the shell re-rendering when the console / page / form entities change.
    pub rcon_subs: Vec<Subscription>,
    pub panel_subs: Vec<Subscription>,
    pub form_subs: Vec<Subscription>,
    pub local: LocalUi,
    mock_done: bool,
    locale: Option<Locale>,
    _subs: Vec<Subscription>,
}

impl HubUi {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx));
        let prompt = cx.new(|cx| InputState::new(window, cx));
        let subs = vec![cx.subscribe(&filter, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })];
        Self {
            filter,
            collapsed: HashSet::new(),
            dialog: None,
            form: None,
            prompt,
            option: false,
            rcon: None,
            panel: None,
            rcon_subs: Vec::new(),
            panel_subs: Vec::new(),
            form_subs: Vec::new(),
            local: LocalUi::default(),
            mock_done: false,
            locale: None,
            _subs: subs,
        }
    }

    /// Drops consoles and sessions (feature turned off).
    pub fn close_all(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.panel.take() {
            p.update(cx, |p, cx| p.close(cx));
        }
        if let Some(r) = self.rcon.take() {
            r.update(cx, |r, cx| r.close(cx));
        }
        self.dialog = None;
        self.form = None;
        cx.notify();
    }
}

/// The Hub's screen state (created on first use).
pub fn ui(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> Entity<HubUi> {
    let st = app.screen::<HubUi>(cx, |cx| cx.new(|cx| HubUi::new(window, cx)));
    let locale = cx.global::<I18n>().locale();
    if st.read(cx).locale != Some(locale) {
        let ph = t(cx, "hub-filter-placeholder");
        st.update(cx, |s, cx| {
            s.locale = Some(locale);
            s.filter.update(cx, |i, cx| i.set_placeholder(ph, window, cx));
        });
    }
    st
}

pub fn hub_ui(app: &HermesApp, cx: &App) -> Option<Entity<HubUi>> {
    app.screen_existing::<HubUi>(cx)
}

// ---------------------------------------------------------------------------
// Entry points used by the shell

/// Renders a Hub route. With the feature off the route does not exist: back to the library.
pub fn render(app: &mut HermesApp, route: HubRoute, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    if !hub::enabled(cx) {
        return crate::ui::widgets::placeholder_page("hub-title", cx);
    }
    let model = HubModel::get(cx);
    model.update(cx, |h, cx| h.ensure_loaded(cx));
    mock_startup(app, &route, window, cx);
    match route {
        HubRoute::Home => home::render(app, window, cx),
        HubRoute::Rcon(id) => rcon::render(app, id, window, cx),
        HubRoute::Panel { conn, server, tab } => panel::render(app, conn, &server, tab, window, cx),
        HubRoute::Local { id, tab } => local::page::render(app, &id, tab, window, cx),
    }
}

/// Mock mode only: `HERMES_MOCK_HUB_DIALOG=rcon|panel|kill|delete|public` opens a dialog once at
/// startup (screenshots of frames 19, 20, 33 and 34).
fn mock_startup(app: &mut HermesApp, route: &HubRoute, window: &mut Window, cx: &mut Context<HermesApp>) {
    if !crate::services::Services::get(cx).mock {
        return;
    }
    let st = ui(app, window, cx);
    if st.read(cx).mock_done {
        return;
    }
    st.update(cx, |s, _| s.mock_done = true);
    let Ok(which) = std::env::var("HERMES_MOCK_HUB_DIALOG") else { return };
    match which.as_str() {
        "rcon" | "panel" => {
            let panel = which == "panel";
            let form = cx.new(|cx| dialog::ConnForm::mock_filled(panel, window, cx));
            let obs = cx.observe(&form, |_, _, cx| cx.notify());
            st.update(cx, |s, cx| {
                s.form = Some(form);
                s.form_subs = vec![obs];
                s.dialog = Some(Dialog::Connection);
                cx.notify();
            });
        }
        "kill" => dialog::ask(app, Dialog::Power(hermes_servers::panel::PowerSignal::Kill), window, cx),
        "delete" => {
            let names = vec!["ChestShop-3.12.2.jar".to_owned(), "EssentialsX-2.21.0.jar".to_owned()];
            dialog::ask(app, Dialog::DeleteFiles(names), window, cx);
        }
        "public" => {
            if let HubRoute::Rcon(id) = route {
                dialog::ask(app, Dialog::PublicRcon(*id), window, cx);
            }
        }
        other => local::mock_dialog(app, other, route, window, cx),
    }
}

/// Breadcrumb of a Hub route: labels and where each one leads.
pub fn breadcrumb(route: &HubRoute, cx: &App) -> Vec<(SharedString, Route)> {
    let home = (t(cx, "hub-title"), Route::ServerHub(HubRoute::Home));
    let Some(model) = HubModel::existing(cx) else { return vec![home] };
    let h = model.read(cx);
    match route {
        HubRoute::Home => vec![home],
        HubRoute::Rcon(id) => {
            let name = h.connection(*id).map(|c| c.name.clone()).unwrap_or_default();
            vec![home, (name.into(), Route::ServerHub(route.clone()))]
        }
        HubRoute::Panel { conn, server, .. } => {
            let conn_name = h.connection(*conn).map(|c| c.name.clone()).unwrap_or_default();
            let server_name = h
                .panel_server(*conn, server)
                .map(|s| h.server_name(*conn, &s.server))
                .unwrap_or_else(|| server.clone());
            vec![
                home.clone(),
                (conn_name.into(), Route::ServerHub(HubRoute::Home)),
                (server_name.into(), Route::ServerHub(route.clone())),
            ]
        }
        HubRoute::Local { id, .. } => {
            let name = crate::services::server_hub::local::LocalServers::existing(cx)
                .and_then(|m| m.read(cx).find(id).map(|s| s.config.name.clone()))
                .unwrap_or_else(|| id.clone());
            vec![home, (name.into(), Route::ServerHub(route.clone()))]
        }
    }
}

/// Ctrl+Shift+S (and the palette): opens the Hub when the feature is on.
pub fn open_hub(app: &mut HermesApp, _: &OpenServerHub, _: &mut Window, cx: &mut Context<HermesApp>) {
    if hub::enabled(cx) {
        app.navigate(Route::ServerHub(HubRoute::Home), cx);
    }
}

/// Esc: closes the Hub's dialog first. Returns whether something was closed.
pub fn dismiss(app: &mut HermesApp, cx: &mut Context<HermesApp>) -> bool {
    let Some(st) = hub_ui(app, cx) else { return false };
    if st.read(cx).dialog.is_none() {
        // Esc while a server page is still connecting: cancel (frame 31).
        if let Route::ServerHub(HubRoute::Panel { .. }) = &app.history.current
            && let Some(p) = st.read(cx).panel.clone()
            && p.read(cx).phase == panel::Phase::Connecting
        {
            p.update(cx, |p, cx| p.close(cx));
            app.navigate(Route::ServerHub(HubRoute::Home), cx);
            return true;
        }
        return false;
    }
    let reopen_wizard =
        matches!(st.read(cx).dialog, Some(Dialog::Local(local::LocalDialog::Icon(local::IconTarget::Wizard))));
    st.update(cx, |s, cx| {
        // Esc in the wizard's icon picker goes back to the wizard.
        s.dialog = reopen_wizard.then_some(Dialog::Local(local::LocalDialog::Create));
        s.form = None;
        cx.notify();
    });
    true
}

/// Called before leaving the current page: with unsaved editor changes, asks first (returns
/// `true` when the navigation was held back).
pub fn guard_navigation(app: &mut HermesApp, pending: Pending, cx: &mut Context<HermesApp>) -> bool {
    let Some(st) = hub_ui(app, cx) else { return false };
    // Local server Properties with unsaved edits: leaving the tab or the page asks first.
    if let Route::ServerHub(HubRoute::Local { id, tab: local::LocalTab::Properties }) = app.history.current.clone() {
        let staying = matches!(&pending, Pending::Navigate(r) if *r == app.history.current);
        if !staying
            && let Some(sid) = hermes_core::InstanceId::parse(&id)
            && local::properties::is_dirty(app, &sid, cx)
        {
            st.update(cx, |s, cx| {
                s.dialog = Some(Dialog::Unsaved(pending));
                cx.notify();
            });
            return true;
        }
    }
    if let Pending::Navigate(Route::ServerHub(HubRoute::Panel { tab: PanelTab::Files, .. })) = &pending {
        // Moving inside the same page keeps the editor.
        if matches!(app.history.current, Route::ServerHub(HubRoute::Panel { tab: PanelTab::Files, .. })) {
            return false;
        }
    }
    let dirty = st.read(cx).panel.as_ref().is_some_and(|p| p.read(cx).files.editor_dirty(cx));
    if !dirty {
        return false;
    }
    st.update(cx, |s, cx| {
        s.dialog = Some(Dialog::Unsaved(pending));
        cx.notify();
    });
    true
}

/// Feature turned off while the app runs: close consoles and leave the Hub.
pub fn on_disabled(app: &mut HermesApp, cx: &mut Context<HermesApp>) {
    if let Some(st) = hub_ui(app, cx) {
        st.update(cx, |s, cx| s.close_all(cx));
    }
    if matches!(app.history.current, Route::ServerHub(_)) {
        app.history.replace(Route::Library);
    }
}

/// The Hub's dialog over the whole window, if one is open.
pub fn render_dialog(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> Option<AnyElement> {
    let st = hub_ui(app, cx)?;
    let d = st.read(cx).dialog.clone()?;
    if !hub::enabled(cx) {
        return None;
    }
    Some(dialog::render(app, &st, d, window, cx))
}

// ---------------------------------------------------------------------------
// Shared building blocks

/// Small status dot.
pub fn dot(color: Hsla) -> Div {
    div().flex_none().size(px(7.)).rounded(px(4.)).bg(color)
}

/// Rounded square with an icon (connection and server tiles).
pub fn tile(glyph: IconName, size: f32, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(if size >= 40. { 10. } else { 8. }))
        .bg(bg)
        .child(icon(glyph, size * 0.45, fg))
}

/// Bordered metadata chip of the page headers (`RCON`, `192.168.0.24:25575`, `Paper 1.21.4`).
pub fn meta_chip(glyph: Option<IconName>, label: impl Into<SharedString>, fg: Hsla, c: &Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(24.))
        .px(px(8.))
        .rounded(px(6.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .text_size(px(12.))
        .text_color(fg)
        .when_some(glyph, |d, g| d.child(icon(g, 13., fg)))
        .child(label.into())
}

/// Thin usage bar with a semantic colour.
pub fn meter(fraction: f32, width: f32, color: Hsla, c: &Palette) -> Div {
    let f = fraction.clamp(0., 1.);
    div()
        .flex_none()
        .w(px(width))
        .h(px(4.))
        .rounded(px(2.))
        .bg(c.surface3)
        .child(div().h_full().w(px((width * f).max(if f > 0. { 2. } else { 0. }))).rounded(px(2.)).bg(color))
}

/// Colour of a usage fraction: accent, warning from 70 %, danger from 90 %.
pub fn usage_color(fraction: f32, c: &Palette) -> Hsla {
    if fraction >= 0.9 {
        c.danger
    } else if fraction >= 0.7 {
        c.warning
    } else {
        c.accent
    }
}

/// Line chart with a soft area under it (resource sparklines).
pub fn sparkline(values: Vec<f32>, max: f32, color: Hsla) -> AnyElement {
    use gpui_kit::{PathBuilder, canvas, point};
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            if values.len() < 2 {
                return;
            }
            let max = if max > 0. { max } else { values.iter().copied().fold(1., f32::max) };
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let step = w / (values.len() - 1) as f32;
            let pt = |i: usize, v: f32| {
                let y = h - (v / max).clamp(0., 1.) * (h - 2.) - 1.;
                point(bounds.origin.x + px(i as f32 * step), bounds.origin.y + px(y))
            };
            let mut area = PathBuilder::fill();
            area.move_to(point(bounds.origin.x, bounds.origin.y + px(h)));
            for (i, v) in values.iter().enumerate() {
                area.line_to(pt(i, *v));
            }
            area.line_to(point(bounds.origin.x + px(w), bounds.origin.y + px(h)));
            area.close();
            if let Ok(path) = area.build() {
                window.paint_path(path, color.opacity(0.14));
            }
            let mut line = PathBuilder::stroke(px(1.5));
            for (i, v) in values.iter().enumerate() {
                if i == 0 {
                    line.move_to(pt(i, *v));
                } else {
                    line.line_to(pt(i, *v));
                }
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size_full()
    .into_any_element()
}

/// A click action on the shell (boxed, for lists of buttons).
pub type Action = Box<dyn Fn(&mut HermesApp, &mut Window, &mut Context<HermesApp>)>;

/// Keyboard-accessible button.
pub fn btn(
    id: impl Into<gpui_kit::ElementId>,
    kind: ButtonKind,
    glyph: Option<IconName>,
    label: impl Into<SharedString>,
    cx: &mut Context<HermesApp>,
    f: impl Fn(&mut HermesApp, &mut Window, &mut Context<HermesApp>) + 'static,
) -> Stateful<Div> {
    activatable(button(id, kind, glyph, label, false, cx), cx, f)
}

/// Disabled-looking button (no action).
pub fn btn_disabled(
    id: impl Into<gpui_kit::ElementId>,
    glyph: Option<IconName>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let c = colors(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(34.))
        .px(px(14.))
        .rounded(px(8.))
        .border_1()
        .border_color(c.border)
        .text_color(c.subtle)
        .font_weight(FontWeight::MEDIUM)
        .when_some(glyph, |d, g| d.child(icon(g, 15., c.subtle)))
        .child(label.into())
}

/// Square icon button with a tooltip.
pub fn icon_btn(
    id: impl Into<gpui_kit::ElementId>,
    glyph: IconName,
    tip: SharedString,
    cx: &mut Context<HermesApp>,
    f: impl Fn(&mut HermesApp, &mut Window, &mut Context<HermesApp>) + 'static,
) -> Stateful<Div> {
    use gpui_kit::StatefulInteractiveElement as _;
    let el = crate::ui::widgets::icon_button(id, glyph, 30., false, cx)
        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx));
    activatable(el, cx, f)
}

/// Localized power state label and colour.
pub fn power_label(state: PowerState, cx: &App) -> (SharedString, Hsla) {
    let c = colors(cx);
    match state {
        PowerState::Running => (t(cx, "hub-state-online"), c.success),
        PowerState::Starting => (t(cx, "hub-state-starting"), c.warning),
        PowerState::Stopping => (t(cx, "hub-state-stopping"), c.warning),
        PowerState::Offline => (t(cx, "hub-state-offline"), c.danger),
        PowerState::Unknown => (t(cx, "hub-state-unknown"), c.muted),
    }
}

/// Localized hub error message.
pub fn error_text(e: &HubError, cx: &App) -> SharedString {
    cx.global::<I18n>().message(&e.message).into()
}

/// "12 min ago", "2 h ago", "6 days ago" from Unix seconds.
pub fn ago(unix: i64, cx: &App) -> SharedString {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let secs = (now - unix).max(0);
    if secs < 60 {
        t(cx, "hub-ago-now")
    } else if secs < 3600 {
        ta(cx, "hub-ago-minutes", crate::args![("count", secs / 60)])
    } else if secs < 86_400 {
        ta(cx, "hub-ago-hours", crate::args![("count", secs / 3600)])
    } else {
        ta(cx, "hub-ago-days", crate::args![("count", secs / 86_400)])
    }
}

/// Panel timestamp (RFC 3339) in local time: "Today, 22:15", "30/11/2026 22:10"; within the last
/// hour, relative ("12 min ago") when `relative` is set.
pub fn when(raw: &str, relative: bool, cx: &App) -> SharedString {
    use time::format_description::well_known::Rfc3339;
    let Ok(at) = time::OffsetDateTime::parse(raw, &Rfc3339) else { return SharedString::from("—") };
    let now = time::OffsetDateTime::now_utc();
    if relative && now - at < time::Duration::hours(1) && at <= now {
        return ago(at.unix_timestamp(), cx);
    }
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let local = at.to_offset(offset);
    let today = now.to_offset(offset).date();
    let hm = format!("{:02}:{:02}", local.hour(), local.minute());
    if local.date() == today {
        return ta(cx, "hub-today-at", crate::args![("time", hm)]);
    }
    let d = local.date();
    let date = match cx.global::<I18n>().locale() {
        Locale::PtBr => format!("{:02}/{:02}/{}", d.day(), u8::from(d.month()), d.year()),
        Locale::EnUs => format!("{:02}/{:02}/{}", u8::from(d.month()), d.day(), d.year()),
    };
    format!("{date} {hm}").into()
}

/// Local wall clock `HH:MM:SS` (console timestamps).
pub fn clock_now() -> String {
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let now = time::OffsetDateTime::now_utc().to_offset(offset);
    format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second())
}

/// "3 h 12 min" / "2 d 4 h" from milliseconds.
pub fn uptime_label(ms: u64, cx: &App) -> SharedString {
    let (d, h, m) = hub::logic::split_uptime(ms);
    if d > 0 {
        ta(cx, "hub-uptime-days", crate::args![("days", d), ("hours", h)])
    } else if h > 0 {
        ta(cx, "hub-uptime-hours", crate::args![("hours", h), ("minutes", m)])
    } else {
        ta(cx, "hub-uptime-minutes", crate::args![("minutes", m)])
    }
}

/// Shows a hub error as a toast.
pub fn toast_error(e: &HubError, cx: &mut App) {
    let err = hub::job_error(e);
    crate::services::AppModels::get(cx).toasts.update(cx, |t, cx| {
        t.error(&err, cx);
    });
}

pub fn toast_info(message: Message, cx: &mut App) {
    crate::services::AppModels::get(cx).toasts.update(cx, |t, cx| {
        t.info(message, cx);
    });
}

/// Section title + description of the panel tabs.
pub fn section_head(title: SharedString, desc: Option<SharedString>, c: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title))
        .when_some(desc, |d, s| d.child(div().text_size(px(12.)).text_color(c.muted).child(s)))
}

/// Uppercase column header cell.
pub fn col_head(label: SharedString, c: &Palette) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c.muted)
        .child(SharedString::from(label.to_uppercase()))
}

/// Hub-wide "requires the feature" check for actions coming from outside (palette).
pub fn available(cx: &App) -> bool {
    hub::enabled(cx)
}

/// Opens the add-connection dialog (`kind`: preselected tab).
pub fn open_add_dialog(app: &mut HermesApp, panel: bool, window: &mut Window, cx: &mut Context<HermesApp>) {
    if !hub::enabled(cx) {
        return;
    }
    let st = ui(app, window, cx);
    let form = cx.new(|cx| dialog::ConnForm::new(None, panel, window, cx));
    let obs = cx.observe(&form, |_, _, cx| cx.notify());
    st.update(cx, |s, cx| {
        s.form = Some(form);
        s.form_subs = vec![obs];
        s.dialog = Some(Dialog::Connection);
        cx.notify();
    });
}

/// Opens the add dialog on the RCON tab with the address filled in (Network tab).
pub fn open_add_rcon(app: &mut HermesApp, host: &str, port: u16, window: &mut Window, cx: &mut Context<HermesApp>) {
    open_add_dialog(app, false, window, cx);
    let Some(form) = hub_ui(app, cx).and_then(|s| s.read(cx).form.clone()) else { return };
    let (h, p) = (form.read(cx).host.clone(), form.read(cx).port.clone());
    let (host, port) = (host.to_owned(), port.to_string());
    h.update(cx, |i, cx| i.set_value(host, window, cx));
    p.update(cx, |i, cx| i.set_value(port, window, cx));
}

/// Opens the edit dialog of a connection.
pub fn open_edit_dialog(app: &mut HermesApp, id: ConnectionId, window: &mut Window, cx: &mut Context<HermesApp>) {
    let model = HubModel::get(cx);
    let Some(conn) = model.read(cx).connection(id).cloned() else { return };
    let st = ui(app, window, cx);
    let form = cx.new(|cx| dialog::ConnForm::new(Some(conn), false, window, cx));
    let obs = cx.observe(&form, |_, _, cx| cx.notify());
    st.update(cx, |s, cx| {
        s.form = Some(form);
        s.form_subs = vec![obs];
        s.dialog = Some(Dialog::Connection);
        cx.notify();
    });
}

/// Page header of the console / server pages: tile, title, status, chips and actions.
///
/// The title column takes the width the actions leave: the title truncates, the chips wrap onto
/// a second row (and each one truncates when it alone is wider than the column), so nothing ever
/// paints over the actions.
pub fn page_header(
    tile_el: Div,
    title: SharedString,
    status: AnyElement,
    chips: Vec<AnyElement>,
    actions: AnyElement,
    c: &Palette,
) -> Div {
    use gpui_kit::StatefulInteractiveElement as _;
    let tip = title.clone();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(14.))
        .px(px(28.))
        .pt(px(20.))
        .pb(px(16.))
        .child(tile_el)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .min_w_0()
                        .gap(px(10.))
                        .child(
                            div()
                                .id("hub-page-title")
                                .min_w_0()
                                .text_size(px(22.))
                                .font_weight(FontWeight::BOLD)
                                .truncate()
                                .child(title)
                                .tooltip(move |w, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                }),
                        )
                        .child(div().flex_none().child(status)),
                )
                .child(div().flex().flex_wrap().items_center().min_w_0().gap(px(6.)).children(chips)),
        )
        .child(div().flex_none().child(actions))
        .text_color(c.text)
}
