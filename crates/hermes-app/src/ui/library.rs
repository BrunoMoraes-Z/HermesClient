//! Library screen (prototype frame 01): collapsible groups of fixed-height instance cards (or a
//! list), loader filters, context menu, drag and drop between groups and the empty state.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div, point, px,
};

use crate::app::{HermesApp, InstanceTab, Route, click};
use crate::i18n::{I18n, t, ta};
use crate::model::{Group, InstanceStatus, InstanceVm};
use crate::services::AppModels;
use crate::services::launch::LaunchOptions;
use crate::theme::colors;
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::{ButtonKind, art, button, chip, icon, live_icon};

pub mod arrange;
pub mod groups;

use arrange::SectionKey;
use hermes_store::{LibraryGroupBy, LibrarySort};

/// Card height is fixed for the whole grid (design system §1.5).
pub const CARD_HEIGHT: f32 = 126.;
/// Row height of the list view (fixed as well).
pub const ROW_HEIGHT: f32 = 56.;
const CARD_MIN_WIDTH: f32 = 260.;
const GRID_GAP: f32 = 12.;
const RAIL_WIDTH: f32 = 68.;
const PAGE_PAD_X: f32 = 28.;

/// Fixed-size grid cell: equal share of the row width, exactly `height` tall.
fn slot(height: f32) -> gpui_kit::Div {
    div().flex_1().flex_basis(px(0.)).min_w_0().h(px(height)).min_h(px(height)).max_h(px(height)).overflow_hidden()
}

/// Number of grid columns for a given window width.
pub fn grid_columns(window_width: f32) -> u16 {
    let avail = window_width - RAIL_WIDTH - 2. * PAGE_PAD_X;
    (((avail + GRID_GAP) / (CARD_MIN_WIDTH + GRID_GAP)).floor() as u16).clamp(1, 6)
}

/// Relative "last played" text (`3 days ago`, `yesterday`...).
pub fn last_played_text(days: Option<u32>, cx: &App) -> SharedString {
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

/// Status including live state: running game, active job (installing/launching).
pub fn effective_status(inst: &InstanceVm, cx: &App) -> InstanceStatus {
    let m = AppModels::get(cx);
    if m.sessions.read(cx).is_running(&inst.id) {
        return InstanceStatus::Running;
    }
    let jobs = m.jobs.read(cx);
    // Installs, creations and updates (bound to the instance once it exists), and launches.
    let job = jobs
        .installing_for(&inst.id)
        .or_else(|| jobs.active_for(&inst.id).filter(|j| j.request.kind == hermes_core::jobs::JobKind::Launch));
    if let Some(job) = job {
        return InstanceStatus::Installing { progress: job.fraction().unwrap_or(0.) };
    }
    // A newer modpack version (pack update check) shows on the card.
    if matches!(inst.status, InstanceStatus::Idle)
        && let Some(u) = crate::services::pack_updates::update_for(&inst.id, cx)
    {
        return InstanceStatus::UpdateAvailable { version: u.label() };
    }
    inst.status.clone()
}

/// Changes the library preferences, saves `config.toml` and redraws.
fn update_library_prefs(cx: &mut Context<HermesApp>, f: impl FnOnce(&mut hermes_store::LibraryConfig)) {
    f(&mut cx.global_mut::<crate::settings::AppSettings>().config.library);
    crate::settings::AppSettings::save(cx);
    cx.notify();
}

fn group_by_id(g: LibraryGroupBy) -> &'static str {
    match g {
        LibraryGroupBy::Group => "library-group-groups",
        LibraryGroupBy::Loader => "library-group-loader",
        LibraryGroupBy::GameVersion => "library-group-version",
        LibraryGroupBy::None => "library-group-none",
    }
}

fn sort_id(s: LibrarySort) -> &'static str {
    match s {
        LibrarySort::Name => "library-sort-name",
        LibrarySort::LastPlayed => "library-sort-last-played",
        LibrarySort::PlayTime => "library-sort-play-time",
        LibrarySort::Created => "library-sort-created",
        LibrarySort::GameVersion => "library-sort-version",
    }
}

/// Display name of a group (`""` = ungrouped).
pub fn group_name(g: &Group, cx: &App) -> SharedString {
    if g.id.is_empty() { t(cx, "library-ungrouped") } else { g.name.clone().into() }
}

/// Payload of a card being dragged.
#[derive(Clone)]
pub struct DraggedInstance {
    pub id: String,
    pub name: SharedString,
}

