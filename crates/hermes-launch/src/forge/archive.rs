//! Reading installer/processor jars as **untrusted** zip files.
//!
//! - entry names are validated (no `..`, no absolute paths, no `\`/`:`; zip-slip);
//! - every read is bounded by an explicit limit, enforced on the bytes actually inflated (the
//!   sizes in the zip headers are not trusted);
//! - the number of entries and the total extracted size are bounded.
//!
//! Synchronous: call from `spawn_blocking`.

use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

use sha1::Digest;
use zip::ZipArchive;

use super::error::{ForgeError, Result};

/// Maximum number of entries in an installer.
pub(crate) const MAX_ENTRIES: usize = 50_000;
/// JSON documents inside the installer (`install_profile.json`, `version.json`).
pub(crate) const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// Any single extracted file (bundled libraries, `data/` files).
pub(crate) const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// Everything extracted from one installer.
pub(crate) const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// `META-INF/MANIFEST.MF` of a processor jar.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

/// An opened zip whose content is untrusted.
pub(crate) struct UntrustedZip {
    path: PathBuf,
    archive: ZipArchive<BufReader<File>>,
    extracted: u64,
}

/// Result of extracting one entry.
#[derive(Debug, Clone)]
pub(crate) struct Extracted {
    pub size: u64,
    pub sha1: String,
}

