//! Dialogs of the Hub: add/edit connection (frames 19–20) and the confirmations (frames 33–34,
//! public RCON, delete, restore, unsaved changes, text prompts).

use std::collections::BTreeSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, Styled, Subscription, Task, Window, div, px,
};
use hermes_core::SecretString;
use hermes_servers::panel::{PanelFlavor, PowerSignal, Server};
use hermes_servers::rcon::DEFAULT_PORT;
use hermes_servers::{ConnectionDraft, ConnectionTarget, NetworkScope, SavedConnection};

use super::{Dialog, HubUi, Pending, PromptKind, btn, tile};
use crate::app::{HermesApp, Route};
use crate::i18n::{t, ta};
use crate::services::server_hub::{self as hub, HubError, HubModel, TestResult};
use crate::theme::{Palette, colors};
use crate::ui::kit::{activatable, check_box, field_label, modal};
use crate::ui::widgets::{ButtonKind, icon, keycap};

#[derive(Debug, Clone, PartialEq)]
pub enum TestState {
    Idle,
    Running,
    Done(TestResult),
    Failed(HubError),
}

/// State of the add/edit connection dialog.
pub struct ConnForm {
    pub editing: Option<SavedConnection>,
    pub panel: bool,
    pub flavor: PanelFlavor,
    pub name: Entity<InputState>,
    pub host: Entity<InputState>,
    pub port: Entity<InputState>,
    pub password: Entity<InputState>,
    pub url: Entity<InputState>,
    pub key: Entity<InputState>,
    pub panel_name: Entity<InputState>,
    pub test: TestState,
    /// Panel servers ticked "Show in the Hub".
    pub shown: BTreeSet<String>,
    pub error: Option<HubError>,
    pub saving: bool,
    task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl ConnForm {
    pub fn new(editing: Option<SavedConnection>, panel: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |window: &mut Window, cx: &mut Context<Self>, ph: SharedString, value: String| {
            cx.new(|cx| {
                let mut s = InputState::new(window, cx);
                s.set_placeholder(ph, window, cx);
                if !value.is_empty() {
                    s.set_value(value, window, cx);
                }
                s
            })
        };
        let (mut name_v, mut host_v, mut port_v, mut url_v) =
            (String::new(), String::new(), DEFAULT_PORT.to_string(), String::new());
        let mut flavor = PanelFlavor::Pterodactyl;
        let mut panel = panel;
        if let Some(conn) = &editing {
            name_v = conn.name.clone();
            match &conn.target {
                ConnectionTarget::Rcon { host, port } => {
                    host_v = host.clone();
                    port_v = port.to_string();
                    panel = false;
                }
                ConnectionTarget::Panel { url, flavor: f, .. } => {
                    url_v = url.clone();
                    flavor = *f;
                    panel = true;
                }
            }
        }
        let secret_ph = if editing.is_some() { t(cx, "hub-form-secret-unchanged") } else { SharedString::default() };
        let name =
            input(window, cx, t(cx, "hub-form-name-placeholder"), if panel { String::new() } else { name_v.clone() });
        let host = input(window, cx, "192.168.0.10".into(), host_v);
        let port = input(window, cx, DEFAULT_PORT.to_string().into(), port_v);
        let password = cx.new(|cx| {
            let mut s = InputState::new(window, cx).masked(true);
            s.set_placeholder(secret_ph.clone(), window, cx);
            s
        });
        let url = input(window, cx, "https://panel.example.com".into(), url_v);
        let key = cx.new(|cx| {
            let mut s = InputState::new(window, cx).masked(true);
            s.set_placeholder(if editing.is_some() { secret_ph.clone() } else { "ptlc_…".into() }, window, cx);
            s
        });
        let panel_name =
            input(window, cx, t(cx, "hub-form-panel-name-placeholder"), if panel { name_v } else { String::new() });
        let mut subs = Vec::new();
        for i in [&name, &host, &port, &password, &url, &key, &panel_name] {
            subs.push(cx.subscribe(i, |this: &mut Self, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.error = None;
                    cx.notify();
                }
            }));
        }
        Self {
            editing,
            panel,
            flavor,
            name,
            host,
            port,
            password,
            url,
            key,
            panel_name,
            test: TestState::Idle,
            shown: BTreeSet::new(),
            error: None,
            saving: false,
            task: None,
            _subs: subs,
        }
    }

    /// Mock mode: the form as in frames 19 (RCON) and 20 (panel), already tested.
    pub fn mock_filled(panel: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut f = Self::new(None, panel, window, cx);
        let set = |e: &Entity<InputState>, v: &str, window: &mut Window, cx: &mut Context<Self>| {
            let v = v.to_owned();
            e.update(cx, |i, cx| i.set_value(v, window, cx));
        };
        if panel {
            set(&f.url, "https://painel.anacraft.com.br", window, cx);
            set(&f.key, "ptlc_8Hq2mZ7vR1xW4kT9pL3nB6cY0Xk3P", window, cx);
            set(&f.panel_name, "AnaCraft Hosting", window, cx);
            let servers: Vec<Server> = hub::mock::servers().into_iter().map(|s| s.server).collect();
            f.shown = servers.iter().take(3).map(|s| s.identifier.clone()).collect();
            f.test = TestState::Done(TestResult::Panel { account: "bruno.mc".into(), servers });
        } else {
            set(&f.name, "Modpack teste (VPS)", window, cx);
            set(&f.host, "203.0.113.18", window, cx);
            set(&f.password, "hunter2hunter2xx", window, cx);
            f.test = TestState::Done(TestResult::Rcon { latency_ms: 48, scope: NetworkScope::Public });
        }
        f
    }

    fn secret(&self, cx: &App) -> Option<SecretString> {
        let s = if self.panel { self.key.read(cx).value() } else { self.password.read(cx).value() };
        (!s.is_empty()).then(|| SecretString::new(s.to_string()))
    }

    fn target(&self, cx: &App) -> Result<ConnectionTarget, HubError> {
        if self.panel {
            let url = self.url.read(cx).value().trim().to_owned();
            let allow_insecure_localhost = url.starts_with("http://")
                && hermes_servers::NetworkScope::of_host(&host_of(&url)) == NetworkScope::Loopback;
            Ok(ConnectionTarget::Panel { url, flavor: self.flavor, allow_insecure_localhost })
        } else {
            let host = self.host.read(cx).value().trim().to_owned();
            let port_raw = self.port.read(cx).value().trim().to_owned();
            let port = if port_raw.is_empty() { DEFAULT_PORT } else { port_raw.parse::<u16>().unwrap_or(0) };
            if port == 0 {
                let e = hermes_servers::ConnectionError::InvalidPort;
                return Err((&e).into());
            }
            Ok(ConnectionTarget::Rcon { host, port })
        }
    }

    fn draft(&self, cx: &App) -> Result<ConnectionDraft, HubError> {
        let target = self.target(cx)?;
        let name = if self.panel {
            let n = self.panel_name.read(cx).value().trim().to_owned();
            if n.is_empty() { host_of(&self.url.read(cx).value()) } else { n }
        } else {
            self.name.read(cx).value().trim().to_owned()
        };
        Ok(ConnectionDraft { name, target })
    }

    fn run_test(&mut self, cx: &mut Context<Self>) {
        let target = match self.target(cx) {
            Ok(t) => t,
            Err(e) => {
                self.test = TestState::Failed(e);
                cx.notify();
                return;
            }
        };
        let secret = self.secret(cx);
        let editing = self.editing.as_ref().map(|c| c.id);
        let model = HubModel::get(cx);
        let task = model.update(cx, |h, cx| h.test_connection(editing, target, secret, cx));
        self.test = TestState::Running;
        self.task = Some(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |f, cx| {
                f.test = match r {
                    Ok(res) => {
                        if let TestResult::Panel { servers, .. } = &res {
                            let hidden = editing
                                .map(|id| {
                                    HubModel::get(cx)
                                        .read(cx)
                                        .prefs
                                        .hidden_servers
                                        .get(&id.to_string())
                                        .cloned()
                                        .unwrap_or_default()
                                })
                                .unwrap_or_default();
                            f.shown =
                                servers.iter().map(|s| s.identifier.clone()).filter(|i| !hidden.contains(i)).collect();
                        }
                        TestState::Done(res)
                    }
                    Err(e) => TestState::Failed(e),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn host_of(url: &str) -> String {
    let u = url.trim();
    let parsed = reqwest::Url::parse(u).or_else(|_| reqwest::Url::parse(&format!("https://{u}")));
    parsed.ok().and_then(|p| p.host_str().map(str::to_owned)).unwrap_or_else(|| u.to_owned())
}

// ---------------------------------------------------------------------------

pub(super) fn close(app: &mut HermesApp, cx: &mut Context<HermesApp>) {
    if let Some(st) = super::hub_ui(app, cx) {
        st.update(cx, |s, cx| {
            s.dialog = None;
            s.form = None;
            s.option = false;
            cx.notify();
        });
    }
}

/// Renders the open dialog.
pub fn render(
    app: &mut HermesApp,
    st: &Entity<HubUi>,
    d: Dialog,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    match d {
        Dialog::Connection => match st.read(cx).form.clone() {
            Some(form) => connection_dialog(app, &form, window, cx),
            None => div().into_any_element(),
        },
        Dialog::Local(d) => super::local::render_dialog(app, st, d, window, cx),
        other => confirmation(app, st, other, window, cx),
    }
}

fn tab_button(
    id: &'static str,
    glyph: IconName,
    label: SharedString,
    active: bool,
    cx: &mut Context<HermesApp>,
    panel: bool,
    form: Entity<ConnForm>,
) -> AnyElement {
    let c = colors(cx);
    let el = div()
        .id(id)
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(32.))
        .rounded(px(6.))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .cursor_pointer()
        .when(active, |d| d.bg(c.surface3).font_weight(FontWeight::SEMIBOLD).text_color(c.text))
        .when(!active, |d| d.text_color(c.muted).hover(move |s| s.text_color(c.text)))
        .child(icon(glyph, 14., if active { c.text } else { c.muted }))
        .child(label);
    let locked = form.read(cx).editing.is_some();
    if locked {
        return el.into_any_element();
    }
    activatable(el, cx, move |_, _, cx| {
        form.update(cx, |f, cx| {
            f.panel = panel;
            f.test = TestState::Idle;
            f.error = None;
            cx.notify();
        })
    })
    .into_any_element()
}

fn field(label: SharedString, input: AnyElement, hint: Option<SharedString>, c: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(field_label(label, c).text_color(c.text))
        .child(input)
        .when_some(hint, |d, h| d.child(div().text_size(px(12.)).text_color(c.muted).child(h)))
}

fn connection_dialog(
    app: &mut HermesApp,
    form: &Entity<ConnForm>,
    _window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let _ = app;
    let c = colors(cx);
    let (panel, editing) = {
        let f = form.read(cx);
        (f.panel, f.editing.is_some())
    };
    let title = if editing { t(cx, "hub-form-edit-title") } else { t(cx, "hub-form-add-title") };

    let tabs = div()
        .flex()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(8.))
        .bg(c.bg)
        .border_1()
        .border_color(c.border)
        .child(tab_button(
            "hub-form-tab-rcon",
            IconName::SquareTerminal,
            "RCON".into(),
            !panel,
            cx,
            false,
            form.clone(),
        ))
        .child(tab_button(
            "hub-form-tab-panel",
            IconName::PanelsTopLeft,
            "Pterodactyl / Pelican".into(),
            panel,
            cx,
            true,
            form.clone(),
        ));

    let f = Fields::of(form, cx);
    let mut body = div().flex().flex_col().gap(px(14.)).px(px(20.)).pb(px(16.)).child(tabs);
    if !panel {
        let host = f.host.read(cx).value().to_string();
        let scope = NetworkScope::of_host(&host);
        let public = !host.trim().is_empty() && scope.plaintext_warning();
        body = body
            .child(field(t(cx, "hub-form-name"), Input::new(&f.name).into_any_element(), None, &c))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(div().flex_1().child(field(
                        t(cx, "hub-form-host"),
                        Input::new(&f.host).into_any_element(),
                        Some(t(cx, "hub-form-host-hint")),
                        &c,
                    )))
                    .child(div().w(px(130.)).child(field(
                        t(cx, "hub-form-port"),
                        Input::new(&f.port).into_any_element(),
                        Some(ta(cx, "hub-form-port-hint", crate::args![("port", DEFAULT_PORT.to_string())])),
                        &c,
                    ))),
            )
            .child(field(
                t(cx, "hub-form-password"),
                Input::new(&f.password).mask_toggle().into_any_element(),
                Some(t(cx, "hub-form-password-hint")),
                &c,
            ))
            .when(public, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .p(px(14.))
                        .rounded(px(10.))
                        .bg(c.warning_soft)
                        .border_1()
                        .border_color(c.warning.opacity(0.6))
                        .child(icon(IconName::LockOpen, 18., c.warning))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "hub-rcon-warning-title")))
                                .child(div().text_size(px(12.)).text_color(c.muted).child(t(
                                    cx,
                                    if scope == NetworkScope::Unresolved {
                                        "hub-rcon-warning-name"
                                    } else {
                                        "hub-rcon-warning-public"
                                    },
                                ))),
                        )
                        .child(btn(
                            "hub-rcon-learn",
                            ButtonKind::Ghost,
                            None,
                            t(cx, "hub-learn-more"),
                            cx,
                            |_, _, cx| cx.open_url("https://minecraft.wiki/w/RCON"),
                        )),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(icon(IconName::Lock, 13., c.success))
                    .child(t(cx, "hub-form-vault-password")),
            );
    } else {
        let url_value = f.url.read(cx).value().to_string();
        let key_page = format!("https://{}/account/api", host_of(&url_value));
        let flavor = f.flavor;
        let form_a = form.clone();
        let flavor_seg = crate::ui::kit::segmented(
            "hub-form-flavor",
            vec![
                ("Pterodactyl".into(), flavor == PanelFlavor::Pterodactyl, true),
                ("Pelican".into(), flavor == PanelFlavor::Pelican, true),
            ],
            false,
            cx,
            move |_, i, _, cx| {
                form_a.update(cx, |f, cx| {
                    f.flavor = if i == 1 { PanelFlavor::Pelican } else { PanelFlavor::Pterodactyl };
                    cx.notify();
                })
            },
        );
        body = body
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .items_start()
                    .child(div().flex_1().child(field(
                        t(cx, "hub-form-url"),
                        Input::new(&f.url).prefix(icon(IconName::Globe, 15., c.muted)).into_any_element(),
                        Some(t(cx, "hub-form-url-hint")),
                        &c,
                    )))
                    .child(field(t(cx, "hub-form-flavor"), flavor_seg.into_any_element(), None, &c)),
            )
            .child(field(t(cx, "hub-form-key"), Input::new(&f.key).mask_toggle().into_any_element(), None, &c))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(c.bg)
                    .border_1()
                    .border_color(c.border)
                    .child(icon(IconName::KeyRound, 15., c.accent))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-form-key-hint")))
                            .when(!url_value.trim().is_empty(), |d| {
                                d.child(activatable(
                                    div()
                                        .id("hub-form-key-link")
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .text_size(px(12.))
                                        .text_color(c.accent)
                                        .cursor_pointer()
                                        .child(t(cx, "hub-form-key-link"))
                                        .child(icon(IconName::ExternalLink, 12., c.accent)),
                                    cx,
                                    move |_, _, cx| cx.open_url(&key_page),
                                ))
                            }),
                    ),
            )
            .child(field(t(cx, "hub-form-panel-name"), Input::new(&f.panel_name).into_any_element(), None, &c));
        if let TestState::Done(TestResult::Panel { account, servers }) = &f.test {
            body = body.child(panel_result(form, account, servers, cx));
        }
    }
    let f = Fields::of(form, cx);
    let test_status: AnyElement = match &f.test {
        TestState::Idle => div().into_any_element(),
        TestState::Running => div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(c.muted)
            .child(crate::ui::widgets::spinner(14., c.muted))
            .child(t(cx, "hub-form-testing"))
            .into_any_element(),
        TestState::Done(TestResult::Rcon { latency_ms, .. }) => div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(c.success)
            .child(icon(IconName::CircleCheck, 15., c.success))
            .child(ta(cx, "hub-form-test-ok", crate::args![("ms", *latency_ms as i64)]))
            .into_any_element(),
        TestState::Done(TestResult::Panel { .. }) => div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(c.muted)
            .child(icon(IconName::Lock, 13., c.muted))
            .child(t(cx, "hub-form-vault-key"))
            .into_any_element(),
        TestState::Failed(e) => div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .text_color(c.danger)
            .child(icon(IconName::CircleX, 15., c.danger))
            .child(div().flex_1().min_w_0().line_clamp(2).text_size(px(12.)).child(super::error_text(e, cx)))
            .into_any_element(),
    };
    let (save_error, saving) = {
        let f = form.read(cx);
        (f.error.clone(), f.saving)
    };
    let form_t = form.clone();
    let form_s = form.clone();
    let footer = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(20.))
        .py(px(14.))
        .border_t_1()
        .border_color(c.border)
        .child(btn(
            "hub-form-test",
            ButtonKind::Secondary,
            Some(IconName::Unplug),
            t(cx, "hub-form-test"),
            cx,
            move |_, _, cx| form_t.update(cx, |f, cx| f.run_test(cx)),
        ))
        .child(div().flex_1().min_w_0().child(test_status))
        .child(btn("hub-form-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), cx, |this, _, cx| {
            close(this, cx)
        }))
        .child(
            btn(
                "hub-form-save",
                ButtonKind::Primary,
                Some(if saving { IconName::LoaderCircle } else { IconName::Check }),
                t(cx, "action-save"),
                cx,
                move |this, _, cx| save(this, &form_s, cx),
            )
            .child(
                keycap("Ctrl Enter", &c)
                    .bg(c.accent_hover)
                    .text_color(c.accent_fg)
                    .border_color(c.accent_fg.opacity(0.3)),
            ),
        );

    let content = div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .px(px(20.))
                .pt(px(18.))
                .pb(px(14.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(2.))
                        .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-form-subtitle"))),
                )
                .child(keycap("Esc", &c))
                .child(super::icon_btn("hub-form-close", IconName::X, t(cx, "action-cancel"), cx, |this, _, cx| {
                    close(this, cx)
                })),
        )
        .child(body)
        .when_some(save_error, |d, e| {
            d.child(div().px(px(20.)).pb(px(12.)).child(crate::ui::kit::banner(
                crate::ui::kit::Tone::Danger,
                super::error_text(&e, cx),
                None,
                &c,
            )))
        })
        .child(footer)
        .capture_key_down(cx.listener({
            let form = form.clone();
            move |this, ev: &gpui_kit::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "enter" && ev.keystroke.modifiers.secondary(cx) {
                    cx.stop_propagation();
                    save(this, &form, cx);
                }
            }
        }));
    modal("hub-conn-dialog", 620., content, cx, |this, _, cx| close(this, cx))
}

