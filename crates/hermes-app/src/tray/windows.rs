//! Windows tray icon (`tray-icon` + `muda`, MIT OR Apache-2.0).
//!
//! `tray-icon` creates a hidden message window on the calling thread (the GPUI main thread) and
//! registers the notification-area icon with `Shell_NotifyIconW`. Its messages are dispatched by
//! GPUI's own Win32 message loop (`GetMessageW`/`DispatchMessageW` for every window of the
//! thread), so no extra pump is needed. The icon's and the menu's event handlers run inside that
//! window procedure, where the GPUI app may be borrowed: they only forward events into a channel
//! that a GPUI task drains (see `super::init`).

use std::collections::HashMap;

use futures::channel::mpsc::UnboundedSender;
use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::model::{TrayAction, TrayEntry};

/// Events forwarded from the tray's window procedure.
#[derive(Debug)]
pub enum PlatformEvent {
    /// Left click (or double click) on the icon: show the window.
    Activate,
    /// A menu item was chosen.
    Menu(MenuId),
}

/// Installs the global `tray-icon`/`muda` event handlers (once per process).
pub fn install_event_handlers(tx: UnboundedSender<PlatformEvent>) {
    let icon_tx = tx.clone();
    TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
        let activate = matches!(
            ev,
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
        );
        if activate {
            let _ = icon_tx.unbounded_send(PlatformEvent::Activate);
        }
    }));
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |ev: MenuEvent| {
        let _ = tx.unbounded_send(PlatformEvent::Menu(ev.id));
    })));
}

/// The app icon: the `hermes.ico` resource embedded in `hermes.exe` by `build.rs` (all sizes, the
/// shell picks the small one), else the 48 px PNG logo (builds without a resource compiler, tests).
fn app_icon() -> Option<Icon> {
    if let Ok(icon) = Icon::from_resource(1, None) {
        return Some(icon);
    }
    let png = include_bytes!("../../../../assets/branding/logo-48.png");
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}

/// A live tray icon and the actions of its current menu.
pub struct PlatformTray {
    icon: TrayIcon,
    actions: HashMap<MenuId, TrayAction>,
}

impl PlatformTray {
    pub fn new(tooltip: &str) -> Result<Self, String> {
        let mut builder = TrayIconBuilder::new()
            .with_id("hermes-client")
            .with_tooltip(tooltip)
            // Left click restores the window; the menu is for the right button.
            .with_menu_on_left_click(false)
            .with_menu_on_right_click(true);
        if let Some(icon) = app_icon() {
            builder = builder.with_icon(icon);
        }
        let icon = builder.build().map_err(|e| e.to_string())?;
        Ok(Self { icon, actions: HashMap::new() })
    }

    pub fn set_tooltip(&self, tooltip: &str) {
        if let Err(e) = self.icon.set_tooltip(Some(tooltip)) {
            tracing::debug!("tray tooltip not updated: {e}");
        }
    }

    /// Replaces the context menu.
    pub fn set_menu(&mut self, entries: &[TrayEntry]) {
        let menu = Menu::new();
        let mut actions = HashMap::new();
        for entry in entries {
            if let Some(item) = build(entry, &mut actions)
                && let Err(e) = menu.append(item.as_ref())
            {
                tracing::warn!("tray menu item not added: {e}");
            }
        }
        self.icon.set_menu(Some(Box::new(menu)));
        self.actions = actions;
    }

    pub fn action(&self, id: &MenuId) -> Option<TrayAction> {
        self.actions.get(id).cloned()
    }
}

/// `&` marks a mnemonic in Win32 menus: show names literally.
fn label(text: &str) -> String {
    text.replace('&', "&&")
}

fn build(entry: &TrayEntry, actions: &mut HashMap<MenuId, TrayAction>) -> Option<Box<dyn IsMenuItem>> {
    Some(match entry {
        TrayEntry::Item { label: text, action, enabled } => {
            let item = MenuItem::new(label(text), *enabled, None);
            actions.insert(item.id().clone(), action.clone());
            Box::new(item)
        }
        TrayEntry::Check { label: text, action, checked } => {
            let item = CheckMenuItem::new(label(text), true, *checked, None);
            actions.insert(item.id().clone(), action.clone());
            Box::new(item)
        }
        TrayEntry::Submenu { label: text, entries } => {
            let sub = Submenu::new(label(text), true);
            for e in entries {
                if let Some(item) = build(e, actions)
                    && let Err(err) = sub.append(item.as_ref())
                {
                    tracing::warn!("tray menu item not added: {err}");
                }
            }
            Box::new(sub)
        }
        TrayEntry::Separator => Box::new(PredefinedMenuItem::separator()),
    })
}
