//! Safe archive extraction (zip and tar.gz): zip-slip protection, entry/size limits and
//! symlinks restricted to the destination tree.

use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};

use crate::{JavaError, Result, io_err};

/// Extraction limits (defense against zip bombs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractLimits {
    pub max_entries: usize,
    pub max_total_bytes: u64,
    pub max_file_bytes: u64,
}

impl Default for ExtractLimits {
    fn default() -> Self {
        // A full JDK is ~350 MB unpacked with ~1–3k files.
        Self { max_entries: 50_000, max_total_bytes: 2 * 1024 * 1024 * 1024, max_file_bytes: 1024 * 1024 * 1024 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExtractStats {
    pub files: usize,
    pub dirs: usize,
    pub symlinks: usize,
    pub bytes: u64,
}

const WINDOWS_RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Validates an untrusted relative path (archive entry or manifest key) and converts it to a
/// `PathBuf`. Rejects absolute paths, drive letters, `..`, `:` (alternate data streams), NUL,
/// Windows reserved device names and components ending in `.`/space.
pub fn safe_relative_path(name: &str) -> Result<PathBuf> {
    let bad = || JavaError::UnsafePath(name.chars().take(200).collect());
    if name.is_empty() || name.contains('\0') || name.contains(':') || name.starts_with(['/', '\\']) {
        return Err(bad());
    }
    let mut out = PathBuf::new();
    for comp in name.split(['/', '\\']) {
        match comp {
            "" | "." => continue,
            ".." => return Err(bad()),
            c => {
                let stem = c.split('.').next().unwrap_or(c).to_ascii_lowercase();
                if WINDOWS_RESERVED.contains(&stem.as_str()) || c.ends_with('.') || c.ends_with(' ') {
                    return Err(bad());
                }
                out.push(c);
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(bad());
    }
    Ok(out)
}

struct Budget {
    limits: ExtractLimits,
    stats: ExtractStats,
    entries: usize,
}

impl Budget {
    fn new(limits: ExtractLimits) -> Self {
        Self { limits, stats: ExtractStats::default(), entries: 0 }
    }

    fn entry(&mut self) -> Result<()> {
        self.entries += 1;
        if self.entries > self.limits.max_entries {
            return Err(JavaError::LimitExceeded(format!("more than {} entries", self.limits.max_entries)));
        }
        Ok(())
    }

    /// Copies at most `max_file_bytes` from `reader` to `dest`, accounting for the total budget.
    fn write_file(&mut self, reader: &mut dyn Read, dest: &Path, executable: bool) -> Result<()> {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        let mut file = File::create(dest).map_err(io_err(dest))?;
        let mut limited = reader.take(self.limits.max_file_bytes + 1);
        let mut buf = vec![0u8; 64 * 1024];
        let mut written = 0u64;
        loop {
            let n = limited.read(&mut buf).map_err(|e| JavaError::Archive(e.to_string()))?;
            if n == 0 {
                break;
            }
            written += n as u64;
            self.stats.bytes += n as u64;
            if written > self.limits.max_file_bytes {
                return Err(JavaError::LimitExceeded(format!("file {} too large", dest.display())));
            }
            if self.stats.bytes > self.limits.max_total_bytes {
                return Err(JavaError::LimitExceeded("total extracted size".into()));
            }
            file.write_all(&buf[..n]).map_err(io_err(dest))?;
        }
        file.flush().map_err(io_err(dest))?;
        drop(file);
        if executable {
            set_executable(dest)?;
        }
        self.stats.files += 1;
        Ok(())
    }
}

#[cfg(unix)]
pub(crate) fn set_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perm = std::fs::metadata(path).map_err(io_err(path))?.permissions();
    perm.set_mode(perm.mode() | 0o755);
    std::fs::set_permissions(path, perm).map_err(io_err(path))
}

#[cfg(not(unix))]
pub(crate) fn set_executable(_path: &Path) -> Result<()> {
    Ok(())
}

/// Lexically resolves `target` relative to the link location and checks it stays inside the tree.
pub(crate) fn symlink_target_ok(link_rel: &Path, target: &str) -> bool {
    if target.is_empty() || target.contains('\0') || target.contains(':') || target.starts_with(['/', '\\']) {
        return false;
    }
    let mut stack: Vec<&str> = link_rel
        .parent()
        .map(|p| p.components().filter_map(|c| if let Component::Normal(s) = c { s.to_str() } else { None }).collect())
        .unwrap_or_default();
    for comp in target.split(['/', '\\']) {
        match comp {
            "" | "." => {}
            ".." => {
                if stack.pop().is_none() {
                    return false;
                }
            }
            c => stack.push(c),
        }
    }
    true
}

/// Creates the collected symlinks after all regular files are written (so no file is ever
/// written through a link). On Windows links are skipped (Java runtimes do not need them there).
pub(crate) fn create_symlinks(dest: &Path, links: &[(PathBuf, String)], stats: &mut ExtractStats) -> Result<()> {
    for (rel, target) in links {
        if !symlink_target_ok(rel, target) {
            return Err(JavaError::UnsafePath(format!("{} -> {target}", rel.display())));
        }
        let path = dest.join(rel);
        if path.symlink_metadata().is_ok() {
            continue;
        }
        #[cfg(unix)]
        {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(io_err(parent))?;
            }
            std::os::unix::fs::symlink(target, &path).map_err(io_err(&path))?;
            stats.symlinks += 1;
        }
        #[cfg(not(unix))]
        {
            let _ = stats;
            tracing::debug!(link = %path.display(), "skipping symlink on this platform");
        }
    }
    Ok(())
}

/// Extracts a zip archive into `dest` (created if needed).
pub fn extract_zip(archive: &Path, dest: &Path, limits: ExtractLimits) -> Result<ExtractStats> {
    let file = File::open(archive).map_err(io_err(archive))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| JavaError::Archive(e.to_string()))?;
    if zip.len() > limits.max_entries {
        return Err(JavaError::LimitExceeded(format!("more than {} entries", limits.max_entries)));
    }
    std::fs::create_dir_all(dest).map_err(io_err(dest))?;
    let mut budget = Budget::new(limits);
    let mut links = Vec::new();
    for i in 0..zip.len() {
        budget.entry()?;
        let mut entry = zip.by_index(i).map_err(|e| JavaError::Archive(e.to_string()))?;
        let name = entry.name().to_owned();
        if entry.enclosed_name().is_none() {
            return Err(JavaError::UnsafePath(name));
        }
        let rel = safe_relative_path(&name)?;
        let out = dest.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(io_err(&out))?;
            budget.stats.dirs += 1;
        } else if entry.is_symlink() {
            let mut target = String::new();
            (&mut entry).take(4096).read_to_string(&mut target).map_err(|e| JavaError::Archive(e.to_string()))?;
            links.push((rel, target));
        } else {
            let executable = entry.unix_mode().is_some_and(|m| m & 0o111 != 0);
            budget.write_file(&mut entry, &out, executable)?;
        }
    }
    create_symlinks(dest, &links, &mut budget.stats)?;
    Ok(budget.stats)
}

/// Extracts a `.tar.gz` archive into `dest` (created if needed). Hard links are materialized as
/// copies of already-extracted files; device nodes and other special entries are ignored.
pub fn extract_tar_gz(archive: &Path, dest: &Path, limits: ExtractLimits) -> Result<ExtractStats> {
    let file = File::open(archive).map_err(io_err(archive))?;
    let gz = flate2::read::GzDecoder::new(BufReader::new(file));
    let mut tar = tar::Archive::new(gz);
    std::fs::create_dir_all(dest).map_err(io_err(dest))?;
    let mut budget = Budget::new(limits);
    let mut links = Vec::new();
    let mut hard_links = Vec::new();
    let arch_err = |e: std::io::Error| JavaError::Archive(e.to_string());
    for entry in tar.entries().map_err(arch_err)? {
        budget.entry()?;
        let mut entry = entry.map_err(arch_err)?;
        let name = entry.path().map_err(arch_err)?.to_string_lossy().into_owned();
        let kind = entry.header().entry_type();
        if kind.is_pax_global_extensions() || kind.is_pax_local_extensions() || kind.is_gnu_longname() {
            continue;
        }
        let rel = safe_relative_path(&name)?;
        let out = dest.join(&rel);
        if kind.is_dir() {
            std::fs::create_dir_all(&out).map_err(io_err(&out))?;
            budget.stats.dirs += 1;
        } else if kind.is_symlink() {
            let target =
                entry.link_name().map_err(arch_err)?.map(|t| t.to_string_lossy().into_owned()).unwrap_or_default();
            links.push((rel, target));
        } else if kind.is_hard_link() {
            let target =
                entry.link_name().map_err(arch_err)?.map(|t| t.to_string_lossy().into_owned()).unwrap_or_default();
            hard_links.push((rel, safe_relative_path(&target)?));
        } else if kind.is_file() || kind.is_contiguous() {
            let executable = entry.header().mode().is_ok_and(|m| m & 0o111 != 0);
            budget.write_file(&mut entry, &out, executable)?;
        }
    }
    for (rel, target) in hard_links {
        let src = dest.join(&target);
        let dst = dest.join(&rel);
        if src.symlink_metadata().is_ok_and(|m| m.is_file()) {
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent).map_err(io_err(parent))?;
            }
            let n = std::fs::copy(&src, &dst).map_err(io_err(&dst))?;
            budget.stats.bytes += n;
            budget.stats.files += 1;
            if budget.stats.bytes > limits.max_total_bytes {
                return Err(JavaError::LimitExceeded("total extracted size".into()));
            }
        }
    }
    create_symlinks(dest, &links, &mut budget.stats)?;
    Ok(budget.stats)
}

