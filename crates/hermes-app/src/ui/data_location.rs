//! Data location UI: the Folders section of Settings → Downloads and storage and the modal
//! "move data" dialog (first-run migration offer, confirmation, progress, result, fallback notice).
//! State and logic: [`crate::services::data_location`].

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, IntoElement, ParentElement, PathPromptOptions, SharedString, Styled, Window,
    div, px,
};
use hermes_store::location::{Fallback, Location, Target};

use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::services::Services;
use crate::services::data_location::{self as svc, DataLocationModel, Dialog, PlanState};
use crate::theme::colors;
use crate::ui::kit::{Tone, activatable, banner, field_label, format_bytes, modal, mono, pill, section, setting_row};
use crate::ui::widgets::{ButtonKind, button, icon, progress_bar, spinner};

const DIALOG_WIDTH: f32 = 540.;

/// Folders section: location kind, effective paths with "Open", change/move actions.
pub fn folders_section(cx: &mut Context<HermesApp>) -> Div {
    let c = colors(cx);
    let model = DataLocationModel::get(cx);
    let (resolved, mock) = {
        let m = model.read(cx);
        (m.resolved.clone(), m.mock)
    };
    let dirs = resolved.dirs.clone();
    let folder_row = |id: &'static str, title: SharedString, path: PathBuf, cx: &mut Context<HermesApp>| {
        let p2 = path.clone();
        let open = activatable(
            button(id, ButtonKind::Secondary, Some(IconName::FolderOpen), t(cx, "settings-downloads-open"), true, cx),
            cx,
            move |_, _, cx| {
                if !Services::get(cx).mock {
                    let _ = std::fs::create_dir_all(&p2);
                    cx.open_with_system(&p2);
                }
            },
        );
        setting_row(
            title,
            None,
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                // Paths differ at the end (\data, \config): elide the start.
                .child(
                    div()
                        .max_w(px(420.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_start()
                        .text_color(c.muted)
                        .child(mono(path.display().to_string(), cx)),
                )
                .child(open),
            &c,
        )
    };

    let mut actions = div().flex().flex_none().items_center().gap(px(8.));
    if resolved.can_relocate() {
        let m = model.clone();
        let change = activatable(
            button(
                "data-location-change",
                ButtonKind::Secondary,
                Some(IconName::FolderInput),
                t(cx, "data-location-change"),
                true,
                cx,
            ),
            cx,
            move |_, _, cx| pick_folder(m.clone(), cx),
        );
        let can_default = !mock && resolved.can_move_to_exe_dir();
        let m = model.clone();
        let to_default = can_default.then(|| {
            activatable(
                button(
                    "data-location-default",
                    ButtonKind::Ghost,
                    Some(IconName::Undo2),
                    t(cx, "data-location-move-default"),
                    true,
                    cx,
                ),
                cx,
                move |_, _, cx| m.update(cx, |m, cx| m.open_move(Target::ExeDir, cx)),
            )
        });
        actions = actions.when_some(to_default, |d, b| d.child(b)).child(change);
    }

    let kind_pill = pill(t(cx, svc::kind_id(&resolved.location)), c.accent, c.accent_soft);
    let fallback = resolved.fallback.as_ref().map(|f| banner(Tone::Warning, fallback_text(f, cx), None, &c));
    let bootstrap_note = resolved
        .can_relocate()
        .then(|| resolved.bootstrap_path())
        .flatten()
        .filter(|_| !matches!(resolved.location, Location::LegacyPortable(_)))
        .map(|p| {
            div().text_size(px(11.)).text_color(c.subtle).child(ta(
                cx,
                "data-location-bootstrap",
                crate::args![("path", p.display().to_string())],
            ))
        });

    section(t(cx, "settings-downloads-folders"), Some(t(cx, svc::desc_id(&resolved.location))), &c)
        .when_some(fallback, |d, b| d.child(b))
        .child(setting_row(
            t(cx, "data-location-row"),
            resolved.can_relocate().then(|| t(cx, "data-location-row-desc")),
            div().flex().items_center().gap(px(10.)).child(kind_pill).child(actions),
            &c,
        ))
        .child(folder_row("dl-open-data", t(cx, "settings-downloads-data"), dirs.root.clone(), cx))
        .child(folder_row("dl-open-config", t(cx, "settings-downloads-config"), dirs.config.clone(), cx))
        .child(folder_row("dl-open-cache", t(cx, "settings-downloads-cache-dir"), dirs.cache.clone(), cx))
        .when_some(bootstrap_note, |d, n| d.child(n))
}

fn fallback_text(f: &Fallback, cx: &gpui_kit::App) -> SharedString {
    match f {
        Fallback::ExeDirNotWritable(p) => {
            ta(cx, "data-location-fallback-exe", crate::args![("path", p.display().to_string())])
        }
        Fallback::CustomUnavailable(p) => {
            ta(cx, "data-location-fallback-custom", crate::args![("path", p.display().to_string())])
        }
    }
}

/// Native folder picker, then the move confirmation.
fn pick_folder(model: gpui_kit::Entity<svc::DataLocation>, cx: &mut Context<HermesApp>) {
    if model.read(cx).mock {
        let base = PathBuf::from(r"D:\Jogos\Hermes Client");
        model.update(cx, |m, cx| m.open_move(Target::Custom(base), cx));
        return;
    }
    let rx = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(t(cx, "data-location-pick-prompt")),
    });
    cx.spawn(async move |_, cx| {
        let Ok(Ok(Some(paths))) = rx.await else { return };
        let Some(base) = paths.into_iter().next() else { return };
        cx.update(|cx| model.update(cx, |m, cx| m.open_move(Target::Custom(base), cx)));
    })
    .detach();
}

