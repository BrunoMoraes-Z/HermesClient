//! File system helpers: the launcher trash and tree copies.

use std::path::{Path, PathBuf};

use time::OffsetDateTime;

use crate::error::{Result, io_err};

/// Launcher trash (`<data>/trash/`). Nothing is deleted outright: items are moved here with a
/// date/time prefix to avoid collisions.
#[derive(Debug, Clone)]
pub struct Trash {
    root: PathBuf,
}

impl Trash {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// `<data>/trash/`.
    pub fn for_data(dirs: &hermes_store::DataDirs) -> Self {
        Self::new(dirs.root.join("trash"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Moves `path` (file or folder) into the trash and returns its new location.
    pub fn put(&self, path: &Path) -> Result<PathBuf> {
        std::fs::create_dir_all(&self.root).map_err(io_err(&self.root))?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "item".into());
        let now = OffsetDateTime::now_utc();
        let stamp = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        );
        let mut dest = self.root.join(format!("{stamp}-{name}"));
        let mut n = 1;
        while dest.exists() {
            dest = self.root.join(format!("{stamp}-{n}-{name}"));
            n += 1;
        }
        move_path(path, &dest)?;
        Ok(dest)
    }

    /// Undo of [`Trash::put`]: moves `trashed` back to `original`. Refuses to overwrite.
    pub fn restore(&self, trashed: &Path, original: &Path) -> Result<()> {
        if !trashed.starts_with(&self.root) {
            return Err(crate::InstanceError::InvalidPath(trashed.display().to_string()));
        }
        if original.exists() {
            return Err(crate::InstanceError::InvalidPath(format!("{} already exists", original.display())));
        }
        if let Some(p) = original.parent() {
            std::fs::create_dir_all(p).map_err(io_err(p))?;
        }
        move_path(trashed, original)
    }
}

/// `rename`, falling back to copy + delete when source and destination are on different volumes.
pub(crate) fn move_path(from: &Path, to: &Path) -> Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        // Copying would leave the original in place (it cannot be deleted either).
        Err(e) if crate::error::is_in_use(&e) => Err(io_err(from)(e)),
        Err(_) if from.exists() => {
            copy_tree(from, to, &|_| CopyMode::Copy)?;
            if from.is_dir() {
                std::fs::remove_dir_all(from).map_err(io_err(from))
            } else {
                std::fs::remove_file(from).map_err(io_err(from))
            }
        }
        Err(e) => Err(io_err(from)(e)),
    }
}

/// How to copy each entry (decided by the caller from the relative path).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopyMode {
    Skip,
    Copy,
    /// Hard link when possible (same volume), else copy. Only for files that are immutable in
    /// practice (content jars/zips); never for worlds or configs the game rewrites in place.
    Link,
}

/// Copies `from` → `to` recursively. Symlinks are skipped (we never follow links inside
/// untrusted content). `decide` receives the path relative to `from`.
pub(crate) fn copy_tree(from: &Path, to: &Path, decide: &dyn Fn(&Path) -> CopyMode) -> Result<()> {
    let meta = std::fs::symlink_metadata(from).map_err(io_err(from))?;
    if meta.is_file() {
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p).map_err(io_err(p))?;
        }
        std::fs::copy(from, to).map_err(io_err(from))?;
        return Ok(());
    }
    copy_dir_inner(from, to, Path::new(""), decide)
}

fn copy_dir_inner(base_from: &Path, base_to: &Path, rel: &Path, decide: &dyn Fn(&Path) -> CopyMode) -> Result<()> {
    let src = base_from.join(rel);
    let dst = base_to.join(rel);
    std::fs::create_dir_all(&dst).map_err(io_err(&dst))?;
    for entry in std::fs::read_dir(&src).map_err(io_err(&src))? {
        let entry = entry.map_err(io_err(&src))?;
        let child_rel = rel.join(entry.file_name());
        let mode = decide(&child_rel);
        if mode == CopyMode::Skip {
            continue;
        }
        let ft = entry.file_type().map_err(io_err(entry.path()))?;
        if ft.is_symlink() {
            tracing::warn!(path = %entry.path().display(), "symlink skipped while copying");
            continue;
        }
        if ft.is_dir() {
            copy_dir_inner(base_from, base_to, &child_rel, decide)?;
        } else if ft.is_file() {
            let target = base_to.join(&child_rel);
            if mode == CopyMode::Link && std::fs::hard_link(entry.path(), &target).is_ok() {
                continue;
            }
            std::fs::copy(entry.path(), &target).map_err(io_err(entry.path()))?;
        }
    }
    Ok(())
}

/// Random 4-character base36 suffix for instance ids.
pub(crate) fn random_suffix() -> String {
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut n = uuid::Uuid::new_v4().as_u128();
    let mut s = String::with_capacity(4);
    for _ in 0..4 {
        s.push(char::from(ALPHABET[(n % 36) as usize]));
        n /= 36;
    }
    s
}

/// Safe relative path (no `..`, root or drive). Used for external input.
pub(crate) fn is_safe_relative(p: &str) -> bool {
    use std::path::Component;
    if p.is_empty() || p.contains('\0') || p.contains(':') || p.starts_with('/') || p.starts_with('\\') {
        return false;
    }
    Path::new(&p.replace('\\', "/")).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffix_shape() {
        let s = random_suffix();
        assert_eq!(s.len(), 4);
        assert!(s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()));
    }

    #[test]
    fn safe_relative() {
        assert!(is_safe_relative("mods/a.jar"));
        assert!(!is_safe_relative("../a"));
        assert!(!is_safe_relative("C:/x"));
        assert!(!is_safe_relative("/etc/passwd"));
        assert!(!is_safe_relative("a\\..\\..\\b"));
    }

    #[test]
    fn trash_moves() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("x.txt");
        std::fs::write(&f, b"1").unwrap();
        let t = Trash::new(d.path().join("trash"));
        let dest = t.put(&f).unwrap();
        assert!(!f.exists());
        assert!(dest.exists());
        std::fs::write(&f, b"2").unwrap();
        let dest2 = t.put(&f).unwrap();
        assert_ne!(dest, dest2);
        t.restore(&dest2, &f).unwrap();
        assert!(f.exists() && !dest2.exists());
        assert!(t.restore(&dest, &f).is_err(), "never overwrites");
    }
}
