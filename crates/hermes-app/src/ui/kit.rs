//! Form building blocks shared by the Discover, New instance, Icon picker, Accounts and global
//! Settings screens. Every interactive element is a tab stop (`tab_index(0)`), shows the 2 px accent
//! focus ring and activates with Enter/Space as well as the mouse.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::theme::{Palette, colors};
use crate::ui::widgets::icon;

/// Makes a clickable element keyboard accessible: tab stop, focus ring, Enter/Space trigger `f`.
pub fn activatable<V: 'static>(
    el: Stateful<Div>,
    cx: &mut Context<V>,
    f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let c = colors(cx);
    let f = Rc::new(f);
    let f2 = f.clone();
    el.tab_index(0)
        .focus_visible(move |s| s.border_2().border_color(c.accent))
        .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
            // Handled here: containers that close open menus on click must not see it.
            cx.stop_propagation();
            f(this, w, cx)
        }))
        .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, w, cx| {
            if matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
                f2(this, w, cx);
            }
        }))
}

/// Page title (22/700) + optional subtitle.
pub fn page_title(title: SharedString, subtitle: Option<SharedString>, c: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .pb(px(14.))
        .child(div().text_size(px(22.)).font_weight(FontWeight::BOLD).child(title))
        .when_some(subtitle, |d, s| d.child(div().text_color(c.muted).child(s)))
}

/// Card / panel (surface, border, radius 12).
pub fn card(c: &Palette) -> Div {
    div().flex().flex_col().rounded(px(12.)).bg(c.surface).border_1().border_color(c.border)
}

/// Card with a section title, description and body.
pub fn section(title: SharedString, desc: Option<SharedString>, c: &Palette) -> Div {
    card(c).gap(px(12.)).p(px(20.)).child(
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .when_some(desc, |d, s| d.child(div().text_size(px(12.)).text_color(c.muted).child(s))),
    )
}

/// Row: title + description on the left, a control on the right.
pub fn setting_row(title: SharedString, desc: Option<SharedString>, control: impl IntoElement, c: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .py(px(12.))
        .border_b_1()
        .border_color(c.border)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .when_some(desc, |d, s| d.child(div().text_size(px(12.)).text_color(c.muted).child(s))),
        )
        .child(control)
}

/// Field label (12/500 muted).
/// The grip of a reorderable row; add `on_drag` to it. Windows has no "grab" cursor in GPUI (it
/// shows the arrow), so the up/down resize cursor marks it, with a highlight on hover and press.
/// A disabled grip only shows the icon.
pub fn drag_handle(id: impl Into<ElementId>, enabled: bool, c: &Palette) -> Stateful<Div> {
    let (hover, pressed) = (c.surface2, c.surface3);
    let base = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(24.))
        .h(px(32.))
        .rounded(px(6.))
        .child(icon(IconName::GripVertical, 15., c.subtle));
    if enabled { base.cursor_row_resize().hover(move |s| s.bg(hover)).active(move |s| s.bg(pressed)) } else { base }
}

pub fn field_label(text: SharedString, c: &Palette) -> Div {
    div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(c.muted).child(text)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Success,
    Warning,
    Danger,
}

/// Banner with icon, text and optional action element.
pub fn banner(tone: Tone, text: SharedString, action: Option<AnyElement>, c: &Palette) -> Div {
    let (fg, bg, glyph) = match tone {
        Tone::Info => (c.accent, c.accent_soft, IconName::Info),
        Tone::Success => (c.success, c.success_soft, IconName::CircleCheck),
        Tone::Warning => (c.warning, c.warning_soft, IconName::TriangleAlert),
        Tone::Danger => (c.danger, c.danger_soft, IconName::CircleX),
    };
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(10.))
        .bg(bg)
        .border_1()
        .border_color(fg.opacity(0.35))
        .child(icon(glyph, 16., fg))
        .child(div().flex_1().min_w_0().text_color(c.text).child(text))
        .when_some(action, |d, a| d.child(a))
}