/// If `dir` contains exactly one entry and it is a directory, moves its contents up one level
/// (archives usually wrap everything in `jdk-21.0.5+11-jre/`).
pub(crate) fn flatten_single_dir(dir: &Path) -> Result<()> {
    let entries: Vec<_> = std::fs::read_dir(dir).map_err(io_err(dir))?.flatten().collect();
    let [only] = entries.as_slice() else { return Ok(()) };
    if !only.file_type().is_ok_and(|t| t.is_dir()) {
        return Ok(());
    }
    let parent = dir.parent().unwrap_or(dir);
    let tmp = parent.join(format!(
        ".flatten-{}-{}",
        std::process::id(),
        dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    ));
    std::fs::rename(only.path(), &tmp).map_err(io_err(&tmp))?;
    std::fs::remove_dir(dir).map_err(io_err(dir))?;
    std::fs::rename(&tmp, dir).map_err(io_err(dir))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_paths() {
        for bad in [
            "../x",
            "a/../../x",
            "/etc/passwd",
            "\\x",
            "C:/x",
            "a/b:stream",
            "a/CON",
            "a/nul.txt",
            "dir./x",
            "",
            "a\0b",
        ] {
            assert!(safe_relative_path(bad).is_err(), "{bad:?} should be rejected");
        }
        assert_eq!(safe_relative_path("bin/java.exe").unwrap(), Path::new("bin").join("java.exe"));
        assert_eq!(safe_relative_path("./a//b/").unwrap(), Path::new("a").join("b"));
    }

    #[test]
    fn checks_symlink_targets() {
        assert!(symlink_target_ok(Path::new("lib/a.so"), "b.so"));
        assert!(symlink_target_ok(Path::new("lib/a.so"), "../bin/java"));
        assert!(!symlink_target_ok(Path::new("lib/a.so"), "../../etc/passwd"));
        assert!(!symlink_target_ok(Path::new("a"), "/etc/passwd"));
    }
}
