//! Settings → Behavior: what the window's close button does (close, or hide to the system tray).
//! Applied live: the tray icon appears/disappears as soon as the switch changes (`crate::tray`).

use gpui_kit::component::Disableable as _;
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};

use crate::app::HermesApp;
use crate::i18n::t;
use crate::services::AppModels;
use crate::settings::AppSettings;
use crate::theme::colors;
use crate::ui::kit::{page_title, section, setting_row};
use crate::ui::widgets::toggle_switch;

pub fn render(_app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let on = cx.global::<AppSettings>().config.behavior.close_to_tray;
    let supported = crate::tray::SUPPORTED;
    let switch = toggle_switch("close-to-tray").checked(on && supported).disabled(!supported).on_click(|on, _, cx| {
        let on = *on;
        AppModels::get(cx).settings.update(cx, |s, cx| s.edit(cx, |c| c.behavior.close_to_tray = on));
    });
    let desc =
        if supported { t(cx, "settings-behavior-tray-desc") } else { t(cx, "settings-behavior-tray-unsupported") };
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(page_title(t(cx, "settings-behavior"), Some(t(cx, "settings-behavior-subtitle")), &c))
        .child(
            section(t(cx, "settings-behavior-window"), None, &c)
                .child(setting_row(t(cx, "settings-behavior-tray"), Some(desc), switch, &c))
                .child(setting_row(
                    t(cx, "settings-behavior-games"),
                    Some(t(cx, "settings-behavior-games-desc")),
                    div(),
                    &c,
                )),
        )
        .into_any_element()
}
