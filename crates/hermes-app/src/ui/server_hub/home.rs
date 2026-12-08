//! Hub home (frames 16 and 17): panels with their servers, RCON connections, empty state.

use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use hermes_servers::panel::PowerState;
use hermes_servers::{ConnectionId, ConnectionTarget, NetworkScope, SavedConnection};

use super::{HubRoute, PanelTab, btn, dot, icon_btn, meter, tile, ui, usage_color};
use crate::app::{HermesApp, Route};
use crate::i18n::{I18n, t, ta};
use crate::services::server_hub::{self as hub, HubModel, PanelServerVm, PanelState, Probe, flavor_label};
use crate::theme::{Palette, colors};
use crate::ui::kit::activatable;
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::{ButtonKind, icon, keycap, section_label};

const COL_STATUS: f32 = 126.;
const COL_PLAYERS: f32 = 86.;
const COL_CPU: f32 = 116.;
const COL_MEM: f32 = 142.;
const COL_ACTIONS: f32 = 190.;

pub fn render(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let st = ui(app, window, cx);
    let model = HubModel::get(cx);
    model.update(cx, |h, cx| {
        h.last_seen = Some(Instant::now());
        h.ensure_checked(cx);
    });
    let filter = st.read(cx).filter.read(cx).value().to_lowercase();
    let (connections, loaded_none) = {
        let h = model.read(cx);
        (h.connections.clone(), h.loaded && h.connections.is_empty() && h.load_error.is_none())
    };
    let empty = connections.is_empty();

    let mut header_actions = div().flex().items_center().gap(px(10.));
    let has_local =
        crate::services::server_hub::local::LocalServers::existing(cx).is_some_and(|m| !m.read(cx).servers.is_empty());
    if !empty || has_local {
        header_actions = header_actions
            .child(
                div().w(px(240.)).child(
                    Input::new(&st.read(cx).filter).prefix(icon(IconName::Search, 15., c.muted)).suffix(keycap(
                        crate::services::shortcuts::primary_display(crate::shortcuts::ShortcutAction::FocusFilter, cx)
                            .unwrap_or_default(),
                        &c,
                    )),
                ),
            )
            .child(btn(
                "hub-refresh",
                ButtonKind::Ghost,
                Some(IconName::RefreshCw),
                t(cx, "hub-refresh"),
                cx,
                |_, _, cx| {
                    HubModel::get(cx).update(cx, |h, cx| h.refresh_all(cx));
                },
            ));
    }
    header_actions = header_actions.child(super::local::home::new_button(cx)).child(btn(
        "hub-add",
        ButtonKind::Primary,
        Some(IconName::Plus),
        t(cx, "hub-add-connection"),
        cx,
        |this, w, cx| super::open_add_dialog(this, false, w, cx),
    ));

    let header = div()
        .flex()
        .items_center()
        .gap(px(16.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).child(t(cx, "hub-title"))),
        )
        .child(header_actions);

    let body: AnyElement = if let Some(err) = model.read(cx).load_error.clone() {
        crate::ui::kit::banner(crate::ui::kit::Tone::Danger, super::error_text(&err, cx), None, &c).into_any_element()
    } else if empty {
        if loaded_none || model.read(cx).mock { empty_state(cx) } else { div().into_any_element() }
    } else {
        let matches = |s: &str| filter.is_empty() || s.to_lowercase().contains(&filter);
        let panels: Vec<SavedConnection> = connections
            .iter()
            .filter(|c| matches!(c.target, ConnectionTarget::Panel { .. }))
            .filter(|c| matches(&c.name) || panel_has_match(&model, c.id, &filter, cx))
            .cloned()
            .collect();
        let rcons: Vec<SavedConnection> = connections
            .iter()
            .filter(|c| matches!(c.target, ConnectionTarget::Rcon { .. }))
            .filter(|c| matches(&c.name) || matches(&target_label(&c.target)))
            .cloned()
            .collect();
        let mut col = div().flex().flex_col().gap(px(10.));
        if model.read(cx).read_only {
            col = col.child(crate::ui::kit::banner(
                crate::ui::kit::Tone::Warning,
                t(cx, "servers-connection-read-only"),
                None,
                &c,
            ));
        }
        if !panels.is_empty() {
            col = col.child(group_label(t(cx, "hub-section-panels"), panels.len(), &c));
            for p in &panels {
                col = col.child(panel_card(app, p, &filter, cx));
            }
        }
        if !rcons.is_empty() {
            col = col.child(div().h(px(4.))).child(group_label(t(cx, "hub-section-rcon"), rcons.len(), &c));
            let rows: Vec<AnyElement> = rcons.iter().enumerate().map(|(i, r)| rcon_row(r, i > 0, cx)).collect();
            col = col.child(crate::ui::kit::card(&c).overflow_hidden().children(rows));
        }
        col.into_any_element()
    };

    let local_section = super::local::home::section(app, &filter, window, cx);
    let shortcut = crate::services::shortcuts::primary_display(crate::shortcuts::ShortcutAction::OpenServerHub, cx);
    let footer = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .px(px(28.))
        .py(px(12.))
        .text_size(px(12.))
        .text_color(c.subtle)
        .justify_end()
        .when(!empty, |d| {
            d.when_some(shortcut, |d, k| d.child(ta(cx, "hub-shortcut-hint", crate::args![("keys", k)])))
        });

    div()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .id("hub-home-scroll")
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .px(px(28.))
                        .pt(px(24.))
                        .pb(px(16.))
                        .child(header)
                        .child(local_section)
                        .child(body),
                )
                .overflow_y_scrollbar(),
        )
        .child(footer)
        .into_any_element()
}

