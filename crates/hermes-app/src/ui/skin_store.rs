//! Shared in-memory store of decoded skin and cape textures, keyed by URL (GPUI global), used by
//! the accounts screen, the rail avatar and the account menus.
//!
//! Real URLs (`textures.minecraft.net`) are fetched through `hermes_auth::TextureCache`
//! (`hermes-net`, PNG validation, permanent cache in `<cache>/textures`). `mock:skin/<id>` and
//! `mock:cape/<id>` URLs resolve to the procedurally drawn textures of [`crate::ui::skin_art`]
//! (mock mode). When a texture arrives every window is refreshed once, so all views showing it
//! update together.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::{App, Global};
use hermes_auth::{TextureCache, TextureKind};

use crate::services::Services;
use crate::ui::skin_art;
use crate::ui::skin_view::SkinTexture;

/// Prefix of the procedural textures (mock mode).
pub const MOCK_SKIN_PREFIX: &str = "mock:skin/";
pub const MOCK_CAPE_PREFIX: &str = "mock:cape/";

#[derive(Clone)]
enum Entry {
    Loading,
    Ready(Arc<SkinTexture>),
    Failed,
}

#[derive(Default)]
pub struct SkinStore {
    entries: HashMap<(String, bool), Entry>,
    cache: Option<Arc<TextureCache>>,
}

impl Global for SkinStore {}

fn ensure(cx: &mut App) {
    if !cx.has_global::<SkinStore>() {
        let cache = cx
            .try_global::<Services>()
            .filter(|s| !s.mock)
            .map(|s| Arc::new(TextureCache::for_dirs(s.http.clone(), &s.dirs)));
        cx.set_global(SkinStore { entries: HashMap::new(), cache });
    }
}

/// The skin texture of `url` when ready; otherwise starts loading it (once) and returns `None`.
pub fn skin(url: &str, cx: &mut App) -> Option<Arc<SkinTexture>> {
    get(url, TextureKind::Skin, cx)
}

/// The cape texture of `url` when ready; otherwise starts loading it (once) and returns `None`.
pub fn cape(url: &str, cx: &mut App) -> Option<Arc<SkinTexture>> {
    get(url, TextureKind::Cape, cx)
}

/// `true` while `url` is still downloading (callers show a neutral placeholder instead of a
/// default skin, which would flash).
pub fn is_loading(url: &str, kind: TextureKind, cx: &App) -> bool {
    cx.try_global::<SkinStore>()
        .is_some_and(|s| matches!(s.entries.get(&(url.to_owned(), kind == TextureKind::Cape)), Some(Entry::Loading)))
}

fn get(url: &str, kind: TextureKind, cx: &mut App) -> Option<Arc<SkinTexture>> {
    ensure(cx);
    let key = (url.to_owned(), kind == TextureKind::Cape);
    match cx.global::<SkinStore>().entries.get(&key) {
        Some(Entry::Ready(t)) => return Some(t.clone()),
        Some(Entry::Loading | Entry::Failed) => return None,
        None => {}
    }
    if let Some(tex) = procedural(url, kind) {
        let tex = Arc::new(tex);
        cx.global_mut::<SkinStore>().entries.insert(key, Entry::Ready(tex.clone()));
        return Some(tex);
    }
    let Some(cache) = cx.global::<SkinStore>().cache.clone() else {
        cx.global_mut::<SkinStore>().entries.insert(key, Entry::Failed);
        return None;
    };
    cx.global_mut::<SkinStore>().entries.insert(key.clone(), Entry::Loading);
    let url_owned = url.to_owned();
    let task = crate::rt::spawn(cx, async move { cache.fetch(&url_owned, kind).await });
    cx.spawn(async move |cx| {
        let result = task.await;
        let entry = match result {
            Ok(Ok(bytes)) => {
                let decoded = match kind {
                    TextureKind::Skin => SkinTexture::decode(&bytes),
                    TextureKind::Cape => SkinTexture::decode_cape(&bytes),
                };
                decoded.map(|t| Entry::Ready(Arc::new(t))).unwrap_or(Entry::Failed)
            }
            Ok(Err(e)) => {
                tracing::debug!("texture download failed: {e}");
                Entry::Failed
            }
            Err(_) => Entry::Failed,
        };
        cx.update(|cx| {
            cx.global_mut::<SkinStore>().entries.insert(key, entry);
            cx.refresh_windows();
        });
    })
    .detach();
    None
}

fn procedural(url: &str, kind: TextureKind) -> Option<SkinTexture> {
    match kind {
        TextureKind::Skin => {
            let id = url.strip_prefix(MOCK_SKIN_PREFIX)?;
            let tex = match id {
                "courier" => skin_art::courier_skin(),
                "alex" => skin_art::alex_like(),
                _ => skin_art::steve_like([0x8A, 0x92, 0x9C, 255]),
            };
            SkinTexture::from_skin_texture(&tex)
        }
        TextureKind::Cape => {
            let id = url.strip_prefix(MOCK_CAPE_PREFIX)?;
            SkinTexture::from_cape_texture(skin_art::mock_cape(id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_urls_resolve_procedurally() {
        assert!(procedural("mock:skin/courier", TextureKind::Skin).is_some());
        assert!(procedural("mock:cape/tide", TextureKind::Cape).is_some());
        assert!(procedural("mock:cape/tide", TextureKind::Skin).is_none());
        assert!(procedural("https://textures.minecraft.net/texture/abc", TextureKind::Skin).is_none());
    }
}
