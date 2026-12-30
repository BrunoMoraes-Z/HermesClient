//! Share world (prototype frames 65–68): host a world opened to LAN or join a friend's, through
//! the peer-to-peer tunnel of [`crate::services::share_world`]. Two tabs (host / join), each with
//! a "How it works" panel; the tunnel state comes from the model's snapshots.

use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use hermes_core::{Message, Permission};
use hermes_tunnel::{GuestFailure, GuestPhase, GuestSnapshot, HostSnapshot, PathKind, PeerId, RelayState};

use crate::app::{HermesApp, Route};
use crate::i18n::{I18n, t, ta};
use crate::services::AppModels;
use crate::services::share_world::{self as share, LanWorld, LocalAccess, ShareWorld};
use crate::theme::{Palette, colors};
use crate::ui::kit::{Tone, activatable, banner, card, dropdown_menu, dropdown_trigger, mono, tab_strip};
use crate::ui::widgets::{ButtonKind, button, icon, spinner, toggle_switch};

gpui_kit::actions!(hermes, [OpenShareWorld]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Host,
    Join,
}

/// Screen-local state (inputs, open menus, confirmations).
pub struct ShareUi {
    tab: Tab,
    port: Entity<InputState>,
    code: Entity<InputState>,
    nick: Entity<InputState>,
    local_port: Entity<InputState>,
    /// Form error of the join tab (bad code, nickname or port).
    join_error: Option<Message>,
    port_error: Option<Message>,
    confirm_block: Option<(PeerId, String)>,
    /// Instance waiting for "Relaunch without sandbox" confirmation: `(id, name)`.
    confirm_unsandbox: Option<(String, String)>,
    show_blocked: bool,
    instance_menu: bool,
    guest_instance: Option<String>,
    seeded: bool,
    locale: Option<hermes_core::Locale>,
    _subs: Vec<Subscription>,
}

impl ShareUi {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let port = cx.new(|cx| InputState::new(window, cx));
        let code = cx.new(|cx| InputState::new(window, cx));
        let nick = cx.new(|cx| InputState::new(window, cx));
        let local_port = cx.new(|cx| InputState::new(window, cx));
        let clear_join = |this: &mut Self, _: Entity<InputState>, ev: &InputEvent, cx: &mut Context<Self>| {
            if matches!(ev, InputEvent::Change) && this.join_error.is_some() {
                this.join_error = None;
                cx.notify();
            }
        };
        let subs = vec![
            cx.subscribe(&code, clear_join),
            cx.subscribe(&nick, clear_join),
            cx.subscribe(&local_port, clear_join),
            cx.subscribe(&port, |this: &mut Self, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) && this.port_error.is_some() {
                    this.port_error = None;
                    cx.notify();
                }
            }),
        ];
        Self {
            tab: Tab::Host,
            port,
            code,
            nick,
            local_port,
            join_error: None,
            port_error: None,
            confirm_block: None,
            confirm_unsandbox: None,
            show_blocked: false,
            instance_menu: false,
            guest_instance: None,
            seeded: false,
            locale: None,
            _subs: subs,
        }
    }
}

