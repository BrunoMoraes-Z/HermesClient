//! Instance → Content → Jar mods (legacy versions ≤ 1.5.2, alpha/beta): the ordered list of zips
//! merged into `minecraft.jar` (`instance.toml` `jar_mods`). "Add to Minecraft.jar…" (validated by
//! `hermes_launch::legacy::modloader`: recognises the archived ModLoader releases and warns on a
//! version mismatch), "Install ModLoaderMP" (archived on Modrinth) as a job, reorder, enable/disable
//! and remove with undo. ModLoader itself is not redistributable: the empty state says so.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, SharedString, Stateful, StatefulInteractiveElement, Styled, Task, WeakEntity, Window, div, px,
};
use hermes_core::instance::InstanceConfig;
use hermes_core::jobs::JobKind;
use hermes_core::{Localize, Message};
use hermes_launch::legacy::modloader::{AddedJarMod, JarModKind, JarModNotice};

use crate::app::{HermesApp, click};
use crate::i18n::{I18n, t, ta};
use crate::model::InstanceVm;
use crate::services::jarmods::{self as svc, JarModOrigin, JarModStatus, JarModVm};
use crate::services::toasts::{ToastAction, ToastKind};
use crate::services::{AppModels, JobRequest, Services, user_error};
use crate::theme::colors;
use crate::ui::instance::running_lock_banner;
use crate::ui::kit::{Tone, banner, format_bytes};
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, button, icon, icon_button, section_label, tag};

const COL_ORDER: f32 = 32.;
const COL_TOGGLE: f32 = 64.;
const COL_TYPE: f32 = 170.;
const COL_SOURCE: f32 = 122.;
const COL_STATUS: f32 = 170.;
const COL_ACTIONS: f32 = 124.;
const ROW_HEIGHT: f32 = 52.;

/// Jar mods state (one instance at a time).
pub struct JarModsState {
    instance_id: String,
    /// The config the rows were loaded from (reloads when the instance list saves a new one).
    config: Option<Arc<InstanceConfig>>,
    pub rows: Vec<JarModVm>,
    pub loading: bool,
    /// What the last add/install reported (dismissible).
    pub notices: Vec<(Tone, Message)>,
    load_task: Option<Task<()>>,
}

impl JarModsState {
    fn new() -> Self {
        Self {
            instance_id: String::new(),
            config: None,
            rows: Vec::new(),
            loading: false,
            notices: Vec::new(),
            load_task: None,
        }
    }

    fn ensure(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) {
        let same_cfg = match (&self.config, &inst.config) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if self.instance_id == inst.id && same_cfg {
            return;
        }
        if self.instance_id != inst.id {
            self.notices.clear();
            self.rows.clear();
        }
        self.instance_id = inst.id.clone();
        self.config = inst.config.clone();
        self.reload(inst, cx);
    }