/// Cloned handles of the form (so `cx` stays free while building the dialog).
struct Fields {
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    password: Entity<InputState>,
    url: Entity<InputState>,
    key: Entity<InputState>,
    panel_name: Entity<InputState>,
    flavor: PanelFlavor,
    test: TestState,
}

impl Fields {
    fn of(form: &Entity<ConnForm>, cx: &App) -> Self {
        let f = form.read(cx);
        Self {
            name: f.name.clone(),
            host: f.host.clone(),
            port: f.port.clone(),
            password: f.password.clone(),
            url: f.url.clone(),
            key: f.key.clone(),
            panel_name: f.panel_name.clone(),
            flavor: f.flavor,
            test: f.test.clone(),
        }
    }
}

fn panel_result(form: &Entity<ConnForm>, account: &str, servers: &[Server], cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let shown = form.read(cx).shown.clone();
    let rows: Vec<AnyElement> = servers
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let ident = s.identifier.clone();
            let on = shown.contains(&ident);
            let form = form.clone();
            activatable(
                div()
                    .id(("hub-form-srv", i))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(32.))
                    .px(px(14.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .cursor_pointer()
                    .hover(move |st| st.bg(c.surface2))
                    .child(check_box(on, &c))
                    .child(div().text_color(if on { c.text } else { c.muted }).child(s.name.clone()))
                    .child(div().text_size(px(12.)).text_color(c.subtle).child(s.node.clone())),
                cx,
                move |_, _, cx| {
                    let ident = ident.clone();
                    form.update(cx, |f, cx| {
                        if !f.shown.remove(&ident) {
                            f.shown.insert(ident);
                        }
                        cx.notify();
                    })
                },
            )
            .into_any_element()
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .rounded(px(10.))
        .border_1()
        .border_color(c.success.opacity(0.6))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .py(px(10.))
                .bg(c.success_soft)
                .child(icon(IconName::CircleCheck, 15., c.success))
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).text_size(px(12.)).child(ta(
                    cx,
                    "hub-form-panel-ok",
                    crate::args![("account", account.to_owned()), ("count", servers.len() as i64)],
                )))
                .child(div().text_size(px(11.)).text_color(c.muted).child(t(cx, "hub-form-show-in-hub"))),
        )
        .child(div().flex().flex_col().p(px(4.)).max_h(px(180.)).overflow_hidden().children(rows))
        .into_any_element()
}