fn ui(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> Entity<ShareUi> {
    let st = app.screen::<ShareUi>(cx, |cx| cx.new(|cx| ShareUi::new(window, cx)));
    let locale = cx.global::<I18n>().locale();
    if st.read(cx).locale != Some(locale) {
        let (p, c, n, l) = (
            t(cx, "share-port-placeholder"),
            t(cx, "share-code-placeholder"),
            t(cx, "share-nickname-placeholder"),
            t(cx, "share-local-port-placeholder"),
        );
        st.update(cx, |s, cx| {
            s.locale = Some(locale);
            s.port.update(cx, |i, cx| i.set_placeholder(p, window, cx));
            s.code.update(cx, |i, cx| i.set_placeholder(c, window, cx));
            s.nick.update(cx, |i, cx| i.set_placeholder(n, window, cx));
            s.local_port.update(cx, |i, cx| i.set_placeholder(l, window, cx));
        });
    }
    if !st.read(cx).seeded {
        // Nickname: the last one used, else the active account's name.
        let model = ShareWorld::get(cx);
        let prefs = model.read(cx).prefs().clone();
        let account = AppModels::get(cx).accounts.read(cx).default_account().map(|a| a.profile.name.clone());
        let nick = prefs.nickname.or(account).unwrap_or_default();
        let detected = share::lan_worlds(cx).into_iter().find(|w| !w.isolated).map(|w| w.port);
        st.update(cx, |s, cx| {
            s.seeded = true;
            s.guest_instance = prefs.guest_instance;
            s.nick.update(cx, |i, cx| i.set_value(nick, window, cx));
            if let Some(p) = detected {
                s.port.update(cx, |i, cx| i.set_value(p.to_string(), window, cx));
            }
        });
    }
    st
}

/// Ctrl+Shift+W (and the palette): opens the screen when the feature is on.
pub fn open_share_world(app: &mut HermesApp, _: &OpenShareWorld, _: &mut Window, cx: &mut Context<HermesApp>) {
    if share::enabled(cx) {
        app.navigate(Route::ShareWorld, cx);
    }
}

pub fn render(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    if !share::enabled(cx) {
        return crate::ui::widgets::placeholder_page("share-title", cx);
    }
    let c = colors(cx);
    let st = ui(app, window, cx);
    let model = ShareWorld::get(cx);
    let tab = st.read(cx).tab;
    let (host, guest) = {
        let m = model.read(cx);
        (m.host_snapshot().cloned(), m.guest_snapshot().cloned())
    };

    let status = match tab {
        Tab::Host => host
            .as_ref()
            .map(|h| (ta(cx, "share-status-hosting", crate::args![("time", elapsed(h.started_at, cx))]), c.success)),
        Tab::Join => guest.as_ref().map(|g| guest_status(g, &c, cx)),
    };
    let head_action = match tab {
        Tab::Host if host.is_some() => Some(
            activatable(
                button("share-stop", ButtonKind::Secondary, Some(IconName::Square), t(cx, "share-stop"), false, cx)
                    .text_color(c.danger),
                cx,
                |_, _, cx| ShareWorld::get(cx).update(cx, |m, cx| m.stop_hosting(cx)),
            )
            .into_any_element(),
        ),
        Tab::Join if guest.as_ref().is_some_and(|g| !g.phase.is_finished()) => Some(
            activatable(
                button(
                    "share-disconnect",
                    ButtonKind::Secondary,
                    Some(IconName::Unplug),
                    t(cx, "share-disconnect"),
                    false,
                    cx,
                )
                .text_color(c.danger),
                cx,
                |_, _, cx| ShareWorld::get(cx).update(cx, |m, cx| m.disconnect(cx)),
            )
            .into_any_element(),
        ),
        _ => None,
    };
    let header = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().text_size(px(22.)).font_weight(FontWeight::BOLD).child(t(cx, "share-title")))
                        .when_some(status, |d, (label, color)| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(px(12.))
                                    .text_color(color)
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(div().size(px(8.)).rounded(px(4.)).bg(color))
                                    .child(label),
                            )
                        }),
                )
                .child(div().text_color(c.muted).child(t(cx, "share-subtitle"))),
        )
        .when_some(head_action, |d, a| d.child(a));

    let hosting = host.is_some();
    let joined = guest.as_ref().is_some_and(|g| !g.phase.is_finished());
    let tabs = tab_strip(
        "share-tabs",
        vec![
            (tab_label(t(cx, "share-tab-host"), hosting), tab == Tab::Host),
            (tab_label(t(cx, "share-tab-join"), joined), tab == Tab::Join),
        ],
        cx,
        {
            let st = st.clone();
            move |_, i, _, cx| {
                st.update(cx, |s, cx| {
                    s.tab = if i == 0 { Tab::Host } else { Tab::Join };
                    s.instance_menu = false;
                    cx.notify();
                })
            }
        },
    );

    let (main, help) = match tab {
        Tab::Host => (
            match &host {
                Some(h) => host_active(&st, h, cx),
                None => host_idle(&st, cx),
            },
            help_card("share-help-host", &HOST_STEPS, cx),
        ),
        Tab::Join => (
            match guest.as_ref().filter(|g| !g.phase.is_finished()) {
                Some(g) => guest_active(&st, g, cx),
                None => guest_form(&st, guest.as_ref(), cx),
            },
            help_card("share-help-join", &JOIN_STEPS, cx),
        ),
    };

    let dialog = confirm_dialog(&st, cx);
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .px(px(28.))
                        .pt(px(22.))
                        .pb(px(24.))
                        .child(header)
                        .child(div().border_b_1().border_color(c.border).child(tabs))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(16.))
                                .child(div().flex().flex_col().flex_1().min_w_0().gap(px(14.)).child(main))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .flex_none()
                                        .w(px(320.))
                                        .gap(px(14.))
                                        .child(help)
                                        .child(security_card(cx)),
                                ),
                        ),
                )
                .overflow_y_scrollbar(),
        )
        .when_some(dialog, |d, dlg| d.child(dlg))
        .into_any_element()
}

fn tab_label(label: SharedString, live: bool) -> SharedString {
    if live { format!("{label} •").into() } else { label }
}

// ---------------------------------------------------------------------------
// Host

fn host_idle(st: &Entity<ShareUi>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let model = ShareWorld::get(cx);
    let (starting, error, manual, keep, blocked) = {
        let m = model.read(cx);
        (m.host_starting(), m.host_error.clone(), m.prefs().manual_approval, m.prefs().keep_code, m.blocked().len())
    };
    let worlds = share::lan_worlds(cx);
    let pending_unsandbox = AppModels::get(cx).sessions.read(cx).unsandboxed_once.clone();
    let port_error = st.read(cx).port_error.clone();
    let port_input = st.read(cx).port.clone();

    let mut detected = div().flex().flex_col().gap(px(8.));
    if worlds.is_empty() {
        detected = detected.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(c.surface2)
                .border_1()
                .border_color(c.border)
                .child(icon(IconName::Radar, 16., c.muted))
                .child(
                    div().flex_1().min_w_0().text_size(px(12.)).text_color(c.muted).child(t(cx, "share-no-lan-world")),
                ),
        );
    }
    for (i, w) in worlds.iter().enumerate() {
        detected = detected.child(lan_world_row(st, i, w, pending_unsandbox.contains(&w.instance_id), cx));
    }

    let start = if starting {
        button("share-start", ButtonKind::Primary, None, t(cx, "share-starting"), false, cx)
            .opacity(0.7)
            .child(spinner(14., c.accent_fg))
            .into_any_element()
    } else {
        let st2 = st.clone();
        activatable(
            button("share-start", ButtonKind::Primary, Some(IconName::Play), t(cx, "share-start"), false, cx),
            cx,
            move |_, _, cx| {
                let raw = st2.read(cx).port.read(cx).value().trim().to_string();
                match raw.parse::<u16>() {
                    Ok(p) if p > 0 => ShareWorld::get(cx).update(cx, |m, cx| m.start_hosting(p, cx)),
                    _ => st2.update(cx, |s, cx| {
                        s.port_error = Some(Message::new("tunnel-port-invalid"));
                        cx.notify();
                    }),
                }
            },
        )
        .into_any_element()
    };

    let form = card(&c)
        .p(px(18.))
        .gap(px(16.))
        .child(card_title(IconName::HousePlus, t(cx, "share-tab-host"), &c))
        .child(div().text_color(c.muted).child(t(cx, "share-host-intro")))
        .child(detected)
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .w(px(220.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "share-port-label")))
                        .child(Input::new(&port_input).disabled(starting)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pb(px(8.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(t(cx, "share-port-hint")),
                ),
        )
        .when_some(port_error, |d, e| d.child(banner(Tone::Danger, message(&e, cx), None, &c)))
        .when_some(error, |d, e| d.child(banner(Tone::Danger, message(&e, cx), None, &c)))
        .child(option_row(
            "share-manual",
            t(cx, "share-manual-approval"),
            t(cx, "share-manual-approval-desc"),
            manual,
            cx,
            |m, on, cx| m.set_manual_approval(on, cx),
        ))
        .child(option_row(
            "share-keep",
            t(cx, "share-keep-code"),
            t(cx, "share-keep-code-desc"),
            keep,
            cx,
            |m, on, cx| m.set_keep_code(on, cx),
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().flex_1())
                .child(blocked_toggle(st, blocked, cx))
                .child(start),
        );
    let mut col = div().flex().flex_col().gap(px(14.)).child(form);
    if st.read(cx).show_blocked {
        col = col.child(blocked_list(cx));
    }
    col.into_any_element()
}

