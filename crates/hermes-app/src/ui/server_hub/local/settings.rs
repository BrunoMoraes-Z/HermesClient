//! Settings tab of a local server (frame 55) and the delete confirmation (56): name, icon,
//! folder; version; Java, memory and JVM arguments (Aikar preset); behaviour (auto-restart,
//! what happens when Hermes closes, stop warning, free port); advanced isolation; export and
//! delete. Also the "…" menu actions: export `.zip` / `.mrpack`, create an instance to play.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use hermes_core::instance::JavaMode;
use hermes_core::{InstanceId, Message};
use hermes_local_servers::ServerIsolation;

use super::LocalServerHandle;
use super::page::LocalPage;
use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::services::server_hub::local::{LocalServers, OnClose, toast_error};
use crate::services::server_hub::local_logic as logic;
use crate::services::{AppModels, JobRequest};
use crate::theme::{Palette, colors};
use crate::ui::kit::{activatable, dropdown_menu, dropdown_trigger, float, stepper};
use crate::ui::server_hub::{btn, btn_disabled};
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, icon, keycap};

/// Edits a server preference from a switch.
type PrefEdit = Box<dyn Fn(&mut crate::services::server_hub::local::ServerPrefs, bool)>;

const SECTIONS: [(&str, IconName); 5] = [
    ("local-settings-general", IconName::SlidersHorizontal),
    ("local-settings-version", IconName::Box),
    ("local-settings-java", IconName::Coffee),
    ("local-settings-behavior", IconName::Activity),
    ("local-settings-danger", IconName::TriangleAlert),
];

fn group(title: SharedString, glyph: IconName, danger: bool, c: &Palette) -> Div {
    let fg = if danger { c.danger } else { c.text };
    div().flex().flex_col().gap(px(10.)).child(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(fg)
            .child(icon(glyph, 15., if danger { c.danger } else { c.muted }))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title)),
    )
}

fn rows(danger: bool, c: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(12.))
        .bg(c.surface)
        .border_1()
        .border_color(if danger { c.danger.opacity(0.6) } else { c.border })
        .overflow_hidden()
}

fn row(title: SharedString, desc: Option<SharedString>, control: impl IntoElement, first: bool, c: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .px(px(16.))
        .py(px(12.))
        .when(!first, |d| d.border_t_1().border_color(c.border))
        .child(
            div()
                .flex()
                .flex_col()
                .w(px(340.))
                .flex_none()
                .gap(px(2.))
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .when_some(desc, |d, s| d.child(div().text_size(px(12.)).text_color(c.muted).child(s))),
        )
        .child(div().flex().flex_1().min_w_0().items_center().child(control))
}

