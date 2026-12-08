//! Context menu (right click on cards/rows): a floating list of actions at the cursor.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Point, SharedString,
    StatefulInteractiveElement, Styled, Window, deferred, div, px,
};

use crate::app::HermesApp;
use crate::theme::colors;
use crate::ui::widgets::icon;

pub type MenuAction = Rc<dyn Fn(&mut HermesApp, &mut Window, &mut Context<HermesApp>)>;

#[derive(Clone)]
pub enum MenuEntry {
    Item {
        icon: Option<IconName>,
        label: SharedString,
        danger: bool,
        disabled: bool,
        action: MenuAction,
    },
    /// Account row (account switcher): player head, name, kind, check mark on the active one.
    Account {
        name: SharedString,
        detail: SharedString,
        /// Skin texture URL (the head falls back to the built-in skin).
        skin_url: Option<String>,
        /// Player UUID (default head without a custom skin).
        uuid: uuid::Uuid,
        active: bool,
        action: MenuAction,
    },
    /// Non-interactive caption.
    Header(SharedString),
    Separator,
}

impl MenuEntry {
    pub fn item(
        icon: IconName,
        label: impl Into<SharedString>,
        action: impl Fn(&mut HermesApp, &mut Window, &mut Context<HermesApp>) + 'static,
    ) -> Self {
        MenuEntry::Item {
            icon: Some(icon),
            label: label.into(),
            danger: false,
            disabled: false,
            action: Rc::new(action),
        }
    }

    pub fn danger(mut self) -> Self {
        if let MenuEntry::Item { danger, .. } = &mut self {
            *danger = true;
        }
        self
    }

    pub fn disabled(mut self, on: bool) -> Self {
        if let MenuEntry::Item { disabled, .. } = &mut self {
            *disabled = on;
        }
        self
    }
}

impl MenuEntry {
    /// Rendered height (used to keep the menu inside the window).
    fn height(&self) -> f32 {
        match self {
            MenuEntry::Item { .. } => ITEM_HEIGHT,
            MenuEntry::Account { .. } => ACCOUNT_HEIGHT,
            MenuEntry::Header(_) => 25.,
            MenuEntry::Separator => 9.,
        }
    }
}

/// Top-left corner of a `size` menu opened at `pos`, moved (flipped up/left) so it stays inside
/// a `viewport` with an 8 px margin.
pub fn fit_in_viewport(pos: (f32, f32), size: (f32, f32), viewport: (f32, f32)) -> (f32, f32) {
    const MARGIN: f32 = 8.;
    let fit = |p: f32, len: f32, max: f32| {
        if p + len > max - MARGIN { (max - MARGIN - len).max(MARGIN) } else { p.max(0.) }
    };
    (fit(pos.0, size.0, viewport.0), fit(pos.1, size.1, viewport.1))
}

#[derive(Clone)]
pub struct MenuState {
    pub position: Point<Pixels>,
    pub entries: Vec<MenuEntry>,
}

const MENU_WIDTH: f32 = 230.;
const ITEM_HEIGHT: f32 = 32.;
const ACCOUNT_HEIGHT: f32 = 42.;
/// The account switcher is a bit wider (head + name + kind).
const ACCOUNT_MENU_WIDTH: f32 = 260.;

impl HermesApp {
    pub fn open_menu(&mut self, position: Point<Pixels>, entries: Vec<MenuEntry>, cx: &mut Context<Self>) {
        self.menu = Some(MenuState { position, entries });
        cx.notify();
    }

    pub fn render_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.menu.clone()?;
        let c = colors(cx);
        let width = if state.entries.iter().any(|e| matches!(e, MenuEntry::Account { .. })) {
            ACCOUNT_MENU_WIDTH
        } else {
            MENU_WIDTH
        };
        let height = state.entries.iter().map(MenuEntry::height).sum::<f32>() + 10.;
        let viewport = window.viewport_size();
        let (left, top) = fit_in_viewport(
            (f32::from(state.position.x), f32::from(state.position.y)),
            (width, height),
            (f32::from(viewport.width), f32::from(viewport.height)),
        );
        let rows: Vec<AnyElement> = state
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| match e {
                MenuEntry::Separator => div().h(px(1.)).my(px(4.)).bg(c.border).into_any_element(),
                MenuEntry::Header(label) => div()
                    .px(px(10.))
                    .pt(px(6.))
                    .pb(px(2.))
                    .text_size(px(11.))
                    .text_color(c.subtle)
                    .child(label.clone())
                    .into_any_element(),
                MenuEntry::Account { name, detail, skin_url, uuid, active, action } => {
                    let action = action.clone();
                    let head = crate::ui::account_switcher::account_head(skin_url.as_deref(), *uuid, 26., cx);
                    div()
                        .id(("menu-account", i))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(ACCOUNT_HEIGHT))
                        .px(px(8.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(*active, |d| d.bg(c.accent_soft))
                        .hover(move |s| s.bg(c.surface2))
                        .child(div().flex_none().size(px(26.)).rounded(px(4.)).overflow_hidden().child(head))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().font_weight(gpui_kit::FontWeight::MEDIUM).child(name.clone()))
                                .child(div().truncate().text_size(px(11.)).text_color(c.muted).child(detail.clone())),
                        )
                        .when(*active, |d| d.child(icon(IconName::Check, 15., c.accent)))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.menu = None;
                            action(this, w, cx);
                            cx.notify();
                        }))
                        .into_any_element()
                }
                MenuEntry::Item { icon: glyph, label, danger, disabled, action } => {
                    let fg = if *disabled {
                        c.subtle
                    } else if *danger {
                        c.danger
                    } else {
                        c.text
                    };
                    let action = action.clone();
                    let disabled = *disabled;
                    div()
                        .id(("menu-item", i))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(ITEM_HEIGHT))
                        .px(px(10.))
                        .rounded(px(6.))
                        .text_color(fg)
                        .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(c.surface2)))
                        .when_some(*glyph, |d, g| d.child(icon(g, 15., if *danger { c.danger } else { c.muted })))
                        .child(div().flex_1().truncate().child(label.clone()))
                        .when(!disabled, |d| {
                            d.on_click(cx.listener(move |this, _, w, cx| {
                                this.menu = None;
                                action(this, w, cx);
                                cx.notify();
                            }))
                        })
                        .into_any_element()
                }
            })
            .collect();
        Some(
            div()
                .id("menu-scrim")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    gpui_kit::MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }),
                )
                .child(deferred(
                    div()
                        .id("menu")
                        .occlude()
                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(width))
                        .p(px(4.))
                        .flex()
                        .flex_col()
                        .rounded(px(10.))
                        .bg(c.surface)
                        .border_1()
                        .border_color(c.border_strong)
                        .shadow_lg()
                        .children(rows),
                ))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::fit_in_viewport;

    #[test]
    fn menus_stay_inside_the_window() {
        // Room enough: unchanged.
        assert_eq!(fit_in_viewport((100., 100.), (230., 200.), (1280., 800.)), (100., 100.));
        // Opened near the bottom (rail avatar): moved up so its bottom is 8 px above the edge.
        assert_eq!(fit_in_viewport((76., 760.), (260., 300.), (1280., 800.)), (76., 492.));
        // Near the right edge: moved left.
        assert_eq!(fit_in_viewport((1200., 10.), (230., 100.), (1280., 800.)), (1042., 10.));
        // Taller than the window: pinned to the top margin.
        assert_eq!(fit_in_viewport((10., 50.), (230., 900.), (1280., 800.)), (10., 8.));
    }
}
