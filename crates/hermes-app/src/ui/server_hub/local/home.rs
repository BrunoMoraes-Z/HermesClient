//! "Local servers" section of the Hub home (frame 36) and its empty state (57).

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use hermes_core::InstanceId;

use super::{LocalDialog, LocalPower, LocalTab};
use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::services::server_hub::local::{LocalServerVm, LocalServers, RunState};
use crate::services::server_hub::local_logic as logic;
use crate::theme::{Palette, colors};
use crate::ui::menu::MenuEntry;
use crate::ui::server_hub::{btn, col_head, dot, meta_chip, meter, usage_color};
use crate::ui::widgets::{ButtonKind, icon, section_label};

const COL_STATUS: f32 = 186.;
const COL_PLAYERS: f32 = 86.;
const COL_RAM: f32 = 150.;
const COL_PORT: f32 = 92.;
const COL_ACTIONS: f32 = 240.;

/// The section (header + table or the empty card). `filter`: the Hub filter (lowercase).
pub fn section(app: &mut HermesApp, filter: &str, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let _ = (app, window);
    let c = colors(cx);
    let model = LocalServers::get(cx);
    model.update(cx, |m, cx| m.ensure_loaded(cx));
    let (servers, loaded, conflicts) = {
        let m = model.read(cx);
        (m.servers.clone(), m.loaded, m.port_conflicts())
    };
    let shown: Vec<LocalServerVm> = servers
        .iter()
        .filter(|s| filter.is_empty() || s.config.name.to_lowercase().contains(filter))
        .cloned()
        .collect();
    let head = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .pt(px(4.))
        .child(section_label(t(cx, "local-section"), &c))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.subtle)
                .child(servers.len().to_string()),
        )
        .child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-section-here")))
        .child(div().flex_1())
        .when(!conflicts.is_empty(), |d| {
            d.child(div().text_size(px(12.)).text_color(c.warning).child(ta(
                cx,
                "local-port-conflicts",
                crate::args![("count", conflicts.len() as i64)],
            )))
        });
    let body: AnyElement = if servers.is_empty() {
        if loaded { empty_card(cx) } else { div().into_any_element() }
    } else if shown.is_empty() {
        div().into_any_element()
    } else {
        let rows: Vec<AnyElement> = shown.iter().map(|s| row(s, &conflicts, cx)).collect();
        crate::ui::kit::card(&c)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .px(px(16.))
                    .child(div().flex_1().child(col_head(t(cx, "hub-col-server"), &c)))
                    .child(div().w(px(COL_STATUS)).child(col_head(t(cx, "hub-col-status"), &c)))
                    .child(div().w(px(COL_PLAYERS)).child(col_head(t(cx, "hub-col-players"), &c)))
                    .child(div().w(px(COL_RAM)).child(col_head(t(cx, "local-col-ram"), &c)))
                    .child(div().w(px(COL_PORT)).child(col_head(t(cx, "local-col-port"), &c)))
                    .child(div().w(px(COL_ACTIONS))),
            )
            .children(rows)
            .into_any_element()
    };
    div().flex().flex_col().gap(px(10.)).child(head).child(body).into_any_element()
}

