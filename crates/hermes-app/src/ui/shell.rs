//! Shell chrome: navigation rail, top bar, command palette, tasks popover and the new-instance modal.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, linear_color_stop, linear_gradient, px, rgb,
};

use crate::app::{GoBack, GoForward, HermesApp, Overlay, Route, SettingsSection, click};
use crate::i18n::{t, ta};
use crate::theme::colors;
use crate::ui::widgets::{ButtonKind, button, icon, keycap, progress_bar};
use crate::ui::window_controls::{DRAW_CAPTION_BUTTONS, MACOS_TRAFFIC_LIGHTS_INSET, TOPBAR_HEIGHT};

#[derive(Clone)]
enum PaletteAction {
    Go(Route),
    Theme(String),
    NewInstance,
}

struct PaletteItem {
    icon: IconName,
    label: SharedString,
    hint: SharedString,
    action: PaletteAction,
}

impl HermesApp {
    pub fn render_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let current = &self.history.current;
        let nav = |id: &'static str, glyph: IconName, active: bool, route: Route, tip: SharedString, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(44.))
                .rounded(px(10.))
                .cursor_pointer()
                .when(active, |d| d.bg(c.accent_soft))
                .when(!active, |d| d.hover(move |s| s.bg(c.surface2)))
                .child(icon(glyph, 20., if active { c.accent } else { c.muted }))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
                .on_click(click(cx, move |this, _, cx| this.navigate(route.clone(), cx)))
        };
        let lib_active = matches!(current, Route::Library | Route::Instance { .. });
        let settings_active = matches!(current, Route::Settings(_));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .w(px(68.))
            .h_full()
            .pt(px(14. + MACOS_TRAFFIC_LIGHTS_INSET))
            .pb(px(14.))
            .gap(px(8.))
            .bg(c.rail)
            .border_r_1()
            .border_color(c.border)
            .child(
                // App mark: "H" with the brand gradient (#6AA2FF → #2F5FCB, design system §7).
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(40.))
                    .mb(px(14.))
                    .rounded(px(10.))
                    .bg(linear_gradient(
                        135.,
                        linear_color_stop(rgb(0x6AA2FF), 0.),
                        linear_color_stop(rgb(0x2F5FCB), 1.),
                    ))
                    .text_color(gpui_kit::white())
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child("H"),
            )
            .child(nav("nav-library", IconName::LibraryBig, lib_active, Route::Library, t(cx, "nav-library"), cx))
            .child(nav(
                "nav-discover",
                IconName::Compass,
                matches!(current, Route::Discover),
                Route::Discover,
                t(cx, "nav-discover"),
                cx,
            ))
            .child(nav("nav-skins", IconName::Shirt, matches!(current, Route::Skins), Route::Skins, t(cx, "nav-skins"), cx))
            .child(div().flex_1())
            .child(nav(
                "nav-settings",
                IconName::Settings,
                settings_active,
                Route::Settings(SettingsSection::Appearance),
                t(cx, "nav-settings"),
                cx,
            ))
            .child(
                // Account avatar (mock: a Steve-like pixel head).
                div()
                    .id("nav-account")
                    .size(px(32.))
                    .mt(px(6.))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .child(div().h(px(10.)).bg(rgb(0x3B2A1E)))
                    .child(
                        div()
                            .flex_1()
                            .bg(rgb(0xC49A6C))
                            .flex()
                            .justify_center()
                            .gap(px(8.))
                            .pt(px(4.))
                            .child(div().size(px(4.)).bg(rgb(0x3A4FA0)))
                            .child(div().size(px(4.)).bg(rgb(0x3A4FA0))),
                    )
                    .on_click(click(cx, |this, _, cx| this.navigate(Route::Skins, cx))),
            )
            .into_any_element()
    }

    fn breadcrumb(&self, cx: &mut Context<Self>) -> Vec<SharedString> {
        match &self.history.current {
            Route::Library => vec![t(cx, "nav-library")],
            Route::Instance { id, .. } => {
                let name = self.instance(id).map(|i| i.name.clone()).unwrap_or_default();
                vec![t(cx, "nav-library"), name.into()]
            }
            Route::Discover => vec![t(cx, "nav-discover")],
            Route::Skins => vec![t(cx, "nav-skins")],
            Route::Settings(_) => vec![t(cx, "nav-settings")],
        }
    }

    pub fn render_topbar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let caption = self.render_caption_buttons(window, cx);
        let crumbs = self.breadcrumb(cx);
        let last = crumbs.len().saturating_sub(1);
        let can_back = self.history.can_back();
        let can_fwd = self.history.can_forward();
        let hist_btn = |id: &'static str, glyph: IconName, enabled: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.))
                .rounded(px(6.))
                .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(c.surface2)))
                .child(icon(glyph, 16., if enabled { c.muted } else { c.subtle }))
        };
        self.drag_region(div().id("topbar"), cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(TOPBAR_HEIGHT))
            .pl(px(20.))
            .pr(px(if DRAW_CAPTION_BUTTONS { 0. } else { 20. }))
            .border_b_1()
            .border_color(c.border)
            .child(
                hist_btn("nav-back", IconName::ChevronLeft, can_back)
                    .occlude()
                    .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Alt+←").build(w, cx))
                    .on_click(cx.listener(|this, _, w, cx| this.go_back(&GoBack, w, cx))),
            )
            .child(
                hist_btn("nav-forward", IconName::ChevronRight, can_fwd)
                    .occlude()
                    .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Alt+→").build(w, cx))
                    .on_click(cx.listener(|this, _, w, cx| this.go_forward(&GoForward, w, cx))),
            )
            .child(
                div().flex().items_center().gap(px(8.)).ml(px(6.)).children(crumbs.into_iter().enumerate().flat_map(
                    |(i, crumb)| {
                        let mut parts = Vec::new();
                        if i > 0 {
                            parts.push(div().text_color(c.subtle).child("/").into_any_element());
                        }
                        let el = div()
                            .id(("crumb", i))
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.text)
                            .when(i < last, |d| {
                                d.occlude()
                                    .cursor_pointer()
                                    .hover(move |s| s.text_color(c.accent))
                                    .on_click(click(cx, |this, _, cx| this.navigate(Route::Library, cx)))
                            })
                            .child(crumb);
                        parts.push(el.into_any_element());
                        parts
                    },
                )),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("search-box")
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .w(px(300.))
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border)
                    .cursor_pointer()
                    .hover(move |s| s.border_color(c.border_strong))
                    .child(icon(IconName::Search, 15., c.muted))
                    .child(div().flex_1().truncate().text_color(c.muted).child(t(cx, "topbar-search")))
                    .child(keycap("Ctrl K", &c))
                    .on_click(cx.listener(|this, _, w, cx| this.open_palette_from_click(w, cx))),
            )
            .when_some(self.running.clone(), |d, run| {
                let label = format!("{} · {}", run.instance_name, run.started_at);
                let id = run.instance_id.clone();
                d.child(
                    div()
                        .id("running-pill")
                        .occlude()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(34.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .bg(c.success_soft)
                        .cursor_pointer()
                        .child(div().size(px(7.)).rounded(px(4.)).bg(c.success))
                        .child(div().max_w(px(220.)).truncate().font_weight(FontWeight::MEDIUM).child(label))
                        .on_click(click(cx, move |this, _, cx| {
                            this.navigate(Route::Instance { id: id.clone(), tab: crate::app::InstanceTab::Logs }, cx)
                        }))
                        .child(
                            div()
                                .id("running-stop")
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(22.))
                                .rounded(px(5.))
                                .hover(move |s| s.bg(c.danger_soft))
                                .tooltip({
                                    let tip = t(cx, "action-stop");
                                    move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                })
                                .child(div().size(px(10.)).rounded(px(2.)).border_1().border_color(c.danger))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.stop_running(cx);
                                })),
                        ),
                )
            })
            .child(
                div()
                    .id("tasks-button")
                    .occlude()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c.border)
                    .bg(if self.overlay == Overlay::Tasks { c.surface3 } else { c.surface })
                    .cursor_pointer()
                    .hover(move |s| s.bg(c.surface2))
                    .child(icon(IconName::Download, 16., c.muted))
                    .when(self.tasks.iter().any(|t| t.progress.is_some()), |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(5.))
                                .right(px(5.))
                                .size(px(7.))
                                .rounded(px(4.))
                                .bg(c.accent),
                        )
                    })
                    .tooltip({
                        let tip = t(cx, "tasks-title");
                        move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                    })
                    .on_click(click(cx, |this, _, cx| {
                        this.overlay = if this.overlay == Overlay::Tasks { Overlay::None } else { Overlay::Tasks };
                        cx.notify();
                    })),
            )
            .when_some(caption, |d, b| d.child(b))
            .into_any_element()
    }

    fn open_palette_from_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Overlay::Palette;
        self.palette_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub fn stop_running(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.running.take()
            && let Some(i) = self.instances.iter_mut().find(|i| i.id == run.instance_id)
        {
            i.status = crate::model::InstanceStatus::Idle;
        }
        cx.notify();
    }

    fn palette_items(&self, cx: &mut Context<Self>) -> Vec<PaletteItem> {
        let query = self.palette_input.read(cx).value().to_lowercase();
        let mut items = vec![
            PaletteItem {
                icon: IconName::Plus,
                label: t(cx, "palette-new-instance"),
                hint: "Ctrl N".into(),
                action: PaletteAction::NewInstance,
            },
            PaletteItem {
                icon: IconName::LibraryBig,
                label: t(cx, "nav-library"),
                hint: t(cx, "palette-kind-screen"),
                action: PaletteAction::Go(Route::Library),
            },
            PaletteItem {
                icon: IconName::Compass,
                label: t(cx, "nav-discover"),
                hint: t(cx, "palette-kind-screen"),
                action: PaletteAction::Go(Route::Discover),
            },
            PaletteItem {
                icon: IconName::Shirt,
                label: t(cx, "nav-skins"),
                hint: t(cx, "palette-kind-screen"),
                action: PaletteAction::Go(Route::Skins),
            },
            PaletteItem {
                icon: IconName::Settings,
                label: t(cx, "nav-settings"),
                hint: "Ctrl ,".into(),
                action: PaletteAction::Go(Route::Settings(SettingsSection::Appearance)),
            },
        ];
        for i in &self.instances {
            items.push(PaletteItem {
                icon: i.art.glyph,
                label: ta(cx, "palette-open-instance", crate::args![("name", i.name.clone())]),
                hint: t(cx, "palette-kind-instance"),
                action: PaletteAction::Go(Route::Instance { id: i.id.clone(), tab: crate::app::InstanceTab::Content }),
            });
        }
        let theme_ids: Vec<String> =
            cx.global::<crate::settings::AppSettings>().themes.all().map(|t| t.id.clone()).collect();
        for id in theme_ids {
            let name = crate::ui::settings_view::theme_display_name(&id, cx);
            items.push(PaletteItem {
                icon: IconName::Palette,
                label: ta(cx, "palette-change-theme", crate::args![("name", name.to_string())]),
                hint: t(cx, "palette-kind-action"),
                action: PaletteAction::Theme(id),
            });
        }
        if !query.is_empty() {
            items.retain(|it| it.label.to_lowercase().contains(&query));
        }
        items
    }

    fn run_palette_action(&mut self, action: PaletteAction, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay(window, cx);
        match action {
            PaletteAction::Go(r) => self.navigate(r, cx),
            PaletteAction::Theme(id) => crate::settings::set_theme(&id, cx),
            PaletteAction::NewInstance => {
                self.overlay = Overlay::NewInstance;
                cx.notify();
            }
        }
    }

    pub fn run_first_palette_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay != Overlay::Palette {
            return;
        }
        if let Some(first) = self.palette_items(cx).into_iter().next() {
            self.run_palette_action(first.action, window, cx);
        }
    }

    fn scrim(&self, id: &'static str, cx: &mut Context<Self>) -> gpui_kit::Stateful<gpui_kit::Div> {
        let c = colors(cx);
        div()
            .id(id)
            .absolute()
            .inset_0()
            .bg(c.overlay)
            .occlude()
            .on_click(cx.listener(|this, _, w, cx| this.close_overlay(w, cx)))
    }

    pub fn render_palette(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let items = self.palette_items(cx);
        let count = items.len();
        let rows = items.into_iter().take(9).enumerate().map(|(i, it)| {
            let action = it.action.clone();
            div()
                .id(("palette-item", i))
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(38.))
                .px(px(12.))
                .rounded(px(8.))
                .cursor_pointer()
                .when(i == 0, |d| d.bg(c.accent_soft))
                .hover(move |s| s.bg(c.surface2))
                .child(icon(it.icon, 16., if i == 0 { c.accent } else { c.muted }))
                .child(div().flex_1().truncate().child(it.label))
                .child(div().text_size(px(12.)).text_color(c.subtle).child(it.hint))
                .on_click(cx.listener(move |this, _, w, cx| this.run_palette_action(action.clone(), w, cx)))
        }).collect::<Vec<_>>();
        self.scrim("palette-scrim", cx)
            .flex()
            .justify_center()
            .items_start()
            .pt(px(90.))
            .child(
                div()
                    .id("palette")
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .w(px(580.))
                    .max_h(px(520.))
                    .rounded(px(14.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border_strong)
                    .overflow_hidden()
                    .child(
                        div()
                            .p(px(10.))
                            .border_b_1()
                            .border_color(c.border)
                            .child(Input::new(&self.palette_input).prefix(icon(IconName::Search, 16., c.muted))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .p(px(6.))
                            .children(rows)
                            .when(count == 0, |d| {
                                d.child(div().p(px(16.)).text_color(c.muted).child(t(cx, "palette-empty")))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(14.))
                            .px(px(14.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(c.border)
                            .text_size(px(12.))
                            .text_color(c.subtle)
                            .child(t(cx, "palette-footer")),
                    ),
            )
            .into_any_element()
    }

    pub fn render_tasks(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let rows = self.tasks.iter().map(|task| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .px(px(14.))
                .py(px(10.))
                .border_b_1()
                .border_color(c.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(match task.progress {
                            Some(_) => icon(IconName::LoaderCircle, 15., c.accent),
                            None => icon(IconName::CircleCheck, 15., c.success),
                        })
                        .child(div().flex_1().truncate().font_weight(FontWeight::MEDIUM).child(task.title.clone()))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(match task.progress {
                            Some(p) => format!("{}%", (p * 100.).round() as u32).into(),
                            None => t(cx, "tasks-done"),
                        })),
                )
                .when_some(task.progress, |d, p| {
                    d.child(progress_bar(p, 330., &c))
                        .child(div().text_size(px(12.)).text_color(c.subtle).child(task.detail.clone()))
                })
        });
        let rows: Vec<_> = rows.collect();
        self.scrim("tasks-scrim", cx)
            .bg(gpui_kit::transparent_black())
            .child(
                div()
                    .id("tasks-panel")
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .absolute()
                    .top(px(52.))
                    .right(px(20.))
                    .w(px(360.))
                    .rounded(px(12.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border_strong)
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(14.))
                            .py(px(12.))
                            .border_b_1()
                            .border_color(c.border)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(cx, "tasks-title")),
                    )
                    .children(rows),
            )
            .into_any_element()
    }

    pub fn render_new_instance(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        self.scrim("new-instance-scrim", cx)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("new-instance")
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .w(px(640.))
                    .rounded(px(14.))
                    .bg(c.surface)
                    .border_1()
                    .border_color(c.border_strong)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(20.))
                            .py(px(16.))
                            .border_b_1()
                            .border_color(c.border)
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t(cx, "new-instance-title")),
                            )
                            .child(
                                crate::ui::widgets::icon_button("new-instance-close", IconName::X, 30., false, cx)
                                    .on_click(cx.listener(|this, _, w, cx| this.close_overlay(w, cx))),
                            ),
                    )
                    .child(crate::ui::widgets::under_construction(
                        t(cx, "under-construction-title"),
                        t(cx, "new-instance-body"),
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(10.))
                            .px(px(20.))
                            .py(px(14.))
                            .border_t_1()
                            .border_color(c.border)
                            .child(
                                button("new-instance-cancel", ButtonKind::Secondary, None, t(cx, "action-cancel"), false, cx)
                                    .on_click(cx.listener(|this, _, w, cx| this.close_overlay(w, cx))),
                            ),
                    ),
            )
            .into_any_element()
    }
}
