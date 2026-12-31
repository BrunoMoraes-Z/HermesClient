//! Modpack provenance and whole-pack updates (`crates/hermes-app/docs/modpack-updates.md`).
//!
//! An instance created from a modpack records, in `<instance>/.hermes/pack.json` ([`PackState`]),
//! which pack and version it came from and **which files the pack put there** (path, SHA-1, origin).
//! `instance.toml`'s `[source]` keeps pointing at the project; this file adds what an update needs.
//!
//! Updating is path based and three-way: for every path known to the old pack, the new pack or
//! both, [`plan_update`] compares the old pack's hash, the new pack's hash and what is on disk now:
//!
//! - a file the old pack installed and the user never touched follows the pack (updated, removed);
//! - a file the user changed since the install is a **conflict** when the pack changes it too
//!   ([`ConflictPolicy`]: keep the user's version by default) and is **kept** when the pack drops it;
//! - files the pack never installed (mods the user added, worlds, screenshots) are not in the plan
//!   at all and are never touched.
//!
//! [`apply_plan`] moves staged files into the game folder through a [`Journal`]: every file it
//! replaces or removes is moved aside first, so a failure (or a later failure of the loader install)
//! can [`Journal::rollback`] the instance to exactly what it was.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::{Component, Path, PathBuf};

use hermes_core::LoaderKind;
use hermes_core::instance::Platform;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::content::hash_file;
use crate::error::{InstanceError, Result, io_err};

/// `<instance>/.hermes/pack.json`.
pub const PACK_STATE_FILE: &str = "pack.json";
pub const PACK_STATE_SCHEMA_VERSION: u32 = 1;
/// Work folder of an update (`<instance>/.hermes/pack-update/`): staging and the rollback journal.
pub const UPDATE_WORK_DIR: &str = "pack-update";
const JOURNAL_FILE: &str = "journal.json";
const DISABLED_SUFFIX: &str = ".disabled";
/// Top-level entries of the game folder never put in a settings backup (content, worlds, caches).
const BACKUP_SKIP: &[&str] = &[
    "mods",
    "resourcepacks",
    "shaderpacks",
    "saves",
    "logs",
    "crash-reports",
    "screenshots",
    "versions",
    "libraries",
    "assets",
    "natives",
    ".cache",
    ".fabric",
    ".mixin.out",
];
/// Files larger than this are left out of a settings backup.
pub const BACKUP_MAX_FILE: u64 = 64 * 1024 * 1024;

/// Which pre-releases the update check offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PackChannel {
    /// Releases only (default).
    #[default]
    Release,
    /// Releases and betas.
    Beta,
    /// Everything.
    Alpha,
}

/// How a pack file got into the instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PackFileOrigin {
    /// Downloaded from a URL of the pack manifest (`.mrpack` `files`, CurseForge `files`).
    Download,
    /// Copied from the pack's `overrides/` (configs, scripts, options...).
    Override,
    /// A file its author only lets users download by hand (CurseForge "blocked" mods).
    Manual,
}

/// A file the pack installed, as the pack shipped it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackFile {
    /// Relative to the game folder, `/`-separated, without `.disabled`.
    pub path: String,
    /// SHA-1 of the pack's version of the file (lowercase hex).
    pub sha1: String,
    #[serde(default)]
    pub size: u64,
    pub origin: PackFileOrigin,
    /// Optional in the pack (`.mrpack` `env.client = optional`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// Platform project of a downloaded file (pairs "removed + added" into "updated" in summaries).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// Provenance of a modpack instance (`.hermes/pack.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackState {
    pub schema_version: u32,
    pub platform: Platform,
    /// Platform project id (`None` when the imported file could not be identified).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Platform version id (Modrinth version id, CurseForge file id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    /// The pack's own version label (`versionId` / manifest `version`, or the platform's name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_name: Option<String>,
    #[serde(default)]
    pub pack_name: String,
    #[serde(default)]
    pub game_version: String,
    #[serde(default)]
    pub loader: LoaderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader_version: Option<String>,
    /// Release channel the update check follows for this instance.
    #[serde(default)]
    pub channel: PackChannel,
    #[serde(with = "time::serde::rfc3339")]
    pub installed: OffsetDateTime,
    /// Files the installed version put in the game folder. `None` for instances created before this
    /// file existed: the update reconstructs it from the installed version first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<PackFile>>,
}

impl PackState {
    pub fn path(instance_dir: &Path) -> PathBuf {
        instance_dir.join(".hermes").join(PACK_STATE_FILE)
    }

    /// Reads `.hermes/pack.json`; `None` when the instance has none. Entries with unsafe paths
    /// are dropped (the file is ours but may have been edited by hand).
    pub fn load(instance_dir: &Path) -> Result<Option<Self>> {
        let path = Self::path(instance_dir);
        if !path.is_file() {
            return Ok(None);
        }
        let mut state: Self = hermes_store::read_json(&path)?;
        if let Some(files) = &mut state.files {
            files.retain(|f| is_safe_rel(&f.path));
        }
        Ok(Some(state))
    }

    pub fn save(&self, instance_dir: &Path) -> Result<()> {
        let path = Self::path(instance_dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        hermes_store::write_json(&path, self)?;
        Ok(())
    }

    /// Removes the file (the instance is no longer a modpack instance).
    pub fn remove(instance_dir: &Path) -> Result<()> {
        let path = Self::path(instance_dir);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(path)(e)),
        }
    }
}

/// A file of the pack version being installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetFile {
    pub path: String,
    /// `None` when the manifest gives no SHA-1: the staged file's hash is used once downloaded.
    pub sha1: Option<String>,
    pub size: Option<u64>,
    pub origin: PackFileOrigin,
    pub optional: bool,
    pub project: Option<String>,
}

