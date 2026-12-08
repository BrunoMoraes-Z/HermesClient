//! "Import into managed runtimes": copies a system Java installation into
//! `<data>/java/imported-<vendor>-<major>-<arch>/` so it runs from inside the
//! Hermes data root (and therefore through the sandbox's data-root virtual
//! drive), with a manifest of SHA-256 hashes of every copied file.
//!
//! Fallback for system JDKs that cannot run sandboxed from where they are
//! installed (see `hermes-launch`: JDK 24+ loads `java.security` through
//! `toRealPath()`, which an AppContainer cannot do on most host paths).
//!
//! The copy is a regular managed runtime: it has a `.hermes-runtime.json`
//! ([`RuntimeProvider::Imported`]) and is listed by [`crate::list_managed`].

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use hermes_core::{ProgressSink, Stage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::model::{Arch, OsKind, java_in_bin};
use crate::probe::{PROBE_TIMEOUT, probe_java};
use crate::runtime::{InstalledRuntime, RuntimeMeta, RuntimeProvider, finalize, unique_suffix, unix_now};
use crate::{JavaError, Result, io_err};

/// Manifest written at the root of an imported runtime.
pub const IMPORT_MANIFEST_FILE: &str = ".hermes-import.json";
/// Refuses sources with more files than this (a JDK has a few hundred).
pub const IMPORT_MAX_FILES: usize = 50_000;
/// Refuses sources larger than this (a JDK is 150–400 MB).
pub const IMPORT_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// One copied file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedFile {
    /// Relative path with `/` separators.
    pub path: String,
    pub size: u64,
    /// Lower-case hex SHA-256 of the copied bytes.
    pub sha256: String,
}

/// Contents of [`IMPORT_MANIFEST_FILE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportManifest {
    /// Java home the runtime was copied from.
    pub source: PathBuf,
    pub version: String,
    pub vendor: String,
    pub major: u32,
    pub arch: Arch,
    pub total_bytes: u64,
    pub files: Vec<ImportedFile>,
    /// Files of the source that were not copied (symbolic links leaving the source tree).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
}

/// User-facing texts of the import flow (Fluent ids `java-import-*`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportNotice {
    /// Button label of the action.
    Action,
    /// Explanation shown before copying (`bytes`: size of the source).
    Offer { major: u32, path: PathBuf, bytes: u64 },
    /// Copy finished.
    Done { major: u32 },
    /// [`verify_import`] found `count` missing or modified files.
    Damaged { count: u64 },
}

impl hermes_core::Localize for ImportNotice {
    fn message(&self) -> hermes_core::Message {
        use hermes_core::Message;
        match self {
            Self::Action => Message::new("java-import-action"),
            Self::Offer { major, path, bytes } => Message::new("java-import-offer")
                .arg("major", *major)
                .arg("path", path.display().to_string())
                .arg("size_mb", bytes.div_ceil(1024 * 1024)),
            Self::Done { major } => Message::new("java-import-done").arg("major", *major),
            Self::Damaged { count } => Message::new("java-import-damaged").arg("count", *count),
        }
    }
}

/// File-system friendly vendor slug (`Eclipse Adoptium` → `eclipse-adoptium`).
pub fn vendor_slug(vendor: &str) -> String {
    let mut out = String::new();
    for c in vendor.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 32 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_owned();
    if out.is_empty() { "unknown".into() } else { out }
}

/// `imported-<vendor>-<major>-<arch>`.
pub fn import_dir_name(vendor: &str, major: u32, arch: Arch) -> String {
    format!("imported-{}-{major}-{}", vendor_slug(vendor), arch.slug())
}

/// Reads the manifest of an imported runtime folder.
pub fn read_import_manifest(dir: &Path) -> Result<ImportManifest> {
    Ok(hermes_store::read_json(&dir.join(IMPORT_MANIFEST_FILE))?)
}

/// Re-hashes an imported runtime against its manifest. Returns the relative
/// paths that are missing or differ (empty: intact).
pub fn verify_import(dir: &Path) -> Result<Vec<String>> {
    let manifest = read_import_manifest(dir)?;
    let mut bad = Vec::new();
    for f in &manifest.files {
        let path = dir.join(&f.path);
        match hash_file(&path) {
            Ok((size, sha)) if size == f.size && sha == f.sha256 => {}
            _ => bad.push(f.path.clone()),
        }
    }
    Ok(bad)
}

fn hash_file(path: &Path) -> std::io::Result<(u64, String)> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    Ok((size, hex::encode(hasher.finalize())))
}

/// Copies `src` to `dst` (created) while hashing it.
fn copy_and_hash(src: &Path, dst: &Path) -> Result<(u64, String)> {
    let mut input = std::fs::File::open(src).map_err(io_err(src))?;
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    let mut output = std::fs::File::create(dst).map_err(io_err(dst))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut size = 0u64;
    loop {
        let n = input.read(&mut buf).map_err(io_err(src))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        output.write_all(&buf[..n]).map_err(io_err(dst))?;
        size += n as u64;
    }
    output.flush().map_err(io_err(dst))?;
    #[cfg(unix)]
    if let Ok(meta) = std::fs::metadata(src) {
        let _ = std::fs::set_permissions(dst, meta.permissions());
    }
    Ok((size, hex::encode(hasher.finalize())))
}