    fn reload(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) {
        let (Some(dir), Some(cfg)) = (inst.dir.clone(), inst.config.clone()) else {
            // Mock mode.
            self.rows = crate::mock::jar_mods(&inst.id);
            if let Some(r) = self.rows.iter().find(|r| matches!(r.status, JarModStatus::Mismatch { .. })) {
                let JarModStatus::Mismatch { built_for } = &r.status else { return };
                self.notices = vec![notice(&JarModNotice::GameMismatch {
                    file: r.file_name.clone(),
                    built_for: built_for.clone(),
                    instance: inst.mc_version.clone(),
                })];
            }
            cx.notify();
            return;
        };
        self.loading = true;
        let id = inst.id.clone();
        let task = crate::rt::spawn_blocking(cx, move || svc::load(&dir, &cfg));
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.instance_id != id {
                    return;
                }
                s.loading = false;
                match result {
                    Ok(rows) => s.rows = rows,
                    Err(e) => tracing::warn!("could not read the jar mods: {e}"),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn notice(n: &JarModNotice) -> (Tone, Message) {
    let tone = match n {
        JarModNotice::GameMismatch { .. } | JarModNotice::NeedsModLoader { .. } | JarModNotice::UnknownBuild { .. } => {
            Tone::Warning
        }
        JarModNotice::VerifiedRelease { .. } => Tone::Success,
        JarModNotice::Replaced { .. } | JarModNotice::Flattened { .. } => Tone::Info,
    };
    (tone, n.message())
}

fn state(app: &mut HermesApp, cx: &mut Context<HermesApp>) -> Entity<JarModsState> {
    app.screen::<JarModsState>(cx, |cx| cx.new(|_| JarModsState::new()))
}

fn kind_label(r: &JarModVm, cx: &App) -> SharedString {
    match (r.kind, &r.version) {
        (Some(JarModKind::ModLoader), Some(v)) => {
            ta(cx, "jarmods-kind-modloader", crate::args![("version", v.clone())])
        }
        (Some(JarModKind::ModLoader), None) => t(cx, "jarmods-kind-modloader-unknown"),
        (Some(JarModKind::ModLoaderMp), _) => t(cx, "jarmods-kind-modloadermp"),
        (Some(JarModKind::Forge), _) => t(cx, "jarmods-kind-forge"),
        (Some(JarModKind::Other), _) => t(cx, "jarmods-kind-other"),
        (None, _) => "—".into(),
    }
}

impl HermesApp {
    /// Number of jar mods of the instance (loads the list on first use).
    pub fn jar_mod_count(&mut self, inst: &InstanceVm, cx: &mut Context<Self>) -> usize {
        let st = state(self, cx);
        st.update(cx, |s, cx| s.ensure(inst, cx));
        st.read(cx).rows.len()
    }

    /// The Jar mods view of the Content tab (`kind_tabs`: the Mods/Resource packs/... switcher).
    pub fn render_jar_mods(
        &mut self,
        inst: &InstanceVm,
        kind_tabs: Vec<Stateful<Div>>,
        locked: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let st = state(self, cx);
        st.update(cx, |s, cx| s.ensure(inst, cx));
        let (rows, loading, notices) = {
            let s = st.read(cx);
            (s.rows.clone(), s.loading, s.notices.clone())
        };
        let mp_offer = svc::modloader_mp_offer(&inst.mc_version, &rows);
        let busy = AppModels::get(cx).jobs.read(cx).is_locked(&inst.id);
        let locked = locked || busy;

        let iid = inst.id.clone();
        let iid2 = inst.id.clone();
        let add_button = |id: &'static str, cx: &mut Context<Self>| {
            let iid = iid.clone();
            button(id, ButtonKind::Primary, Some(IconName::FilePlus), t(cx, "jarmods-add"), false, cx)
                .when(locked, |b| b.opacity(0.5).cursor_default())
                .when(!locked, |b| b.on_click(click(cx, move |this, _, cx| this.add_jar_mod(&iid, cx))))
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .children(kind_tabs)
            .child(div().flex_1())
            .when_some(mp_offer.filter(|_| !rows.is_empty()), |d, mp| {
                d.child(
                    button(
                        "jarmods-install-mp",
                        ButtonKind::Secondary,
                        Some(IconName::Download),
                        ta(cx, "jarmods-install-mp", crate::args![("version", mp.version)]),
                        false,
                        cx,
                    )
                    .when(locked, |b| b.opacity(0.5).cursor_default())
                    .when(!locked, |b| b.on_click(click(cx, move |this, _, cx| this.install_modloader_mp(&iid2, cx)))),
                )
                .child(div().w(px(6.)))
            })
            .child(add_button("jarmods-add", cx));

        let notice_banners: Vec<AnyElement> = notices
            .iter()
            .enumerate()
            .map(|(i, (tone, msg))| {
                let text: SharedString = cx.global::<I18n>().message(msg).into();
                let entity = st.downgrade();
                let dismiss = icon_button(("jarmods-notice-dismiss", i), IconName::X, 24., false, cx).on_click(
                    move |_, _, cx| {
                        let _ = entity.update(cx, |s, cx| {
                            if i < s.notices.len() {
                                s.notices.remove(i);
                            }
                            cx.notify();
                        });
                    },
                );
                banner(*tone, text, Some(dismiss.into_any_element()), &c).into_any_element()
            })
            .collect();

        let body: AnyElement = if rows.is_empty() {
            if loading {
                div().p(px(24.)).text_color(c.muted).child(t(cx, "content-loading")).into_any_element()
            } else {
                self.render_jar_mods_empty(inst, add_button("jarmods-empty-add", cx), cx)
            }
        } else {
            let row_elems: Vec<AnyElement> =
                rows.iter().enumerate().map(|(i, r)| self.render_jar_mod_row(i, r, &rows, locked, cx)).collect();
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
                        .child(div().w(px(COL_ORDER)).child(section_label(t(cx, "jarmods-col-order"), &c)))
                        .child(div().w(px(COL_TOGGLE)).child(section_label(t(cx, "content-col-active"), &c)))
                        .child(div().flex_1().child(section_label(t(cx, "content-col-name"), &c)))
                        .child(div().w(px(COL_TYPE)).child(section_label(t(cx, "jarmods-col-type"), &c)))
                        .child(div().w(px(COL_SOURCE)).child(section_label(t(cx, "content-col-source"), &c)))
                        .child(div().w(px(COL_STATUS)).child(section_label(t(cx, "content-col-status"), &c)))
                        .child(div().w(px(COL_ACTIONS))),
                )
                .children(row_elems)
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .px(px(28.))
            .py(px(18.))
            .when_some(running_lock_banner(&inst.id, cx), |d, b| d.child(b))
            .child(header)
            .when(!rows.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(icon(IconName::Layers, 14., c.muted))
                        .child(t(cx, "jarmods-hint")),
                )
            })
            .children(notice_banners)
            .child(body)
            .into_any_element()
    }

    fn render_jar_mods_empty(&self, inst: &InstanceVm, add: Stateful<Div>, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .py(px(36.))
            .px(px(28.))
            .rounded(px(12.))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .child(
                div().flex().items_center().justify_center().size(px(48.)).rounded(px(12.)).bg(c.surface2).child(icon(
                    IconName::Puzzle,
                    22.,
                    c.muted,
                )),
            )
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "jarmods-empty-title")))
            .child(div().max_w(px(620.)).text_center().text_color(c.muted).child(ta(
                cx,
                "jarmods-empty-body",
                crate::args![("game", inst.mc_version.clone())],
            )))
            .child(
                div()
                    .max_w(px(620.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(c.subtle)
                    .child(t(cx, "jarmods-empty-order")),
            )
            .child(div().pt(px(6.)).child(add))
            .into_any_element()
    }

    fn render_jar_mod_row(
        &self,
        index: usize,
        r: &JarModVm,
        rows: &[JarModVm],
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let dim = !r.enabled;
        let (can_up, can_down) = svc::can_move(rows, index);
        let is_loader = matches!(r.kind, Some(JarModKind::ModLoader | JarModKind::ModLoaderMp | JarModKind::Forge));
        let glyph = match r.kind {
            Some(JarModKind::ModLoader | JarModKind::ModLoaderMp) => IconName::Puzzle,
            Some(JarModKind::Forge) => IconName::Hammer,
            Some(JarModKind::Other) => IconName::Package,
            None => IconName::FileArchive,
        };
        let (glyph_fg, glyph_bg) = if is_loader { (c.accent, c.accent_soft) } else { (c.muted, c.surface2) };
        let source: SharedString = match r.origin {
            JarModOrigin::User => t(cx, "jarmods-source-user"),
            JarModOrigin::Modrinth => t(cx, "jarmods-source-modrinth"),
            JarModOrigin::Technic => t(cx, "jarmods-source-technic"),
            JarModOrigin::Imported => t(cx, "jarmods-source-imported"),
        };
        let status_text = |icon_name: IconName, fg, label: SharedString| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .text_size(px(12.))
                .text_color(c.muted)
                .child(icon(icon_name, 14., fg))
                .child(div().truncate().child(label))
                .into_any_element()
        };
        let status: AnyElement = match &r.status {
            JarModStatus::Missing => {
                tag(t(cx, "jarmods-status-missing"), Some(IconName::CircleX), c.danger, c.danger_soft)
                    .into_any_element()
            }
            JarModStatus::Invalid => {
                tag(t(cx, "jarmods-status-invalid"), Some(IconName::CircleX), c.danger, c.danger_soft)
                    .into_any_element()
            }
            _ if !r.enabled => tag(t(cx, "content-status-disabled"), None, c.subtle, c.surface2).into_any_element(),
            JarModStatus::Mismatch { built_for } => tag(
                ta(cx, "jarmods-status-mismatch", crate::args![("version", built_for.clone())]),
                Some(IconName::TriangleAlert),
                c.warning,
                c.warning_soft,
            )
            .into_any_element(),
            JarModStatus::NeedsModLoader => {
                tag(t(cx, "jarmods-status-needs-modloader"), Some(IconName::TriangleAlert), c.warning, c.warning_soft)
                    .into_any_element()
            }
            JarModStatus::Verified => status_text(IconName::ShieldCheck, c.success, t(cx, "jarmods-status-verified")),
            JarModStatus::UnknownBuild => status_text(IconName::Shield, c.subtle, t(cx, "jarmods-status-unknown")),
            JarModStatus::Ok => status_text(IconName::CircleCheck, c.subtle, t(cx, "jarmods-status-ready")),
        };
        let subtitle: SharedString = if r.status == JarModStatus::Missing {
            r.path.clone().into()
        } else if r.before_loader {
            format!("{} · {}", format_bytes(r.size, cx), t(cx, "jarmods-before-loader")).into()
        } else {
            format_bytes(r.size, cx).into()
        };
        let path = r.path.clone();
        let path_up = r.path.clone();
        let path_down = r.path.clone();
        let path_rm = r.path.clone();
        let abs = r.abs.clone();
        let entity = cx.entity();
        let arrow = |id: (&'static str, usize), glyph: IconName, enabled: bool, cx: &mut Context<Self>| {
            icon_button(id, glyph, 28., false, cx).when(!enabled, |b| b.opacity(0.35).cursor_default())
        };
        div()
            .id(("jarmod-row", index))
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(14.))
            .border_b_1()
            .border_color(c.border)
            .hover(move |s| s.bg(c.surface2))
            .child(div().w(px(COL_ORDER)).text_size(px(12.)).text_color(c.subtle).child((index + 1).to_string()))
            .child(div().w(px(COL_TOGGLE)).child(
                toggle_switch(("jarmod-toggle", index)).checked(r.enabled).disabled(locked).on_click(
                    move |on, _, cx| {
                        let on = *on;
                        let path = path.clone();
                        entity.update(cx, |this, cx| this.set_jar_mod_enabled(&path, on, cx))
                    },
                ),
            ))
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
                            .bg(glyph_bg)
                            .when(dim, |d| d.opacity(0.5))
                            .child(icon(glyph, 16., glyph_fg)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if dim { c.subtle } else { c.text })
                                    .child(r.file_name.clone()),
                            )
                            .child(div().truncate().text_size(px(12.)).text_color(c.subtle).child(subtitle)),
                    ),
            )
            .child(
                div()
                    .w(px(COL_TYPE))
                    .pr(px(8.))
                    .truncate()
                    .text_color(if dim { c.subtle } else { c.text })
                    .child(kind_label(r, cx)),
            )
            .child(div().w(px(COL_SOURCE)).flex().pr(px(8.)).child(tag(source, None, c.muted, c.surface2)))
            .child(div().w(px(COL_STATUS)).flex().min_w_0().pr(px(8.)).child(status))
            .child(
                div()
                    .w(px(COL_ACTIONS))
                    .flex()
                    .justify_end()
                    .gap(px(2.))
                    .child(
                        arrow(("jarmod-up", index), IconName::ChevronUp, can_up && !locked, cx)
                            .when(can_up && !locked, |b| {
                                b.on_click(click(cx, move |this, _, cx| this.move_jar_mod(&path_up, true, cx)))
                            }),
                    )
                    .child(
                        arrow(("jarmod-down", index), IconName::ChevronDown, can_down && !locked, cx)
                            .when(can_down && !locked, |b| {
                                b.on_click(click(cx, move |this, _, cx| this.move_jar_mod(&path_down, false, cx)))
                            }),
                    )
                    .child(icon_button(("jarmod-folder", index), IconName::FolderSearch, 28., false, cx).on_click(
                        move |_, _, cx| {
                            if let Some(p) = abs.as_ref().filter(|p| p.exists()) {
                                cx.reveal_path(p);
                            }
                        },
                    ))
                    .child(arrow(("jarmod-remove", index), IconName::Trash, !locked, cx).when(!locked, |b| {
                        b.on_click(click(cx, move |this, _, cx| this.remove_jar_mod(&path_rm, cx)))
                    })),
            )
            .into_any_element()
    }

    fn jar_mods_instance(&self, cx: &App) -> Option<InstanceVm> {
        let st = self.screen_existing::<JarModsState>(cx)?;
        let id = st.read(cx).instance_id.clone();
        AppModels::get(cx).instances.read(cx).get(&id).cloned()
    }

    /// Mock mode: edits the rows in memory.
    fn edit_mock_rows(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Vec<JarModVm>)) {
        if let Some(st) = self.screen_existing::<JarModsState>(cx) {
            st.update(cx, |s, cx| {
                f(&mut s.rows);
                cx.notify();
            });
        }
    }

    fn set_jar_mod_enabled(&mut self, path: &str, on: bool, cx: &mut Context<Self>) {
        let Some(inst) = self.jar_mods_instance(cx) else { return };
        if inst.config.is_none() {
            let path = path.to_owned();
            self.edit_mock_rows(cx, |rows| rows.iter_mut().filter(|r| r.path == path).for_each(|r| r.enabled = on));
            return;
        }
        let path = path.to_owned();
        AppModels::get(cx).instances.update(cx, |l, cx| {
            l.edit_config(
                &inst.id,
                |c| {
                    svc::set_enabled(c, &path, on);
                },
                cx,
            )
        });
    }

    fn move_jar_mod(&mut self, path: &str, up: bool, cx: &mut Context<Self>) {
        let Some(inst) = self.jar_mods_instance(cx) else { return };
        let path = path.to_owned();
        if inst.config.is_none() {
            self.edit_mock_rows(cx, |rows| {
                let Some(i) = rows.iter().position(|r| r.path == path) else { return };
                let (can_up, can_down) = svc::can_move(rows, i);
                match up {
                    true if can_up => rows.swap(i, i - 1),
                    false if can_down => rows.swap(i, i + 1),
                    _ => {}
                }
            });
            return;
        }
        AppModels::get(cx).instances.update(cx, |l, cx| {
            l.edit_config(
                &inst.id,
                |c| {
                    svc::move_entry(c, &path, up);
                },
                cx,
            )
        });
    }

    /// Removes the entry (its copied file goes to the trash) with a 10 s "Undo".
    fn remove_jar_mod(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(inst) = self.jar_mods_instance(cx) else { return };
        let path = path.to_owned();
        let (Some(dir), Some(cfg)) = (inst.dir.clone(), inst.config.clone()) else {
            self.edit_mock_rows(cx, |rows| rows.retain(|r| r.path != path));
            return;
        };
        if inst.read_only {
            return;
        }
        let trash = Services::get(cx).repo.trash();
        let task = crate::rt::spawn_blocking(cx, move || {
            let mut cfg = (*cfg).clone();
            svc::remove(&dir, &mut cfg, &path, &trash).map(|r| (cfg, r))
        });
        let id = inst.id.clone();
        cx.spawn(async move |_, cx| {
            let result = task.await;
            cx.update(|cx| match result {
                Ok(Ok((cfg, Some(removed)))) => {
                    let file = PathBuf::from(&removed.entry.path)
                        .file_name()
                        .map_or_else(|| removed.entry.path.clone(), |n| n.to_string_lossy().into_owned());
                    AppModels::get(cx).instances.update(cx, |l, cx| l.save_config(cfg, cx));
                    let undo = ToastAction {
                        label: Message::new("action-undo"),
                        run: std::rc::Rc::new(move |cx: &mut App| undo_remove_jar_mod(&id, removed.clone(), cx)),
                    };
                    AppModels::get(cx).toasts.update(cx, |t, cx| {
                        t.push(ToastKind::Info, Message::new("toast-jarmod-removed").arg("file", file), Some(undo), cx)
                    });
                }
                Ok(Ok((_, None))) => {}
                Ok(Err(e)) => {
                    let err = user_error(&e);
                    AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                }
                Err(e) => tracing::warn!("remove jar mod task failed: {e}"),
            });
        })
        .detach();
    }

    /// "Add to Minecraft.jar…": pick a zip/jar, validate and copy it, save the new order.
    fn add_jar_mod(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        let Some(inst) = AppModels::get(cx).instances.read(cx).get(instance_id).cloned() else { return };
        let (Some(dir), Some(_)) = (inst.dir.clone(), inst.config.clone()) else {
            // Mock mode: nothing to copy.
            AppModels::get(cx).toasts.update(cx, |t, cx| t.info(Message::new("toast-mock-action"), cx));
            return;
        };
        if inst.read_only {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t(cx, "jarmods-add")),
        });
        let id = inst.id.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(src) = paths.into_iter().next() else { return };
            // Re-read the config now: the picker may have stayed open for a while.
            let Some(cfg) =
                cx.update(|cx| AppModels::get(cx).instances.read(cx).get(&id).and_then(|i| i.config.clone()))
            else {
                return;
            };
            let task = cx.update(|cx| crate::rt::spawn_blocking(cx, move || svc::add(&dir, &cfg, &src)));
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok((cfg, added))) => this.jar_mod_added(cfg, added, cx),
                Ok(Err(e)) => {
                    let err = user_error(&e);
                    AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                }
                Err(e) => tracing::warn!("add jar mod task failed: {e}"),
            });
        })
        .detach();
    }

    fn jar_mod_added(&mut self, cfg: InstanceConfig, added: AddedJarMod, cx: &mut Context<Self>) {
        let weak = self.screen_existing::<JarModsState>(cx).map(|e| e.downgrade());
        jar_mod_added(cfg, added, weak, cx);
    }

    /// Downloads the archived ModLoaderMP (verified SHA-1/size) as a job.
    fn install_modloader_mp(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        let Some(inst) = AppModels::get(cx).instances.read(cx).get(instance_id).cloned() else { return };
        let Some(release) = hermes_launch::legacy::modloader::modloader_mp_for(&inst.mc_version) else { return };
        let (Some(dir), Some(cfg)) = (inst.dir.clone(), inst.config.clone()) else {
            AppModels::get(cx).toasts.update(cx, |t, cx| t.info(Message::new("toast-mock-action"), cx));
            return;
        };
        if inst.read_only {
            return;
        }
        let downloader = Services::get(cx).downloader.clone();
        let weak = self.screen_existing::<JarModsState>(cx).map(|e| e.downgrade());
        AppModels::get(cx).jobs.update(cx, |jobs, cx| {
            jobs.submit(
                JobRequest::new(
                    JobKind::UpdateContent,
                    Message::new("job-install-modloadermp").arg("version", release.version),
                )
                .instance(inst.id.clone()),
                move |ctx| {
                    let downloader = downloader.clone();
                    let dir = dir.clone();
                    let mut cfg = (*cfg).clone();
                    async move {
                        ctx.stage(hermes_core::Stage::DownloadingContent);
                        let added = hermes_launch::legacy::modloader::install_modloader_mp(
                            &downloader,
                            &dir,
                            &mut cfg,
                            &ctx.cancel,
                        )
                        .await
                        .map_err(|e| user_error(&e))?;
                        Ok((cfg, added))
                    }
                },
                move |(cfg, added): (InstanceConfig, AddedJarMod), cx| jar_mod_added(cfg, added, weak.clone(), cx),
                cx,
            );
        });
    }
}