/// Total RAM of this PC in GB (memory slider), when known.
fn total_ram_gb() -> Option<u32> {
    #[cfg(windows)]
    {
        // SAFETY: plain FFI call filling a struct we own.
        unsafe {
            use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
            let mut st: MEMORYSTATUSEX = std::mem::zeroed();
            st.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut st) != 0 {
                return Some((st.ullTotalPhys / (1024 * 1024 * 1024)) as u32);
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn ram_gb() -> Option<u32> {
    total_ram_gb()
}

pub fn render(
    app: &mut HermesApp,
    p: &Entity<LocalPage>,
    server: &LocalServerHandle,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let _ = (app, window);
    let c = colors(cx);
    let (vm, running, mock) = {
        let m = server.model.read(cx);
        let Some(vm) = m.server(&server.id).cloned() else { return div().into_any_element() };
        (vm, m.state(&server.id).is_alive(), m.mock)
    };
    let id = server.id.clone();
    let (section, scroll, open, name_input, jvm_input, java_path_input) = {
        let p = p.read(cx);
        (
            p.settings_section,
            p.settings_scroll.clone(),
            p.open_dropdown,
            p.name_input.clone(),
            p.jvm_input.clone(),
            p.java_path_input.clone(),
        )
    };

    // Side navigation.
    let nav = div().flex().flex_col().gap(px(2.)).w(px(220.)).flex_none().children(SECTIONS.iter().enumerate().map(
        |(i, (label, glyph))| {
            let active = i == section;
            let (p, scroll) = (p.clone(), scroll.clone());
            activatable(
                div()
                    .id(("local-settings-nav", i))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(34.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .when(active, |d| d.bg(c.accent_soft).text_color(c.text).font_weight(FontWeight::SEMIBOLD))
                    .when(!active, |d| d.text_color(c.muted).hover(move |s| s.bg(c.surface2)))
                    .cursor_pointer()
                    .child(icon(*glyph, 15., if active { c.accent } else { c.muted }))
                    .child(t(cx, label)),
                cx,
                move |_, _, cx| {
                    scroll.scroll_to_item(i);
                    p.update(cx, |p, cx| {
                        p.settings_section = i;
                        cx.notify();
                    });
                },
            )
        },
    ));

    // General.
    let icon_id = id.to_string();
    let dir = vm.dir.clone();
    let general = group(t(cx, "local-settings-general"), IconName::SlidersHorizontal, false, &c).child(
        rows(false, &c)
            .child(row(
                t(cx, "local-settings-name"),
                Some(t(cx, "local-settings-name-desc")),
                div().flex_1().child(Input::new(&name_input)),
                true,
                &c,
            ))
            .child(row(
                t(cx, "local-settings-icon"),
                Some("server-icon.png 64×64".into()),
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(super::icon::server_tile(&vm, 40., cx))
                    .child(btn(
                        "local-settings-icon-btn",
                        ButtonKind::Secondary,
                        Some(IconName::Image),
                        t(cx, "local-change-icon"),
                        cx,
                        move |this, w, cx| {
                            super::open_icon_picker(this, super::IconTarget::Server(icon_id.clone()), w, cx)
                        },
                    ))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "local-settings-icon-note"))),
                false,
                &c,
            ))
            .child(row(
                t(cx, "local-settings-folder"),
                Some(vm.dir.display().to_string().into()),
                btn(
                    "local-settings-open-folder",
                    ButtonKind::Secondary,
                    Some(IconName::FolderOpen),
                    t(cx, "local-open-folder"),
                    cx,
                    move |_, _, cx| {
                        if !mock {
                            cx.open_with_system(&dir);
                        }
                    },
                ),
                false,
                &c,
            )),
    );

    // Version.
    let installed = {
        let off = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
        let d = vm.config.created_at.to_offset(off).date();
        match cx.global::<I18n>().locale() {
            hermes_core::Locale::PtBr => format!("{:02}/{:02}/{}", d.day(), u8::from(d.month()), d.year()),
            hermes_core::Locale::EnUs => format!("{:02}/{:02}/{}", u8::from(d.month()), d.day(), d.year()),
        }
    };
    let build_line = match &vm.config.build {
        Some(b) => ta(cx, "local-settings-build", crate::args![("build", b.clone()), ("date", installed)]),
        None => ta(cx, "local-settings-installed", crate::args![("date", installed)]),
    };
    let version = group(t(cx, "local-settings-version"), IconName::Box, false, &c).child(
        rows(false, &c).child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .px(px(16.))
                .py(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .child(div().font_weight(FontWeight::MEDIUM).child(format!(
                                    "{} {}",
                                    vm.config.kind.display_name(),
                                    vm.config.game_version
                                )))
                                .child(div().text_size(px(12.)).text_color(c.muted).child(build_line)),
                        )
                        .when(vm.config.kind.is_experimental(), |d| {
                            d.child(crate::ui::kit::pill(t(cx, "local-badge-experimental"), c.warning, c.warning_soft))
                        }),
                )
                .child(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "local-settings-version-note"))),
        ),
    );

    // Java and memory.
    let java = &vm.config.java;
    let mode_ids = [
        (JavaMode::Auto, "local-java-auto-long"),
        (JavaMode::Managed, "local-java-managed-long"),
        (JavaMode::Path, "local-java-custom-long"),
    ];
    let mode_label = mode_ids.iter().find(|(m, _)| *m == java.mode).map(|(_, l)| t(cx, l)).unwrap_or_default();
    let java_open = open == Some("java");
    let p_java = p.clone();
    let java_dropdown = div()
        .relative()
        .flex_1()
        .child(dropdown_trigger(
            "local-java-mode",
            Some(IconName::Coffee),
            mode_label,
            java_open,
            cx,
            move |_, _, cx| {
                p_java.update(cx, |p, cx| {
                    p.open_dropdown = if p.open_dropdown == Some("java") { None } else { Some("java") };
                    cx.notify();
                })
            },
        ))
        .when(java_open, |d| {
            let p = p.clone();
            d.child(float(dropdown_menu(
                "local-java-mode-menu",
                mode_ids.iter().map(|(m, l)| (t(cx, l), *m == java.mode)).collect(),
                cx,
                move |_, i, _, cx| {
                    let mode = mode_ids[i].0;
                    p.update(cx, |p, cx| {
                        p.open_dropdown = None;
                        p.edit_java(cx, |j| j.mode = mode);
                    })
                },
            )))
        });
    let ram = total_ram_gb();
    let max_gb = logic::memory_slider_max_gb(ram).max(java.max_memory_mb.div_ceil(1024));
    let mem_gb = f64::from(java.max_memory_mb) / 1024.;
    let p_mem = p.clone();
    let mem_label =
        format!("{} GB", cx.global::<I18n>().number(mem_gb, if java.max_memory_mb % 1024 == 0 { 0 } else { 1 }));
    let mem_stepper = stepper("local-mem", mem_label.into(), cx, move |_, d, _, cx| {
        p_mem.update(cx, |p, cx| {
            p.edit_java(cx, |j| {
                let step = 512;
                let next = (j.max_memory_mb as i64 + i64::from(d) * step).clamp(512, i64::from(max_gb) * 1024) as u32;
                j.max_memory_mb = next;
                j.min_memory_mb = j.min_memory_mb.min(next);
            })
        })
    });
    let jvm_text = jvm_input.read(cx).value().to_string();
    let parsed = logic::split_args(&jvm_text);
    let unsafe_count = {
        let dir = vm.dir.clone();
        hermes_java::sanitize_jvm_args(&parsed, &dir).removed.len()
    };
    let p_aikar = p.clone();
    let max_mb = java.max_memory_mb;
    let jvm = div().flex().flex_col().flex_1().gap(px(6.)).child(Input::new(&jvm_input)).child(
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .text_size(px(12.))
            .child(if unsafe_count == 0 {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(c.success)
                    .child(icon(IconName::CircleCheck, 13., c.success))
                    .child(ta(cx, "local-jvm-valid", crate::args![("count", parsed.len() as i64)]))
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(c.warning)
                    .child(icon(IconName::TriangleAlert, 13., c.warning))
                    .child(ta(cx, "local-jvm-removed", crate::args![("count", unsafe_count as i64)]))
            })
            .child(activatable(
                div()
                    .id("local-aikar")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(c.accent)
                    .cursor_pointer()
                    .child(icon(IconName::Sparkles, 13., c.accent))
                    .child(t(cx, "local-jvm-aikar")),
                cx,
                move |_, w, cx| {
                    let flags = logic::aikar_flags(max_mb);
                    let text = flags.join(" ");
                    p_aikar.update(cx, |p, cx| {
                        p.jvm_input.update(cx, |i, cx| i.set_value(text, w, cx));
                        p.edit_java(cx, |j| j.extra_args = flags);
                    })
                },
            )),
    );
    let java_rows = rows(false, &c)
        .child(row(
            t(cx, "local-settings-java-mode"),
            Some(t(cx, "local-settings-java-mode-desc")),
            java_dropdown,
            true,
            &c,
        ))
        .when(java.mode == JavaMode::Path, |d| {
            d.child(row(
                t(cx, "local-settings-java-path"),
                None,
                div().flex_1().child(Input::new(&java_path_input)),
                false,
                &c,
            ))
        })
        .child(row(
            t(cx, "local-settings-memory"),
            Some(match ram {
                Some(gb) => ta(cx, "local-settings-memory-desc", crate::args![("total", i64::from(gb))]),
                None => t(cx, "local-settings-memory-desc-unknown"),
            }),
            mem_stepper,
            false,
            &c,
        ))
        .child(row(t(cx, "local-settings-jvm"), Some(t(cx, "local-settings-jvm-desc")), jvm, false, &c));
    let java_group = group(t(cx, "local-settings-java"), IconName::Coffee, false, &c).child(java_rows);

    // Behaviour.
    let prefs = vm.prefs.clone();
    let switch = |sid: &'static str, on: bool, f: PrefEdit, id: InstanceId| {
        toggle_switch(sid).checked(on).on_click(move |v, _, cx| {
            let v = *v;
            LocalServers::get(cx).update(cx, |m, cx| m.update_prefs(&id, |p| f(p, v), cx));
        })
    };
    let on_close_open = open == Some("on-close");
    let on_close_items = [(OnClose::KeepRunning, "local-on-close-keep"), (OnClose::Stop, "local-on-close-stop")];
    let p_oc = p.clone();
    let on_close_id = id.clone();
    let on_close = div()
        .relative()
        .w(px(300.))
        .child(dropdown_trigger(
            "local-on-close",
            None,
            on_close_items.iter().find(|(v, _)| *v == prefs.on_close).map(|(_, l)| t(cx, l)).unwrap_or_default(),
            on_close_open,
            cx,
            move |_, _, cx| {
                p_oc.update(cx, |p, cx| {
                    p.open_dropdown = if p.open_dropdown == Some("on-close") { None } else { Some("on-close") };
                    cx.notify();
                })
            },
        ))
        .when(on_close_open, |d| {
            let p = p.clone();
            d.child(float(dropdown_menu(
                "local-on-close-menu",
                on_close_items.iter().map(|(v, l)| (t(cx, l), *v == prefs.on_close)).collect(),
                cx,
                move |_, i, _, cx| {
                    let v = on_close_items[i].0;
                    LocalServers::get(cx).update(cx, |m, cx| m.update_prefs(&on_close_id, |p| p.on_close = v, cx));
                    p.update(cx, |p, cx| {
                        p.open_dropdown = None;
                        cx.notify();
                    });
                },
            )))
        });
    let warn_id = id.clone();
    let warn_secs = prefs.stop_warning_secs;
    let warn = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(switch(
            "local-stop-warning",
            warn_secs > 0,
            Box::new(|p, v| p.stop_warning_secs = if v { 30 } else { 0 }),
            id.clone(),
        ))
        .when(warn_secs > 0, |d| {
            d.child(stepper("local-stop-warning-secs", format!("{warn_secs} s").into(), cx, move |_, delta, _, cx| {
                LocalServers::get(cx).update(cx, |m, cx| {
                    m.update_prefs(
                        &warn_id,
                        |p| {
                            p.stop_warning_secs =
                                (p.stop_warning_secs as i64 + i64::from(delta) * 10).clamp(10, 300) as u32
                        },
                        cx,
                    )
                });
            }))
        });
    let behaviour = group(t(cx, "local-settings-behavior"), IconName::Activity, false, &c).child(
        rows(false, &c)
            .child(row(
                t(cx, "local-settings-auto-restart"),
                Some(t(cx, "local-settings-auto-restart-desc")),
                switch("local-auto-restart", prefs.auto_restart, Box::new(|p, v| p.auto_restart = v), id.clone()),
                true,
                &c,
            ))
            .child(row(
                t(cx, "local-settings-on-close"),
                Some(t(cx, "local-settings-on-close-desc")),
                on_close,
                false,
                &c,
            ))
            .child(row(
                t(cx, "local-settings-stop-warning"),
                Some(t(cx, "local-settings-stop-warning-desc")),
                warn,
                false,
                &c,
            ))
            .child(row(
                t(cx, "local-settings-free-port"),
                Some(t(cx, "local-settings-free-port-desc")),
                switch("local-free-port", prefs.auto_free_port, Box::new(|p, v| p.auto_free_port = v), id.clone()),
                false,
                &c,
            )),
    );

    // Advanced: isolation.
    let iso = vm.config.isolation;
    let iso_id = id.clone();
    let iso_open = open == Some("isolation");
    let iso_items = [
        (ServerIsolation::JobOnly, "local-isolation-job"),
        (ServerIsolation::AppContainer, "local-isolation-appcontainer"),
    ];
    let p_iso = p.clone();
    let isolation = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .flex_1()
        .child(
            div()
                .relative()
                .w(px(300.))
                .child(dropdown_trigger(
                    "local-isolation",
                    Some(IconName::Shield),
                    iso_items.iter().find(|(v, _)| *v == iso).map(|(_, l)| t(cx, l)).unwrap_or_default(),
                    iso_open,
                    cx,
                    move |_, _, cx| {
                        p_iso.update(cx, |p, cx| {
                            p.open_dropdown =
                                if p.open_dropdown == Some("isolation") { None } else { Some("isolation") };
                            cx.notify();
                        })
                    },
                ))
                .when(iso_open, |d| {
                    let p = p.clone();
                    d.child(float(dropdown_menu(
                        "local-isolation-menu",
                        iso_items.iter().map(|(v, l)| (t(cx, l), *v == iso)).collect(),
                        cx,
                        move |_, i, _, cx| {
                            let v = iso_items[i].0;
                            let m = LocalServers::get(cx);
                            if let Err(e) = m.update(cx, |m, cx| m.update_config(&iso_id, |c| c.isolation = v, cx)) {
                                toast_error(&e, cx);
                            }
                            p.update(cx, |p, cx| {
                                p.open_dropdown = None;
                                cx.notify();
                            });
                        },
                    )))
                }),
        )
        .when(iso == ServerIsolation::AppContainer, |d| {
            d.child(crate::ui::kit::banner(crate::ui::kit::Tone::Warning, t(cx, "local-isolation-warning"), None, &c))
        })
        .when(running, |d| {
            d.child(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "local-settings-next-start")))
        });
    let advanced = group(t(cx, "local-settings-advanced"), IconName::Shield, false, &c).child(rows(false, &c).child(
        row(t(cx, "local-settings-isolation"), Some(t(cx, "local-settings-isolation-desc")), isolation, true, &c),
    ));

    // Danger zone.
    let (e1, d1) = (id.to_string(), id.to_string());
    let danger = group(t(cx, "local-settings-danger"), IconName::TriangleAlert, true, &c).child(
        rows(true, &c)
            .child(row(
                t(cx, "local-settings-export"),
                Some(t(cx, "local-settings-export-desc")),
                div().flex().flex_1().justify_end().child(btn(
                    "local-export-zip",
                    ButtonKind::Secondary,
                    Some(IconName::FileArchive),
                    t(cx, "local-export-zip"),
                    cx,
                    move |_, _, cx| export_zip(&e1, cx),
                )),
                true,
                &c,
            ))
            .child(row(
                t(cx, "local-delete-title-short"),
                Some(t(cx, "local-settings-delete-desc")),
                div().flex().flex_1().justify_end().child(super::super::rcon::danger_outline(
                    "local-delete",
                    IconName::Trash,
                    t(cx, "local-delete"),
                    cx,
                    move |this, w, cx| super::ask(this, super::LocalDialog::Delete(d1.clone()), w, cx),
                )),
                false,
                &c,
            )),
    );

    let content = div().id("local-settings-scroll").flex_1().min_w_0().overflow_y_scroll().track_scroll(&scroll).child(
        div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .pb(px(28.))
            .child(general)
            .child(version)
            .child(java_group)
            .child(div().flex().flex_col().gap(px(22.)).child(behaviour).child(advanced))
            .child(danger),
    );
    div().flex().flex_1().min_h_0().gap(px(24.)).px(px(28.)).pt(px(18.)).child(nav).child(content).into_any_element()
}

