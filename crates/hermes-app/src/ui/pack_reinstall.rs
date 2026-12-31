//! "Reinstall" of Technic and FTB instances: the header button and its confirmation.

use gpui_kit::assets::IconName;
use gpui_kit::{AnyElement, App, Context, FontWeight, IntoElement, ParentElement, Styled, div, px};
use hermes_core::Message;
use hermes_core::jobs::JobKind;

use crate::app::{HermesApp, Overlay};
use crate::i18n::{t, ta};
use crate::model::InstanceVm;
use crate::services::jobs::JobRequest;
use crate::services::pack_reinstall::{self, ReinstallRequest, Reinstalled};
use crate::services::toasts::ToastKind;
use crate::services::{AppModels, Services};
use crate::theme::colors;
use crate::ui::kit::{activatable, modal};
use crate::ui::widgets::{ButtonKind, button, icon};

/// "Reinstall" next to Play, for instances installed from Technic or FTB.
pub fn header_button(inst: &InstanceVm, disabled: bool, cx: &mut Context<HermesApp>) -> Option<AnyElement> {
    let supported = inst.config.as_ref().is_some_and(|c| pack_reinstall::supports(c.source.as_ref()));
    // Mock instances have no config: `HERMES_MOCK_REINSTALL=1` shows the button for screenshots.
    let mock = inst.config.is_none() && std::env::var_os("HERMES_MOCK_REINSTALL").is_some();
    if (!supported && !mock) || inst.bedrock.is_some() {
        return None;
    }
    let id = inst.id.clone();
    let label = t(cx, "pack-reinstall-button");
    let base = button("instance-reinstall", ButtonKind::Secondary, Some(IconName::RotateCcw), label, !disabled, cx);
    Some(
        activatable(base, cx, move |this, _, cx| {
            if !disabled {
                this.pending_reinstall = Some(id.clone());
                this.overlay = Overlay::Reinstall;
                cx.notify();
            }
        })
        .into_any_element(),
    )
}

fn start(instance_id: &str, cx: &mut App) {
    let models = AppModels::get(cx);
    let Some(inst) = models.instances.read(cx).get(instance_id).cloned() else { return };
    let Some(dir) = inst.dir.clone() else { return };
    if models.sessions.read(cx).is_running(&inst.id) || models.jobs.read(cx).is_locked(&inst.id) {
        return;
    }
    let services = Services::get(cx);
    let request = ReinstallRequest {
        instance_id: inst.id.clone(),
        instance_dir: dir,
        dirs: services.dirs.clone(),
        http: services.http.clone(),
        parallel: cx.global::<crate::settings::AppSettings>().config.downloads.max_parallel,
    };
    let name = inst.name.clone();
    models.jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::UpdateContent, pack_reinstall::job_title(&name)).instance(inst.id.clone()),
            move |ctx| pack_reinstall::run(request.clone(), ctx),
            move |done: Reinstalled, cx: &mut App| {
                let id = if done.missing > 0 { "pack-reinstall-done-missing" } else { "pack-reinstall-done" };
                let message = Message::new(id)
                    .arg("name", name.clone())
                    .arg("count", done.changed as i64)
                    .arg("missing", done.missing as i64);
                let kind = if done.missing > 0 { ToastKind::Warning } else { ToastKind::Info };
                let models = AppModels::get(cx);
                // The job may have rewritten `instance.toml`.
                models.instances.update(cx, |l, cx| l.refresh(cx));
                models.toasts.update(cx, |t, cx| t.push(kind, message, None, cx));
            },
            cx,
        );
    });
}

impl HermesApp {
    /// Confirmation of "Reinstall" (drawn while `Overlay::Reinstall` is open).
    pub fn render_reinstall_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let Some(id) = self.pending_reinstall.clone() else { return div().into_any_element() };
        let name = AppModels::get(cx).instances.read(cx).get(&id).map(|i| i.name.clone()).unwrap_or_default();
        let cancel = activatable(
            button("reinstall-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), false, cx),
            cx,
            |this, w, cx| this.close_reinstall(w, cx),
        );
        let confirm = activatable(
            button(
                "reinstall-confirm",
                ButtonKind::Primary,
                Some(IconName::RotateCcw),
                t(cx, "pack-reinstall-button"),
                false,
                cx,
            ),
            cx,
            move |this, w, cx| {
                start(&id, cx);
                this.close_reinstall(w, cx);
            },
        );
        let content = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(20.))
            .child(div().flex().items_center().gap(px(10.)).child(icon(IconName::RotateCcw, 18., c.accent)).child(
                div().flex_1().min_w_0().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(ta(
                    cx,
                    "pack-reinstall-title",
                    crate::args![("name", name)],
                )),
            ))
            .child(div().child(t(cx, "pack-reinstall-body")))
            .child(div().text_color(c.muted).child(t(cx, "pack-reinstall-keeps")))
            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "pack-reinstall-note")))
            .child(div().flex().justify_end().gap(px(8.)).pt(px(4.)).child(cancel).child(confirm));
        modal("reinstall", 460., content, cx, |this, w, cx| this.close_reinstall(w, cx))
    }

    fn close_reinstall(&mut self, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        self.pending_reinstall = None;
        self.close_overlay(window, cx);
    }
}
