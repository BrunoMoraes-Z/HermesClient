//! Tasks popover (jobs from the [`JobManager`](crate::services::JobManager)) and the toast stack.

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use hermes_core::Stage;
use hermes_core::jobs::{JobState, Progress};

use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::services::jobs::Job;
use crate::services::{AppModels, ToastKind};
use crate::theme::colors;
use crate::ui::widgets::{icon, icon_button, live_icon, progress_bar};

/// Fluent id of a job stage.
pub fn stage_label(stage: &Stage, cx: &App) -> SharedString {
    let id = match stage {
        Stage::ResolvingVersion => "stage-resolving-version",
        Stage::DownloadingLibraries => "stage-downloading-libraries",
        Stage::DownloadingAssets => "stage-downloading-assets",
        Stage::DownloadingClient => "stage-downloading-client",
        Stage::InstallingLoader => "stage-installing-loader",
        Stage::InstallingJava => "stage-installing-java",
        Stage::ExtractingNatives => "stage-extracting-natives",
        Stage::VerifyingFiles => "stage-verifying-files",
        Stage::ScanningContent => "stage-scanning-content",
        Stage::DownloadingContent => "stage-downloading-content",
        Stage::Launching => "stage-launching",
        Stage::Custom(s) if s.is_empty() => "stage-preparing",
        // Local server installs (`hermes-local-servers`).
        Stage::Custom(s) if s == "server-download" => "stage-server-download",
        Stage::Custom(s) if s == "server-extract" => "stage-server-extract",
        Stage::Custom(s) => return s.clone().into(),
    };
    t(cx, id)
}

/// `12.5 / 48 MB` or `142 / 230` (locale-aware numbers).
pub fn progress_detail(p: &Progress, cx: &App) -> Option<String> {
    let i18n = cx.global::<I18n>();
    if let Some(total) = p.bytes_total.filter(|t| *t > 0) {
        let mb = |b: u64| i18n.number(b as f64 / 1_048_576.0, 1);
        return Some(format!("{} / {} MB", mb(p.bytes_done), mb(total)));
    }
    (p.items_total > 0)
        .then(|| format!("{} / {}", i18n.number(p.items_done.into(), 0), i18n.number(p.items_total.into(), 0)))
}

