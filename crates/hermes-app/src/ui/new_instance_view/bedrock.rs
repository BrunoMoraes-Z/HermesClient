//! The Bedrock side of the New instance dialog (prototype frames 70 and 71): a shortcut to the
//! Microsoft Store install, so there is no version, loader, Java or sandbox to pick.

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, Window, div, px,
};
use hermes_bedrock::link;
use hermes_core::instance::{BEDROCK_GAME_VERSION, BedrockSpec};
use hermes_core::jobs::JobKind;
use hermes_core::{LoaderKind, Message};
use hermes_instance::NewInstance;

use super::NewInstanceView;
use crate::i18n::{t, ta};
use crate::services::{AppModels, JobRequest, Services, user_error};
use crate::theme::colors;
use crate::ui::bedrock::{account_card, license_card, status_card, target_picker};
use crate::ui::kit::{activatable, field_label};
use crate::ui::widgets::{ButtonKind, button, icon, spinner};

impl NewInstanceView {
    pub(super) fn select_edition(&mut self, bedrock: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.bedrock = bedrock;
        self.menu = None;
        self.error = None;
        if bedrock {
            self.source = super::Source::Custom;
            AppModels::get(cx).bedrock.update(cx, |b, cx| {
                b.refresh(cx);
                b.ensure_loaded(cx);
            });
        }
        let placeholder = t(cx, if bedrock { "bedrock-name-placeholder" } else { "newinst-name-placeholder" });
        self.name.update(cx, |s, cx| s.set_placeholder(placeholder, window, cx));
        cx.notify();
    }

    pub(super) fn bedrock_installed(cx: &App) -> bool {
        AppModels::get(cx).bedrock.read(cx).install.is_some()
    }

    /// The typed name, else "Bedrock" (numbered when taken).
    pub(super) fn bedrock_name(&self, cx: &App) -> String {
        let typed = self.name.read(cx).value().trim().to_string();
        if !typed.is_empty() {
            return typed;
        }
        let list = AppModels::get(cx).instances.read(cx);
        std::iter::once("Bedrock".to_owned())
            .chain((2..).map(|n| format!("Bedrock {n}")))
            .find(|name| !list.instances.iter().any(|i| i.name.eq_ignore_ascii_case(name)))
            .unwrap_or_default()
    }