/// A file to copy: source path, relative path (`/` separators), size.
pub(crate) struct PlannedFile {
    pub src: PathBuf,
    pub rel: String,
    pub size: u64,
}

/// Lists the regular files under `root` without following directory links.
/// File links are copied as files when they resolve inside `root`; others are
/// skipped (returned in the second list).
pub(crate) fn plan_copy(root: &Path) -> Result<(Vec<PlannedFile>, Vec<String>)> {
    let canon_root = std::fs::canonicalize(root).map_err(io_err(root))?;
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    let mut total = 0u64;
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel_dir)) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir).map_err(io_err(&dir))?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if rel_dir.is_empty() { name.clone() } else { format!("{rel_dir}/{name}") };
            if rel_dir.is_empty() && (name == IMPORT_MANIFEST_FILE || name == crate::runtime::META_FILE) {
                continue;
            }
            let path = e.path();
            let meta = std::fs::symlink_metadata(&path).map_err(io_err(&path))?;
            let size = if meta.file_type().is_symlink() {
                match std::fs::canonicalize(&path) {
                    Ok(t) if t.starts_with(&canon_root) && t.is_file() => {
                        std::fs::metadata(&t).map(|m| m.len()).unwrap_or(0)
                    }
                    _ => {
                        skipped.push(rel);
                        continue;
                    }
                }
            } else if meta.is_dir() {
                stack.push((path, rel));
                continue;
            } else if meta.is_file() {
                meta.len()
            } else {
                skipped.push(rel);
                continue;
            };
            total += size;
            files.push(PlannedFile { src: path, rel, size });
            if files.len() > IMPORT_MAX_FILES {
                return Err(JavaError::LimitExceeded(format!(
                    "more than {IMPORT_MAX_FILES} files in {}",
                    root.display()
                )));
            }
            if total > IMPORT_MAX_BYTES {
                return Err(JavaError::LimitExceeded(format!(
                    "more than {IMPORT_MAX_BYTES} bytes in {}",
                    root.display()
                )));
            }
        }
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok((files, skipped))
}

/// Copies the Java installation at `source_home` (its `JAVA_HOME`) into
/// `<java_dir>/imported-<vendor>-<major>-<arch>/`, writing a SHA-256 manifest
/// ([`IMPORT_MANIFEST_FILE`]) and the managed-runtime metadata, then checks
/// that the copy runs and reports the same version. An existing import with
/// the same name is replaced atomically. Progress: [`Stage::InstallingJava`],
/// `items` (files) and `bytes`.
pub async fn import_runtime(
    java_dir: &Path,
    source_home: &Path,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<InstalledRuntime> {
    progress.stage(Stage::InstallingJava);
    let java_bin = java_in_bin(&source_home.join("bin"));
    let probe = probe_java(&java_bin, PROBE_TIMEOUT).await?;
    if let (Ok(src), Ok(managed)) = (std::fs::canonicalize(source_home), std::fs::canonicalize(java_dir))
        && src.starts_with(&managed)
    {
        return Err(JavaError::UnsafePath(format!(
            "{} is already inside the managed Java folder",
            source_home.display()
        )));
    }
    let arch = probe.arch();
    let name = import_dir_name(&probe.vendor, probe.major, arch);
    let final_dir = java_dir.join(&name);
    std::fs::create_dir_all(java_dir).map_err(io_err(java_dir))?;
    let staging = java_dir.join(format!(".staging-{name}-{}", unique_suffix()));

    let source = source_home.to_path_buf();
    let (plan, skipped) = tokio::task::spawn_blocking(move || plan_copy(&source))
        .await
        .map_err(|e| JavaError::Io { path: source_home.to_owned(), source: std::io::Error::other(e) })??;
    let result = copy_all(&plan, &staging, progress, cancel).await.and_then(|files| {
        let manifest = ImportManifest {
            source: source_home.to_path_buf(),
            version: probe.version.clone(),
            vendor: probe.vendor.clone(),
            major: probe.major,
            arch,
            total_bytes: files.iter().map(|f| f.size).sum(),
            files,
            skipped,
        };
        hermes_store::write_json(&staging.join(IMPORT_MANIFEST_FILE), &manifest)?;
        let meta = RuntimeMeta {
            provider: RuntimeProvider::Imported,
            major: probe.major,
            version_name: probe.version.clone(),
            component: None,
            os: OsKind::current(),
            arch,
            installed_at: unix_now(),
        };
        Ok(meta)
    });
    let meta = match result {
        Ok(m) => m,
        Err(e) => {
            let s = staging.clone();
            let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(s)).await;
            return Err(e);
        }
    };
    // The copy must run and report the same version before it replaces anything.
    let copied = probe_java(&java_in_bin(&staging.join("bin")), PROBE_TIMEOUT).await;
    match copied {
        Ok(p) if p.major == probe.major && p.version == probe.version => {}
        other => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(match other {
                Err(e) => e,
                Ok(p) => {
                    JavaError::BadOutput { path: staging.clone(), reason: format!("copy reports Java {}", p.version) }
                }
            });
        }
    }
    let installed = finalize(&staging, &final_dir, meta);
    if installed.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    let installed = installed?;
    tracing::info!(source = %source_home.display(), dir = %installed.dir.display(), major = probe.major, "Java runtime imported");
    Ok(installed)
}

