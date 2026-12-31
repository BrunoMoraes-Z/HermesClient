//! Instance page (prototype frames 03–07, 11): header with play-time stats, Play button with menu,
//! and the tabs (each in its own `instance_*` module).

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, point, px,
};
use hermes_core::SandboxProfile;

use crate::app::{HermesApp, InstanceTab, Route, click};
use crate::i18n::{I18n, t, ta};
use crate::model::InstanceVm;
use crate::services::AppModels;
use crate::services::launch::LaunchOptions;
use crate::theme::colors;
use crate::ui::library::last_played_text;
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::{art, icon, icon_button, spinner, under_construction};

/// `41 h 12 min` style duration (locale-aware thousands).
pub fn duration_text(secs: u64, cx: &App) -> SharedString {
    let locale = cx.global::<I18n>().locale();
    hermes_instance::playtime::format_full(secs, locale).into()
}

/// Banner shown on tabs that are read-only while the game runs (design system §5).
pub fn running_lock_banner(instance_id: &str, cx: &mut Context<HermesApp>) -> Option<AnyElement> {
    if !AppModels::get(cx).sessions.read(cx).is_running(instance_id) {
        return None;
    }
    let c = colors(cx);
    let id = instance_id.to_owned();
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(c.warning_soft)
            .border_1()
            .border_color(c.warning)
            .child(icon(IconName::Lock, 15., c.warning))
            .child(div().flex_1().child(t(cx, "instance-locked-running")))
            .child(
                div()
                    .id("lock-stop")
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .font_weight(FontWeight::SEMIBOLD)
                    .hover(move |s| s.bg(c.surface2))
                    .child(t(cx, "action-stop-instance"))
                    .on_click(move |_, _, cx| AppModels::get(cx).sessions.update(cx, |s, cx| s.stop(&id, cx))),
            )
            .into_any_element(),
    )
}

impl HermesApp {
    pub fn render_instance(
        &mut self,
        id: &str,
        tab: InstanceTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(inst) = AppModels::get(cx).instances.read(cx).get(id).cloned() else {
            let loaded = AppModels::get(cx).instances.read(cx).loaded;
            return under_construction(t(cx, if loaded { "instance-not-found" } else { "library-loading" }), "", cx);
        };
        let c = colors(cx);
        // Bedrock instances have two tabs: Home (in place of Content) and Settings.
        let bedrock = inst.bedrock.is_some();
        let tab = match tab {
            InstanceTab::Settings => tab,
            _ if bedrock => InstanceTab::Content,
            _ => tab,
        };
        let tabs = InstanceTab::ALL
            .into_iter()
            .filter(|tb| !bedrock || matches!(tb, InstanceTab::Content | InstanceTab::Settings))
            .map(|tb| {
                let active = tb == tab;
                let iid = inst.id.clone();
                div()
                    .id(tb.label_id())
                    .flex()
                    .flex_col()
                    .justify_between()
                    .h(px(40.))
                    .cursor_pointer()
                    .child(
                        div()
                            .pt(px(10.))
                            .text_size(px(14.))
                            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .text_color(if active { c.text } else { c.muted })
                            .child(t(
                                cx,
                                if bedrock && tb == InstanceTab::Content { "bedrock-tab-home" } else { tb.label_id() },
                            )),
                    )
                    .child(div().h(px(2.)).rounded(px(1.)).when(active, |d| d.bg(c.accent)))
                    .on_click(click(cx, move |this, _, cx| {
                        this.selected_mods.clear();
                        this.replace_route(Route::Instance { id: iid.clone(), tab: tb }, cx)
                    }))
            })
            .collect::<Vec<_>>();
        let body = match tab {
            InstanceTab::Content if bedrock => self.render_bedrock_home(&inst, window, cx),
            InstanceTab::Content => self.render_content_tab(&inst, window, cx),
            InstanceTab::Servers => self.render_servers_tab(&inst, window, cx),
            InstanceTab::Controls => self.render_controls_tab(&inst, window, cx),
            InstanceTab::Logs => self.render_logs_tab(&inst, window, cx),
            InstanceTab::Settings => self.render_instance_settings(&inst, window, cx),
            InstanceTab::Worlds => self.render_worlds_tab(&inst, window, cx),
        };
        // The Logs console and the Settings tab (fixed sub-page menu, scrolling body) fill the page
        // and scroll by themselves; the page does not scroll (see `Route::fills_viewport`).
        let fill = bedrock || matches!(tab, InstanceTab::Logs | InstanceTab::Settings);
        div()
            .flex()
            .flex_col()
            .when(fill, |d| d.size_full())
            .child(self.render_instance_header(&inst, window, cx))
            .child(div().flex().flex_none().gap(px(28.)).px(px(28.)).border_b_1().border_color(c.border).children(tabs))
            .map(|d| {
                if fill {
                    d.child(div().flex().flex_col().flex_1().min_h_0().child(body))
                } else {
                    // Room for the floating batch bar.
                    d.child(body).child(div().h(px(80.)))
                }
            })
            .into_any_element()
    }

