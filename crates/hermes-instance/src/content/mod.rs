//! Instance content (`docs/04` §6): mods, resource packs and shader packs.

pub mod icons;
mod lockfile;
mod metadata;

use std::io::Read;
use std::path::{Path, PathBuf};

use sha1::Digest;

use crate::error::{InstanceError, Result, io_err};
use crate::fsutil::Trash;

pub use icons::{CONTENT_ICON_SIZE, ContentIconCache, extract_icon};
pub use lockfile::{CONTENT_LOCK_FILE, ContentLock, ContentSource, LockEntry};
pub use metadata::{MetadataLimits, ModFormat, ModMetadata, read_mod_metadata, read_mod_metadata_with};

pub const DISABLED_SUFFIX: &str = ".disabled";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContentKind {
    Mod,
    ResourcePack,
    ShaderPack,
}

impl ContentKind {
    pub const ALL: [ContentKind; 3] = [Self::Mod, Self::ResourcePack, Self::ShaderPack];

    /// Folder inside `gameDir`.
    pub fn folder(self) -> &'static str {
        match self {
            Self::Mod => "mods",
            Self::ResourcePack => "resourcepacks",
            Self::ShaderPack => "shaderpacks",
        }
    }

    fn accepts(self, name: &str, is_dir: bool) -> bool {
        let lower = name.to_ascii_lowercase();
        match self {
            Self::Mod => !is_dir && (lower.ends_with(".jar") || lower.ends_with(".zip") || lower.ends_with(".litemod")),
            Self::ResourcePack | Self::ShaderPack => is_dir || lower.ends_with(".zip"),
        }
    }
}

/// Content item on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentEntry {
    pub kind: ContentKind,
    /// Current path (with `.disabled` when disabled).
    pub path: PathBuf,
    /// Name without the `.disabled` suffix.
    pub file_name: String,
    pub enabled: bool,
    pub is_dir: bool,
    pub size: u64,
}

/// Lists content of one kind. Missing folder = empty.
pub fn list_content(game_dir: &Path, kind: ContentKind) -> Result<Vec<ContentEntry>> {
    let dir = game_dir.join(kind.folder());
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(io_err(&dir))? {
        let entry = entry.map_err(io_err(&dir))?;
        let ft = entry.file_type().map_err(io_err(entry.path()))?;
        if ft.is_symlink() {
            continue;
        }
        let raw = entry.file_name().to_string_lossy().into_owned();
        let (name, enabled) = match strip_disabled(&raw) {
            Some(base) => (base.to_owned(), false),
            None => (raw.clone(), true),
        };
        if !kind.accepts(&name, ft.is_dir()) {
            continue;
        }
        let size = if ft.is_dir() { 0 } else { entry.metadata().map(|m| m.len()).unwrap_or(0) };
        out.push(ContentEntry { kind, path: entry.path(), file_name: name, enabled, is_dir: ft.is_dir(), size });
    }
    out.sort_by_key(|a| a.file_name.to_lowercase());
    Ok(out)
}

fn strip_disabled(name: &str) -> Option<&str> {
    let n = name.len();
    if n > DISABLED_SUFFIX.len() && name[n - DISABLED_SUFFIX.len()..].eq_ignore_ascii_case(DISABLED_SUFFIX) {
        Some(&name[..n - DISABLED_SUFFIX.len()])
    } else {
        None
    }
}

/// Enables/disables by renaming `X` ↔ `X.disabled`. Returns the new path.
/// Errors if both variants exist. Allowed while the game runs: a file the game holds open
/// (loaded mod jar, active resource pack) fails with [`InstanceError::InUse`].
pub fn set_enabled(_instance_dir: &Path, path: &Path, enabled: bool) -> Result<PathBuf> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| InstanceError::InvalidPath(path.display().to_string()))?;
    let parent = path.parent().unwrap_or(Path::new("."));
    let base = strip_disabled(&name).unwrap_or(&name).to_owned();
    let enabled_path = parent.join(&base);
    let disabled_path = parent.join(format!("{base}{DISABLED_SUFFIX}"));
    if enabled_path.exists() && disabled_path.exists() {
        return Err(InstanceError::EnableConflict(enabled_path));
    }
    let (from, to) = if enabled { (disabled_path, enabled_path) } else { (enabled_path, disabled_path) };
    if to.exists() {
        return Ok(to);
    }
    std::fs::rename(&from, &to).map_err(io_err(&from))?;
    Ok(to)
}

