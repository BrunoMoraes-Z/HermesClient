//! Real icons for the Content list (mods, resource packs, shader packs).
//!
//! Rows ask [`ContentIcons::icon`] while rendering; unknown keys are queued and resolved in one
//! batch shortly after (the list only renders the visible kind tab):
//!
//! 1. the shared disk cache `<cache>/content-icons/` (`hermes_instance::content::ContentIconCache`,
//!    keyed by `<platform>-<projectId>` or `sha1-<hash>`);
//! 2. platform projects in batches — Modrinth `GET /v2/projects?ids=[…]` (`icon_url`), CurseForge
//!    `POST /v1/mods` (`logo.thumbnailUrl`, only with an API key) — then the image itself
//!    (size-capped download, decoded with limits and re-encoded as a 64 px PNG before caching);
//! 3. the file's own icon (`fabric.mod.json` `icon`, `mods.toml`/`mcmod.info` `logoFile`,
//!    `pack.png`), read from the archive with path and size checks.
//!
//! Until an icon arrives (or when there is none) the row keeps its colored glyph.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use futures::StreamExt as _;
use gpui_kit::{Context, Image, ImageFormat};
use hermes_instance::content::{ContentIconCache, ContentKind, extract_icon};
use hermes_net::HttpClient;
use hermes_platforms::Platform;
use hermes_platforms::curseforge::{CurseForgeClient, CurseForgeConfig};
use hermes_platforms::modrinth::ModrinthClient;

use crate::model::{ContentIconSource, ModVm};

/// Parallel icon downloads per batch.
const DOWNLOADS_IN_FLIGHT: usize = 6;
/// Modrinth `ids` per request (keeps the URL short).
const MODRINTH_BATCH: usize = 100;

/// What is needed to resolve one row's icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconRequest {
    /// Memory/disk cache key (project key, else file key).
    pub key: String,
    pub project: Option<(Platform, String)>,
    /// `(cache key, path, kind)` of the file's own icon (fallback).
    pub file: Option<(String, PathBuf, ContentKind)>,
}

impl IconRequest {
    /// `None` when the row has neither a project nor a hashed file on disk (mock rows).
    pub fn for_mod(m: &ModVm) -> Option<Self> {
        let project = match &m.icon {
            ContentIconSource::Modrinth(id) => Some((Platform::Modrinth, id.clone())),
            ContentIconSource::CurseForge(id) => Some((Platform::CurseForge, id.to_string())),
            ContentIconSource::File => None,
        };
        let file = match (&m.path, &m.sha1) {
            (Some(path), Some(sha1)) => ContentIconCache::file_key(sha1).map(|key| (key, path.clone(), m.kind)),
            _ => None,
        };
        let key = match &project {
            Some((platform, id)) => ContentIconCache::project_key(platform.slug(), id),
            None => None,
        }
        .or_else(|| file.as_ref().map(|f| f.0.clone()))?;
        Some(Self { key, project, file })
    }
}

#[derive(Clone)]
enum Slot {
    Loading,
    Ready(Arc<Image>),
    Missing,
}

/// Icon state shared by the Content tab (screen entity of the shell).
pub struct ContentIcons {
    slots: HashMap<String, Slot>,
    pending: Vec<IconRequest>,
    /// A batch is scheduled (its task is detached: dropping a running task would cancel it).
    flush_scheduled: bool,
    /// `None`: icons are disabled (mock mode without `HERMES_MOCK_ICONS=1`).
    backend: Option<Backend>,
}

#[derive(Clone)]
struct Backend {
    cache: ContentIconCache,
    http: HttpClient,
    modrinth: Arc<ModrinthClient>,
}