/// A running game with a world opened to LAN: use its port, or (sandboxed) relaunch it without
/// the sandbox.
fn lan_world_row(
    st: &Entity<ShareUi>,
    i: usize,
    w: &LanWorld,
    queued: bool,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    if !w.isolated {
        let port = w.port;
        let st = st.clone();
        return div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(14.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(c.success_soft)
            .border_1()
            .border_color(c.success.opacity(0.5))
            .child(icon(IconName::Radar, 18., c.success))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div().font_weight(FontWeight::SEMIBOLD).text_color(c.success).child(t(cx, "share-lan-found")),
                    )
                    .child(div().text_size(px(12.)).child(ta(
                        cx,
                        "share-lan-found-desc",
                        crate::args![("instance", w.instance_name.clone()), ("port", port.to_string())],
                    ))),
            )
            .child(activatable(
                button(
                    ("share-use-port", i),
                    ButtonKind::Secondary,
                    Some(IconName::Check),
                    t(cx, "share-use-port"),
                    true,
                    cx,
                ),
                cx,
                move |_, window, cx| {
                    st.update(cx, |s, cx| {
                        s.port.update(cx, |p, cx| p.set_value(port.to_string(), window, cx));
                        s.port_error = None;
                        cx.notify();
                    })
                },
            ))
            .into_any_element();
    }
    let text = if queued {
        ta(cx, "share-unsandbox-queued", crate::args![("instance", w.instance_name.clone())])
    } else {
        ta(cx, "share-isolated-desc", crate::args![("instance", w.instance_name.clone())])
    };
    let action = (!queued).then(|| {
        let (id, name) = (w.instance_id.clone(), w.instance_name.clone());
        let st = st.clone();
        activatable(
            button(
                ("share-unsandbox", i),
                ButtonKind::Secondary,
                Some(IconName::ShieldAlert),
                t(cx, "share-unsandbox"),
                true,
                cx,
            ),
            cx,
            move |_, _, cx| {
                st.update(cx, |s, cx| {
                    s.confirm_unsandbox = Some((id.clone(), name.clone()));
                    cx.notify();
                })
            },
        )
        .into_any_element()
    });
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(10.))
        .bg(c.warning_soft)
        .border_1()
        .border_color(c.warning.opacity(0.5))
        .child(icon(IconName::ShieldAlert, 18., c.warning))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c.warning).child(t(cx, "share-isolated")))
                .child(div().text_size(px(12.)).child(text)),
        )
        .when_some(action, |d, a| d.child(a))
        .into_any_element()
}