/// Segmented control. `options`: `(label, active, enabled)`.
pub fn segmented<V: 'static>(
    id: impl Into<SharedString>,
    options: Vec<(SharedString, bool, bool)>,
    full_width: bool,
    cx: &mut Context<V>,
    on_select: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
) -> Div {
    let c = colors(cx);
    let id: SharedString = id.into();
    let on_select = Rc::new(on_select);
    div().flex().gap(px(2.)).p(px(3.)).rounded(px(8.)).bg(c.surface).border_1().border_color(c.border).children(
        options.into_iter().enumerate().map(|(i, (label, active, enabled))| {
            let f = on_select.clone();
            let el = div()
                .id(ElementId::NamedInteger(id.clone(), i as u64))
                .h(px(28.))
                .px(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .when(full_width, |d| d.flex_1())
                .rounded(px(6.))
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .child(label)
                .when(active, |d| d.bg(c.surface3).font_weight(FontWeight::SEMIBOLD).text_color(c.text))
                .when(!active && enabled, |d| {
                    d.text_color(c.muted).cursor_pointer().hover(move |st| st.text_color(c.text))
                })
                .when(!enabled, |d| d.text_color(c.subtle));
            if enabled {
                activatable(el, cx, move |this, w, cx| f(this, i, w, cx)).into_any_element()
            } else {
                el.into_any_element()
            }
        }),
    )
}

/// Underlined tab strip (project type tabs).
pub fn tab_strip<V: 'static>(
    id: impl Into<SharedString>,
    options: Vec<(SharedString, bool)>,
    cx: &mut Context<V>,
    on_select: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
) -> Div {
    let c = colors(cx);
    let id: SharedString = id.into();
    let on_select = Rc::new(on_select);
    div().flex().items_center().gap(px(4.)).children(options.into_iter().enumerate().map(|(i, (label, active))| {
        let f = on_select.clone();
        let el = div()
            .id(ElementId::NamedInteger(id.clone(), i as u64))
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .cursor_pointer()
            .border_b_2()
            .border_color(if active { c.accent } else { gpui_kit::transparent_black() })
            .text_color(if active { c.text } else { c.muted })
            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
            .hover(move |s| s.text_color(c.text))
            .child(label);
        activatable(el, cx, move |this, w, cx| f(this, i, w, cx))
    }))
}

/// Checkbox row (custom-drawn, keyboard accessible).
pub fn checkbox<V: 'static>(
    id: impl Into<ElementId>,
    label: SharedString,
    checked: bool,
    trailing: Option<SharedString>,
    cx: &mut Context<V>,
    on_toggle: impl Fn(&mut V, bool, &mut Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let c = colors(cx);
    let el = div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(30.))
        .px(px(4.))
        .rounded(px(6.))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .cursor_pointer()
        .hover(move |s| s.bg(c.surface2))
        .child(check_box(checked, &c))
        .child(div().flex_1().min_w_0().truncate().text_color(if checked { c.text } else { c.muted }).child(label))
        .when_some(trailing, |d, t| d.child(div().text_size(px(12.)).text_color(c.subtle).child(t)));
    activatable(el, cx, move |this, w, cx| on_toggle(this, !checked, w, cx))
}

pub fn check_box(checked: bool, c: &Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(4.))
        .border_1()
        .border_color(if checked { c.accent } else { c.border_strong })
        .when(checked, |d| d.bg(c.accent).child(icon(IconName::Check, 12., c.accent_fg)))
}

pub fn radio_dot(active: bool, c: &Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(8.))
        .border_1()
        .border_color(if active { c.accent } else { c.border_strong })
        .when(active, |d| d.child(div().size(px(6.)).rounded(px(3.)).bg(c.accent)))
}

/// Radio card (title, description, optional leading icon). `height` is a minimum: long translations
/// wrap, and cards of one row stretch to the same height.
#[allow(clippy::too_many_arguments)]
pub fn radio_card<V: 'static>(
    id: impl Into<ElementId>,
    glyph: Option<IconName>,
    title: SharedString,
    desc: SharedString,
    active: bool,
    height: f32,
    cx: &mut Context<V>,
    on_select: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let c = colors(cx);
    let el = div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(4.))
        .min_h(px(height))
        .p(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(if active { c.accent } else { c.border })
        .bg(if active { c.accent_soft } else { c.surface })
        .cursor_pointer()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .when_some(glyph, |d, g| d.child(icon(g, 15., if active { c.accent } else { c.muted })))
                .child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(radio_dot(active, &c)),
        )
        .child(div().text_size(px(12.)).text_color(c.muted).child(desc));
    activatable(el, cx, on_select)
}

/// Dropdown trigger (looks like a select). The menu itself is rendered by the screen with
/// [`dropdown_menu`] when open.
pub fn dropdown_trigger<V: 'static>(
    id: impl Into<ElementId>,
    leading: Option<IconName>,
    label: SharedString,
    open: bool,
    cx: &mut Context<V>,
    on_toggle: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let c = colors(cx);
    let el = div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(36.))
        .px(px(12.))
        .rounded(px(8.))
        .bg(c.bg)
        .border_1()
        .border_color(if open { c.accent } else { c.border })
        .cursor_pointer()
        .hover(move |s| s.border_color(c.border_strong))
        .when_some(leading, |d, g| d.child(icon(g, 15., c.muted)))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(icon(if open { IconName::ChevronUp } else { IconName::ChevronDown }, 15., c.muted));
    activatable(el, cx, on_toggle)
}

