//! Instance icon picker (modal route `Route::IconPicker { instance }`). The modal is
//! [`IconPickerView`](crate::ui::icon_picker_view::IconPickerView); this module keeps one view per
//! opening and applies the chosen key to the instance config.

use std::rc::Rc;

use gpui_kit::{AnyElement, AppContext as _, Context, Entity, IntoElement, Subscription, Window};
use hermes_core::instance::Platform as SourcePlatform;

use crate::app::{HermesApp, Route};
use crate::services::AppModels;
use crate::ui::icon_picker_view::IconPickerView;

pub struct IconPickerSlot {
    view: Option<(String, Entity<IconPickerView>)>,
    _sub: Option<Subscription>,
}

/// Library key of the icon saved when the modpack was installed (`packs/<platform>-<id>`).
pub fn pack_icon_key(platform: SourcePlatform, project_id: &str) -> Option<String> {
    let slug = match platform {
        SourcePlatform::Modrinth => "modrinth",
        SourcePlatform::Curseforge => "curseforge",
        SourcePlatform::Technic => "technic",
        SourcePlatform::Ftb | SourcePlatform::FtbLegacy => "ftb",
        SourcePlatform::Local => return None,
    };
    let id: String = project_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(64)
        .collect();
    Some(format!("packs/{slug}-{id}"))
}

pub fn render(app: &mut HermesApp, instance: &str, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let app_entity = cx.entity();
    let slot = app.screen::<IconPickerSlot>(cx, move |cx| {
        cx.new(|cx| {
            let sub = cx.observe(&app_entity, |slot: &mut IconPickerSlot, app, cx| {
                if !matches!(app.read(cx).history.current, Route::IconPicker { .. }) {
                    slot.view = None;
                }
            });
            IconPickerSlot { view: None, _sub: Some(sub) }
        })
    });
    if let Some((id, v)) = slot.read(cx).view.clone()
        && id == instance
    {
        return v.into_any_element();
    }
    let vm = AppModels::get(cx).instances.read(cx).get(instance).cloned();
    let name = vm.as_ref().map(|i| i.name.clone());
    let config = vm.as_ref().and_then(|i| i.config.clone());
    let current = config.as_ref().and_then(|c| c.instance.icon.clone());
    let pack = config.as_ref().and_then(|c| c.source.as_ref()).and_then(|s| pack_icon_key(s.platform, &s.project_id));
    let weak = cx.entity().downgrade();
    let (w1, w2) = (weak.clone(), weak);
    let id = instance.to_owned();
    let view = cx.new(|cx| {
        IconPickerView::new(
            name,
            current,
            pack,
            Rc::new(move |key, _, cx| {
                let id = id.clone();
                AppModels::get(cx).instances.update(cx, |l, cx| l.edit_config(&id, |c| c.instance.icon = key, cx));
                let _ = w1.update(cx, |app, cx| app.close_modal(cx));
            }),
            Rc::new(move |_, cx| {
                let _ = w2.update(cx, |app, cx| app.close_modal(cx));
            }),
            window,
            cx,
        )
    });
    slot.update(cx, |s, _| s.view = Some((instance.to_owned(), view.clone())));
    view.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_keys_are_valid_library_keys() {
        assert_eq!(pack_icon_key(SourcePlatform::Modrinth, "5FFgwNNP").as_deref(), Some("packs/modrinth-5FFgwNNP"));
        assert_eq!(pack_icon_key(SourcePlatform::Curseforge, "12/3").as_deref(), Some("packs/curseforge-12_3"));
        assert_eq!(pack_icon_key(SourcePlatform::Local, "x"), None);
    }
}