fn host_active(st: &Entity<ShareUi>, h: &HostSnapshot, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let model = ShareWorld::get(cx);
    let (manual, keep, blocked) = {
        let m = model.read(cx);
        (m.prefs().manual_approval, m.prefs().keep_code, m.blocked().len())
    };
    let worlds = share::lan_worlds(cx);
    let world = worlds.iter().find(|w| w.port == h.lan_port);
    let ticket = h.ticket.to_string();
    let mut col = div().flex().flex_col().gap(px(14.));

    if !h.world_reachable {
        let other = worlds.iter().find(|w| !w.isolated && w.port != h.lan_port).map(|w| w.port);
        let action = other.map(|p| {
            activatable(
                button(
                    "share-use-detected",
                    ButtonKind::Secondary,
                    Some(IconName::Radar),
                    ta(cx, "share-use-detected", crate::args![("port", p.to_string())]),
                    true,
                    cx,
                ),
                cx,
                move |_, _, cx| ShareWorld::get(cx).update(cx, |m, cx| m.set_lan_port(p, cx)),
            )
            .into_any_element()
        });
        col = col.child(banner(
            Tone::Danger,
            ta(cx, "share-world-unreachable", crate::args![("port", h.lan_port.to_string())]),
            action,
            &c,
        ));
    }
    if h.relay == RelayState::Unavailable {
        col = col.child(banner(Tone::Warning, t(cx, "share-relay-unavailable"), None, &c));
    }

    let copy_ticket = ticket.clone();
    let code_card = card(&c)
        .p(px(16.))
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(IconName::Ticket, 15., c.accent))
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(t(cx, "share-code")))
                .when(keep, |d| {
                    d.child(crate::ui::widgets::tag(t(cx, "share-code-kept"), Some(IconName::Pin), c.muted, c.surface2))
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(38.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .rounded(px(8.))
                        .bg(c.bg)
                        .border_1()
                        .border_color(c.border)
                        .overflow_hidden()
                        .child(mono(ticket, cx).truncate()),
                )
                .child(activatable(
                    button(
                        "share-copy-code",
                        ButtonKind::Primary,
                        Some(IconName::Copy),
                        t(cx, "share-copy"),
                        false,
                        cx,
                    ),
                    cx,
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_ticket.clone()));
                        toast(cx, Message::new("share-code-copied"));
                    },
                ))
                .child(activatable(
                    button(
                        "share-new-code",
                        ButtonKind::Secondary,
                        Some(IconName::RefreshCw),
                        t(cx, "share-new-code"),
                        false,
                        cx,
                    ),
                    cx,
                    |_, _, cx| ShareWorld::get(cx).update(cx, |m, cx| m.regenerate_code(cx)),
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .text_size(px(12.))
                .text_color(c.muted)
                .when_some(world, |d, w| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(icon(IconName::Globe, 13., c.subtle))
                            .child(w.instance_name.clone()),
                    )
                })
                .child(div().flex().items_center().gap(px(6.)).child(icon(IconName::Plug, 13., c.subtle)).child(ta(
                    cx,
                    "share-lan-port",
                    crate::args![("port", h.lan_port.to_string())],
                )))
                .child(div().text_color(c.subtle).child(t(cx, "share-new-code-note"))),
        );
    col = col.child(code_card);

    if !h.pending.is_empty() {
        let mut pending = card(&c).border_color(c.warning).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(16.))
                .py(px(12.))
                .bg(c.warning_soft)
                .rounded_t(px(12.))
                .child(icon(IconName::UserRoundPlus, 15., c.warning))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c.warning).child(t(cx, "share-pending")))
                .child(div().text_size(px(12.)).text_color(c.warning).child(h.pending.len().to_string())),
        );
        for (i, p) in h.pending.iter().enumerate() {
            let (a, d) = (p.id, p.id);
            pending = pending.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(16.))
                    .py(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(p.nickname.clone()))
                            .child(div().text_size(px(12.)).text_color(c.muted).child(ta(
                                cx,
                                "share-pending-detail",
                                crate::args![
                                    ("id", p.id.short()),
                                    ("path", path_label(p.path, cx).to_string()),
                                    ("time", elapsed(p.requested_at, cx))
                                ],
                            ))),
                    )
                    .child(activatable(
                        button(
                            ("share-decline", i),
                            ButtonKind::Secondary,
                            Some(IconName::X),
                            t(cx, "share-decline"),
                            true,
                            cx,
                        ),
                        cx,
                        move |_, _, cx| ShareWorld::get(cx).update(cx, |m, _| m.decline(&d)),
                    ))
                    .child(activatable(
                        button(
                            ("share-approve", i),
                            ButtonKind::Primary,
                            Some(IconName::Check),
                            t(cx, "share-approve"),
                            true,
                            cx,
                        ),
                        cx,
                        move |_, _, cx| ShareWorld::get(cx).update(cx, |m, _| m.approve(&a)),
                    )),
            );
        }
        col = col.child(pending);
    }

    col = col.child(peers_card(st, h, cx));
    col = col.child(
        card(&c)
            .p(px(16.))
            .gap(px(12.))
            .child(option_row(
                "share-manual",
                t(cx, "share-manual-approval"),
                t(cx, "share-manual-approval-desc"),
                manual,
                cx,
                |m, on, cx| m.set_manual_approval(on, cx),
            ))
            .child(option_row(
                "share-keep",
                t(cx, "share-keep-code"),
                t(cx, "share-keep-code-desc"),
                keep,
                cx,
                |m, on, cx| m.set_keep_code(on, cx),
            ))
            .child(div().flex().child(div().flex_1()).child(blocked_toggle(st, blocked, cx))),
    );
    if st.read(cx).show_blocked {
        col = col.child(blocked_list(cx));
    }
    col.into_any_element()
}

const COL_ID: f32 = 130.;
const COL_PATH: f32 = 110.;
const COL_RTT: f32 = 76.;
const COL_TIME: f32 = 90.;
const COL_ACTIONS: f32 = 200.;

fn peers_card(st: &Entity<ShareUi>, h: &HostSnapshot, cx: &mut Context<HermesApp>) -> Div {
    let c = colors(cx);
    let head_cell = |label: SharedString, w: Option<f32>| {
        let d = div().text_size(px(11.)).text_color(c.subtle).font_weight(FontWeight::SEMIBOLD).child(label);
        match w {
            Some(w) => d.w(px(w)).flex_none(),
            None => d.flex_1().min_w_0(),
        }
    };
    let mut body = card(&c).child(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(c.border)
            .child(icon(IconName::Users, 15., c.accent))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "share-connected")))
            .child(div().text_size(px(12.)).text_color(c.muted).child(h.peers.len().to_string()))
            .child(div().flex_1())
            .child(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "share-live"))),
    );
    if h.peers.is_empty() {
        return body.child(
            div().px(px(16.)).py(px(18.)).text_size(px(12.)).text_color(c.muted).child(t(cx, "share-no-peers")),
        );
    }
    body = body.child(
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(34.))
            .px(px(16.))
            .border_b_1()
            .border_color(c.border)
            .child(head_cell(t(cx, "share-col-nickname"), None))
            .child(head_cell(t(cx, "share-col-id"), Some(COL_ID)))
            .child(head_cell(t(cx, "share-col-path"), Some(COL_PATH)))
            .child(head_cell(t(cx, "share-col-latency"), Some(COL_RTT)))
            .child(head_cell(t(cx, "share-col-time"), Some(COL_TIME)))
            .child(div().w(px(COL_ACTIONS)).flex_none()),
    );
    let last = h.peers.len() - 1;
    for (i, p) in h.peers.iter().enumerate() {
        let (kick, block_id, nick, full_id) = (p.id, p.id, p.nickname.clone(), p.id.to_string());
        let st = st.clone();
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .h(px(52.))
                .px(px(16.))
                .when(i < last, |d| d.border_b_1().border_color(c.border))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(p.nickname.clone()))
                .child(
                    activatable(
                        div()
                            .id(("share-peer-id", i))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .w(px(COL_ID))
                            .flex_none()
                            .cursor_pointer()
                            .child(mono(p.id.short(), cx).text_color(c.muted))
                            .child(icon(IconName::Copy, 12., c.subtle)),
                        cx,
                        move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(full_id.clone())),
                    )
                    .tooltip({
                        let tip: SharedString = t(cx, "share-copy-id");
                        move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    }),
                )
                .child(div().w(px(COL_PATH)).flex_none().child(path_chip(p.path, &c, cx)))
                .child(
                    div()
                        .w(px(COL_RTT))
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(if p.path == PathKind::Relay { c.warning } else { c.text })
                        .child(rtt_label(p.rtt)),
                )
                .child(
                    div()
                        .w(px(COL_TIME))
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(elapsed(p.connected_at, cx)),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.))
                        .w(px(COL_ACTIONS))
                        .flex_none()
                        .child(activatable(
                            button(
                                ("share-kick", i),
                                ButtonKind::Secondary,
                                Some(IconName::LogOut),
                                t(cx, "share-kick"),
                                true,
                                cx,
                            ),
                            cx,
                            move |_, _, cx| ShareWorld::get(cx).update(cx, |m, _| m.kick(&kick)),
                        ))
                        .child(activatable(
                            button(
                                ("share-block", i),
                                ButtonKind::Secondary,
                                Some(IconName::Ban),
                                t(cx, "share-block"),
                                true,
                                cx,
                            ),
                            cx,
                            move |_, _, cx| {
                                st.update(cx, |s, cx| {
                                    s.confirm_block = Some((block_id, nick.clone()));
                                    cx.notify();
                                })
                            },
                        )),
                ),
        );
    }
    body
}

