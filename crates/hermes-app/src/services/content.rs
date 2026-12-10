//! Instance content (mods, resource packs, shader packs): listing with the `hermes.lock` index,
//! enable/disable/remove, and the Modrinth hash lookup / update check.
//!
//! Everything here is blocking or async domain work; the Content tab runs it through jobs or
//! `rt::spawn_blocking`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use hermes_core::LoaderKind;
use hermes_core::jobs::UserFacingError;
use hermes_instance::content::{
    self, ContentEntry, ContentKind, ContentLock, ContentSource as LockSource, LockEntry, ModFormat,
};
use hermes_instance::{InstanceError, Trash};
use hermes_net::{DownloadSpec, Downloader, Hash};
use hermes_platforms::modrinth::{HashAlgorithm, ModrinthClient};
use hermes_theme::Rgba;
use tokio_util::sync::CancellationToken;

use super::user_error;
use crate::model::{ContentIconSource, ContentSource, ContentStatus, ModUpdate, ModVm};

/// Content of one kind with the index refreshed.
pub fn load(instance_dir: &Path, kind: ContentKind) -> Result<Vec<ModVm>, InstanceError> {
    let game_dir = instance_dir.join(hermes_instance::repo::GAME_DIR);
    let entries = content::list_content(&game_dir, kind)?;
    let mut lock = ContentLock::load(instance_dir).unwrap_or_default();
    let mut lock_changed = false;
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let rel = format!("{}/{}", kind.folder(), e.file_name);
        let known = lock.get(&rel).filter(|l| l.size == e.size && !e.is_dir).cloned();
        let entry = match known {
            Some(mut l) => {
                if l.enabled != e.enabled {
                    l.enabled = e.enabled;
                    lock.upsert(l.clone());
                    lock_changed = true;
                }
                Some(l)
            }
            None if !e.is_dir => match content::hash_file(&e.path) {
                Ok(h) => {
                    let prev_source = lock.find_by_sha1(&h.sha1).map(|p| p.source.clone());
                    let l = LockEntry {
                        kind,
                        path: rel.clone(),
                        sha1: h.sha1,
                        sha512: h.sha512,
                        size: h.size,
                        source: prev_source.unwrap_or(LockSource::Local),
                        enabled: e.enabled,
                        env: None,
                    };
                    lock.upsert(l.clone());
                    lock_changed = true;
                    Some(l)
                }
                Err(err) => {
                    tracing::warn!("could not hash {}: {err}", e.path.display());
                    None
                }
            },
            None => None,
        };
        out.push(to_vm(&e, entry.as_ref(), kind));
    }
    // Drop index entries whose file is gone.
    let present: Vec<String> = out.iter().map(|m| format!("{}/{}", kind.folder(), m.file_name)).collect();
    let before = lock.entries.len();
    lock.entries.retain(|l| l.kind != kind || present.contains(&l.path));
    lock_changed |= lock.entries.len() != before;
    if lock_changed && let Err(e) = lock.save(instance_dir) {
        tracing::warn!("could not save hermes.lock: {e}");
    }
    Ok(out)
}