/// Drag preview: a small pill with the instance name.
pub struct DragPreview {
    name: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        div()
            .px(px(12.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(c.surface2)
            .border_1()
            .border_color(c.accent)
            .text_color(c.text)
            .text_size(px(13.))
            .child(self.name.clone())
    }
}

impl HermesApp {
    pub fn render_library(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let models = AppModels::get(cx);
        let (groups, instances, summary, loaded, broken) = {
            let l = models.instances.read(cx);
            (l.groups.clone(), l.instances.clone(), l.summary.clone(), l.loaded, l.broken.len())
        };
        let total_hours: u64 = instances.iter().map(|i| i.play_hours()).sum();
        let size = match summary.disk_gb {
            Some(gb) => format!("{} GB", cx.global::<I18n>().number(gb, 1)),
            None => "—".into(),
        };
        let named_groups = groups.iter().filter(|g| !g.id.is_empty()).count();
        let subtitle = ta(
            cx,
            "library-subtitle",
            crate::args![
                ("instances", instances.len() as i64),
                ("groups", named_groups as i64),
                ("hours", total_hours as i64),
                ("size", size),
            ],
        );
        let cols = grid_columns(f32::from(window.viewport_size().width));

        // Chips only for the loaders present; a filter whose loader vanished falls back to All.
        let chip_loaders = arrange::loader_chips(&instances);
        let loader_filter = arrange::effective_filter(self.loader_filter, &chip_loaders);
        let chips = chip_loaders
            .iter()
            .enumerate()
            .map(|(i, loader)| {
                let loader = *loader;
                let label: SharedString = match loader {
                    None => t(cx, "library-filter-all"),
                    Some(f) => f.display_name().into(),
                };
                let active = loader_filter == loader || chip_loaders.len() == 1;
                chip(("loader-chip", i), label, active, cx).on_click(click(cx, move |this, _, cx| {
                    this.loader_filter = loader;
                    cx.notify();
                }))
            })
            .collect::<Vec<_>>();

        let prefs = cx.global::<crate::settings::AppSettings>().config.library.clone();
        let q = self.library_filter.read(cx).value().to_lowercase();
        let mut visible: Vec<InstanceVm> = instances
            .iter()
            .filter(|i| loader_filter.is_none_or(|f| arrange::Flavor::of(i) == f))
            .filter(|i| q.is_empty() || i.name.to_lowercase().contains(&q))
            .cloned()
            .collect();
        arrange::sort_instances(&mut visible, prefs.sort, prefs.descending);
        let filtering = loader_filter.is_some() || !q.is_empty();
        let mut sections: Vec<AnyElement> = Vec::new();
        let editing = self.group_editing(cx);
        if editing == Some(groups::GroupEdit::New) && prefs.group_by == LibraryGroupBy::Group {
            // "New group": an editable header on top until Enter (saved) or Esc (dropped).
            let editor = self.render_group_editor(window, cx);
            sections.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .child(icon(IconName::FolderPlus, 15., c.accent))
                    .child(editor)
                    .child(div().flex_1().min_w(px(12.)).h(px(1.)).ml(px(6.)).bg(c.border))
                    .into_any_element(),
            );
        }
        if loaded && instances.is_empty() {
            sections.push(self.render_empty_library(cx));
        }
        for (key, members) in arrange::sections(&visible, &groups, prefs.group_by, filtering) {
            let (title, collapsed, gid): (Option<SharedString>, bool, Option<String>) = match &key {
                SectionKey::Group(id) => {
                    let g = groups.iter().find(|g| &g.id == id);
                    let name = g.map(|g| group_name(g, cx)).unwrap_or_default();
                    (Some(name), g.is_some_and(|g| g.collapsed) && !filtering, Some(id.clone()))
                }
                SectionKey::Loader(l) => (Some(l.display_name().into()), false, None),
                SectionKey::Bedrock => (Some("Bedrock".into()), false, None),
                SectionKey::GameVersion(v) => {
                    (Some(ta(cx, "library-section-version", crate::args![("version", v.clone())])), false, None)
                }
                SectionKey::All => (None, false, None),
            };
            let section_id = match &key {
                SectionKey::Group(id) => format!("group-{id}"),
                SectionKey::Loader(l) => format!("loader-{l:?}"),
                SectionKey::Bedrock => "bedrock".to_owned(),
                SectionKey::GameVersion(v) => format!("version-{v}"),
                SectionKey::All => "all".to_owned(),
            };
            let editing_this = matches!(&editing, Some(groups::GroupEdit::Rename(e)) if Some(e) == gid.as_ref());
            let title_el = if editing_this {
                self.render_group_editor(window, cx)
            } else {
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(title.clone().unwrap_or_default())
                    .into_any_element()
            };
            let hover_group = SharedString::from(format!("section-hover-{section_id}"));
            let header = title.map(|_| {
                div()
                    .id(SharedString::from(format!("section-{section_id}")))
                    .group(hover_group.clone())
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .min_w_0()
                    .when(gid.is_some(), |d| {
                        d.cursor_pointer().child(icon(
                            if collapsed { IconName::ChevronRight } else { IconName::ChevronDown },
                            15.,
                            c.muted,
                        ))
                    })
                    .child(title_el)
                    .when(!editing_this, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(7.))
                                .rounded(px(9.))
                                .bg(c.surface2)
                                .text_size(px(11.))
                                .text_color(c.muted)
                                .child(members.len().to_string()),
                        )
                    })
                    .child(div().flex_1().min_w(px(12.)).h(px(1.)).ml(px(6.)).bg(c.border))
                    .when_some(gid.clone().filter(|_| !editing_this), |d, gid| {
                        let menu_gid = gid.clone();
                        let button_gid = gid.clone();
                        d.on_click(click(cx, move |_, _, cx| {
                            let m = AppModels::get(cx);
                            m.instances.update(cx, |l, cx| {
                                let now = l.groups.iter().find(|g| g.id == gid).is_some_and(|g| g.collapsed);
                                l.set_group_collapsed(&gid, !now, cx);
                            });
                        }))
                        // Group menu: right click anywhere on the header, or the "…" button (on hover).
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                this.open_group_menu(&menu_gid, ev.position, cx)
                            }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("section-menu-{section_id}")))
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(26.))
                                .rounded(px(6.))
                                .opacity(0.)
                                .group_hover(hover_group.clone(), |s| s.opacity(1.))
                                .hover(move |s| s.bg(c.surface2))
                                .cursor_pointer()
                                .child(icon(IconName::Ellipsis, 16., c.muted))
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        let at = gpui_kit::point(ev.position.x - px(180.), ev.position.y + px(14.));
                                        this.open_group_menu(&button_gid, at, cx)
                                    }),
                                ),
                        )
                    })
            });
            let mut section = div()
                .id(SharedString::from(format!("section-body-{section_id}")))
                .flex()
                .flex_col()
                .gap(px(10.))
                .rounded(px(10.))
                // Cards move between user groups only when grouped by group.
                .when_some(gid.clone(), |d, drop_gid| {
                    d.drag_over::<DraggedInstance>(move |s, _, _, _| s.bg(c.accent_soft)).on_drop(
                        move |d: &DraggedInstance, _, cx| {
                            let target = (!drop_gid.is_empty()).then(|| drop_gid.clone());
                            let id = d.id.clone();
                            AppModels::get(cx).instances.update(cx, |l, cx| l.set_group(&id, target, cx));
                        },
                    )
                })
                .children(header);
            if !collapsed {
                // Explicit flex rows instead of CSS grid: grid auto-rows grew some cards past
                // CARD_HEIGHT. Every cell is a fixed-height, equal-width slot, and missing cells
                // in the last row are padded with empty slots so widths stay level.
                let (cols, height) =
                    if self.list_view { (1, ROW_HEIGHT) } else { (usize::from(cols.max(1)), CARD_HEIGHT) };
                let mut grid = div().flex().flex_col().gap(px(if self.list_view { 6. } else { GRID_GAP }));
                for chunk in members.chunks(cols) {
                    let mut row = div().flex().gap(px(GRID_GAP));
                    for inst in chunk {
                        let el = if self.list_view { self.render_row(inst, cx) } else { self.render_card(inst, cx) };
                        row = row.child(slot(height).child(el));
                    }
                    for _ in chunk.len()..cols {
                        row = row.child(slot(height));
                    }
                    grid = grid.child(row);
                }
                section = section.child(grid);
            }
            sections.push(section.into_any_element());
        }
        if sections.is_empty() && loaded {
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
        if broken > 0 {
            sections.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(c.warning)
                    .child(icon(IconName::TriangleAlert, 14., c.warning))
                    .child(ta(cx, "library-broken", crate::args![("count", broken as i64)]))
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
        let select_like = |id: &'static str, label: SharedString, value: SharedString, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(34.))
                .px(px(10.))
                .rounded(px(8.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border)
                .cursor_pointer()
                .hover(move |s| s.border_color(c.border_strong))
                .child(div().text_color(c.muted).child(label))
                .child(div().font_weight(FontWeight::MEDIUM).child(value))
                .child(icon(IconName::ChevronDown, 14., c.muted))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        let entries = if id == "library-group" { this.group_by_menu(cx) } else { this.sort_menu(cx) };
                        this.open_menu(gpui_kit::point(ev.position.x - px(120.), ev.position.y + px(18.)), entries, cx);
                    }),
                )
        };
        let direction_tip = t(cx, if prefs.descending { "library-sort-descending" } else { "library-sort-ascending" });
        let direction = div()
            .id("library-sort-direction")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(34.))
            .rounded(px(8.))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .cursor_pointer()
            .hover(move |s| s.border_color(c.border_strong))
            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(direction_tip.clone()).build(w, cx))
            .child(icon(
                if prefs.descending { IconName::ArrowDownWideNarrow } else { IconName::ArrowUpNarrowWide },
                15.,
                c.muted,
            ))
            .on_click(click(cx, |_, _, cx| {
                update_library_prefs(cx, |l| l.descending = !l.descending);
            }));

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
                            .child(div().text_color(c.muted).child(if loaded {
                                subtitle
                            } else {
                                t(cx, "library-loading")
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(
                                button(
                                    "library-import",
                                    ButtonKind::Secondary,
                                    Some(IconName::FolderInput),
                                    t(cx, "library-import"),
                                    false,
                                    cx,
                                )
                                .on_click(click(cx, |this, _, cx| this.navigate(Route::NewInstance, cx))),
                            )
                            .child(
                                button(
                                    "library-new",
                                    ButtonKind::Primary,
                                    Some(IconName::Plus),
                                    t(cx, "library-new-instance"),
                                    false,
                                    cx,
                                )
                                .on_click(click(cx, |this, _, cx| this.navigate(Route::NewInstance, cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    // One chip per loader plus Bedrock does not always fit: the controls wrap.
                    .flex_wrap()
                    .gap(px(8.))
                    .child(div().w(px(260.)).flex_shrink_0().child(Input::new(&self.library_filter).prefix(icon(
                        IconName::ListFilter,
                        15.,
                        c.muted,
                    ))))
                    .child(div().flex().gap(px(6.)).ml(px(4.)).children(chips))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .ml_auto()
                            .child(
                                div()
                                    .id("library-new-group")
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(px(34.))
                                    .rounded(px(8.))
                                    .bg(c.surface)
                                    .border_1()
                                    .border_color(c.border)
                                    .cursor_pointer()
                                    .hover(move |s| s.border_color(c.border_strong))
                                    .tooltip({
                                        let tip = t(cx, "library-new-group");
                                        move |w, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                        }
                                    })
                                    .child(icon(IconName::FolderPlus, 15., c.muted))
                                    .on_click(click(cx, |this, w, cx| this.start_new_group(w, cx))),
                            )
                            .child(select_like(
                                "library-group",
                                t(cx, "library-group-by"),
                                t(cx, group_by_id(prefs.group_by)),
                                cx,
                            ))
                            .child(select_like(
                                "library-sort",
                                t(cx, "library-sort-by"),
                                t(cx, sort_id(prefs.sort)),
                                cx,
                            ))
                            .child(direction)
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
                    ),
            )
            .children(sections)
            .into_any_element()
    }

    /// "Group by" menu (check mark on the current mode).
    fn group_by_menu(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let current = cx.global::<crate::settings::AppSettings>().config.library.group_by;
        [LibraryGroupBy::Group, LibraryGroupBy::Loader, LibraryGroupBy::GameVersion, LibraryGroupBy::None]
            .into_iter()
            .map(|g| MenuEntry::Item {
                icon: (g == current).then_some(IconName::Check),
                label: t(cx, group_by_id(g)),
                danger: false,
                disabled: false,
                action: std::rc::Rc::new(move |_, _, cx| update_library_prefs(cx, |l| l.group_by = g)),
            })
            .collect()
    }

    /// "Sort" menu. Picking a sort also picks its natural direction (A→Z, newest/most first).
    fn sort_menu(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let current = cx.global::<crate::settings::AppSettings>().config.library.sort;
        [
            LibrarySort::Name,
            LibrarySort::LastPlayed,
            LibrarySort::PlayTime,
            LibrarySort::Created,
            LibrarySort::GameVersion,
        ]
        .into_iter()
        .map(|s| MenuEntry::Item {
            icon: (s == current).then_some(IconName::Check),
            label: t(cx, sort_id(s)),
            danger: false,
            disabled: false,
            action: std::rc::Rc::new(move |_, _, cx| {
                update_library_prefs(cx, |l| {
                    if l.sort != s {
                        l.sort = s;
                        l.descending = s.default_descending();
                    }
                })
            }),
        })
        .collect()
    }

    /// Empty library: create, import, explore modpacks (design system §5).
    fn render_empty_library(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .py(px(70.))
            .child(
                div().flex().items_center().justify_center().size(px(60.)).rounded(px(14.)).bg(c.surface2).child(icon(
                    IconName::LibraryBig,
                    28.,
                    c.muted,
                )),
            )
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "library-empty-title")))
            .child(div().text_color(c.muted).child(t(cx, "library-empty-body")))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .pt(px(8.))
                    .child(
                        button(
                            "empty-create",
                            ButtonKind::Primary,
                            Some(IconName::Plus),
                            t(cx, "library-new-instance"),
                            false,
                            cx,
                        )
                        .on_click(click(cx, |this, _, cx| this.navigate(Route::NewInstance, cx))),
                    )
                    .child(
                        button(
                            "empty-import",
                            ButtonKind::Secondary,
                            Some(IconName::FolderInput),
                            t(cx, "library-import"),
                            false,
                            cx,
                        )
                        .on_click(click(cx, |this, _, cx| this.navigate(Route::NewInstance, cx))),
                    )
                    .child(
                        button(
                            "empty-explore",
                            ButtonKind::Ghost,
                            Some(IconName::Compass),
                            t(cx, "library-explore-modpacks"),
                            false,
                            cx,
                        )
                        .on_click(click(cx, |this, _, cx| this.navigate(Route::Discover, cx))),
                    ),
            )
            .into_any_element()
    }

    /// Context menu of an instance (cards, list rows, instance header "…").
    pub fn instance_menu(&self, inst: &InstanceVm, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let models = AppModels::get(cx);
        let running = models.sessions.read(cx).is_running(&inst.id);
        let busy = models.jobs.read(cx).is_locked(&inst.id);
        let groups: Vec<Group> = models.instances.read(cx).groups.clone();
        let id = inst.id.clone();
        let mut entries = Vec::new();
        let i1 = id.clone();
        let i2 = id.clone();
        let i3 = id.clone();
        if running {
            entries.push(MenuEntry::item(IconName::Square, t(cx, "action-stop"), move |_, _, cx| {
                AppModels::get(cx).sessions.update(cx, |s, cx| s.stop(&i1, cx));
            }));
        } else {
            entries.push(
                MenuEntry::item(IconName::Play, t(cx, "action-play"), move |_, _, cx| {
                    AppModels::get(cx).sessions.update(cx, |s, cx| s.play(&i1, LaunchOptions::default(), cx));
                })
                .disabled(busy),
            );
            // Bedrock signs in through the Xbox app: there is no offline profile to pick.
            if inst.bedrock.is_none() {
                entries.push(
                    MenuEntry::item(IconName::WifiOff, t(cx, "action-play-offline"), move |this, w, cx| {
                        this.play_offline(&i2, w, cx)
                    })
                    .disabled(busy),
                );
            }
        }
        if inst.bedrock.is_some() && !running {
            entries.extend(crate::ui::bedrock::experience_entries(inst, busy, cx));
        }
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::item(IconName::Pencil, t(cx, "action-edit"), move |this, _, cx| {
            this.instance_settings_page = crate::ui::instance_settings::SettingsSubPage::General;
            this.navigate(Route::Instance { id: i3.clone(), tab: InstanceTab::Settings }, cx);
        }));
        let name = inst.name.clone();
        let i4 = id.clone();
        entries.push(
            MenuEntry::item(IconName::Copy, t(cx, "action-duplicate"), move |_, _, cx| {
                let copy = crate::i18n::ta(cx, "instance-copy-name", crate::args![("name", name.clone())]).to_string();
                AppModels::get(cx).instances.update(cx, |l, cx| l.duplicate(&i4, copy, cx));
            })
            .disabled(inst.dir.is_none()),
        );
        // Modpack instances (Modrinth/CurseForge source): update, downgrade or switch version.
        let is_pack = inst
            .config
            .as_ref()
            .and_then(|c| c.source.as_ref())
            .is_some_and(|s| crate::services::pack_apply::platform_of(s.platform).is_some())
            || crate::services::pack_updates::update_for(&inst.id, cx).is_some();
        if is_pack {
            let i6 = id.clone();
            entries.push(
                MenuEntry::item(IconName::CircleArrowUp, t(cx, "pack-update-menu"), move |this, _, cx| {
                    crate::ui::pack_update::open(this, &i6, cx)
                })
                .disabled(running || busy || inst.dir.is_none() && !crate::services::Services::get(cx).mock),
            );
        }
        entries.push(MenuEntry::Header(t(cx, "action-move-to-group")));
        for g in groups.iter().filter(|g| g.id != inst.group) {
            let gid = g.id.clone();
            let iid = id.clone();
            entries.push(MenuEntry::item(IconName::FolderInput, group_name(g, cx), move |_, _, cx| {
                let target = (!gid.is_empty()).then(|| gid.clone());
                AppModels::get(cx).instances.update(cx, |l, cx| l.set_group(&iid, target, cx));
            }));
        }
        if !inst.group.is_empty() && !groups.iter().any(|g| g.id.is_empty()) {
            let iid = id.clone();
            entries.push(MenuEntry::item(IconName::FolderInput, t(cx, "library-ungrouped"), move |_, _, cx| {
                AppModels::get(cx).instances.update(cx, |l, cx| l.set_group(&iid, None, cx));
            }));
        }
        entries.push(MenuEntry::Separator);
        // "Open folder" of a Bedrock instance shows the game's data (worlds, packs).
        let dir = match &inst.bedrock {
            Some(_) => hermes_bedrock::data::data_dir().filter(|d| d.is_dir()),
            None => inst.dir.clone(),
        };
        let no_folder = dir.is_none();
        entries.push(
            MenuEntry::item(IconName::FolderOpen, t(cx, "action-open-folder"), move |_, _, cx| {
                if let Some(d) = &dir {
                    cx.open_with_system(d);
                }
            })
            .disabled(no_folder),
        );
        let i5 = id.clone();
        entries.push(
            MenuEntry::item(IconName::Trash, t(cx, "action-delete"), move |this, _, cx| {
                if matches!(&this.history.current, Route::Instance { id, .. } if *id == i5) {
                    this.navigate(Route::Library, cx);
                }
                AppModels::get(cx).instances.update(cx, |l, cx| l.delete(&i5, cx));
            })
            .danger()
            .disabled(running || busy || inst.dir.is_none()),
        );
        entries
    }

    fn open_instance_menu(&mut self, id: &str, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(inst) = AppModels::get(cx).instances.read(cx).get(id).cloned() else { return };
        let entries = self.instance_menu(&inst, cx);
        self.open_menu(ev.position, entries, cx);
    }

    fn card_action(&self, inst: &InstanceVm, status: &InstanceStatus, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let base = div()
            .id(SharedString::from(format!("card-action-{}", inst.id)))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(32.))
            .rounded(px(8.))
            .cursor_pointer();
        let id = inst.id.clone();
        match status {
            InstanceStatus::Running => base
                .bg(c.danger_soft)
                .child(div().size(px(12.)).rounded(px(2.)).border_1().border_color(c.danger))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    AppModels::get(cx).sessions.update(cx, |s, cx| s.stop(&id, cx));
                }))
                .into_any_element(),
            // Play is replaced by cancel until the install finishes; the tooltip says why.
            InstanceStatus::Installing { .. } => base
                .bg(c.surface3)
                .hover(move |s| s.bg(c.border_strong))
                .tooltip({
                    let tip = t(cx, "library-installing-cancel");
                    move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                })
                .child(icon(IconName::X, 15., c.muted))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    let jobs = AppModels::get(cx).jobs;
                    let job = jobs.read(cx).active_for(&id).map(|j| j.id);
                    if let Some(j) = job {
                        jobs.update(cx, |m, cx| m.cancel(j, cx));
                    }
                }))
                .into_any_element(),
            _ => {
                let play = base
                    .bg(c.accent)
                    .hover(move |s| s.bg(c.accent_hover))
                    .child(icon(IconName::Play, 15., c.accent_fg))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        AppModels::get(cx).sessions.update(cx, |s, cx| s.play(&id, LaunchOptions::default(), cx));
                    }));
                // Servers or worlds to join: split button (play + chevron menu), like the
                // instance header. Loaded in the background; the plain button shows meanwhile.
                // Bedrock has its own list: servers, experiences and worlds of the game.
                let has_choices = if inst.bedrock.is_some() {
                    crate::ui::bedrock::has_play_choices(cx)
                } else {
                    let quick = crate::services::quick_join::ensure(inst, cx);
                    quick.is_some_and(|q| q.has_items(&inst.mc_version))
                };
                if !has_choices {
                    return play.into_any_element();
                }
                let menu_id = inst.id.clone();
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    // GPUI does not clip children to rounded corners: each half rounds its outer side.
                    .child(play.rounded_r(px(0.)))
                    .child(
                        div()
                            .id(SharedString::from(format!("card-quick-join-{}", inst.id)))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(px(22.))
                            .h(px(32.))
                            .rounded_r(px(8.))
                            // Subtle divider between the halves, drawn in the label color.
                            .border_l_1()
                            .border_color(c.accent_fg.opacity(0.28))
                            .cursor_pointer()
                            .bg(c.accent)
                            .hover(move |s| s.bg(c.accent_hover))
                            .tooltip({
                                let tip = t(cx, "action-quick-join");
                                move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                            })
                            .child(icon(IconName::ChevronDown, 14., c.accent_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    // Not a click on the card (navigation) nor the start of a drag.
                                    cx.stop_propagation();
                                    let models = AppModels::get(cx);
                                    let Some(inst) = models.instances.read(cx).get(&menu_id).cloned() else { return };
                                    let busy = models.jobs.read(cx).is_locked(&menu_id)
                                        || models.sessions.read(cx).is_running(&menu_id);
                                    let entries = if inst.bedrock.is_some() {
                                        crate::ui::bedrock::play_entries(&inst, busy, cx)
                                    } else {
                                        quick_join_entries(&inst, busy, cx)
                                    };
                                    if !entries.is_empty() {
                                        this.open_menu(
                                            point(ev.position.x - px(210.), ev.position.y + px(18.)),
                                            entries,
                                            cx,
                                        );
                                    }
                                }),
                            )
                            .on_click(|_, _, cx| cx.stop_propagation()),
                    )
                    .into_any_element()
            }
        }
    }

    fn status_parts(
        &self,
        inst: &InstanceVm,
        status: &InstanceStatus,
        cx: &mut Context<Self>,
    ) -> (IconName, SharedString, gpui_kit::Hsla) {
        let c = colors(cx);
        match status {
            InstanceStatus::Running => (IconName::CirclePlay, t(cx, "status-running"), c.success),
            InstanceStatus::UpdateAvailable { version } => (
                IconName::CircleArrowUp,
                ta(cx, "status-pack-update", crate::args![("version", version.clone())]),
                c.warning,
            ),
            InstanceStatus::Installing { progress } => (
                IconName::LoaderCircle,
                ta(cx, "status-installing", crate::args![("percent", (progress * 100.).round() as i64)]),
                c.accent,
            ),
            InstanceStatus::Alerts { count } => {
                (IconName::ShieldAlert, ta(cx, "status-alerts", crate::args![("count", *count as i64)]), c.danger)
            }
            InstanceStatus::Idle => (IconName::Clock, last_played_text(inst.last_played_days, cx), c.muted),
        }
    }

    fn hours_badge(&self, inst: &InstanceVm, cx: &mut Context<Self>) -> gpui_kit::Div {
        let c = colors(cx);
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
            .child(match inst.play_secs {
                Some(s) => ta(cx, "hours-short", crate::args![("hours", (s / 3600) as i64)]),
                None => "—".into(),
            })
    }

    fn shield(&self, inst: &InstanceVm, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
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
            })
            .into_any_element()
    }

    fn render_card(&self, inst: &InstanceVm, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let status = effective_status(inst, cx);
        let id = inst.id.clone();
        let menu_id = inst.id.clone();
        let (status_icon, status_text, status_color) = self.status_parts(inst, &status, cx);
        // The status can be truncated on narrow cards: the full text (modpack updates say which
        // pack version) shows on hover.
        let status_tip = match &status {
            InstanceStatus::UpdateAvailable { version } => {
                ta(cx, "status-pack-update-tip", crate::args![("version", version.clone())])
            }
            _ => status_text.clone(),
        };
        let name: SharedString = inst.name.clone().into();
        let tooltip_name = name.clone();
        let drag = DraggedInstance { id: inst.id.clone(), name: name.clone() };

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
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.open_instance_menu(&menu_id, ev, cx)),
            )
            .on_drag(drag, |d, _, _, cx| cx.new(|_| DragPreview { name: d.name.clone() }))
            .child(
                div().flex().items_center().gap(px(12.)).min_w_0().child(art(&inst.art, 52., 10.)).child(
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
                        .child(div().text_size(px(12.)).text_color(c.muted).truncate().child(inst.version_label())),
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
                            .child(live_icon(status_icon, 14., status_color))
                            .child(
                                div()
                                    .id(SharedString::from(format!("card-status-{}", inst.id)))
                                    .truncate()
                                    .tooltip(move |w, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(status_tip.clone()).build(w, cx)
                                    })
                                    .child(status_text),
                            ),
                    )
                    .child(self.hours_badge(inst, cx))
                    .when(inst.bedrock.is_none(), |d| d.child(self.shield(inst, cx)))
                    .child(self.card_action(inst, &status, cx)),
            )
            .into_any_element()
    }

    /// List view row (fixed height).
    fn render_row(&self, inst: &InstanceVm, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let status = effective_status(inst, cx);
        let id = inst.id.clone();
        let menu_id = inst.id.clone();
        let (status_icon, status_text, status_color) = self.status_parts(inst, &status, cx);
        let name: SharedString = inst.name.clone().into();
        let drag = DraggedInstance { id: inst.id.clone(), name: name.clone() };
        div()
            .id(SharedString::from(format!("row-{}", inst.id)))
            .flex()
            .items_center()
            .gap(px(12.))
            .size_full()
            .px(px(12.))
            .rounded(px(10.))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .cursor_pointer()
            .hover(move |s| s.border_color(c.border_strong))
            .on_click(click(cx, move |this, _, cx| {
                this.navigate(Route::Instance { id: id.clone(), tab: InstanceTab::Content }, cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.open_instance_menu(&menu_id, ev, cx)),
            )
            .on_drag(drag, |d, _, _, cx| cx.new(|_| DragPreview { name: d.name.clone() }))
            .child(art(&inst.art, 36., 8.))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(div().w(px(160.)).truncate().text_size(px(12.)).text_color(c.muted).child(inst.version_label()))
            .child(
                div()
                    .w(px(170.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(status_color)
                    .child(live_icon(status_icon, 14., status_color))
                    .child(div().truncate().child(status_text)),
            )
            .child(self.hours_badge(inst, cx))
            .when(inst.bedrock.is_none(), |d| d.child(self.shield(inst, cx)))
            .child(self.card_action(inst, &status, cx))
            .into_any_element()
    }
}

/// Quick join section of a play menu: "Join server" with the instance's servers and "Open world"
/// with its most recent worlds (only on versions that can open a world from the launcher). Empty
/// while the entries are still loading or when there are none.
pub fn quick_join_entries(inst: &InstanceVm, disabled: bool, cx: &mut Context<HermesApp>) -> Vec<MenuEntry> {
    let Some(quick) = crate::services::quick_join::ensure(inst, cx) else { return Vec::new() };
    let (servers, worlds) = quick.menu_items(&inst.mc_version);
    let mut entries = Vec::new();
    if !servers.is_empty() {
        entries.push(MenuEntry::Header(t(cx, "action-join-server")));
        for server in servers {
            let (iid, address) = (inst.id.clone(), server.address.clone());
            entries.push(
                MenuEntry::item(IconName::LogIn, server.name.clone(), move |_, _, cx| {
                    let opts = LaunchOptions { server: Some(address.clone()), ..Default::default() };
                    AppModels::get(cx).sessions.update(cx, |s, cx| s.play(&iid, opts, cx));
                })
                .disabled(disabled),
            );
        }
    }
    if !worlds.is_empty() {
        entries.push(MenuEntry::Header(t(cx, "action-open-world")));
        for world in worlds {
            let (iid, folder) = (inst.id.clone(), world.folder.clone());
            entries.push(
                MenuEntry::item(IconName::TreePine, world.name.clone(), move |_, _, cx| {
                    let opts = LaunchOptions { world: Some(folder.clone()), ..Default::default() };
                    AppModels::get(cx).sessions.update(cx, |s, cx| s.play(&iid, opts, cx));
                })
                .disabled(disabled),
            );
        }
    }
    entries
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