fn save(app: &mut HermesApp, form: &Entity<ConnForm>, cx: &mut Context<HermesApp>) {
    let _ = app;
    let (draft, secret, editing, panel, tested) = {
        let f = form.read(cx);
        if f.saving {
            return;
        }
        let tested: Option<Vec<String>> = match &f.test {
            TestState::Done(TestResult::Panel { servers, .. }) => {
                Some(servers.iter().map(|s| s.identifier.clone()).collect())
            }
            _ => None,
        };
        (f.draft(cx), f.secret(cx), f.editing.as_ref().map(|c| c.id), f.panel, tested)
    };
    let draft = match draft {
        Ok(d) => d,
        Err(e) => {
            form.update(cx, |f, cx| {
                f.error = Some(e);
                cx.notify();
            });
            return;
        }
    };
    let shown = form.read(cx).shown.clone();
    let model = HubModel::get(cx);
    let task = model.update(cx, |h, cx| h.save_connection(editing, draft, secret, cx));
    form.update(cx, |f, cx| {
        f.saving = true;
        cx.notify();
    });
    let form2 = form.clone();
    cx.spawn(async move |this, cx| {
        let r = task.await;
        let _ = this.update(cx, |app, cx| match r {
            Ok(saved) => {
                if panel && let Some(all) = tested {
                    let key = saved.id.to_string();
                    HubModel::get(cx).update(cx, |h, cx| {
                        h.update_prefs(cx, |p| {
                            for s in &all {
                                p.set_hidden(&key, s, !shown.contains(s));
                            }
                        })
                    });
                }
                close(app, cx);
            }
            Err(e) => form2.update(cx, |f, cx| {
                f.saving = false;
                f.error = Some(e);
                cx.notify();
            }),
        });
    })
    .detach();
}

