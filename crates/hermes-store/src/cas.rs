//! Content-addressed store (SHA-256) — `docs/01-architecture.md` §5.3.
//!
//! Layout: `<data>/store/sha256/<first 2 hex chars>/<hash>`. Objects are immutable;
//! [`Cas::materialize`] places them into instances via reflink → hardlink → copy.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use hermes_core::{Localize, Message};
use sha2::{Digest, Sha256};

use crate::DataDirs;

#[derive(Debug, thiserror::Error)]
pub enum CasError {
    #[error("invalid SHA-256 hash: {0:?}")]
    InvalidHash(String),
    #[error("object {0} is not in the store")]
    NotFound(String),
    #[error("content copied into the store does not match: expected {expected}, got {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl Localize for CasError {
    fn message(&self) -> Message {
        match self {
            CasError::InvalidHash(_) | CasError::HashMismatch { .. } => Message::new("store-cas-integrity"),
            CasError::NotFound(_) => Message::new("store-cas-missing"),
            CasError::Io { path, .. } => Message::new("store-io-error").arg("path", path.display().to_string()),
        }
    }
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> CasError + '_ {
    move |source| CasError::Io { path: path.to_owned(), source }
}

/// How an object was materialized at its destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterializeMethod {
    /// Copy-on-write (APFS, Btrfs, XFS, ReFS).
    Reflink,
    /// Hardlink on the same volume: the destination shares its bytes with the store.
    Hardlink,
    Copy,
}

/// CAS store (cheap to clone).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cas {
    root: PathBuf,
}

impl Cas {
    /// `root` is the `store/` folder (objects live in `root/sha256/...`).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_dirs(dirs: &DataDirs) -> Self {
        Self::new(dirs.store())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Object path (whether it exists or not). Rejects anything that is not 64 hex chars
    /// (guards against path traversal with external hashes). Accepts uppercase.
    pub fn path_for(&self, sha256: &str) -> Result<PathBuf, CasError> {
        let h = normalize_hash(sha256)?;
        Ok(self.root.join("sha256").join(&h[..2]).join(&h))
    }

    pub fn contains(&self, sha256: &str) -> bool {
        self.path_for(sha256).map(|p| p.is_file()).unwrap_or(false)
    }

    /// Stores bytes and returns their SHA-256 (lowercase hex). Idempotent.
    pub fn put_bytes(&self, bytes: &[u8]) -> Result<String, CasError> {
        let hash = hex::encode(Sha256::digest(bytes));
        let dest = self.path_for(&hash)?;
        if dest.is_file() {
            return Ok(hash);
        }
        let mut tmp = self.temp_file()?;
        tmp.write_all(bytes).map_err(io_err(&dest))?;
        self.commit(tmp, &dest)?;
        Ok(hash)
    }

    /// Copies a file into the store (streaming, hashing on the way) and returns its SHA-256.
    pub fn put_file(&self, src: &Path) -> Result<String, CasError> {
        let (tmp, hash) = self.ingest(src)?;
        let dest = self.path_for(&hash)?;
        if !dest.is_file() {
            self.commit(tmp, &dest)?;
        }
        Ok(hash)
    }

    /// Like [`Cas::put_file`], but fails (storing nothing) if the hash is not the expected one.
    pub fn put_file_verified(&self, src: &Path, expected_sha256: &str) -> Result<String, CasError> {
        let expected = normalize_hash(expected_sha256)?;
        if self.contains(&expected) {
            return Ok(expected);
        }
        let (tmp, actual) = self.ingest(src)?;
        if actual != expected {
            return Err(CasError::HashMismatch { expected, actual });
        }
        let dest = self.path_for(&actual)?;
        self.commit(tmp, &dest)?;
        Ok(actual)
    }

    /// Places the object at `dest` trying reflink, then hardlink, then copy.
    /// Replaces `dest` if it exists. The swap is atomic (temp file + rename).
    pub fn materialize(&self, sha256: &str, dest: &Path) -> Result<MaterializeMethod, CasError> {
        let src = self.path_for(sha256)?;
        if !src.is_file() {
            return Err(CasError::NotFound(normalize_hash(sha256)?));
        }
        let parent = dest.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).map_err(io_err(parent))?;
        let tmp = sibling_tmp(dest);
        let _ = std::fs::remove_file(&tmp);