fn panel_has_match(model: &gpui_kit::Entity<HubModel>, id: ConnectionId, filter: &str, cx: &gpui_kit::App) -> bool {
    model
        .read(cx)
        .panels
        .get(&id)
        .is_some_and(|p| p.servers.iter().any(|s| s.server.name.to_lowercase().contains(filter)))
}

fn group_label(label: SharedString, count: usize, c: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .pt(px(4.))
        .child(section_label(label, c))
        .child(div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(c.subtle).child(count.to_string()))
}

/// `host:port` of a target (RCON) or the panel host.
pub fn target_label(t: &ConnectionTarget) -> String {
    match t {
        ConnectionTarget::Rcon { host, port } => format!("{host}:{port}"),
        ConnectionTarget::Panel { url, .. } => {
            reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| url.clone())
        }
    }
}

fn panel_card(app: &mut HermesApp, conn: &SavedConnection, filter: &str, cx: &mut Context<HermesApp>) -> AnyElement {
    let _ = app;
    let c = colors(cx);
    let model = HubModel::get(cx);
    let id = conn.id;
    let (vm, hidden_check) = {
        let h = model.read(cx);
        (h.panels.get(&id).cloned().unwrap_or_default(), h.prefs.clone())
    };
    let st = super::hub_ui(app, cx);
    let collapsed =
        st.as_ref().is_some_and(|s| s.read(cx).collapsed.contains(&id)) || matches!(vm.state, PanelState::Failed(_));
    let ConnectionTarget::Panel { url, flavor, .. } = &conn.target else { return div().into_any_element() };
    let url = url.clone();
    let servers: Vec<PanelServerVm> = vm
        .servers
        .iter()
        .filter(|s| !hidden_check.is_hidden(&id.to_string(), &s.server.identifier))
        .filter(|s| {
            filter.is_empty()
                || s.server.name.to_lowercase().contains(filter)
                || conn.name.to_lowercase().contains(filter)
        })
        .cloned()
        .collect();
    let failed = matches!(vm.state, PanelState::Failed(_));

    let status: AnyElement = match &vm.state {
        PanelState::Idle | PanelState::Loading => div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(c.muted)
            .child(crate::ui::widgets::spinner(13., c.muted))
            .child(t(cx, "hub-connecting"))
            .into_any_element(),
        PanelState::Ready => div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(dot(c.success))
            .child(div().text_color(c.success).child(t(cx, "hub-connected")))
            .child(div().text_color(c.muted).child(ta(
                cx,
                "hub-server-count",
                crate::args![("count", vm.servers.len() as i64)],
            )))
            .into_any_element(),
        PanelState::Failed(e) => {
            let auth = e.kind == hub::FailKind::Auth;
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .id(gpui_kit::ElementId::Name(format!("hub-panel-error-{id}").into()))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(c.danger)
                        .child(icon(if auth { IconName::KeyRound } else { IconName::CircleAlert }, 14., c.danger))
                        .child(div().max_w(px(300.)).truncate().child(match e.kind {
                            hub::FailKind::Auth => t(cx, "hub-key-rejected"),
                            hub::FailKind::Timeout | hub::FailKind::Unreachable => t(cx, "hub-no-response"),
                            _ => super::error_text(e, cx),
                        }))
                        .tooltip({
                            let full = super::error_text(e, cx);
                            move |w, cx| gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(w, cx)
                        }),
                )
                .when(auth, |d| {
                    d.child(btn(
                        gpui_kit::ElementId::Name(format!("hub-update-key-{id}").into()),
                        ButtonKind::Secondary,
                        None,
                        t(cx, "hub-update-key"),
                        cx,
                        move |this, w, cx| super::open_edit_dialog(this, id, w, cx),
                    ))
                })
                .into_any_element()
        }
    };

    let host = target_label(&conn.target);
    let account = vm.account.clone().unwrap_or_default();
    let open_url = url.clone();
    let head = div()
        .id(gpui_kit::ElementId::Name(format!("hub-panel-head-{id}").into()))
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(60.))
        .px(px(14.))
        .child(activatable(
            div()
                .id(gpui_kit::ElementId::Name(format!("hub-collapse-{id}").into()))
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |s| s.bg(c.surface2))
                .child(icon(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }, 15., c.muted)),
            cx,
            move |this, w, cx| {
                let st = ui(this, w, cx);
                st.update(cx, |s, cx| {
                    if !s.collapsed.remove(&id) {
                        s.collapsed.insert(id);
                    }
                    cx.notify();
                });
            },
        ))
        .child(if failed {
            tile(IconName::ServerCog, 36., c.danger, c.danger_soft)
        } else {
            tile(IconName::ServerCog, 36., c.accent, c.accent_soft)
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(conn.name.clone()),
                        )
                        .child(super::meta_chip(None, flavor_label(*flavor), c.muted, &c).h(px(20.))),
                )
                .child(div().text_size(px(12.)).text_color(c.muted).truncate().child(if account.is_empty() {
                    host.clone()
                } else {
                    format!("{host}  ·  {account}")
                })),
        )
        .child(status)
        .child(icon_btn(
            gpui_kit::ElementId::Name(format!("hub-panel-refresh-{id}").into()),
            IconName::RefreshCw,
            t(cx, "hub-refresh"),
            cx,
            move |_, _, cx| {
                HubModel::get(cx).update(cx, |h, cx| h.refresh(id, cx));
            },
        ))
        .child(icon_btn(
            gpui_kit::ElementId::Name(format!("hub-panel-open-{id}").into()),
            IconName::ExternalLink,
            t(cx, "hub-open-panel"),
            cx,
            move |_, _, cx| {
                cx.open_url(&open_url);
            },
        ))
        .child(more_button(id, cx));

    let mut card = crate::ui::kit::card(&c).overflow_hidden().child(head);
    if !collapsed && !servers.is_empty() {
        card = card
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .px(px(16.))
                    .border_t_1()
                    .border_color(c.border)
                    .child(div().flex_1().child(super::col_head(t(cx, "hub-col-server"), &c)))
                    .child(div().w(px(COL_STATUS)).child(super::col_head(t(cx, "hub-col-status"), &c)))
                    .child(div().w(px(COL_PLAYERS)).child(super::col_head(t(cx, "hub-col-players"), &c)))
                    .child(div().w(px(COL_CPU)).child(super::col_head(t(cx, "hub-col-cpu"), &c)))
                    .child(div().w(px(COL_MEM)).child(super::col_head(t(cx, "hub-col-memory"), &c)))
                    .child(div().w(px(COL_ACTIONS))),
            )
            .children(servers.iter().map(|s| server_row(id, s, cx)));
    }
    card.into_any_element()
}