// ---------------------------------------------------------------------------
// Delete (frame 56)

/// Input of the delete confirmation (kept between frames).
pub struct DeleteState {
    pub id: String,
    pub input: Entity<InputState>,
    pub export_first: bool,
}

fn delete_state(
    app: &mut HermesApp,
    id: &str,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> Entity<DeleteState> {
    let st = app.screen::<DeleteState>(cx, |cx| {
        cx.new(|cx| DeleteState {
            id: String::new(),
            input: cx.new(|cx| InputState::new(window, cx)),
            export_first: false,
        })
    });
    if st.read(cx).id != id {
        let input = st.read(cx).input.clone();
        input.update(cx, |i, cx| i.set_value("", window, cx));
        st.update(cx, |s, _| {
            s.id = id.to_owned();
            s.export_first = false;
        });
        let obs = cx.subscribe(&input, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        obs.detach();
        input.update(cx, |i, cx| i.focus(window, cx));
    }
    st
}

pub fn delete_dialog(app: &mut HermesApp, id: &str, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let st = delete_state(app, id, window, cx);
    let m = LocalServers::get(cx);
    let Some(sid) = InstanceId::parse(id) else { return div().into_any_element() };
    let Some(vm) = m.read(cx).server(&sid).cloned() else { return div().into_any_element() };
    let state = m.read(cx).state(&sid);
    let (label, color, _) = super::page::state_label(m.read(cx), &sid, cx);
    let players = m.read(cx).runtime(&sid).map(|r| r.players.len()).unwrap_or(0);
    let typed = st.read(cx).input.read(cx).value().to_string();
    let ok = logic::name_confirmed(&typed, &vm.config.name);
    let export_first = st.read(cx).export_first;
    let mut info = Vec::new();
    if state.is_alive() {
        info.push((IconName::Square, t(cx, "local-delete-will-stop")));
    }
    info.push((IconName::Trash, t(cx, "local-delete-to-trash")));
    info.push((IconName::Archive, t(cx, "local-delete-backups-kept")));
    let st_exp = st.clone();
    let name = vm.config.name.clone();
    let delete_btn: AnyElement = if ok {
        let sid = sid.clone();
        btn(
            "local-delete-confirm",
            ButtonKind::Danger,
            Some(IconName::Trash),
            t(cx, "local-delete-confirm"),
            cx,
            move |this, _, cx| {
                super::super::dialog::close(this, cx);
                let m = LocalServers::get(cx);
                let id = sid.clone();
                let export = export_first;
                let finish = move |cx: &mut App| {
                    let m = LocalServers::get(cx);
                    if let Err(e) = m.update(cx, |m, cx| m.delete(&id, cx)) {
                        toast_error(&e, cx);
                    }
                };
                if m.read(cx).state(&sid).is_alive() {
                    m.update(cx, |m, cx| m.stop(&sid, cx));
                    crate::ui::server_hub::toast_info(Message::new("local-delete-after-stop"), cx);
                    return;
                }
                if export {
                    export_zip_then(&sid.to_string(), cx, Box::new(finish));
                } else {
                    finish(cx);
                }
                this.navigate(crate::app::Route::ServerHub(crate::ui::server_hub::HubRoute::Home), cx);
            },
        )
        .into_any_element()
    } else {
        btn_disabled("local-delete-confirm", Some(IconName::Trash), t(cx, "local-delete-confirm"), cx)
            .into_any_element()
    };
    let content = div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(20.))
                .py(px(16.))
                .border_b_1()
                .border_color(c.border)
                .child(crate::ui::server_hub::tile(IconName::Trash, 36., c.danger, c.danger_soft))
                .child(div().flex_1().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(ta(
                    cx,
                    "local-delete-title",
                    crate::args![("name", name.clone())],
                )))
                .child(keycap("Esc", &c)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .px(px(20.))
                .py(px(16.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(c.bg)
                        .border_1()
                        .border_color(c.border)
                        .child(super::icon::server_tile(&vm, 40., cx))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(name.clone()))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(c.muted)
                                        .truncate()
                                        .child(logic::short_dir(&vm.dir)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(12.))
                                .text_color(color)
                                .child(crate::ui::server_hub::dot(color))
                                .child(label)
                                .when(players > 0, |d| d.child(format!("· {players}"))),
                        ),
                )
                .children(info.into_iter().map(|(g, text)| {
                    div().flex().items_center().gap(px(10.)).text_size(px(13.)).child(icon(g, 14., c.muted)).child(text)
                }))
                .child(crate::ui::kit::checkbox(
                    "local-delete-export",
                    t(cx, "local-delete-export-first"),
                    export_first,
                    None,
                    cx,
                    move |_, v, _, cx| {
                        st_exp.update(cx, |s, cx| {
                            s.export_first = v;
                            cx.notify();
                        })
                    },
                ))
                .child(
                    div().font_weight(FontWeight::SEMIBOLD).text_size(px(12.)).child(t(cx, "local-delete-type-name")),
                )
                .child(Input::new(&st.read(cx).input))
                .child(div().text_size(px(12.)).text_color(if ok { c.success } else { c.muted }).child(if ok {
                    t(cx, "local-delete-name-ok")
                } else {
                    ta(cx, "local-delete-name-hint", crate::args![("name", name.clone())])
                })),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(10.))
                .px(px(20.))
                .py(px(14.))
                .border_t_1()
                .border_color(c.border)
                .child(
                    btn("local-delete-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), cx, |this, _, cx| {
                        super::super::dialog::close(this, cx)
                    })
                    .child(keycap("Esc", &c)),
                )
                .child(delete_btn),
        );
    crate::ui::kit::modal("local-delete-dialog", 520., content, cx, |this, _, cx| super::super::dialog::close(this, cx))
}

