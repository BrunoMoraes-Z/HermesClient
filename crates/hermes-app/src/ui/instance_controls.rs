//! Instance → Controls tab (prototype frame 06): `options.txt` keybinds by category, key capture,
//! conflicts, per-row and global restore, and the pending-apply state while the game runs.

use std::collections::HashSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ModifiersChangedEvent, MouseButton, MouseDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px,
};
use hermes_instance::keys::{Binding, KeyCategory, KeyCodec, KeyRef};

use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::model::InstanceVm;
use crate::services::controls::{self as svc, Controls, KeyRow};
use crate::services::{AppModels, user_error};
use crate::theme::colors;
use crate::ui::instance::running_lock_banner;
use crate::ui::widgets::{ButtonKind, button, icon, section_label};

const ROW_HEIGHT: f32 = 48.;
const CATEGORIES: [KeyCategory; 7] = [
    KeyCategory::Movement,
    KeyCategory::Gameplay,
    KeyCategory::Inventory,
    KeyCategory::Multiplayer,
    KeyCategory::Interface,
    KeyCategory::Creative,
    KeyCategory::Misc,
];

/// Selected category (`None` = mod keybinds).
type CategorySel = Option<KeyCategory>;

pub struct ControlsState {
    pub instance_id: String,
    pub controls: Controls,
    pub loaded: bool,
    pub category: CategorySel,
    /// Action being captured.
    pub capturing: Option<String>,
    pub search: Entity<InputState>,
    pub capture_focus: FocusHandle,
    /// Actions changed in this session that were deferred (game running).
    pub deferred: HashSet<String>,
    /// Whether the game was running at the last render: when it closes, pending changes are
    /// written and the keybinds re-read (the game may have changed them too).
    was_running: bool,
    task: Option<Task<()>>,
    _sub: Subscription,
}