// ---------------------------------------------------------------------------
// Confirmations

pub(super) struct Confirm {
    pub glyph: IconName,
    pub fg: Hsla,
    pub bg: Hsla,
    pub title: SharedString,
    pub text: SharedString,
    pub extra: Option<AnyElement>,
    pub buttons: Vec<AnyElement>,
}

pub(super) fn confirm_frame(id: &'static str, k: Confirm, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let content = div().flex().gap(px(14.)).p(px(22.)).child(tile(k.glyph, 40., k.fg, k.bg).rounded(px(20.))).child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(10.))
            .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(k.title))
            .child(div().text_color(c.muted).child(k.text))
            .when_some(k.extra, |d, e| d.child(e))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(10.))
                    .pt(px(8.))
                    .child(
                        btn(
                            "hub-confirm-cancel",
                            ButtonKind::Ghost,
                            None,
                            t(cx, "action-cancel"),
                            cx,
                            |this, _, cx| close(this, cx),
                        )
                        .child(keycap("Esc", &c)),
                    )
                    .children(k.buttons),
            ),
    );
    modal(id, 500., content, cx, |this, _, cx| close(this, cx))
}

pub(super) fn info_box(rows: Vec<(IconName, SharedString, Hsla)>, c: &Palette) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(12.))
        .rounded(px(8.))
        .bg(c.bg)
        .border_1()
        .border_color(c.border)
        .children(rows.into_iter().map(|(g, text, color)| {
            div().flex().items_center().gap(px(8.)).text_size(px(12.)).child(icon(g, 14., color)).child(text)
        }))
        .into_any_element()
}

