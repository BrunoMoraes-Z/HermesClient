//! "Missing files" section of the Content tab (pending manual downloads with "Open download page",
//! "Locate file…" and "Check Downloads again"), drag and drop of files onto the window, and the
//! buttons rendered for [`ErrorAction`]s in the tasks panel (design system §5: actionable errors).

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, PathPromptOptions,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};
use hermes_core::Message;
use hermes_core::jobs::ErrorAction;
use hermes_instance::content::ContentKind;

use crate::app::{HermesApp, InstanceTab, Route, click};
use crate::i18n::{t, ta};
use crate::model::InstanceVm;
use crate::services::AppModels;
use crate::services::manual::PendingFile;
use crate::theme::colors;
use crate::ui::instance_content::size_text;
use crate::ui::widgets::{ButtonKind, button, icon, icon_button, tag};

/// Small text button used for actions inside rows, toasts and the tasks panel.
pub fn text_action(
    id: impl Into<gpui_kit::ElementId>,
    label: SharedString,
    cx: &App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let c = colors(cx);
    div()
        .id(id)
        .flex_none()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(c.accent)
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(move |s| s.bg(c.surface3))
        .child(label)
}

fn kind_glyph(f: &PendingFile) -> IconName {
    match f.content_kind() {
        Some(ContentKind::Mod) => IconName::Puzzle,
        Some(ContentKind::ResourcePack) => IconName::Image,
        Some(ContentKind::ShaderPack) => IconName::Sun,
        None => IconName::File,
    }
}

fn tooltip(text: SharedString) -> impl Fn(&mut gpui_kit::Window, &mut App) -> gpui_kit::AnyView + 'static {
    move |w, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(w, cx)
}