impl HermesApp {
    pub fn render_tasks(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let jobs = AppModels::get(cx).jobs;
        let ids: Vec<hermes_core::jobs::JobId> = jobs.read(cx).jobs().map(|j| j.id).collect();
        let rows: Vec<AnyElement> = ids.into_iter().filter_map(|id| job_row(id, cx)).collect();
        let active = jobs.read(cx).active_count();
        let empty = rows.is_empty();
        self.scrim_transparent("tasks-scrim", cx)
            .child(
                div()
                    .id("tasks-panel")
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .absolute()
                    .top(px(52.))
                    .right(px(20.))
                    .w(px(380.))
                    .max_h(px(520.))
                    .flex()
                    .flex_col()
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
                            .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(t(cx, "tasks-title")))
                            .child(div().text_size(px(12.)).text_color(c.muted).child(ta(
                                cx,
                                "tasks-active",
                                crate::args![("count", active as i64)],
                            ))),
                    )
                    .child(
                        div()
                            .id("tasks-list")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(rows)
                            .when(empty, |d| d.child(div().p(px(16.)).text_color(c.muted).child(t(cx, "tasks-empty")))),
                    )
                    .child(
                        div().flex().items_center().px(px(14.)).py(px(10.)).border_t_1().border_color(c.border).child(
                            div()
                                .id("tasks-clear")
                                .text_size(px(12.))
                                .text_color(c.accent)
                                .cursor_pointer()
                                .child(t(cx, "tasks-clear-finished"))
                                .on_click(move |_, _, cx| jobs.update(cx, |m, cx| m.clear_finished(cx))),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn scrim_transparent(&self, id: &'static str, cx: &mut Context<Self>) -> gpui_kit::Stateful<gpui_kit::Div> {
        div().id(id).absolute().inset_0().occlude().on_click(cx.listener(|this, _, w, cx| this.close_overlay(w, cx)))
    }
}

fn job_row(job_id: hermes_core::jobs::JobId, cx: &mut Context<HermesApp>) -> Option<AnyElement> {
    let c = colors(cx);
    let jobs = AppModels::get(cx).jobs;
    let snapshot = JobView::of(jobs.read(cx).get(job_id)?);
    let job = &snapshot;
    let i18n = cx.global::<I18n>();
    let title: SharedString = i18n.message(&job.request.title).into();
    let id = job.id;
    let (j1, j2, j3) = (jobs.clone(), jobs.clone(), jobs.clone());
    let (glyph, fg, detail, fraction): (IconName, _, SharedString, Option<f32>) = match &job.state {
        JobState::Queued => (IconName::Clock, c.muted, t(cx, "tasks-queued"), None),
        JobState::Running { stage, progress } => {
            let mut d = stage_label(stage, cx).to_string();
            if let Some(extra) = job
                .live
                .detail
                .as_ref()
                .map(|m| cx.global::<I18n>().message(m))
                .or_else(|| progress_detail(progress, cx))
            {
                d = format!("{d} · {extra}");
            }
            if let Some(f) = progress.fraction {
                d = format!("{d} · {}%", (f * 100.).round() as u32);
            }
            (IconName::LoaderCircle, c.accent, d.into(), Some(progress.fraction.unwrap_or(0.)))
        }
        JobState::Retrying { attempt, .. } => (
            IconName::RefreshCw,
            c.warning,
            ta(cx, "tasks-retrying", crate::args![("attempt", i64::from(*attempt))]),
            None,
        ),
        JobState::Paused => (IconName::Pause, c.muted, t(cx, "tasks-paused"), None),
        JobState::Succeeded => (IconName::CircleCheck, c.success, t(cx, "tasks-done"), None),
        JobState::Failed { error, .. } => {
            (IconName::TriangleAlert, c.danger, cx.global::<I18n>().message(&error.message).into(), None)
        }
        JobState::Cancelled => (IconName::CircleX, c.muted, t(cx, "tasks-cancelled"), None),
    };
    let failed = matches!(job.state, JobState::Failed { .. });
    let retryable = matches!(job.state, JobState::Failed { retryable: true, .. } | JobState::Cancelled);
    let active = job.is_active();
    let technical = match &job.state {
        JobState::Failed { error, .. } => Some(error.technical.clone()),
        _ => None,
    };
    let action_buttons = match &job.state {
        JobState::Failed { error, .. } => {
            crate::ui::missing_files::error_action_buttons(id.0, job.request.instance.clone(), &error.actions, cx)
        }
        _ => None,
    };
    div()
        .flex()
        .gap(px(10.))
        .px(px(14.))
        .py(px(10.))
        .border_b_1()
        .border_color(c.border)
        .child(div().pt(px(1.)).child(live_icon(glyph, 16., fg)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(if failed {
                    ta(cx, "tasks-failed", crate::args![("title", title.to_string())])
                } else {
                    title
                }))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(if failed { c.danger } else { c.muted })
                        .line_clamp(2)
                        .child(detail),
                )
                .when_some(action_buttons, |d, b| d.child(b))
                .when_some(fraction, |d, f| d.child(progress_bar(f, 290., &c))),
        )
        .child(
            div()
                .flex()
                .gap(px(2.))
                .when(active, |d| {
                    d.child(
                        icon_button(SharedString::from(format!("job-cancel-{}", id.0)), IconName::X, 26., false, cx)
                            .on_click(move |_, _, cx| j1.update(cx, |m, cx| m.cancel(id, cx))),
                    )
                })
                .when(retryable, |d| {
                    d.child(
                        icon_button(
                            SharedString::from(format!("job-retry-{}", id.0)),
                            IconName::RotateCcw,
                            26.,
                            false,
                            cx,
                        )
                        .on_click(move |_, _, cx| j2.update(cx, |m, cx| m.retry(id, cx))),
                    )
                })
                .when_some(technical, |d, tech| {
                    d.child(
                        icon_button(SharedString::from(format!("job-copy-{}", id.0)), IconName::Copy, 26., false, cx)
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(tech.clone()))),
                    )
                })
                .when(!active, |d| {
                    d.child(
                        icon_button(
                            SharedString::from(format!("job-dismiss-{}", id.0)),
                            IconName::Trash,
                            26.,
                            false,
                            cx,
                        )
                        .on_click(move |_, _, cx| j3.update(cx, |m, cx| m.dismiss(id, cx))),
                    )
                }),
        )
        .into_any_element()
        .into()
}

