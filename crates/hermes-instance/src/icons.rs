//! Icon library (`docs/04` §5.4): `<data>/icons/{builtin,packs,custom}`.
//!
//! Keys: `builtin/<name>`, `packs/<platform>-<projectId>`, `custom/<sha256>`; the file is
//! `<key>.png`. Every imported image is decoded with limits checked *before* decoding, center
//! cropped to a square and re-encoded as a metadata-free 256×256 PNG. The original is never kept.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::{ImageFormat, ImageReader, imageops::FilterType};
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::error::{InstanceError, Result, io_err};

pub const MAX_ICON_FILE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ICON_DIMENSION: u32 = 4096;
pub const ICON_SIZE: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IconSource {
    Builtin,
    Packs,
    Custom,
}

impl IconSource {
    pub const ALL: [IconSource; 3] = [Self::Builtin, Self::Packs, Self::Custom];

    pub fn folder(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Packs => "packs",
            Self::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconEntry {
    pub key: String,
    pub source: IconSource,
    pub path: PathBuf,
    /// Original file name for custom icons (metadata sidecar).
    pub original_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CustomMeta {
    original_name: String,
}

#[derive(Debug, Clone)]
pub struct IconLibrary {
    root: PathBuf,
}

impl IconLibrary {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn for_data(dirs: &hermes_store::DataDirs) -> Self {
        Self::new(dirs.icons())
    }

    /// Validates a key and returns its PNG path.
    pub fn path_for(&self, key: &str) -> Result<PathBuf> {
        let (folder, name) = key.split_once('/').ok_or_else(|| InstanceError::InvalidIconKey(key.into()))?;
        let valid_folder = IconSource::ALL.iter().any(|s| s.folder() == folder);
        let valid_name = !name.is_empty()
            && name.len() <= 128
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
            && !name.starts_with('.');
        if !valid_folder || !valid_name {
            return Err(InstanceError::InvalidIconKey(key.into()));
        }
        Ok(self.root.join(folder).join(format!("{name}.png")))
    }

    pub fn exists(&self, key: &str) -> bool {
        self.path_for(key).is_ok_and(|p| p.is_file())
    }

    pub fn list(&self, source: IconSource) -> Result<Vec<IconEntry>> {
        let dir = self.root.join(source.folder());
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for e in std::fs::read_dir(&dir).map_err(io_err(&dir))? {
            let e = e.map_err(io_err(&dir))?;
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(stem) = name.strip_suffix(".png") else { continue };
            let key = format!("{}/{stem}", source.folder());
            if self.path_for(&key).is_err() {
                continue;
            }
            let original_name = (source == IconSource::Custom)
                .then(|| hermes_store::read_json::<CustomMeta>(&dir.join(format!("{stem}.json"))).ok())
                .flatten()
                .map(|m| m.original_name);
            out.push(IconEntry { key, source, path: e.path(), original_name });
        }
        out.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(out)
    }

    /// Imports a user image. Returns the `custom/<sha256>` key (deduplicated by content).
    pub fn import_custom(&self, bytes: &[u8], original_name: &str) -> Result<String> {
        let png = process_icon(bytes)?;
        let sha = hex::encode(sha2::Sha256::digest(&png));
        let key = format!("custom/{sha}");
        let path = self.path_for(&key)?;
        if !path.exists() {
            hermes_store::write_atomic(&path, &png)?;
        }
        let meta = CustomMeta { original_name: original_name.chars().take(255).collect() };
        hermes_store::write_json(&path.with_extension("json"), &meta)?;
        Ok(key)
    }

    /// Saves/updates a modpack icon as `packs/<platform>-<projectId>`.
    pub fn save_pack_icon(&self, platform: &str, project_id: &str, bytes: &[u8]) -> Result<String> {
        let key = format!("packs/{platform}-{project_id}");
        let path = self.path_for(&key)?;
        let png = process_icon(bytes)?;
        hermes_store::write_atomic(&path, &png)?;
        Ok(key)
    }

    /// Removes a custom icon (moves it to the given trash). Callers must check usage first.
    pub fn remove_custom(&self, key: &str, trash: &crate::fsutil::Trash) -> Result<()> {
        if !key.starts_with("custom/") {
            return Err(InstanceError::InvalidIconKey(key.into()));
        }
        let path = self.path_for(key)?;
        trash.put(&path)?;
        let meta = path.with_extension("json");
        if meta.exists() {
            std::fs::remove_file(&meta).map_err(io_err(&meta))?;
        }
        Ok(())
    }
}

/// Validates and normalizes an untrusted image into a 256×256 PNG without metadata.
pub fn process_icon(bytes: &[u8]) -> Result<Vec<u8>> {
    process_icon_sized(bytes, ICON_SIZE)
}

/// [`process_icon`] with another output side (content list icons use 64 px).
pub fn process_icon_sized(bytes: &[u8], size: u32) -> Result<Vec<u8>> {
    if bytes.len() > MAX_ICON_FILE_BYTES {
        return Err(InstanceError::Image(format!("file is {} bytes (max {MAX_ICON_FILE_BYTES})", bytes.len())));
    }
    let format = image::guess_format(bytes).map_err(|_| InstanceError::Image("unknown format".into()))?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif) {
        return Err(InstanceError::Image(format!("format {format:?} not allowed")));
    }
    // Header-only read of the declared dimensions, before any pixel decoding.
    let (w, h) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|e| InstanceError::Image(e.to_string()))?;
    if w == 0 || h == 0 || w > MAX_ICON_DIMENSION || h > MAX_ICON_DIMENSION {
        return Err(InstanceError::Image(format!(
            "dimensions {w}x{h} exceed {MAX_ICON_DIMENSION}x{MAX_ICON_DIMENSION}"
        )));
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_ICON_DIMENSION);
    limits.max_image_height = Some(MAX_ICON_DIMENSION);
    limits.max_alloc = Some(u64::from(MAX_ICON_DIMENSION) * u64::from(MAX_ICON_DIMENSION) * 4 + 1024 * 1024);
    reader.limits(limits);
    // GIF: `decode` yields the first frame only.
    let img = reader.decode().map_err(|e| InstanceError::Image(e.to_string()))?;
    let side = w.min(h);
    let cropped = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let size = size.max(1);
    // Small sources are usually pixel art: scale them up without blurring.
    let filter = if side < size { FilterType::Nearest } else { FilterType::Lanczos3 };
    let resized = cropped.resize_exact(size, size, filter).to_rgba8();
    let mut out = Vec::new();
    resized.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).map_err(|e| InstanceError::Image(e.to_string()))?;
    Ok(out)
}

