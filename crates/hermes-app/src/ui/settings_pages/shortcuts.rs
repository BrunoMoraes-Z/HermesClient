//! Settings → Shortcuts: the launcher shortcuts (design system §6), editable. Each action has a
//! primary chord plus aliases; clicking one captures a new chord ("Press keys…": Esc cancels,
//! Backspace/Delete removes), `+` adds an alias, `×` removes one, and actions can be reset one by
//! one or all at once. Chords used by another action ask before moving; reserved ones are refused
//! with the reason. The model and rules are in [`crate::shortcuts`], the runtime in
//! [`crate::services::shortcuts`].

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Div, Focusable as _, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement as _, Styled, Window, div, px,
};

use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::services::shortcuts::{self as svc, Shortcuts};
use crate::shortcuts::{Chord, KeyOs, MAX_CHORDS, ShortcutAction};
use crate::theme::{Palette, colors};
use crate::ui::kit::{Tone, activatable, banner, page_title, section};
use crate::ui::widgets::{ButtonKind, button, icon, keycap};

/// Fixed keys: `(key names, Fluent id of the action)`.
const FIXED: [(&[&str], &str); 3] = [
    (&["escape"], "settings-shortcut-escape"),
    (&["tab"], "settings-shortcut-tab"),
    (&["enter"], "settings-shortcut-activate"),
];

fn tip(text: SharedString) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView + 'static {
    move |w, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(w, cx)
}

/// Keycaps of one chord (`Ctrl` `Shift` `K`).
fn caps(chord: &Chord, os: KeyOs, c: &Palette) -> Div {
    div().flex().items_center().gap(px(3.)).children(chord.labels(os).into_iter().map(|l| keycap(l, c)))
}

/// The accent "Press keys…" box shown in place of the slot being captured.
fn capture_box(action: ShortcutAction, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(30.))
        .pl(px(10.))
        .pr(px(4.))
        .rounded(px(6.))
        .border_1()
        .border_color(c.accent)
        .bg(c.accent_soft)
        .text_color(c.accent)
        .font_weight(FontWeight::SEMIBOLD)
        .child(icon(IconName::Keyboard, 14., c.accent))
        .child(t(cx, "settings-shortcuts-press"))
        .when(action.allows_plain_escape(), |d| {
            d.child(activatable(
                button("shortcut-use-esc", ButtonKind::Ghost, None, t(cx, "settings-shortcuts-use-esc"), true, cx)
                    .h(px(22.))
                    .px(px(8.)),
                cx,
                |_, _, cx| svc::capture_escape(cx),
            ))
        })
        .when(!action.allows_plain_escape(), |d| d.pr(px(10.)))
        .into_any_element()
}