// ---------------------------------------------------------------------------
// Export / create instance

fn walk(dir: &Path, base: &Path, out: &mut Vec<(PathBuf, String)>, depth: u32) {
    if depth > 32 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let path = e.path();
        let rel = path.strip_prefix(base).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        // Hermes' scratch folders and the session locks of a running world stay out.
        if rel.starts_with(".hermes/home") || rel.starts_with(".hermes/tmp") || rel.ends_with("session.lock") {
            continue;
        }
        if ft.is_dir() {
            walk(&path, base, out, depth + 1);
        } else if ft.is_file() {
            out.push((path, rel));
        }
    }
}

/// Zips the whole server folder (worlds, plugins, configs; no Java) to `dest`.
pub fn zip_server(dir: &Path, dest: &Path) -> std::io::Result<u64> {
    let mut files = Vec::new();
    walk(dir, dir, &mut files, 0);
    let file = std::fs::File::create(dest)?;
    let mut zip = zip::ZipWriter::new(file);
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    let mut n = 0;
    for (path, rel) in files {
        zip.start_file(rel, opts).map_err(std::io::Error::other)?;
        let mut f = std::fs::File::open(&path)?;
        std::io::copy(&mut f, &mut zip)?;
        n += 1;
    }
    zip.finish().map_err(std::io::Error::other)?;
    Ok(n)
}