impl HermesApp {
    /// The "Missing files" section (nothing when the instance has no pending manual downloads).
    pub fn render_missing_files(&self, inst: &InstanceVm, locked: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let missing = AppModels::get(cx).missing;
        let (files, checking, watching, folder) = {
            let m = missing.read(cx);
            (m.pending(&inst.id).to_vec(), m.is_checking(&inst.id), m.is_watching(), m.downloads_folder())
        };
        if files.is_empty() {
            return None;
        }
        let c = colors(cx);
        let required = files.iter().filter(|f| f.required).count();
        let title = if required > 0 {
            ta(cx, "missing-title", crate::args![("count", required as i64)])
        } else {
            ta(cx, "missing-title-optional", crate::args![("count", files.len() as i64)])
        };
        let folder_name =
            folder.map(|f| f.display().to_string()).unwrap_or_else(|| t(cx, "missing-downloads-folder").to_string());
        let watch_line: SharedString = if watching {
            ta(cx, "missing-watching", crate::args![("folder", folder_name)])
        } else {
            t(cx, "missing-not-watching")
        };
        let iid = inst.id.clone();
        let rows: Vec<AnyElement> =
            files.iter().enumerate().map(|(i, f)| self.render_missing_row(&inst.id, i, f, locked, cx)).collect();
        let check = button(
            "missing-check",
            ButtonKind::Secondary,
            Some(if checking { IconName::LoaderCircle } else { IconName::RefreshCw }),
            t(cx, if checking { "missing-checking" } else { "missing-check-again" }),
            true,
            cx,
        )
        .when(!checking, |b| {
            b.on_click(move |_, _, cx| {
                let iid = iid.clone();
                AppModels::get(cx).missing.update(cx, |m, cx| m.check_now(&iid, cx));
            })
        });
        let urls: Vec<String> =
            files.iter().map(|f| f.download.page_url.clone()).filter(|u| u.starts_with("https://")).collect();
        let open_all = (urls.len() > 1).then(|| {
            button(
                "missing-open-all",
                ButtonKind::Ghost,
                Some(IconName::ExternalLink),
                t(cx, "missing-open-all"),
                true,
                cx,
            )
            .on_click(move |_, _, cx| {
                for u in &urls {
                    cx.open_url(u);
                }
            })
        });
        Some(
            div()
                .id("missing-files")
                .flex()
                .flex_col()
                .rounded(px(12.))
                .bg(c.surface)
                .border_1()
                .border_color(if required > 0 { c.warning.opacity(0.55) } else { c.border })
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(16.))
                        .py(px(12.))
                        .bg(if required > 0 { c.warning_soft } else { c.surface2 })
                        .border_b_1()
                        .border_color(c.border)
                        .child(icon(IconName::TriangleAlert, 18., if required > 0 { c.warning } else { c.muted }))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(c.muted)
                                        .line_clamp(2)
                                        .child(t(cx, "missing-desc")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(12.))
                                        .text_color(c.muted)
                                        .child(div().size(px(7.)).rounded(px(4.)).bg(if watching {
                                            c.success
                                        } else {
                                            c.subtle
                                        }))
                                        .child(div().truncate().child(watch_line)),
                                ),
                        )
                        .when_some(open_all, |d, b| d.child(b))
                        .child(check),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    fn render_missing_row(
        &self,
        instance_id: &str,
        index: usize,
        f: &PendingFile,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let size = f.download.size.map(|s| size_text(s, cx));
        let meta: SharedString = match size {
            Some(s) => format!("{} · {s}", f.download.file_name).into(),
            None => f.download.file_name.clone().into(),
        };
        let url = f.download.page_url.clone();
        let (id_locate, id_dismiss) = (instance_id.to_owned(), instance_id.to_owned());
        div()
            .id(("missing-row", index))
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(56.))
            .px(px(16.))
            .border_b_1()
            .border_color(c.border)
            .hover(move |s| s.bg(c.surface2))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(8.))
                    .bg(c.surface3)
                    .child(icon(kind_glyph(f), 16., c.muted)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(f.display_name().to_owned()))
                    .child(div().truncate().text_size(px(12.)).text_color(c.subtle).child(meta)),
            )
            .child(tag(format!("{}/", f.folder()), Some(IconName::Folder), c.muted, c.surface2))
            .child(if f.required {
                tag(t(cx, "missing-required"), None, c.warning, c.warning_soft)
            } else {
                tag(t(cx, "missing-optional"), None, c.muted, c.surface2)
            })
            .child(
                button(
                    ("missing-open", index),
                    ButtonKind::Ghost,
                    Some(IconName::ExternalLink),
                    t(cx, "missing-open-page"),
                    true,
                    cx,
                )
                .on_click(move |_, _, cx| {
                    if url.starts_with("https://") {
                        cx.open_url(&url);
                    }
                }),
            )
            .child(
                button(
                    ("missing-locate", index),
                    ButtonKind::Secondary,
                    Some(IconName::FolderSearch),
                    t(cx, "missing-locate"),
                    true,
                    cx,
                )
                .when(!locked, |b| b.on_click(click(cx, move |_, _, cx| locate_file(id_locate.clone(), index, cx)))),
            )
            .child(
                icon_button(("missing-dismiss", index), IconName::X, 28., false, cx)
                    .tooltip(tooltip(t(cx, "missing-dismiss")))
                    .on_click(move |_, _, cx| {
                        let iid = id_dismiss.clone();
                        AppModels::get(cx).missing.update(cx, |m, cx| m.dismiss(&iid, index, cx));
                    }),
            )
            .into_any_element()
    }

    /// Files dropped onto the window: on an instance page they go to that instance (pending manual
    /// downloads first, then content); elsewhere modpacks open the import flow.
    pub fn on_files_dropped(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_file()).collect();
        if files.is_empty() {
            return;
        }
        // Bedrock instances hold no content of their own: files go through the usual import.
        if let Route::Instance { id, .. } = self.history.page()
            && AppModels::get(cx).instances.read(cx).get(&id).is_none_or(|i| i.bedrock.is_none())
        {
            if AppModels::get(cx).sessions.read(cx).is_running(&id) {
                let msg = Message::new("instance-error-running");
                AppModels::get(cx).toasts.update(cx, |t, cx| t.info(msg, cx));
                return;
            }
            AppModels::get(cx).missing.update(cx, |m, cx| m.drop_files(&id, files, cx));
            return;
        }
        let importable = files.into_iter().find(|p| {
            let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            n.ends_with(".mrpack") || n.ends_with(".zip")
        });
        match importable {
            Some(p) => crate::ui::new_instance::open_import(self, p, cx),
            None => {
                AppModels::get(cx).toasts.update(cx, |t, cx| t.info(Message::new("missing-drop-no-instance"), cx));
            }
        }
    }
}

