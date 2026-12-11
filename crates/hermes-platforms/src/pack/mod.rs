//! Modpack formats (`.mrpack` and CurseForge zip) → [`PackPlan`].
//!
//! Every zip is untrusted input. Before reading any content, [`SafeArchive::open`] validates
//! **all** entries and rejects the whole archive on:
//! - absolute paths, drive letters/`:`, `..`, Windows reserved components (zip-slip);
//! - symlinks (Unix mode `S_IFLNK`);
//! - entry count or declared uncompressed size above [`PackLimits`].
//!
//! Extraction ([`SafeArchive::extract_overrides`]) re-applies the limits to the actual bytes
//! (sizes declared in the zip can lie).

pub mod curseforge;
pub mod manual;
pub mod mrpack;

use std::collections::HashMap;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use hermes_core::{LoaderKind, Message};
use hermes_net::DownloadSpec;
use serde::{Deserialize, Serialize};

use crate::hashes::FileHashes;
use crate::model::{ManualDownload, Platform};

pub use curseforge::{CurseForgeManifest, CurseForgePack, parse_curseforge_pack, resolve_curseforge_pack};
pub use manual::{
    FoundManual, find_manual_downloads, is_incomplete_download_name, match_manual_file, place_manual_download,
};
pub use mrpack::{ALLOWED_DOWNLOAD_DOMAINS, MrpackOptions, is_allowed_download_url, parse_mrpack};