fn row(s: &LocalServerVm, conflicts: &[u16], cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let model = LocalServers::get(cx);
    let id = s.config.id.clone();
    let sid = id.to_string();
    let (state, players, mem, label, color, glyph) = {
        let m = model.read(cx);
        let rt = m.runtime(&id);
        let (label, color, glyph) = super::page::state_label(m, &id, cx);
        (
            m.state(&id),
            rt.map(|r| r.players.len()).unwrap_or(0),
            rt.map(|r| r.mem_bytes).unwrap_or(0),
            label,
            color,
            glyph,
        )
    };
    let alive = state.is_alive();
    let i18n = cx.global::<I18n>();
    let gib = |b: f64| b / (1024. * 1024. * 1024.);
    let limit = f64::from(s.config.java.max_memory_mb) * 1024. * 1024.;
    let mem_text: SharedString = if alive && mem > 0 {
        format!("{} / {} GB", i18n.number(gib(mem as f64), 1), i18n.number(gib(limit), 0)).into()
    } else {
        format!("— / {} GB", i18n.number(gib(limit), 0)).into()
    };
    let frac = crate::services::server_hub::logic::usage_fraction(mem as f64, limit).unwrap_or(0.);
    let players_text: SharedString = if alive && state == RunState::Running {
        format!("{players}/{}", s.max_players.unwrap_or(20)).into()
    } else {
        "—".into()
    };
    let conflict = conflicts.contains(&s.config.port) && !alive;
    let route = super::route(&sid, LocalTab::Console);
    let row_route = route.clone();
    let icon_id = sid.clone();
    let tip = t(cx, "local-change-icon");
    let tile = div()
        .id(gpui_kit::ElementId::Name(format!("local-row-icon-{sid}").into()))
        .relative()
        .size(px(32.))
        .cursor_pointer()
        .child(super::icon::server_tile(s, 32., cx))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.)
                .bg(c.overlay)
                .hover(|st| st.opacity(1.))
                .child(icon(IconName::Pencil, 13., gpui_kit::white())),
        )
        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
        .on_click(cx.listener(move |this, _, w, cx| {
            cx.stop_propagation();
            super::open_icon_picker(this, super::IconTarget::Server(icon_id.clone()), w, cx)
        }));
    let status = div()
        .w(px(COL_STATUS))
        .flex()
        .items_center()
        .gap(px(6.))
        .text_color(color)
        .child(match state {
            RunState::Running => dot(color).into_any_element(),
            RunState::Starting | RunState::Stopping | RunState::Installing => crate::ui::widgets::spinner(12., color),
            _ => icon(glyph, 13., color).into_any_element(),
        })
        .child(div().truncate().child(label));
    // Actions per state (frame 36): Stop + Console while alive, Restart + View log when crashed,
    // Start + Console when stopped.
    let (a1, a2) = (id.clone(), id.clone());
    let primary: AnyElement = match state {
        RunState::Running | RunState::Starting | RunState::Stopping => btn(
            gpui_kit::ElementId::Name(format!("local-row-stop-{sid}").into()),
            ButtonKind::Secondary,
            Some(IconName::Square),
            t(cx, "hub-power-stop"),
            cx,
            move |this, w, cx| {
                let players = LocalServers::get(cx).read(cx).runtime(&a1).map(|r| r.players.len()).unwrap_or(0);
                if players > 0 {
                    super::ask(this, LocalDialog::Power(a1.to_string(), LocalPower::Stop), w, cx);
                } else {
                    super::page::run_power(&a1, LocalPower::Stop, cx);
                }
            },
        )
        .into_any_element(),
        RunState::Crashed => btn(
            gpui_kit::ElementId::Name(format!("local-row-restart-{sid}").into()),
            ButtonKind::Secondary,
            Some(IconName::RotateCcw),
            t(cx, "hub-power-restart"),
            cx,
            move |_, _, cx| super::page::start(&a2, cx),
        )
        .into_any_element(),
        RunState::Installing => div().into_any_element(),
        _ => btn(
            gpui_kit::ElementId::Name(format!("local-row-start-{sid}").into()),
            ButtonKind::Primary,
            Some(IconName::Play),
            t(cx, "hub-power-start"),
            cx,
            move |_, _, cx| super::page::start(&a2, cx),
        )
        .into_any_element(),
    };
    let console_label = if state == RunState::Crashed { t(cx, "local-view-log") } else { t(cx, "hub-console") };
    let console_glyph = if state == RunState::Crashed { IconName::ScrollText } else { IconName::SquareTerminal };
    let version = format!("{} {}", s.config.kind.display_name(), s.config.game_version);
    let experimental = s.config.kind.is_experimental();
    div()
        .id(gpui_kit::ElementId::Name(format!("local-row-{sid}").into()))
        .flex()
        .items_center()
        .h(px(56.))
        .px(px(16.))
        .border_t_1()
        .border_color(c.border)
        .cursor_pointer()
        .hover(move |st| st.bg(c.surface2.opacity(0.5)))
        .on_click(cx.listener(move |this, _, _, cx| this.navigate(row_route.clone(), cx)))
        .child(
            div().flex().flex_1().min_w_0().items_center().gap(px(12.)).child(tile).child(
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
                            .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(s.config.name.clone()))
                            .child(meta_chip(Some(IconName::Box), version, c.muted, &c).h(px(20.)))
                            .when(experimental, |d| {
                                d.child(
                                    meta_chip(
                                        Some(IconName::FlaskConical),
                                        t(cx, "local-badge-experimental"),
                                        c.warning,
                                        &c,
                                    )
                                    .h(px(20.)),
                                )
                            }),
                    )
                    .child(div().text_size(px(12.)).text_color(c.muted).truncate().child(logic::short_dir(&s.dir))),
            ),
        )
        .child(status)
        .child(
            div()
                .w(px(COL_PLAYERS))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(c.muted)
                .child(icon(IconName::Users, 14., c.muted))
                .child(players_text),
        )
        .child(
            div()
                .w(px(COL_RAM))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().min_w(px(70.)).child(mem_text))
                .when(alive, |d| d.child(meter(frac, 56., usage_color(frac, &c), &c))),
        )
        .child(
            div()
                .w(px(COL_PORT))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_color(if conflict { c.warning } else { c.text })
                .child(s.config.port.to_string())
                .when(conflict, |d| d.child(icon(IconName::TriangleAlert, 13., c.warning))),
        )
        .child(
            div()
                .w(px(COL_ACTIONS))
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.))
                .child(primary)
                .child(btn(
                    gpui_kit::ElementId::Name(format!("local-row-console-{sid}").into()),
                    ButtonKind::Secondary,
                    Some(console_glyph),
                    console_label,
                    cx,
                    move |this, _, cx| this.navigate(route.clone(), cx),
                ))
                .child(row_more(&id, cx)),
        )
        .into_any_element()
}