/// "Locate file…": native picker, then hash verification in the model.
fn locate_file(instance_id: String, index: usize, cx: &mut Context<HermesApp>) {
    let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
    cx.spawn(async move |_, cx| {
        let Ok(Ok(Some(paths))) = rx.await else { return };
        let Some(path) = paths.into_iter().next() else { return };
        cx.update(|cx| AppModels::get(cx).missing.update(cx, |m, cx| m.locate(&instance_id, index, path, cx)));
    })
    .detach();
}

/// Buttons for the actions of a failed job (tasks panel). `Retry` keeps its icon button.
pub fn error_action_buttons(
    job: u64,
    instance: Option<String>,
    actions: &[ErrorAction],
    cx: &mut Context<HermesApp>,
) -> Option<AnyElement> {
    let mut buttons: Vec<AnyElement> = Vec::new();
    for (i, a) in actions.iter().enumerate() {
        let id = SharedString::from(format!("job-action-{job}-{i}"));
        match a {
            ErrorAction::Retry => {}
            ErrorAction::OpenLogs => {
                let Some(iid) = instance.clone() else { continue };
                buttons.push(
                    text_action(id, t(cx, "error-action-open-logs"), cx)
                        .on_click(click(cx, move |this, _, cx| {
                            this.navigate(Route::Instance { id: iid.clone(), tab: InstanceTab::Logs }, cx)
                        }))
                        .into_any_element(),
                );
            }
            ErrorAction::OpenFolder => {
                let Some(dir) = instance
                    .as_deref()
                    .and_then(|i| AppModels::get(cx).instances.read(cx).get(i).and_then(|v| v.dir.clone()))
                else {
                    continue;
                };
                buttons.push(
                    text_action(id, t(cx, "action-open-folder"), cx)
                        .on_click(move |_, _, cx| cx.open_with_system(&dir))
                        .into_any_element(),
                );
            }
            ErrorAction::OpenUrl(url) if url.starts_with("https://") => {
                let url = url.clone();
                buttons.push(
                    text_action(id, t(cx, "error-action-open-link"), cx)
                        .on_click(move |_, _, cx| cx.open_url(&url))
                        .into_any_element(),
                );
            }
            ErrorAction::OpenUrl(_) => {}
            ErrorAction::ManualDownload { url, file_name } => {
                if url.starts_with("https://") {
                    let url = url.clone();
                    buttons.push(
                        text_action(id, t(cx, "error-action-download-manually"), cx)
                            .tooltip(tooltip(file_name.clone().into()))
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .into_any_element(),
                    );
                }
                if let Some(iid) = instance.clone() {
                    buttons.push(
                        text_action(
                            SharedString::from(format!("job-action-{job}-{i}-show")),
                            t(cx, "missing-action-show"),
                            cx,
                        )
                        .on_click(click(cx, move |this, _, cx| {
                            this.overlay = crate::app::Overlay::None;
                            this.content_kind = crate::app::ContentKind::Mods;
                            this.navigate(Route::Instance { id: iid.clone(), tab: InstanceTab::Content }, cx)
                        }))
                        .into_any_element(),
                    );
                }
            }
        }
    }
    (!buttons.is_empty()).then(|| div().flex().flex_wrap().gap(px(4.)).ml(px(-8.)).children(buttons).into_any_element())
}
