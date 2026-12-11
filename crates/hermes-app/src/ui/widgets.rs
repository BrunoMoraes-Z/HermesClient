//! Small stateless building blocks styled with the design tokens (design system §4).

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    Stateful, Styled, div, linear_color_stop, linear_gradient, px,
};

use crate::model::InstanceArt;
use crate::theme::{Palette, colors, hsla};

/// An on/off switch that shows the pointer cursor while hovered. gpui-component's `Switch` only
/// styles the disabled state ("not allowed" cursor), so an enabled one kept the arrow and did not
/// look clickable. The disabled cursor still wins: it is set on the inner track, drawn on top.
pub fn toggle_switch(id: impl Into<ElementId>) -> Switch {
    Switch::new(id).cursor_pointer()
}

pub fn icon(name: IconName, size: f32, color: Hsla) -> Icon {
    Icon::new(name).w(px(size)).h(px(size)).text_color(color)
}

/// Like [`icon`], but progress glyphs (`LoaderCircle`) spin continuously, so "installing",
/// "downloading" and other busy states visibly move.
pub fn live_icon(name: IconName, size: f32, color: Hsla) -> AnyElement {
    if matches!(name, IconName::LoaderCircle) {
        spinner(size, color)
    } else {
        icon(name, size, color).into_any_element()
    }
}

/// A spinning `LoaderCircle` (one turn per second, linear).
///
/// A spinner is a status indicator, not decoration, so it keeps turning when "reduce motion" is
/// on (GPUI freezes `with_animation` elements then, which happens whenever Windows' animation
/// effects are off). With reduce motion it turns in 8 discrete steps instead of continuously.
pub fn spinner(size: f32, color: Hsla) -> AnyElement {
    Spinner { size, color }.into_any_element()
}

#[derive(gpui_kit::IntoElement)]
struct Spinner {
    size: f32,
    color: Hsla,
}

impl gpui_kit::RenderOnce for Spinner {
    fn render(self, window: &mut gpui_kit::Window, cx: &mut App) -> impl IntoElement {
        use std::sync::OnceLock;
        use std::time::Instant;
        static EPOCH: OnceLock<Instant> = OnceLock::new();
        // Shared epoch: every spinner on screen turns in sync.
        let turn = EPOCH.get_or_init(Instant::now).elapsed().as_secs_f32() % 1.0;
        let turn = if cx.reduce_motion() { (turn * 8.).floor() / 8. } else { turn };
        window.request_animation_frame();
        icon(IconName::LoaderCircle, self.size, self.color)
            .transform(gpui_kit::Transformation::rotate(gpui_kit::percentage(turn)))
    }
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
    /// Destructive confirmation (delete): `danger` background.
    Danger,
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
        ButtonKind::Danger => (c.danger, c.danger.opacity(0.85), c.accent_fg, None),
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
        .when_some(leading, |d, i| d.child(live_icon(i, 15., fg)))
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
        .when_some(leading, |d, i| d.child(live_icon(i, 13., fg)))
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

/// Instance art: the icon image when there is one, else a gradient square with a white glyph.
pub fn art(a: &InstanceArt, size: f32, radius: f32) -> Div {
    if let Some(path) = &a.image {
        return div()
            .flex_none()
            .size(px(size))
            .rounded(px(radius))
            .overflow_hidden()
            .child(gpui_kit::img(path.clone()).size(px(size)).rounded(px(radius)));
    }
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
        .child(div().flex().items_center().justify_center().size(px(56.)).rounded(px(14.)).bg(c.surface2).child(icon(
            IconName::Construction,
            26.,
            c.muted,
        )))
        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .child(div().text_color(c.muted).child(body.into()))
        .into_any_element()
}

/// Page with a title and the "under construction" body (placeholder screens).
pub fn placeholder_page(title_id: &str, cx: &App) -> AnyElement {
    let c = colors(cx);
    div()
        .flex()
        .flex_col()
        .px(px(28.))
        .py(px(24.))
        .child(
            div()
                .text_size(px(24.))
                .font_weight(FontWeight::BOLD)
                .text_color(c.text)
                .child(crate::i18n::t(cx, title_id)),
        )
        .child(under_construction(
            crate::i18n::t(cx, "under-construction-title"),
            crate::i18n::t(cx, "under-construction-body"),
            cx,
        ))
        .into_any_element()
}

/// Modal shell (scrim + card + close) around the "under construction" body (placeholder modals).
pub fn placeholder_modal(
    _app: &mut crate::app::HermesApp,
    title_id: &str,
    cx: &mut gpui_kit::Context<crate::app::HermesApp>,
) -> AnyElement {
    use gpui_kit::StatefulInteractiveElement as _;
    let c = colors(cx);
    div()
        .id("placeholder-modal-scrim")
        .absolute()
        .inset_0()
        .bg(c.overlay)
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
        .child(
            div()
                .id("placeholder-modal")
                .occlude()
                .on_click(|_, _, cx| cx.stop_propagation())
                .flex()
                .flex_col()
                .w(px(640.))
                .rounded(px(14.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border_strong)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px(px(20.))
                        .py(px(16.))
                        .border_b_1()
                        .border_color(c.border)
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(17.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(crate::i18n::t(cx, title_id)),
                        )
                        .child(
                            icon_button("placeholder-modal-close", IconName::X, 30., false, cx)
                                .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                        ),
                )
                .child(under_construction(
                    crate::i18n::t(cx, "under-construction-title"),
                    crate::i18n::t(cx, "under-construction-body"),
                    cx,
                )),
        )
        .into_any_element()
}

/// Settings page body placeholder: title + "under construction" (no page padding).
pub fn placeholder_body(title_id: &str, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .child(div().text_size(px(22.)).font_weight(FontWeight::BOLD).child(crate::i18n::t(cx, title_id)))
        .child(under_construction(
            crate::i18n::t(cx, "under-construction-title"),
            crate::i18n::t(cx, "under-construction-body"),
            cx,
        ))
        .into_any_element()
}

/// Segmented control whose callback gets the selected index (usable from any view).
pub fn segmented_entity(
    id: &'static str,
    options: Vec<(SharedString, bool)>,
    cx: &App,
    on_select: impl Fn(usize, &mut App) + 'static,
) -> AnyElement {
    use gpui_kit::StatefulInteractiveElement as _;
    let c = colors(cx);
    let on_select = std::rc::Rc::new(on_select);
    div()
        .flex()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(8.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .children(options.into_iter().enumerate().map(|(i, (label, active))| {
            let f = on_select.clone();
            div()
                .id((id, i))
                .flex_1()
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(12.))
                .when(active, |d| d.bg(c.surface3).font_weight(FontWeight::SEMIBOLD).text_color(c.text))
                .when(!active, |d| d.text_color(c.muted).hover(move |st| st.text_color(c.text)))
                .child(label)
                .on_click(move |_, _, cx| f(i, cx))
        }))
        .into_any_element()
}