fn blocked_toggle(st: &Entity<ShareUi>, count: usize, cx: &mut Context<HermesApp>) -> AnyElement {
    let st = st.clone();
    activatable(
        button(
            "share-blocked-toggle",
            ButtonKind::Ghost,
            Some(IconName::Ban),
            ta(cx, "share-blocked-count", crate::args![("count", count as i64)]),
            false,
            cx,
        ),
        cx,
        move |_, _, cx| {
            st.update(cx, |s, cx| {
                s.show_blocked = !s.show_blocked;
                cx.notify();
            })
        },
    )
    .into_any_element()
}

fn blocked_list(cx: &mut Context<HermesApp>) -> Div {
    let c = colors(cx);
    let blocked = ShareWorld::get(cx).read(cx).blocked();
    let mut list = card(&c).child(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(c.border)
            .child(icon(IconName::Ban, 15., c.danger))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "share-blocked")))
            .child(div().text_size(px(12.)).text_color(c.muted).child(blocked.len().to_string())),
    );
    if blocked.is_empty() {
        return list.child(
            div().px(px(16.)).py(px(14.)).text_size(px(12.)).text_color(c.muted).child(t(cx, "share-blocked-empty")),
        );
    }
    for (i, b) in blocked.iter().enumerate() {
        let id = b.id;
        let name: SharedString =
            b.nickname.clone().map(SharedString::from).unwrap_or_else(|| t(cx, "share-no-nickname"));
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(16.))
                .py(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(mono(b.id.short(), cx).text_color(c.muted)),
                )
                .child(activatable(
                    button(
                        ("share-unblock", i),
                        ButtonKind::Secondary,
                        Some(IconName::Undo2),
                        t(cx, "share-unblock"),
                        true,
                        cx,
                    ),
                    cx,
                    move |_, _, cx| ShareWorld::get(cx).update(cx, |m, cx| m.unblock(id, cx)),
                )),
        );
    }
    list
}

// ---------------------------------------------------------------------------
// Guest

fn guest_form(st: &Entity<ShareUi>, last: Option<&GuestSnapshot>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let model = ShareWorld::get(cx);
    let (starting, error, has_last) = {
        let m = model.read(cx);
        (m.guest_starting(), m.guest_error.clone(), m.last_code().is_some())
    };
    let (code, nick, local_port, join_error) = {
        let s = st.read(cx);
        (s.code.clone(), s.nick.clone(), s.local_port.clone(), s.join_error.clone())
    };
    let failure = last.and_then(|g| match g.phase {
        GuestPhase::Failed(f) => Some(f),
        _ => None,
    });

    let connect = if starting {
        button("share-connect", ButtonKind::Primary, None, t(cx, "share-connecting"), false, cx)
            .opacity(0.7)
            .child(spinner(14., c.accent_fg))
            .into_any_element()
    } else {
        let st2 = st.clone();
        activatable(
            button("share-connect", ButtonKind::Primary, Some(IconName::PlugZap), t(cx, "share-connect"), false, cx),
            cx,
            move |_, _, cx| join(&st2, cx),
        )
        .into_any_element()
    };
    let paste = {
        let st = st.clone();
        activatable(
            button(
                "share-paste",
                ButtonKind::Secondary,
                Some(IconName::ClipboardPaste),
                t(cx, "share-paste"),
                false,
                cx,
            ),
            cx,
            move |_, window, cx| {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    let text: String = text.chars().take(4096).collect();
                    st.update(cx, |s, cx| s.code.update(cx, |i, cx| i.set_value(text.trim().to_string(), window, cx)));
                }
            },
        )
    };

    let failure_banner = failure.map(|f| {
        let retry = has_last && !matches!(f, GuestFailure::Blocked | GuestFailure::Kicked | GuestFailure::InvalidCode);
        let action = retry.then(|| {
            activatable(
                button("share-retry", ButtonKind::Secondary, Some(IconName::RotateCcw), t(cx, "share-retry"), true, cx),
                cx,
                |_, _, cx| ShareWorld::get(cx).update(cx, |m, cx| m.retry(cx)),
            )
            .into_any_element()
        });
        let tone = if matches!(f, GuestFailure::HostStopped) { Tone::Info } else { Tone::Danger };
        banner(tone, failure_text(f, cx), action, &c)
    });

    card(&c)
        .p(px(18.))
        .gap(px(16.))
        .child(card_title(IconName::LogIn, t(cx, "share-tab-join"), &c))
        .child(div().text_color(c.muted).child(t(cx, "share-join-intro")))
        .when_some(failure_banner, |d, b| d.child(b))
        .when_some(error, |d, e| d.child(banner(Tone::Danger, message(&e, cx), None, &c)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "share-code")))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(Input::new(&code).disabled(starting)))
                        .child(paste),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(6.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "share-nickname")))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "share-nickname-hint")))
                        .child(Input::new(&nick).disabled(starting)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w(px(200.))
                        .gap(px(6.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "share-local-port")))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "share-local-port-hint")))
                        .child(Input::new(&local_port).disabled(starting)),
                ),
        )
        .when_some(join_error, |d, e| d.child(banner(Tone::Danger, message(&e, cx), None, &c)))
        .child(div().flex().child(div().flex_1()).child(connect))
        .into_any_element()
}