/// The modal dialog, when one is open (drawn above everything else).
pub fn render_dialog(_app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> Option<AnyElement> {
    let model = DataLocationModel::get(cx);
    let c = colors(cx);
    let body: AnyElement = {
        let m = model.read(cx);
        let dialog = m.dialog.as_ref()?;
        match dialog {
            Dialog::Confirm { first_run, from, to, plan, .. } => {
                let (first_run, from, to, plan) = (*first_run, from.root.clone(), to.root.clone(), plan.clone());
                confirm_body(&model, first_run, &from, &to, &plan, cx)
            }
            Dialog::Moving { status, .. } => {
                let p = status.lock().map(|s| s.progress).unwrap_or_default();
                let done = format_bytes(p.bytes_done, cx);
                let total = format_bytes(p.bytes_total, cx);
                let files = cx.global::<I18n>().number(p.files_done as f64, 0);
                let files_total = cx.global::<I18n>().number(p.files_total as f64, 0);
                frame(IconName::FolderSync, c.accent, t(cx, "data-move-moving-title"), cx)
                    .child(div().text_color(c.muted).child(t(cx, "data-move-moving-desc")))
                    .child(progress_bar(p.fraction(), DIALOG_WIDTH - 48., &c))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child(ta(cx, "data-move-progress", crate::args![("done", done), ("total", total)]))
                            .child(ta(cx, "data-move-progress", crate::args![("done", files), ("total", files_total)])),
                    )
                    .into_any_element()
            }
            Dialog::Done { to, leftovers } => {
                let path = to.root.display().to_string();
                let leftover = leftovers.first().map(|p| {
                    banner(
                        Tone::Warning,
                        ta(cx, "data-move-leftovers", crate::args![("path", p.display().to_string())]),
                        None,
                        &c,
                    )
                });
                let m2 = model.clone();
                let restart = activatable(
                    button(
                        "data-move-restart",
                        ButtonKind::Primary,
                        Some(IconName::RotateCcw),
                        t(cx, "data-move-restart"),
                        false,
                        cx,
                    ),
                    cx,
                    move |_, _, cx| m2.update(cx, |m, cx| m.restart(cx)),
                );
                frame(IconName::CircleCheck, c.success, t(cx, "data-move-done-title"), cx)
                    .child(div().text_color(c.muted).child(ta(cx, "data-move-done-desc", crate::args![("path", path)])))
                    .when_some(leftover, |d, b| d.child(b))
                    .child(footer().child(restart))
                    .into_any_element()
            }
            Dialog::Failed { message, technical } => {
                let text = cx.global::<I18n>().message(message);
                let technical = technical.clone();
                let m2 = model.clone();
                let close = activatable(
                    button("data-move-close", ButtonKind::Secondary, None, t(cx, "data-move-close"), false, cx),
                    cx,
                    move |_, _, cx| m2.update(cx, |m, cx| m.close(cx)),
                );
                frame(IconName::CircleX, c.danger, t(cx, "data-move-failed-title"), cx)
                    .child(div().child(text))
                    .child(div().text_color(c.muted).child(t(cx, "data-move-failed-desc")))
                    .child(div().text_color(c.subtle).child(mono(technical, cx)))
                    .child(footer().child(close))
                    .into_any_element()
            }
            Dialog::Notice(fallback) => {
                let text = fallback_text(fallback, cx);
                let path = m.resolved.dirs.root.display().to_string();
                let m2 = model.clone();
                let ok = activatable(
                    button("data-notice-ok", ButtonKind::Primary, None, t(cx, "data-notice-ok"), false, cx),
                    cx,
                    move |_, _, cx| m2.update(cx, |m, cx| m.dismiss_notice(cx)),
                );
                frame(IconName::Info, c.warning, t(cx, "data-notice-title"), cx)
                    .child(div().text_color(c.muted).child(text))
                    .child(path_block(t(cx, "settings-downloads-data"), &path, cx))
                    .child(footer().child(ok))
                    .into_any_element()
            }
        }
    };
    let m = model.clone();
    Some(modal("data-move", DIALOG_WIDTH, body, cx, move |_, _, cx| m.update(cx, |m, cx| m.close(cx))))
}