impl TargetFile {
    /// The record kept in [`PackState::files`] once installed (`sha1` = what the pack shipped).
    pub fn to_pack_file(&self, sha1: String) -> PackFile {
        PackFile {
            path: self.path.clone(),
            sha1,
            size: self.size.unwrap_or(0),
            origin: self.origin,
            optional: self.optional,
            project: self.project.clone(),
        }
    }
}

/// What is on disk now at a pack path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskState {
    Missing,
    /// Present (`disabled`: as `<path>.disabled`, a mod the user switched off).
    Present {
        sha1: String,
        disabled: bool,
    },
}

impl DiskState {
    fn sha1(&self) -> Option<&str> {
        match self {
            Self::Missing => None,
            Self::Present { sha1, .. } => Some(sha1),
        }
    }

    fn disabled(&self) -> bool {
        matches!(self, Self::Present { disabled: true, .. })
    }
}

/// Reads the disk state of `rel` under `game_dir` (hashing the file; `<rel>.disabled` counts).
pub fn disk_state(game_dir: &Path, rel: &str) -> Result<DiskState> {
    if !is_safe_rel(rel) {
        return Err(InstanceError::InvalidPath(rel.to_owned()));
    }
    let plain = join_rel(game_dir, rel);
    if plain.is_file() {
        return Ok(DiskState::Present { sha1: hash_file(&plain)?.sha1, disabled: false });
    }
    let disabled = join_rel(game_dir, &format!("{rel}{DISABLED_SUFFIX}"));
    if disabled.is_file() {
        return Ok(DiskState::Present { sha1: hash_file(&disabled)?.sha1, disabled: true });
    }
    Ok(DiskState::Missing)
}

/// What to do with a user-modified file the new pack also changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConflictPolicy {
    /// Keep the user's version (default).
    #[default]
    KeepMine,
    /// Replace it with the pack's version (the user's copy stays in the backup/journal).
    UsePack,
}

/// One planned change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ActionKind {
    /// New in the pack (or missing on disk): install.
    Add,
    /// The pack changed a file the user did not touch: replace.
    Update,
    /// The pack dropped a file the user did not touch: delete.
    Remove,
    /// The pack dropped a file the user changed: leave it.
    KeepModified,
    /// The pack changed a file the user changed too; `replace` follows the [`ConflictPolicy`].
    Conflict { replace: bool },
    /// Same in the old and new pack and on disk (or already the new version).
    Unchanged,
    /// Optional file of the pack missing on disk: the user removed it, keep it that way.
    SkipOptional,
}

impl ActionKind {
    /// `true` when the new pack's file must be staged and moved in.
    pub fn installs(self) -> bool {
        matches!(self, Self::Add | Self::Update | Self::Conflict { replace: true })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAction {
    pub path: String,
    pub kind: ActionKind,
    pub origin: PackFileOrigin,
    /// Applies to `<path>.disabled` (the user disabled this mod; the new file stays disabled).
    pub disabled: bool,
    /// Project of the file (new pack's, else old pack's).
    pub project: Option<String>,
}

impl FileAction {
    /// Path on disk the action works on (with `.disabled` when the user disabled it).
    pub fn disk_rel(&self) -> String {
        if self.disabled { format!("{}{DISABLED_SUFFIX}", self.path) } else { self.path.clone() }
    }
}

/// The result of [`plan_update`]: one action per path, sorted by path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdatePlan {
    pub actions: Vec<FileAction>,
}

/// Counts for the update dialog.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateSummary {
    /// Mods (files under `mods/`) the new pack adds, updates (same project, new file) and removes.
    pub mods_added: Vec<String>,
    pub mods_updated: Vec<String>,
    pub mods_removed: Vec<String>,
    /// Other pack files (configs, resource packs, scripts...) added, changed or removed.
    pub files_added: usize,
    pub files_changed: usize,
    pub files_removed: usize,
    /// User-modified files the pack also changes (the policy decides) and the ones it drops (kept).
    pub conflicts: Vec<String>,
    pub kept_modified: Vec<String>,
}

impl UpdateSummary {
    pub fn is_empty(&self) -> bool {
        self.mods_added.is_empty()
            && self.mods_updated.is_empty()
            && self.mods_removed.is_empty()
            && self.files_added == 0
            && self.files_changed == 0
            && self.files_removed == 0
            && self.conflicts.is_empty()
    }
}

impl UpdatePlan {
    pub fn installs(&self) -> impl Iterator<Item = &FileAction> {
        self.actions.iter().filter(|a| a.kind.installs())
    }

    pub fn count(&self, pred: impl Fn(ActionKind) -> bool) -> usize {
        self.actions.iter().filter(|a| pred(a.kind)).count()
    }

    /// Summary for the dialog. A removed and an added mod of the same project count as one update.
    pub fn summary(&self) -> UpdateSummary {
        let mut s = UpdateSummary::default();
        let is_mod = |p: &str| p.starts_with("mods/");
        let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_owned();
        let mut added: Vec<&FileAction> = Vec::new();
        let mut removed: Vec<&FileAction> = Vec::new();
        for a in &self.actions {
            match a.kind {
                ActionKind::Add if is_mod(&a.path) => added.push(a),
                ActionKind::Remove if is_mod(&a.path) => removed.push(a),
                ActionKind::Update if is_mod(&a.path) => s.mods_updated.push(name(&a.path)),
                ActionKind::Add => s.files_added += 1,
                ActionKind::Update => s.files_changed += 1,
                ActionKind::Remove => s.files_removed += 1,
                ActionKind::Conflict { .. } => s.conflicts.push(a.path.clone()),
                ActionKind::KeepModified => s.kept_modified.push(a.path.clone()),
                ActionKind::Unchanged | ActionKind::SkipOptional => {}
            }
        }
        for a in added {
            let pair = a.project.as_ref().and_then(|p| removed.iter().position(|r| r.project.as_ref() == Some(p)));
            match pair {
                Some(i) => {
                    removed.remove(i);
                    s.mods_updated.push(name(&a.path));
                }
                None => s.mods_added.push(name(&a.path)),
            }
        }
        s.mods_removed = removed.into_iter().map(|r| name(&r.path)).collect();
        s.mods_added.sort();
        s.mods_updated.sort();
        s.mods_removed.sort();
        s
    }
}

