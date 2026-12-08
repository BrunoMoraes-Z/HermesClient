//! Settings → Advanced: diagnostics (log level in effect, logs folder) and data folders.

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
    let s = Services::get(cx);
    let logs = s.dirs.logs();
    let mock = s.mock;
    let root = s.dirs.root.clone();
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
        .child(
            section(t(cx, "settings-advanced-env"), Some(t(cx, "settings-advanced-env-desc")), &c).child(
                div().flex().flex_col().gap(px(6.)).text_color(c.muted).children(
                    [
                        "HERMES_DATA_DIR",
                        "HERMES_MOCK",
                        "HERMES_MSA_CLIENT_ID",
                        "HERMES_CURSEFORGE_API_KEY",
                        "HERMES_JAVA_PATHS",
                        "RUST_LOG",
                    ]
                    .into_iter()
                    .map(|v| mono(v, cx)),
                ),
            ),
        )
        .into_any_element()
}
