//! Content list icons (`docs/04` §6.1): the icon a jar or pack ships (`fabric.mod.json` `icon`,
//! `mods.toml`/`mcmod.info` `logoFile`, `pack.png`) and the shared on-disk cache
//! `<cache>/content-icons/`.
//!
//! Everything read here is untrusted: archive entry paths are validated (no `..`, absolute paths
//! or drive letters), entry sizes are capped before and while reading, and every image goes
//! through [`process_icon_sized`](crate::icons::process_icon_sized) (format allow-list, dimension
//! check before decoding, re-encoded as a metadata-free PNG) before it is cached or displayed.

use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

use super::ContentKind;
use super::metadata::read_mod_metadata;
use crate::error::{InstanceError, Result, io_err};
use crate::icons::{MAX_ICON_FILE_BYTES, process_icon_sized};

/// Side of the cached icons (the rows draw them at 32 px; 64 keeps them sharp on HiDPI).
pub const CONTENT_ICON_SIZE: u32 = 64;
/// Folder under the data cache dir.
pub const CONTENT_ICONS_DIR: &str = "content-icons";
/// Largest cached file accepted back from disk (a 64×64 RGBA PNG is far smaller).
const MAX_CACHED_BYTES: u64 = 256 * 1024;
/// Central-directory entry limit for archives opened only to read the icon.
const MAX_ARCHIVE_ENTRIES: usize = 200_000;
const PNG_MAGIC: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Normalizes a path declared inside an archive (`./assets/x/icon.png`, `/logo.png`). `None` when
/// it could escape the archive root or is otherwise unusable.
pub fn safe_entry_path(raw: &str) -> Option<String> {
    let raw = raw.trim().replace('\\', "/");
    if raw.is_empty() || raw.len() > 512 || raw.contains(['\0', ':']) {
        return None;
    }
    let mut parts = Vec::new();
    for part in raw.split('/') {
        match part {
            "" | "." => continue,
            ".." => return None,
            p => parts.push(p),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Reads one entry of a zip/jar, capped at [`MAX_ICON_FILE_BYTES`]. `Ok(None)` when the entry
/// does not exist or its path is unsafe.
pub fn read_archive_icon(archive: &Path, entry: &str) -> Result<Option<Vec<u8>>> {
    let Some(name) = safe_entry_path(entry) else { return Ok(None) };
    let file = std::fs::File::open(archive).map_err(io_err(archive))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| InstanceError::Zip { path: archive.to_owned(), message: e.to_string() })?;
    if zip.len() > MAX_ARCHIVE_ENTRIES {
        return Err(InstanceError::LimitExceeded(format!("{} entries in zip", zip.len())));
    }
    read_zip_entry(&mut zip, &name, archive)
}

fn read_zip_entry<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str, archive: &Path) -> Result<Option<Vec<u8>>> {
    let entry = match zip.by_name(name) {
        Ok(e) => e,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(InstanceError::Zip { path: archive.to_owned(), message: e.to_string() }),
    };
    if entry.is_dir() {
        return Ok(None);
    }
    let limit = MAX_ICON_FILE_BYTES as u64;
    if entry.size() > limit {
        return Err(InstanceError::LimitExceeded(format!("{name}: {} bytes", entry.size())));
    }
    let mut buf = Vec::new();
    // `take` guards against a forged size in the header.
    entry
        .take(limit + 1)
        .read_to_end(&mut buf)
        .map_err(|e| InstanceError::Zip { path: archive.to_owned(), message: e.to_string() })?;
    if buf.len() as u64 > limit {
        return Err(InstanceError::LimitExceeded(format!("{name}: uncompressed size exceeds the limit")));
    }
    Ok(Some(buf))
}

/// Reads `rel` inside a folder pack (no symlinks, size-capped).
pub fn read_dir_icon(dir: &Path, rel: &str) -> Result<Option<Vec<u8>>> {
    let Some(rel) = safe_entry_path(rel) else { return Ok(None) };
    let path = dir.join(rel);
    let Ok(meta) = std::fs::symlink_metadata(&path) else { return Ok(None) };
    if !meta.is_file() {
        return Ok(None);
    }
    if meta.len() > MAX_ICON_FILE_BYTES as u64 {
        return Err(InstanceError::LimitExceeded(format!("{}: {} bytes", path.display(), meta.len())));
    }
    let mut buf = Vec::new();
    std::fs::File::open(&path)
        .and_then(|f| f.take(MAX_ICON_FILE_BYTES as u64 + 1).read_to_end(&mut buf))
        .map_err(io_err(&path))?;
    Ok(Some(buf))
}

/// The icon a content file ships, as raw (still untrusted) bytes: the mod metadata's icon for
/// mods, `pack.png` for resource and shader packs (zip or folder).
pub fn extract_icon(path: &Path, kind: ContentKind) -> Result<Option<Vec<u8>>> {
    let is_dir = std::fs::symlink_metadata(path).map_err(io_err(path))?.is_dir();
    match kind {
        ContentKind::Mod if !is_dir => {
            for icon in read_mod_metadata(path)?.into_iter().filter_map(|m| m.icon) {
                if let Some(bytes) = read_archive_icon(path, &icon)? {
                    return Ok(Some(bytes));
                }
            }
            Ok(None)
        }
        ContentKind::Mod => Ok(None),
        ContentKind::ResourcePack | ContentKind::ShaderPack if is_dir => read_dir_icon(path, "pack.png"),
        ContentKind::ResourcePack | ContentKind::ShaderPack => read_archive_icon(path, "pack.png"),
    }
}

/// Shared icon cache (`<cache>/content-icons/<key>.png`). Keys: `<platform>-<projectId>` for
/// platform projects and `sha1-<hash>` for icons extracted from a file. A `<key>.none` marker
/// records files known to ship no usable icon.
#[derive(Debug, Clone)]
pub struct ContentIconCache {
    dir: PathBuf,
}

impl ContentIconCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn for_data(dirs: &hermes_store::DataDirs) -> Self {
        Self::new(dirs.cache.join(CONTENT_ICONS_DIR))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `modrinth-AANobbMI`, `curseforge-238222` (id restricted to `[A-Za-z0-9_-]`, 64 chars).
    pub fn project_key(platform: &str, project_id: &str) -> Option<String> {
        let platform = sanitize(platform, 16);
        let id = sanitize(project_id, 64);
        (!platform.is_empty() && !id.is_empty()).then(|| format!("{platform}-{id}"))
    }

    /// `sha1-<hex>` for a file hash (40 hex digits).
    pub fn file_key(sha1: &str) -> Option<String> {
        (sha1.len() == 40 && sha1.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| format!("sha1-{}", sha1.to_ascii_lowercase()))
    }

    fn path(&self, key: &str, ext: &str) -> Option<PathBuf> {
        let ok = !key.is_empty()
            && key.len() <= 96
            && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        ok.then(|| self.dir.join(format!("{key}.{ext}")))
    }

    /// The cached PNG, if present and plausible (PNG signature, size cap).
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let path = self.path(key, "png")?;
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX_CACHED_BYTES {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        bytes.starts_with(PNG_MAGIC).then_some(bytes)
    }

    /// `true` when the file behind `key` is known to ship no usable icon.
    pub fn is_negative(&self, key: &str) -> bool {
        self.path(key, "none").is_some_and(|p| p.is_file())
    }

    /// Validates and normalizes `raw` (untrusted) and stores it; returns the cached PNG.
    pub fn put(&self, key: &str, raw: &[u8]) -> Result<Vec<u8>> {
        let path = self.path(key, "png").ok_or_else(|| InstanceError::InvalidIconKey(key.to_owned()))?;
        let png = process_icon_sized(raw, CONTENT_ICON_SIZE)?;
        hermes_store::write_atomic(&path, &png)?;
        if let Some(marker) = self.path(key, "none") {
            let _ = std::fs::remove_file(marker);
        }
        Ok(png)
    }

    /// Records that the file behind `key` has no usable icon.
    pub fn put_negative(&self, key: &str) -> Result<()> {
        let path = self.path(key, "none").ok_or_else(|| InstanceError::InvalidIconKey(key.to_owned()))?;
        hermes_store::write_atomic(&path, b"")?;
        Ok(())
    }
}

fn sanitize(s: &str, max: usize) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(max).collect()
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 40, 30, 255]));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn jar(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, bytes) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn entry_paths_cannot_escape() {
        assert_eq!(safe_entry_path("assets/sodium/icon.png").as_deref(), Some("assets/sodium/icon.png"));
        assert_eq!(safe_entry_path("./logo.png").as_deref(), Some("logo.png"));
        assert_eq!(safe_entry_path("/logo.png").as_deref(), Some("logo.png"));
        assert_eq!(safe_entry_path("assets\\x\\icon.png").as_deref(), Some("assets/x/icon.png"));
        assert_eq!(safe_entry_path("../../evil.png"), None);
        assert_eq!(safe_entry_path("assets/../../evil.png"), None);
        assert_eq!(safe_entry_path("C:/Windows/evil.png"), None);
        assert_eq!(safe_entry_path(""), None);
        assert_eq!(safe_entry_path("a\0b"), None);
    }

    #[test]
    fn extracts_fabric_and_forge_icons() {
        let d = tempfile::tempdir().unwrap();
        let icon = png(16, 16);
        let fabric = d.path().join("fabric.jar");
        jar(
            &fabric,
            &[
                ("fabric.mod.json", br#"{"id":"demo","icon":{"16":"assets/demo/s.png","128":"assets/demo/icon.png"}}"#),
                ("assets/demo/icon.png", &icon),
            ],
        );
        assert_eq!(extract_icon(&fabric, ContentKind::Mod).unwrap(), Some(icon.clone()));

        let forge = d.path().join("forge.jar");
        jar(
            &forge,
            &[
                ("META-INF/mods.toml", b"modLoader=\"javafml\"\nlogoFile=\"logo.png\"\n[[mods]]\nmodId=\"x\"\n"),
                ("logo.png", &icon),
            ],
        );
        assert_eq!(extract_icon(&forge, ContentKind::Mod).unwrap(), Some(icon.clone()));

        let legacy = d.path().join("legacy.jar");
        jar(&legacy, &[("mcmod.info", br#"[{"modid":"old","logoFile":"/logo.png",}]"#), ("logo.png", &icon)]);
        assert_eq!(extract_icon(&legacy, ContentKind::Mod).unwrap(), Some(icon));
    }

    #[test]
    fn jar_icon_with_traversal_is_ignored() {
        let d = tempfile::tempdir().unwrap();
        let evil = d.path().join("evil.jar");
        jar(&evil, &[("fabric.mod.json", br#"{"id":"evil","icon":"../../secret.png"}"#)]);
        std::fs::write(d.path().join("secret.png"), png(4, 4)).unwrap();
        assert_eq!(extract_icon(&evil, ContentKind::Mod).unwrap(), None);
        let none = d.path().join("none.jar");
        jar(&none, &[("fabric.mod.json", br#"{"id":"none"}"#)]);
        assert_eq!(extract_icon(&none, ContentKind::Mod).unwrap(), None);
    }

    #[test]
    fn oversized_entry_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let big = d.path().join("big.zip");
        jar(&big, &[("pack.png", &vec![0u8; MAX_ICON_FILE_BYTES + 1])]);
        assert!(matches!(extract_icon(&big, ContentKind::ResourcePack), Err(InstanceError::LimitExceeded(_))));
    }

    #[test]
    fn pack_png_from_zip_and_folder() {
        let d = tempfile::tempdir().unwrap();
        let icon = png(8, 8);
        let zip = d.path().join("pack.zip");
        jar(&zip, &[("pack.mcmeta", b"{}"), ("pack.png", &icon)]);
        assert_eq!(extract_icon(&zip, ContentKind::ResourcePack).unwrap(), Some(icon.clone()));
        let folder = d.path().join("Folder Pack");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("pack.png"), &icon).unwrap();
        assert_eq!(extract_icon(&folder, ContentKind::ShaderPack).unwrap(), Some(icon));
    }

    #[test]
    fn cache_validates_and_resizes() {
        let d = tempfile::tempdir().unwrap();
        let cache = ContentIconCache::new(d.path().join("content-icons"));
        let key = ContentIconCache::project_key("modrinth", "AANobbMI").unwrap();
        assert_eq!(key, "modrinth-AANobbMI");
        assert!(cache.get(&key).is_none());
        // Not an image: rejected, nothing cached.
        assert!(cache.put(&key, b"<html>nope</html>").is_err());
        assert!(cache.get(&key).is_none());
        let stored = cache.put(&key, &png(300, 200)).unwrap();
        let img = image::load_from_memory(&stored).unwrap();
        assert_eq!((img.width(), img.height()), (CONTENT_ICON_SIZE, CONTENT_ICON_SIZE));
        assert_eq!(cache.get(&key), Some(stored));
        // Corrupt cached file is ignored.
        std::fs::write(d.path().join("content-icons").join(format!("{key}.png")), b"garbage").unwrap();
        assert!(cache.get(&key).is_none());
    }

    #[test]
    fn cache_keys_are_sanitized_and_negative_markers_work() {
        assert_eq!(ContentIconCache::project_key("curseforge", "../238222").as_deref(), Some("curseforge-238222"));
        assert_eq!(ContentIconCache::project_key("modrinth", "/.."), None);
        assert!(ContentIconCache::file_key("abc").is_none());
        let sha = "A".repeat(40);
        let key = ContentIconCache::file_key(&sha).unwrap();
        assert_eq!(key, format!("sha1-{}", "a".repeat(40)));
        let d = tempfile::tempdir().unwrap();
        let cache = ContentIconCache::new(d.path());
        assert!(!cache.is_negative(&key));
        cache.put_negative(&key).unwrap();
        assert!(cache.is_negative(&key));
        cache.put(&key, &png(16, 16)).unwrap();
        assert!(!cache.is_negative(&key));
        assert!(cache.get("../x").is_none());
    }
}