/// Three-way plan: `old` = what the installed pack version shipped, `new` = the target version,
/// `disk` = what is in the game folder now (see [`disk_state`]).
pub fn plan_update(
    old: &[PackFile],
    new: &[TargetFile],
    disk: &mut dyn FnMut(&str) -> Result<DiskState>,
    policy: ConflictPolicy,
) -> Result<UpdatePlan> {
    let old_by: BTreeMap<&str, &PackFile> = old.iter().map(|f| (f.path.as_str(), f)).collect();
    let new_by: BTreeMap<&str, &TargetFile> = new.iter().map(|f| (f.path.as_str(), f)).collect();
    let paths: BTreeSet<&str> = old_by.keys().chain(new_by.keys()).copied().collect();
    let mut actions = Vec::with_capacity(paths.len());
    let eq = |a: Option<&str>, b: Option<&str>| matches!((a, b), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b));
    for path in paths {
        if !is_safe_rel(path) {
            return Err(InstanceError::InvalidPath(path.to_owned()));
        }
        let o = old_by.get(path);
        let n = new_by.get(path);
        let d = disk(path)?;
        let old_sha = o.map(|f| f.sha1.as_str());
        let new_sha = n.and_then(|f| f.sha1.as_deref());
        let on_disk = d.sha1();
        let user_changed = o.is_some() && on_disk.is_some() && !eq(on_disk, old_sha);
        let kind = match (o, n) {
            (None, None) => continue,
            // New in the pack.
            (None, Some(_)) => match on_disk {
                None => ActionKind::Add,
                Some(_) if eq(on_disk, new_sha) => ActionKind::Unchanged,
                // A file of the user's sits where the pack wants one.
                Some(_) => conflict(policy),
            },
            // Dropped by the pack.
            (Some(_), None) => match on_disk {
                None => ActionKind::Unchanged,
                Some(_) if user_changed => ActionKind::KeepModified,
                Some(_) => ActionKind::Remove,
            },
            (Some(of), Some(nf)) => {
                // With no hash in the new manifest the file is assumed changed.
                let pack_changed = !eq(old_sha, new_sha);
                match on_disk {
                    None if nf.optional || of.optional => ActionKind::SkipOptional,
                    None => ActionKind::Add,
                    Some(_) if eq(on_disk, new_sha) => ActionKind::Unchanged,
                    Some(_) if !pack_changed => ActionKind::Unchanged,
                    Some(_) if user_changed => conflict(policy),
                    Some(_) => ActionKind::Update,
                }
            }
        };
        let origin = n.map(|f| f.origin).or(o.map(|f| f.origin)).unwrap_or(PackFileOrigin::Override);
        let project = n.and_then(|f| f.project.clone()).or_else(|| o.and_then(|f| f.project.clone()));
        actions.push(FileAction { path: path.to_owned(), kind, origin, disabled: d.disabled(), project });
    }
    Ok(UpdatePlan { actions })
}

/// Folders whose pack files a reinstall puts back as the pack ships them.
const REINSTALL_CONTENT: [&str; 7] =
    ["mods/", "coremods/", "shaderpacks/", "resourcepacks/", "texturepacks/", "bin/", "libraries/"];

/// The plan to reinstall the installed pack version over an instance. `new` lists the pack's files,
/// all present under `staging` (manual downloads may be missing).
///
/// - Content ([`REINSTALL_CONTENT`]) is restored when missing or different; a mod the user
///   disabled stays disabled.
/// - Every other pack file (configs, scripts, options, server list...) is only added when
///   missing: what is there is the user's.
/// - Worlds are never touched.
/// - Another enabled file of a pack mod (same mod id, e.g. one the user updated) is removed, so
///   the game does not find the mod twice. Mods the user added stay.
pub fn plan_reinstall(game_dir: &Path, new: &[TargetFile], staging: &Path) -> Result<UpdatePlan> {
    let mut actions = Vec::new();
    let mut pack_mods = BTreeSet::new();
    let paths: BTreeSet<&str> = new.iter().map(|f| f.path.as_str()).collect();
    for file in new {
        if !is_safe_rel(&file.path) {
            return Err(InstanceError::InvalidPath(file.path.clone()));
        }
        if file.path.starts_with("saves/") {
            continue;
        }
        let staged = join_rel(staging, &file.path);
        if file.path.starts_with("mods/") && staged.is_file() {
            pack_mods.extend(mod_ids(&staged));
        }
        let content = REINSTALL_CONTENT.iter().any(|folder| file.path.starts_with(folder));
        let state = disk_state(game_dir, &file.path)?;
        let kind = match &state {
            DiskState::Missing if file.optional => ActionKind::SkipOptional,
            DiskState::Missing => ActionKind::Add,
            DiskState::Present { sha1, .. } if content && staged.is_file() => {
                if sha1.eq_ignore_ascii_case(&hash_file(&staged)?.sha1) {
                    ActionKind::Unchanged
                } else {
                    ActionKind::Update
                }
            }
            DiskState::Present { .. } => ActionKind::KeepModified,
        };
        actions.push(FileAction {
            path: file.path.clone(),
            kind,
            origin: file.origin,
            disabled: state.disabled(),
            project: file.project.clone(),
        });
    }
    let mut mod_files = Vec::new();
    list_mod_files(&game_dir.join("mods"), "mods", 0, &mut mod_files)?;
    for (rel, path) in mod_files {
        if !paths.contains(rel.as_str()) && mod_ids(&path).iter().any(|id| pack_mods.contains(id)) {
            actions.push(FileAction {
                path: rel,
                kind: ActionKind::Remove,
                origin: PackFileOrigin::Override,
                disabled: false,
                project: None,
            });
        }
    }
    Ok(UpdatePlan { actions })
}

