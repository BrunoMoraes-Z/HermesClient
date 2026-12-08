//! Settings → Advanced: diagnostics (log level in effect, logs folder, data folder).

use gpui_kit::assets::IconName;
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, px};

use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::services::Services;
use crate::theme::colors;
use crate::ui::kit::{activatable, mono, page_title, pill, section, setting_row};
use crate::ui::widgets::{ButtonKind, button};

/// Log filter in effect: `RUST_LOG`, else the default (`info`).
pub fn effective_log_level() -> String {
    std::env::var("RUST_LOG").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "info".to_owned())
}

pub fn render(_app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let mock = Services::get(cx).mock;
    // Same folders as Services in a real session; fictional ones in mock mode (screenshots).
    let dirs = crate::services::data_location::DataLocationModel::get(cx).read(cx).resolved.dirs.clone();
    let logs = dirs.logs();
    let root = dirs.root.clone();
    let level: SharedString = effective_log_level().into();
    let open_logs = {
        let p = logs.clone();
        activatable(
            button(
                "adv-open-logs",
                ButtonKind::Secondary,
                Some(IconName::ScrollText),
                t(cx, "settings-advanced-open-logs"),
                true,
                cx,
            ),
            cx,
            move |_, _, cx| {
                if !mock {
                    let _ = std::fs::create_dir_all(&p);
                    cx.open_with_system(&p);
                }
            },
        )
    };
    let data = root.clone();
    let open_data = activatable(
        button(
            "adv-open-data",
            ButtonKind::Secondary,
            Some(IconName::FolderOpen),
            t(cx, "settings-downloads-open"),
            true,
            cx,
        ),
        cx,
        move |_, _, cx| {
            if !mock {
                cx.open_with_system(&data);
            }
        },
    );
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(page_title(t(cx, "settings-advanced"), Some(t(cx, "settings-advanced-subtitle")), &c))
        .child(
            section(t(cx, "settings-advanced-diagnostics"), None, &c)
                .child(setting_row(
                    t(cx, "settings-advanced-log-level"),
                    Some(t(cx, "settings-advanced-log-level-desc")),
                    pill(level, c.accent, c.accent_soft),
                    &c,
                ))
                .child(setting_row(
                    t(cx, "settings-advanced-logs"),
                    Some(ta(cx, "settings-advanced-logs-desc", crate::args![("path", logs.display().to_string())])),
                    open_logs,
                    &c,
                ))
                .child(setting_row(
                    t(cx, "settings-downloads-data"),
                    None,
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(mono(root.display().to_string(), cx))
                        .child(open_data),
                    &c,
                )),
        )
        .into_any_element()
}