    fn render_instance_header(&self, inst: &InstanceVm, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let header_chip = |glyph: IconName, label: SharedString, fg: Hsla, bg: Hsla, border: Hsla| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(24.))
                .px(px(8.))
                .rounded(px(6.))
                .bg(bg)
                .border_1()
                .border_color(border)
                .text_size(px(12.))
                .text_color(fg)
                .child(icon(glyph, 13., fg))
                .child(label)
        };
        let sandbox_label = match inst.sandbox {
            SandboxProfile::Strict => t(cx, "sandbox-profile-strict"),
            SandboxProfile::Balanced => t(cx, "sandbox-profile-balanced"),
            SandboxProfile::Off => t(cx, "sandbox-profile-off"),
        };
        // Permissions overridden for this instance ("Sandbox: Balanced +1").
        let sandbox_overrides = inst.config.as_ref().map_or(0, |c| c.sandbox.overrides.count());
        let (sb_fg, sb_bg) = match inst.sandbox {
            SandboxProfile::Off => (c.danger, c.danger_soft),
            _ => (c.success, c.success_soft),
        };
        let loader = if inst.loader_version.is_empty() {
            inst.loader.display_name().to_string()
        } else {
            format!("{} {}", inst.loader.display_name(), inst.loader_version)
        };
        let stat = |value: SharedString, label: SharedString| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(value))
                .child(div().text_size(px(11.)).text_color(c.muted).child(label))
        };
        let last_session: SharedString = if inst.sessions == 0 {
            t(cx, "time-never")
        } else {
            format!("{} · {}", duration_text(inst.last_session_secs, cx), last_played_text(inst.last_played_days, cx))
                .into()
        };
        let models = AppModels::get(cx);
        let running = models.sessions.read(cx).is_running(&inst.id);
        let busy = models.jobs.read(cx).is_locked(&inst.id);
        // An install/creation/update job: Play waits for it (with a tooltip) and cancel stays at hand.
        let installing = models
            .jobs
            .read(cx)
            .installing_for(&inst.id)
            .map(|j| (j.id, j.fraction().unwrap_or(0.)))
            .filter(|_| !running);
        let iid = inst.id.clone();
        let icon_id = inst.id.clone();
        let menu_id = inst.id.clone();
        let more_id = inst.id.clone();
        // Servers and worlds of the play menu, read in the background before it is opened.
        if inst.bedrock.is_none() {
            crate::services::quick_join::ensure(inst, cx);
        }
        let dir = match &inst.bedrock {
            Some(_) => hermes_bedrock::data::data_dir().filter(|d| d.is_dir()),
            None => inst.dir.clone(),
        };
        // Modpack update available: "Update" next to Play (opens the update dialog).
        let pack_update = crate::ui::pack_update::header_button(&inst.id, cx);
        let reinstall = crate::ui::pack_reinstall::header_button(inst, running || busy, cx);
        // Narrow windows: the play-time stats give their room to the name and the buttons.
        let show_stats = f32::from(window.viewport_size().width)
            >= if pack_update.is_some() || reinstall.is_some() { 1360. } else { 1180. };
        div()
            .flex()
            .items_center()
            .gap(px(16.))
            .px(px(28.))
            .pt(px(22.))
            .pb(px(14.))
            .child(
                div().relative().flex_none().child(art(&inst.art, 72., 14.)).child(
                    div()
                        .id("edit-icon")
                        .absolute()
                        .right(px(-6.))
                        .bottom(px(-6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(26.))
                        .rounded(px(13.))
                        .bg(c.surface2)
                        .border_2()
                        .border_color(c.bg)
                        .cursor_pointer()
                        .hover(move |s| s.bg(c.surface3))
                        .tooltip({
                            let tip = t(cx, "instance-change-icon");
                            move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                        })
                        .child(icon(IconName::Pencil, 12., c.text))
                        .on_click(click(cx, move |this, _, cx| {
                            this.navigate(Route::IconPicker { instance: icon_id.clone() }, cx)
                        })),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap(px(8.))
                    .min_w_0()
                    .overflow_hidden()
                    .child(div().text_size(px(22.)).font_weight(FontWeight::BOLD).truncate().child(inst.name.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .overflow_hidden()
                            .map(|d| match &inst.bedrock {
                                Some(spec) => {
                                    let version = if inst.mc_version.is_empty() {
                                        t(cx, "bedrock-chip-not-installed")
                                    } else {
                                        format!("Bedrock {}", inst.mc_version).into()
                                    };
                                    let (glyph, label) = crate::ui::bedrock::target_chip(&spec.target, cx);
                                    d.child(header_chip(IconName::Blocks, version, c.muted, c.surface2, c.border))
                                        .child(header_chip(glyph, label, c.muted, c.surface2, c.border))
                                }
                                None => d
                                    .child(game_chip(
                                        "chip-game-version",
                                        header_chip(
                                            IconName::Box,
                                            format!("Minecraft {}", inst.mc_version).into(),
                                            c.muted,
                                            c.surface2,
                                            c.border,
                                        ),
                                        &inst.id,
                                        cx,
                                    ))
                                    .child(game_chip(
                                        "chip-loader",
                                        header_chip(IconName::Layers, loader.into(), c.muted, c.surface2, c.border),
                                        &inst.id,
                                        cx,
                                    ))
                                    .child(header_chip(
                                        IconName::Coffee,
                                        format!("Java {}", inst.java).into(),
                                        c.muted,
                                        c.surface2,
                                        c.border,
                                    ))
                                    .child(header_chip(
                                        IconName::ShieldCheck,
                                        match sandbox_overrides {
                                            0 => ta(
                                                cx,
                                                "instance-sandbox-chip",
                                                crate::args![("profile", sandbox_label.to_string())],
                                            ),
                                            n => ta(
                                                cx,
                                                "instance-sandbox-chip-overrides",
                                                crate::args![
                                                    ("profile", sandbox_label.to_string()),
                                                    ("count", n as i64)
                                                ],
                                            ),
                                        },
                                        sb_fg,
                                        sb_bg,
                                        sb_bg,
                                    )),
                            })
                            .when(inst.read_only, |d| {
                                d.child(header_chip(
                                    IconName::Lock,
                                    t(cx, "instance-read-only"),
                                    c.warning,
                                    c.warning_soft,
                                    c.warning_soft,
                                ))
                            }),
                    ),
            )
            .when(show_stats, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(26.))
                        .pl(px(16.))
                        .border_l_1()
                        .border_color(c.border)
                        .child(stat(duration_text(inst.play_secs.unwrap_or(0), cx), t(cx, "instance-stat-play-time")))
                        .child(stat(last_session, t(cx, "instance-stat-last-session")))
                        .child(stat(
                            cx.global::<I18n>().number(inst.sessions as f64, 0).into(),
                            t(cx, "instance-stat-sessions"),
                        )),
                )
            })
            .child(
                icon_button("instance-folder", IconName::FolderOpen, 34., true, cx)
                    .tooltip({
                        let tip = t(cx, "action-open-folder");
                        move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                    })
                    .on_click(move |_, _, cx| {
                        if let Some(d) = &dir {
                            cx.open_with_system(d);
                        }
                    }),
            )
            .child(icon_button("instance-more", IconName::Ellipsis, 34., true, cx).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    let Some(inst) = AppModels::get(cx).instances.read(cx).get(&more_id).cloned() else { return };
                    let entries = this.instance_menu(&inst, cx);
                    this.open_menu(point(ev.position.x - px(200.), ev.position.y + px(16.)), entries, cx);
                }),
            ))
            .when_some(pack_update, |d, b| d.child(b))
            .when_some(reinstall, |d, b| d.child(b))
            .child(
                // Split button: GPUI does not clip children to the parent's rounded corners, so each
                // half rounds its own outer side (radius 8, design system: buttons).
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(
                        div()
                            .id("instance-play")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(38.))
                            .px(px(18.))
                            .rounded_l(px(8.))
                            .cursor_pointer()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .map(|d| {
                                if running {
                                    d.bg(c.danger)
                                        .text_color(c.accent_fg)
                                        .child(icon(IconName::Square, 14., c.accent_fg))
                                        .child(t(cx, "action-stop"))
                                } else if let Some((_, fraction)) = installing {
                                    d.bg(c.surface3)
                                        .text_color(c.muted)
                                        .cursor_default()
                                        .tooltip({
                                            let tip = t(cx, "instance-play-installing-tip");
                                            move |w, cx| {
                                                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                            }
                                        })
                                        .child(spinner(15., c.muted))
                                        .child(ta(
                                            cx,
                                            "status-installing",
                                            crate::args![("percent", (fraction * 100.).round() as i64)],
                                        ))
                                } else if busy {
                                    d.bg(c.surface3)
                                        .text_color(c.muted)
                                        .child(spinner(15., c.muted))
                                        .child(t(cx, "action-preparing"))
                                } else {
                                    d.bg(c.accent)
                                        .hover(move |s| s.bg(c.accent_hover))
                                        .text_color(c.accent_fg)
                                        .child(icon(IconName::Play, 15., c.accent_fg))
                                        .child(t(cx, "action-play"))
                                }
                            })
                            .on_click(move |_, _, cx| {
                                let s = AppModels::get(cx).sessions;
                                if running {
                                    s.update(cx, |s, cx| s.stop(&iid, cx));
                                } else if !busy && installing.is_none() {
                                    s.update(cx, |s, cx| s.play(&iid, LaunchOptions::default(), cx));
                                }
                            }),
                    )
                    .when_some(installing, |d, (job, _)| {
                        d.child(
                            div()
                                .id("instance-cancel-install")
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(34.))
                                .h(px(38.))
                                .rounded_r(px(8.))
                                .border_l_1()
                                .border_color(c.border_strong)
                                .cursor_pointer()
                                .bg(c.surface3)
                                .hover(move |s| s.bg(c.border_strong))
                                .tooltip({
                                    let tip = t(cx, "instance-cancel-install");
                                    move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                })
                                .child(icon(IconName::X, 15., c.muted))
                                .on_click(move |_, _, cx| {
                                    AppModels::get(cx).jobs.update(cx, |m, cx| m.cancel(job, cx));
                                }),
                        )
                    })
                    .when(installing.is_none(), |d| {
                        d.child(
                            div()
                                .id("instance-play-menu")
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(34.))
                                .h(px(38.))
                                .rounded_r(px(8.))
                                // Subtle divider between the halves, drawn in the label color.
                                .border_l_1()
                                .border_color(if busy && !running {
                                    c.border_strong
                                } else {
                                    c.accent_fg.opacity(0.28)
                                })
                                .cursor_pointer()
                                .map(|d| {
                                    if running {
                                        d.bg(c.danger)
                                    } else if busy {
                                        d.bg(c.surface3).hover(move |s| s.bg(c.border_strong))
                                    } else {
                                        d.bg(c.accent).hover(move |s| s.bg(c.accent_hover))
                                    }
                                })
                                .child(icon(
                                    IconName::ChevronDown,
                                    15.,
                                    if busy && !running { c.muted } else { c.accent_fg },
                                ))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        let entries = this.play_menu(&menu_id, cx);
                                        this.open_menu(
                                            point(ev.position.x - px(210.), ev.position.y + px(18.)),
                                            entries,
                                            cx,
                                        );
                                    }),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Play button menu: offline, join a server from the list, open folder.
    fn play_menu(&self, id: &str, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let models = AppModels::get(cx);
        let Some(inst) = models.instances.read(cx).get(id).cloned() else { return Vec::new() };
        let busy = models.jobs.read(cx).is_locked(id) || models.sessions.read(cx).is_running(id);
        if inst.bedrock.is_some() {
            return crate::ui::bedrock::play_entries(&inst, busy, cx);
        }
        let mut entries = Vec::new();
        let i1 = id.to_owned();
        entries.push(
            MenuEntry::item(IconName::WifiOff, t(cx, "action-play-offline"), move |this, w, cx| {
                this.play_offline(&i1, w, cx)
            })
            .disabled(busy),
        );
        entries.extend(crate::ui::library::quick_join_entries(&inst, busy, cx));
        entries.push(MenuEntry::Separator);
        let dir = inst.dir.clone();
        entries.push(
            MenuEntry::item(IconName::FolderOpen, t(cx, "action-open-folder"), move |_, _, cx| {
                if let Some(d) = &dir {
                    cx.open_with_system(d);
                }
            })
            .disabled(inst.dir.is_none()),
        );
        entries
    }
}

/// Header chip (Minecraft version, loader) that opens Settings → Game & loader.
fn game_chip(id: &'static str, chip: gpui_kit::Div, instance: &str, cx: &mut Context<HermesApp>) -> impl IntoElement {
    let c = colors(cx);
    let iid = instance.to_owned();
    let tip = t(cx, "instance-chip-change-loader");
    chip.id(id)
        .cursor_pointer()
        .hover(move |s| s.bg(c.surface3).text_color(c.text))
        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
        .on_click(click(cx, move |this, _, cx| {
            this.instance_settings_page = crate::ui::instance_settings::SettingsSubPage::Game;
            this.replace_route(Route::Instance { id: iid.clone(), tab: InstanceTab::Settings }, cx);
        }))
}