#[derive(Debug, thiserror::Error)]
pub enum PackError {
    #[error("invalid zip archive: {0}")]
    Zip(String),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("unsafe path in modpack: {path:?} ({reason})")]
    UnsafePath { path: String, reason: &'static str },
    #[error("modpack contains a symbolic link: {0:?}")]
    Symlink(String),
    #[error("modpack has too many entries (limit {limit})")]
    TooManyEntries { limit: usize },
    #[error("modpack exceeds the maximum uncompressed size ({limit} bytes)")]
    TooLarge { limit: u64 },
    #[error("unknown modpack format (no modrinth.index.json or manifest.json)")]
    UnknownFormat,
    #[error("{file} missing from modpack")]
    MissingFile { file: &'static str },
    #[error("invalid {file}: {message}")]
    InvalidManifest { file: &'static str, message: String },
    #[error("unsupported modpack: {0}")]
    Unsupported(String),
    #[error("download for {path:?} points to a domain that is not allowed: {url}")]
    DisallowedDomain { path: String, url: String },
}

/// Safety limits when reading modpacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackLimits {
    pub max_entries: usize,
    /// Sum of uncompressed sizes.
    pub max_total_uncompressed: u64,
    pub max_entry_uncompressed: u64,
    /// `modrinth.index.json` / `manifest.json`.
    pub max_manifest_bytes: u64,
    /// Items in the manifest's `files`.
    pub max_files: usize,
}

impl Default for PackLimits {
    fn default() -> Self {
        Self {
            max_entries: 50_000,
            max_total_uncompressed: 4 * 1024 * 1024 * 1024,
            max_entry_uncompressed: 1024 * 1024 * 1024,
            max_manifest_bytes: 32 * 1024 * 1024,
            max_files: 10_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PackFormat {
    Modrinth,
    CurseForge,
    /// Built from an FTB version manifest (no archive, no overrides).
    Ftb,
}

/// File to download into the instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedDownload {
    /// URLs in order of preference (all validated).
    pub urls: Vec<String>,
    /// Path relative to the instance root, sanitized (`/` separator).
    pub dest_rel: String,
    pub hashes: FileHashes,
    pub size: Option<u64>,
    /// `true` = optional (`.mrpack` `env.client = optional`, CurseForge `required = false`).
    pub optional: bool,
    /// For optional files, whether they are selected by default (Modrinth: yes; CurseForge: no).
    pub enabled_by_default: bool,
    /// Origin (for `.pw.toml` metadata and icons).
    pub source: Option<PlannedSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedSource {
    pub platform: Platform,
    pub project_id: String,
    pub file_id: String,
}

impl PlannedDownload {
    /// Converts to a `hermes-net` [`DownloadSpec`] (first URL; the rest are mirrors).
    pub fn to_download_spec(&self, instance_root: &Path) -> Option<DownloadSpec> {
        Some(DownloadSpec {
            url: self.urls.first()?.clone(),
            dest: join_rel(instance_root, &self.dest_rel),
            hash: self.hashes.best_download_hash(),
            size: self.size,
        })
    }

    /// One spec per URL, for mirror fallback.
    pub fn download_specs(&self, instance_root: &Path) -> Vec<DownloadSpec> {
        let dest = join_rel(instance_root, &self.dest_rel);
        self.urls
            .iter()
            .map(|u| DownloadSpec {
                url: u.clone(),
                dest: dest.clone(),
                hash: self.hashes.best_download_hash(),
                size: self.size,
            })
            .collect()
    }
}

/// Zip entry to copy into the instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideEntry {
    /// Entry name in the zip.
    pub zip_path: String,
    /// Destination relative to the instance root (sanitized).
    pub dest_rel: String,
}

/// Modpack install plan. Apply `downloads` first, then `overrides` (in list order;
/// `client-overrides` precedence is already resolved).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackPlan {
    pub format: PackFormat,
    pub name: String,
    pub version: Option<String>,
    pub summary: Option<String>,
    pub author: Option<String>,
    pub game_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub downloads: Vec<PlannedDownload>,
    pub overrides: Vec<OverrideEntry>,
    /// Files with blocked distribution ("Blocked mods" flow).
    pub manual: Vec<ManualDownload>,
    /// Warnings to show the user (localizable, `platforms-pack-warn-*`).
    pub warnings: Vec<Message>,
}

impl PackPlan {
    /// Sum of known sizes of the downloads selected by default.
    pub fn download_bytes(&self) -> u64 {
        self.downloads.iter().filter(|d| !d.optional || d.enabled_by_default).filter_map(|d| d.size).sum()
    }
}

/// Joins a sanitized relative path (`/` separator) onto a root.
pub fn join_rel(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for seg in rel.split('/').filter(|s| !s.is_empty()) {
        p.push(seg);
    }
    p
}

const WINDOWS_RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Validates and normalizes a relative path from external input (zip, manifest, API).
///
/// Accepts `\` as a separator (normalized to `/`). Rejects absolute paths, drives, `..`, `.`,
/// `:` (drive/ADS), characters invalid on Windows, reserved names (`CON`, `NUL`…) and components
/// ending in a dot or space (Windows strips them, creating aliases).
pub fn sanitize_rel_path(raw: &str) -> Result<String, PackError> {
    let bad = |reason| PackError::UnsafePath { path: raw.to_owned(), reason };
    if raw.is_empty() {
        return Err(bad("empty"));
    }
    let norm = raw.replace('\\', "/");
    if norm.starts_with('/') {
        return Err(bad("absolute path"));
    }
    if norm.contains(':') {
        return Err(bad("contains ':' (drive or alternate data stream)"));
    }
    let mut out: Vec<&str> = Vec::new();
    for seg in norm.split('/') {
        if seg.is_empty() {
            continue;
        }
        if seg == "." || seg == ".." {
            return Err(bad("contains '.' or '..'"));
        }
        if seg.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*')) {
            return Err(bad("invalid character"));
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(bad("component ends with a dot or space"));
        }
        let stem = seg.split('.').next().unwrap_or(seg).trim_end().to_ascii_lowercase();
        if WINDOWS_RESERVED.contains(&stem.as_str()) {
            return Err(bad("reserved Windows name"));
        }
        out.push(seg);
    }
    if out.is_empty() {
        return Err(bad("empty"));
    }
    Ok(out.join("/"))
}

/// Validates a plain file name (no directories).
pub fn sanitize_file_name(raw: &str) -> Result<String, PackError> {
    let s = sanitize_rel_path(raw)?;
    if s.contains('/') {
        return Err(PackError::UnsafePath { path: raw.to_owned(), reason: "file name contains a directory" });
    }
    Ok(s)
}

#[derive(Debug, Clone)]
struct EntryInfo {
    index: usize,
    is_dir: bool,
    size: u64,
}

/// Validated zip (see module docs).
pub struct SafeArchive<R: Read + Seek> {
    zip: zip::ZipArchive<R>,
    limits: PackLimits,
    /// sanitized name → entry
    entries: HashMap<String, EntryInfo>,
    /// sanitized names in zip order
    order: Vec<String>,
}

impl<R: Read + Seek> std::fmt::Debug for SafeArchive<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SafeArchive").field("entries", &self.order.len()).field("limits", &self.limits).finish()
    }
}

const S_IFMT: u32 = 0o170_000;
const S_IFLNK: u32 = 0o120_000;