fn more_button(id: ConnectionId, cx: &mut Context<HermesApp>) -> AnyElement {
    let el = crate::ui::widgets::icon_button(
        gpui_kit::ElementId::Name(format!("hub-more-{id}").into()),
        IconName::Ellipsis,
        30.,
        false,
        cx,
    );
    el.on_mouse_down(
        gpui_kit::MouseButton::Left,
        cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
            cx.stop_propagation();
            let entries = vec![
                MenuEntry::item(IconName::Pencil, t(cx, "hub-edit-connection"), move |this, w, cx| {
                    super::open_edit_dialog(this, id, w, cx)
                }),
                MenuEntry::item(IconName::RefreshCw, t(cx, "hub-refresh"), move |_, _, cx| {
                    HubModel::get(cx).update(cx, |h, cx| h.refresh(id, cx));
                }),
                MenuEntry::Separator,
                MenuEntry::item(IconName::Trash, t(cx, "hub-delete-connection"), move |this, w, cx| {
                    let st = ui(this, w, cx);
                    st.update(cx, |s, cx| {
                        s.dialog = Some(super::Dialog::DeleteConnection(id));
                        cx.notify();
                    });
                })
                .danger(),
            ];
            this.open_menu(ev.position, entries, cx);
        }),
    )
    .into_any_element()
}

