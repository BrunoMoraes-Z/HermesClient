//! Console tab of a local server (frame 44) and its states: crashed with the log tail and the
//! probable cause (58), port in use with choices (59), EULA not accepted on an imported server
//! (60). The console itself is the shared [`crate::ui::server_hub::console`].

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, Window, div, px,
};

use super::LocalServerHandle;
use super::page::{LocalPage, PortChoice};
use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::services::server_hub::local::{LocalServers, RunState, Runtime, report_text};
use crate::services::server_hub::local_logic::{self as logic, CrashCause};
use crate::theme::{Palette, colors};
use crate::ui::kit::{activatable, check_box};
use crate::ui::server_hub::console::{self, ToolbarOpts};
use crate::ui::server_hub::{btn, btn_disabled, meter, sparkline, tile, uptime_label, usage_color};
use crate::ui::widgets::{ButtonKind, icon, keycap};

pub fn render(
    app: &mut HermesApp,
    p: &Entity<LocalPage>,
    server: &LocalServerHandle,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let _ = app;
    let c = colors(cx);
    let model = server.model.clone();
    let id = server.id.clone();
    let state = model.read(cx).state(&id);
    let pid = model.read(cx).runtime(&id).and_then(|r| r.pid);
    let live: (SharedString, gpui_kit::Hsla) = match state {
        RunState::Running | RunState::Starting => match pid {
            Some(pid) => (ta(cx, "local-live-pid", crate::args![("pid", pid.to_string())]), c.success),
            None => (t(cx, "local-live"), c.success),
        },
        RunState::Stopping => (t(cx, "hub-state-stopping"), c.warning),
        _ => (t(cx, "local-live-stopped"), c.muted),
    };
    let (dir, m2, id2) = (server.dir(cx), model.clone(), id.clone());
    let mock = server.mock(cx);
    let p_save = p.clone();
    let name = server.name(cx);
    let toolbar = console::toolbar(
        p,
        ToolbarOpts {
            ready: true,
            live,
            extra: vec![
                super::super::icon_btn(
                    "local-log-folder",
                    IconName::FolderOpen,
                    t(cx, "local-open-logs"),
                    cx,
                    move |_, _, cx| {
                        if !mock {
                            cx.open_with_system(&dir.join("logs"));
                        }
                    },
                )
                .into_any_element(),
            ],
            save: Some(Box::new(move |cx| save_log(&p_save, &name, cx))),
            clear: Some(Box::new(move |cx| {
                m2.update(cx, |m, cx| m.clear_log(&id2, cx));
            })),
        },
        window,
        cx,
    );
    let log = console::log_box(p, None, cx);
    let alive = state.is_alive();
    let input = console::input_row(p, (!alive).then(|| t(cx, "local-console-start-first")), cx);
    let footer = console::selection_footer(p, cx);

    let banner: Option<AnyElement> = match state {
        RunState::Crashed => Some(crash_banner(server, cx)),
        RunState::PortInUse => Some(port_banner(p, server, cx)),
        RunState::NeedsEula => Some(eula_banner(p, server, cx)),
        _ => None,
    };
    let side: Option<AnyElement> = match state {
        RunState::Crashed => Some(crash_column(server, cx)),
        RunState::PortInUse | RunState::NeedsEula => None,
        _ => Some(stats_column(server, cx)),
    };
    let crashed = state == RunState::Crashed;
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .gap(px(16.))
        .px(px(28.))
        .py(px(14.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(10.))
                .children(banner)
                .when(crashed, |d| d.child(tail_header(server, cx)))
                .when(!crashed, |d| d.child(toolbar))
                .child(log)
                .children(footer)
                .when(alive, |d| d.child(input)),
        )
        .children(side)
        .into_any_element()
}

