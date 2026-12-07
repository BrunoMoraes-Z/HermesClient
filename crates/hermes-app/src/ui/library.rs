//! Library screen (prototype frame 01): collapsible groups of fixed-height instance cards.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use hermes_core::LoaderKind;

use crate::app::{HermesApp, InstanceTab, Overlay, Route, click};
use crate::i18n::{I18n, t, ta};
use crate::model::{InstanceStatus, InstanceVm};
use crate::theme::colors;
use crate::ui::widgets::{ButtonKind, art, button, chip, icon};

/// Card height is fixed for the whole grid (design system §1.5).
pub const CARD_HEIGHT: f32 = 126.;
const CARD_MIN_WIDTH: f32 = 260.;
const GRID_GAP: f32 = 12.;
const RAIL_WIDTH: f32 = 68.;
const PAGE_PAD_X: f32 = 28.;

/// Fixed-size grid cell: equal share of the row width, exactly `CARD_HEIGHT` tall.
fn card_slot() -> gpui_kit::Div {
    div()
        .flex_1()
        .flex_basis(px(0.))
        .min_w_0()
        .h(px(CARD_HEIGHT))
        .min_h(px(CARD_HEIGHT))
        .max_h(px(CARD_HEIGHT))
        .overflow_hidden()
}

/// Number of grid columns for a given window width.
pub fn grid_columns(window_width: f32) -> u16 {
    let avail = window_width - RAIL_WIDTH - 2. * PAGE_PAD_X;
    (((avail + GRID_GAP) / (CARD_MIN_WIDTH + GRID_GAP)).floor() as u16).clamp(1, 6)
}

/// Relative "last played" text (`3 days ago`, `yesterday`...).
pub fn last_played_text(days: Option<u32>, cx: &gpui_kit::App) -> SharedString {
    match days {
        None => t(cx, "time-never"),
        Some(0) => t(cx, "time-today"),
        Some(1) => t(cx, "time-yesterday"),
        Some(d) if d < 7 => ta(cx, "time-days-ago", crate::args![("count", d as i64)]),
        Some(d) if d < 30 => ta(cx, "time-weeks-ago", crate::args![("count", (d / 7) as i64)]),
        Some(d) if d < 365 => ta(cx, "time-months-ago", crate::args![("count", (d / 30) as i64)]),
        Some(d) => ta(cx, "time-years-ago", crate::args![("count", (d / 365) as i64)]),
    }
}

impl HermesApp {
    fn visible_instances(&self, cx: &Context<Self>) -> Vec<&InstanceVm> {
        let q = self.library_filter.read(cx).value().to_lowercase();
        self.instances
            .iter()
            .filter(|i| self.loader_filter.is_none_or(|l| i.loader == l))
            .filter(|i| q.is_empty() || i.name.to_lowercase().contains(&q))
            .collect()
    }