/// Mod ids declared by a jar; none when it cannot be read.
fn mod_ids(path: &Path) -> Vec<String> {
    crate::content::read_mod_metadata(path).map(|m| m.into_iter().map(|m| m.id).collect()).unwrap_or_default()
}

/// Enabled jars and zips under `mods/` (including version subfolders such as `mods/1.7.10/`).
fn list_mod_files(dir: &Path, rel: &str, depth: u8, out: &mut Vec<(String, std::path::PathBuf)>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir).map_err(io_err(dir))? {
        let entry = entry.map_err(io_err(dir))?;
        let kind = entry.file_type().map_err(io_err(&entry.path()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let child = format!("{rel}/{name}");
        let lower = name.to_ascii_lowercase();
        if kind.is_dir() && depth == 0 && name.starts_with("1.") {
            list_mod_files(&entry.path(), &child, depth + 1, out)?;
        } else if kind.is_file() && (lower.ends_with(".jar") || lower.ends_with(".zip")) && is_safe_rel(&child) {
            out.push((child, entry.path()));
        }
    }
    Ok(())
}

fn conflict(policy: ConflictPolicy) -> ActionKind {
    ActionKind::Conflict { replace: policy == ConflictPolicy::UsePack }
}

/// `true` for a relative, `/`-separated path without `..`, drive letters, roots or empty parts.
pub fn is_safe_rel(rel: &str) -> bool {
    if rel.is_empty() || rel.contains('\\') || rel.contains(':') || rel.starts_with('/') {
        return false;
    }
    rel.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
        && Path::new(rel).components().all(|c| matches!(c, Component::Normal(_)))
}

fn join_rel(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(root.to_path_buf(), |p, part| p.join(part))
}

/// One step of [`apply_plan`]: what was at `path` (moved to `backup` inside the journal) and
/// whether a new file was moved in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    /// Disk path relative to the game folder.
    pub path: String,
    /// The previous file, relative to the journal folder (`None` = there was none).
    pub backup: Option<String>,
    /// A new file was placed at `path`.
    pub installed: bool,
}

/// Rollback log of an applied plan (`<work>/journal/journal.json` + the moved-aside files).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Journal {
    #[serde(skip)]
    pub dir: PathBuf,
    pub entries: Vec<JournalEntry>,
}

impl Journal {
    fn save(&self) -> Result<()> {
        hermes_store::write_json(&self.dir.join(JOURNAL_FILE), self)?;
        Ok(())
    }

    /// Reads a journal left by an interrupted update.
    pub fn load(dir: &Path) -> Result<Option<Self>> {
        let path = dir.join(JOURNAL_FILE);
        if !path.is_file() {
            return Ok(None);
        }
        let mut j: Self = hermes_store::read_json(&path)?;
        j.dir = dir.to_path_buf();
        Ok(Some(j))
    }