impl UntrustedZip {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|e| ForgeError::io(path, e))?;
        let archive = ZipArchive::new(BufReader::new(file))
            .map_err(|e| ForgeError::invalid(display_name(path), e.to_string()))?;
        if archive.len() > MAX_ENTRIES {
            return Err(ForgeError::invalid(
                display_name(path),
                format!("too many entries ({})", archive.len()),
            ));
        }
        Ok(Self {
            path: path.to_owned(),
            archive,
            extracted: 0,
        })
    }

    /// Names of the file entries (directories excluded), validated. Unsafe names are an error:
    /// a legitimate installer never contains them.
    pub(crate) fn file_names(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for name in self.archive.file_names() {
            if name.ends_with('/') {
                continue;
            }
            check_entry_name(name)?;
            out.push(name.to_owned());
        }
        out.sort();
        Ok(out)
    }

    /// Reads an entry fully (at most `limit` bytes). `None` if it does not exist.
    /// A leading `/` (as used by `install_profile.json`) is accepted.
    pub(crate) fn read(&mut self, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        let name = name.trim_start_matches('/');
        check_entry_name(name)?;
        let mut entry = match self.archive.by_name(name) {
            Ok(e) => e,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(ForgeError::invalid(name, e.to_string())),
        };
        let mut buf = Vec::new();
        (&mut entry)
            .take(limit + 1)
            .read_to_end(&mut buf)
            .map_err(|e| ForgeError::invalid(name, e.to_string()))?;
        if buf.len() as u64 > limit {
            return Err(ForgeError::TooLarge {
                name: name.to_owned(),
                limit,
            });
        }
        Ok(Some(buf))
    }

    /// Extracts `name` to `dest` (via `<dest>.part` + rename), returning size and SHA-1.
    /// `None` if the entry does not exist.
    pub(crate) fn extract(&mut self, name: &str, dest: &Path) -> Result<Option<Extracted>> {
        let name = name.trim_start_matches('/');
        check_entry_name(name)?;
        let remaining = MAX_TOTAL_BYTES.saturating_sub(self.extracted);
        let limit = MAX_FILE_BYTES.min(remaining);
        let mut entry = match self.archive.by_name(name) {
            Ok(e) => e,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(ForgeError::invalid(name, e.to_string())),
        };
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ForgeError::io(parent, e))?;
        }
        let part = part_path(dest);
        let result = (|| {
            let mut out = File::create(&part).map_err(|e| ForgeError::io(&part, e))?;
            let mut hasher = sha1::Sha1::new();
            let mut limited = (&mut entry).take(limit + 1);
            let mut buf = vec![0u8; 64 * 1024];
            let mut total = 0u64;
            loop {
                let n = limited
                    .read(&mut buf)
                    .map_err(|e| ForgeError::invalid(name, e.to_string()))?;
                if n == 0 {
                    break;
                }
                total += n as u64;
                if total > limit {
                    return Err(ForgeError::TooLarge {
                        name: name.to_owned(),
                        limit,
                    });
                }
                hasher.update(&buf[..n]);
                out.write_all(&buf[..n])
                    .map_err(|e| ForgeError::io(&part, e))?;
            }
            out.sync_all().map_err(|e| ForgeError::io(&part, e))?;
            Ok(Extracted {
                size: total,
                sha1: hex::encode(hasher.finalize()),
            })
        })();
        match result {
            Ok(x) => {
                std::fs::rename(&part, dest).map_err(|e| ForgeError::io(dest, e))?;
                self.extracted += x.size;
                Ok(Some(x))
            }
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                Err(e)
            }
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Safe relative path with `/` separators: no `..`/`.`, no root, no `\`, `:` or NUL, no
/// control characters, bounded length.
pub(crate) fn is_safe_relative(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1024
        && !name.starts_with('/')
        && !name.contains(['\\', ':', '\0'])
        && name.chars().all(|c| !c.is_control())
        && name
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != ".." && !c.ends_with(['.', ' ']))
}

pub(crate) fn check_entry_name(name: &str) -> Result<()> {
    if is_safe_relative(name) {
        Ok(())
    } else {
        Err(ForgeError::UnsafePath(name.to_owned()))
    }
}

/// Joins a validated relative `/` path onto `base`.
pub(crate) fn join_relative(base: &Path, rel: &str) -> Result<PathBuf> {
    check_entry_name(rel)?;
    let mut out = base.to_owned();
    for c in rel.split('/') {
        out.push(c);
    }
    Ok(out)
}

/// `Main-Class` from a jar manifest (handles 72-byte continuation lines).
pub(crate) fn jar_main_class(jar: &Path) -> Result<Option<String>> {
    let mut zip = UntrustedZip::open(jar)?;
    let Some(bytes) = zip.read("META-INF/MANIFEST.MF", MAX_MANIFEST_BYTES)? else {
        return Ok(None);
    };
    Ok(manifest_attribute(
        &String::from_utf8_lossy(&bytes),
        "Main-Class",
    ))
}

pub(crate) fn manifest_attribute(manifest: &str, key: &str) -> Option<String> {
    // Unfold continuation lines (a line starting with a single space continues the previous one).
    let mut logical: Vec<String> = Vec::new();
    for line in manifest.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rest) = line.strip_prefix(' ') {
            if let Some(last) = logical.last_mut() {
                last.push_str(rest);
            }
        } else {
            logical.push(line.to_owned());
        }
    }
    logical.into_iter().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case(key)
            .then(|| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    })
}

/// Streaming SHA-1 of a file. `Ok(None)` if it does not exist.
pub(crate) fn file_sha1(path: &Path) -> Result<Option<(String, u64)>> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ForgeError::io(path, e)),
    };
    let mut hasher = sha1::Sha1::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(|e| ForgeError::io(path, e))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hasher.update(&buf[..n]);
    }
    Ok(Some((hex::encode(hasher.finalize()), total)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_safe_relative("maven/net/x/1/x-1.jar"));
        assert!(is_safe_relative("data/client.lzma"));
        assert!(!is_safe_relative("../evil"));
        assert!(!is_safe_relative("maven/../../evil"));
        assert!(!is_safe_relative("/abs"));
        assert!(!is_safe_relative("C:/x"));
        assert!(!is_safe_relative("a\\b"));
        assert!(!is_safe_relative("a//b"));
        assert!(!is_safe_relative("a/b. "));
    }

    #[test]
    fn manifest() {
        let m = "Manifest-Version: 1.0\r\nMain-Class: net.minecraftforge.binarypatcher.Con\r\n sole\r\nX: y\r\n";
        assert_eq!(
            manifest_attribute(m, "Main-Class").as_deref(),
            Some("net.minecraftforge.binarypatcher.Console")
        );
        assert_eq!(manifest_attribute("A: b\n", "Main-Class"), None);
    }
}
