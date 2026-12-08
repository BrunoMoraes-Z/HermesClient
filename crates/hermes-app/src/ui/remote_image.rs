//! Asynchronous loading of remote images (project icons, skins, capes) with an in-memory cache and an
//! on-disk cache under `<cache>/images/`. Bytes are untrusted: size-limited and format-sniffed; GPUI
//! decodes them lazily when painting.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{App, Context, Global, Image, ImageFormat};
use sha2::Digest as _;

/// Maximum size accepted for a remote image.
pub const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
enum Entry {
    Loading,
    Ready(Arc<Image>, Arc<Vec<u8>>),
    Failed,
}

/// Global cache of remote images, keyed by URL.
#[derive(Default)]
pub struct RemoteImages {
    entries: HashMap<String, Entry>,
    /// `<cache>/images`, when the data directories are known.
    pub disk_dir: Option<PathBuf>,
}

impl Global for RemoteImages {}

/// Detects the image format from its magic bytes.
pub fn sniff_format(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else if bytes.starts_with(b"GIF8") {
        Some(ImageFormat::Gif)
    } else {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
        (head.contains("<svg")).then_some(ImageFormat::Svg)
    }
}

fn disk_path(dir: &std::path::Path, url: &str) -> PathBuf {
    dir.join(hex::encode(sha2::Sha256::digest(url.as_bytes())))
}

fn ensure_global(cx: &mut App) {
    if !cx.has_global::<RemoteImages>() {
        let disk_dir = cx
            .try_global::<crate::settings::AppSettings>()
            .and_then(|s| s.dirs.as_ref().map(|d| d.cache.join("images")));
        cx.set_global(RemoteImages { entries: HashMap::new(), disk_dir });
    }
}

/// Returns the image when it is ready; otherwise starts loading it (once) and notifies the calling
/// view when it arrives. Only `https://` URLs are fetched.
pub fn remote_image<V: 'static>(url: &str, cx: &mut Context<V>) -> Option<Arc<Image>> {
    remote_entry(url, cx).map(|(img, _)| img)
}

/// Like [`remote_image`], also returning the raw bytes (skins are decoded by us).
pub fn remote_bytes<V: 'static>(url: &str, cx: &mut Context<V>) -> Option<Arc<Vec<u8>>> {
    remote_entry(url, cx).map(|(_, b)| b)
}

fn remote_entry<V: 'static>(url: &str, cx: &mut Context<V>) -> Option<(Arc<Image>, Arc<Vec<u8>>)> {
    ensure_global(cx);
    match cx.global::<RemoteImages>().entries.get(url) {
        Some(Entry::Ready(img, bytes)) => return Some((img.clone(), bytes.clone())),
        Some(Entry::Loading | Entry::Failed) => return None,
        None => {}
    }
    if !url.starts_with("https://") {
        cx.global_mut::<RemoteImages>().entries.insert(url.to_owned(), Entry::Failed);
        return None;
    }
    cx.global_mut::<RemoteImages>().entries.insert(url.to_owned(), Entry::Loading);
    let disk = cx.global::<RemoteImages>().disk_dir.clone();
    let url_owned = url.to_owned();
    let fetch = crate::rt::spawn(cx, async move { fetch(&url_owned, disk).await });
    let url_owned = url.to_owned();
    cx.spawn(async move |this, cx| {
        let result = fetch.await.ok().flatten();
        let _ = this.update(cx, |_, cx| {
            let entry = match result {
                Some(bytes) => match sniff_format(&bytes) {
                    Some(format) => {
                        let bytes = Arc::new(bytes);
                        Entry::Ready(Arc::new(Image::from_bytes(format, (*bytes).clone())), bytes)
                    }
                    None => Entry::Failed,
                },
                None => Entry::Failed,
            };
            cx.global_mut::<RemoteImages>().entries.insert(url_owned, entry);
            cx.notify();
        });
    })
    .detach();
    None
}

async fn fetch(url: &str, disk: Option<PathBuf>) -> Option<Vec<u8>> {
    if let Some(dir) = &disk {
        let p = disk_path(dir, url);
        if let Ok(b) = tokio::fs::read(&p).await
            && b.len() <= MAX_IMAGE_BYTES
            && sniff_format(&b).is_some()
        {
            return Some(b);
        }
    }
    let bytes = download_limited(url).await?;
    if let Some(dir) = disk {
        let p = disk_path(&dir, url);
        let b = bytes.clone();
        let _ = tokio::task::spawn_blocking(move || hermes_store::write_atomic(&p, &b)).await;
    }
    Some(bytes)
}

/// Downloads an `https://` image with the [`MAX_IMAGE_BYTES`] cap (declared and actual size) and
/// a recognized format. No caching.
pub(crate) async fn download_limited(url: &str) -> Option<Vec<u8>> {
    if !url.starts_with("https://") {
        return None;
    }
    let mut resp = image_http().get(url).send().await.ok()?.error_for_status().ok()?;
    if resp.content_length().is_some_and(|l| l as usize > MAX_IMAGE_BYTES) {
        return None;
    }
    // Read in chunks so a body without (or lying about) its length cannot exceed the cap.
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_IMAGE_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    sniff_format(&bytes).is_some().then_some(bytes)
}

fn image_http() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(format!("HermesClient/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap_or_default()
    })
}

/// Size of the on-disk image cache in bytes.
pub fn disk_cache_size(dir: &std::path::Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_common_formats() {
        assert_eq!(sniff_format(&[0x89, b'P', b'N', b'G', 0, 0]), Some(ImageFormat::Png));
        assert_eq!(sniff_format(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(ImageFormat::Jpeg));
        assert_eq!(sniff_format(b"RIFF\0\0\0\0WEBPVP8 "), Some(ImageFormat::Webp));
        assert_eq!(sniff_format(b"GIF89a"), Some(ImageFormat::Gif));
        assert_eq!(sniff_format(b"<?xml version='1.0'?><svg></svg>"), Some(ImageFormat::Svg));
        assert_eq!(sniff_format(b"hello"), None);
    }
}