    pub fn render_library(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let i18n = cx.global::<I18n>();
        let total_hours: u64 = self.instances.iter().map(|i| i.play_hours()).sum();
        let subtitle = ta(
            cx,
            "library-subtitle",
            crate::args![
                ("instances", self.instances.len() as i64),
                ("groups", self.groups.len() as i64),
                ("hours", total_hours as i64),
                ("size", format!("{} GB", i18n.number(self.summary.disk_gb, 1))),
            ],
        );
        let cols = grid_columns(f32::from(window.viewport_size().width));

        let loaders: [(Option<LoaderKind>, SharedString); 5] = [
            (None, t(cx, "library-filter-all")),
            (Some(LoaderKind::Fabric), "Fabric".into()),
            (Some(LoaderKind::Forge), "Forge".into()),
            (Some(LoaderKind::NeoForge), "NeoForge".into()),
            (Some(LoaderKind::Vanilla), "Vanilla".into()),
        ];
        let chips = loaders.into_iter().enumerate().map(|(i, (loader, label))| {
            chip(("loader-chip", i), label, self.loader_filter == loader, cx).on_click(click(cx, move |this, _, cx| {
                this.loader_filter = loader;
                cx.notify();
            }))
        }).collect::<Vec<_>>();

        let visible: Vec<InstanceVm> = self.visible_instances(cx).into_iter().cloned().collect();
        let filtering = self.loader_filter.is_some() || !self.library_filter.read(cx).value().is_empty();
        let mut sections: Vec<AnyElement> = Vec::new();
        for g in self.groups.clone() {
            let members: Vec<&InstanceVm> = visible.iter().filter(|i| i.group == g.id).collect();
            if members.is_empty() && filtering {
                continue;
            }
            let collapsed = self.collapsed.contains(&g.id) && !filtering;
            let gid = g.id.clone();
            let header = div()
                .id(SharedString::from(format!("group-{}", g.id)))
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .cursor_pointer()
                .child(icon(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }, 15., c.muted))
                .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(g.name.clone()))
                .child(
                    div()
                        .px(px(7.))
                        .rounded(px(9.))
                        .bg(c.surface2)
                        .text_size(px(11.))
                        .text_color(c.muted)
                        .child(members.len().to_string()),
                )
                .child(div().flex_1().h(px(1.)).ml(px(6.)).bg(c.border))
                .on_click(click(cx, move |this, _, cx| {
                    if !this.collapsed.remove(&gid) {
                        this.collapsed.insert(gid.clone());
                    }
                    cx.notify();
                }));
            let mut section = div().flex().flex_col().gap(px(10.)).child(header);
            if !collapsed {
                // Explicit flex rows instead of CSS grid: grid auto-rows grew some cards past
                // CARD_HEIGHT. Every cell is a fixed-height, equal-width slot, and missing cells
                // in the last row are padded with empty slots so widths stay level.
                let cols = if self.list_view { 1 } else { usize::from(cols.max(1)) };
                let mut grid = div().flex().flex_col().gap(px(GRID_GAP));
                for chunk in members.chunks(cols) {
                    let mut row = div().flex().gap(px(GRID_GAP));
                    for inst in chunk {
                        row = row.child(card_slot().child(self.render_card(inst, cx)));
                    }
                    for _ in chunk.len()..cols {
                        row = row.child(card_slot());
                    }
                    grid = grid.child(row);
                }
                section = section.child(grid);
            }
            sections.push(section.into_any_element());
        }
        if sections.is_empty() {
            sections.push(
                div()
                    .py(px(60.))
                    .flex()
                    .justify_center()
                    .text_color(c.muted)
                    .child(t(cx, "library-no-results"))
                    .into_any_element(),
            );
        }

        let view_toggle = |id: &'static str, glyph: IconName, active: bool, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.))
                .rounded(px(6.))
                .cursor_pointer()
                .when(active, |d| d.bg(c.surface3))
                .child(icon(glyph, 15., if active { c.text } else { c.muted }))
                .on_click(click(cx, move |this, _, cx| {
                    this.list_view = id == "view-list";
                    cx.notify();
                }))
        };
        let select_like = |label: SharedString, value: SharedString| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(34.))
                .px(px(10.))
                .rounded(px(8.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border)
                .child(div().text_color(c.muted).child(label))
                .child(div().font_weight(FontWeight::MEDIUM).child(value))
                .child(icon(IconName::ChevronDown, 14., c.muted))
        };

        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .px(px(PAGE_PAD_X))
            .py(px(24.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap(px(4.))
                            .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).child(t(cx, "nav-library")))
                            .child(div().text_color(c.muted).child(subtitle)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(button("library-import", ButtonKind::Secondary, Some(IconName::FolderInput), t(cx, "library-import"), false, cx))
                            .child(
                                button("library-new", ButtonKind::Primary, Some(IconName::Plus), t(cx, "library-new-instance"), false, cx)
                                    .on_click(click(cx, |this, _, cx| {
                                        this.overlay = Overlay::NewInstance;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(260.))
                            .child(Input::new(&self.library_filter).prefix(icon(IconName::ListFilter, 15., c.muted))),
                    )
                    .child(div().flex().gap(px(6.)).ml(px(4.)).children(chips))
                    .child(div().flex_1())
                    .child(select_like(t(cx, "library-group-by"), t(cx, "library-group-category")))
                    .child(select_like(t(cx, "library-sort-by"), t(cx, "library-sort-last-played")))
                    .child(
                        div()
                            .flex()
                            .gap(px(2.))
                            .p(px(3.))
                            .rounded(px(8.))
                            .bg(c.surface)
                            .border_1()
                            .border_color(c.border)
                            .child(view_toggle("view-grid", IconName::LayoutGrid, !self.list_view, cx))
                            .child(view_toggle("view-list", IconName::List, self.list_view, cx)),
                    ),
            )
            .children(sections)
            .into_any_element()
    }

    fn render_card(&self, inst: &InstanceVm, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let hours = inst.play_secs.map(|s| (s / 3600) as i64);
        let id = inst.id.clone();
        let (status_icon, status_text, status_color) = match &inst.status {
            InstanceStatus::Running => (IconName::CirclePlay, t(cx, "status-running"), c.success),
            InstanceStatus::UpdateAvailable { version } => (
                IconName::CircleArrowUp,
                ta(cx, "status-update-available", crate::args![("version", version.clone())]),
                c.warning,
            ),
            InstanceStatus::Installing { progress } => (
                IconName::LoaderCircle,
                ta(cx, "status-installing", crate::args![("percent", (progress * 100.).round() as i64)]),
                c.accent,
            ),
            InstanceStatus::Alerts { count } => (
                IconName::ShieldAlert,
                ta(cx, "status-alerts", crate::args![("count", *count as i64)]),
                c.danger,
            ),
            InstanceStatus::Idle => (IconName::Clock, last_played_text(inst.last_played_days, cx), c.muted),
        };
        let name: SharedString = inst.name.clone().into();
        let tooltip_name = name.clone();

        let action = {
            let base = div()
                .id(SharedString::from(format!("card-action-{}", inst.id)))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(32.))
                .rounded(px(8.))
                .cursor_pointer();
            match &inst.status {
                InstanceStatus::Running => base
                    .bg(c.danger_soft)
                    .child(div().size(px(12.)).rounded(px(2.)).border_1().border_color(c.danger))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.stop_running(cx);
                    })),
                InstanceStatus::Installing { .. } => base
                    .bg(c.surface3)
                    .hover(move |s| s.bg(c.border_strong))
                    .child(icon(IconName::X, 15., c.muted)),
                _ => base
                    .bg(c.accent)
                    .hover(move |s| s.bg(c.accent_hover))
                    .child(icon(IconName::Play, 15., c.accent_fg))
                    .on_click({
                        let id = id.clone();
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.play(&id, cx);
                        })
                    }),
            }
        };

        div()
            .id(SharedString::from(format!("card-{}", inst.id)))
            .flex()
            .flex_col()
            .justify_between()
            .size_full()
            .min_w_0()
            .p(px(14.))
            .rounded(px(12.))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .cursor_pointer()
            .hover(move |s| s.border_color(c.border_strong))
            .on_click(click(cx, move |this, _, cx| {
                this.navigate(Route::Instance { id: id.clone(), tab: InstanceTab::Content }, cx)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_w_0()
                    .child(art(&inst.art, 52., 10.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .id(SharedString::from(format!("card-name-{}", inst.id)))
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .tooltip(move |w, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(tooltip_name.clone()).build(w, cx)
                                    })
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c.muted)
                                    .truncate()
                                    .child(format!("{}  •  {}", inst.loader.display_name(), inst.mc_version)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(status_color)
                            .child(icon(status_icon, 14., status_color))
                            .child(div().truncate().child(status_text)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(5.))
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .bg(c.surface2)
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(icon(IconName::Hourglass, 12., c.muted))
                            .child(match hours {
                                Some(h) => ta(cx, "hours-short", crate::args![("hours", h)]),
                                None => "—".into(),
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("card-shield-{}", inst.id)))
                            .flex_none()
                            .tooltip({
                                let tip = if inst.sandbox_ok { t(cx, "sandbox-ok") } else { t(cx, "sandbox-alert") };
                                move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                            })
                            .child(if inst.sandbox_ok {
                                icon(IconName::ShieldCheck, 16., c.success)
                            } else {
                                icon(IconName::ShieldAlert, 16., c.danger)
                            }),
                    )
                    .child(action),
            )
            .into_any_element()
    }

    /// Mock launch: marks the instance as running (the real launcher replaces this).
    pub fn play(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        if let Some(i) = self.instances.iter_mut().find(|i| i.id == id) {
            i.status = InstanceStatus::Running;
            self.running = Some(crate::model::RunningSession {
                instance_id: i.id.clone(),
                instance_name: i.name.clone(),
                started_at: "12:41".into(),
            });
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_columns_match_prototype() {
        assert_eq!(grid_columns(1280.), 4);
        assert_eq!(grid_columns(1024.), 3);
        assert!(grid_columns(400.) >= 1);
    }
}
