//! Custom title bar: the top bar is the window's drag region and we draw minimize / maximize-restore /
//! close ourselves (theme-aware).
//!
//! Platform behavior (verified in gpui-pre 0.3.16 / gpui-component 0.13 `TitleBar`):
//! - **Windows**: the caption is removed with `TitlebarOptions::appears_transparent`. Regions are tagged
//!   with `window_control_area(..)`; GPUI answers `WM_NCHITTEST` with `HTCAPTION` / `HTMINBUTTON` /
//!   `HTMAXBUTTON` / `HTCLOSE`, so the OS handles dragging, double-click to maximize, Aero snap and the
//!   Windows 11 snap-layouts flyout on the maximize button (clicks are still handled by us, see
//!   `caption_button`). Interactive children of the drag region call
//!   `.occlude()` so the hit test stops at them and they stay clickable.
//! - **macOS**: native traffic lights over the transparent title bar; we only leave room for them.
//! - **Linux**: client-side decorations; we move the window with `start_window_move` and handle the
//!   buttons ourselves.

use gpui_kit::assets::IconName;
use gpui_kit::component::InteractiveElementExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, div, px,
};

use crate::app::HermesApp;
use crate::i18n::t;
use crate::theme::colors;

/// Height of the merged top bar / title bar.
pub const TOPBAR_HEIGHT: f32 = 56.;
/// Width of each caption button (Windows 11 uses 46 px).
pub const CAPTION_BUTTON_WIDTH: f32 = 46.;
/// Whether we draw the caption buttons on this platform.
pub const DRAW_CAPTION_BUTTONS: bool = !cfg!(target_os = "macos");
/// Room left for the macOS traffic lights at the top of the rail.
pub const MACOS_TRAFFIC_LIGHTS_INSET: f32 = if cfg!(target_os = "macos") { 30. } else { 0. };

#[derive(Clone, Copy, PartialEq, Eq)]
enum Caption {
    Minimize,
    MaximizeOrRestore,
    Close,
}

impl HermesApp {
    /// Makes `el` (the top bar) the window's drag region.
    pub fn drag_region(&self, el: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        el.window_control_area(WindowControlArea::Drag)
            .when(cfg!(target_os = "linux"), |d| {
                d.on_double_click(|_, window, _| toggle_maximize(window))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _| this.titlebar_pressed = true))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.titlebar_pressed = false))
                    .on_mouse_move(cx.listener(|this, ev: &gpui_kit::MouseMoveEvent, window, _| {
                        if ev.pressed_button != Some(MouseButton::Left) {
                            this.titlebar_pressed = false;
                        } else if this.titlebar_pressed {
                            this.titlebar_pressed = false;
                            window.start_window_move();
                        }
                    }))
            })
            .when(cfg!(target_os = "macos"), |d| d.on_double_click(|_, window, _| window.titlebar_double_click()))
    }

    /// Minimize / maximize-restore / close, drawn with theme tokens. `None` on macOS.
    pub fn render_caption_buttons(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !DRAW_CAPTION_BUTTONS {
            return None;
        }
        let maximized = window.is_maximized();
        Some(
            div()
                .flex()
                .flex_none()
                .h_full()
                .ml(px(8.))
                .child(self.caption_button(Caption::Minimize, maximized, cx))
                .child(self.caption_button(Caption::MaximizeOrRestore, maximized, cx))
                .child(self.caption_button(Caption::Close, maximized, cx))
                .into_any_element(),
        )
    }

    fn caption_button(&self, kind: Caption, maximized: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let (id, glyph, area, tip) = match kind {
            Caption::Minimize => {
                ("caption-minimize", IconName::WindowMinimize, WindowControlArea::Min, "window-minimize")
            }
            Caption::MaximizeOrRestore if maximized => {
                ("caption-maximize", IconName::WindowRestore, WindowControlArea::Max, "window-restore")
            }
            Caption::MaximizeOrRestore => {
                ("caption-maximize", IconName::WindowMaximize, WindowControlArea::Max, "window-maximize")
            }
            Caption::Close => ("caption-close", IconName::WindowClose, WindowControlArea::Close, "window-close"),
        };
        let (hover_bg, hover_fg) =
            if kind == Caption::Close { (c.danger, gpui_kit::white()) } else { (c.surface2, c.text) };
        let tip = t(cx, tip);
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(CAPTION_BUTTON_WIDTH))
            .h_full()
            .text_color(c.muted)
            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
            .window_control_area(area)
            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
            // On Windows the hit test also tags these as HTMINBUTTON/HTMAXBUTTON/HTCLOSE (hover shows the
            // Windows 11 snap-layouts flyout). The press, however, is dispatched to GPUI first and only
            // falls back to the native path when unhandled, so we handle the click on every platform.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                match kind {
                    Caption::Minimize => window.minimize_window(),
                    Caption::MaximizeOrRestore => toggle_maximize(window),
                    // Same rules as Alt+F4: may hide to the tray instead (`crate::lifecycle`).
                    Caption::Close => {
                        if crate::lifecycle::on_close_requested(window, cx) {
                            window.remove_window();
                        }
                    }
                }
            })
            // No explicit color: the icon inherits the (hovered) text color.
            .child(gpui_kit::component::Icon::new(glyph).w(px(14.)).h(px(14.)))
            .into_any_element()
    }
}

/// Maximizes, or restores when already maximized.
pub fn toggle_maximize(window: &Window) {
    #[cfg(target_os = "windows")]
    if window.is_maximized() {
        restore_windows(window);
        return;
    }
    window.zoom_window();
}

/// GPUI's Windows backend has no "restore" call (`zoom_window` only maximizes), so we ask Win32.
#[cfg(target_os = "windows")]
fn restore_windows(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_RESTORE, ShowWindowAsync};
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    if let RawWindowHandle::Win32(h) = handle.as_raw() {
        // SAFETY: `hwnd` is the live top-level window owned by this GPUI `Window`; ShowWindowAsync
        // only posts a show-state change to it.
        unsafe {
            ShowWindowAsync(h.hwnd.get() as _, SW_RESTORE);
        }
    }
}