/// "Save log": the visible console to a text file.
fn save_log(p: &Entity<LocalPage>, name: &str, cx: &mut App) {
    if LocalServers::get(cx).read(cx).mock {
        super::super::toast_info(hermes_core::Message::new("toast-mock-action"), cx);
        return;
    }
    let text = p.read(cx).con.all_text();
    let file = format!("{}-console.log", name.replace(['/', '\\', ':'], "-"));
    cx.spawn(async move |_| {
        if let Some(f) = rfd::AsyncFileDialog::new().set_file_name(file).save_file().await
            && let Err(e) = std::fs::write(f.path(), text)
        {
            tracing::warn!("could not save the console log: {e}");
        }
    })
    .detach();
}

fn card(c: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(12.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
}

fn stat_head(glyph: IconName, title: SharedString, value: SharedString, c: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(icon(glyph, 14., c.muted))
        .child(div().flex_1().text_color(c.muted).child(title))
        .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child(value))
}

fn foot(text: SharedString, c: &Palette) -> Div {
    div().text_size(px(11.)).text_color(c.muted).child(text)
}

/// CPU, memory, TPS, players, uptime (frame 44).
fn stats_column(server: &LocalServerHandle, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let m = server.model.read(cx);
    let Some(vm) = m.server(&server.id).cloned() else { return div().into_any_element() };
    let empty = Runtime::default();
    let rt = m.runtime(&server.id).unwrap_or(&empty);
    let i18n = cx.global::<I18n>();
    let alive = m.state(&server.id).is_alive();
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let cpu_now = rt.cpu.last().unwrap_or(0.);
    let cpu_vals: Vec<f32> = rt.cpu.values().collect();
    let mem_vals: Vec<f32> = rt.mem.values().collect();
    let gb = |b: f64| format!("{} GB", i18n.number(b / (1024. * 1024. * 1024.), 1));
    let xmx = f64::from(vm.config.java.max_memory_mb) * 1024. * 1024.;
    let mem_frac = logic_fraction(rt.mem_bytes as f64, xmx);
    let cpu_value: SharedString =
        if alive { format!("{} %", i18n.number(f64::from(cpu_now), 0)).into() } else { "—".into() };
    let cpu_footer = ta(
        cx,
        "local-stat-cpu-of",
        crate::args![
            ("limit", (threads * 100) as i64),
            ("threads", threads as i64),
            ("peak", i18n.number(f64::from(rt.cpu_peak), 0))
        ],
    );
    let mem_value: SharedString = if alive { gb(rt.mem_bytes as f64).into() } else { "—".into() };
    let mem_footer = ta(cx, "local-stat-mem-of", crate::args![("limit", gb(xmx))]);
    let tps_supported = logic::has_tps_command(vm.config.kind);
    let (tps_value, tps_footer): (SharedString, SharedString) = match (rt.tps, alive) {
        (Some(v), true) => (i18n.number(f64::from(v), 1).into(), t(cx, "local-stat-tps-desc")),
        (_, true) if tps_supported => ("…".into(), t(cx, "local-stat-tps-wait")),
        _ if tps_supported => ("—".into(), t(cx, "local-stat-tps-desc")),
        _ => ("—".into(), ta(cx, "local-stat-tps-unsupported", crate::args![("kind", vm.config.kind.display_name())])),
    };
    let max = vm.max_players.unwrap_or(20);
    let players = rt.players.clone();
    let uptime = rt.uptime().map(|d| d.as_millis() as u64).unwrap_or(0);
    let auto = if vm.prefs.auto_restart { t(cx, "local-on") } else { t(cx, "local-off") };
    let cpu_max = (threads * 100) as f32 / 4.;
    let player_rows = players.iter().take(8).enumerate().map(|(i, n)| {
        let shades = [c.warning, c.accent, c.success, c.danger];
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().size(px(14.)).rounded(px(3.)).bg(shades[i % shades.len()].opacity(0.8)))
            .child(div().flex_1().truncate().child(n.clone()))
    });
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(290.))
        .gap(px(10.))
        .child(
            card(&c)
                .child(stat_head(IconName::Cpu, t(cx, "local-stat-cpu"), cpu_value, &c))
                .child(div().h(px(26.)).child(sparkline(cpu_vals, cpu_max, c.accent)))
                .child(foot(cpu_footer, &c)),
        )
        .child(
            card(&c)
                .child(stat_head(IconName::MemoryStick, t(cx, "hub-stat-memory"), mem_value, &c))
                .child(div().h(px(26.)).child(sparkline(mem_vals, xmx as f32, usage_color(mem_frac, &c))))
                .child(foot(mem_footer, &c)),
        )
        .child(
            card(&c)
                .child(stat_head(IconName::Gauge, t(cx, "local-stat-tps"), tps_value, &c))
                .child(foot(tps_footer, &c)),
        )
        .child(
            card(&c)
                .child(stat_head(
                    IconName::Users,
                    t(cx, "local-stat-players"),
                    if alive { format!("{}/{max}", players.len()).into() } else { "—".into() },
                    &c,
                ))
                .children(player_rows),
        )
        .child(
            card(&c)
                .child(stat_head(
                    IconName::Timer,
                    t(cx, "hub-stat-uptime"),
                    if uptime > 0 { uptime_label(uptime, cx) } else { "—".into() },
                    &c,
                ))
                .child(foot(ta(cx, "local-stat-auto-restart", crate::args![("state", auto.to_string())]), &c)),
        )
        .into_any_element()
}