pub fn export_zip(id: &str, cx: &mut App) {
    export_zip_then(id, cx, Box::new(|_| {}));
}

fn export_zip_then(id: &str, cx: &mut App, then: Box<dyn FnOnce(&mut App)>) {
    let m = LocalServers::get(cx);
    if m.read(cx).mock {
        crate::ui::server_hub::toast_info(Message::new("toast-mock-action"), cx);
        return;
    }
    let Some(vm) = m.read(cx).find(id).cloned() else { return };
    let file = format!("{}.zip", vm.config.id);
    let name = vm.config.name.clone();
    cx.spawn(async move |cx| {
        let Some(f) = rfd::AsyncFileDialog::new().set_file_name(file).add_filter("zip", &["zip"]).save_file().await
        else {
            return;
        };
        let dest = f.path().to_path_buf();
        let dir = vm.dir.clone();
        cx.update(move |cx| {
            let title = Message::new("local-job-export").arg("name", name);
            let then = std::cell::RefCell::new(Some(then));
            AppModels::get(cx).jobs.update(cx, |jobs, cx| {
                jobs.submit(
                    JobRequest::new(hermes_core::jobs::JobKind::Scan, title),
                    move |_ctx| {
                        let (dir, dest) = (dir.clone(), dest.clone());
                        async move {
                            tokio::task::spawn_blocking(move || zip_server(&dir, &dest))
                                .await
                                .map_err(crate::services::errors::internal_error)?
                                .map_err(|e| {
                                    crate::services::user_error_from(
                                        Message::new("error-title-generic"),
                                        Message::new("error-internal"),
                                        e.to_string(),
                                    )
                                })
                        }
                    },
                    move |_: u64, cx| {
                        if let Some(f) = then.borrow_mut().take() {
                            f(cx);
                        }
                    },
                    cx,
                );
            });
        });
    })
    .detach();
}