fn server_glyph(name: &str) -> IconName {
    let n = name.to_lowercase();
    if n.contains("lobby") || n.contains("velocity") || n.contains("bungee") {
        IconName::Network
    } else if n.contains("criativo") || n.contains("creative") {
        IconName::Palette
    } else if n.contains("cobblemon") || n.contains("pixel") {
        IconName::Sparkles
    } else {
        IconName::TreePine
    }
}

fn server_row(conn: ConnectionId, s: &PanelServerVm, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let i18n_num = |v: f64, d: usize, cx: &gpui_kit::App| cx.global::<I18n>().number(v, d);
    let model = HubModel::get(cx);
    let name = model.read(cx).server_name(conn, &s.server);
    let identifier = s.server.identifier.clone();
    let state = s.state();
    let (state_label, state_color) = super::power_label(state, cx);
    let running = matches!(state, PowerState::Running | PowerState::Starting);
    // Server-provided (ping) text: `§` colours rendered through the theme, never shown raw.
    let version = s.ping.as_ref().map(|p| hermes_servers::StyledText::parse(&p.version).trim()).unwrap_or_default();
    let address = s.address().unwrap_or_default();
    let detail = ta(cx, "hub-node-detail", crate::args![("node", s.server.node.clone()), ("address", address)]);

    let players: SharedString = match &s.ping {
        Some(p) if running && p.players.1 > 0 => format!("{}/{}", p.players.0, p.players.1).into(),
        _ => "—".into(),
    };
    let cpu_limit = s.server.limits.cpu as f64;
    let (cpu_text, cpu_frac): (SharedString, Option<f32>) = match &s.usage {
        Some(u) if running => {
            let pct = u.resources.cpu_absolute;
            let frac = hub::logic::usage_fraction(pct, if cpu_limit > 0. { cpu_limit } else { 100. });
            (format!("{}%", i18n_num(pct, 0, cx)).into(), frac)
        }
        _ => ("—".into(), None),
    };
    let mem_limit = s.server.limits.memory as f64 * 1024. * 1024.;
    let gib = |b: f64| b / (1024. * 1024. * 1024.);
    let used = s.usage.as_ref().map(|u| u.resources.memory_bytes as f64).unwrap_or(0.);
    let mem_frac = hub::logic::usage_fraction(used, mem_limit).unwrap_or(0.);
    let mem_text: SharedString = if mem_limit > 0. {
        format!("{} / {} GB", i18n_num(gib(used), 1, cx), i18n_num(gib(mem_limit), 0, cx)).into()
    } else {
        format!("{} GB", i18n_num(gib(used), 1, cx)).into()
    };
    let cpu_color = cpu_frac.map(|f| usage_color(f, &c)).unwrap_or(c.accent);
    let mem_color = usage_color(mem_frac, &c);
    let route_console = Route::ServerHub(HubRoute::Panel { conn, server: identifier.clone(), tab: PanelTab::Console });
    let route_files = Route::ServerHub(HubRoute::Panel { conn, server: identifier.clone(), tab: PanelTab::Files });
    let row_route = route_console.clone();
    let rid = format!("{conn}-{identifier}");

    div()
        .id(gpui_kit::ElementId::Name(format!("hub-srv-{rid}").into()))
        .flex()
        .items_center()
        .h(px(52.))
        .px(px(16.))
        .border_t_1()
        .border_color(c.border)
        .cursor_pointer()
        .hover(move |st| st.bg(c.surface2.opacity(0.5)))
        .on_click(cx.listener(move |this, _, _, cx| this.navigate(row_route.clone(), cx)))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(12.))
                .child(super::local::icon::remote_tile(
                    model.read(cx).server_icon(conn, &s.server.identifier),
                    tile(server_glyph(&s.server.name), 32., c.muted, c.surface2).into_any_element(),
                    32.,
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(name))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .flex_none()
                                        .max_w(px(240.))
                                        .truncate()
                                        .child(super::rcon::styled_runs(&version, c.subtle, &c)),
                                ),
                        )
                        .child(div().text_size(px(12.)).text_color(c.muted).truncate().child(detail)),
                ),
        )
        .child(
            div()
                .w(px(COL_STATUS))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(state_color)
                .child(dot(state_color))
                .child(state_label),
        )
        .child(
            div()
                .w(px(COL_PLAYERS))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(c.muted)
                .child(icon(IconName::Users, 14., c.muted))
                .child(players),
        )
        .child(
            div()
                .w(px(COL_CPU))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .min_w(px(30.))
                        .text_color(if cpu_frac.is_some_and(|f| f >= 0.7) { cpu_color } else { c.text })
                        .child(cpu_text),
                )
                .when_some(cpu_frac, |d, f| d.child(meter(f, 56., cpu_color, &c))),
        )
        .child(
            div()
                .w(px(COL_MEM))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div().min_w(px(60.)).text_color(if mem_frac >= 0.7 { mem_color } else { c.text }).child(mem_text),
                )
                .child(meter(mem_frac, 56., mem_color, &c)),
        )
        .child(
            div()
                .w(px(COL_ACTIONS))
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.))
                .child(btn(
                    gpui_kit::ElementId::Name(format!("hub-console-{rid}").into()),
                    ButtonKind::Secondary,
                    Some(IconName::SquareTerminal),
                    t(cx, "hub-console"),
                    cx,
                    move |this, _, cx| this.navigate(route_console.clone(), cx),
                ))
                .child(icon_btn(
                    gpui_kit::ElementId::Name(format!("hub-files-{rid}").into()),
                    IconName::Folder,
                    t(cx, "hub-tab-files"),
                    cx,
                    move |this, _, cx| this.navigate(route_files.clone(), cx),
                ))
                .child(server_more(conn, identifier.clone(), cx)),
        )
        .into_any_element()
}

