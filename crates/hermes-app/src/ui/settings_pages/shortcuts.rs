//! Settings → Shortcuts: the keyboard shortcuts of the app (design system §6). Read-only for now.

use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};

use crate::app::HermesApp;
use crate::i18n::t;
use crate::theme::colors;
use crate::ui::kit::{page_title, section};
use crate::ui::widgets::keycap;

/// `(keys, Fluent id of the action)`.
pub const SHORTCUTS: [(&[&str], &str); 8] = [
    (&["Ctrl", "K"], "settings-shortcut-palette"),
    (&["Ctrl", "N"], "settings-shortcut-new-instance"),
    (&["Ctrl", ","], "settings-shortcut-settings"),
    (&["Alt", "←"], "settings-shortcut-back"),
    (&["Alt", "→"], "settings-shortcut-forward"),
    (&["Esc"], "settings-shortcut-escape"),
    (&["Tab"], "settings-shortcut-tab"),
    (&["Enter"], "settings-shortcut-activate"),
];

pub fn render(_app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let rows: Vec<AnyElement> = SHORTCUTS
        .iter()
        .map(|(keys, id)| {
            div()
                .flex()
                .items_center()
                .h(px(44.))
                .border_b_1()
                .border_color(c.border)
                .child(div().flex_1().child(t(cx, id)))
                .child(div().flex().gap(px(4.)).children(keys.iter().map(|k| keycap(*k, &c))))
                .into_any_element()
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(page_title(t(cx, "settings-shortcuts"), Some(t(cx, "settings-shortcuts-subtitle")), &c))
        .child(section(t(cx, "settings-shortcuts-global"), None, &c).children(rows))
        .into_any_element()
}
