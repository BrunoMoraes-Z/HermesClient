//! Settings → Experimental features (frame 18): the Server Hub toggle and its options, and the
//! Share world toggle.

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Styled, Window, div, px,
};

use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::services::server_hub::{self as hub, HubModel};
use crate::theme::colors;
use crate::ui::kit::{activatable, card, page_title};
use crate::ui::widgets::icon;
use crate::ui::widgets::toggle_switch;

pub fn render(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let enabled = hub::enabled(cx);
    let (confirm, background, secrets) = if enabled {
        let model = HubModel::get(cx);
        // Only the saved list (no connection is opened from here).
        model.update(cx, |h, cx| h.ensure_loaded(cx));
        let h = model.read(cx);
        (h.prefs.confirm_destructive, h.prefs.background_refresh, h.secret_count)
    } else {
        (true, false, 0)
    };
    let entity = cx.entity();
    let toggle = toggle_switch("hub-feature-toggle").checked(enabled).on_click(move |on, _, cx| {
        let on = *on;
        hub::set_enabled(on, cx);
        if !on {
            entity.update(cx, crate::ui::server_hub::on_disabled);
        }
    });
    let sub_row = |id: &'static str,
                   title: &str,
                   desc: &str,
                   checked: bool,
                   cx: &mut Context<HermesApp>,
                   f: fn(&mut hub::HubPrefs, bool)| {
        div()
            .flex()
            .items_center()
            .gap(px(16.))
            .py(px(12.))
            .border_t_1()
            .border_color(c.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(t(cx, title)))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, desc))),
            )
            .child(toggle_switch(id).checked(checked).on_click(move |on, _, cx| {
                let on = *on;
                HubModel::get(cx).update(cx, |h, cx| h.update_prefs(cx, |p| f(p, on)));
            }))
    };
    let mut details = div().flex().flex_col();
    if enabled {
        details = details
            .child(sub_row("hub-pref-confirm", "hub-pref-confirm", "hub-pref-confirm-desc", confirm, cx, |p, on| {
                p.confirm_destructive = on
            }))
            .child(sub_row(
                "hub-pref-background",
                "hub-pref-background",
                "hub-pref-background-desc",
                background,
                cx,
                |p, on| p.background_refresh = on,
            ))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .mt(px(4.))
                    .p(px(14.))
                    .rounded(px(10.))
                    .bg(c.bg)
                    .border_1()
                    .border_color(c.border)
                    .child(icon(IconName::Lock, 16., c.success))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(6.))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "hub-pref-vault")))
                            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "hub-pref-vault-desc")))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_x(px(14.))
                                    .gap_y(px(4.))
                                    .text_size(px(12.))
                                    .child(
                                        div()
                                            .flex()
                                            .gap(px(6.))
                                            .child("Windows")
                                            .child(div().text_color(c.muted).child(t(cx, "hub-pref-vault-windows"))),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap(px(6.))
                                            .child("macOS")
                                            .child(div().text_color(c.muted).child("Keychain")),
                                    )
                                    .child(div().flex().gap(px(6.)).child("Linux").child(
                                        div().text_color(c.muted).child("Secret Service (GNOME Keyring, KWallet)"),
                                    )),
                            ),
                    )
                    .when(secrets > 0, |d| {
                        d.child(activatable(
                            div()
                                .id("hub-remove-credentials")
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(32.))
                                .px(px(10.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(gpui_kit::transparent_black())
                                .text_color(c.danger)
                                .cursor_pointer()
                                .hover(move |s| s.bg(c.danger_soft))
                                .child(icon(IconName::Trash, 15., c.danger))
                                .child(ta(cx, "hub-pref-remove-credentials", crate::args![("count", secrets as i64)])),
                            cx,
                            |this, w, cx| {
                                crate::ui::server_hub::dialog::ask(
                                    this,
                                    crate::ui::server_hub::Dialog::RemoveCredentials,
                                    w,
                                    cx,
                                )
                            },
                        ))
                    }),
            );
    }
    let _ = (app, window);
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(page_title(t(cx, "settings-experimental"), Some(t(cx, "settings-experimental-subtitle")), &c))
        .child(
            card(&c).p(px(18.)).child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(14.))
                    .child(crate::ui::server_hub::tile(IconName::ServerCog, 40., c.accent, c.accent_soft))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(px(16.))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(4.))
                                            .pb(px(12.))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(10.))
                                                    .child(
                                                        div()
                                                            .text_size(px(15.))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .child(t(cx, "hub-title")),
                                                    )
                                                    .child(
                                                        crate::ui::widgets::tag(
                                                            t(cx, "hub-experimental"),
                                                            Some(IconName::FlaskConical),
                                                            c.warning,
                                                            c.warning_soft,
                                                        )
                                                        .h(px(22.)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(c.muted)
                                                    .child(t(cx, "hub-feature-desc")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(10.))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(c.muted)
                                                    .child(t(cx, if enabled { "hub-enabled" } else { "hub-disabled" })),
                                            )
                                            .child(toggle),
                                    ),
                            )
                            .child(details),
                    ),
            ),
        )
        .child(share_card(cx))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .pt(px(4.))
                .text_size(px(12.))
                .text_color(c.subtle)
                .child(icon(IconName::Info, 13., c.subtle))
                .child(t(cx, "settings-experimental-note")),
        )
        .into_any_element()
}

/// The Share world card: title, description and the feature toggle.
fn share_card(cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let enabled = crate::services::share_world::enabled(cx);
    let toggle = toggle_switch("share-feature-toggle").checked(enabled).on_click(move |on, _, cx| {
        crate::services::share_world::set_enabled(*on, cx);
    });
    card(&c)
        .p(px(18.))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(14.))
                .child(crate::ui::server_hub::tile(IconName::RadioTower, 40., c.accent, c.accent_soft))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(t(cx, "share-title")),
                                )
                                .child(
                                    crate::ui::widgets::tag(
                                        t(cx, "hub-experimental"),
                                        Some(IconName::FlaskConical),
                                        c.warning,
                                        c.warning_soft,
                                    )
                                    .h(px(22.)),
                                ),
                        )
                        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "share-feature-desc"))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(c.muted)
                                .child(t(cx, if enabled { "hub-enabled" } else { "hub-disabled" })),
                        )
                        .child(toggle),
                ),
        )
        .into_any_element()
}