impl<R: Read + Seek> SafeArchive<R> {
    pub fn open(reader: R, limits: PackLimits) -> Result<Self, PackError> {
        let mut zip = zip::ZipArchive::new(reader).map_err(|e| PackError::Zip(e.to_string()))?;
        if zip.len() > limits.max_entries {
            return Err(PackError::TooManyEntries { limit: limits.max_entries });
        }
        let mut entries = HashMap::with_capacity(zip.len());
        let mut order = Vec::with_capacity(zip.len());
        let mut total: u64 = 0;
        for index in 0..zip.len() {
            let f = zip.by_index_raw(index).map_err(|e| PackError::Zip(e.to_string()))?;
            let raw_name = f.name().to_owned();
            if f.unix_mode().is_some_and(|m| m & S_IFMT == S_IFLNK) {
                return Err(PackError::Symlink(raw_name));
            }
            let name = sanitize_rel_path(&raw_name)?;
            let size = f.size();
            if size > limits.max_entry_uncompressed {
                return Err(PackError::TooLarge { limit: limits.max_entry_uncompressed });
            }
            total = total.saturating_add(size);
            if total > limits.max_total_uncompressed {
                return Err(PackError::TooLarge { limit: limits.max_total_uncompressed });
            }
            let is_dir = f.is_dir();
            if !entries.contains_key(&name) {
                order.push(name.clone());
            }
            entries.insert(name, EntryInfo { index, is_dir, size });
        }
        Ok(Self { zip, limits, entries, order })
    }

    pub fn limits(&self) -> PackLimits {
        self.limits
    }

    pub fn contains_file(&self, name: &str) -> bool {
        self.entries.get(name).is_some_and(|e| !e.is_dir)
    }

    /// File (not directory) names, sanitized, in zip order.
    pub fn file_names(&self) -> impl Iterator<Item = &str> {
        self.order.iter().filter(|n| self.entries.get(*n).is_some_and(|e| !e.is_dir)).map(String::as_str)
    }

    pub fn detect_format(&self) -> Result<PackFormat, PackError> {
        if self.contains_file(mrpack::INDEX_FILE) {
            Ok(PackFormat::Modrinth)
        } else if self.contains_file(curseforge::MANIFEST_FILE) {
            Ok(PackFormat::CurseForge)
        } else {
            Err(PackError::UnknownFormat)
        }
    }

    /// Reads a whole entry, limited to `max` actual bytes.
    pub fn read_entry(&mut self, name: &str, max: u64) -> Result<Vec<u8>, PackError> {
        let info = self
            .entries
            .get(name)
            .filter(|e| !e.is_dir)
            .cloned()
            .ok_or(PackError::Zip(format!("entry {name} missing")))?;
        if info.size > max {
            return Err(PackError::TooLarge { limit: max });
        }
        let f = self.zip.by_index(info.index).map_err(|e| PackError::Zip(e.to_string()))?;
        let mut buf = Vec::with_capacity(info.size.min(max) as usize);
        f.take(max.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| PackError::Io { path: name.to_owned(), source: e })?;
        if buf.len() as u64 > max {
            return Err(PackError::TooLarge { limit: max });
        }
        Ok(buf)
    }

    /// Maps files under the given prefixes (in increasing precedence) to relative destinations.
    /// A repeated destination keeps only the highest-precedence entry.
    pub(crate) fn overrides_from_prefixes(&self, prefixes: &[&str]) -> Vec<OverrideEntry> {
        let mut by_dest: HashMap<String, usize> = HashMap::new();
        let mut out: Vec<OverrideEntry> = Vec::new();
        for prefix in prefixes {
            let prefix = format!("{}/", prefix.trim_end_matches('/'));
            for name in self.file_names() {
                let Some(rest) = name.strip_prefix(&prefix) else { continue };
                if rest.is_empty() {
                    continue;
                }
                // Case-insensitive key: on Windows both paths would be the same file.
                let key = rest.to_lowercase();
                let entry = OverrideEntry { zip_path: name.to_owned(), dest_rel: rest.to_owned() };
                match by_dest.get(&key) {
                    Some(&i) => out[i] = entry,
                    None => {
                        by_dest.insert(key, out.len());
                        out.push(entry);
                    }
                }
            }
        }
        out
    }

    /// Extracts every file at its own (sanitized) path under `dest_root`, with the same limits as
    /// [`SafeArchive::extract_overrides`] (Technic pack zips and Solder mods). Returns the bytes written.
    pub fn extract_all(&mut self, dest_root: &Path) -> Result<u64, PackError> {
        let all: Vec<OverrideEntry> =
            self.file_names().map(|n| OverrideEntry { zip_path: n.to_owned(), dest_rel: n.to_owned() }).collect();
        self.extract_overrides(&all, dest_root)
    }