fn join(st: &Entity<ShareUi>, cx: &mut App) {
    let (code, nick, port) = {
        let s = st.read(cx);
        (
            s.code.read(cx).value().to_string(),
            s.nick.read(cx).value().to_string(),
            s.local_port.read(cx).value().trim().to_string(),
        )
    };
    let port = if port.is_empty() {
        None
    } else {
        match port.parse::<u16>() {
            Ok(p) if p > 0 => Some(p),
            _ => {
                st.update(cx, |s, cx| {
                    s.join_error = Some(Message::new("share-local-port-invalid"));
                    cx.notify();
                });
                return;
            }
        }
    };
    let result = ShareWorld::get(cx).update(cx, |m, cx| m.join(&code, &nick, port, cx));
    st.update(cx, |s, cx| {
        s.join_error = result.err();
        cx.notify();
    });
}

fn guest_active(st: &Entity<ShareUi>, g: &GuestSnapshot, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let address = format!("localhost:{}", g.local_addr.port());
    let mut col = div().flex().flex_col().gap(px(14.));

    let phase_banner = match &g.phase {
        GuestPhase::Connecting => Some(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(c.surface2)
                .border_1()
                .border_color(c.border)
                .child(spinner(16., c.accent))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "share-phase-connecting")))
                        .child(
                            div().text_size(px(12.)).text_color(c.muted).child(t(cx, "share-phase-connecting-desc")),
                        ),
                ),
        ),
        GuestPhase::AwaitingApproval => Some(banner(Tone::Info, t(cx, "share-phase-awaiting"), None, &c)),
        GuestPhase::Reconnecting { attempt, max_attempts, retry_in } => Some(banner(
            Tone::Warning,
            ta(
                cx,
                "share-phase-reconnecting",
                crate::args![
                    ("attempt", i64::from(*attempt)),
                    ("max", i64::from(*max_attempts)),
                    ("seconds", retry_in.as_secs() as i64),
                    ("address", address.clone())
                ],
            ),
            None,
            &c,
        )),
        GuestPhase::Connected if g.path == PathKind::Relay => {
            Some(banner(Tone::Warning, t(cx, "share-via-relay"), None, &c))
        }
        _ => None,
    };
    if let Some(b) = phase_banner {
        col = col.child(b);
    }
    if g.port_fallback {
        col = col.child(banner(
            Tone::Info,
            ta(cx, "share-port-fallback", crate::args![("address", address.clone())]),
            None,
            &c,
        ));
    }

    let copy = address.clone();
    let connected = g.phase == GuestPhase::Connected;
    let address_box = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(16.))
        .rounded(px(10.))
        .bg(c.accent_soft)
        .border_1()
        .border_color(c.accent.opacity(0.6))
        .child(
            div()
                .text_size(px(12.))
                .text_color(c.accent)
                .font_weight(FontWeight::SEMIBOLD)
                .child(t(cx, "share-address")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(mono(address.clone(), cx).flex_1().text_size(px(24.)).font_weight(FontWeight::SEMIBOLD))
                .child(activatable(
                    button(
                        "share-copy-address",
                        ButtonKind::Primary,
                        Some(IconName::Copy),
                        t(cx, "share-copy"),
                        false,
                        cx,
                    ),
                    cx,
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        toast(cx, Message::new("share-address-copied"));
                    },
                )),
        )
        .child(div().text_size(px(12.)).child(t(cx, "share-address-hint")));

    let stat = |label: SharedString, value: SharedString, color| {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(4.))
            .px(px(14.))
            .py(px(12.))
            .rounded(px(8.))
            .bg(c.surface2)
            .child(div().text_size(px(11.)).text_color(c.subtle).font_weight(FontWeight::SEMIBOLD).child(label))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(color).child(value))
    };
    let path_color = match g.path {
        PathKind::Direct => c.success,
        PathKind::Relay => c.warning,
        PathKind::Unknown => c.muted,
    };
    let stats = div()
        .flex()
        .gap(px(10.))
        .child(stat(t(cx, "share-col-path"), if connected { path_label(g.path, cx) } else { "—".into() }, path_color))
        .child(stat(t(cx, "share-col-latency"), rtt_label(g.rtt), c.text))
        .child(stat(
            t(cx, "share-connected-for"),
            g.connected_since.map(|s| elapsed(s, cx)).unwrap_or_else(|| "—".into()).into(),
            c.text,
        ))
        .child(stat(t(cx, "share-game-connections"), g.game_connections.to_string().into(), c.text));

    let title = match (&g.phase, connected) {
        (_, true) => ta(cx, "share-connected-to", crate::args![("id", g.host.short())]),
        (GuestPhase::AwaitingApproval, _) => t(cx, "share-status-awaiting"),
        (GuestPhase::Reconnecting { .. }, _) => t(cx, "share-status-reconnecting"),
        _ => t(cx, "share-phase-connecting"),
    };
    col = col.child(
        card(&c)
            .p(px(18.))
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(crate::ui::server_hub::tile(
                        if g.path == PathKind::Relay { IconName::RadioTower } else { IconName::Zap },
                        36.,
                        path_color,
                        if connected { c.success_soft } else { c.surface2 },
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "share-encrypted"))),
                    ),
            )
            .child(address_box)
            .child(stats)
            .child(server_list_box(st, g, cx)),
    );
    col.into_any_element()
}

