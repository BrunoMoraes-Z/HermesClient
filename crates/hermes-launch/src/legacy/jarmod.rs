//! Jar mods: zips/jars merged over the vanilla client jar (legacy ModLoader/Forge, Technic
//! `bin/modpack.jar`, old OptiFine...).
//!
//! - Inputs are applied in order over the base jar; for an entry present in several inputs the
//!   **last one wins**.
//! - Signature files are dropped (`META-INF/*.SF|*.RSA|*.DSA|*.EC`, `META-INF/SIG-*`) and
//!   `META-INF/MANIFEST.MF` is replaced by a minimal manifest: a patched jar keeps no stale
//!   per-entry digests (the JVM would reject the classes as tampered).
//! - Inputs are untrusted: entry names are normalized (`\` → `/`) and rejected when absolute or
//!   escaping (zip-slip); entry counts and declared sizes are bounded. Entries are copied
//!   **raw** (still compressed, CRC kept), so nothing is inflated here.
//! - Output: `<out_dir>/<key>.jar`, where `key` is the SHA-1 of the inputs' SHA-1s in order, so
//!   an unchanged set of inputs reuses the cached jar. Older cached jars are removed.
//!
//! Synchronous: call from `spawn_blocking`.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

use sha1::Digest;
use zip::ZipArchive;
use zip::write::SimpleFileOptions;

use super::error::{LegacyError, Result, io_err};

/// Maximum size of one input file.
pub const MAX_INPUT_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum entries per input and in the output.
pub const MAX_ENTRIES: usize = 100_000;
/// Maximum declared uncompressed size of one entry.
pub const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum declared uncompressed size of the whole output.
pub const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Version of the merge algorithm (part of the cache key).
const KEY_VERSION: &str = "hermes-jarmod-v1";
const MANIFEST: &str = "META-INF/MANIFEST.MF";

/// Normalizes a zip entry name; `None` when unsafe (absolute, drive, `..`, `.`, NUL) or empty.
/// Directory entries keep their trailing `/`.
pub fn normalize_entry_name(raw: &str) -> Option<String> {
    let name = raw.replace('\\', "/");
    if name.is_empty() || name.starts_with('/') || name.contains(['\0', ':']) {
        return None;
    }
    let trimmed = name.strip_suffix('/').unwrap_or(&name);
    if trimmed.is_empty() || trimmed.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
        return None;
    }
    Some(name)
}

/// `META-INF` signature files and the manifest (replaced in the output).
pub fn is_signature_or_manifest(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let Some(rest) = upper.strip_prefix("META-INF/") else {
        return false;
    };
    if rest.contains('/') {
        return false;
    }
    rest == "MANIFEST.MF"
        || rest.starts_with("SIG-")
        || [".SF", ".RSA", ".DSA", ".EC"].iter().any(|ext| rest.ends_with(ext))
}

pub(crate) fn sha1_file(path: &Path) -> Result<String> {
    let mut f = File::open(path).map_err(io_err(path))?;
    let mut h = sha1::Sha1::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(io_err(path))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Cache key of a merge: SHA-1 of the algorithm version and each input's SHA-1, in order.
pub fn patched_jar_key(base: &Path, mods: &[PathBuf]) -> Result<String> {
    let mut h = sha1::Sha1::new();
    h.update(KEY_VERSION.as_bytes());
    for p in std::iter::once(base).chain(mods.iter().map(PathBuf::as_path)) {
        h.update(b"\n");
        h.update(sha1_file(p)?.as_bytes());
    }
    Ok(hex::encode(h.finalize()))
}

pub(crate) fn open_archive(path: &Path) -> Result<ZipArchive<BufReader<File>>> {
    let meta = std::fs::metadata(path).map_err(io_err(path))?;
    if meta.len() > MAX_INPUT_BYTES {
        return Err(LegacyError::TooLarge { path: path.to_owned(), what: "file size", limit: MAX_INPUT_BYTES });
    }
    let file = File::open(path).map_err(io_err(path))?;
    let archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| LegacyError::InvalidArchive { path: path.to_owned(), detail: e.to_string() })?;
    if archive.len() > MAX_ENTRIES {
        return Err(LegacyError::TooLarge { path: path.to_owned(), what: "entry count", limit: MAX_ENTRIES as u64 });
    }
    Ok(archive)
}

/// Reads one entry (exact name) fully, bounded by `limit` actually inflated bytes.
pub(crate) fn read_entry_from(
    archive: &mut ZipArchive<BufReader<File>>,
    path: &Path,
    name: &str,
    limit: u64,
) -> Result<Option<Vec<u8>>> {
    let invalid =
        |e: &dyn std::fmt::Display| LegacyError::InvalidArchive { path: path.to_owned(), detail: e.to_string() };
    let mut entry = match archive.by_name(name) {
        Ok(e) => e,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(invalid(&e)),
    };
    let mut buf = Vec::new();
    (&mut entry).take(limit + 1).read_to_end(&mut buf).map_err(|e| invalid(&e))?;
    if buf.len() as u64 > limit {
        return Err(LegacyError::TooLarge { path: path.to_owned(), what: "entry size", limit });
    }
    Ok(Some(buf))
}