fn confirm_body(
    model: &gpui_kit::Entity<svc::DataLocation>,
    first_run: bool,
    from: &Path,
    to: &Path,
    plan: &PlanState,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let (title, desc) = if first_run {
        (t(cx, "data-move-offer-title"), t(cx, "data-move-offer-desc"))
    } else {
        (t(cx, "data-move-confirm-title"), t(cx, "data-move-confirm-desc"))
    };
    let blocker = svc::blocker(cx);
    let size: AnyElement = match plan {
        PlanState::Measuring => div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(c.muted)
            .child(spinner(14., c.muted))
            .child(t(cx, "data-move-measuring"))
            .into_any_element(),
        PlanState::Ready { bytes, files } => div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(c.muted)
            .child(icon(IconName::HardDrive, 14., c.muted))
            .child(ta(cx, "data-move-size", crate::args![("size", format_bytes(*bytes, cx)), ("files", *files)]))
            .into_any_element(),
        PlanState::Invalid(msg) => {
            banner(Tone::Danger, cx.global::<I18n>().message(msg).into(), None, &c).into_any_element()
        }
    };
    let ready = matches!(plan, PlanState::Ready { .. }) && blocker.is_none();
    let m = model.clone();
    let start =
        button("data-move-start", ButtonKind::Primary, Some(IconName::FolderSync), t(cx, "data-move-start"), false, cx);
    let start = if ready {
        activatable(start, cx, move |_, _, cx| m.update(cx, |m, cx| m.start_move(cx))).into_any_element()
    } else {
        start.opacity(0.5).cursor_default().into_any_element()
    };
    let m = model.clone();
    let secondary = if first_run {
        activatable(
            button("data-move-keep", ButtonKind::Secondary, None, t(cx, "data-move-keep"), false, cx),
            cx,
            move |_, _, cx| m.update(cx, |m, cx| m.keep_current(cx)),
        )
    } else {
        activatable(
            button("data-move-cancel", ButtonKind::Secondary, None, t(cx, "data-move-cancel"), false, cx),
            cx,
            move |_, _, cx| m.update(cx, |m, cx| m.close(cx)),
        )
    };
    frame(IconName::FolderSync, c.accent, title, cx)
        .child(div().text_color(c.muted).child(desc))
        .child(path_block(t(cx, "data-move-from"), &from.display().to_string(), cx))
        .child(path_block(t(cx, "data-move-to"), &to.display().to_string(), cx))
        .child(size)
        .when_some(blocker, |d, id| d.child(banner(Tone::Warning, t(cx, id), None, &c)))
        .child(footer().child(secondary).child(start))
        .into_any_element()
}

/// Dialog body: icon + title, then the children.
fn frame(glyph: IconName, tint: gpui_kit::Hsla, title: SharedString, _cx: &Context<HermesApp>) -> Div {
    div().flex().flex_col().gap(px(14.)).p(px(24.)).child(
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(icon(glyph, 20., tint))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title)),
    )
}

fn path_block(label: SharedString, path: &str, cx: &Context<HermesApp>) -> Div {
    let c = colors(cx);
    div().flex().flex_col().gap(px(4.)).child(field_label(label, &c)).child(
        div()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(8.))
            .bg(c.bg)
            .border_1()
            .border_color(c.border)
            .child(mono(path.to_owned(), cx)),
    )
}

fn footer() -> Div {
    div().flex().justify_end().gap(px(8.)).pt(px(6.))
}
