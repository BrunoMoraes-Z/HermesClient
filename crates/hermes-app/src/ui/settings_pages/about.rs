//! Settings → About: version, updates (check, automatic check, channel, download progress,
//! "Restart to update"), license (Apache-2.0), third-party notices, links and the trademark notice.

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, linear_color_stop, linear_gradient, px, rgb,
};
use hermes_core::UpdateChannel;

use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::services::updates::{self, UpdateStatus, Updates};
use crate::theme::{Palette, colors};
use crate::ui::kit::{Tone, activatable, banner, format_bytes, page_title, section, segmented, setting_row};
use crate::ui::settings_pages::release_notes;
use crate::ui::widgets::toggle_switch;
use crate::ui::widgets::{ButtonKind, button, icon, progress_bar, spinner};

/// Release list (fallback "release notes" link and manual download for unmanaged copies).
const RELEASES_URL: &str = "https://github.com/BrunoMoraes-Z/HermesClient/releases";
/// Height of the release notes box; longer notes scroll.
const NOTES_MAX_HEIGHT: f32 = 240.;

pub const LINKS: [(&str, &str); 4] = [
    ("settings-about-link-license", "https://www.apache.org/licenses/LICENSE-2.0"),
    ("settings-about-link-lucide", "https://lucide.dev/license"),
    ("settings-about-link-inter", "https://github.com/rsms/inter/blob/master/LICENSE.txt"),
    ("settings-about-link-gpui", "https://github.com/longbridge/gpui-component"),
];

pub fn render(app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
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
                                .bg(linear_gradient(
                                    135.,
                                    linear_color_stop(rgb(0x6AA2FF), 0.),
                                    linear_color_stop(rgb(0x2F5FCB), 1.),
                                ))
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
                                .child(div().text_color(c.muted).child(ta(
                                    cx,
                                    "settings-about-version",
                                    crate::args![("version", version.to_string())],
                                ))),
                        ),
                )
                .child(setting_row(
                    t(cx, "settings-about-license"),
                    Some(t(cx, "settings-about-license-desc")),
                    div().font_weight(FontWeight::SEMIBOLD).child("Apache-2.0"),
                    &c,
                ))
                .child(setting_row(
                    t(cx, "settings-about-third-party"),
                    Some(t(cx, "settings-about-third-party-desc")),
                    div(),
                    &c,
                )),
        )
        .child(updates_section(app, cx))
        .child(section(t(cx, "settings-about-links"), None, &c).children(links))
        .child(
            section(t(cx, "settings-about-trademark"), None, &c)
                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "settings-about-trademark-body")))
                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "settings-about-name-notice"))),
        )
        .into_any_element()
}

fn link_button(id: &'static str, label: SharedString, url: String, cx: &mut Context<HermesApp>) -> AnyElement {
    activatable(button(id, ButtonKind::Ghost, Some(IconName::ExternalLink), label, true, cx), cx, move |_, _, cx| {
        cx.open_url(&url)
    })
    .into_any_element()
}

fn checked_label(u: &Updates, cx: &App) -> Option<SharedString> {
    let at = u.last_checked?;
    let local = time::UtcOffset::current_local_offset().map(|o| at.to_offset(o)).unwrap_or(at);
    let locale = cx.global::<I18n>().locale();
    let date = crate::ui::new_instance_view::format_date(&local.date().to_string(), locale);
    let time = format!("{:02}:{:02}", local.hour(), local.minute());
    Some(ta(cx, "settings-updates-last-checked", crate::args![("date", date), ("time", time)]))
}

