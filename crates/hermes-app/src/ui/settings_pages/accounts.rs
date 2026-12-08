//! Settings → Accounts and services: availability of Microsoft login and of each content platform.
//! Secrets are never shown — only whether a key/client id is configured.

use gpui_kit::assets::IconName;
use gpui_kit::{AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, Window, div, px};

use crate::app::{HermesApp, Route};
use crate::i18n::t;
use crate::services::AppModels;
use crate::theme::colors;
use crate::ui::kit::{activatable, page_title, pill, section};
use crate::ui::widgets::{ButtonKind, button, icon};

pub fn render(_app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let store = AppModels::get(cx).accounts.read(cx);
    let ms = store.microsoft_available;
    let count = store.accounts.len();
    let cf = hermes_platforms::curseforge::CurseForgeConfig::from_env().api_key.is_some();
    let status = |on: bool, on_id: &str, off_id: &str, cx: &gpui_kit::App| -> AnyElement {
        if on {
            pill(t(cx, on_id), c.success, c.success_soft).into_any_element()
        } else {
            pill(t(cx, off_id), c.warning, c.warning_soft).into_any_element()
        }
    };
    let row = |glyph: IconName, title: SharedString, desc: SharedString, badge: AnyElement| {
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(12.))
            .border_b_1()
            .border_color(c.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(8.))
                    .bg(c.surface2)
                    .child(icon(glyph, 15., c.muted)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(desc)),
            )
            .child(badge)
    };
    let manage = activatable(
        button(
            "settings-accounts-manage",
            ButtonKind::Secondary,
            Some(IconName::Users),
            t(cx, "settings-services-manage"),
            true,
            cx,
        ),
        cx,
        |this, _, cx| this.navigate(Route::Accounts, cx),
    );
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(page_title(t(cx, "settings-accounts"), Some(t(cx, "settings-services-subtitle")), &c))
        .child(
            section(t(cx, "settings-services-accounts"), None, &c)
                .child(row(
                    IconName::LogIn,
                    t(cx, "settings-services-microsoft"),
                    if ms { t(cx, "settings-services-microsoft-on") } else { t(cx, "settings-services-microsoft-off") },
                    status(ms, "settings-services-available", "settings-services-unavailable", cx),
                ))
                .child(row(
                    IconName::Users,
                    t(cx, "settings-services-saved"),
                    crate::i18n::ta(cx, "settings-services-saved-desc", crate::args![("count", count as i64)]),
                    manage.into_any_element(),
                )),
        )
        .child(
            section(t(cx, "settings-services-platforms"), Some(t(cx, "settings-services-platforms-desc")), &c)
                .child(row(
                    IconName::Compass,
                    "Modrinth".into(),
                    t(cx, "settings-services-modrinth"),
                    status(true, "settings-services-available", "settings-services-unavailable", cx),
                ))
                .child(row(
                    IconName::Flame,
                    "CurseForge".into(),
                    if cf {
                        t(cx, "settings-services-curseforge-on")
                    } else {
                        t(cx, "settings-services-curseforge-off")
                    },
                    status(cf, "settings-services-key-set", "settings-services-key-missing", cx),
                ))
                .child(row(
                    IconName::Hammer,
                    "Technic".into(),
                    t(cx, "settings-services-technic"),
                    status(true, "settings-services-available", "settings-services-unavailable", cx),
                ))
                .child(row(
                    IconName::Layers,
                    "FTB".into(),
                    t(cx, "settings-services-ftb"),
                    pill(t(cx, "settings-services-experimental"), c.accent, c.accent_soft).into_any_element(),
                )),
        )
        .into_any_element()
}