fn option_row(label: SharedString, st: &Entity<HubUi>, cx: &mut Context<HermesApp>) -> AnyElement {
    let on = st.read(cx).option;
    let st = st.clone();
    crate::ui::kit::checkbox("hub-confirm-option", label, on, None, cx, move |_, v, _, cx| {
        st.update(cx, |s, cx| {
            s.option = v;
            cx.notify();
        })
    })
    .into_any_element()
}

fn confirmation(
    app: &mut HermesApp,
    st: &Entity<HubUi>,
    d: Dialog,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let danger = |label: SharedString, glyph: IconName, cx: &mut Context<HermesApp>, f: super::Action| {
        btn("hub-confirm-ok", ButtonKind::Danger, Some(glyph), label, cx, move |this, w, cx| f(this, w, cx))
            .into_any_element()
    };
    let primary = |label: SharedString, glyph: IconName, cx: &mut Context<HermesApp>, f: super::Action| {
        btn("hub-confirm-ok", ButtonKind::Primary, Some(glyph), label, cx, move |this, w, cx| f(this, w, cx))
            .into_any_element()
    };
    match d {
        Dialog::Connection | Dialog::Local(_) => div().into_any_element(),
        Dialog::DeleteConnection(id) => {
            let name = HubModel::get(cx).read(cx).connection(id).map(|c| c.name.clone()).unwrap_or_default();
            let k = Confirm {
                glyph: IconName::Trash,
                fg: c.danger,
                bg: c.danger_soft,
                title: ta(cx, "hub-delete-connection-title", crate::args![("name", name)]),
                text: t(cx, "hub-delete-connection-text"),
                extra: None,
                buttons: vec![danger(
                    t(cx, "hub-delete-connection"),
                    IconName::Trash,
                    cx,
                    Box::new(move |this, _, cx| {
                        close(this, cx);
                        HubModel::get(cx).update(cx, |h, cx| h.delete_connection(id, cx));
                        if matches!(&this.history.current, Route::ServerHub(r) if *r != super::HubRoute::Home) {
                            this.navigate(Route::ServerHub(super::HubRoute::Home), cx);
                        }
                    }),
                )],
            };
            confirm_frame("hub-confirm-delete-conn", k, cx)
        }
        Dialog::PublicRcon(id) => {
            let conn = HubModel::get(cx).read(cx).connection(id).cloned();
            let address = conn.as_ref().map(|c| super::home::target_label(&c.target)).unwrap_or_default();
            let k = Confirm {
                glyph: IconName::LockOpen,
                fg: c.warning,
                bg: c.warning_soft,
                title: t(cx, "hub-public-rcon-title"),
                text: ta(cx, "hub-public-rcon-text", crate::args![("address", address)]),
                extra: Some(info_box(
                    vec![
                        (IconName::Eye, t(cx, "hub-public-rcon-1"), c.warning),
                        (IconName::ShieldCheck, t(cx, "hub-public-rcon-2"), c.accent),
                    ],
                    &c,
                )),
                buttons: vec![primary(
                    t(cx, "hub-public-rcon-accept"),
                    IconName::Unplug,
                    cx,
                    Box::new(move |this, w, cx| {
                        close(this, cx);
                        if let Some(conn) = HubModel::get(cx).read(cx).connection(id).cloned() {
                            HubModel::get(cx).update(cx, |h, cx| h.accept_public_rcon(&conn, cx));
                        }
                        super::rcon::connect_now(this, id, w, cx);
                    }),
                )],
            };
            confirm_frame("hub-confirm-public-rcon", k, cx)
        }
        Dialog::StopRcon => {
            let k = Confirm {
                glyph: IconName::Power,
                fg: c.danger,
                bg: c.danger_soft,
                title: t(cx, "hub-stop-rcon-title"),
                text: t(cx, "hub-stop-rcon-text"),
                extra: None,
                buttons: vec![danger(
                    t(cx, "hub-stop-server"),
                    IconName::Power,
                    cx,
                    Box::new(|this, w, cx| {
                        close(this, cx);
                        super::rcon::send_stop(this, w, cx);
                    }),
                )],
            };
            confirm_frame("hub-confirm-stop-rcon", k, cx)
        }
        Dialog::Power(signal) => {
            let (name, players) = super::panel::server_summary(app, cx);
            let mut rows = Vec::new();
            if let Some((online, _)) = players {
                rows.push((IconName::Users, ta(cx, "hub-kill-players", crate::args![("count", online)]), c.muted));
            }
            let (title_id, text_id, glyph) = match signal {
                PowerSignal::Kill => ("hub-kill-title", "hub-kill-text", IconName::Zap),
                PowerSignal::Restart => ("hub-restart-title", "hub-restart-text", IconName::RotateCcw),
                _ => ("hub-stop-title", "hub-stop-text", IconName::Square),
            };
            if signal == PowerSignal::Kill {
                rows.push((IconName::Lightbulb, t(cx, "hub-kill-tip"), c.accent));
            }
            let mut buttons = Vec::new();
            if signal == PowerSignal::Kill {
                buttons.push(
                    btn(
                        "hub-confirm-stop-normal",
                        ButtonKind::Secondary,
                        Some(IconName::Square),
                        t(cx, "hub-stop-normally"),
                        cx,
                        |this, _, cx| {
                            close(this, cx);
                            super::panel::power(this, PowerSignal::Stop, cx);
                        },
                    )
                    .into_any_element(),
                );
            }
            let label = t(
                cx,
                match signal {
                    PowerSignal::Kill => "hub-kill-confirm",
                    PowerSignal::Restart => "hub-power-restart",
                    _ => "hub-power-stop",
                },
            );
            buttons.push(danger(
                label,
                glyph,
                cx,
                Box::new(move |this, _, cx| {
                    close(this, cx);
                    super::panel::power(this, signal, cx);
                }),
            ));
            let k = Confirm {
                glyph,
                fg: c.danger,
                bg: c.danger_soft,
                title: ta(cx, title_id, crate::args![("name", name.clone())]),
                text: t(cx, text_id),
                extra: (!rows.is_empty()).then(|| info_box(rows, &c)),
                buttons,
            };
            confirm_frame("hub-confirm-power", k, cx)
        }
        Dialog::DeleteFiles(names) => {
            let listing = super::files::describe(app, &names, cx);
            let count = names.len();
            let list = div()
                .flex()
                .flex_col()
                .rounded(px(8.))
                .border_1()
                .border_color(c.border)
                .bg(c.bg)
                .max_h(px(180.))
                .overflow_hidden()
                .children(listing.into_iter().enumerate().map(|(i, (path, size, dir))| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(36.))
                        .px(px(12.))
                        .when(i > 0, |d| d.border_t_1().border_color(c.border))
                        .text_size(px(12.))
                        .child(icon(if dir { IconName::Folder } else { IconName::FileCode }, 14., c.muted))
                        .child(div().flex_1().truncate().child(path))
                        .child(div().text_color(c.muted).child(size))
                }));
            let latest = super::panel::current(app, cx).and_then(|p| {
                p.read(cx).data.backups.ready().and_then(|b| {
                    b.iter().filter(|b| b.is_successful && b.completed_at.is_some()).map(|b| b.created_at.clone()).max()
                })
            });
            let extra = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(list)
                .when_some(latest, |d, at| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child(icon(IconName::Archive, 13., c.muted))
                            .child(ta(
                                cx,
                                "hub-latest-backup",
                                crate::args![("when", super::when(&at, false, cx).to_string())],
                            )),
                    )
                })
                .child(option_row(t(cx, "hub-delete-backup-first"), st, cx))
                .into_any_element();
            let names2 = names.clone();
            let k = Confirm {
                glyph: IconName::Trash,
                fg: c.danger,
                bg: c.danger_soft,
                title: ta(cx, "hub-delete-files-title", crate::args![("count", count as i64)]),
                text: t(cx, "hub-delete-files-text"),
                extra: Some(extra),
                buttons: vec![danger(
                    ta(cx, "hub-delete-files-confirm", crate::args![("count", count as i64)]),
                    IconName::Trash,
                    cx,
                    Box::new(move |this, w, cx| {
                        let backup_first = super::hub_ui(this, cx).is_some_and(|s| s.read(cx).option);
                        close(this, cx);
                        super::files::delete(this, names2.clone(), backup_first, w, cx);
                    }),
                )],
            };
            confirm_frame("hub-confirm-delete-files", k, cx)
        }
        Dialog::Prompt(kind) => prompt(app, st, kind, window, cx),
        Dialog::RestoreBackup { uuid, name, .. } => {
            let extra = option_row(t(cx, "hub-restore-truncate"), st, cx);
            let k = Confirm {
                glyph: IconName::ArchiveRestore,
                fg: c.warning,
                bg: c.warning_soft,
                title: ta(cx, "hub-restore-title", crate::args![("name", name)]),
                text: t(cx, "hub-restore-text"),
                extra: Some(extra),
                buttons: vec![danger(
                    t(cx, "hub-backup-restore"),
                    IconName::ArchiveRestore,
                    cx,
                    Box::new(move |this, _, cx| {
                        let truncate = super::hub_ui(this, cx).is_some_and(|s| s.read(cx).option);
                        close(this, cx);
                        super::tabs::restore_backup(this, uuid.clone(), truncate, cx);
                    }),
                )],
            };
            confirm_frame("hub-confirm-restore", k, cx)
        }
        Dialog::DeleteBackup { uuid, name } => {
            let k = Confirm {
                glyph: IconName::Trash,
                fg: c.danger,
                bg: c.danger_soft,
                title: ta(cx, "hub-delete-backup-title", crate::args![("name", name)]),
                text: t(cx, "hub-delete-backup-text"),
                extra: None,
                buttons: vec![danger(
                    t(cx, "action-delete"),
                    IconName::Trash,
                    cx,
                    Box::new(move |this, _, cx| {
                        close(this, cx);
                        super::tabs::delete_backup(this, uuid.clone(), cx);
                    }),
                )],
            };
            confirm_frame("hub-confirm-delete-backup", k, cx)
        }
        Dialog::Unsaved(pending) => {
            let k = Confirm {
                glyph: IconName::FilePen,
                fg: c.warning,
                bg: c.warning_soft,
                title: t(cx, "hub-unsaved-title"),
                text: t(cx, "hub-unsaved-text"),
                extra: None,
                buttons: vec![danger(
                    t(cx, "hub-unsaved-discard"),
                    IconName::Undo2,
                    cx,
                    Box::new(move |this, w, cx| {
                        close(this, cx);
                        super::files::discard_and(this, pending.clone(), w, cx);
                    }),
                )],
            };
            confirm_frame("hub-confirm-unsaved", k, cx)
        }
        Dialog::RemoveCredentials => {
            let k = Confirm {
                glyph: IconName::Trash,
                fg: c.danger,
                bg: c.danger_soft,
                title: t(cx, "hub-remove-credentials-title"),
                text: t(cx, "hub-remove-credentials-text"),
                extra: None,
                buttons: vec![danger(
                    t(cx, "hub-remove-credentials-confirm"),
                    IconName::Trash,
                    cx,
                    Box::new(|this, _, cx| {
                        close(this, cx);
                        HubModel::get(cx).update(cx, |h, cx| h.remove_all_credentials(cx));
                    }),
                )],
            };
            confirm_frame("hub-confirm-credentials", k, cx)
        }
    }
}

