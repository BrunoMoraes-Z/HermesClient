//! Instance page (prototype frames 03–07, 11): header with play-time stats, tabs, and the Content tab
//! (mods table with toggles, selection and the floating batch-action bar).

use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use hermes_core::SandboxProfile;

use crate::app::{ContentKind, HermesApp, InstanceTab, ModFilter, Route, click};
use crate::i18n::{t, ta};
use crate::model::{ContentSource, ContentStatus, InstanceVm, ModVm};
use crate::theme::{colors, hsla};
use crate::ui::library::last_played_text;
use crate::ui::widgets::{ButtonKind, art, button, icon, icon_button, section_label, tag, under_construction};

/// `41 h 12 min` style duration.
pub fn duration_text(secs: u64, cx: &gpui_kit::App) -> SharedString {
    let h = (secs / 3600) as i64;
    let m = ((secs % 3600) / 60) as i64;
    ta(cx, "duration-hours-minutes", crate::args![("hours", h), ("minutes", format!("{m:02}"))])
}

const COL_CHECK: f32 = 36.;
const COL_TOGGLE: f32 = 64.;
const COL_VERSION: f32 = 180.;
const COL_SOURCE: f32 = 122.;
const COL_STATUS: f32 = 160.;
const COL_ACTIONS: f32 = 70.;

impl HermesApp {
    pub fn render_instance(&mut self, id: &str, tab: InstanceTab, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(inst) = self.instance(id).cloned() else {
            return self.render_placeholder_missing(cx);
        };
        let c = colors(cx);
        let tabs = InstanceTab::ALL.into_iter().map(|tb| {
            let active = tb == tab;
            let iid = inst.id.clone();
            div()
                .id(tb.label_id())
                .flex()
                .flex_col()
                .justify_between()
                .h(px(40.))
                .cursor_pointer()
                .child(div().pt(px(10.)).text_size(px(14.)).font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).text_color(if active { c.text } else { c.muted }).child(t(cx, tb.label_id())))
                .child(div().h(px(2.)).rounded(px(1.)).when(active, |d| d.bg(c.accent)))
                .on_click(click(cx, move |this, _, cx| {
                    this.selected_mods.clear();
                    this.replace_route(Route::Instance { id: iid.clone(), tab: tb }, cx)
                }))
        }).collect::<Vec<_>>();
        let body = match tab {
            InstanceTab::Content => self.render_content_tab(window, cx),
            other => div()
                .px(px(28.))
                .child(under_construction(
                    t(cx, other.label_id()),
                    t(cx, "under-construction-body"),
                    cx,
                ))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .child(self.render_instance_header(&inst, cx))
            .child(
                div()
                    .flex()
                    .gap(px(28.))
                    .px(px(28.))
                    .border_b_1()
                    .border_color(c.border)
                    .children(tabs),
            )
            .child(body)
            // Room for the floating batch bar.
            .child(div().h(px(80.)))
            .into_any_element()
    }

    fn render_placeholder_missing(&self, cx: &mut Context<Self>) -> AnyElement {
        under_construction(t(cx, "instance-not-found"), "", cx)
    }

