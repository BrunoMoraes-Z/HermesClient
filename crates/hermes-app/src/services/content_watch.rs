//! Keeping instance content lists fresh.
//!
//! - [`ContentRevisions`] (an [`AppModels`](super::AppModels) entity) holds a per-instance revision
//!   that every content-changing action bumps: install/update/loader-change jobs when they finish
//!   (`JobEvent::ContentChanged`), "Add file", enable/disable, remove and undo. Views that list
//!   content (the Content tab, Discover's "Installed" badges) compare the revision they loaded with
//!   the current one and reload when it moved.
//! - [`folder_signature`] is a cheap fingerprint of the content folders (names, sizes, modification
//!   times; no hashing). The Content tab polls it while visible to catch files changed by other
//!   programs (the user copying jars in with the file manager).

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use gpui_kit::Context;
use hermes_instance::content::ContentKind;

use crate::model::ModVm;

/// How often the visible Content tab checks its folders for outside changes.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Per-instance content revisions (see the module docs).
#[derive(Default)]
pub struct ContentRevisions {
    revisions: HashMap<String, u64>,
    /// Mock mode: content "installed" during the session (no files on disk).
    mock_added: HashMap<String, Vec<ModVm>>,
    /// Mock mode: data packs "installed" during the session, by `(instance, world folder)`:
    /// `(file name, description)`.
    mock_datapacks: HashMap<(String, String), Vec<(String, String)>>,
}

impl ContentRevisions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Current revision of an instance's content (0 until something changes it).
    pub fn revision(&self, instance_id: &str) -> u64 {
        self.revisions.get(instance_id).copied().unwrap_or(0)
    }

    /// Marks the instance's content as changed: listing views reload.
    pub fn bump(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        *self.revisions.entry(instance_id.to_owned()).or_default() += 1;
        cx.notify();
    }

    /// Mock mode: content added to an instance during the session.
    pub fn mock_added(&self, instance_id: &str) -> &[ModVm] {
        self.mock_added.get(instance_id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Mock mode: records "installed" content (skipping names already listed) and bumps.
    pub fn add_mock(&mut self, instance_id: &str, mods: Vec<ModVm>, cx: &mut Context<Self>) {
        let list = self.mock_added.entry(instance_id.to_owned()).or_default();
        for m in mods {
            if !list.iter().any(|x| x.name == m.name) {
                list.push(m);
            }
        }
        self.bump(instance_id, cx);
    }
}

impl ContentRevisions {
    /// Mock mode: data packs added to a world during the session.
    pub fn mock_datapacks(&self, instance_id: &str, world: &str) -> &[(String, String)] {
        self.mock_datapacks.get(&(instance_id.to_owned(), world.to_owned())).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Mock mode: records a data pack added to a world and bumps the instance's revision.
    pub fn add_mock_datapack(
        &mut self,
        instance_id: &str,
        world: &str,
        file_name: &str,
        description: &str,
        cx: &mut Context<Self>,
    ) {
        let list = self.mock_datapacks.entry((instance_id.to_owned(), world.to_owned())).or_default();
        if !list.iter().any(|(f, _)| f == file_name) {
            list.push((file_name.to_owned(), description.to_owned()));
        }
        self.bump(instance_id, cx);
    }
}

/// Fingerprint of the content folders of a game dir (`mods/`, `resourcepacks/`, `shaderpacks/`):
/// top-level names, sizes and modification times. Missing folders count as empty. Cheap (one
/// directory listing per folder, no file reads), so it can be polled.
pub fn folder_signature(game_dir: &Path) -> u64 {
    let mut h = DefaultHasher::new();
    for kind in ContentKind::ALL {
        kind.folder().hash(&mut h);
        let Ok(rd) = std::fs::read_dir(game_dir.join(kind.folder())) else {
            0u8.hash(&mut h);
            continue;
        };
        let mut entries: Vec<(String, u64, u128)> = rd
            .filter_map(Result::ok)
            .map(|e| {
                let meta = e.metadata().ok();
                let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let mtime = meta
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                (e.file_name().to_string_lossy().into_owned(), size, mtime)
            })
            .collect();
        entries.sort();
        1u8.hash(&mut h);
        entries.hash(&mut h);
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_follows_folder_changes() {
        let d = tempfile::tempdir().unwrap();
        let empty = folder_signature(d.path());
        assert_eq!(empty, folder_signature(d.path()), "stable without changes");

        let mods = d.path().join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        let created = folder_signature(d.path());
        assert_ne!(empty, created, "a new folder counts");

        std::fs::write(mods.join("a.jar"), b"aaa").unwrap();
        let added = folder_signature(d.path());
        assert_ne!(created, added, "a new file counts");
        assert_eq!(added, folder_signature(d.path()));

        std::fs::rename(mods.join("a.jar"), mods.join("a.jar.disabled")).unwrap();
        let renamed = folder_signature(d.path());
        assert_ne!(added, renamed, "enable/disable renames count");

        std::fs::write(mods.join("a.jar.disabled"), b"aaaa").unwrap();
        assert_ne!(renamed, folder_signature(d.path()), "a size change counts");

        let packs = d.path().join("shaderpacks");
        std::fs::create_dir_all(packs.join("Complementary")).unwrap();
        let before = folder_signature(d.path());
        std::fs::remove_dir(packs.join("Complementary")).unwrap();
        assert_ne!(before, folder_signature(d.path()), "folders inside count (unzipped shader packs)");
    }

    #[test]
    fn other_folders_are_ignored() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("mods")).unwrap();
        let before = folder_signature(d.path());
        std::fs::create_dir_all(d.path().join("saves/world")).unwrap();
        std::fs::write(d.path().join("options.txt"), b"x").unwrap();
        assert_eq!(before, folder_signature(d.path()));
    }
}