fn to_vm(e: &ContentEntry, lock: Option<&LockEntry>, kind: ContentKind) -> ModVm {
    let all_meta = if kind == ContentKind::Mod && !e.is_dir {
        content::read_mod_metadata(&e.path).unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut formats: Vec<ModFormat> = Vec::new();
    for f in all_meta.iter().filter_map(|m| m.format) {
        if !formats.contains(&f) {
            formats.push(f);
        }
    }
    let meta = all_meta.into_iter().next();
    let icon = match lock.map(|l| &l.source) {
        Some(LockSource::Modrinth { project_id, .. }) => ContentIconSource::Modrinth(project_id.clone()),
        Some(LockSource::Curseforge { project_id, .. }) => ContentIconSource::CurseForge(*project_id),
        _ => ContentIconSource::File,
    };
    let source = match lock.map(|l| &l.source) {
        Some(LockSource::Modrinth { .. }) => ContentSource::Modrinth,
        Some(LockSource::Curseforge { .. }) => ContentSource::CurseForge,
        _ => ContentSource::Local,
    };
    let status = match source {
        ContentSource::Local => ContentStatus::Pending,
        _ => ContentStatus::Verified,
    };
    let name = meta.as_ref().and_then(|m| m.name.clone()).unwrap_or_else(|| e.file_name.clone());
    let (glyph, color) = glyph_for(&e.file_name);
    ModVm {
        name,
        author: meta.as_ref().and_then(|m| (!m.authors.is_empty()).then(|| m.authors.join(", "))),
        version: meta.as_ref().and_then(|m| m.version.clone()).filter(|v| !v.contains("${")),
        source,
        status,
        enabled: e.enabled,
        glyph,
        color,
        icon,
        kind,
        formats,
        path: Some(e.path.clone()),
        file_name: e.file_name.clone(),
        sha1: lock.map(|l| l.sha1.clone()),
        sha512: lock.map(|l| l.sha512.clone()),
        size: e.size,
        update: None,
    }
}

fn glyph_for(name: &str) -> (IconName, Rgba) {
    const G: [IconName; 8] = [
        IconName::Box,
        IconName::Puzzle,
        IconName::Gauge,
        IconName::Sun,
        IconName::Map,
        IconName::Sparkles,
        IconName::Cog,
        IconName::Layers,
    ];
    const C: [u32; 8] = [0xD9B48A, 0x3DBE7E, 0x8B6CF0, 0x4F6CF0, 0x2F9C95, 0xF2B33D, 0xE07B2E, 0x7A8494];
    let h = name.bytes().fold(7u32, |h, b| h.wrapping_mul(33) ^ u32::from(b));
    (G[h as usize % G.len()], Rgba::hex(C[(h as usize / 8) % C.len()]))
}

/// Enables/disables a file; returns its new path.
pub fn set_enabled(instance_dir: &Path, path: &Path, enabled: bool) -> Result<PathBuf, InstanceError> {
    content::set_enabled(instance_dir, path, enabled)
}

/// Moves a file to the launcher trash; returns where it went (for Undo).
pub fn remove(instance_dir: &Path, trash: &Trash, path: &Path) -> Result<PathBuf, InstanceError> {
    content::remove_content(instance_dir, path, trash)
}

/// Result of the Modrinth lookup for one instance.
#[derive(Debug, Default, Clone)]
pub struct UpdateReport {
    /// sha1 → newest compatible version (only when it differs from the installed one).
    pub updates: HashMap<String, ModUpdate>,
    /// sha1 of files found on Modrinth.
    pub known: Vec<String>,
    /// sha1 → Modrinth project/version ids (to fill the lock index).
    pub sources: HashMap<String, (String, String)>,
}

/// Looks the files up on Modrinth by SHA-1 and checks for newer compatible versions.
pub async fn check_updates(
    modrinth: &ModrinthClient,
    sha1s: Vec<String>,
    loader: LoaderKind,
    game_version: String,
) -> Result<UpdateReport, UserFacingError> {
    if sha1s.is_empty() {
        return Ok(UpdateReport::default());
    }
    let current = modrinth.versions_from_hashes(&sha1s, HashAlgorithm::Sha1).await.map_err(|e| user_error(&e))?;
    let loaders: Vec<LoaderKind> = if loader == LoaderKind::Vanilla { Vec::new() } else { vec![loader] };
    let latest = modrinth
        .latest_versions_from_hashes(&sha1s, HashAlgorithm::Sha1, &loaders, std::slice::from_ref(&game_version))
        .await
        .map_err(|e| user_error(&e))?;
    let mut report = UpdateReport::default();
    for (sha, v) in &current {
        report.known.push(sha.clone());
        report.sources.insert(sha.clone(), (v.project_id.clone(), v.id.clone()));
    }
    for (sha, newest) in latest {
        let Some(cur) = current.get(&sha) else { continue };
        if cur.id == newest.id {
            continue;
        }
        let Some(file) = newest.primary_file() else { continue };
        let Some(url) = file.url.clone() else { continue };
        report.updates.insert(
            sha,
            ModUpdate {
                version_number: newest.version_number.clone(),
                version_id: newest.id.clone(),
                file_name: file.filename.clone(),
                url,
                sha1: file.hashes.sha1.clone(),
                sha512: file.hashes.sha512.clone(),
                size: file.size.unwrap_or(0),
            },
        );
    }
    Ok(report)
}

/// Records Modrinth sources found by the lookup in `hermes.lock`.
pub fn record_sources(instance_dir: &Path, sources: &HashMap<String, (String, String)>) -> Result<(), InstanceError> {
    let mut lock = ContentLock::load(instance_dir)?;
    let mut changed = false;
    for e in lock.entries.iter_mut() {
        if let (LockSource::Local, Some((project_id, version_id))) =
            (&e.source, sources.get(&e.sha1.to_ascii_lowercase()))
        {
            e.source = LockSource::Modrinth { project_id: project_id.clone(), version_id: version_id.clone() };
            changed = true;
        }
    }
    if changed {
        lock.save(instance_dir)?;
    }
    Ok(())
}

/// Validates a file name coming from the platform before using it as a path component.
pub fn safe_file_name(name: &str) -> Option<&str> {
    let ok = !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':', '\0'])
        && name != ".."
        && (name.ends_with(".jar") || name.ends_with(".zip"));
    ok.then_some(name)
}