fn action_row(action: ShortcutAction, index: usize, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let (chords, os, capture, conflict, refused, is_default) = {
        let s = Shortcuts::get(cx);
        (
            s.map.chords(action).to_vec(),
            s.map.os(),
            s.capture.filter(|k| k.action == action),
            s.conflict.clone().filter(|k| k.action == action),
            s.refused.clone().filter(|r| r.0 == action),
            s.map.is_default(action),
        )
    };
    let label = t(cx, action.label_id());
    let mut slots: Vec<AnyElement> = Vec::new();
    for (slot, chord) in chords.iter().enumerate() {
        if capture.is_some_and(|k| k.slot == slot) {
            slots.push(capture_box(action, cx));
            continue;
        }
        let primary = slot == 0;
        let chip = activatable(
            div()
                .id(("shortcut-chord", index * 16 + slot))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(30.))
                .px(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(if primary { c.border_strong } else { c.border })
                .bg(if primary { c.surface2 } else { c.surface })
                .cursor_pointer()
                .hover(move |s| s.border_color(c.accent))
                .tooltip(tip(t(cx, "settings-shortcuts-change")))
                .child(caps(chord, os, &c)),
            cx,
            move |this, window, cx| {
                this.focus_handle(cx).focus(window, cx);
                svc::start_capture(action, slot, cx);
            },
        );
        let remove = activatable(
            div()
                .id(("shortcut-remove", index * 16 + slot))
                .flex()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(move |s| s.bg(c.surface3))
                .tooltip(tip(t(cx, "settings-shortcuts-remove")))
                .child(icon(IconName::X, 12., c.muted)),
            cx,
            move |_, _, cx| svc::remove(action, slot, cx),
        );
        slots.push(div().flex().items_center().gap(px(2.)).child(chip).child(remove).into_any_element());
    }
    let adding = capture.is_some_and(|k| k.slot >= chords.len());
    if adding {
        slots.push(capture_box(action, cx));
    } else if chords.is_empty() {
        slots.push(
            div()
                .text_size(px(12.))
                .text_color(c.subtle)
                .italic()
                .child(t(cx, "settings-shortcuts-not-set"))
                .into_any_element(),
        );
    }
    let add = (!adding && chords.len() < MAX_CHORDS).then(|| {
        let len = chords.len();
        activatable(
            div()
                .id(("shortcut-add", index))
                .flex()
                .items_center()
                .justify_center()
                .size(px(30.))
                .rounded(px(6.))
                .border_1()
                .border_color(c.border)
                .border_dashed()
                .cursor_pointer()
                .hover(move |s| s.bg(c.surface2).border_color(c.accent))
                .tooltip(tip(t(cx, "settings-shortcuts-add")))
                .child(icon(IconName::Plus, 14., c.muted)),
            cx,
            move |this, window, cx| {
                this.focus_handle(cx).focus(window, cx);
                svc::start_capture(action, len, cx);
            },
        )
    });
    let reset = (!is_default).then(|| {
        activatable(
            div()
                .id(("shortcut-reset", index))
                .flex()
                .items_center()
                .justify_center()
                .size(px(30.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |s| s.bg(c.surface2))
                .tooltip(tip(t(cx, "settings-shortcuts-reset")))
                .child(icon(IconName::RotateCcw, 14., c.muted)),
            cx,
            move |_, _, cx| svc::reset(action, cx),
        )
    });

    let hint = capture.map(|_| {
        div().text_size(px(12.)).text_color(c.muted).child(t(cx, "settings-shortcuts-capture-hint")).into_any_element()
    });
    let refused_line = refused.map(|(_, chord, r)| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(c.danger)
            .child(icon(IconName::CircleX, 13., c.danger))
            .child(ta(cx, r.message_id(), crate::args![("chord", chord.display(os))]))
            .into_any_element()
    });
    let conflict_banner = conflict.map(|k| {
        let text = ta(
            cx,
            "settings-shortcuts-conflict",
            crate::args![
                ("chord", k.chord.display(os)),
                ("action", t(cx, k.other.label_id()).to_string()),
                ("target", label.to_string())
            ],
        );
        let actions = div()
            .flex()
            .gap(px(8.))
            .child(activatable(
                button("shortcut-replace", ButtonKind::Primary, None, t(cx, "settings-shortcuts-replace"), true, cx),
                cx,
                |_, _, cx| svc::resolve_conflict(true, cx),
            ))
            .child(activatable(
                button("shortcut-cancel", ButtonKind::Secondary, None, t(cx, "settings-shortcuts-cancel"), true, cx),
                cx,
                |_, _, cx| svc::resolve_conflict(false, cx),
            ))
            .into_any_element();
        banner(Tone::Warning, text, Some(actions), &c).into_any_element()
    });

    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .py(px(10.))
        .border_b_1()
        .border_color(c.border)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .min_h(px(32.))
                .child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).child(label))
                .child(div().flex().flex_wrap().items_center().justify_end().gap(px(8.)).children(slots))
                .when_some(add, |d, a| d.child(a))
                .child(div().w(px(30.)).flex_none().when_some(reset, |d, r| d.child(r))),
        )
        .when_some(hint, |d, h| d.child(div().flex().justify_end().child(h)))
        .when_some(refused_line, |d, r| d.child(div().flex().justify_end().child(r)))
        .when_some(conflict_banner, |d, b| d.child(b))
        .into_any_element()
}

pub fn render(_app: &mut HermesApp, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let (os, all_default) = {
        let s = Shortcuts::get(cx);
        (s.map.os(), s.map.is_all_default())
    };
    let rows: Vec<AnyElement> = {
        let config = cx.global::<crate::settings::AppSettings>().config.clone();
        ShortcutAction::all()
            .enumerate()
            .filter(|(_, a)| a.is_enabled(&config))
            .map(|(i, a)| action_row(a, i, cx))
            .collect()
    };
    let os_arg = if os == KeyOs::Mac { "mac" } else { "other" };
    let rules = ta(cx, "settings-shortcuts-rules", crate::args![("os", os_arg)]);
    let reset_all = activatable(
        button(
            "shortcuts-reset-all",
            ButtonKind::Secondary,
            Some(IconName::RotateCcw),
            t(cx, "settings-shortcuts-reset-all"),
            true,
            cx,
        )
        .when(all_default, |d| d.opacity(0.5).cursor_default()),
        cx,
        move |_, _, cx| {
            if !all_default {
                svc::reset_all(cx);
            }
        },
    );
    let fixed: Vec<AnyElement> = FIXED
        .iter()
        .map(|(keys, id)| {
            div()
                .flex()
                .items_center()
                .h(px(44.))
                .border_b_1()
                .border_color(c.border)
                .child(div().flex_1().child(t(cx, id)))
                .child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .children(keys.iter().map(|k| keycap(crate::shortcuts::key_label(k, os), &c))),
                )
                .into_any_element()
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(page_title(t(cx, "settings-shortcuts"), Some(t(cx, "settings-shortcuts-subtitle")), &c))
        .child(banner(Tone::Info, rules, None, &c))
        .child(
            section(t(cx, "settings-shortcuts-global"), Some(t(cx, "settings-shortcuts-global-desc")), &c)
                .children(rows)
                .child(div().flex().justify_end().pt(px(4.)).child(reset_all)),
        )
        .child(
            section(t(cx, "settings-shortcuts-fixed"), Some(t(cx, "settings-shortcuts-fixed-desc")), &c)
                .children(fixed),
        )
        .into_any_element()
}