/// Resolves an icon key to a file, falling back to `fallback` (e.g. `builtin/grass`).
pub fn resolve_or(library: &IconLibrary, key: Option<&str>, fallback: &str) -> Option<PathBuf> {
    key.filter(|k| library.exists(k))
        .or(Some(fallback))
        .and_then(|k| library.path_for(k).ok())
        .filter(|p| Path::new(p).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 200, 30, 255]));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn import_crops_and_dedups() {
        let d = tempfile::tempdir().unwrap();
        let lib = IconLibrary::new(d.path());
        let key = lib.import_custom(&png(300, 120), "photo.png").unwrap();
        assert!(key.starts_with("custom/") && key.len() == "custom/".len() + 64);
        let out = image::load_from_memory(&std::fs::read(lib.path_for(&key).unwrap()).unwrap()).unwrap();
        assert_eq!((out.width(), out.height()), (256, 256));
        assert_eq!(lib.import_custom(&png(300, 120), "again.png").unwrap(), key);
        let list = lib.list(IconSource::Custom).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].original_name.as_deref(), Some("again.png"));
        let pk = lib.save_pack_icon("modrinth", "5FFgwNNP", &png(64, 64)).unwrap();
        assert_eq!(pk, "packs/modrinth-5FFgwNNP");
        assert!(lib.exists(&pk));
    }

    #[test]
    fn rejects_large_and_bad_images() {
        // 4097x1 grayscale: tiny file, but declared width exceeds the limit.
        let mut big = Vec::new();
        image::GrayImage::new(MAX_ICON_DIMENSION + 1, 1)
            .write_to(&mut Cursor::new(&mut big), ImageFormat::Png)
            .unwrap();
        assert!(big.len() < MAX_ICON_FILE_BYTES);
        assert!(matches!(process_icon(&big), Err(InstanceError::Image(_))));
        assert!(matches!(process_icon(&vec![0u8; MAX_ICON_FILE_BYTES + 1]), Err(InstanceError::Image(_))));
        assert!(matches!(process_icon(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), Err(InstanceError::Image(_))));
        // BMP is a known format but not allowed.
        let mut bmp = Vec::new();
        image::RgbImage::new(2, 2).write_to(&mut Cursor::new(&mut bmp), ImageFormat::Bmp).ok();
        if !bmp.is_empty() {
            assert!(process_icon(&bmp).is_err());
        }
    }

    #[test]
    fn key_validation() {
        let lib = IconLibrary::new("/x");
        assert!(lib.path_for("builtin/grass").is_ok());
        assert!(lib.path_for("custom/../../etc").is_err());
        assert!(lib.path_for("other/a").is_err());
        assert!(lib.path_for("packs/").is_err());
    }
}