/// The "Updates" card: status + action, automatic check and channel.
fn updates_section(app: &mut HermesApp, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let model = app.screen::<Updates>(cx, |cx| updates::model(cx));
    let u = model.read(cx);
    let enabled = u.enabled();
    let can_download = u.can_download();
    let status = u.status.clone();
    let checked = checked_label(u, cx);
    let game_running = Updates::game_running(cx);
    let cfg = cx.global::<crate::settings::AppSettings>().config.updates.clone();

    let check_button = |cx: &mut Context<HermesApp>, label: SharedString| {
        let m = model.clone();
        activatable(
            button("upd-check", ButtonKind::Secondary, Some(IconName::RefreshCw), label, true, cx),
            cx,
            move |_, _, cx| {
                m.update(cx, |u, cx| u.check(cx));
            },
        )
        .into_any_element()
    };
    let busy = |label: SharedString, c: &Palette| {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(c.muted)
            .child(spinner(14., c.muted))
            .child(label)
            .into_any_element()
    };

    let mut notes: Option<(String, Option<String>)> = None;
    let (title, desc, control): (SharedString, Option<SharedString>, AnyElement) = match &status {
        UpdateStatus::Idle => {
            (t(cx, "settings-updates-idle"), checked.clone(), check_button(cx, t(cx, "settings-updates-check")))
        }
        UpdateStatus::Checking => {
            (t(cx, "settings-updates-checking"), checked.clone(), busy(t(cx, "settings-updates-checking-short"), &c))
        }
        UpdateStatus::UpToDate { latest } => (
            t(cx, "settings-updates-up-to-date"),
            Some(ta(cx, "settings-updates-latest", crate::args![("version", latest.clone())])).or(checked.clone()),
            check_button(cx, t(cx, "settings-updates-check")),
        ),
        UpdateStatus::Failed(msg) => {
            let text: SharedString = cx.global::<I18n>().message(msg).into();
            (t(cx, "settings-updates-failed"), Some(text), check_button(cx, t(cx, "settings-updates-retry")))
        }
        UpdateStatus::Available(info) => {
            notes = Some((info.notes.clone(), info.notes_url.clone()));
            let version = info.version.to_string();
            let control = if can_download {
                let m = model.clone();
                activatable(
                    button(
                        "upd-download",
                        ButtonKind::Primary,
                        Some(IconName::Download),
                        t(cx, "settings-updates-download"),
                        true,
                        cx,
                    ),
                    cx,
                    move |_, _, cx| {
                        m.update(cx, |u, cx| u.download(cx));
                    },
                )
                .into_any_element()
            } else {
                link_button(
                    "upd-manual",
                    t(cx, "settings-updates-download-manually"),
                    info.notes_url.clone().unwrap_or_else(|| RELEASES_URL.to_owned()),
                    cx,
                )
            };
            let desc = if can_download { None } else { Some(t(cx, "settings-updates-manual-desc")) };
            (ta(cx, "settings-updates-available", crate::args![("version", version)]), desc, control)
        }
        UpdateStatus::Downloading { info, done, total } => {
            notes = Some((info.notes.clone(), info.notes_url.clone()));
            let fraction = if *total > 0 { *done as f32 / *total as f32 } else { 0. };
            let m = model.clone();
            let cancel = activatable(
                button("upd-cancel", ButtonKind::Ghost, Some(IconName::X), t(cx, "settings-updates-cancel"), true, cx),
                cx,
                move |_, _, cx| {
                    m.update(cx, |u, cx| u.cancel_download(cx));
                },
            );
            let progress = ta(
                cx,
                "settings-updates-progress",
                crate::args![("done", format_bytes(*done, cx)), ("total", format_bytes(*total, cx))],
            );
            let control = div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(progress_bar(fraction, 180., &c))
                        .child(div().text_size(px(11.)).text_color(c.muted).child(progress)),
                )
                .child(cancel)
                .into_any_element();
            (ta(cx, "settings-updates-downloading", crate::args![("version", info.version.to_string())]), None, control)
        }
        UpdateStatus::Ready(staged) => {
            notes = Some((staged.notes.clone(), staged.notes_url.clone()));
            let control = if game_running {
                button(
                    "upd-restart",
                    ButtonKind::Secondary,
                    Some(IconName::CircleArrowUp),
                    t(cx, "settings-updates-restart"),
                    true,
                    cx,
                )
                .opacity(0.5)
                .cursor_default()
                .into_any_element()
            } else {
                let m = model.clone();
                activatable(
                    button(
                        "upd-restart",
                        ButtonKind::Primary,
                        Some(IconName::CircleArrowUp),
                        t(cx, "settings-updates-restart"),
                        true,
                        cx,
                    ),
                    cx,
                    move |_, _, cx| {
                        m.update(cx, |u, cx| u.restart_to_update(cx));
                    },
                )
                .into_any_element()
            };
            let desc =
                if game_running { t(cx, "settings-updates-close-game") } else { t(cx, "settings-updates-ready-desc") };
            (ta(cx, "settings-updates-ready", crate::args![("version", staged.version.clone())]), Some(desc), control)
        }
        UpdateStatus::Applying => {
            (t(cx, "settings-updates-applying"), None, busy(t(cx, "settings-updates-applying-short"), &c))
        }
    };

    let channel_seg = {
        let m = model.clone();
        segmented(
            "upd-channel",
            vec![
                (t(cx, "settings-updates-channel-stable"), cfg.channel == UpdateChannel::Stable, enabled),
                (t(cx, "settings-updates-channel-prerelease"), cfg.channel == UpdateChannel::Prerelease, enabled),
            ],
            false,
            cx,
            move |_, i, _, cx| {
                let channel = if i == 1 { UpdateChannel::Prerelease } else { UpdateChannel::Stable };
                m.update(cx, |u, cx| u.set_channel(channel, cx));
            },
        )
    };
    let auto = toggle_switch("upd-auto-check")
        .checked(cfg.auto_check)
        .disabled(!enabled)
        .on_click(|on, _, cx| Updates::set_auto_check(*on, cx));

    let status_row = if enabled {
        setting_row(title, desc, control, &c)
    } else {
        setting_row(t(cx, "settings-updates-idle"), None, div(), &c)
    };
    section(
        t(cx, "settings-updates"),
        Some(ta(cx, "settings-updates-desc", crate::args![("version", updates::CURRENT_VERSION)])),
        &c,
    )
    .when(!enabled, |d| d.child(banner(Tone::Info, t(cx, "update-no-key"), None, &c)))
    .when(enabled, |d| d.child(status_row))
    .when_some(notes, |d, (text, url)| {
        let blocks = release_notes::parse(&text);
        let url = url.unwrap_or_else(|| RELEASES_URL.to_owned());
        d.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(12.))
                .rounded(px(8.))
                .bg(c.surface2)
                .border_1()
                .border_color(c.border)
                .child(
                    div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "settings-updates-notes")),
                )
                .child(if blocks.is_empty() {
                    div()
                        .text_size(px(12.))
                        .text_color(c.subtle)
                        .child(t(cx, "settings-updates-notes-empty"))
                        .into_any_element()
                } else {
                    div()
                        .id("upd-notes-body")
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .max_h(px(NOTES_MAX_HEIGHT))
                        .overflow_y_scroll()
                        .text_size(px(12.))
                        .children(release_notes::elements(blocks, &c))
                        .into_any_element()
                })
                .child(div().flex().child(link_button("upd-notes", t(cx, "settings-updates-notes-link"), url, cx))),
        )
    })
    .child(setting_row(t(cx, "settings-updates-auto"), Some(t(cx, "settings-updates-auto-desc")), auto, &c))
    .child(setting_row(
        t(cx, "settings-updates-channel"),
        Some(t(cx, "settings-updates-channel-desc")),
        channel_seg,
        &c,
    ))
    .into_any_element()
}