/// "Add to server list" with an instance picker, plus the sandbox check of that instance.
fn server_list_box(st: &Entity<ShareUi>, g: &GuestSnapshot, cx: &mut Context<HermesApp>) -> Div {
    let c = colors(cx);
    let models = AppModels::get(cx);
    let instances: Vec<(String, String, Option<std::sync::Arc<hermes_core::InstanceConfig>>)> = models
        .instances
        .read(cx)
        .instances
        .iter()
        .filter(|i| i.bedrock.is_none())
        .map(|i| (i.id.clone(), i.name.clone(), i.config.clone()))
        .collect();
    let (selected, menu_open) = {
        let s = st.read(cx);
        (s.guest_instance.clone(), s.instance_menu)
    };
    let current =
        selected.as_ref().and_then(|id| instances.iter().find(|i| &i.0 == id)).or_else(|| instances.first()).cloned();
    let running = current.as_ref().is_some_and(|i| models.sessions.read(cx).is_running(&i.0));
    let label: SharedString =
        current.as_ref().map(|i| SharedString::from(i.1.clone())).unwrap_or_else(|| t(cx, "share-no-instances"));
    let trigger = {
        let st = st.clone();
        dropdown_trigger("share-instance", Some(IconName::Box), label, menu_open, cx, move |_, _, cx| {
            st.update(cx, |s, cx| {
                s.instance_menu = !s.instance_menu;
                cx.notify();
            })
        })
    };
    let menu = menu_open.then(|| {
        let items = instances
            .iter()
            .map(|i| (SharedString::from(i.1.clone()), current.as_ref().is_some_and(|c| c.0 == i.0)))
            .collect();
        let ids: Vec<String> = instances.iter().map(|i| i.0.clone()).collect();
        let st = st.clone();
        dropdown_menu("share-instance", items, cx, move |_, idx, _, cx| {
            let id = ids.get(idx).cloned();
            st.update(cx, |s, cx| {
                s.guest_instance = id;
                s.instance_menu = false;
                cx.notify();
            })
        })
    });
    let add = current.clone().filter(|_| !running).map(|(id, _, _)| {
        let name = ta(cx, "share-server-name", crate::args![("host", g.host.short())]).to_string();
        activatable(
            button(
                "share-add-server",
                ButtonKind::Secondary,
                Some(IconName::Plus),
                t(cx, "share-add-server"),
                false,
                cx,
            ),
            cx,
            move |_, _, cx| {
                let (id, name) = (id.clone(), name.clone());
                ShareWorld::get(cx).update(cx, |m, cx| m.add_to_server_list(id, name, cx))
            },
        )
        .into_any_element()
    });
    let access = current.as_ref().and_then(|i| i.2.as_ref()).map(|cfg| share::reaches_local_address(cfg));
    let access_banner = match (access, current.as_ref()) {
        (Some(LocalAccess::LoopbackDenied), Some((id, name, _))) => {
            let id = id.clone();
            Some(banner(
                Tone::Warning,
                ta(cx, "share-guest-loopback", crate::args![("instance", name.clone())]),
                Some(
                    activatable(
                        button(
                            "share-allow-loopback",
                            ButtonKind::Primary,
                            Some(IconName::ShieldCheck),
                            t(cx, "share-allow-loopback"),
                            true,
                            cx,
                        ),
                        cx,
                        move |_, _, cx| {
                            let id = id.clone();
                            AppModels::get(cx).instances.update(cx, |l, cx| {
                                l.edit_config(&id, |c| c.sandbox.overrides.loopback = Some(Permission::Allow), cx)
                            });
                        },
                    )
                    .into_any_element(),
                ),
                &c,
            ))
        }
        (Some(LocalAccess::NetworkRestricted), Some((_, name, _))) => Some(banner(
            Tone::Warning,
            ta(cx, "share-guest-network", crate::args![("instance", name.clone())]),
            None,
            &c,
        )),
        _ => None,
    };
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .px(px(16.))
        .py(px(14.))
        .rounded(px(10.))
        .bg(c.surface2)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(IconName::ListPlus, 15., c.accent))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "share-add-server-title"))),
        )
        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "share-add-server-desc")))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().relative().flex_1().min_w_0().child(trigger).when_some(menu, |d, m| d.child(m)))
                .when_some(add, |d, a| d.child(a))
                .when(running, |d| {
                    d.child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "share-add-server-running")))
                }),
        )
        .when_some(access_banner, |d, b| d.child(b))
}

// ---------------------------------------------------------------------------
// Shared pieces

const HOST_STEPS: [(&str, &str); 4] = [
    ("share-host-step1", "share-host-step1-desc"),
    ("share-host-step2", "share-host-step2-desc"),
    ("share-host-step3", "share-host-step3-desc"),
    ("share-host-step4", "share-host-step4-desc"),
];
const JOIN_STEPS: [(&str, &str); 4] = [
    ("share-join-step1", "share-join-step1-desc"),
    ("share-join-step2", "share-join-step2-desc"),
    ("share-join-step3", "share-join-step3-desc"),
    ("share-join-step4", "share-join-step4-desc"),
];

fn help_card(title: &str, steps: &[(&str, &str)], cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let mut body = card(&c).p(px(16.)).gap(px(14.)).child(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(IconName::Info, 15., c.accent))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, title))),
    );
    for (i, (head, desc)) in steps.iter().enumerate() {
        body = body.child(
            div()
                .flex()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(22.))
                        .rounded(px(11.))
                        .bg(c.accent_soft)
                        .text_size(px(12.))
                        .text_color(c.accent)
                        .font_weight(FontWeight::BOLD)
                        .child((i + 1).to_string()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, head)))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, desc))),
                ),
        );
    }
    body.into_any_element()
}

fn security_card(cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    card(&c)
        .p(px(16.))
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(IconName::ShieldCheck, 15., c.success))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "share-security"))),
        )
        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "share-security-desc")))
        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "share-lifetime")))
        .into_any_element()
}

fn card_title(glyph: IconName, label: SharedString, c: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(icon(glyph, 16., c.accent))
        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(label))
}

