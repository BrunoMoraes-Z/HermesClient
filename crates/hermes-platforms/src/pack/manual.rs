//! "Blocked mods" flow (`docs/03-integrations.md` §5.2.3): files whose author disabled
//! third-party distribution are downloaded by the user in the browser; Hermes then finds them in
//! the Downloads folder (or any folder the user picks) by **hash**, never by name alone, and
//! copies them to their destination.
//!
//! The folders are untrusted: only regular files directly inside them are considered (no
//! recursion, symlinks skipped), the size must match when the platform published it, and the
//! file must match the published SHA-1 or, failing that, the CurseForge fingerprint.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use crate::hashes::FileHashes;
use crate::model::ManualDownload;

use super::{PackError, join_rel, sanitize_rel_path};

/// Most files looked at per folder (a huge Downloads folder must not stall the install).
pub const MAX_SCANNED_FILES: usize = 5_000;
/// Largest candidate hashed (mods are far smaller).
pub const MAX_CANDIDATE_BYTES: u64 = 512 * 1024 * 1024;

/// A pending manual download found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundManual {
    /// Index into the `pending` slice given to [`find_manual_downloads`].
    pub index: usize,
    pub path: PathBuf,
}

fn matches(expected: &ManualDownload, actual: &FileHashes) -> bool {
    match (&expected.hashes.sha1, &actual.sha1) {
        (Some(e), Some(a)) => e.eq_ignore_ascii_case(a),
        _ => matches!((expected.hashes.murmur2, actual.murmur2), (Some(e), Some(a)) if e == a),
    }
}

/// Looks for the `pending` files in `folders` (non-recursive). Each pending file is matched at
/// most once; unreadable folders/files are skipped.
pub fn find_manual_downloads(folders: &[PathBuf], pending: &[ManualDownload]) -> Vec<FoundManual> {
    let mut found: Vec<FoundManual> = Vec::new();
    let usable: Vec<usize> = (0..pending.len())
        .filter(|i| pending[*i].hashes.sha1.is_some() || pending[*i].hashes.murmur2.is_some())
        .collect();
    if usable.is_empty() {
        return found;
    }
    for folder in folders {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        for entry in entries.flatten().take(MAX_SCANNED_FILES) {
            if found.len() == usable.len() {
                return found;
            }
            // `file_type` does not follow symlinks.
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_file() {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let size = meta.len();
            if size > MAX_CANDIDATE_BYTES {
                continue;
            }
            let candidates: Vec<usize> = usable
                .iter()
                .copied()
                .filter(|i| !found.iter().any(|f| f.index == *i))
                .filter(|i| pending[*i].size.is_none_or(|s| s == size))
                .collect();
            if candidates.is_empty() {
                continue;
            }
            let path = entry.path();
            let Ok(file) = File::open(&path) else { continue };
            let Ok(hashes) = FileHashes::compute_reader(BufReader::new(file)) else { continue };
            if let Some(i) = candidates.into_iter().find(|i| matches(&pending[*i], &hashes)) {
                found.push(FoundManual { index: i, path });
            }
        }
    }
    found
}

/// Suffixes browsers and download managers use for files still being written (Chromium
/// `.crdownload`, Firefox `.part`, Safari `.download`, generic `.tmp`/`.partial`, Opera
/// `.opdownload`). Such files are never hashed.
const INCOMPLETE_SUFFIXES: [&str; 6] = [".crdownload", ".part", ".partial", ".tmp", ".download", ".opdownload"];

/// `true` for names of downloads still in progress (see [`INCOMPLETE_SUFFIXES`]) and of hidden or
/// lock files (`.~lock`, `~$x`).
pub fn is_incomplete_download_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with('.') || lower.starts_with("~$") || INCOMPLETE_SUFFIXES.iter().any(|s| lower.ends_with(s))
}

/// Checks one file against the `pending` list: index of the first pending file whose size (when
/// published) and SHA-1 (or, failing that, CurseForge fingerprint) match. Symlinks, files larger
/// than [`MAX_CANDIDATE_BYTES`] and unreadable files never match.
pub fn match_manual_file(path: &Path, pending: &[ManualDownload]) -> Option<usize> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_CANDIDATE_BYTES {
        return None;
    }
    let size = meta.len();
    let candidates: Vec<usize> = (0..pending.len())
        .filter(|i| pending[*i].hashes.sha1.is_some() || pending[*i].hashes.murmur2.is_some())
        .filter(|i| pending[*i].size.is_none_or(|s| s == size))
        .collect();
    if candidates.is_empty() {
        return None;
    }
    let file = File::open(path).ok()?;
    let hashes = FileHashes::compute_reader(BufReader::new(file)).ok()?;
    candidates.into_iter().find(|i| matches(&pending[*i], &hashes))
}