impl ControlsState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe(&search, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            instance_id: String::new(),
            controls: Controls::default(),
            loaded: false,
            category: Some(KeyCategory::Movement),
            capturing: None,
            search,
            capture_focus: cx.focus_handle(),
            deferred: HashSet::new(),
            was_running: false,
            task: None,
            _sub: sub,
        }
    }

    fn ensure(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) {
        let running = AppModels::get(cx).sessions.read(cx).is_running(&inst.id);
        let closed = self.was_running && !running;
        self.was_running = running;
        if self.instance_id == inst.id && !closed {
            return;
        }
        self.instance_id = inst.id.clone();
        self.capturing = None;
        self.deferred.clear();
        self.reload(inst, cx);
    }

    fn reload(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) {
        self.loaded = false;
        let version = inst.mc_version.clone();
        let (Some(dir), Some(game)) = (inst.dir.clone(), inst.game_dir()) else {
            // Mock: vanilla defaults plus a conflicting mod key (prototype).
            let mut c = Controls { codec: Some(KeyCodec::Named), writable: true, ..Default::default() };
            c.rows = hermes_instance::keys::vanilla_keys_for(&version)
                .into_iter()
                .map(|d| KeyRow {
                    id: d.id.into(),
                    category: Some(d.category),
                    binding: d.default_binding(),
                    default: Some(d.default_binding()),
                })
                .collect();
            c.rows.push(KeyRow {
                id: "key.cobblemon.open_menu".into(),
                category: None,
                binding: Binding::key(KeyRef::keyboard("q")),
                default: None,
            });
            self.controls = c;
            self.loaded = true;
            cx.notify();
            return;
        };
        let id = self.instance_id.clone();
        let running = AppModels::get(cx).sessions.read(cx).is_running(&inst.id);
        let task = crate::rt::spawn_blocking(cx, move || svc::load(&dir, &game, &version, running));
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.instance_id != id {
                    return;
                }
                s.loaded = true;
                match result {
                    Ok(Ok(c)) => s.controls = c,
                    Ok(Err(e)) => {
                        let err = user_error(&e);
                        AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                    }
                    Err(e) => tracing::warn!("controls task failed: {e}"),
                }
                cx.notify();
            });
        }));
    }

    /// Applies new bindings in memory and persists them (directly or as pending changes).
    fn apply(&mut self, inst: &InstanceVm, changes: Vec<(String, Binding)>, cx: &mut Context<Self>) {
        if changes.is_empty() {
            return;
        }
        for (action, b) in &changes {
            if let Some(r) = self.controls.rows.iter_mut().find(|r| &r.id == action) {
                r.binding = b.clone();
            }
        }
        cx.notify();
        let (Some(dir), Some(game)) = (inst.dir.clone(), inst.game_dir()) else { return };
        let running = AppModels::get(cx).sessions.read(cx).is_running(&inst.id);
        let version = inst.mc_version.clone();
        let task = crate::rt::spawn_blocking(cx, {
            let changes = changes.clone();
            move || svc::save(&dir, &game, &version, &changes, running)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(true)) => {
                        // Written (with anything that was still pending).
                        s.deferred.clear();
                        s.controls.pending = 0;
                        s.controls.writable = true;
                    }
                    Ok(Ok(false)) => {
                        for (a, _) in changes {
                            s.deferred.insert(a);
                        }
                    }
                    Ok(Err(e)) => {
                        let err = user_error(&e);
                        AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                    }
                    Err(e) => tracing::warn!("controls save failed: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_capture(&mut self, inst: &InstanceVm, key: Option<KeyRef>, cx: &mut Context<Self>) {
        let Some(action) = self.capturing.take() else { return };
        if let Some(k) = key {
            let modifier = self.controls.rows.iter().find(|r| r.id == action).and_then(|r| r.binding.modifier);
            self.apply(inst, vec![(action, Binding { key: k, modifier })], cx);
        }
        cx.notify();
    }
}

fn action_label(id: &str, cx: &App) -> SharedString {
    let fid = svc::action_label_id(id);
    let i18n = cx.global::<I18n>();
    let s = i18n.t(&fid);
    if s == fid { id.trim_start_matches("key.").to_string().into() } else { s.into() }
}

fn keycap_text(b: &Binding, cx: &App) -> SharedString {
    let (fid, text) = svc::key_label(b);
    match fid {
        Some(id) => {
            let (prefix, rest) = match text.rsplit_once('+') {
                Some((p, r)) if b.modifier.is_some() => (format!("{p}+"), r.to_string()),
                _ => (String::new(), text.clone()),
            };
            format!("{prefix}{}", cx.global::<I18n>().t_args(id, crate::args![("n", rest)])).into()
        }
        None => text.into(),
    }
}

impl HermesApp {
    pub fn render_controls_tab(
        &mut self,
        inst: &InstanceVm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let st = self.screen::<ControlsState>(cx, |cx| cx.new(|cx| ControlsState::new(window, cx)));
        st.update(cx, |s, cx| s.ensure(inst, cx));
        let placeholder = t(cx, "controls-search-placeholder");
        st.update(cx, |s, cx| s.search.update(cx, |i, cx| i.set_placeholder(placeholder, window, cx)));
        let (controls, loaded, category, capturing, query, deferred, focus, search) = {
            let s = st.read(cx);
            (
                s.controls.clone(),
                s.loaded,
                s.category,
                s.capturing.clone(),
                s.search.read(cx).value().to_lowercase(),
                s.deferred.len(),
                s.capture_focus.clone(),
                s.search.clone(),
            )
        };
        let running = AppModels::get(cx).sessions.read(cx).is_running(&inst.id);
        let conflicts = svc::conflicts(&controls.rows);
        let conflicted: HashSet<&str> = conflicts.iter().flat_map(|k| k.actions.iter().map(String::as_str)).collect();

        // Category list.
        let mut cats: Vec<AnyElement> = Vec::new();
        let mut all_cats: Vec<CategorySel> = CATEGORIES.iter().map(|c| Some(*c)).collect();
        all_cats.push(None);
        for (i, cat) in all_cats.into_iter().enumerate() {
            let count = controls.rows.iter().filter(|r| r.category == cat).count();
            if count == 0 && cat != category {
                continue;
            }
            let active = cat == category;
            let label: SharedString = match cat {
                Some(k) => cx.global::<I18n>().message(&k.message()).into(),
                None => t(cx, "controls-category-mods"),
            };
            let st2 = st.clone();
            cats.push(
                div()
                    .id(("key-cat", i))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(c.surface2).font_weight(FontWeight::SEMIBOLD))
                    .when(!active, |d| d.text_color(c.muted).hover(move |s| s.bg(c.surface2)))
                    .child(div().flex_1().child(label))
                    .when(cat.is_none(), |d| {
                        d.child(
                            crate::ui::widgets::tag("BETA", None, c.warning, c.warning_soft)
                                .h(px(18.))
                                .text_size(px(10.)),
                        )
                    })
                    .child(div().text_size(px(12.)).text_color(c.subtle).child(count.to_string()))
                    .on_click(move |_, _, cx| {
                        st2.update(cx, |s, cx| {
                            s.category = cat;
                            cx.notify();
                        })
                    })
                    .into_any_element(),
            );
        }

        // Rows of the category (or search results across all).
        let rows: Vec<KeyRow> = controls
            .rows
            .iter()
            .filter(|r| {
                if query.is_empty() {
                    r.category == category
                } else {
                    action_label(&r.id, cx).to_lowercase().contains(&query)
                        || keycap_text(&r.binding, cx).to_lowercase().contains(&query)
                }
            })
            .cloned()
            .collect();
        let mut row_els: Vec<AnyElement> = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            row_els.push(self.render_key_row(
                inst,
                &st,
                i,
                r,
                capturing.as_deref() == Some(r.id.as_str()),
                conflicted.contains(r.id.as_str()),
                &focus,
                cx,
            ));
        }
        if loaded && row_els.is_empty() {
            row_els.push(div().p(px(20.)).text_color(c.muted).child(t(cx, "controls-empty")).into_any_element());
        }

        let conflict_banner = conflicts.first().map(|k| {
            let key = keycap_text(&k.binding, cx);
            let names: Vec<String> = k.actions.iter().map(|a| action_label(a, cx).to_string()).collect();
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
                .child(icon(IconName::TriangleAlert, 15., c.warning))
                .child(div().flex_1().child(ta(
                    cx,
                    "controls-conflict",
                    crate::args![
                        ("key", key.to_string()),
                        ("actions", names.join(" · ")),
                        ("count", conflicts.len() as i64)
                    ],
                )))
        });
        let pending_total = controls.pending.max(deferred);
        let pending_banner = (pending_total > 0).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(c.accent_soft)
                .child(icon(IconName::Clock, 15., c.accent))
                .child(div().flex_1().child(ta(cx, "controls-pending", crate::args![("count", pending_total as i64)])))
        });
        let codec_label = match controls.codec {
            Some(KeyCodec::Lwjgl2Numeric) => t(cx, "controls-format-legacy"),
            _ => t(cx, "controls-format-named"),
        };
        let st_reset = st.clone();
        let inst_reset = inst.clone();
        let locked = inst.read_only;
        div()
            .flex()
            .gap(px(20.))
            .px(px(28.))
            .py(px(18.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(200.))
                    .gap(px(2.))
                    .child(div().pb(px(6.)).child(section_label(t(cx, "controls-categories"), &c)))
                    .children(cats),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(12.))
                    .when_some(running_lock_banner(&inst.id, cx).filter(|_| running), |d, b| d.child(b))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(div().w(px(260.)).child(Input::new(&search).prefix(icon(
                                IconName::Search,
                                15.,
                                c.muted,
                            ))))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(px(12.))
                                    .text_color(c.subtle)
                                    .child(icon(IconName::FileText, 13., c.subtle))
                                    .child(codec_label),
                            )
                            .child(div().flex_1())
                            .child(
                                button(
                                    "controls-reset-all",
                                    ButtonKind::Secondary,
                                    Some(IconName::RotateCcw),
                                    t(cx, "controls-restore-defaults"),
                                    false,
                                    cx,
                                )
                                .when(!locked, |b| {
                                    b.on_click(move |_, _, cx| {
                                        st_reset.update(cx, |s, cx| {
                                            let changes: Vec<(String, Binding)> = s
                                                .controls
                                                .rows
                                                .iter()
                                                .filter(|r| !r.is_default())
                                                .filter_map(|r| r.default.clone().map(|d| (r.id.clone(), d)))
                                                .collect();
                                            s.apply(&inst_reset, changes, cx);
                                        })
                                    })
                                }),
                            ),
                    )
                    .when_some(conflict_banner, |d, b| d.child(b))
                    .when_some(pending_banner, |d, b| d.child(b))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .rounded(px(12.))
                            .bg(c.surface)
                            .border_1()
                            .border_color(c.border)
                            .overflow_hidden()
                            .children(row_els)
                            .when(!loaded, |d| {
                                d.child(div().p(px(20.)).text_color(c.muted).child(t(cx, "library-loading")))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .text_color(c.subtle)
                            .child(icon(IconName::Info, 13., c.subtle))
                            .child(t(cx, "controls-footer")),
                    ),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_key_row(
        &self,
        inst: &InstanceVm,
        st: &Entity<ControlsState>,
        i: usize,
        r: &KeyRow,
        capturing: bool,
        conflict: bool,
        focus: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let label = action_label(&r.id, cx);
        let key_text = keycap_text(&r.binding, cx);
        let default_text: SharedString = match &r.default {
            Some(_) if r.is_default() => t(cx, "controls-default"),
            Some(d) => ta(cx, "controls-default-is", crate::args![("key", keycap_text(d, cx).to_string())]),
            None => "".into(),
        };
        let locked = inst.read_only;
        let id = r.id.clone();
        let st_start = st.clone();
        let focus_start = focus.clone();
        let keycap = if capturing {
            let st_key = st.clone();
            let st_mod = st.clone();
            let st_mouse = st.clone();
            let (inst_k, inst_m, inst_ms) = (inst.clone(), inst.clone(), inst.clone());
            div()
                .id(("key-capture", i))
                .track_focus(focus)
                .flex()
                .items_center()
                .h(px(30.))
                .px(px(10.))
                .rounded(px(6.))
                .border_1()
                .border_color(c.accent)
                .bg(c.accent_soft)
                .text_color(c.accent)
                .font_weight(FontWeight::SEMIBOLD)
                .child(t(cx, "controls-press-key"))
                .on_key_down(move |ev: &KeyDownEvent, _, cx| {
                    cx.stop_propagation();
                    let key = ev.keystroke.key.as_str();
                    st_key.update(cx, |s, cx| match key {
                        "escape" => {
                            s.capturing = None;
                            cx.notify();
                        }
                        "backspace" => s.finish_capture(&inst_k, Some(KeyRef::Unbound), cx),
                        k => {
                            if let Some(k) = svc::key_from_gpui(k) {
                                s.finish_capture(&inst_k, Some(k), cx);
                            }
                        }
                    });
                })
                .on_modifiers_changed(move |ev: &ModifiersChangedEvent, _, cx| {
                    let m = &ev.modifiers;
                    let key = if m.shift {
                        Some("left.shift")
                    } else if m.control {
                        Some("left.control")
                    } else if m.alt {
                        Some("left.alt")
                    } else {
                        None
                    };
                    if let Some(k) = key {
                        st_mod.update(cx, |s, cx| s.finish_capture(&inst_m, Some(KeyRef::keyboard(k)), cx));
                    }
                })
                .on_mouse_down(MouseButton::Middle, move |_: &MouseDownEvent, _, cx| {
                    st_mouse.update(cx, |s, cx| s.finish_capture(&inst_ms, Some(KeyRef::Mouse(2)), cx));
                })
                .into_any_element()
        } else {
            let fg = if conflict { c.warning } else { c.text };
            div()
                .id(("keycap", i))
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(34.))
                .h(px(30.))
                .px(px(10.))
                .rounded(px(6.))
                .border_1()
                .border_color(if conflict { c.warning } else { c.border_strong })
                .bg(c.surface2)
                .text_color(fg)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(12.))
                .when(!locked, |d| d.cursor_pointer().hover(move |s| s.border_color(c.accent)))
                .child(key_text)
                .when(!locked, |d| {
                    d.on_click(cx.listener(move |_, _, window, cx| {
                        let id = id.clone();
                        st_start.update(cx, |s, cx| {
                            s.capturing = Some(id);
                            cx.notify();
                        });
                        focus_start.focus(window, cx);
                    }))
                })
                .into_any_element()
        };
        let st_reset = st.clone();
        let inst_reset = inst.clone();
        let reset_to = r.default.clone().filter(|_| !r.is_default());
        let reset_id = r.id.clone();
        div()
            .id(("key-row", i))
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(ROW_HEIGHT))
            .px(px(16.))
            .border_b_1()
            .border_color(c.border)
            .when(capturing, |d| d.bg(c.surface2))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(label))
            .when(capturing, |d| {
                d.child(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "controls-capture-hint")))
            })
            .child(keycap)
            .child(
                div()
                    .w(px(130.))
                    .flex()
                    .justify_end()
                    .text_size(px(12.))
                    .text_color(c.subtle)
                    .truncate()
                    .child(default_text),
            )
            .child(
                div()
                    .id(("key-reset", i))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(26.))
                    .rounded(px(6.))
                    .when(reset_to.is_some() && !locked, |d| d.cursor_pointer().hover(move |s| s.bg(c.surface3)))
                    .child(icon(IconName::RotateCcw, 14., if reset_to.is_some() { c.text } else { c.subtle }))
                    .when_some(reset_to.filter(|_| !locked), |d, def| {
                        d.on_click(move |_, _, cx| {
                            let (id, def) = (reset_id.clone(), def.clone());
                            st_reset.update(cx, |s, cx| s.apply(&inst_reset, vec![(id, def)], cx))
                        })
                    }),
            )
            .into_any_element()
    }
}