fn logic_fraction(used: f64, limit: f64) -> f32 {
    crate::services::server_hub::logic::usage_fraction(used, limit).unwrap_or(0.)
}

// ---------------------------------------------------------------------------
// Crashed (frame 58)

fn crash_banner(server: &LocalServerHandle, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let m = server.model.read(cx);
    let empty = Runtime::default();
    let rt = m.runtime(&server.id).unwrap_or(&empty);
    let code = rt.exit.as_ref().map(|e| e.code).unwrap_or(1);
    let attempts = rt.restarts.len();
    let text = if rt.restart_paused {
        ta(cx, "local-crash-paused", crate::args![("code", code), ("attempts", attempts as i64)])
    } else {
        ta(cx, "local-crash-text", crate::args![("code", code)])
    };
    let cause = rt.cause.clone();
    let id = server.id.clone();
    let dir = server.dir(cx);
    let cause_row = cause.map(|cause| {
        let (title_id, desc_id) = cause.ids();
        let title = match &cause {
            CrashCause::Plugin(name) => ta(cx, title_id, crate::args![("name", name.clone())]),
            _ => t(cx, title_id),
        };
        let kind = server.kind(cx).map(|k| k.display_name()).unwrap_or_default();
        let desc = ta(cx, desc_id, crate::args![("kind", kind)]);
        let action: Option<AnyElement> = match &cause {
            CrashCause::Plugin(name) => {
                let (name, id) = (name.clone(), id.clone());
                Some(
                    btn(
                        "local-start-without",
                        ButtonKind::Primary,
                        Some(IconName::Play),
                        ta(cx, "local-start-without", crate::args![("name", name.clone())]),
                        cx,
                        move |_, _, cx| {
                            LocalServers::get(cx).update(cx, |m, cx| m.start_without_plugin(&id, &name, cx));
                        },
                    )
                    .into_any_element(),
                )
            }
            CrashCause::OutOfMemory => {
                let route = super::route(server.id.as_str(), super::LocalTab::Settings);
                Some(
                    btn(
                        "local-cause-memory-fix",
                        ButtonKind::Primary,
                        Some(IconName::MemoryStick),
                        t(cx, "local-cause-memory-action"),
                        cx,
                        move |this, _, cx| this.replace_route(route.clone(), cx),
                    )
                    .into_any_element(),
                )
            }
            _ => None,
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(16.))
            .py(px(12.))
            .border_t_1()
            .border_color(c.danger.opacity(0.35))
            .bg(c.surface)
            .child(icon(IconName::SearchCheck, 16., c.accent))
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
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(
                                super::super::meta_chip(None, t(cx, "local-cause-detected"), c.muted, &c).h(px(20.)),
                            ),
                    )
                    .child(div().text_size(px(12.)).text_color(c.muted).child(desc)),
            )
            .children(action)
    });
    let _ = dir;
    div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(px(12.))
        .border_1()
        .border_color(c.danger.opacity(0.6))
        .bg(c.danger_soft)
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .px(px(16.))
                .py(px(14.))
                .child(icon(IconName::CircleX, 20., c.danger))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t(cx, "local-crash-title")),
                        )
                        .child(div().text_size(px(12.)).text_color(c.muted).child(text)),
                ),
        )
        .children(cause_row)
        .into_any_element()
}

