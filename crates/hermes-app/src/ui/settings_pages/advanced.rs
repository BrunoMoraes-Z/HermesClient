//! Settings → Advanced: diagnostics (log level, logs folder, data folder).

use gpui_kit::assets::IconName;
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};
use hermes_store::LogLevel;

use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::services::{AppModels, Services};
use crate::settings::AppSettings;
use crate::theme::colors;
use crate::ui::kit::{activatable, mono, page_title, section, setting_row};
use crate::ui::settings_view::segmented;
use crate::ui::widgets::{ButtonKind, button};

/// Fluent id of a level's label.
fn level_label_id(l: LogLevel) -> &'static str {
    match l {
        LogLevel::Error => "settings-advanced-log-error",
        LogLevel::Warn => "settings-advanced-log-warn",
        LogLevel::Info => "settings-advanced-log-info",
        LogLevel::Debug => "settings-advanced-log-debug",
        LogLevel::Trace => "settings-advanced-log-trace",
    }
}

/// "Default" (RUST_LOG) followed by every level, the current choice highlighted.
fn log_level_control(cx: &mut Context<HermesApp>) -> AnyElement {
    let current = cx.global::<AppSettings>().config.advanced.log_level;
    let mut options = vec![(t(cx, "settings-advanced-log-default"), current.is_none())];
    options.extend(LogLevel::ALL.iter().map(|l| (t(cx, level_label_id(*l)), current == Some(*l))));
    segmented("log-level", options, cx, |_, i, cx| {
        let level = i.checked_sub(1).and_then(|i| LogLevel::ALL.get(i).copied());
        AppModels::get(cx).settings.update(cx, |s, cx| s.edit(cx, |c| c.advanced.log_level = level));
        crate::logging::set_level(level);
        cx.notify();
    })
}

pub fn render(_app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let mock = Services::get(cx).mock;
    // Same folders as Services in a real session; fictional ones in mock mode (screenshots).
    let dirs = crate::services::data_location::DataLocationModel::get(cx).read(cx).resolved.dirs.clone();
    let logs = dirs.logs();
    let root = dirs.root.clone();
    let level = log_level_control(cx);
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
                    Some(ta(
                        cx,
                        "settings-advanced-log-level-desc",
                        crate::args![("default", crate::logging::default_directive())],
                    )),
                    level,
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