fn server_more(conn: ConnectionId, server: String, cx: &mut Context<HermesApp>) -> AnyElement {
    let el = crate::ui::widgets::icon_button(
        gpui_kit::ElementId::Name(format!("hub-srv-more-{conn}-{server}").into()),
        IconName::Ellipsis,
        30.,
        false,
        cx,
    );
    el.on_mouse_down(
        gpui_kit::MouseButton::Left,
        cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
            cx.stop_propagation();
            let tabs = [PanelTab::Files, PanelTab::Backups, PanelTab::Settings];
            let mut entries: Vec<MenuEntry> = tabs
                .iter()
                .map(|tab| {
                    let route = Route::ServerHub(HubRoute::Panel { conn, server: server.clone(), tab: *tab });
                    MenuEntry::item(tab.icon(), t(cx, tab.label_id()), move |this, _, cx| {
                        this.navigate(route.clone(), cx)
                    })
                })
                .collect();
            let (c2, s2) = (conn, server.clone());
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::item(IconName::EyeOff, t(cx, "hub-hide-server"), move |_, _, cx| {
                let (k, s) = (c2.to_string(), s2.clone());
                HubModel::get(cx).update(cx, |h, cx| h.update_prefs(cx, |p| p.set_hidden(&k, &s, true)));
            }));
            this.open_menu(ev.position, entries, cx);
        }),
    )
    .into_any_element()
}