/// Does the archive contain an entry (normalized name match)?
pub fn archive_contains(path: &Path, name: &str) -> Result<bool> {
    let archive = open_archive(path)?;
    Ok(archive.file_names().any(|n| normalize_entry_name(n).as_deref() == Some(name)))
}

/// Builds (or reuses) the patched jar: `base` with `mods` applied in order. Returns its path.
pub fn build_patched_jar(base: &Path, mods: &[PathBuf], out_dir: &Path) -> Result<PathBuf> {
    let key = patched_jar_key(base, mods)?;
    let out = out_dir.join(format!("{key}.jar"));
    if out.is_file() {
        tracing::debug!(jar = %out.display(), "patched jar cached");
        return Ok(out);
    }
    std::fs::create_dir_all(out_dir).map_err(io_err(out_dir))?;

    let inputs: Vec<&Path> = std::iter::once(base).chain(mods.iter().map(PathBuf::as_path)).collect();
    let mut archives = Vec::with_capacity(inputs.len());
    // name → (input, entry index); `order` keeps first-appearance order.
    let mut winners: HashMap<String, (usize, usize)> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for (i, path) in inputs.iter().enumerate() {
        let mut archive = open_archive(path)?;
        for idx in 0..archive.len() {
            let entry = archive
                .by_index_raw(idx)
                .map_err(|e| LegacyError::InvalidArchive { path: path.to_path_buf(), detail: e.to_string() })?;
            let raw = entry.name().to_owned();
            if entry.is_dir() || raw.ends_with('/') || raw.ends_with('\\') {
                continue;
            }
            let Some(name) = normalize_entry_name(&raw) else {
                return Err(LegacyError::InvalidArchive {
                    path: path.to_path_buf(),
                    detail: format!("unsafe entry name {raw:?}"),
                });
            };
            if entry.size() > MAX_ENTRY_BYTES {
                return Err(LegacyError::TooLarge {
                    path: path.to_path_buf(),
                    what: "entry size",
                    limit: MAX_ENTRY_BYTES,
                });
            }
            if is_signature_or_manifest(&name) {
                continue;
            }
            if winners.insert(name.clone(), (i, idx)).is_none() {
                order.push(name);
            }
        }
        archives.push(archive);
    }
    if order.len() > MAX_ENTRIES {
        return Err(LegacyError::TooLarge { path: out.clone(), what: "entry count", limit: MAX_ENTRIES as u64 });
    }

    let tmp =
        tempfile::Builder::new().prefix(".jarmod-").suffix(".part").tempfile_in(out_dir).map_err(io_err(out_dir))?;
    {
        let file = tmp.as_file().try_clone().map_err(io_err(tmp.path()))?;
        let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(file));
        let invalid = |p: &Path, e: &dyn std::fmt::Display| LegacyError::InvalidArchive {
            path: p.to_owned(),
            detail: e.to_string(),
        };
        writer.start_file(MANIFEST, SimpleFileOptions::default()).map_err(|e| invalid(&out, &e))?;
        writer
            .write_all(b"Manifest-Version: 1.0\r\nCreated-By: Hermes Client (jar mods)\r\n\r\n")
            .map_err(io_err(tmp.path()))?;
        let mut total = 0u64;
        for name in &order {
            let (i, idx) = winners[name];
            let entry = archives[i].by_index_raw(idx).map_err(|e| invalid(inputs[i], &e))?;
            total = total.saturating_add(entry.size());
            if total > MAX_TOTAL_BYTES {
                return Err(LegacyError::TooLarge { path: out.clone(), what: "total size", limit: MAX_TOTAL_BYTES });
            }
            if entry.name() == name { writer.raw_copy_file(entry) } else { writer.raw_copy_file_rename(entry, name) }
                .map_err(|e| invalid(inputs[i], &e))?;
        }
        writer.finish().map_err(|e| invalid(&out, &e))?.flush().map_err(io_err(tmp.path()))?;
    }
    tmp.persist(&out).map_err(|e| LegacyError::Io { path: out.clone(), source: e.error })?;
    remove_stale(out_dir, &out);
    tracing::info!(jar = %out.display(), inputs = inputs.len(), entries = order.len(), "patched jar built");
    Ok(out)
}