        let method = if reflink_copy::reflink(&src, &tmp).is_ok() {
            MaterializeMethod::Reflink
        } else {
            let _ = std::fs::remove_file(&tmp);
            if std::fs::hard_link(&src, &tmp).is_ok() {
                MaterializeMethod::Hardlink
            } else {
                let _ = std::fs::remove_file(&tmp);
                std::fs::copy(&src, &tmp).map_err(io_err(&tmp))?;
                MaterializeMethod::Copy
            }
        };
        if let Err(e) = std::fs::rename(&tmp, dest) {
            let _ = std::fs::remove_file(&tmp);
            return Err(CasError::Io { path: dest.to_owned(), source: e });
        }
        Ok(method)
    }

    /// Removes an object (GC). Missing objects are not an error.
    pub fn remove(&self, sha256: &str) -> Result<(), CasError> {
        let p = self.path_for(sha256)?;
        match std::fs::remove_file(&p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(CasError::Io { path: p, source: e }),
        }
    }

    /// Copies `src` to a temp file inside the store, computing its SHA-256.
    fn ingest(&self, src: &Path) -> Result<(tempfile::NamedTempFile, String), CasError> {
        let mut input = std::fs::File::open(src).map_err(io_err(src))?;
        let mut tmp = self.temp_file()?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = input.read(&mut buf).map_err(io_err(src))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            tmp.write_all(&buf[..n]).map_err(io_err(tmp.path()))?;
        }
        Ok((tmp, hex::encode(hasher.finalize())))
    }

    fn temp_file(&self) -> Result<tempfile::NamedTempFile, CasError> {
        let tmp_dir = self.root.join("tmp");
        std::fs::create_dir_all(&tmp_dir).map_err(io_err(&tmp_dir))?;
        tempfile::NamedTempFile::new_in(&tmp_dir).map_err(io_err(&tmp_dir))
    }

    fn commit(&self, tmp: tempfile::NamedTempFile, dest: &Path) -> Result<(), CasError> {
        tmp.as_file().sync_all().map_err(io_err(dest))?;
        let parent = dest.parent().unwrap_or(&self.root);
        std::fs::create_dir_all(parent).map_err(io_err(parent))?;
        match tmp.persist(dest) {
            Ok(_) => Ok(()),
            // Another process/thread stored the same object (identical content by definition).
            Err(_) if dest.is_file() => Ok(()),
            Err(e) => Err(CasError::Io { path: dest.to_owned(), source: e.error }),
        }
    }
}

fn normalize_hash(h: &str) -> Result<String, CasError> {
    if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(h.to_ascii_lowercase())
    } else {
        Err(CasError::InvalidHash(h.chars().take(80).collect()))
    }
}

fn sibling_tmp(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".hermes-tmp");
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELLO_SHA256: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    #[test]
    fn put_and_path() {
        let dir = tempfile::tempdir().unwrap();
        let cas = Cas::new(dir.path().join("store"));
        let h = cas.put_bytes(b"hello").unwrap();
        assert_eq!(h, HELLO_SHA256);
        let p = cas.path_for(&h).unwrap();
        assert!(p.ends_with(Path::new("sha256").join("2c").join(HELLO_SHA256)));
        assert_eq!(std::fs::read(&p).unwrap(), b"hello");
        assert!(cas.contains(&h.to_uppercase()));
        // idempotent
        assert_eq!(cas.put_bytes(b"hello").unwrap(), h);
    }

    #[test]
    fn rejects_bad_hashes() {
        let cas = Cas::new("store");
        for bad in ["", "../../etc/passwd", &"g".repeat(64), &"a".repeat(63)] {
            assert!(matches!(cas.path_for(bad), Err(CasError::InvalidHash(_))), "{bad}");
        }
    }

    #[test]
    fn put_file_and_materialize() {
        let dir = tempfile::tempdir().unwrap();
        let cas = Cas::new(dir.path().join("store"));
        let src = dir.path().join("mod.jar");
        std::fs::write(&src, b"hello").unwrap();
        let h = cas.put_file(&src).unwrap();
        assert_eq!(h, HELLO_SHA256);
        assert!(matches!(cas.put_file_verified(&src, &"0".repeat(64)), Err(CasError::HashMismatch { .. })));
        assert_eq!(cas.put_file_verified(&src, HELLO_SHA256).unwrap(), h);

        let dest = dir.path().join("inst/.minecraft/mods/mod.jar");
        cas.materialize(&h, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
        // replaces an existing destination (without writing through a possible hardlink)
        std::fs::remove_file(&dest).unwrap();
        std::fs::write(&dest, b"old").unwrap();
        cas.materialize(&h, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");

        assert!(matches!(cas.materialize(&"1".repeat(64), &dest), Err(CasError::NotFound(_))));
        cas.remove(&h).unwrap();
        assert!(!cas.contains(&h));
        cas.remove(&h).unwrap();
    }
}