    /// Undoes every step, newest first: new files are deleted and the previous ones moved back.
    pub fn rollback(&self, game_dir: &Path) -> Result<()> {
        let mut first_err = None;
        for e in self.entries.iter().rev() {
            if !is_safe_rel(&e.path) {
                continue;
            }
            let target = join_rel(game_dir, &e.path);
            let step = (|| -> Result<()> {
                if e.installed && target.is_file() {
                    std::fs::remove_file(&target).map_err(io_err(&target))?;
                }
                if let Some(b) = e.backup.as_deref().filter(|b| is_safe_rel(b)) {
                    move_file(&join_rel(&self.dir, b), &target)?;
                }
                Ok(())
            })();
            if let Err(err) = step {
                tracing::warn!(path = %e.path, "rollback step failed: {err}");
                first_err.get_or_insert(err);
            }
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// The update is final: deletes the journal folder and the files kept for rollback.
    pub fn commit(self) -> Result<()> {
        match std::fs::remove_dir_all(&self.dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(&self.dir)(e)),
        }
    }
}

/// Outcome of [`apply_plan`].
#[derive(Debug)]
pub struct Applied {
    pub journal: Journal,
    /// Installs skipped because no staged file was available (manual downloads still missing).
    pub missing: Vec<String>,
}

/// Applies `plan` to `game_dir`. Files to install are taken from `staging/<path>`; a missing staged
/// file is an error unless it is a [`PackFileOrigin::Manual`] one (reported in
/// [`Applied::missing`]). Everything replaced or removed is moved into `journal_dir` first; on any
/// error the steps done so far are rolled back before returning it.
pub fn apply_plan(game_dir: &Path, plan: &UpdatePlan, staging: &Path, journal_dir: &Path) -> Result<Applied> {
    std::fs::create_dir_all(journal_dir).map_err(io_err(journal_dir))?;
    let mut journal = Journal { dir: journal_dir.to_path_buf(), entries: Vec::new() };
    let mut missing = Vec::new();
    let result = (|| -> Result<()> {
        for a in &plan.actions {
            let disk_rel = a.disk_rel();
            let target = join_rel(game_dir, &disk_rel);
            match a.kind {
                k if k.installs() => {
                    let staged = join_rel(staging, &a.path);
                    if !staged.is_file() {
                        if a.origin == PackFileOrigin::Manual {
                            missing.push(a.path.clone());
                            // The old file would not match the new pack: set it aside anyway.
                            if a.kind == ActionKind::Update && target.is_file() {
                                set_aside(&mut journal, &target, &disk_rel, false)?;
                            }
                            continue;
                        }
                        return Err(InstanceError::Io {
                            path: staged,
                            source: std::io::Error::new(std::io::ErrorKind::NotFound, "staged file missing"),
                        });
                    }
                    if target.is_file() {
                        set_aside(&mut journal, &target, &disk_rel, false)?;
                    }
                    // Record the step before the move, so a crash mid-move still rolls back.
                    let idx = journal.entries.iter().rposition(|e| e.path == disk_rel);
                    match idx {
                        Some(i) => journal.entries[i].installed = true,
                        None => {
                            journal.entries.push(JournalEntry { path: disk_rel.clone(), backup: None, installed: true })
                        }
                    }
                    journal.save()?;
                    move_file(&staged, &target)?;
                }
                ActionKind::Remove if target.is_file() => set_aside(&mut journal, &target, &disk_rel, false)?,
                _ => {}
            }
        }
        Ok(())
    })();
    if let Err(e) = result {
        if let Err(rb) = journal.rollback(game_dir) {
            tracing::warn!("rollback after a failed modpack update was incomplete: {rb}");
        }
        return Err(e);
    }
    journal.save()?;
    Ok(Applied { journal, missing })
}

fn set_aside(journal: &mut Journal, target: &Path, disk_rel: &str, installed: bool) -> Result<()> {
    let backup_rel = format!("files/{disk_rel}");
    journal.entries.push(JournalEntry { path: disk_rel.to_owned(), backup: Some(backup_rel.clone()), installed });
    journal.save()?;
    move_file(target, &join_rel(&journal.dir, &backup_rel))
}

/// Moves a file (rename; copy + delete across volumes), creating the parent folders.
fn move_file(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    if to.is_file() {
        std::fs::remove_file(to).map_err(io_err(to))?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to).map_err(io_err(to))?;
    std::fs::remove_file(from).map_err(io_err(from))?;
    Ok(())
}

/// Zips the game folder's settings (everything at the top level except content, worlds, logs and
/// caches; files over [`BACKUP_MAX_FILE`] skipped) into `backups/<label>-<timestamp>.zip`.
pub fn backup_settings(game_dir: &Path, backups: &Path, label: &str, keep_going: &dyn Fn() -> bool) -> Result<PathBuf> {
    std::fs::create_dir_all(backups).map_err(io_err(backups))?;
    let label: String =
        label.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect();
    let stamp = OffsetDateTime::now_utc().unix_timestamp();
    let dest = backups.join(format!("{label}-{stamp}.zip"));
    let part = dest.with_extension("zip.part");
    let result = (|| -> Result<()> {
        let file = File::create(&part).map_err(io_err(&part))?;
        let mut zip = zip::ZipWriter::new(BufWriter::new(file));
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let zerr = |e: zip::result::ZipError| InstanceError::Zip { path: part.clone(), message: e.to_string() };
        let mut stack = vec![PathBuf::new()];
        while let Some(rel) = stack.pop() {
            let dir = game_dir.join(&rel);
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                if !keep_going() {
                    return Err(InstanceError::LimitExceeded("cancelled".into()));
                }
                let name = e.file_name().to_string_lossy().into_owned();
                if rel.as_os_str().is_empty() && BACKUP_SKIP.contains(&name.as_str()) {
                    continue;
                }
                let child = rel.join(&name);
                let Ok(ft) = e.file_type() else { continue };
                let zname = child.to_string_lossy().replace('\\', "/");
                if ft.is_dir() {
                    stack.push(child);
                } else if ft.is_file() && e.metadata().map(|m| m.len()).unwrap_or(u64::MAX) <= BACKUP_MAX_FILE {
                    zip.start_file(zname, opts).map_err(zerr)?;
                    let path = e.path();
                    let mut f = File::open(&path).map_err(io_err(&path))?;
                    std::io::copy(&mut f, &mut zip).map_err(io_err(&path))?;
                }
            }
        }
        let mut w = zip.finish().map_err(zerr)?;
        w.flush().map_err(io_err(&part))?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &dest).map_err(io_err(&dest))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(s: &str) -> String {
        use sha1::Digest;
        hex::encode(sha1::Sha1::digest(s.as_bytes()))
    }

    fn pf(path: &str, body: &str, origin: PackFileOrigin) -> PackFile {
        PackFile { path: path.into(), sha1: sha(body), size: 0, origin, optional: false, project: None }
    }

    fn tf(path: &str, body: &str, origin: PackFileOrigin) -> TargetFile {
        TargetFile { path: path.into(), sha1: Some(sha(body)), size: None, origin, optional: false, project: None }
    }

    fn write(root: &Path, rel: &str, body: &str) {
        let p = join_rel(root, rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    fn read(root: &Path, rel: &str) -> Option<String> {
        std::fs::read_to_string(join_rel(root, rel)).ok()
    }

    fn kinds(plan: &UpdatePlan) -> Vec<(&str, ActionKind)> {
        plan.actions.iter().map(|a| (a.path.as_str(), a.kind)).collect()
    }

    /// Old pack v1, new pack v2 and a game folder the user has touched.
    fn scenario() -> (tempfile::TempDir, Vec<PackFile>, Vec<TargetFile>) {
        use PackFileOrigin::*;
        let d = tempfile::tempdir().unwrap();
        let g = d.path();
        let old = vec![
            pf("mods/keep.jar", "keep", Download),
            pf("mods/sodium-1.jar", "sodium1", Download),
            pf("mods/dropped.jar", "dropped", Download),
            pf("config/untouched.toml", "a=1", Override),
            pf("config/edited.toml", "b=1", Override),
            pf("config/edited-dropped.toml", "c=1", Override),
            pf("config/same.toml", "s=1", Override),
        ];
        let mut new = vec![
            tf("mods/keep.jar", "keep", Download),
            tf("mods/sodium-2.jar", "sodium2", Download),
            tf("mods/added.jar", "added", Download),
            tf("config/untouched.toml", "a=2", Override),
            tf("config/edited.toml", "b=2", Override),
            tf("config/same.toml", "s=1", Override),
            tf("config/new.toml", "n=1", Override),
        ];
        new[1].project = Some("AANobbMI".into());
        let mut old = old;
        old[1].project = Some("AANobbMI".into());
        write(g, "mods/keep.jar", "keep");
        write(g, "mods/sodium-1.jar", "sodium1");
        write(g, "mods/dropped.jar.disabled", "dropped");
        write(g, "mods/my-own-mod.jar", "user added");
        write(g, "config/untouched.toml", "a=1");
        write(g, "config/edited.toml", "b=1 # mine");
        write(g, "config/edited-dropped.toml", "c=1 # mine");
        write(g, "config/same.toml", "s=1 # mine");
        write(g, "saves/World/level.dat", "world");
        (d, old, new)
    }

    #[test]
    fn diff_classifies_added_removed_updated_modified_and_user_files() {
        let (d, old, new) = scenario();
        let g = d.path().to_path_buf();
        let plan = plan_update(&old, &new, &mut |p| disk_state(&g, p), ConflictPolicy::KeepMine).unwrap();
        assert_eq!(
            kinds(&plan),
            vec![
                ("config/edited-dropped.toml", ActionKind::KeepModified),
                ("config/edited.toml", ActionKind::Conflict { replace: false }),
                ("config/new.toml", ActionKind::Add),
                ("config/same.toml", ActionKind::Unchanged),
                ("config/untouched.toml", ActionKind::Update),
                ("mods/added.jar", ActionKind::Add),
                ("mods/dropped.jar", ActionKind::Remove),
                ("mods/keep.jar", ActionKind::Unchanged),
                ("mods/sodium-1.jar", ActionKind::Remove),
                ("mods/sodium-2.jar", ActionKind::Add),
            ]
        );
        assert!(plan.actions.iter().all(|a| !a.path.contains("my-own-mod") && !a.path.starts_with("saves")));
        let dropped = plan.actions.iter().find(|a| a.path == "mods/dropped.jar").unwrap();
        assert_eq!(dropped.disk_rel(), "mods/dropped.jar.disabled", "the disabled copy is the one removed");

        let s = plan.summary();
        assert_eq!(s.mods_added, vec!["added.jar"]);
        assert_eq!(s.mods_updated, vec!["sodium-2.jar"], "same project: removed + added = updated");
        assert_eq!(s.mods_removed, vec!["dropped.jar"]);
        assert_eq!((s.files_added, s.files_changed, s.files_removed), (1, 1, 0));
        assert_eq!(s.conflicts, vec!["config/edited.toml"]);
        assert_eq!(s.kept_modified, vec!["config/edited-dropped.toml"]);
        assert!(!s.is_empty());
    }

    #[test]
    fn conflict_policy_decides_user_modified_files() {
        let (d, old, new) = scenario();
        let g = d.path().to_path_buf();
        let plan = plan_update(&old, &new, &mut |p| disk_state(&g, p), ConflictPolicy::UsePack).unwrap();
        let edited = plan.actions.iter().find(|a| a.path == "config/edited.toml").unwrap();
        assert_eq!(edited.kind, ActionKind::Conflict { replace: true });
        assert!(edited.kind.installs());
        // A user file where the pack adds one is a conflict too.
        let plan = plan_update(
            &[],
            &[tf("config/x.toml", "pack", PackFileOrigin::Override)],
            &mut |_| Ok(DiskState::Present { sha1: sha("mine"), disabled: false }),
            ConflictPolicy::KeepMine,
        )
        .unwrap();
        assert_eq!(plan.actions[0].kind, ActionKind::Conflict { replace: false });
        // Already identical to the new version: nothing to do.
        let plan = plan_update(
            &[pf("a.txt", "1", PackFileOrigin::Override)],
            &[tf("a.txt", "2", PackFileOrigin::Override)],
            &mut |_| Ok(DiskState::Present { sha1: sha("2"), disabled: false }),
            ConflictPolicy::KeepMine,
        )
        .unwrap();
        assert_eq!(plan.actions[0].kind, ActionKind::Unchanged);
    }

    #[test]
    fn missing_files_are_restored_unless_optional() {
        let mut o = pf("mods/opt.jar", "x", PackFileOrigin::Download);
        o.optional = true;
        let mut n = tf("mods/opt.jar", "x", PackFileOrigin::Download);
        n.optional = true;
        let plan = plan_update(
            &[o, pf("mods/req.jar", "r", PackFileOrigin::Download)],
            &[n, tf("mods/req.jar", "r", PackFileOrigin::Download)],
            &mut |_| Ok(DiskState::Missing),
            ConflictPolicy::KeepMine,
        )
        .unwrap();
        assert_eq!(kinds(&plan), vec![("mods/opt.jar", ActionKind::SkipOptional), ("mods/req.jar", ActionKind::Add)]);
        // Unknown new hash: assumed changed.
        let mut n = tf("mods/u.jar", "?", PackFileOrigin::Download);
        n.sha1 = None;
        let plan = plan_update(
            &[pf("mods/u.jar", "u", PackFileOrigin::Download)],
            &[n],
            &mut |_| Ok(DiskState::Present { sha1: sha("u"), disabled: false }),
            ConflictPolicy::KeepMine,
        )
        .unwrap();
        assert_eq!(plan.actions[0].kind, ActionKind::Update);
    }

    #[test]
    fn unsafe_paths_are_refused() {
        for bad in ["../x", "/abs", "C:/x", "a\\b", "a//b", "a/./b", ""] {
            assert!(!is_safe_rel(bad), "{bad:?}");
            let r = plan_update(
                &[],
                &[tf(bad, "x", PackFileOrigin::Override)],
                &mut |_| Ok(DiskState::Missing),
                ConflictPolicy::KeepMine,
            );
            assert!(r.is_err(), "{bad:?}");
        }
        assert!(is_safe_rel("config/a b/c.toml"));
    }

    fn stage(root: &Path, new: &[TargetFile], bodies: &[(&str, &str)]) {
        for (p, b) in bodies {
            assert!(new.iter().any(|n| n.path == *p));
            write(root, p, b);
        }
    }

    #[test]
    fn apply_keeps_user_files_and_rolls_back() {
        let (d, old, new) = scenario();
        let g = d.path().to_path_buf();
        let staging = tempfile::tempdir().unwrap();
        stage(
            staging.path(),
            &new,
            &[
                ("mods/sodium-2.jar", "sodium2"),
                ("mods/added.jar", "added"),
                ("config/untouched.toml", "a=2"),
                ("config/edited.toml", "b=2"),
                ("config/new.toml", "n=1"),
            ],
        );
        let work = tempfile::tempdir().unwrap();
        let plan = plan_update(&old, &new, &mut |p| disk_state(&g, p), ConflictPolicy::KeepMine).unwrap();
        let applied = apply_plan(&g, &plan, staging.path(), &work.path().join("journal")).unwrap();
        assert!(applied.missing.is_empty());
        assert_eq!(read(&g, "mods/sodium-2.jar").as_deref(), Some("sodium2"));
        assert_eq!(read(&g, "mods/sodium-1.jar"), None);
        assert_eq!(read(&g, "mods/dropped.jar.disabled"), None);
        assert_eq!(read(&g, "mods/added.jar").as_deref(), Some("added"));
        assert_eq!(read(&g, "mods/my-own-mod.jar").as_deref(), Some("user added"));
        assert_eq!(read(&g, "config/untouched.toml").as_deref(), Some("a=2"));
        assert_eq!(read(&g, "config/edited.toml").as_deref(), Some("b=1 # mine"), "keep my changes");
        assert_eq!(read(&g, "config/edited-dropped.toml").as_deref(), Some("c=1 # mine"));
        assert_eq!(read(&g, "saves/World/level.dat").as_deref(), Some("world"));

        // A later failure (e.g. the loader install) rolls everything back, from the saved journal.
        let journal = Journal::load(&work.path().join("journal")).unwrap().unwrap();
        journal.rollback(&g).unwrap();
        assert_eq!(read(&g, "mods/sodium-1.jar").as_deref(), Some("sodium1"));
        assert_eq!(read(&g, "mods/sodium-2.jar"), None);
        assert_eq!(read(&g, "mods/added.jar"), None);
        assert_eq!(read(&g, "mods/dropped.jar.disabled").as_deref(), Some("dropped"));
        assert_eq!(read(&g, "config/untouched.toml").as_deref(), Some("a=1"));
        assert_eq!(read(&g, "config/new.toml"), None);
        journal.commit().unwrap();
        assert!(!work.path().join("journal").exists());
    }

    #[test]
    fn use_pack_replaces_and_failed_apply_rolls_back() {
        let (d, old, new) = scenario();
        let g = d.path().to_path_buf();
        let staging = tempfile::tempdir().unwrap();
        // `config/new.toml` is not staged: the apply fails half way and must undo itself.
        stage(
            staging.path(),
            &new,
            &[
                ("mods/sodium-2.jar", "sodium2"),
                ("mods/added.jar", "added"),
                ("config/untouched.toml", "a=2"),
                ("config/edited.toml", "b=2"),
            ],
        );
        let work = tempfile::tempdir().unwrap();
        let plan = plan_update(&old, &new, &mut |p| disk_state(&g, p), ConflictPolicy::UsePack).unwrap();
        let err = apply_plan(&g, &plan, staging.path(), &work.path().join("j"));
        assert!(err.is_err());
        assert_eq!(read(&g, "config/edited.toml").as_deref(), Some("b=1 # mine"));
        assert_eq!(read(&g, "config/untouched.toml").as_deref(), Some("a=1"));
        assert_eq!(read(&g, "mods/sodium-1.jar").as_deref(), Some("sodium1"));
        assert_eq!(read(&g, "mods/added.jar"), None);

        write(staging.path(), "config/new.toml", "n=1");
        // The failed attempt consumed some staged files: stage them again.
        stage(staging.path(), &new, &[("config/edited.toml", "b=2"), ("mods/added.jar", "added")]);
        write(staging.path(), "config/untouched.toml", "a=2");
        write(staging.path(), "mods/sodium-2.jar", "sodium2");
        let plan = plan_update(&old, &new, &mut |p| disk_state(&g, p), ConflictPolicy::UsePack).unwrap();
        let applied = apply_plan(&g, &plan, staging.path(), &work.path().join("j2")).unwrap();
        assert_eq!(read(&g, "config/edited.toml").as_deref(), Some("b=2"), "use the pack's version");
        // The user's copy is kept in the journal until the update is committed.
        let e = applied.journal.entries.iter().find(|e| e.path == "config/edited.toml").unwrap();
        assert_eq!(read(&applied.journal.dir, e.backup.as_deref().unwrap()).as_deref(), Some("b=1 # mine"));
    }

    #[test]
    fn missing_manual_files_are_reported_not_fatal() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "mods/blocked-1.jar", "b1");
        let plan = UpdatePlan {
            actions: vec![FileAction {
                path: "mods/blocked-1.jar".into(),
                kind: ActionKind::Update,
                origin: PackFileOrigin::Manual,
                disabled: false,
                project: None,
            }],
        };
        let staging = tempfile::tempdir().unwrap();
        let applied = apply_plan(d.path(), &plan, staging.path(), &d.path().join("j")).unwrap();
        assert_eq!(applied.missing, vec!["mods/blocked-1.jar"]);
        assert_eq!(read(d.path(), "mods/blocked-1.jar"), None, "the outdated file is set aside");
        applied.journal.rollback(d.path()).unwrap();
        assert_eq!(read(d.path(), "mods/blocked-1.jar").as_deref(), Some("b1"));
    }

    #[test]
    fn state_roundtrip_and_backup() {
        let d = tempfile::tempdir().unwrap();
        let state = PackState {
            schema_version: PACK_STATE_SCHEMA_VERSION,
            platform: Platform::Modrinth,
            project_id: Some("1KVo5zza".into()),
            version_id: Some("abc".into()),
            version_name: Some("6.0.0".into()),
            pack_name: "Fabulously Optimized".into(),
            game_version: "1.21.1".into(),
            loader: LoaderKind::Fabric,
            loader_version: Some("0.16.9".into()),
            channel: PackChannel::Beta,
            installed: OffsetDateTime::UNIX_EPOCH,
            files: Some(vec![
                pf("mods/a.jar", "a", PackFileOrigin::Download),
                pf("../evil", "x", PackFileOrigin::Override),
            ]),
        };
        assert_eq!(PackState::load(d.path()).unwrap(), None);
        state.save(d.path()).unwrap();
        let back = PackState::load(d.path()).unwrap().unwrap();
        assert_eq!(back.files.as_ref().unwrap().len(), 1, "unsafe entries dropped");
        assert_eq!(back.channel, PackChannel::Beta);
        // Older files without the optional fields still parse.
        let minimal = r#"{"schema_version":1,"platform":"curseforge","installed":"2026-01-01T00:00:00Z"}"#;
        std::fs::write(PackState::path(d.path()), minimal).unwrap();
        let m = PackState::load(d.path()).unwrap().unwrap();
        assert_eq!((m.channel, m.files, m.loader), (PackChannel::Release, None, LoaderKind::default()));
        PackState::remove(d.path()).unwrap();
        assert_eq!(PackState::load(d.path()).unwrap(), None);

        let g = d.path().join(".minecraft");
        write(&g, "config/a.toml", "a");
        write(&g, "options.txt", "o");
        write(&g, "mods/big.jar", "m");
        write(&g, "saves/W/level.dat", "w");
        let zip_path = backup_settings(&g, &d.path().join("b"), "pack 1.0", &|| true).unwrap();
        let mut z = zip::ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        let mut names: Vec<String> = (0..z.len()).map(|i| z.by_index(i).unwrap().name().to_owned()).collect();
        names.sort();
        assert_eq!(names, vec!["config/a.toml", "options.txt"]);
        assert!(zip_path.file_name().unwrap().to_string_lossy().starts_with("pack_1.0-"));
    }
}

#[cfg(test)]
mod reinstall_tests {
    use super::*;