fn prompt(
    _app: &mut HermesApp,
    st: &Entity<HubUi>,
    kind: PromptKind,
    _window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let (glyph, title, label) = match &kind {
        PromptKind::Rename(_) => (IconName::Pencil, t(cx, "hub-prompt-rename"), t(cx, "hub-prompt-rename-label")),
        PromptKind::Move(_) => (IconName::FolderInput, t(cx, "hub-prompt-move"), t(cx, "hub-prompt-move-label")),
        PromptKind::NewFolder => (IconName::FolderPlus, t(cx, "hub-new-folder"), t(cx, "hub-prompt-name")),
        PromptKind::NewFile => (IconName::FilePlus, t(cx, "hub-new-file"), t(cx, "hub-prompt-name")),
        PromptKind::CreateBackup => (IconName::Archive, t(cx, "hub-backup-create"), t(cx, "hub-prompt-backup-name")),
    };
    let input = st.read(cx).prompt.clone();
    let kind2 = kind.clone();
    let content = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(22.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(icon(glyph, 18., c.accent))
                .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(title)),
        )
        .child(field_label(label, &c))
        .child(Input::new(&input))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(10.))
                .child(btn("hub-prompt-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), cx, |this, _, cx| {
                    close(this, cx)
                }))
                .child(btn(
                    "hub-prompt-ok",
                    ButtonKind::Primary,
                    Some(IconName::Check),
                    t(cx, "hub-prompt-ok"),
                    cx,
                    move |this, w, cx| submit_prompt(this, kind2.clone(), w, cx),
                )),
        )
        .on_key_down(cx.listener(move |this, ev: &gpui_kit::KeyDownEvent, w, cx| {
            if ev.keystroke.key == "enter" {
                cx.stop_propagation();
                submit_prompt(this, kind.clone(), w, cx);
            }
        }));
    modal("hub-prompt", 440., content, cx, |this, _, cx| close(this, cx))
}