/// Copies a found file to `<root>/<dest_rel>` (the plan's sanitized destination). Returns the
/// destination path.
pub fn place_manual_download(root: &Path, manual: &ManualDownload, found: &Path) -> Result<PathBuf, PackError> {
    let rel = manual
        .dest_rel
        .as_deref()
        .ok_or_else(|| PackError::UnsafePath { path: manual.file_name.clone(), reason: "no destination" })?;
    let rel = sanitize_rel_path(rel)?;
    let dest = join_rel(root, &rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|source| PackError::Io { path: parent.display().to_string(), source })?;
    }
    std::fs::copy(found, &dest).map_err(|source| PackError::Io { path: dest.display().to_string(), source })?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Platform;

    fn manual(name: &str, data: &[u8], dest: &str) -> ManualDownload {
        let h = FileHashes::compute(data);
        ManualDownload {
            platform: Platform::CurseForge,
            page_url: format!("https://www.curseforge.com/minecraft/mc-mods/x/download/{name}"),
            file_name: name.into(),
            project_id: "1".into(),
            file_id: "2".into(),
            size: Some(data.len() as u64),
            hashes: FileHashes { sha1: h.sha1, murmur2: h.murmur2, ..FileHashes::default() },
            dest_rel: Some(dest.into()),
        }
    }

    #[test]
    fn finds_by_hash_not_by_name() {
        let d = tempfile::tempdir().unwrap();
        let a = manual("a.jar", b"alpha contents", "mods/a.jar");
        let b = manual("b.jar", b"bravo contents", "mods/b.jar");
        // Right name, wrong bytes (same size): must not match.
        std::fs::write(d.path().join("a.jar"), b"alpha c0ntents").unwrap();
        // Renamed by the browser, right bytes: must match.
        std::fs::write(d.path().join("b (1).jar"), b"bravo contents").unwrap();
        std::fs::create_dir(d.path().join("sub")).unwrap();
        std::fs::write(d.path().join("sub").join("a.jar"), b"alpha contents").unwrap();
        let found = find_manual_downloads(&[d.path().to_path_buf(), d.path().join("missing")], &[a.clone(), b.clone()]);
        assert_eq!(found, vec![FoundManual { index: 1, path: d.path().join("b (1).jar") }]);

        let game = d.path().join("game");
        let placed = place_manual_download(&game, &b, &found[0].path).unwrap();
        assert_eq!(placed, game.join("mods").join("b.jar"));
        assert_eq!(std::fs::read(placed).unwrap(), b"bravo contents");
    }

    #[test]
    fn falls_back_to_fingerprint_and_rejects_unsafe_destinations() {
        let d = tempfile::tempdir().unwrap();
        let mut m = manual("c.jar", b"charlie", "../evil.jar");
        m.hashes.sha1 = None;
        std::fs::write(d.path().join("c.jar"), b"charlie").unwrap();
        let found = find_manual_downloads(&[d.path().to_path_buf()], std::slice::from_ref(&m));
        assert_eq!(found.len(), 1);
        assert!(place_manual_download(&d.path().join("game"), &m, &found[0].path).is_err());
        assert!(!d.path().join("evil.jar").exists());
        // Without any hash nothing is matched.
        m.hashes.murmur2 = None;
        assert!(find_manual_downloads(&[d.path().to_path_buf()], &[m]).is_empty());
    }

    #[test]
    fn matches_a_single_file_by_hash_and_size() {
        let d = tempfile::tempdir().unwrap();
        let a = manual("a.jar", b"alpha contents", "mods/a.jar");
        let b = manual("b.jar", b"bravo contents", "mods/b.jar");
        let p = d.path().join("whatever.jar");
        std::fs::write(&p, b"bravo contents").unwrap();
        assert_eq!(match_manual_file(&p, &[a.clone(), b.clone()]), Some(1));
        std::fs::write(&p, b"bravo c0ntents").unwrap();
        assert_eq!(match_manual_file(&p, &[a.clone(), b]), None);
        assert_eq!(match_manual_file(&d.path().join("missing.jar"), &[a]), None);
        assert_eq!(match_manual_file(d.path(), &[]), None);
    }

    #[test]
    fn incomplete_download_names() {
        for n in
            ["a.jar.crdownload", "a.jar.part", "A.JAR.TMP", "a.partial", ".hidden.jar", "~$lock.jar", "x.opdownload"]
        {
            assert!(is_incomplete_download_name(n), "{n}");
        }
        for n in ["a.jar", "pack.zip", "mod-1.0+part.jar"] {
            assert!(!is_incomplete_download_name(n), "{n}");
        }
    }
}