    fn write(root: &Path, rel: &str, data: &[u8]) {
        let path = join_rel(root, rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }

    fn jar(root: &Path, rel: &str, id: &str, extra: &str) {
        let path = join_rel(root, rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        z.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
        write!(z, r#"{{"schemaVersion":1,"id":"{id}","version":"1","description":"{extra}"}}"#).unwrap();
        z.finish().unwrap();
    }

    fn target(path: &str) -> TargetFile {
        TargetFile {
            path: path.into(),
            sha1: None,
            size: None,
            origin: PackFileOrigin::Override,
            optional: false,
            project: None,
        }
    }

    #[test]
    fn restores_content_and_keeps_what_is_the_users() {
        let dir = tempfile::tempdir().unwrap();
        let (game, staging) = (dir.path().join("game"), dir.path().join("staging"));
        for (rel, id) in [("mods/gone.jar", "gone"), ("mods/broken.jar", "broken"), ("mods/lib-1.jar", "lib")] {
            jar(&staging, rel, id, "pack");
        }
        write(&staging, "options.txt", b"pack");
        write(&staging, "config/a.cfg", b"pack");
        write(&staging, "config/missing.cfg", b"pack");
        write(&staging, "saves/w/level.dat", b"pack");
        write(&game, "mods/broken.jar", b"garbage");
        jar(&game, "mods/lib-2.jar", "lib", "updated by the user");
        jar(&game, "mods/mine.jar", "mine", "added by the user");
        write(&game, "options.txt", b"mine");
        write(&game, "config/a.cfg", b"mine");
        write(&game, "servers.dat", b"mine");

        let targets: Vec<TargetFile> = [
            "mods/gone.jar",
            "mods/broken.jar",
            "mods/lib-1.jar",
            "options.txt",
            "config/a.cfg",
            "config/missing.cfg",
            "saves/w/level.dat",
        ]
        .map(target)
        .into();
        let plan = plan_reinstall(&game, &targets, &staging).unwrap();
        apply_plan(&game, &plan, &staging, &dir.path().join("journal")).unwrap();

        for rel in ["mods/gone.jar", "mods/broken.jar", "mods/lib-1.jar", "mods/mine.jar"] {
            assert!(!mod_ids(&join_rel(&game, rel)).is_empty(), "{rel}");
        }
        assert!(!game.join("mods/lib-2.jar").exists(), "second copy of a pack mod");
        assert!(!game.join("saves").exists(), "worlds are never touched");
        for rel in ["options.txt", "config/a.cfg", "servers.dat"] {
            assert_eq!(std::fs::read(join_rel(&game, rel)).unwrap(), b"mine", "{rel}");
        }
        assert_eq!(std::fs::read(game.join("config/missing.cfg")).unwrap(), b"pack");
    }

    #[test]
    fn a_disabled_mod_stays_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let (game, staging) = (dir.path().join("game"), dir.path().join("staging"));
        jar(&staging, "mods/a.jar", "a", "pack");
        write(&game, "mods/a.jar.disabled", b"old");
        let plan = plan_reinstall(&game, &[target("mods/a.jar")], &staging).unwrap();
        apply_plan(&game, &plan, &staging, &dir.path().join("journal")).unwrap();
        assert!(!game.join("mods/a.jar").exists());
        assert!(!mod_ids(&game.join("mods/a.jar.disabled")).is_empty());
    }
}