async fn copy_all(
    plan: &[PlannedFile],
    staging: &Path,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<Vec<ImportedFile>> {
    let total_bytes: u64 = plan.iter().map(|f| f.size).sum();
    let total_items = u32::try_from(plan.len()).unwrap_or(u32::MAX);
    let mut done_bytes = 0u64;
    let mut out = Vec::with_capacity(plan.len());
    progress.items(0, total_items);
    progress.bytes(0, Some(total_bytes));
    for (i, f) in plan.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(JavaError::Cancelled);
        }
        let rel = crate::extract::safe_relative_path(&f.rel)?;
        let (src, dst) = (f.src.clone(), staging.join(rel));
        let (size, sha256) = tokio::task::spawn_blocking(move || copy_and_hash(&src, &dst))
            .await
            .map_err(|e| JavaError::Io { path: f.src.clone(), source: std::io::Error::other(e) })??;
        done_bytes += size;
        out.push(ImportedFile { path: f.rel.clone(), size, sha256 });
        progress.items(u32::try_from(i + 1).unwrap_or(u32::MAX), total_items);
        progress.bytes(done_bytes, Some(total_bytes));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(vendor_slug("Eclipse Adoptium"), "eclipse-adoptium");
        assert_eq!(vendor_slug("Oracle Corporation"), "oracle-corporation");
        assert_eq!(vendor_slug("  "), "unknown");
        assert_eq!(vendor_slug("Azul Systems, Inc."), "azul-systems-inc");
        assert!(vendor_slug(&"x".repeat(100)).len() <= 32);
        assert_eq!(import_dir_name("Eclipse Adoptium", 25, Arch::X64), "imported-eclipse-adoptium-25-x64");
    }

    #[test]
    fn plan_and_verify() {
        let src = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("bin")).unwrap();
        std::fs::create_dir_all(src.path().join("conf/security")).unwrap();
        std::fs::write(src.path().join("bin/a.dll"), b"abc").unwrap();
        std::fs::write(src.path().join("conf/security/java.security"), b"x=1").unwrap();
        std::fs::write(src.path().join("release"), b"JAVA_VERSION=\"25\"").unwrap();
        // Stale metadata at the source root is never copied.
        std::fs::write(src.path().join(IMPORT_MANIFEST_FILE), b"{}").unwrap();
        let (plan, skipped) = plan_copy(src.path()).unwrap();
        let rels: Vec<&str> = plan.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(rels, ["bin/a.dll", "conf/security/java.security", "release"]);
        assert!(skipped.is_empty());

        let dst = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let files =
            rt.block_on(copy_all(&plan, dst.path(), &hermes_core::NullProgress, &CancellationToken::new())).unwrap();
        assert_eq!(files[0].sha256, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let manifest = ImportManifest {
            source: src.path().to_path_buf(),
            version: "25".into(),
            vendor: "Test".into(),
            major: 25,
            arch: Arch::X64,
            total_bytes: files.iter().map(|f| f.size).sum(),
            files,
            skipped: vec![],
        };
        hermes_store::write_json(&dst.path().join(IMPORT_MANIFEST_FILE), &manifest).unwrap();
        assert!(verify_import(dst.path()).unwrap().is_empty());
        std::fs::write(dst.path().join("bin/a.dll"), b"abd").unwrap();
        std::fs::remove_file(dst.path().join("release")).unwrap();
        assert_eq!(verify_import(dst.path()).unwrap(), ["bin/a.dll", "release"]);
    }

    #[test]
    fn notices_exist_in_both_locales() {
        use hermes_core::Localize;
        for n in [
            ImportNotice::Action,
            ImportNotice::Offer { major: 25, path: PathBuf::from("x"), bytes: 1 },
            ImportNotice::Done { major: 25 },
            ImportNotice::Damaged { count: 1 },
        ] {
            let id = n.message().id;
            for ftl in [crate::FTL_EN_US, crate::FTL_PT_BR] {
                assert!(ftl.lines().any(|l| l.starts_with(&format!("{id} = "))), "{id}");
            }
        }
    }

    #[test]
    fn cancelled_copy_stops() {
        let src = tempfile::tempdir().unwrap();
        std::fs::write(src.path().join("f"), b"1").unwrap();
        let (plan, _) = plan_copy(src.path()).unwrap();
        let dst = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let r = rt.block_on(copy_all(&plan, dst.path(), &hermes_core::NullProgress, &cancel));
        assert!(matches!(r, Err(JavaError::Cancelled)));
    }
}