/// `.mrpack` of a modded server: `modrinth.index.json` (Minecraft + loader, mods found on
/// Modrinth by hash as downloads with `env.server = required`) and `overrides/` (other mods,
/// `config/`).
pub fn export_mrpack(id: &str, cx: &mut App) {
    let m = LocalServers::get(cx);
    if m.read(cx).mock {
        crate::ui::server_hub::toast_info(Message::new("toast-mock-action"), cx);
        return;
    }
    let Some(vm) = m.read(cx).find(id).cloned() else { return };
    let Some(loader) = vm.config.kind.mod_loader() else { return };
    let modrinth = crate::services::Services::get(cx).modrinth.clone();
    let file = format!("{}.mrpack", vm.config.id);
    let name = vm.config.name.clone();
    cx.spawn(async move |cx| {
        let Some(f) =
            rfd::AsyncFileDialog::new().set_file_name(file).add_filter("mrpack", &["mrpack"]).save_file().await
        else {
            return;
        };
        let dest = f.path().to_path_buf();
        cx.update(move |cx| {
            let title = Message::new("local-job-export").arg("name", name.clone());
            AppModels::get(cx).jobs.update(cx, |jobs, cx| {
                jobs.submit(
                    JobRequest::new(hermes_core::jobs::JobKind::Scan, title),
                    move |_ctx| {
                        let (vm, dest, modrinth, name) = (vm.clone(), dest.clone(), modrinth.clone(), name.clone());
                        async move {
                            write_mrpack(
                                &vm.dir,
                                &dest,
                                &name,
                                &vm.config.game_version,
                                loader,
                                vm.config.build.as_deref(),
                                &modrinth,
                            )
                            .await
                            .map_err(|e| {
                                crate::services::user_error_from(
                                    Message::new("error-title-generic"),
                                    Message::new("error-internal"),
                                    e,
                                )
                            })
                        }
                    },
                    |_: (), _| {},
                    cx,
                );
            });
        });
    })
    .detach();
}