/// Removes older cached `<sha1>.jar` files (best effort).
fn remove_stale(out_dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(out_dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let is_cache = name
            .strip_suffix(".jar")
            .is_some_and(|stem| stem.len() == 40 && stem.bytes().all(|b| b.is_ascii_hexdigit()));
        if is_cache
            && p != keep
            && let Err(err) = std::fs::remove_file(&p)
        {
            tracing::debug!(file = %p.display(), error = %err, "stale patched jar not removed");
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Writes a zip with the given `(name, content)` entries (deflated).
    pub(crate) fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut w = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, data) in entries {
            if name.ends_with('/') {
                w.add_directory(*name, SimpleFileOptions::default()).unwrap();
            } else {
                w.start_file(*name, SimpleFileOptions::default()).unwrap();
                w.write_all(data).unwrap();
            }
        }
        w.finish().unwrap();
    }

    fn contents(path: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        let mut a = ZipArchive::new(File::open(path).unwrap()).unwrap();
        let mut out = std::collections::BTreeMap::new();
        for i in 0..a.len() {
            let mut f = a.by_index(i).unwrap();
            let mut buf = Vec::new();
            f.read_to_end(&mut buf).unwrap();
            out.insert(f.name().to_owned(), buf);
        }
        out
    }

    #[test]
    fn names_and_signatures() {
        assert_eq!(normalize_entry_name("a\\b.class").as_deref(), Some("a/b.class"));
        assert_eq!(normalize_entry_name("dir/").as_deref(), Some("dir/"));
        for bad in ["", "/abs", "../x", "a/../b", "C:/x", "a//b", "./a", "a\0b"] {
            assert!(normalize_entry_name(bad).is_none(), "{bad}");
        }
        for sig in [
            "META-INF/MOJANG_C.SF",
            "META-INF/mojang_c.dsa",
            "META-INF/X.RSA",
            "META-INF/SIG-A",
            "META-INF/MANIFEST.MF",
        ] {
            assert!(is_signature_or_manifest(sig), "{sig}");
        }
        assert!(!is_signature_or_manifest("META-INF/services/x"));
        assert!(!is_signature_or_manifest("META-INF/sub/X.SF"));
        assert!(!is_signature_or_manifest("a.SF"));
    }

    #[test]
    fn merge_later_wins_strips_signatures_and_caches() {
        let d = tempfile::tempdir().unwrap();
        let base = d.path().join("client.jar");
        write_zip(
            &base,
            &[
                ("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\r\nName: a.class\r\nSHA1-Digest: x\r\n"),
                ("META-INF/MOJANG_C.SF", b"sig"),
                ("META-INF/MOJANG_C.DSA", b"sig"),
                ("a.class", b"vanilla-a"),
                ("b.class", b"vanilla-b"),
                ("terrain.png", b"png"),
            ],
        );
        let m1 = d.path().join("modloader.zip");
        write_zip(&m1, &[("a.class", b"ml-a"), ("ModLoader.class", b"ml"), ("dir/", b"")]);
        let m2 = d.path().join("forge.zip");
        write_zip(&m2, &[("a.class", b"forge-a"), ("net\\minecraft\\x.class", b"x")]);
        let out_dir = d.path().join("out");

        let out = build_patched_jar(&base, &[m1.clone(), m2.clone()], &out_dir).unwrap();
        let c = contents(&out);
        assert_eq!(c["a.class"], b"forge-a");
        assert_eq!(c["b.class"], b"vanilla-b");
        assert_eq!(c["ModLoader.class"], b"ml");
        assert_eq!(c["net/minecraft/x.class"], b"x");
        assert!(!c.contains_key("META-INF/MOJANG_C.SF") && !c.contains_key("META-INF/MOJANG_C.DSA"));
        assert!(!String::from_utf8_lossy(&c[MANIFEST]).contains("Digest"));
        assert!(archive_contains(&out, "ModLoader.class").unwrap());

        // Same inputs: cached. Other order: other key, the stale one is removed.
        let again = build_patched_jar(&base, &[m1.clone(), m2.clone()], &out_dir).unwrap();
        assert_eq!(again, out);
        let swapped = build_patched_jar(&base, &[m2, m1], &out_dir).unwrap();
        assert_ne!(swapped, out);
        assert!(!out.exists());
        assert_eq!(contents(&swapped)["a.class"], b"ml-a");
    }

    #[test]
    fn rejects_zip_slip_and_garbage() {
        let d = tempfile::tempdir().unwrap();
        let base = d.path().join("client.jar");
        write_zip(&base, &[("a.class", b"a")]);
        let evil = d.path().join("evil.zip");
        write_zip(&evil, &[("../../evil.class", b"x")]);
        let err = build_patched_jar(&base, &[evil], &d.path().join("out")).unwrap_err();
        assert!(matches!(err, LegacyError::InvalidArchive { .. }), "{err}");
        let garbage = d.path().join("garbage.zip");
        std::fs::write(&garbage, b"not a zip").unwrap();
        let err = build_patched_jar(&base, &[garbage], &d.path().join("out")).unwrap_err();
        assert!(matches!(err, LegacyError::InvalidArchive { .. }), "{err}");
    }
}