impl ContentIcons {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let services = super::Services::get(cx);
        let enabled = !services.mock || std::env::var("HERMES_MOCK_ICONS").is_ok_and(|v| v == "1");
        let backend = enabled.then(|| Backend {
            cache: ContentIconCache::for_data(&services.dirs),
            http: services.http.clone(),
            modrinth: services.modrinth.clone(),
        });
        Self { slots: HashMap::new(), pending: Vec::new(), flush_scheduled: false, backend }
    }

    /// The row's icon when it is ready; otherwise queues it (once) and returns `None`.
    pub fn icon(&mut self, m: &ModVm, cx: &mut Context<Self>) -> Option<Arc<Image>> {
        self.backend.as_ref()?;
        let req = IconRequest::for_mod(m)?;
        match self.slots.get(&req.key) {
            Some(Slot::Ready(img)) => return Some(img.clone()),
            Some(Slot::Loading | Slot::Missing) => return None,
            None => {}
        }
        self.slots.insert(req.key.clone(), Slot::Loading);
        self.pending.push(req);
        if !self.flush_scheduled {
            self.flush_scheduled = true;
            cx.spawn(async move |this, cx| {
                // Collect the requests of the whole render pass first.
                cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                let Ok(Some((backend, batch))) = this.update(cx, |s, _| {
                    s.flush_scheduled = false;
                    s.backend.clone().map(|b| (b, std::mem::take(&mut s.pending)))
                }) else {
                    return;
                };
                let keys: Vec<String> = batch.iter().map(|r| r.key.clone()).collect();
                let task = cx.update(|cx| crate::rt::spawn(cx, resolve_batch(backend, batch)));
                let found = task.await.unwrap_or_default();
                let _ = this.update(cx, |s, cx| {
                    for key in keys {
                        let slot = match found.get(&key) {
                            Some(png) => Slot::Ready(Arc::new(Image::from_bytes(ImageFormat::Png, png.clone()))),
                            None => Slot::Missing,
                        };
                        s.slots.insert(key, slot);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        None
    }
}

/// Resolves a batch (see the module docs). Returns `key → cached PNG` for the icons found.
async fn resolve_batch(backend: Backend, batch: Vec<IconRequest>) -> HashMap<String, Vec<u8>> {
    let mut found = HashMap::new();
    // 1. Disk cache.
    let cache = backend.cache.clone();
    let (hits, todo) = tokio::task::spawn_blocking(move || {
        let mut hits = HashMap::new();
        let mut todo = Vec::new();
        for r in batch {
            if let Some(png) = cache.get(&r.key) {
                hits.insert(r.key.clone(), png);
            } else if r.project.is_none() && cache.is_negative(&r.key) {
                // Known to ship no icon.
            } else {
                todo.push(r);
            }
        }
        (hits, todo)
    })
    .await
    .unwrap_or_default();
    found.extend(hits);
    if todo.is_empty() {
        return found;
    }

    // 2. Platform projects (batched), then their images.
    let urls = project_icon_urls(&backend, &todo).await;
    let downloads: Vec<(String, Vec<u8>)> = futures::stream::iter(
        todo.iter()
            .filter_map(|r| {
                let (platform, id) = r.project.as_ref()?;
                Some((r.key.clone(), urls.get(&(*platform, id.clone()))?.clone()))
            })
            .collect::<Vec<_>>(),
    )
    .map(|(key, url)| async move { crate::ui::remote_image::download_limited(&url).await.map(|b| (key, b)) })
    .buffer_unordered(DOWNLOADS_IN_FLIGHT)
    .filter_map(|r| async move { r })
    .collect()
    .await;

    // 3. Validate + cache the downloads; the file's own icon for whatever is still missing.
    let cache = backend.cache.clone();
    let rest = tokio::task::spawn_blocking(move || {
        let mut out = HashMap::new();
        for (key, raw) in downloads {
            match cache.put(&key, &raw) {
                Ok(png) => {
                    out.insert(key, png);
                }
                Err(e) => tracing::debug!("content icon {key} rejected: {e}"),
            }
        }
        for r in todo {
            if out.contains_key(&r.key) {
                continue;
            }
            let Some((file_key, path, kind)) = &r.file else { continue };
            if let Some(png) = cache.get(file_key) {
                out.insert(r.key.clone(), png);
                continue;
            }
            if cache.is_negative(file_key) {
                continue;
            }
            let png = match extract_icon(path, *kind) {
                Ok(Some(raw)) => cache.put(file_key, &raw).ok(),
                Ok(None) => None,
                Err(e) => {
                    tracing::debug!("no icon from {}: {e}", path.display());
                    None
                }
            };
            match png {
                Some(png) => {
                    out.insert(r.key.clone(), png);
                }
                None => {
                    let _ = cache.put_negative(file_key);
                }
            }
        }
        out
    })
    .await
    .unwrap_or_default();
    found.extend(rest);
    found
}

/// `(platform, project id) → icon URL` for the projects in `todo` (one request per platform
/// and batch).
async fn project_icon_urls(backend: &Backend, todo: &[IconRequest]) -> HashMap<(Platform, String), String> {
    let mut seen = HashSet::new();
    let mut modrinth_ids = Vec::new();
    let mut cf_ids = Vec::new();
    for (platform, id) in todo.iter().filter_map(|r| r.project.as_ref()) {
        if !seen.insert((*platform, id.clone())) {
            continue;
        }
        match platform {
            Platform::Modrinth => modrinth_ids.push(id.clone()),
            Platform::CurseForge => {
                if let Ok(n) = id.parse::<u64>() {
                    cf_ids.push(n);
                }
            }
            _ => {}
        }
    }
    let mut urls = HashMap::new();
    for chunk in modrinth_ids.chunks(MODRINTH_BATCH) {
        match backend.modrinth.projects(chunk).await {
            Ok(projects) => {
                for p in projects {
                    if let Some(icon) = hermes_platforms::icons::project_icon(&p) {
                        urls.insert((Platform::Modrinth, icon.project_id), icon.url);
                    }
                }
            }
            Err(e) => tracing::debug!("modrinth project icons: {e}"),
        }
    }
    if !cf_ids.is_empty() {
        let cf = CurseForgeClient::new(backend.http.clone(), CurseForgeConfig::from_env());
        if cf.is_enabled() {
            match cf.projects(&cf_ids).await {
                Ok(projects) => {
                    for p in projects {
                        if let Some(icon) = hermes_platforms::icons::project_icon(&p.details) {
                            urls.insert((Platform::CurseForge, icon.project_id), icon.url);
                        }
                    }
                }
                Err(e) => tracing::debug!("curseforge project icons: {e}"),
            }
        }
    }
    urls
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ContentSource, ContentStatus};

    fn row(icon: ContentIconSource, path: Option<&str>, sha1: Option<&str>) -> ModVm {
        ModVm {
            name: "x".into(),
            author: None,
            version: None,
            source: ContentSource::Local,
            status: ContentStatus::Pending,
            enabled: true,
            glyph: gpui_kit::assets::IconName::Box,
            color: hermes_theme::Rgba::hex(0),
            icon,
            kind: ContentKind::Mod,
            formats: Vec::new(),
            path: path.map(PathBuf::from),
            file_name: "x.jar".into(),
            sha1: sha1.map(str::to_owned),
            sha512: None,
            size: 0,
            update: None,
        }
    }

    #[test]
    fn requests_prefer_the_project_key_and_keep_the_file_fallback() {
        let sha = "ab".repeat(20);
        let r = IconRequest::for_mod(&row(ContentIconSource::Modrinth("AANobbMI".into()), Some("m/x.jar"), Some(&sha)))
            .unwrap();
        assert_eq!(r.key, "modrinth-AANobbMI");
        assert_eq!(r.file.as_ref().map(|f| f.0.clone()), Some(format!("sha1-{sha}")));

        let r = IconRequest::for_mod(&row(ContentIconSource::CurseForge(238222), None, None)).unwrap();
        assert_eq!(r.key, "curseforge-238222");
        assert!(r.file.is_none());

        let r = IconRequest::for_mod(&row(ContentIconSource::File, Some("m/x.jar"), Some(&sha))).unwrap();
        assert_eq!(r.key, format!("sha1-{sha}"));
        assert!(r.project.is_none());

        // Nothing to resolve: no project and no hashed file.
        assert!(IconRequest::for_mod(&row(ContentIconSource::File, Some("m/x.jar"), None)).is_none());
    }
}
