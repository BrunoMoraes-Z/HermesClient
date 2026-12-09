//! Settings → Default sandbox: profile applied to new instances and the permissions it implies
//! (`hermes_core::SandboxPolicy::for_profile`). Instances can override them in their own settings.

use gpui_kit::assets::IconName;
use gpui_kit::{AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, Window, div, px};
use hermes_core::sandbox::NetworkPolicy;
use hermes_core::{Permission, SandboxPolicy, SandboxProfile};

use crate::app::HermesApp;
use crate::i18n::t;
use crate::services::AppModels;
use crate::theme::{Palette, colors};
use crate::ui::kit::{Tone, banner, page_title, radio_card, section};
use crate::ui::widgets::icon;

fn permission(p: Permission, c: &Palette, cx: &gpui_kit::App) -> (SharedString, gpui_kit::Hsla) {
    match p {
        Permission::Allow => (t(cx, "settings-sandbox-allow"), c.muted),
        Permission::Ask => (t(cx, "settings-sandbox-ask"), c.warning),
        Permission::Deny => (t(cx, "settings-sandbox-deny"), c.success),
    }
}

pub fn render(_app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let current = cx.global::<crate::settings::AppSettings>().config.sandbox.profile;
    let profiles = [
        (SandboxProfile::Strict, IconName::ShieldCheck, "settings-sandbox-strict", "settings-sandbox-strict-desc"),
        (SandboxProfile::Balanced, IconName::Shield, "settings-sandbox-balanced", "settings-sandbox-balanced-desc"),
        (SandboxProfile::Off, IconName::ShieldOff, "settings-sandbox-off", "settings-sandbox-off-desc"),
    ];
    let cards: Vec<AnyElement> = profiles
        .iter()
        .enumerate()
        .map(|(i, (p, glyph, title, desc))| {
            let p = *p;
            radio_card(
                ("sandbox-profile", i),
                Some(*glyph),
                t(cx, title),
                t(cx, desc),
                p == current,
                92.,
                cx,
                move |_, _, cx| {
                    AppModels::get(cx).settings.update(cx, |s, cx| s.edit(cx, |c| c.sandbox.profile = p));
                },
            )
            .into_any_element()
        })
        .collect();
    let policy = SandboxPolicy::for_profile(current);
    let network = match policy.network {
        NetworkPolicy::AllowAll => (t(cx, "settings-sandbox-network-all"), c.muted),
        NetworkPolicy::ServerList => (t(cx, "settings-sandbox-network-list"), c.accent),
        NetworkPolicy::Blocked => (t(cx, "settings-sandbox-network-blocked"), c.success),
    };
    let children = if policy.allow_child_processes {
        (t(cx, "settings-sandbox-allow"), c.muted)
    } else {
        (t(cx, "settings-sandbox-deny"), c.success)
    };
    let rows = [
        (IconName::Globe, "settings-sandbox-perm-network", "settings-sandbox-perm-network-desc", network),
        (
            IconName::Mic,
            "settings-sandbox-perm-microphone",
            "settings-sandbox-perm-microphone-desc",
            permission(policy.microphone, &c, cx),
        ),
        (
            IconName::Monitor,
            "settings-sandbox-perm-loopback",
            "settings-sandbox-perm-loopback-desc",
            // Only "Allow" exempts the container ("Ask" grants nothing).
            permission(if policy.loopback == Permission::Allow { Permission::Allow } else { Permission::Deny }, &c, cx),
        ),
        (
            IconName::Package,
            "settings-sandbox-perm-packs",
            "settings-sandbox-perm-packs-desc",
            permission(policy.server_resource_packs, &c, cx),
        ),
        (
            IconName::Clipboard,
            "settings-sandbox-perm-clipboard",
            "settings-sandbox-perm-clipboard-desc",
            permission(policy.clipboard, &c, cx),
        ),
        (
            IconName::ExternalLink,
            "settings-sandbox-perm-links",
            "settings-sandbox-perm-links-desc",
            permission(policy.open_links, &c, cx),
        ),
        (IconName::Cpu, "settings-sandbox-perm-processes", "settings-sandbox-perm-processes-desc", children),
    ];
    let perm_rows: Vec<AnyElement> = rows
        .into_iter()
        .map(|(glyph, title, desc, (value, color))| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(10.))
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
                        .child(div().font_weight(FontWeight::MEDIUM).child(t(cx, title)))
                        .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, desc))),
                )
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color).child(value))
                .into_any_element()
        })
        .collect();
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(page_title(t(cx, "settings-sandbox"), Some(t(cx, "settings-sandbox-subtitle")), &c))
        .child(
            section(t(cx, "settings-sandbox-profile"), Some(t(cx, "settings-sandbox-profile-desc")), &c)
                .child(div().flex().gap(px(10.)).children(cards)),
        );
    if current == SandboxProfile::Off {
        col = col.child(banner(Tone::Danger, t(cx, "settings-sandbox-off-warning"), None, &c));
    }
    col.child(
        section(t(cx, "settings-sandbox-permissions"), Some(t(cx, "settings-sandbox-permissions-desc")), &c)
            .children(perm_rows),
    )
    .into_any_element()
}