fn option_row(
    id: &'static str,
    title: SharedString,
    desc: SharedString,
    on: bool,
    cx: &mut Context<HermesApp>,
    set: fn(&mut ShareWorld, bool, &mut Context<ShareWorld>),
) -> Div {
    let c = colors(cx);
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(toggle_switch(id).checked(on).on_click(move |v, _, cx| {
            let v = *v;
            ShareWorld::get(cx).update(cx, |m, cx| set(m, v, cx));
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_size(px(12.)).text_color(c.muted).child(desc)),
        )
}

/// What the confirmation's main button does.
type ConfirmFn = Box<dyn Fn(&mut App)>;

fn confirm_dialog(st: &Entity<ShareUi>, cx: &mut Context<HermesApp>) -> Option<AnyElement> {
    let c = colors(cx);
    let (block, unsandbox) = {
        let s = st.read(cx);
        (s.confirm_block.clone(), s.confirm_unsandbox.clone())
    };
    let (title, body, confirm_label, on_confirm): (SharedString, SharedString, SharedString, ConfirmFn) =
        if let Some((id, nick)) = block {
            (
                ta(cx, "share-block-title", crate::args![("name", nick)]),
                ta(cx, "share-block-desc", crate::args![("id", id.short())]),
                t(cx, "share-block"),
                Box::new(move |cx: &mut App| ShareWorld::get(cx).update(cx, |m, cx| m.block(id, cx))),
            )
        } else if let Some((id, name)) = unsandbox {
            (
                ta(cx, "share-unsandbox-title", crate::args![("instance", name.clone())]),
                ta(cx, "share-unsandbox-desc", crate::args![("instance", name)]),
                t(cx, "share-unsandbox-confirm"),
                Box::new(move |cx: &mut App| {
                    let id = id.clone();
                    AppModels::get(cx).sessions.update(cx, |s, cx| {
                        s.unsandboxed_once.insert(id);
                        cx.notify();
                    });
                }),
            )
        } else {
            return None;
        };
    let close = {
        let st = st.clone();
        move |cx: &mut App| {
            st.update(cx, |s, cx| {
                s.confirm_block = None;
                s.confirm_unsandbox = None;
                cx.notify();
            })
        }
    };
    let close2 = close.clone();
    let close3 = close.clone();
    let body = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(20.))
        .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child(title))
        .child(div().text_color(c.muted).child(body))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(activatable(
                    button("share-dialog-cancel", ButtonKind::Secondary, None, t(cx, "share-cancel"), false, cx),
                    cx,
                    move |_, _, cx| close(cx),
                ))
                .child(activatable(
                    button("share-dialog-confirm", ButtonKind::Danger, None, confirm_label, false, cx),
                    cx,
                    move |_, _, cx| {
                        on_confirm(cx);
                        close2(cx);
                    },
                )),
        );
    Some(crate::ui::kit::modal("share-dialog", 460., body, cx, move |_, _, cx| close3(cx)))
}

/// Esc: closes the confirmation first. Returns whether something was closed.
pub fn dismiss(app: &mut HermesApp, cx: &mut Context<HermesApp>) -> bool {
    let Some(st) = app.screen_existing::<ShareUi>(cx) else { return false };
    let open = {
        let s = st.read(cx);
        s.confirm_block.is_some() || s.confirm_unsandbox.is_some() || s.instance_menu
    };
    if open {
        st.update(cx, |s, cx| {
            s.confirm_block = None;
            s.confirm_unsandbox = None;
            s.instance_menu = false;
            cx.notify();
        });
    }
    open
}

fn guest_status(g: &GuestSnapshot, c: &Palette, cx: &App) -> (SharedString, gpui_kit::Hsla) {
    match &g.phase {
        GuestPhase::Connecting => (t(cx, "share-phase-connecting"), c.muted),
        GuestPhase::AwaitingApproval => (t(cx, "share-status-awaiting"), c.accent),
        GuestPhase::Connected if g.path == PathKind::Relay => (t(cx, "share-status-relay"), c.warning),
        GuestPhase::Connected => (t(cx, "share-status-direct"), c.success),
        GuestPhase::Reconnecting { .. } => (t(cx, "share-status-reconnecting"), c.warning),
        GuestPhase::Failed(_) => (t(cx, "share-status-failed"), c.danger),
        GuestPhase::Closed => (t(cx, "share-status-closed"), c.muted),
    }
}

fn failure_text(f: GuestFailure, cx: &App) -> SharedString {
    message(&hermes_core::Localize::message(&f), cx)
}

fn path_label(p: PathKind, cx: &App) -> SharedString {
    match p {
        PathKind::Direct => t(cx, "share-path-direct"),
        PathKind::Relay => t(cx, "share-path-relay"),
        PathKind::Unknown => t(cx, "share-path-unknown"),
    }
}

fn path_chip(p: PathKind, c: &Palette, cx: &App) -> Div {
    let (fg, bg, glyph) = match p {
        PathKind::Direct => (c.success, c.success_soft, IconName::Zap),
        PathKind::Relay => (c.warning, c.warning_soft, IconName::RadioTower),
        PathKind::Unknown => (c.muted, c.surface2, IconName::Hourglass),
    };
    crate::ui::widgets::tag(path_label(p, cx), Some(glyph), fg, bg).h(px(22.))
}

fn rtt_label(rtt: Option<Duration>) -> SharedString {
    match rtt {
        Some(d) if d.as_millis() == 0 => "<1 ms".into(),
        Some(d) => format!("{} ms", d.as_millis()).into(),
        None => "—".into(),
    }
}

/// "42 s", "12 min", "1 h 48 min" (localized).
fn elapsed(since: Instant, cx: &App) -> String {
    let secs = since.elapsed().as_secs();
    let (id, args): (&str, Vec<(&str, i64)>) = if secs < 60 {
        ("share-elapsed-seconds", vec![("n", secs as i64)])
    } else if secs < 3600 {
        ("share-elapsed-minutes", vec![("n", (secs / 60) as i64)])
    } else {
        ("share-elapsed-hours", vec![("h", (secs / 3600) as i64), ("m", ((secs % 3600) / 60) as i64)])
    };
    let args: Vec<(&str, hermes_core::MessageArg)> = args.into_iter().map(|(k, v)| (k, v.into())).collect();
    cx.global::<I18n>().t_args(id, &args)
}

fn message(m: &Message, cx: &App) -> SharedString {
    cx.global::<I18n>().message(m).into()
}

fn toast(cx: &mut App, message: Message) {
    AppModels::get(cx).toasts.update(cx, |t, cx| {
        t.push(crate::services::ToastKind::Success, message, None, cx);
    });
}