async fn write_mrpack(
    dir: &Path,
    dest: &Path,
    name: &str,
    game: &str,
    loader: hermes_core::LoaderKind,
    loader_version: Option<&str>,
    modrinth: &hermes_platforms::modrinth::ModrinthClient,
) -> Result<(), String> {
    use sha2::Digest as _;
    let mods_dir = dir.join("mods");
    let mut jars = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&mods_dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "jar") && p.is_file() {
                jars.push(p);
            }
        }
    }
    let mut hashed = Vec::new();
    for p in &jars {
        let bytes = std::fs::read(p).map_err(|e| e.to_string())?;
        let sha1 = hex::encode(sha1_digest(&bytes));
        let sha512 = hex::encode(sha2::Sha512::digest(&bytes));
        hashed.push((p.clone(), sha1, sha512, bytes.len() as u64));
    }
    let hashes: Vec<String> = hashed.iter().map(|h| h.1.clone()).collect();
    let found = if hashes.is_empty() {
        Default::default()
    } else {
        modrinth
            .versions_from_hashes(&hashes, hermes_platforms::modrinth::HashAlgorithm::Sha1)
            .await
            .unwrap_or_default()
    };
    let mut files = Vec::new();
    let mut overrides = Vec::new();
    for (path, sha1, sha512, size) in &hashed {
        let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let url = found
            .get(sha1)
            .and_then(|v| v.files.iter().find(|f| f.hashes.sha1.as_deref() == Some(sha1.as_str())))
            .and_then(|f| f.url.clone());
        match url {
            Some(url) => files.push(serde_json::json!({
                "path": format!("mods/{file_name}"),
                "hashes": { "sha1": sha1, "sha512": sha512 },
                "env": { "client": "required", "server": "required" },
                "downloads": [url],
                "fileSize": size,
            })),
            None => overrides.push((path.clone(), format!("overrides/mods/{file_name}"))),
        }
    }
    let mut cfg = Vec::new();
    walk(&dir.join("config"), dir, &mut cfg, 0);
    overrides.extend(cfg.into_iter().map(|(p, rel)| (p, format!("overrides/{rel}"))));
    let loader_key = match loader {
        hermes_core::LoaderKind::Fabric => "fabric-loader",
        hermes_core::LoaderKind::Forge => "forge",
        hermes_core::LoaderKind::NeoForge => "neoforge",
        hermes_core::LoaderKind::Quilt => "quilt-loader",
        _ => "",
    };
    let mut deps = serde_json::Map::new();
    deps.insert("minecraft".into(), game.into());
    if let Some(v) = loader_version.filter(|_| !loader_key.is_empty()) {
        deps.insert(loader_key.into(), v.into());
    }
    let index = serde_json::json!({
        "formatVersion": 1,
        "game": "minecraft",
        "versionId": "1.0.0",
        "name": name,
        "files": files,
        "dependencies": deps,
    });
    let file = std::fs::File::create(dest).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("modrinth.index.json", opts).map_err(|e| e.to_string())?;
    zip.write_all(serde_json::to_string_pretty(&index).map_err(|e| e.to_string())?.as_bytes())
        .map_err(|e| e.to_string())?;
    for (path, rel) in overrides {
        zip.start_file(rel, opts).map_err(|e| e.to_string())?;
        let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        std::io::copy(&mut f, &mut zip).map_err(|e| e.to_string())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

fn sha1_digest(bytes: &[u8]) -> Vec<u8> {
    use sha1::Digest as _;
    sha1::Sha1::digest(bytes).to_vec()
}

/// "Create instance to play": a client instance with the same Minecraft version and loader.
pub fn create_instance(id: &str, cx: &mut App) {
    let m = LocalServers::get(cx);
    if m.read(cx).mock {
        crate::ui::server_hub::toast_info(Message::new("toast-mock-action"), cx);
        return;
    }
    let Some(vm) = m.read(cx).find(id).cloned() else { return };
    let loader = vm.config.kind.mod_loader().unwrap_or(hermes_core::LoaderKind::Vanilla);
    let spec = hermes_instance::NewInstance {
        name: vm.config.name.clone(),
        group: None,
        icon: vm.prefs.icon.clone().filter(|k| !k.starts_with("server/")),
        game_version: vm.config.game_version.clone(),
        loader,
        loader_version: (loader != hermes_core::LoaderKind::Vanilla).then(|| vm.config.build.clone()).flatten(),
        source: None,
    };
    let repo = crate::services::Services::get(cx).repo.clone();
    let title = Message::new("newinst-job-create").arg("name", vm.config.name.clone());
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(hermes_core::jobs::JobKind::InstallInstance, title),
            move |ctx| {
                let (repo, spec) = (repo.clone(), spec.clone());
                async move {
                    let id = tokio::task::spawn_blocking(move || {
                        let li = repo.create(spec)?;
                        Ok::<_, hermes_instance::InstanceError>(li.id.as_str().to_owned())
                    })
                    .await
                    .map_err(crate::services::errors::internal_error)?
                    .map_err(|e| crate::services::user_error(&e))?;
                    ctx.bind_instance(&id);
                    Ok(id)
                }
            },
            |_: String, cx| AppModels::get(cx).instances.update(cx, |l, cx| l.refresh(cx)),
            cx,
        );
    });
    crate::ui::server_hub::toast_info(Message::new("local-instance-created"), cx);
}
