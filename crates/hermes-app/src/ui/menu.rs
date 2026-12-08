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

#[derive(Clone)]
pub struct MenuState {
    pub position: Point<Pixels>,
    pub entries: Vec<MenuEntry>,
}

const MENU_WIDTH: f32 = 230.;

impl HermesApp {
    pub fn open_menu(&mut self, position: Point<Pixels>, entries: Vec<MenuEntry>, cx: &mut Context<Self>) {
        self.menu = Some(MenuState { position, entries });
        cx.notify();
    }

    pub fn render_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.menu.clone()?;
        let c = colors(cx);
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
                        .h(px(32.))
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
                        .left(state.position.x)
                        .top(state.position.y)
                        .w(px(MENU_WIDTH))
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