fn row_more(id: &InstanceId, cx: &mut Context<HermesApp>) -> AnyElement {
    let sid = id.to_string();
    let el = crate::ui::widgets::icon_button(
        gpui_kit::ElementId::Name(format!("local-row-more-{sid}").into()),
        IconName::Ellipsis,
        30.,
        false,
        cx,
    );
    el.on_mouse_down(
        gpui_kit::MouseButton::Left,
        cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
            cx.stop_propagation();
            let tabs = [LocalTab::Properties, LocalTab::Worlds, LocalTab::Files, LocalTab::Settings];
            let content = LocalServers::get(cx)
                .read(cx)
                .find(&sid)
                .map(|s| s.config.kind.content())
                .unwrap_or(hermes_local_servers::ContentSupport { plugins: false, mods: false });
            let mut entries: Vec<MenuEntry> = tabs
                .iter()
                .map(|tab| {
                    let route = super::route(&sid, *tab);
                    MenuEntry::item(tab.icon(content), t(cx, tab.label_id(content)), move |this, _, cx| {
                        this.navigate(route.clone(), cx)
                    })
                })
                .collect();
            let (a, b, d, i) = (sid.clone(), sid.clone(), sid.clone(), sid.clone());
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::item(IconName::Image, t(cx, "local-change-icon"), move |this, w, cx| {
                super::open_icon_picker(this, super::IconTarget::Server(i.clone()), w, cx)
            }));
            entries.push(MenuEntry::item(IconName::Gamepad2, t(cx, "local-menu-create-instance"), move |_, _, cx| {
                super::settings::create_instance(&a, cx)
            }));
            entries.push(
                MenuEntry::item(IconName::PackageOpen, t(cx, "local-menu-export-mrpack"), move |_, _, cx| {
                    super::settings::export_mrpack(&b, cx)
                })
                .disabled(!content.mods),
            );
            entries.push(MenuEntry::Separator);
            entries.push(
                MenuEntry::item(IconName::Trash, t(cx, "local-delete"), move |this, w, cx| {
                    super::ask(this, LocalDialog::Delete(d.clone()), w, cx)
                })
                .danger(),
            );
            this.open_menu(ev.position, entries, cx);
        }),
    )
    .into_any_element()
}

/// Frame 57: "Run a server on this PC".
fn empty_card(cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let point = |glyph: IconName, title: &str, desc: &str, c: &Palette, cx: &mut Context<HermesApp>| {
        div()
            .flex()
            .items_start()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(28.))
                    .rounded(px(7.))
                    .bg(c.surface2)
                    .child(icon(glyph, 14., c.accent)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, title)))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, desc))),
            )
    };
    crate::ui::kit::card(&c)
        .flex_row()
        .gap(px(32.))
        .p(px(24.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .w(px(380.))
                .child(crate::ui::server_hub::tile(IconName::HardDriveDownload, 44., c.accent, c.accent_soft))
                .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-empty-title")))
                .child(div().text_color(c.muted).child(t(cx, "local-empty-desc")))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .pt(px(4.))
                        .child(btn(
                            "local-empty-create",
                            ButtonKind::Primary,
                            Some(IconName::Plus),
                            t(cx, "local-create"),
                            cx,
                            super::open_wizard,
                        ))
                        .child(btn(
                            "local-empty-import",
                            ButtonKind::Secondary,
                            Some(IconName::FolderInput),
                            t(cx, "local-import-existing"),
                            cx,
                            super::create::import_folder,
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .justify_center()
                .gap(px(14.))
                .child(point(IconName::Blocks, "local-empty-1", "local-empty-1-desc", &c, cx))
                .child(point(IconName::Coffee, "local-empty-2", "local-empty-2-desc", &c, cx))
                .child(point(IconName::SlidersHorizontal, "local-empty-3", "local-empty-3-desc", &c, cx)),
        )
        .into_any_element()
}

/// The "New local server" header button.
pub fn new_button(cx: &mut Context<HermesApp>) -> AnyElement {
    btn("local-new", ButtonKind::Secondary, Some(IconName::HardDriveDownload), t(cx, "local-new"), cx, |this, w, cx| {
        super::open_wizard(this, w, cx)
    })
    .into_any_element()
}