    fn render_instance_header(&self, inst: &InstanceVm, cx: &mut Context<Self>) -> AnyElement {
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
        let last_session = format!(
            "{} · {}",
            duration_text(inst.last_session_secs, cx),
            last_played_text(inst.last_played_days, cx)
        );
        let running = self.running.as_ref().is_some_and(|r| r.instance_id == inst.id);
        let iid = inst.id.clone();
        div()
            .flex()
            .items_center()
            .gap(px(16.))
            .px(px(28.))
            .pt(px(22.))
            .pb(px(14.))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(art(&inst.art, 72., 14.))
                    .child(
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
                            .child(icon(IconName::Pencil, 12., c.text)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .min_w_0()
                    .child(div().text_size(px(22.)).font_weight(FontWeight::BOLD).truncate().child(inst.name.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(header_chip(IconName::Box, format!("Minecraft {}", inst.mc_version).into(), c.muted, c.surface2, c.border))
                            .child(header_chip(IconName::Layers, loader.into(), c.muted, c.surface2, c.border))
                            .child(header_chip(IconName::Coffee, format!("Java {}", inst.java).into(), c.muted, c.surface2, c.border))
                            .child(header_chip(
                                IconName::ShieldCheck,
                                ta(cx, "instance-sandbox-chip", crate::args![("profile", sandbox_label.to_string())]),
                                sb_fg,
                                sb_bg,
                                sb_bg,
                            )),
                    ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .gap(px(26.))
                    .pl(px(16.))
                    .border_l_1()
                    .border_color(c.border)
                    .child(stat(duration_text(inst.play_secs.unwrap_or(0), cx), t(cx, "instance-stat-play-time")))
                    .child(stat(last_session.into(), t(cx, "instance-stat-last-session")))
                    .child(stat(
                        cx.global::<crate::i18n::I18n>().number(inst.sessions as f64, 0).into(),
                        t(cx, "instance-stat-sessions"),
                    )),
            )
            .child(icon_button("instance-folder", IconName::FolderOpen, 34., true, cx))
            .child(icon_button("instance-more", IconName::Ellipsis, 34., true, cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .child(
                        div()
                            .id("instance-play")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(38.))
                            .px(px(18.))
                            .cursor_pointer()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .map(|d| {
                                if running {
                                    d.bg(c.danger).text_color(c.accent_fg).child(icon(IconName::Square, 14., c.accent_fg)).child(t(cx, "action-stop"))
                                } else {
                                    d.bg(c.accent)
                                        .hover(move |s| s.bg(c.accent_hover))
                                        .text_color(c.accent_fg)
                                        .child(icon(IconName::Play, 15., c.accent_fg))
                                        .child(t(cx, "action-play"))
                                }
                            })
                            .on_click(click(cx, move |this, _, cx| {
                                if running {
                                    this.stop_running(cx)
                                } else {
                                    this.play(&iid, cx)
                                }
                            })),
                    )
                    .child(
                        div()
                            .id("instance-play-menu")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(34.))
                            .h(px(38.))
                            .ml(px(1.))
                            .cursor_pointer()
                            .bg(if running { c.danger } else { c.accent })
                            .hover(move |s| s.bg(c.accent_hover))
                            .child(icon(IconName::ChevronDown, 15., c.accent_fg)),
                    ),
            )
            .into_any_element()
    }

    fn mod_matches(&self, m: &ModVm, query: &str) -> bool {
        let filter_ok = match self.mod_filter {
            ModFilter::All => true,
            ModFilter::Updates => m.status == ContentStatus::UpdateAvailable,
            ModFilter::Disabled => !m.enabled,
            ModFilter::Alerts => m.status == ContentStatus::Unverified,
        };
        filter_ok
            && (query.is_empty()
                || m.name.to_lowercase().contains(query)
                || m.author.as_deref().is_some_and(|a| a.to_lowercase().contains(query)))
    }

    fn render_content_tab(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let query = self.mod_filter_input.read(cx).value().to_lowercase();
        let updates = self.mods.iter().filter(|m| m.status == ContentStatus::UpdateAvailable).count();
        let disabled = self.mods.iter().filter(|m| !m.enabled).count();
        let alerts = self.mods.iter().filter(|m| m.status == ContentStatus::Unverified).count();

        let kinds = [
            (ContentKind::Mods, t(cx, "content-kind-mods"), self.mods.len()),
            (ContentKind::ResourcePacks, t(cx, "content-kind-resource-packs"), 3),
            (ContentKind::Shaders, t(cx, "content-kind-shaders"), 1),
        ];
        let kind_tabs = kinds.into_iter().enumerate().map(|(i, (kind, label, count))| {
            let active = self.content_kind == kind;
            div()
                .id(("content-kind", i))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(30.))
                .px(px(12.))
                .rounded(px(8.))
                .cursor_pointer()
                .when(active, |d| d.bg(c.surface2))
                .child(div().font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).text_color(if active { c.text } else { c.muted }).child(label))
                .child(div().text_size(px(11.)).text_color(c.subtle).child(count.to_string()))
                .on_click(click(cx, move |this, _, cx| {
                    this.content_kind = kind;
                    cx.notify();
                }))
        }).collect::<Vec<_>>();

        let filter_chip = |i: usize, f: ModFilter, label: SharedString, glyph: Option<IconName>, fg: Hsla, bg: Hsla, cx: &mut Context<Self>| {
            let active = self.mod_filter == f;
            div()
                .id(("mod-filter", i))
                .flex()
                .items_center()
                .gap(px(5.))
                .h(px(26.))
                .px(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .bg(if active && f == ModFilter::All { c.surface3 } else { bg })
                .border_1()
                .border_color(if active { fg } else { gpui_kit::transparent_black() })
                .text_size(px(12.))
                .text_color(fg)
                .when_some(glyph, |d, g| d.child(icon(g, 13., fg)))
                .child(label)
                .on_click(click(cx, move |this, _, cx| {
                    this.mod_filter = f;
                    cx.notify();
                }))
        };

        let body: AnyElement = if self.content_kind != ContentKind::Mods {
            under_construction(t(cx, "under-construction-title"), t(cx, "under-construction-body"), cx)
        } else {
            let rows: Vec<AnyElement> = self
                .mods
                .iter()
                .enumerate()
                .filter(|(_, m)| self.mod_matches(m, &query))
                .map(|(i, m)| self.render_mod_row(i, m, cx))
                .collect();
            let empty = rows.is_empty();
            div()
                .flex()
                .flex_col()
                .rounded(px(12.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border)
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(34.))
                        .px(px(14.))
                        .border_b_1()
                        .border_color(c.border)
                        .child(div().w(px(COL_CHECK)))
                        .child(div().w(px(COL_TOGGLE)).child(section_label(t(cx, "content-col-active"), &c)))
                        .child(div().flex_1().child(section_label(t(cx, "content-col-name"), &c)))
                        .child(div().w(px(COL_VERSION)).child(section_label(t(cx, "content-col-version"), &c)))
                        .child(div().w(px(COL_SOURCE)).child(section_label(t(cx, "content-col-source"), &c)))
                        .child(div().w(px(COL_STATUS)).child(section_label(t(cx, "content-col-status"), &c)))
                        .child(div().w(px(COL_ACTIONS))),
                )
                .children(rows)
                .when(empty, |d| d.child(div().p(px(24.)).text_color(c.muted).child(t(cx, "content-no-results"))))
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .px(px(28.))
            .py(px(18.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .children(kind_tabs)
                    .child(div().flex_1())
                    .child(button("content-add-file", ButtonKind::Secondary, Some(IconName::FilePlus), t(cx, "content-add-file"), false, cx))
                    .child(div().w(px(6.)))
                    .child(
                        button("content-browse", ButtonKind::Primary, Some(IconName::Plus), t(cx, "content-browse"), false, cx)
                            .on_click(click(cx, |this, _, cx| this.navigate(Route::Discover, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(280.)).child(Input::new(&self.mod_filter_input).prefix(icon(IconName::Search, 15., c.muted))))
                    .child(filter_chip(0, ModFilter::All, t(cx, "content-filter-all"), None, c.text, c.surface2, cx))
                    .child(filter_chip(1, ModFilter::Updates, ta(cx, "content-filter-updates", crate::args![("count", updates as i64)]), Some(IconName::CircleArrowUp), c.warning, c.warning_soft, cx))
                    .child(filter_chip(2, ModFilter::Disabled, ta(cx, "content-filter-disabled", crate::args![("count", disabled as i64)]), None, c.muted, c.surface2, cx))
                    .child(filter_chip(3, ModFilter::Alerts, ta(cx, "content-filter-alerts", crate::args![("count", alerts as i64)]), Some(IconName::ShieldAlert), c.danger, c.danger_soft, cx))
                    .child(div().flex_1())
                    .child(button("content-check-updates", ButtonKind::Ghost, Some(IconName::RefreshCw), t(cx, "content-check-updates"), false, cx))
                    .child(button("content-update-all", ButtonKind::Secondary, Some(IconName::Download), t(cx, "content-update-all"), false, cx)),
            )
            .child(body)
            .into_any_element()
    }

    fn render_mod_row(&self, index: usize, m: &ModVm, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let selected = self.selected_mods.contains(&index);
        let entity = cx.entity();
        let entity2 = entity.clone();
        let dim = !m.enabled;
        let (src_icon, src_label) = match m.source {
            ContentSource::Modrinth => (IconName::Compass, "Modrinth"),
            ContentSource::CurseForge => (IconName::Flame, "CurseForge"),
            ContentSource::Local => (IconName::HardDrive, "Local"),
        };
        let src_label: SharedString = if m.source == ContentSource::Local { t(cx, "content-source-local") } else { src_label.into() };
        let status: AnyElement = if !m.enabled {
            tag(t(cx, "content-status-disabled"), None, c.subtle, c.surface2).into_any_element()
        } else {
            match m.status {
                ContentStatus::Verified => div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(icon(IconName::ShieldCheck, 14., c.success))
                    .child(t(cx, "content-status-verified"))
                    .into_any_element(),
                ContentStatus::UpdateAvailable => {
                    tag(t(cx, "content-status-update"), Some(IconName::CircleArrowUp), c.warning, c.warning_soft).into_any_element()
                }
                ContentStatus::Unverified => {
                    tag(t(cx, "content-status-unverified"), Some(IconName::ShieldX), c.danger, c.danger_soft).into_any_element()
                }
            }
        };
        div()
            .id(("mod-row", index))
            .flex()
            .items_center()
            .h(px(52.))
            .px(px(14.))
            .border_b_1()
            .border_color(c.border)
            .when(selected, |d| d.bg(c.accent_soft))
            .when(!selected, |d| d.hover(move |s| s.bg(c.surface2)))
            .child(
                div().w(px(COL_CHECK)).child(
                    Checkbox::new(("mod-check", index))
                        .checked(selected)
                        .on_click(move |checked, _, cx| {
                            let checked = *checked;
                            entity.update(cx, |this, cx| {
                                if checked {
                                    this.selected_mods.insert(index);
                                } else {
                                    this.selected_mods.remove(&index);
                                }
                                cx.notify();
                            })
                        }),
                ),
            )
            .child(
                div().w(px(COL_TOGGLE)).child(
                    Switch::new(("mod-toggle", index)).checked(m.enabled).on_click(move |on, _, cx| {
                        let on = *on;
                        entity2.update(cx, |this, cx| {
                            if let Some(m) = this.mods.get_mut(index) {
                                m.enabled = on;
                            }
                            cx.notify();
                        })
                    }),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(32.))
                            .rounded(px(8.))
                            .bg(hsla(m.color))
                            .when(dim, |d| d.opacity(0.5))
                            .child(icon(m.glyph, 16., gpui_kit::white())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::SEMIBOLD).text_color(if dim { c.subtle } else { c.text }).child(m.name.clone()))
                            .child(div().truncate().text_size(px(12.)).text_color(c.subtle).child(match &m.author {
                                Some(a) => SharedString::from(a.clone()),
                                None => t(cx, "content-local-file"),
                            })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_VERSION))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_color(if dim { c.subtle } else { c.text })
                    .map(|d| match &m.version {
                        Some(v) => d.child(v.clone()).child(icon(IconName::ChevronDown, 13., c.subtle)),
                        None => d.child("—"),
                    }),
            )
            .child(div().w(px(COL_SOURCE)).flex().child(tag(src_label, Some(src_icon), c.muted, c.surface2)))
            .child(div().w(px(COL_STATUS)).flex().child(status))
            .child(
                div()
                    .w(px(COL_ACTIONS))
                    .flex()
                    .justify_end()
                    .gap(px(2.))
                    .child(icon_button(("mod-folder", index), IconName::FolderSearch, 28., false, cx))
                    .child(icon_button(("mod-remove", index), IconName::Trash, 28., false, cx)),
            )
            .into_any_element()
    }

    /// Floating batch bar for the selected mods (rendered over the content area).
    pub fn render_batch_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let on_content = matches!(self.history.current, Route::Instance { tab: InstanceTab::Content, .. });
        if !on_content || self.selected_mods.is_empty() || self.content_kind != ContentKind::Mods {
            return None;
        }
        let c = colors(cx);
        let action = |id: &'static str, glyph: IconName, label: SharedString, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(32.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |s| s.bg(c.surface3))
                .child(icon(glyph, 15., c.text))
                .child(label)
                .on_click(click(cx, move |this, _, cx| this.batch_action(id, cx)))
        };
        Some(
            div()
                .absolute()
                .bottom(px(24.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("batch-bar")
                        .occlude()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .h(px(48.))
                        .px(px(14.))
                        .rounded(px(12.))
                        .bg(c.surface2)
                        .border_1()
                        .border_color(c.border_strong)
                        .child(
                            div()
                                .pr(px(10.))
                                .mr(px(4.))
                                .border_r_1()
                                .border_color(c.border_strong)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(ta(cx, "batch-selected", crate::args![("count", self.selected_mods.len() as i64)])),
                        )
                        .child(action("batch-update", IconName::Download, t(cx, "batch-update"), cx))
                        .child(action("batch-disable", IconName::Power, t(cx, "batch-disable"), cx))
                        .child(action("batch-change-version", IconName::ArrowLeftRight, t(cx, "batch-change-version"), cx))
                        .child(action("batch-remove", IconName::Trash, t(cx, "batch-remove"), cx))
                        .child(div().pl(px(8.)).text_size(px(12.)).text_color(c.subtle).child(t(cx, "batch-esc-hint"))),
                )
                .into_any_element(),
        )
    }

    fn batch_action(&mut self, id: &str, cx: &mut Context<Self>) {
        let selected: Vec<usize> = self.selected_mods.iter().copied().collect();
        match id {
            "batch-disable" => {
                for i in &selected {
                    if let Some(m) = self.mods.get_mut(*i) {
                        m.enabled = false;
                    }
                }
            }
            "batch-update" => {
                for i in &selected {
                    if let Some(m) = self.mods.get_mut(*i)
                        && m.status == ContentStatus::UpdateAvailable
                    {
                        m.status = ContentStatus::Verified;
                    }
                }
            }
            "batch-remove" => {
                // Mock: real removal moves files to the instance trash with undo (design system §1.4).
                for i in selected.iter().rev() {
                    if *i < self.mods.len() {
                        self.mods.remove(*i);
                    }
                }
            }
            _ => {}
        }
        self.selected_mods.clear();
        cx.notify();
    }
}