/// "Last lines before stopping" + "View full log" / "Copy report".
fn tail_header(server: &LocalServerHandle, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let dir = server.dir(cx);
    let mock = server.mock(cx);
    let (m, id) = (server.model.clone(), server.id.clone());
    let name = server.name(cx);
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(t(cx, "local-crash-tail")))
        .child(btn(
            "local-full-log",
            ButtonKind::Ghost,
            Some(IconName::ScrollText),
            t(cx, "local-full-log"),
            cx,
            move |_, _, cx| {
                if !mock {
                    cx.open_with_system(&dir.join("logs").join("latest.log"));
                }
            },
        ))
        .child(btn(
            "local-copy-report",
            ButtonKind::Ghost,
            Some(IconName::Copy),
            t(cx, "local-copy-report"),
            cx,
            move |_, _, cx| {
                let text = m.read(cx).runtime(&id).map(|r| report_text(r, &name)).unwrap_or_default();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            },
        ))
        .text_color(c.text)
        .into_any_element()
}

fn crash_column(server: &LocalServerHandle, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let m = server.model.read(cx);
    let empty = Runtime::default();
    let rt = m.runtime(&server.id).unwrap_or(&empty);
    let xmx = server.config(cx).map(|c| f64::from(c.java.max_memory_mb) * 1024. * 1024.).unwrap_or(0.);
    let i18n = cx.global::<I18n>();
    let gb = |b: f64| format!("{} GB", i18n.number(b / (1024. * 1024. * 1024.), 1));
    let attempts = rt.restarts.len();
    let clock = |at: std::time::Instant| {
        let ago = at.elapsed();
        let now = time::OffsetDateTime::now_utc()
            .to_offset(time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC));
        let t = now - time::Duration::seconds(ago.as_secs() as i64);
        format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second())
    };
    let times = rt.restarts.iter().map(|t| clock(*t)).collect::<Vec<_>>().join(" · ");
    let oom = rt.cause == Some(CrashCause::OutOfMemory);
    let mem_note = if oom { t(cx, "local-crash-mem-oom") } else { t(cx, "local-crash-mem-ok") };
    let dir = server.dir(cx);
    let mock = server.mock(cx);
    let plugins = server.kind(cx).is_some_and(|k| k.content().plugins);
    let id = server.id.to_string();
    let link = |id: &'static str,
                glyph: IconName,
                label: SharedString,
                cx: &mut Context<HermesApp>,
                f: crate::ui::server_hub::Action| {
        activatable(
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(c.accent)
                .cursor_pointer()
                .hover(move |s| s.text_color(c.accent_hover))
                .child(icon(glyph, 14., c.accent))
                .child(label),
            cx,
            move |this, w, cx| f(this, w, cx),
        )
    };
    let props = super::route(&id, super::LocalTab::Settings);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(290.))
        .gap(px(10.))
        .child(
            card(&c)
                .child(stat_head(IconName::Activity, t(cx, "local-crash-state"), t(cx, "local-state-stopped"), &c))
                .child(foot(t(cx, "local-crash-no-process"), &c)),
        )
        .child(
            card(&c)
                .child(stat_head(
                    IconName::Clock,
                    t(cx, "local-crash-attempts"),
                    ta(
                        cx,
                        "local-crash-attempts-of",
                        crate::args![("count", attempts as i64), ("max", logic::MAX_AUTO_RESTARTS as i64)],
                    ),
                    &c,
                ))
                .when(!times.is_empty(), |d| d.child(foot(times.into(), &c))),
        )
        .child(
            card(&c)
                .child(stat_head(
                    IconName::MemoryStick,
                    t(cx, "local-crash-mem"),
                    gb(rt.last_mem_bytes as f64).into(),
                    &c,
                ))
                .child(foot(
                    ta(cx, "local-crash-mem-of", crate::args![("limit", gb(xmx)), ("note", mem_note.to_string())]),
                    &c,
                )),
        )
        .child(
            card(&c)
                .gap(px(8.))
                .child(div().font_weight(FontWeight::MEDIUM).child(t(cx, "local-crash-other")))
                .child(link(
                    "local-crash-settings",
                    IconName::Settings,
                    t(cx, "local-crash-open-settings"),
                    cx,
                    Box::new(move |this, _, cx| this.replace_route(props.clone(), cx)),
                ))
                .when(plugins, |d| {
                    let dir = dir.clone();
                    d.child(link(
                        "local-crash-plugins",
                        IconName::FolderOpen,
                        t(cx, "local-crash-open-plugins"),
                        cx,
                        Box::new(move |_, _, cx| {
                            if !mock {
                                cx.open_with_system(&dir.join("plugins"));
                            }
                        }),
                    ))
                })
                .child({
                    let dir = dir.clone();
                    link(
                        "local-crash-reports",
                        IconName::FileText,
                        t(cx, "local-crash-open-reports"),
                        cx,
                        Box::new(move |_, _, cx| {
                            if !mock {
                                cx.open_with_system(&dir.join("crash-reports"));
                            }
                        }),
                    )
                }),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Port in use (frame 59)

#[allow(clippy::too_many_arguments)]
fn choice_card(
    id: &'static str,
    title: SharedString,
    badge: Option<SharedString>,
    desc: SharedString,
    active: bool,
    enabled: bool,
    p: &Entity<LocalPage>,
    choice: PortChoice,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let p = p.clone();
    let el = div()
        .id(id)
        .flex()
        .items_start()
        .gap(px(10.))
        .flex_1()
        .min_w_0()
        .p(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(if active { c.accent } else { c.border })
        .bg(if active { c.accent_soft } else { c.surface })
        .when(enabled, |d| d.cursor_pointer())
        .when(!enabled, |d| d.opacity(0.5))
        .child(div().pt(px(2.)).child(crate::ui::kit::radio_dot(active, &c)))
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
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .when_some(badge, |d, b| d.child(crate::ui::kit::pill(b, c.success, c.success_soft))),
                )
                .child(div().text_size(px(12.)).text_color(c.muted).child(desc)),
        );
    if !enabled {
        return el.into_any_element();
    }
    activatable(el, cx, move |_, _, cx| {
        p.update(cx, |p, cx| {
            p.port_choice = choice;
            cx.notify();
        })
    })
    .into_any_element()
}