/// Removes the item by moving it into the launcher trash. Allowed while the game runs (see
/// [`set_enabled`]).
pub fn remove_content(_instance_dir: &Path, path: &Path, trash: &Trash) -> Result<PathBuf> {
    trash.put(path)
}

/// Hashes used for platform lookups (Modrinth `sha1`/`sha512`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileHashes {
    pub sha1: String,
    pub sha512: String,
    pub size: u64,
}

/// SHA-1 and SHA-512 of a file in a single pass.
pub fn hash_file(path: &Path) -> Result<FileHashes> {
    let mut f = std::fs::File::open(path).map_err(io_err(path))?;
    let mut s1 = sha1::Sha1::new();
    let mut s512 = sha2::Sha512::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(io_err(path))?;
        if n == 0 {
            break;
        }
        s1.update(&buf[..n]);
        s512.update(&buf[..n]);
        size += n as u64;
    }
    Ok(FileHashes { sha1: hex::encode(s1.finalize()), sha512: hex::encode(s512.finalize()), size })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The running game holds its loaded jars open without delete sharing (the JDK's
    /// `ZipFile`); toggling or removing such a file reports `InUse` and leaves it in place,
    /// while files the game does not hold stay editable with the instance running.
    #[cfg(windows)]
    #[test]
    fn file_held_by_the_game_is_reported_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        let mods = d.path().join(".minecraft/mods");
        std::fs::create_dir_all(&mods).unwrap();
        let (held, free) = (mods.join("held.jar"), mods.join("free.jar"));
        std::fs::write(&held, b"a").unwrap();
        std::fs::write(&free, b"b").unwrap();
        let _lock = crate::lock::InstanceLock::acquire(d.path()).unwrap();
        // FILE_SHARE_READ | FILE_SHARE_WRITE, as the JDK opens files.
        let _open = std::fs::OpenOptions::new().read(true).share_mode(0x1 | 0x2).open(&held).unwrap();
        let trash = Trash::new(d.path().join("trash"));

        assert!(matches!(set_enabled(d.path(), &held, false), Err(InstanceError::InUse(_))));
        assert!(matches!(remove_content(d.path(), &held, &trash), Err(InstanceError::InUse(_))));
        assert!(held.is_file());
        assert!(!trash.root().exists() || std::fs::read_dir(trash.root()).unwrap().next().is_none());

        let off = set_enabled(d.path(), &free, false).unwrap();
        assert!(remove_content(d.path(), &off, &trash).is_ok());
    }

    #[test]
    fn list_and_toggle() {
        let d = tempfile::tempdir().unwrap();
        let g = d.path().join(".minecraft");
        let mods = g.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("a.jar"), b"a").unwrap();
        std::fs::write(mods.join("b.jar.disabled"), b"bb").unwrap();
        std::fs::write(mods.join("readme.txt"), b"x").unwrap();
        std::fs::create_dir_all(g.join("resourcepacks/Pasta")).unwrap();
        let list = list_content(&g, ContentKind::Mod).unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].enabled && !list[1].enabled);
        assert_eq!(list[1].file_name, "b.jar");
        assert_eq!(list_content(&g, ContentKind::ResourcePack).unwrap().len(), 1);
        assert!(list_content(&g, ContentKind::ShaderPack).unwrap().is_empty());

        let p = set_enabled(d.path(), &list[0].path, false).unwrap();
        assert!(p.ends_with("a.jar.disabled"));
        let p = set_enabled(d.path(), &p, true).unwrap();
        assert!(p.ends_with("a.jar"));
        std::fs::write(mods.join("a.jar.disabled"), b"dup").unwrap();
        assert!(matches!(set_enabled(d.path(), &p, false), Err(InstanceError::EnableConflict(_))));

        let t = Trash::new(d.path().join("trash"));
        remove_content(d.path(), &mods.join("a.jar.disabled"), &t).unwrap();
        assert!(!mods.join("a.jar.disabled").exists());
    }

    #[test]
    fn hashes_known_values() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x");
        std::fs::write(&p, b"abc").unwrap();
        let h = hash_file(&p).unwrap();
        assert_eq!(h.sha1, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert!(h.sha512.starts_with("ddaf35a193617aba"));
        assert_eq!(h.size, 3);
    }
}