/// Copy of the job fields a row needs (the row is built while `cx` is borrowed mutably).
struct JobView {
    id: hermes_core::jobs::JobId,
    request: crate::services::JobRequest,
    state: JobState,
    live: crate::services::jobs::LiveProgress,
    active: bool,
}

impl JobView {
    fn of(j: &Job) -> Self {
        Self {
            id: j.id,
            request: j.request.clone(),
            state: j.state.clone(),
            live: j.live.clone(),
            active: j.is_active(),
        }
    }

    fn is_active(&self) -> bool {
        self.active
    }
}

/// Toast stack at the bottom-right of the content area.
pub fn render_toasts(cx: &mut Context<HermesApp>) -> Option<AnyElement> {
    let toasts = AppModels::get(cx).toasts;
    let items = toasts.read(cx).items.clone();
    if items.is_empty() {
        return None;
    }
    let c = colors(cx);
    let rows: Vec<AnyElement> = items
        .into_iter()
        .map(|toast| {
            let (glyph, fg) = match toast.kind {
                ToastKind::Info => (IconName::Info, c.accent),
                ToastKind::Success => (IconName::CircleCheck, c.success),
                ToastKind::Warning => (IconName::TriangleAlert, c.warning),
                ToastKind::Error => (IconName::TriangleAlert, c.danger),
            };
            let id = toast.id;
            let t2 = toasts.clone();
            let text: SharedString = cx.global::<I18n>().message(&toast.message).into();
            // One action sits on the right; several go on their own line under the text.
            let many = toast.actions.len() > 1;
            let buttons: Vec<AnyElement> = toast
                .actions
                .iter()
                .enumerate()
                .map(|(i, action)| {
                    let label: SharedString = cx.global::<I18n>().message(&action.label).into();
                    let (action, t1) = (action.clone(), toasts.clone());
                    div()
                        .id(SharedString::from(format!("toast-action-{id}-{i}")))
                        .flex_none()
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .text_color(c.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(move |s| s.bg(c.surface3))
                        .child(label)
                        .on_click(move |_, _, cx| {
                            (action.run)(cx);
                            t1.update(cx, |t, cx| t.dismiss(id, cx));
                        })
                        .into_any_element()
                })
                .collect();
            let (inline, below) = if many { (Vec::new(), buttons) } else { (buttons, Vec::new()) };
            div()
                .id(SharedString::from(format!("toast-{id}")))
                .occlude()
                .flex()
                .items_center()
                .gap(px(10.))
                .w(px(380.))
                .min_h(px(44.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(10.))
                .bg(c.surface2)
                .border_1()
                .border_color(if toast.kind == ToastKind::Warning { c.warning.opacity(0.5) } else { c.border_strong })
                .child(icon(glyph, 16., fg))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(div().line_clamp(3).child(text))
                        .when(!below.is_empty(), |d| {
                            d.child(div().flex().flex_wrap().gap(px(2.)).ml(px(-8.)).children(below))
                        }),
                )
                .children(inline)
                .when_some(toast.detail.clone(), |d, tech| {
                    d.child(
                        icon_button(SharedString::from(format!("toast-copy-{id}")), IconName::Copy, 24., false, cx)
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(tech.clone()))),
                    )
                })
                .child(
                    icon_button(SharedString::from(format!("toast-close-{id}")), IconName::X, 24., false, cx)
                        .on_click(move |_, _, cx| t2.update(cx, |t, cx| t.dismiss(id, cx))),
                )
                .into_any_element()
        })
        .collect();
    Some(
        div().absolute().bottom(px(20.)).right(px(20.)).flex().flex_col().gap(px(8.)).children(rows).into_any_element(),
    )
}