fn port_banner(p: &Entity<LocalPage>, server: &LocalServerHandle, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let m = server.model.read(cx);
    let Some(conflict) = m.runtime(&server.id).and_then(|r| r.port_conflict.clone()) else {
        return div().into_any_element();
    };
    let (choice, remember) = (p.read(cx).port_choice, p.read(cx).remember_free_port);
    let suggested = conflict.suggested;
    let other = conflict.used_by.clone();
    let other_players = other.as_ref().and_then(|o| m.runtime(&o.0)).map(|r| r.players.len()).unwrap_or(0);
    let used_by: SharedString = match &other {
        Some((_, name, pid)) => ta(
            cx,
            "local-port-used-by",
            crate::args![("name", name.clone()), ("pid", pid.map(|p| p.to_string()).unwrap_or_default())],
        ),
        None => t(cx, "local-port-used-by-other"),
    };
    let choice = if other.is_none() && choice == PortChoice::StopOther { PortChoice::UseSuggested } else { choice };
    let typed = p.read(cx).port_input.read(cx).value().to_string();
    let custom_port = logic::parse_port(&typed);
    let target_port = match choice {
        PortChoice::UseSuggested => suggested,
        PortChoice::Custom => custom_port,
        PortChoice::StopOther => Some(conflict.port),
    };
    let cards = div()
        .flex()
        .gap(px(10.))
        .child(choice_card(
            "local-port-use",
            match suggested {
                Some(s) => ta(cx, "local-port-use", crate::args![("port", s.to_string())]),
                None => t(cx, "local-port-none-free"),
            },
            suggested.map(|_| t(cx, "local-recommended")),
            ta(cx, "local-port-use-desc", crate::args![("port", suggested.unwrap_or(conflict.port).to_string())]),
            choice == PortChoice::UseSuggested,
            suggested.is_some(),
            p,
            PortChoice::UseSuggested,
            cx,
        ))
        .child(choice_card(
            "local-port-stop-other",
            match &other {
                Some((_, name, _)) => ta(cx, "local-port-stop-other", crate::args![("name", name.clone())]),
                None => t(cx, "local-port-stop-other-unknown"),
            },
            None,
            ta(
                cx,
                "local-port-stop-other-desc",
                crate::args![("count", other_players as i64), ("port", conflict.port.to_string())],
            ),
            choice == PortChoice::StopOther,
            other.is_some(),
            p,
            PortChoice::StopOther,
            cx,
        ))
        .child(choice_card(
            "local-port-custom",
            t(cx, "local-port-custom"),
            None,
            t(cx, "local-port-custom-desc"),
            choice == PortChoice::Custom,
            true,
            p,
            PortChoice::Custom,
            cx,
        ));
    let p_rem = p.clone();
    let remember_el = activatable(
        div()
            .id("local-port-remember")
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .child(check_box(remember, &c))
            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "local-port-remember"))),
        cx,
        move |_, _, cx| {
            p_rem.update(cx, |p, cx| {
                p.remember_free_port = !p.remember_free_port;
                cx.notify();
            })
        },
    );
    let id = server.id.clone();
    let other_id = other.as_ref().map(|o| o.0.clone());
    let go_label = match (choice, target_port) {
        (PortChoice::StopOther, _) => t(cx, "local-port-stop-and-start"),
        (_, Some(port)) => ta(cx, "local-port-use-and-start", crate::args![("port", port.to_string())]),
        (_, None) => t(cx, "hub-power-start"),
    };
    let go: AnyElement = if target_port.is_some() {
        btn("local-port-go", ButtonKind::Primary, Some(IconName::Play), go_label, cx, move |_, _, cx| {
            let m = LocalServers::get(cx);
            if remember {
                m.update(cx, |m, cx| m.update_prefs(&id, |p| p.auto_free_port = true, cx));
            }
            match (choice, target_port, other_id.clone()) {
                (PortChoice::StopOther, _, Some(other)) => {
                    m.update(cx, |m, cx| {
                        m.stop(&other, cx);
                        m.dismiss_issue(&id, cx);
                    });
                }
                (_, Some(port), _) => m.update(cx, |m, cx| m.change_port_and_start(&id, port, cx)),
                _ => {}
            }
        })
        .child(keycap("Enter", &c))
        .into_any_element()
    } else {
        btn_disabled("local-port-go", Some(IconName::Play), go_label, cx).into_any_element()
    };
    let id2 = server.id.clone();
    let input = p.read(cx).port_input.clone();
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(12.))
        .p(px(16.))
        .rounded(px(12.))
        .border_1()
        .border_color(c.danger.opacity(0.6))
        .bg(c.surface)
        .child(
            div().flex().items_center().gap(px(12.)).child(tile(IconName::Unplug, 36., c.danger, c.danger_soft)).child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(ta(
                        cx,
                        "local-port-title",
                        crate::args![("port", conflict.port.to_string())],
                    )))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(used_by)),
            ),
        )
        .child(cards)
        .when(choice == PortChoice::Custom, |d| {
            d.child(div().w(px(220.)).child(Input::new(&input).prefix(icon(IconName::Hash, 14., c.muted))))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(remember_el)
                .child(div().flex_1())
                .child(btn("local-port-later", ButtonKind::Ghost, None, t(cx, "local-not-now"), cx, move |_, _, cx| {
                    LocalServers::get(cx).update(cx, |m, cx| m.dismiss_issue(&id2, cx));
                }))
                .child(go),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// EULA (frame 60)

fn eula_banner(p: &Entity<LocalPage>, server: &LocalServerHandle, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let checked = p.read(cx).eula_checked;
    let p2 = p.clone();
    let check = activatable(
        div()
            .id("local-eula-check")
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .h(px(38.))
            .rounded(px(8.))
            .bg(c.bg)
            .border_1()
            .border_color(if checked { c.accent } else { c.border })
            .cursor_pointer()
            .child(check_box(checked, &c))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-eula-accept")))
            .child(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "local-eula-writes"))),
        cx,
        move |_, _, cx| {
            p2.update(cx, |p, cx| {
                p.eula_checked = !p.eula_checked;
                cx.notify();
            })
        },
    );
    let id = server.id.clone();
    let go: AnyElement = if checked {
        btn(
            "local-eula-go",
            ButtonKind::Primary,
            Some(IconName::Play),
            t(cx, "local-eula-accept-start"),
            cx,
            move |_, _, cx| {
                let m = LocalServers::get(cx);
                match m.update(cx, |m, cx| m.accept_eula(&id, cx)) {
                    Ok(()) => m.update(cx, |m, cx| m.start(&id, cx)),
                    Err(e) => crate::services::server_hub::local::toast_error(&e, cx),
                }
            },
        )
        .into_any_element()
    } else {
        btn_disabled("local-eula-go", Some(IconName::Play), t(cx, "local-eula-accept-start"), cx).into_any_element()
    };
    div()
        .flex()
        .items_center()
        .flex_none()
        .gap(px(16.))
        .p(px(18.))
        .rounded(px(12.))
        .border_1()
        .border_color(c.warning.opacity(0.6))
        .bg(c.surface)
        .child(tile(IconName::ScrollText, 44., c.warning, c.warning_soft))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(6.))
                .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-eula-title")))
                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "local-eula-text")))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(activatable(
                            div()
                                .id("local-eula-read")
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_color(c.accent)
                                .cursor_pointer()
                                .child(icon(IconName::ExternalLink, 14., c.accent))
                                .child(t(cx, "local-eula-read")),
                            cx,
                            |_, _, cx| cx.open_url(hermes_local_servers::eula::EULA_URL),
                        ))
                        .child(div().text_size(px(12.)).text_color(c.subtle).child("aka.ms/MinecraftEULA")),
                )
                .child(div().flex().child(check)),
        )
        .child(div().flex().flex_col().items_end().gap(px(6.)).child(go).when(!checked, |d| {
            d.child(div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "local-eula-check-first")))
        }))
        .into_any_element()
}

/// Memory bar used by the Hub rows.
pub fn mem_meter(used: u64, limit_mb: u32, c: &Palette) -> Div {
    let frac = logic_fraction(used as f64, f64::from(limit_mb) * 1024. * 1024.);
    meter(frac, 56., usage_color(frac, c), c)
}
