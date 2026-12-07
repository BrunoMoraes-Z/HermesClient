//! Small stateless building blocks styled with the design tokens (design system §4).

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, Stateful, Styled, div, linear_color_stop, linear_gradient,
    px,
};

use crate::model::InstanceArt;
use crate::theme::{Palette, colors, hsla};

pub fn icon(name: IconName, size: f32, color: Hsla) -> Icon {
    Icon::new(name).w(px(size)).h(px(size)).text_color(color)
}

/// Column/section label: 11 / 600, upper case.
pub fn section_label(text: impl Into<SharedString>, c: &Palette) -> Div {
    let text: SharedString = text.into();
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c.muted)
        .child(SharedString::from(text.to_uppercase()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
}

/// Button with optional leading icon. Height 34 (30 when `dense`).
pub fn button(
    id: impl Into<ElementId>,
    kind: ButtonKind,
    leading: Option<IconName>,
    label: impl Into<SharedString>,
    dense: bool,
    cx: &App,
) -> Stateful<Div> {
    let c = colors(cx);
    let (bg, hover, fg, border) = match kind {
        ButtonKind::Primary => (c.accent, c.accent_hover, c.accent_fg, None),
        ButtonKind::Secondary => (c.surface2, c.surface3, c.text, Some(c.border)),
        ButtonKind::Ghost => (Hsla::transparent_black(), c.surface2, c.text, None),
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(if dense { 30. } else { 34. }))
        .px(px(14.))
        .rounded(px(8.))
        .bg(bg)
        .text_color(fg)
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .when_some(border, |d, b| d.border_1().border_color(b))
        .hover(move |s| s.bg(hover))
        .when_some(leading, |d, i| d.child(icon(i, 15., fg)))
        .child(label.into())
}

/// Square icon-only button (34×34 or `size`).
pub fn icon_button(id: impl Into<ElementId>, name: IconName, size: f32, bordered: bool, cx: &App) -> Stateful<Div> {
    let c = colors(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(8.))
        .cursor_pointer()
        .text_color(c.muted)
        .when(bordered, |d| d.bg(c.surface2).border_1().border_color(c.border))
        .hover(move |s| s.bg(c.surface3).text_color(c.text))
        .child(icon(name, 16., c.muted))
}

/// Filter chip (pill). Active: accent outline + soft background.
pub fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, active: bool, cx: &App) -> Stateful<Div> {
    let c = colors(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(30.))
        .px(px(12.))
        .rounded(px(15.))
        .border_1()
        .text_size(px(13.))
        .cursor_pointer()
        .map(|d| {
            if active {
                d.bg(c.accent_soft).border_color(c.accent).text_color(c.accent)
            } else {
                d.bg(c.surface).border_color(c.border).text_color(c.muted).hover(move |s| s.bg(c.surface2))
            }
        })
        .child(label.into())
}

/// Small rounded tag (status, origin) with optional icon.
pub fn tag(label: impl Into<SharedString>, leading: Option<IconName>, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(26.))
        .px(px(8.))
        .rounded(px(6.))
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .when_some(leading, |d, i| d.child(icon(i, 13., fg)))
        .child(label.into())
}

/// Keyboard key cap.
pub fn keycap(label: impl Into<SharedString>, c: &Palette) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .border_1()
        .border_color(c.border_strong)
        .bg(c.surface2)
        .text_size(px(11.))
        .text_color(c.muted)
        .child(label.into())
}

/// Instance art: gradient square with a white glyph.
pub fn art(a: &InstanceArt, size: f32, radius: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(radius))
        .bg(linear_gradient(135., linear_color_stop(hsla(a.from), 0.), linear_color_stop(hsla(a.to), 1.)))
        .child(icon(a.glyph, size * 0.46, gpui_kit::white()))
}

/// Horizontal progress bar.
pub fn progress_bar(fraction: f32, width: f32, c: &Palette) -> Div {
    let fraction = fraction.clamp(0., 1.);
    div()
        .w(px(width))
        .h(px(4.))
        .rounded(px(2.))
        .bg(c.surface3)
        .child(div().h_full().w(px(width * fraction)).rounded(px(2.)).bg(c.accent))
}

/// Empty "under construction" body used by screens that are not built yet.
pub fn under_construction(title: impl Into<SharedString>, body: impl Into<SharedString>, cx: &App) -> AnyElement {
    let c = colors(cx);
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .py(px(80.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(56.))
                .rounded(px(14.))
                .bg(c.surface2)
                .child(icon(IconName::Construction, 26., c.muted)),
        )
        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .child(div().text_color(c.muted).child(body.into()))
        .into_any_element()
}