/// Downloads the new version next to the old file (hash-verified), then moves the old file to the
/// trash. Returns the new path.
pub async fn apply_update(
    downloader: &Downloader,
    instance_dir: PathBuf,
    trash: Trash,
    old_path: PathBuf,
    update: ModUpdate,
    cancel: CancellationToken,
) -> Result<PathBuf, UserFacingError> {
    let name = safe_file_name(&update.file_name).ok_or_else(|| {
        super::errors::internal_error(format!("unsafe file name from the platform: {:?}", update.file_name))
    })?;
    let dir = old_path.parent().map(Path::to_path_buf).unwrap_or_else(|| instance_dir.clone());
    let dest = dir.join(name);
    let hash = update.sha512.clone().map(Hash::Sha512).or_else(|| update.sha1.clone().map(Hash::Sha1));
    if hash.is_none() {
        return Err(super::errors::internal_error("the platform did not publish a hash for the file"));
    }
    let spec = DownloadSpec {
        url: update.url.clone(),
        dest: dest.clone(),
        hash,
        size: (update.size > 0).then_some(update.size),
    };
    downloader.download(&spec, &cancel).await.map_err(|e| user_error(&e))?;
    let was_disabled = old_path.to_string_lossy().ends_with(content::DISABLED_SUFFIX);
    tokio::task::spawn_blocking(move || -> Result<PathBuf, InstanceError> {
        if dest != old_path
            && let Err(e) = content::remove_content(&instance_dir, &old_path, &trash)
        {
            // The running game holds the old file: drop the new one so the folder never ends
            // up with two versions of the same mod.
            if let Err(rm) = std::fs::remove_file(&dest) {
                tracing::warn!("could not remove {} after a failed update: {rm}", dest.display());
            }
            return Err(e);
        }
        let final_path = if was_disabled { content::set_enabled(&instance_dir, &dest, false)? } else { dest };
        Ok(final_path)
    })
    .await
    .map_err(super::errors::internal_error)?
    .map_err(|e| user_error(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_indexes_and_reports_disabled() {
        let d = tempfile::tempdir().unwrap();
        let mods = d.path().join(".minecraft/mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("a.jar"), b"aaa").unwrap();
        std::fs::write(mods.join("b.jar.disabled"), b"bb").unwrap();
        std::fs::write(mods.join("notes.txt"), b"x").unwrap();
        let list = load(d.path(), ContentKind::Mod).unwrap();
        assert_eq!(list.len(), 2);
        let b = list.iter().find(|m| m.file_name == "b.jar").unwrap();
        assert!(!b.enabled);
        assert_eq!(b.status, ContentStatus::Pending);
        assert!(b.sha1.is_some());
        let lock = ContentLock::load(d.path()).unwrap();
        assert_eq!(lock.entries.len(), 2);
        // Disabling is reflected and the index follows.
        let a = list.iter().find(|m| m.file_name == "a.jar").unwrap();
        set_enabled(d.path(), a.path.as_ref().unwrap(), false).unwrap();
        let list = load(d.path(), ContentKind::Mod).unwrap();
        assert!(list.iter().all(|m| !m.enabled));
    }

    #[test]
    fn record_sources_marks_modrinth() {
        let d = tempfile::tempdir().unwrap();
        let mods = d.path().join(".minecraft/mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("a.jar"), b"aaa").unwrap();
        let list = load(d.path(), ContentKind::Mod).unwrap();
        let sha = list[0].sha1.clone().unwrap();
        let mut sources = HashMap::new();
        sources.insert(sha, ("P".to_string(), "V".to_string()));
        record_sources(d.path(), &sources).unwrap();
        let list = load(d.path(), ContentKind::Mod).unwrap();
        assert_eq!(list[0].source, ContentSource::Modrinth);
        assert_eq!(list[0].status, ContentStatus::Verified);
    }

    #[test]
    fn rejects_unsafe_names() {
        assert!(safe_file_name("../x.jar").is_none());
        assert!(safe_file_name("a\\b.jar").is_none());
        assert!(safe_file_name("mod.exe").is_none());
        assert_eq!(safe_file_name("sodium-0.6.jar"), Some("sodium-0.6.jar"));
    }
}