/// Saves the config after an add/install, shows its notices and a toast.
fn jar_mod_added(cfg: InstanceConfig, added: AddedJarMod, state: Option<WeakEntity<JarModsState>>, cx: &mut App) {
    let file = std::path::Path::new(&added.jar_mod.path)
        .file_name()
        .map_or_else(|| added.jar_mod.path.clone(), |n| n.to_string_lossy().into_owned());
    AppModels::get(cx).instances.update(cx, |l, cx| l.save_config(cfg, cx));
    let notices: Vec<(Tone, Message)> = added.notices.iter().map(notice).collect();
    if let Some(st) = state.and_then(|w| w.upgrade()) {
        st.update(cx, |s, cx| {
            s.notices = notices;
            cx.notify();
        });
    }
    AppModels::get(cx)
        .toasts
        .update(cx, |t, cx| t.push(ToastKind::Success, Message::new("toast-jarmod-added").arg("file", file), None, cx));
}

fn undo_remove_jar_mod(instance_id: &str, removed: svc::Removed, cx: &mut App) {
    let Some(cfg) = AppModels::get(cx).instances.read(cx).get(instance_id).and_then(|i| i.config.clone()) else {
        return;
    };
    let trash = Services::get(cx).repo.trash();
    let task = crate::rt::spawn_blocking(cx, move || {
        let mut cfg = (*cfg).clone();
        svc::restore(&mut cfg, &removed, &trash).map(|_| cfg)
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| match result {
            Ok(Ok(cfg)) => AppModels::get(cx).instances.update(cx, |l, cx| l.save_config(cfg, cx)),
            Ok(Err(e)) => {
                let err = user_error(&e);
                AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
            }
            Err(e) => tracing::warn!("undo remove jar mod failed: {e}"),
        });
    })
    .detach();
}