/// Menu items under a dropdown trigger: `(label, selected)`.
pub fn dropdown_menu<V: 'static>(
    id: impl Into<SharedString>,
    items: Vec<(SharedString, bool)>,
    cx: &mut Context<V>,
    on_pick: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let c = colors(cx);
    let id: SharedString = id.into();
    let on_pick = Rc::new(on_pick);
    div()
        .id(ElementId::Name(format!("{id}-menu").into()))
        .absolute()
        .top(px(40.))
        .left_0()
        .right_0()
        .max_h(px(240.))
        .overflow_y_scroll()
        .p(px(4.))
        .rounded(px(10.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border_strong)
        .occlude()
        .children(items.into_iter().enumerate().map(|(i, (label, selected))| {
            let f = on_pick.clone();
            let el = div()
                .id(ElementId::NamedInteger(id.clone(), i as u64))
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(32.))
                .px(px(10.))
                .rounded(px(6.))
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .cursor_pointer()
                .hover(move |s| s.bg(c.surface2))
                .when(selected, |d| d.bg(c.accent_soft))
                .child(div().flex_1().truncate().child(label))
                .when(selected, |d| d.child(icon(IconName::Check, 14., c.accent)));
            activatable(el, cx, move |this, w, cx| f(this, i, w, cx))
        }))
}

/// Small pill tag (metadata).
pub fn pill(label: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(20.))
        .px(px(6.))
        .rounded(px(4.))
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.))
        .child(label.into())
}

/// Monospace text (versions, paths).
pub fn mono(text: impl Into<SharedString>, cx: &App) -> Div {
    let font = cx.global::<crate::theme::ActiveTheme>().fonts.mono.clone();
    div().font_family(font).text_size(px(12.)).child(text.into())
}

/// Modal frame: scrim + centered dialog. The caller closes it from `on_close`.
pub fn modal<V: 'static>(
    id: &'static str,
    width: f32,
    body: impl IntoElement,
    cx: &mut Context<V>,
    on_close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> AnyElement {
    let c = colors(cx);
    div()
        .id(id)
        .absolute()
        .inset_0()
        .bg(c.overlay)
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
            cx.stop_propagation();
            on_close(this, w, cx)
        }))
        .child(
            div()
                .id(ElementId::Name(format!("{id}-dialog").into()))
                .occlude()
                .on_click(|_, _, cx| cx.stop_propagation())
                .w(px(width))
                .max_h_full()
                .rounded(px(14.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border_strong)
                .overflow_hidden()
                .child(body),
        )
        .into_any_element()
}

/// Human-readable byte size with locale number formatting.
pub fn format_bytes(bytes: u64, cx: &App) -> String {
    let i18n = cx.global::<crate::i18n::I18n>();
    let b = bytes as f64;
    if b >= 1024. * 1024. * 1024. {
        format!("{} GB", i18n.number(b / (1024. * 1024. * 1024.), 1))
    } else if b >= 1024. * 1024. {
        format!("{} MB", i18n.number(b / (1024. * 1024.), 1))
    } else if b >= 1024. {
        format!("{} KB", i18n.number(b / 1024., 0))
    } else {
        format!("{bytes} B")
    }
}

/// Compact count (`58.2 M`, `12.4 k`) with locale formatting.
pub fn format_count(n: u64, cx: &App) -> String {
    let i18n = cx.global::<crate::i18n::I18n>();
    let v = n as f64;
    if v >= 1_000_000. {
        format!("{} M", i18n.number(v / 1_000_000., 1))
    } else if v >= 1_000. {
        format!("{} k", i18n.number(v / 1_000., 1))
    } else {
        n.to_string()
    }
}

/// Numeric stepper: `[-] value [+]`.
pub fn stepper<V: 'static>(
    id: &'static str,
    value: SharedString,
    cx: &mut Context<V>,
    on_step: impl Fn(&mut V, i32, &mut Window, &mut Context<V>) + 'static,
) -> Div {
    let c = colors(cx);
    let f = Rc::new(on_step);
    let (f1, f2) = (f.clone(), f);
    let btn = |suffix: &'static str, glyph: IconName| {
        div()
            .id(ElementId::Name(format!("{id}-{suffix}").into()))
            .flex()
            .items_center()
            .justify_center()
            .size(px(30.))
            .rounded(px(6.))
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .cursor_pointer()
            .hover(move |s| s.bg(c.surface3))
            .child(icon(glyph, 14., c.muted))
    };
    let minus = activatable(btn("dec", IconName::Minus), cx, move |this, w, cx| f1(this, -1, w, cx));
    let plus = activatable(btn("inc", IconName::Plus), cx, move |this, w, cx| f2(this, 1, w, cx));
    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(8.))
        .bg(c.bg)
        .border_1()
        .border_color(c.border)
        .child(minus)
        .child(div().min_w(px(84.)).text_center().font_weight(FontWeight::MEDIUM).child(value))
        .child(plus)
}

/// Paints an absolutely positioned popup (menu) above later siblings.
pub fn float(el: impl IntoElement) -> AnyElement {
    gpui_kit::deferred(el).with_priority(1).into_any_element()
}