    pub(super) fn create_bedrock(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let repo = Services::get(cx).repo.clone();
        let title = Message::new("newinst-job-create").arg("name", name.clone());
        let spec = NewInstance {
            name,
            group: self.group.clone(),
            icon: self.icon.clone(),
            game_version: BEDROCK_GAME_VERSION.to_owned(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            source: None,
        };
        let bedrock = BedrockSpec { target: self.bedrock_target.clone() };
        AppModels::get(cx).jobs.update(cx, |jobs, cx| {
            jobs.submit(
                JobRequest::new(JobKind::InstallInstance, title),
                move |ctx| {
                    let (repo, spec, bedrock) = (repo.clone(), spec.clone(), bedrock.clone());
                    async move {
                        let id = tokio::task::spawn_blocking(move || {
                            let mut li = repo.create(spec)?;
                            li.config.bedrock = Some(bedrock);
                            repo.save(&li.config)?;
                            Ok::<_, hermes_instance::InstanceError>(li.id.as_str().to_owned())
                        })
                        .await
                        .map_err(crate::services::errors::internal_error)?
                        .map_err(|e| user_error(&e))?;
                        ctx.bind_instance(&id);
                        Ok(id)
                    }
                },
                |_id: String, cx: &mut App| AppModels::get(cx).instances.update(cx, |l, cx| l.refresh(cx)),
                cx,
            );
        });
        (self.hooks.close)(window, cx);
    }

    /// Status cards and the "when Play is clicked" choices, or the Store steps.
    pub(super) fn render_bedrock(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let (loaded, version, waiting, data) = {
            let b = AppModels::get(cx).bedrock.read(cx);
            (b.loaded, b.install.as_ref().map(|i| i.version.clone()), b.waiting_for_install(), b.data.clone())
        };
        let game = match &version {
            Some(v) => {
                let store = button(
                    "newinst-bedrock-store",
                    ButtonKind::Secondary,
                    Some(IconName::ExternalLink),
                    t(cx, "bedrock-view-store"),
                    false,
                    cx,
                );
                let store = activatable(store, cx, |_, _, cx| cx.open_url(&link::store_page()));
                status_card(
                    IconName::CircleCheck,
                    c.success,
                    c.success_soft,
                    t(cx, "bedrock-detected"),
                    ta(cx, "bedrock-detected-desc", crate::args![("version", v.clone())]),
                    Some(store.into_any_element()),
                    cx,
                )
            }
            None if !loaded => status_card(
                IconName::LoaderCircle,
                c.muted,
                c.surface2,
                t(cx, "bedrock-looking"),
                SharedString::default(),
                None,
                cx,
            ),
            None => status_card(
                IconName::PackageX,
                c.warning,
                c.warning_soft,
                t(cx, "bedrock-not-installed"),
                t(cx, "bedrock-not-installed-desc"),
                None,
                cx,
            )
            .border_color(c.warning),
        };
        let body = div().flex().flex_col().gap(px(10.)).child(self.render_fields(true, cx)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(field_label(t(cx, "bedrock-game"), &c))
                .child(game)
                .child(license_card(cx))
                .child(account_card(cx)),
        );
        if version.is_none() {
            let steps = [
                ("1", "bedrock-step-1", "bedrock-step-1-desc"),
                ("2", "bedrock-step-2", "bedrock-step-2-desc"),
                ("3", "bedrock-step-3", "bedrock-step-3-desc"),
            ];
            let mut list = div().flex().flex_col().gap(px(12.)).p(px(14.)).rounded(px(10.)).border_1();
            list = list.border_color(c.border);
            for (number, title, desc) in steps {
                list = list.child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(22.))
                                .rounded(px(11.))
                                .bg(c.surface3)
                                .text_size(px(12.))
                                .font_weight(FontWeight::BOLD)
                                .child(number),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(div().font_weight(FontWeight::MEDIUM).child(t(cx, title)))
                                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, desc))),
                        ),
                );
            }
            let open = button(
                "newinst-bedrock-install",
                ButtonKind::Primary,
                Some(IconName::Store),
                t(cx, "bedrock-open-store"),
                false,
                cx,
            );
            let open = activatable(open, cx, |_, _, cx| {
                cx.open_url(&link::store_page());
                AppModels::get(cx).bedrock.update(cx, |b, cx| b.watch_install(cx));
            });
            list = list.child(div().flex().items_center().gap(px(12.)).child(open).when(waiting, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(spinner(14., c.muted))
                        .child(t(cx, "bedrock-waiting-install")),
                )
            }));
            return body.child(list).into_any_element();
        }
        let picker = target_picker(
            &self.bedrock_target,
            &data,
            self.bedrock_menu,
            cx,
            |this: &mut Self, target, cx| {
                this.bedrock_target = target;
                cx.notify();
            },
            |this, open, cx| {
                this.bedrock_menu = open;
                cx.notify();
            },
        );
        body.child(div().flex().flex_col().gap(px(4.)).child(field_label(t(cx, "bedrock-on-play"), &c)).child(picker))
            .into_any_element()
    }

    /// The "Java | Bedrock" switch and, for Bedrock, the only source there is.
    pub(super) fn render_bedrock_source(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(36.))
            .px(px(10.))
            .rounded(px(8.))
            .bg(c.accent_soft)
            .font_weight(FontWeight::SEMIBOLD)
            .child(icon(IconName::Monitor, 16., c.accent))
            .child(div().flex_1().truncate().child(t(cx, "bedrock-source-this-pc")))
            .into_any_element()
    }
}