fn submit_prompt(app: &mut HermesApp, kind: PromptKind, window: &mut Window, cx: &mut Context<HermesApp>) {
    let Some(st) = super::hub_ui(app, cx) else { return };
    let value = st.read(cx).prompt.read(cx).value().trim().to_owned();
    if value.is_empty() {
        return;
    }
    close(app, cx);
    match kind {
        PromptKind::Rename(from) => super::files::rename(app, from, value, cx),
        PromptKind::Move(names) => super::files::move_to(app, names, value, cx),
        PromptKind::NewFolder => super::files::create_folder(app, value, cx),
        PromptKind::NewFile => super::files::create_file(app, value, window, cx),
        PromptKind::CreateBackup => super::tabs::create_backup(app, value, cx),
    }
}

/// Opens a text prompt prefilled with `value`.
pub fn open_prompt(
    app: &mut HermesApp,
    kind: PromptKind,
    value: &str,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) {
    let st = super::ui(app, window, cx);
    let input = st.read(cx).prompt.clone();
    let value = value.to_owned();
    input.update(cx, |i, cx| {
        i.set_value(value, window, cx);
        i.focus(window, cx);
    });
    st.update(cx, |s, cx| {
        s.dialog = Some(Dialog::Prompt(kind));
        cx.notify();
    });
}

/// Opens a confirmation (or runs `direct` when confirmations are off in the preferences and the
/// dialog is one of the destructive ones the preference covers).
pub fn ask(app: &mut HermesApp, d: Dialog, window: &mut Window, cx: &mut Context<HermesApp>) {
    let st = super::ui(app, window, cx);
    st.update(cx, |s, cx| {
        s.option = false;
        s.dialog = Some(d);
        cx.notify();
    });
}

/// Whether destructive actions need a confirmation (preference, on by default).
pub fn confirm_enabled(cx: &App) -> bool {
    HubModel::existing(cx).is_none_or(|h| h.read(cx).prefs.confirm_destructive)
}

/// `Pending` helper for the guard.
pub fn pending_tab(tab: super::PanelTab) -> Pending {
    Pending::Tab(tab)
}