fn rcon_row(conn: &SavedConnection, border: bool, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let model = HubModel::get(cx);
    let id = conn.id;
    let (probe, last_used) = {
        let h = model.read(cx);
        (h.rcon.get(&id).cloned().unwrap_or(Probe::Unknown), h.prefs.last_used.get(&id.to_string()).copied())
    };
    let ConnectionTarget::Rcon { host, port } = &conn.target else { return div().into_any_element() };
    let scope = NetworkScope::of_host(host);
    let local = scope.is_local();
    let (scope_icon, scope_text, scope_color) = if local {
        (
            IconName::House,
            t(cx, if scope == NetworkScope::Loopback { "hub-scope-loopback" } else { "hub-scope-local" }),
            c.muted,
        )
    } else {
        (IconName::LockOpen, t(cx, "hub-scope-public"), c.warning)
    };
    let (status_text, status_color): (SharedString, _) = match &probe {
        Probe::Online { .. } => (t(cx, "hub-state-online"), c.success),
        Probe::Checking => (t(cx, "hub-checking"), c.muted),
        Probe::Failed(e) if e.kind == hub::FailKind::Auth => (t(cx, "hub-auth-failed"), c.danger),
        Probe::Failed(_) => (t(cx, "hub-no-response"), c.subtle),
        Probe::Unknown => (t(cx, "hub-not-checked"), c.subtle),
    };
    let route = Route::ServerHub(HubRoute::Rcon(id));
    let route2 = route.clone();
    div()
        .id(gpui_kit::ElementId::Name(format!("hub-rcon-{id}").into()))
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(56.))
        .px(px(16.))
        .when(border, |d| d.border_t_1().border_color(c.border))
        .cursor_pointer()
        .hover(move |s| s.bg(c.surface2.opacity(0.5)))
        .on_click(cx.listener(move |this, _, _, cx| this.navigate(route2.clone(), cx)))
        .child(tile(IconName::SquareTerminal, 36., c.muted, c.surface2))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(conn.name.clone()),
                        )
                        .child(
                            div().text_size(px(12.)).text_color(c.subtle).flex_none().child(format!("{host}:{port}")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .child(icon(scope_icon, 13., scope_color))
                        .child(div().text_color(scope_color).child(scope_text))
                        .when_some(last_used, |d, at| {
                            d.child(div().text_color(c.muted).child(ta(
                                cx,
                                "hub-last-used",
                                crate::args![("when", super::ago(at, cx).to_string())],
                            )))
                        }),
                ),
        )
        .child(
            div()
                .w(px(150.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(status_color)
                .child(dot(status_color))
                .child(status_text),
        )
        .child(btn(
            gpui_kit::ElementId::Name(format!("hub-open-console-{id}").into()),
            ButtonKind::Secondary,
            Some(IconName::SquareTerminal),
            t(cx, "hub-open-console"),
            cx,
            move |this, _, cx| this.navigate(route.clone(), cx),
        ))
        .child(more_button(id, cx))
        .into_any_element()
}

fn empty_state(cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let card = |id: &'static str,
                glyph: IconName,
                title: &str,
                desc: &str,
                points: [&str; 3],
                button_label: &str,
                panel: bool,
                cx: &mut Context<HermesApp>| {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .w(px(340.))
            .h(px(292.))
            .p(px(20.))
            .rounded(px(12.))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .child(tile(glyph, 40., c.accent, c.accent_soft).mb(px(8.)))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, title)))
            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, desc)))
            .child(div().flex().flex_col().gap(px(6.)).pt(px(6.)).children(points.iter().map(|p| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(icon(IconName::Check, 13., c.success))
                    .child(t(cx, p))
            })))
            .child(div().flex_1())
            .child(div().flex().child(btn(
                id,
                ButtonKind::Secondary,
                Some(IconName::Plus),
                t(cx, button_label),
                cx,
                move |this, w, cx| super::open_add_dialog(this, panel, w, cx),
            )))
    };
    let rcon = card(
        "hub-empty-rcon",
        IconName::SquareTerminal,
        "hub-empty-rcon-title",
        "hub-empty-rcon-desc",
        ["hub-empty-rcon-1", "hub-empty-rcon-2", "hub-empty-rcon-3"],
        "hub-add-rcon",
        false,
        cx,
    );
    let panel = card(
        "hub-empty-panel",
        IconName::PanelsTopLeft,
        "hub-empty-panel-title",
        "hub-empty-panel-desc",
        ["hub-empty-panel-1", "hub-empty-panel-2", "hub-empty-panel-3"],
        "hub-add-panel",
        true,
        cx,
    );
    let link = |id: &'static str, label: SharedString, url: &'static str, cx: &mut Context<HermesApp>| {
        activatable(
            div()
                .id(id)
                .text_color(c.accent)
                .cursor_pointer()
                .hover(move |s| s.text_color(c.accent_hover))
                .child(label),
            cx,
            move |_, _, cx| cx.open_url(url),
        )
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.))
        .pt(px(60.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(56.))
                .rounded(px(28.))
                .bg(c.surface2)
                .border_1()
                .border_color(c.border)
                .child(icon(IconName::ServerCog, 24., c.muted)),
        )
        .child(div().pt(px(8.)).text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "hub-empty-title")))
        .child(div().max_w(px(460.)).text_center().text_color(c.muted).child(t(cx, "hub-empty-desc")))
        .child(div().flex().gap(px(16.)).pt(px(16.)).child(rcon).child(panel))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .pt(px(16.))
                .child(icon(IconName::BookOpen, 14., c.accent))
                .child(link("hub-help-rcon", t(cx, "hub-help-rcon"), "https://minecraft.wiki/w/RCON", cx))
                .child(div().text_color(c.subtle).child("·"))
                .child(link(
                    "hub-help-key",
                    t(cx, "hub-help-key"),
                    "https://pterodactyl.io/panel/1.0/getting_started.html",
                    cx,
                )),
        )
        .into_any_element()
}