    /// Extracts the plan's overrides into `dest_root`, re-applying limits to actual bytes.
    /// Returns the total number of bytes written.
    pub fn extract_overrides(&mut self, overrides: &[OverrideEntry], dest_root: &Path) -> Result<u64, PackError> {
        let mut total: u64 = 0;
        for o in overrides {
            // Re-validate: the plan may have been built/changed elsewhere.
            let dest_rel = sanitize_rel_path(&o.dest_rel)?;
            let info = self
                .entries
                .get(&o.zip_path)
                .filter(|e| !e.is_dir)
                .cloned()
                .ok_or(PackError::Zip(format!("entry {} missing", o.zip_path)))?;
            let dest = join_rel(dest_root, &dest_rel);
            let io = |e| PackError::Io { path: dest.display().to_string(), source: e };
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(io)?;
            }
            let remaining_total = self.limits.max_total_uncompressed.saturating_sub(total);
            let max = self.limits.max_entry_uncompressed.min(remaining_total);
            let f = self.zip.by_index(info.index).map_err(|e| PackError::Zip(e.to_string()))?;
            let mut out = std::fs::File::create(&dest).map_err(io)?;
            let written = std::io::copy(&mut f.take(max.saturating_add(1)), &mut out).map_err(io)?;
            if written > max {
                drop(out);
                let _ = std::fs::remove_file(&dest);
                return Err(PackError::TooLarge { limit: max });
            }
            out.flush().map_err(io)?;
            total += written;
        }
        Ok(total)
    }
}

/// A pack of any supported format. CurseForge plans still need to be resolved through the API
/// ([`resolve_curseforge_pack`]).
pub enum OpenedPack<R: Read + Seek> {
    Modrinth { plan: PackPlan, archive: SafeArchive<R> },
    CurseForge { pack: CurseForgePack, archive: SafeArchive<R> },
}

pub fn open_pack<R: Read + Seek>(
    reader: R,
    limits: PackLimits,
    mr_opts: &MrpackOptions,
) -> Result<OpenedPack<R>, PackError> {
    let mut archive = SafeArchive::open(reader, limits)?;
    match archive.detect_format()? {
        PackFormat::Modrinth => {
            let plan = mrpack::plan_from_archive(&mut archive, mr_opts)?;
            Ok(OpenedPack::Modrinth { plan, archive })
        }
        PackFormat::CurseForge => {
            let pack = curseforge::pack_from_archive(&mut archive)?;
            Ok(OpenedPack::CurseForge { pack, archive })
        } // `detect_format` only reports archive formats.
        PackFormat::Ftb => Err(PackError::UnknownFormat),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_accepts_normal_paths() {
        assert_eq!(sanitize_rel_path("mods/sodium.jar").unwrap(), "mods/sodium.jar");
        assert_eq!(sanitize_rel_path("config\\a\\b.toml").unwrap(), "config/a/b.toml");
        assert_eq!(sanitize_rel_path("config/").unwrap(), "config");
        assert_eq!(sanitize_rel_path("a//b").unwrap(), "a/b");
    }

    #[test]
    fn sanitize_rejects_traversal_and_absolute() {
        for bad in [
            "../evil.jar",
            "mods/../../evil",
            "/etc/passwd",
            "\\Windows\\x",
            "C:/Windows/x",
            "C:evil",
            "mods/a.jar:stream",
            "mods/CON",
            "mods/nul.txt",
            "mods/evil. ",
            "mods/evil.",
            "./x",
            "",
            "a/<b>",
        ] {
            assert!(sanitize_rel_path(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn extract_all_writes_every_file_and_rejects_traversal() {
        use std::io::Write as _;
        let mk = |entries: &[(&str, &[u8])]| {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for (n, b) in entries {
                z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(b).unwrap();
            }
            z.finish().unwrap()
        };
        let d = tempfile::tempdir().unwrap();
        let mut a = SafeArchive::open(
            mk(&[("mods/a.jar", b"a"), ("bin/modpack.jar", b"jar"), ("config/x.cfg", b"c")]),
            PackLimits::default(),
        )
        .unwrap();
        assert_eq!(a.extract_all(d.path()).unwrap(), 5);
        assert!(d.path().join("bin/modpack.jar").is_file() && d.path().join("config/x.cfg").is_file());
        assert!(SafeArchive::open(mk(&[("../evil", b"x")]), PackLimits::default()).is_err());
    }

    #[test]
    fn file_name_rejects_dirs() {
        assert!(sanitize_file_name("a/b.jar").is_err());
        assert_eq!(sanitize_file_name("b.jar").unwrap(), "b.jar");
    }
}
