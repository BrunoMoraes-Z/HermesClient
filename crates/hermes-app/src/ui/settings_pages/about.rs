//! Settings → About: version, license (Apache-2.0), third-party notices, links and the trademark
//! notice.

use gpui_kit::assets::IconName;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Window, div, linear_color_stop,
    linear_gradient, px, rgb,
};

use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::theme::colors;
use crate::ui::kit::{activatable, page_title, section, setting_row};
use crate::ui::widgets::icon;

pub const LINKS: [(&str, &str); 4] = [
    ("settings-about-link-license", "https://www.apache.org/licenses/LICENSE-2.0"),
    ("settings-about-link-lucide", "https://lucide.dev/license"),
    ("settings-about-link-inter", "https://github.com/rsms/inter/blob/master/LICENSE.txt"),
    ("settings-about-link-gpui", "https://github.com/longbridge/gpui-component"),
];

pub fn render(_app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let links: Vec<AnyElement> = LINKS
        .iter()
        .enumerate()
        .map(|(i, (id, url))| {
            let url = *url;
            activatable(
                div()
                    .id(("about-link", i))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(34.))
                    .px(px(6.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .cursor_pointer()
                    .text_color(c.accent)
                    .hover(move |s| s.bg(c.surface2))
                    .child(icon(IconName::ExternalLink, 14., c.accent))
                    .child(t(cx, id)),
                cx,
                move |_, _, cx| cx.open_url(url),
            )
            .into_any_element()
        })
        .collect();
    let version: SharedString = env!("CARGO_PKG_VERSION").into();
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(page_title(t(cx, "settings-about"), None, &c))
        .child(
            crate::ui::kit::card(&c)
                .gap(px(12.))
                .p(px(20.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(16.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(56.))
                                .rounded(px(14.))
                                .bg(linear_gradient(135., linear_color_stop(rgb(0x6AA2FF), 0.), linear_color_stop(rgb(0x2F5FCB), 1.)))
                                .text_color(gpui_kit::white())
                                .text_size(px(28.))
                                .font_weight(FontWeight::BOLD)
                                .child("H"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(div().text_size(px(18.)).font_weight(FontWeight::BOLD).child(t(cx, "app-title")))
                                .child(div().text_color(c.muted).child(ta(cx, "settings-about-version", crate::args![("version", version.to_string())]))),
                        ),
                )
                .child(setting_row(t(cx, "settings-about-license"), Some(t(cx, "settings-about-license-desc")), div().font_weight(FontWeight::SEMIBOLD).child("Apache-2.0"), &c))
                .child(setting_row(t(cx, "settings-about-third-party"), Some(t(cx, "settings-about-third-party-desc")), div(), &c)),
        )
        .child(section(t(cx, "settings-about-links"), None, &c).children(links))
        .child(
            section(t(cx, "settings-about-trademark"), None, &c)
                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "settings-about-trademark-body")))
                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "settings-about-name-notice"))),
        )
        .into_any_element()
}
