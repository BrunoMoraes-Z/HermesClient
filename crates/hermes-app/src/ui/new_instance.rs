//! New-instance wizard (modal route `Route::NewInstance`). The modal itself is
//! [`NewInstanceView`](crate::ui::new_instance_view::NewInstanceView); this module keeps one view
//! per opening (a fresh form every time the route is entered) and wires its hooks to the shell.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::{AnyElement, AppContext as _, Context, Entity, IntoElement, Subscription, Window};
use hermes_platforms::{Platform, ProjectType};

use crate::app::{HermesApp, Route};
use crate::ui::new_instance_view::{NewInstanceHooks, NewInstanceView};
use crate::ui::pack_import::icon::PackIdentity;

/// Holds the open modal; dropped as soon as the route changes.
pub struct NewInstanceSlot {
    view: Option<Entity<NewInstanceView>>,
    pending_import: Option<(PathBuf, Option<PackIdentity>)>,
    _sub: Option<Subscription>,
}

fn slot(app: &mut HermesApp, cx: &mut Context<HermesApp>) -> Entity<NewInstanceSlot> {
    let app_entity = cx.entity();
    app.screen::<NewInstanceSlot>(cx, move |cx| {
        cx.new(|cx| {
            // Forget the form when the modal route is left (Esc, back, navigation).
            let sub = cx.observe(&app_entity, |slot: &mut NewInstanceSlot, app, cx| {
                if app.read(cx).history.current != Route::NewInstance && slot.view.is_some() {
                    slot.view = None;
                }
            });
            NewInstanceSlot { view: None, pending_import: None, _sub: Some(sub) }
        })
    })
}

/// Opens the modal on "Import file" with `path` (drag and drop of a `.mrpack`/zip on the window).
pub fn open_import(app: &mut HermesApp, path: PathBuf, cx: &mut Context<HermesApp>) {
    open_import_with(app, path, None, cx);
}

/// Like [`open_import`], for a pack whose platform identity (icon, project) is already known
/// (installs from Discover).
pub fn open_import_with(
    app: &mut HermesApp,
    path: PathBuf,
    identity: Option<PackIdentity>,
    cx: &mut Context<HermesApp>,
) {
    let s = slot(app, cx);
    s.update(cx, |s, _| {
        s.view = None;
        s.pending_import = Some((path, identity));
    });
    app.navigate(Route::NewInstance, cx);
}

pub fn render(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let s = slot(app, cx);
    if let Some(v) = s.read(cx).view.clone() {
        return v.into_any_element();
    }
    let weak = cx.entity().downgrade();
    let (w1, w2) = (weak.clone(), weak.clone());
    let hooks = NewInstanceHooks {
        close: Rc::new(move |_, cx| {
            let _ = w1.update(cx, |app, cx| app.close_modal(cx));
        }),
        discover_modpacks: Rc::new(move |platform: Platform, _, cx| {
            let _ = w2.update(cx, |app, cx| {
                app.close_modal(cx);
                crate::ui::discover::open_with(app, Some(platform), Some(ProjectType::Modpack), cx);
            });
        }),
    };
    let pending = s.update(cx, |s, _| s.pending_import.take());
    let view = cx.new(|cx| {
        let mut v = NewInstanceView::new(hooks, window, cx);
        if let Some((p, identity)) = pending {
            v.import_file(p, identity, cx);
        }
        v
    });
    s.update(cx, |s, _| s.view = Some(view.clone()));
    view.into_any_element()
}
