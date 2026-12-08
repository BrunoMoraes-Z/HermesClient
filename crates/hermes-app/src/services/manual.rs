//! Pending manual downloads ("Blocked mods", `docs/03-integrations.md` §5.2.3) and files dropped
//! onto an instance. Blocking domain helpers only; the observable state lives in
//! [`super::missing_files::MissingFiles`].
//!
//! - **Persistence:** CurseForge files whose author disabled third-party distribution and that were
//!   not found at install time are kept in `<instance>/.hermes/manual-downloads.json` (project, file
//!   name, size, SHA-1 / fingerprint, file page, destination), so the instance keeps asking for them
//!   across restarts.
//! - **Matching:** always by hash (SHA-1, else the CurseForge fingerprint) and size, never by name
//!   (`hermes_platforms::pack::manual`).
//! - **Watching:** [`DownloadsWatcher`] polls the Downloads folder (non-recursive, bounded): a file
//!   is hashed only once its size and modification time stayed the same across two polls (complete
//!   download), never while its name says it is still downloading (`.crdownload`, `.part`…), and a
//!   given (path, size, mtime) is hashed at most once.
//! - **Placing:** zip-slip-safe copy to the sanitized destination, then `hermes.lock` is updated
//!   with the CurseForge source and the entry leaves the pending list.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use hermes_core::{Localize, Message};
use hermes_instance::content::{ContentKind, ContentLock, ContentSource, LockEntry, hash_file};
use hermes_instance::scanner::{Severity, scan_resource_pack};
use hermes_platforms::pack::{
    FoundManual, PackLimits, SafeArchive, is_incomplete_download_name, match_manual_file, place_manual_download,
    sanitize_file_name, sanitize_rel_path,
};
use hermes_platforms::{ManualDownload, PlatformError};
use serde::{Deserialize, Serialize};

/// File name of the pending list inside `<instance>/.hermes/`.
pub const PENDING_FILE: &str = "manual-downloads.json";
/// Largest pending list read from disk.
pub const MAX_PENDING_BYTES: u64 = 1024 * 1024;
/// Most entries kept per instance.
pub const MAX_PENDING_ENTRIES: usize = 500;
/// Downloads folder poll interval while files are pending.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Largest file accepted by drag and drop or "Locate file…".
pub const MAX_DROPPED_BYTES: u64 = hermes_platforms::pack::manual::MAX_CANDIDATE_BYTES;
/// Most files looked at per poll.
pub const MAX_WATCHED_FILES: usize = hermes_platforms::pack::manual::MAX_SCANNED_FILES;
const SCHEMA_VERSION: u32 = 1;

fn default_true() -> bool {
    true
}

/// One file the user still has to download in the browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingFile {
    #[serde(flatten)]
    pub download: ManualDownload,
    /// Project name, when known (the file name is shown otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Required files block launching (with a "Launch anyway" escape hatch).
    #[serde(default = "default_true")]
    pub required: bool,
}

impl PendingFile {
    pub fn new(download: ManualDownload, title: Option<String>, required: bool) -> Self {
        Self { download, title, required }
    }

    /// Sanitized destination relative to the game dir (`mods/x.jar`).
    pub fn dest_rel(&self) -> &str {
        self.download.dest_rel.as_deref().unwrap_or_default()
    }

    /// Target folder (`mods`, `resourcepacks`, `shaderpacks`, …).
    pub fn folder(&self) -> &str {
        self.dest_rel().split('/').next().unwrap_or_default()
    }

    /// Content kind of the target folder (`None` for other folders such as `saves`).
    pub fn content_kind(&self) -> Option<ContentKind> {
        ContentKind::ALL.into_iter().find(|k| k.folder() == self.folder())
    }

    /// Display name: the project title, else the file name.
    pub fn display_name(&self) -> &str {
        self.title.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(&self.download.file_name)
    }

    fn key(&self) -> String {
        self.dest_rel().to_lowercase()
    }

    /// Validates an entry read from disk or produced by a platform (untrusted input): the
    /// destination must be a safe relative path, the page an `https` URL and at least one hash
    /// must be known.
    fn validated(mut self) -> Option<Self> {
        let rel = sanitize_rel_path(self.download.dest_rel.as_deref()?).ok()?;
        if !rel.contains('/') || !self.download.page_url.starts_with("https://") {
            return None;
        }
        if self.download.hashes.sha1.is_none() && self.download.hashes.murmur2.is_none() {
            return None;
        }
        self.download.dest_rel = Some(rel);
        Some(self)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PendingDoc {
    schema_version: u32,
    #[serde(default)]
    files: Vec<PendingFile>,
}

/// `<instance>/.hermes/manual-downloads.json`.
pub fn pending_path(instance_dir: &Path) -> PathBuf {
    instance_dir.join(".hermes").join(PENDING_FILE)
}

/// Reads the pending list. A missing, oversized or unreadable file is an empty list (logged);
/// invalid entries are dropped.
pub fn load_pending(instance_dir: &Path) -> Vec<PendingFile> {
    let path = pending_path(instance_dir);
    let Ok(meta) = std::fs::metadata(&path) else { return Vec::new() };
    if meta.len() > MAX_PENDING_BYTES {
        tracing::warn!("{} is too large; ignored", path.display());
        return Vec::new();
    }
    let doc: PendingDoc = match std::fs::read(&path)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!("could not read {}: {e}", path.display());
            return Vec::new();
        }
    };
    let mut seen = HashSet::new();
    doc.files
        .into_iter()
        .filter_map(PendingFile::validated)
        .filter(|f| seen.insert(f.key()))
        .take(MAX_PENDING_ENTRIES)
        .collect()
}

/// Writes the pending list (atomically); an empty list removes the file.
pub fn save_pending(instance_dir: &Path, files: &[PendingFile]) -> std::io::Result<()> {
    let path = pending_path(instance_dir);
    if files.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let doc = PendingDoc { schema_version: SCHEMA_VERSION, files: files.to_vec() };
    let bytes = serde_json::to_vec_pretty(&doc).map_err(std::io::Error::other)?;
    hermes_store::write_atomic(&path, &bytes).map_err(std::io::Error::other)
}

/// Adds files to the instance's pending list (an entry with the same destination is replaced).
/// Returns the new list.
pub fn add_pending(instance_dir: &Path, new: Vec<PendingFile>) -> std::io::Result<Vec<PendingFile>> {
    let mut list = load_pending(instance_dir);
    for f in new.into_iter().filter_map(PendingFile::validated) {
        match list.iter().position(|x| x.key() == f.key()) {
            Some(i) => list[i] = f,
            None if list.len() < MAX_PENDING_ENTRIES => list.push(f),
            None => tracing::warn!("too many pending manual downloads; {} not recorded", f.download.file_name),
        }
    }
    save_pending(instance_dir, &list)?;
    Ok(list)
}

/// Removes the entry with the same destination as `file`. Returns the new list.
pub fn remove_pending(instance_dir: &Path, file: &PendingFile) -> std::io::Result<Vec<PendingFile>> {
    let mut list = load_pending(instance_dir);
    list.retain(|x| x.key() != file.key());
    save_pending(instance_dir, &list)?;
    Ok(list)
}

/// Drops entries whose destination already holds the expected file (placed by other means, e.g.
/// copied by hand). Saves the list when it changed. Returns the remaining entries.
pub fn prune_present(instance_dir: &Path, list: Vec<PendingFile>) -> Vec<PendingFile> {
    let game_dir = instance_dir.join(hermes_instance::repo::GAME_DIR);
    let before = list.len();
    let remaining: Vec<PendingFile> = list
        .into_iter()
        .filter(|f| {
            let dest = hermes_platforms::pack::join_rel(&game_dir, f.dest_rel());
            match_manual_file(&dest, std::slice::from_ref(&f.download)).is_none()
        })
        .collect();
    if remaining.len() != before
        && let Err(e) = save_pending(instance_dir, &remaining)
    {
        tracing::warn!("could not save the pending manual downloads: {e}");
    }
    remaining
}

#[derive(Debug, thiserror::Error)]
pub enum ManualError {
    #[error(transparent)]
    Instance(#[from] hermes_instance::InstanceError),
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error("{0} does not match any file this instance is waiting for")]
    Mismatch(String),
    #[error("{0} is too large")]
    TooLarge(String),
    #[error("{0} is not a regular file")]
    NotAFile(String),
    #[error("could not save the pending list: {0}")]
    Io(#[from] std::io::Error),
}

impl Localize for ManualError {
    fn message(&self) -> Message {
        match self {
            Self::Instance(e) => e.message(),
            Self::Platform(e) => e.message(),
            Self::Mismatch(f) => Message::new("missing-error-mismatch").arg("file", f.as_str()),
            Self::TooLarge(f) => Message::new("missing-error-too-large").arg("file", f.as_str()),
            Self::NotAFile(f) => Message::new("missing-error-not-a-file").arg("file", f.as_str()),
            Self::Io(_) => Message::new("missing-error-io"),
        }
    }
}

fn display_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// Copies a verified file into place, records it in `hermes.lock` (CurseForge source) and removes
/// it from the pending list. `found` must already match `file` (see [`match_manual_file`]); the
/// destination comes from the sanitized pending entry. Returns the destination.
pub fn resolve_with_file(instance_dir: &Path, file: &PendingFile, found: &Path) -> Result<PathBuf, ManualError> {
    hermes_instance::lock::ensure_not_running(instance_dir)?;
    let game_dir = instance_dir.join(hermes_instance::repo::GAME_DIR);
    let dest = place_manual_download(&game_dir, &file.download, found).map_err(PlatformError::Pack)?;
    if let Some(kind) = file.content_kind() {
        let h = hash_file(&dest)?;
        let source = match (file.download.project_id.parse(), file.download.file_id.parse()) {
            (Ok(project_id), Ok(file_id)) => ContentSource::Curseforge { project_id, file_id },
            _ => ContentSource::Local,
        };
        let mut lock = ContentLock::load(instance_dir).unwrap_or_default();
        lock.upsert(LockEntry {
            kind,
            path: file.dest_rel().to_owned(),
            sha1: h.sha1,
            sha512: h.sha512,
            size: h.size,
            source,
            enabled: true,
            env: None,
        });
        lock.save(instance_dir)?;
    }
    remove_pending(instance_dir, file)?;
    Ok(dest)
}

/// "Locate file…": verifies `path` against the instance's pending files (preferring `preferred`)
/// and places it. Returns the index of the resolved entry and its destination.
pub fn locate(
    instance_dir: &Path,
    pending: &[PendingFile],
    preferred: usize,
    path: &Path,
) -> Result<(usize, PathBuf), ManualError> {
    let name = display_name(path);
    let meta = std::fs::symlink_metadata(path).map_err(|_| ManualError::NotAFile(name.clone()))?;
    if !meta.file_type().is_file() {
        return Err(ManualError::NotAFile(name));
    }
    if meta.len() > MAX_DROPPED_BYTES {
        return Err(ManualError::TooLarge(name));
    }
    let mut order: Vec<usize> = (0..pending.len()).collect();
    if preferred < pending.len() {
        order.retain(|i| *i != preferred);
        order.insert(0, preferred);
    }
    let downloads: Vec<ManualDownload> = order.iter().map(|i| pending[*i].download.clone()).collect();
    let hit = match_manual_file(path, &downloads).ok_or(ManualError::Mismatch(name))?;
    let index = order[hit];
    let dest = resolve_with_file(instance_dir, &pending[index], path)?;
    Ok((index, dest))
}

/// Size + modification time of a file seen in a watched folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

/// Polling watcher of the Downloads folder (see the module docs). Keep one instance alive between
/// polls: it remembers what it saw and what it already hashed.
#[derive(Debug, Default)]
pub struct DownloadsWatcher {
    seen: HashMap<PathBuf, Stamp>,
    checked: HashSet<(PathBuf, Stamp)>,
    /// Files hashed so far (diagnostics and tests).
    pub hashed: usize,
}

impl DownloadsWatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lets a file be hashed again (its placement failed and should be retried).
    pub fn forget(&mut self, path: &Path) {
        self.checked.retain(|(p, _)| p != path);
    }

    /// One poll: returns the pending files (indexes into `pending`) found complete in `folders`.
    pub fn poll(&mut self, folders: &[PathBuf], pending: &[ManualDownload]) -> Vec<FoundManual> {
        let mut now: HashMap<PathBuf, Stamp> = HashMap::new();
        let mut found: Vec<FoundManual> = Vec::new();
        for folder in folders {
            let Ok(entries) = std::fs::read_dir(folder) else { continue };
            for entry in entries.flatten().take(MAX_WATCHED_FILES) {
                // `file_type` does not follow symlinks.
                if !entry.file_type().is_ok_and(|t| t.is_file()) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_incomplete_download_name(&name) {
                    continue;
                }
                let Ok(meta) = entry.metadata() else { continue };
                if meta.len() == 0 || meta.len() > MAX_DROPPED_BYTES {
                    continue;
                }
                let path = entry.path();
                let stamp = Stamp { len: meta.len(), modified: meta.modified().ok() };
                now.insert(path.clone(), stamp);
                // Complete = unchanged since the previous poll.
                if self.seen.get(&path) != Some(&stamp) || self.checked.contains(&(path.clone(), stamp)) {
                    continue;
                }
                let open: Vec<usize> = (0..pending.len())
                    .filter(|i| !found.iter().any(|f| f.index == *i))
                    .filter(|i| pending[*i].size.is_none_or(|s| s == stamp.len))
                    .collect();
                if open.is_empty() {
                    continue;
                }
                self.checked.insert((path.clone(), stamp));
                self.hashed += 1;
                let subset: Vec<ManualDownload> = open.iter().map(|i| pending[*i].clone()).collect();
                if let Some(hit) = match_manual_file(&path, &subset) {
                    found.push(FoundManual { index: open[hit], path });
                }
            }
        }
        self.checked.retain(|(p, s)| now.get(p) == Some(s));
        self.seen = now;
        found
    }
}

/// Overrides the watched Downloads folder (end-to-end checks and screenshots).
pub const DOWNLOADS_DIR_ENV: &str = "HERMES_DOWNLOADS_DIR";

/// The user's Downloads folder(s): the OS known folder, else `~/Downloads`
/// (`HERMES_DOWNLOADS_DIR` replaces both).
pub fn downloads_dirs() -> Vec<PathBuf> {
    if let Some(d) = std::env::var_os(DOWNLOADS_DIR_ENV).filter(|v| !v.is_empty()) {
        return vec![PathBuf::from(d)].into_iter().filter(|p| p.is_dir()).collect();
    }
    let mut out: Vec<PathBuf> = Vec::new();
    if let Some(d) = directories::UserDirs::new().and_then(|u| u.download_dir().map(Path::to_path_buf)) {
        out.push(d);
    }
    for home in ["USERPROFILE", "HOME"].iter().filter_map(std::env::var_os) {
        let d = PathBuf::from(home).join("Downloads");
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out.retain(|p| p.is_dir());
    out.truncate(2);
    out
}

/// What a dropped archive is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DroppedKind {
    Content(ContentKind),
    /// `.mrpack`, CurseForge pack zip or Prism/MultiMC export: opens the import flow.
    Modpack,
    /// Data packs belong to a world (Worlds tab).
    DataPack,
    Unknown,
    /// The zip failed validation (zip-slip, symlinks, limits) or could not be read.
    Unsafe,
}

/// Classifies a dropped `.jar` / `.zip` / `.mrpack` by its contents (zip validated first).
pub fn classify(path: &Path) -> DroppedKind {
    let lower = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if lower.ends_with(".mrpack") {
        return DroppedKind::Modpack;
    }
    if lower.ends_with(".jar") || lower.ends_with(".litemod") {
        return DroppedKind::Content(ContentKind::Mod);
    }
    if !lower.ends_with(".zip") {
        return DroppedKind::Unknown;
    }
    let Ok(file) = File::open(path) else { return DroppedKind::Unsafe };
    let Ok(archive) = SafeArchive::open(BufReader::new(file), PackLimits::default()) else {
        return DroppedKind::Unsafe;
    };
    if archive.detect_format().is_ok() {
        return DroppedKind::Modpack;
    }
    let names: Vec<&str> = archive.file_names().collect();
    let has = |n: &str| names.iter().any(|x| x.eq_ignore_ascii_case(n));
    let under = |p: &str| names.iter().any(|x| x.to_ascii_lowercase().starts_with(p));
    if names.iter().any(|n| n.ends_with("instance.cfg") || n.ends_with("mmc-pack.json")) {
        return DroppedKind::Modpack;
    }
    if [
        "fabric.mod.json",
        "quilt.mod.json",
        "META-INF/mods.toml",
        "META-INF/neoforge.mods.toml",
        "mcmod.info",
        "litemod.json",
    ]
    .iter()
    .any(|n| has(n))
    {
        return DroppedKind::Content(ContentKind::Mod);
    }
    if under("shaders/") {
        return DroppedKind::Content(ContentKind::ShaderPack);
    }
    if has("pack.mcmeta") {
        if !under("assets/") && under("data/") {
            return DroppedKind::DataPack;
        }
        return DroppedKind::Content(ContentKind::ResourcePack);
    }
    DroppedKind::Unknown
}

/// Result of one dropped file.
#[derive(Debug, Clone, PartialEq)]
pub enum DropOutcome {
    /// Matched a pending manual download (by hash) and was placed.
    Manual { file_name: String },
    /// Copied into `<folder>/` as new content.
    Added { kind: ContentKind, file_name: String },
    /// The same file is already installed.
    AlreadyPresent { file_name: String },
    /// A modpack: hand it to the import flow.
    Import(PathBuf),
    /// Refused, with a localized reason.
    Rejected { file_name: String, reason: Message },
}

/// Handles one file dropped onto an instance: pending manual downloads first (hash), then new
/// content (validated zip, resource/shader pack scanner, sanitized name, no overwrite).
pub fn handle_dropped(instance_dir: &Path, pending: &[PendingFile], path: &Path) -> DropOutcome {
    let file_name = display_name(path);
    let reject = |reason: Message| DropOutcome::Rejected { file_name: file_name.clone(), reason };
    let Ok(meta) = std::fs::symlink_metadata(path) else { return reject(Message::new("missing-drop-unreadable")) };
    if !meta.file_type().is_file() {
        return reject(Message::new("missing-drop-not-a-file"));
    }
    if meta.len() > MAX_DROPPED_BYTES {
        return reject(Message::new("missing-error-too-large").arg("file", file_name.as_str()));
    }
    let downloads: Vec<ManualDownload> = pending.iter().map(|p| p.download.clone()).collect();
    if let Some(i) = match_manual_file(path, &downloads) {
        return match resolve_with_file(instance_dir, &pending[i], path) {
            Ok(_) => DropOutcome::Manual { file_name: pending[i].download.file_name.clone() },
            Err(e) => reject(e.message()),
        };
    }
    let kind = match classify(path) {
        DroppedKind::Content(k) => k,
        DroppedKind::Modpack => return DropOutcome::Import(path.to_path_buf()),
        DroppedKind::DataPack => return reject(Message::new("missing-drop-datapack")),
        DroppedKind::Unsafe => return reject(Message::new("missing-drop-unsafe")),
        DroppedKind::Unknown => return reject(Message::new("missing-drop-unknown")),
    };
    if let Err(e) = hermes_instance::lock::ensure_not_running(instance_dir) {
        return reject(e.message());
    }
    if matches!(kind, ContentKind::ResourcePack | ContentKind::ShaderPack) {
        match scan_resource_pack(path) {
            Ok(report) if report.max_severity().is_some_and(|s| s >= Severity::High) => {
                let worst = report.findings.iter().max_by_key(|f| f.severity).map(Localize::message);
                return reject(worst.unwrap_or_else(|| Message::new("missing-drop-unsafe")));
            }
            Ok(_) => {}
            Err(e) => return reject(e.message()),
        }
    }
    let Ok(name) = sanitize_file_name(&file_name) else { return reject(Message::new("missing-drop-bad-name")) };
    let folder = instance_dir.join(hermes_instance::repo::GAME_DIR).join(kind.folder());
    let dest = folder.join(&name);
    let disabled = folder.join(format!("{name}{}", hermes_instance::content::DISABLED_SUFFIX));
    for existing in [&dest, &disabled] {
        if existing.exists() {
            let same = matches!((hash_file(existing), hash_file(path)), (Ok(a), Ok(b)) if a.sha1 == b.sha1);
            return if same {
                DropOutcome::AlreadyPresent { file_name: name }
            } else {
                reject(Message::new("missing-drop-exists").arg("file", name.as_str()))
            };
        }
    }
    let copy = || -> std::io::Result<()> {
        std::fs::create_dir_all(&folder)?;
        let tmp = folder.join(format!(".{name}.hermes-tmp"));
        std::fs::copy(path, &tmp)?;
        std::fs::rename(&tmp, &dest).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    };
    match copy() {
        Ok(()) => DropOutcome::Added { kind, file_name: name },
        Err(e) => {
            tracing::warn!("could not add {}: {e}", path.display());
            reject(Message::new("missing-error-io"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermes_platforms::{FileHashes, Platform};
    use std::io::Write as _;

    fn pending(name: &str, data: &[u8], dest: &str) -> PendingFile {
        let h = FileHashes::compute(data);
        PendingFile::new(
            ManualDownload {
                platform: Platform::CurseForge,
                page_url: format!("https://www.curseforge.com/minecraft/mc-mods/x/download/{name}"),
                file_name: name.into(),
                project_id: "238222".into(),
                file_id: "5101366".into(),
                size: Some(data.len() as u64),
                hashes: FileHashes { sha1: h.sha1, murmur2: h.murmur2, ..FileHashes::default() },
                dest_rel: Some(dest.into()),
            },
            Some("Project".into()),
            true,
        )
    }

    fn instance() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".minecraft")).unwrap();
        d
    }

    fn zip(path: &Path, files: &[(&str, &[u8])]) {
        let mut z = zip::ZipWriter::new(File::create(path).unwrap());
        for (n, b) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn pending_list_round_trips_and_validates() {
        let d = instance();
        assert!(load_pending(d.path()).is_empty());
        let a = pending("a.jar", b"alpha", "mods/a.jar");
        let mut evil = pending("e.jar", b"evil", "../e.jar");
        let list = add_pending(d.path(), vec![a.clone(), evil.clone()]).unwrap();
        assert_eq!(list, vec![a.clone()], "unsafe destinations are dropped");
        evil.download.dest_rel = Some("mods/e.jar".into());
        evil.download.page_url = "javascript:alert(1)".into();
        assert_eq!(add_pending(d.path(), vec![evil]).unwrap().len(), 1, "only https pages");
        // Same destination replaces.
        let mut a2 = a.clone();
        a2.title = Some("Renamed".into());
        assert_eq!(add_pending(d.path(), vec![a2]).unwrap()[0].title.as_deref(), Some("Renamed"));
        let raw = std::fs::read_to_string(pending_path(d.path())).unwrap();
        assert!(raw.contains("\"schema_version\": 1") && raw.contains("\"sha1\""), "{raw}");
        // Removing the last entry deletes the file.
        remove_pending(d.path(), &a).unwrap();
        assert!(!pending_path(d.path()).exists());
        // Garbage on disk is an empty list, not an error.
        std::fs::create_dir_all(d.path().join(".hermes")).unwrap();
        std::fs::write(pending_path(d.path()), b"{not json").unwrap();
        assert!(load_pending(d.path()).is_empty());
    }

    #[test]
    fn resolving_places_the_file_and_updates_the_lock() {
        let d = instance();
        let a = pending("a.jar", b"alpha bytes", "mods/a.jar");
        let b = pending("b.zip", b"bravo bytes", "resourcepacks/b.zip");
        add_pending(d.path(), vec![a.clone(), b.clone()]).unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let wrong = downloads.path().join("a.jar");
        std::fs::write(&wrong, b"alpha byteZ").unwrap();
        let list = load_pending(d.path());
        assert!(matches!(locate(d.path(), &list, 0, &wrong), Err(ManualError::Mismatch(_))));
        // The right bytes under another name, located on the wrong row: matched by hash anyway.
        let right = downloads.path().join("renamed (1).zip");
        std::fs::write(&right, b"bravo bytes").unwrap();
        let (index, dest) = locate(d.path(), &list, 0, &right).unwrap();
        assert_eq!(index, 1);
        assert_eq!(dest, d.path().join(".minecraft").join("resourcepacks").join("b.zip"));
        let lock = ContentLock::load(d.path()).unwrap();
        let e = lock.get("resourcepacks/b.zip").unwrap();
        assert_eq!(e.kind, ContentKind::ResourcePack);
        assert_eq!(e.source, ContentSource::Curseforge { project_id: 238_222, file_id: 5_101_366 });
        assert_eq!(load_pending(d.path()), vec![a]);
    }

    #[test]
    fn prune_drops_files_already_in_place() {
        let d = instance();
        let a = pending("a.jar", b"alpha", "mods/a.jar");
        let b = pending("b.jar", b"bravo", "mods/b.jar");
        add_pending(d.path(), vec![a.clone(), b]).unwrap();
        std::fs::create_dir_all(d.path().join(".minecraft/mods")).unwrap();
        std::fs::write(d.path().join(".minecraft/mods/b.jar"), b"bravo").unwrap();
        // Wrong bytes at a's destination do not count.
        std::fs::write(d.path().join(".minecraft/mods/a.jar"), b"alphX").unwrap();
        let left = prune_present(d.path(), load_pending(d.path()));
        assert_eq!(left, vec![a.clone()]);
        assert_eq!(load_pending(d.path()), vec![a]);
    }

    #[test]
    fn watcher_waits_for_complete_files_and_ignores_partial_downloads() {
        let dl = tempfile::tempdir().unwrap();
        let folders = vec![dl.path().to_path_buf()];
        let target = pending("mod.jar", b"the real mod bytes", "mods/mod.jar");
        let want = vec![target.download.clone()];
        let mut w = DownloadsWatcher::new();
        // A browser temp file with the right bytes is never considered.
        std::fs::write(dl.path().join("mod.jar.crdownload"), b"the real mod bytes").unwrap();
        // The final file appears; first poll only records it.
        let partial = dl.path().join("mod (1).jar");
        std::fs::write(&partial, b"the real mod").unwrap();
        assert!(w.poll(&folders, &want).is_empty());
        // Still growing: size changed since the last poll.
        std::fs::write(&partial, b"the real mod bytes").unwrap();
        assert!(w.poll(&folders, &want).is_empty());
        assert_eq!(w.hashed, 0, "nothing hashed while the size changes");
        // Stable now: matched by hash.
        let found = w.poll(&folders, &want);
        assert_eq!(found, vec![FoundManual { index: 0, path: partial.clone() }]);
        // Unrelated files of another size are never hashed; the same stamp is not hashed twice.
        std::fs::write(dl.path().join("other.zip"), b"x").unwrap();
        let before = w.hashed;
        w.poll(&folders, &want);
        w.poll(&folders, &want);
        assert_eq!(w.hashed, before);
        assert!(w.poll(&folders, &want).is_empty(), "an already checked stamp is skipped");
        w.forget(&partial);
        assert_eq!(w.poll(&folders, &want).len(), 1, "forgotten files are checked again");
    }

    #[test]
    fn watcher_rejects_same_size_wrong_bytes() {
        let dl = tempfile::tempdir().unwrap();
        let folders = vec![dl.path().to_path_buf()];
        let target = pending("mod.jar", b"abcdef", "mods/mod.jar");
        std::fs::write(dl.path().join("mod.jar"), b"abcdeX").unwrap();
        let mut w = DownloadsWatcher::new();
        w.poll(&folders, std::slice::from_ref(&target.download));
        assert!(w.poll(&folders, std::slice::from_ref(&target.download)).is_empty());
        assert_eq!(w.hashed, 1);
    }

    #[test]
    fn classifies_dropped_archives() {
        let d = tempfile::tempdir().unwrap();
        let p = |n: &str| d.path().join(n);
        zip(&p("rp.zip"), &[("pack.mcmeta", b"{}"), ("assets/minecraft/textures/a.png", b"x")]);
        zip(&p("dp.zip"), &[("pack.mcmeta", b"{}"), ("data/x/functions/a.mcfunction", b"x")]);
        zip(&p("sh.zip"), &[("shaders/final.fsh", b"x")]);
        zip(&p("forge.zip"), &[("mcmod.info", b"[]")]);
        zip(&p("pack.zip"), &[("modrinth.index.json", b"{}")]);
        zip(&p("evil.zip"), &[("../evil.txt", b"x")]);
        zip(&p("misc.zip"), &[("readme.txt", b"x")]);
        std::fs::write(p("a.jar"), b"jar").unwrap();
        assert_eq!(classify(&p("rp.zip")), DroppedKind::Content(ContentKind::ResourcePack));
        assert_eq!(classify(&p("dp.zip")), DroppedKind::DataPack);
        assert_eq!(classify(&p("sh.zip")), DroppedKind::Content(ContentKind::ShaderPack));
        assert_eq!(classify(&p("forge.zip")), DroppedKind::Content(ContentKind::Mod));
        assert_eq!(classify(&p("pack.zip")), DroppedKind::Modpack);
        assert_eq!(classify(&p("x.mrpack")), DroppedKind::Modpack);
        assert_eq!(classify(&p("evil.zip")), DroppedKind::Unsafe);
        assert_eq!(classify(&p("misc.zip")), DroppedKind::Unknown);
        assert_eq!(classify(&p("a.jar")), DroppedKind::Content(ContentKind::Mod));
    }

    #[test]
    fn dropped_files_resolve_pending_first_then_become_content() {
        let d = instance();
        let src = tempfile::tempdir().unwrap();
        let blocked = pending("blocked.jar", b"blocked jar bytes", "mods/blocked-1.0.jar");
        add_pending(d.path(), vec![blocked]).unwrap();
        let list = load_pending(d.path());
        let dropped = src.path().join("whatever.jar");
        std::fs::write(&dropped, b"blocked jar bytes").unwrap();
        assert_eq!(handle_dropped(d.path(), &list, &dropped), DropOutcome::Manual { file_name: "blocked.jar".into() });
        assert!(d.path().join(".minecraft/mods/blocked-1.0.jar").is_file());
        assert!(load_pending(d.path()).is_empty());

        let other = src.path().join("sodium.jar");
        std::fs::write(&other, b"sodium").unwrap();
        assert_eq!(
            handle_dropped(d.path(), &[], &other),
            DropOutcome::Added { kind: ContentKind::Mod, file_name: "sodium.jar".into() }
        );
        assert_eq!(
            handle_dropped(d.path(), &[], &other),
            DropOutcome::AlreadyPresent { file_name: "sodium.jar".into() }
        );
        std::fs::write(&other, b"sodium v2").unwrap();
        assert!(matches!(handle_dropped(d.path(), &[], &other), DropOutcome::Rejected { .. }), "never overwrites");

        let rp = src.path().join("Faithful.zip");
        zip(&rp, &[("pack.mcmeta", b"{}"), ("assets/minecraft/textures/a.png", b"x")]);
        assert_eq!(
            handle_dropped(d.path(), &[], &rp),
            DropOutcome::Added { kind: ContentKind::ResourcePack, file_name: "Faithful.zip".into() }
        );
        let bad = src.path().join("bad.zip");
        zip(&bad, &[("pack.mcmeta", b"{}"), ("assets/x/run.exe", b"MZ...")]);
        assert!(
            matches!(handle_dropped(d.path(), &[], &bad), DropOutcome::Rejected { .. }),
            "scanner blocks executables"
        );
        assert!(!d.path().join(".minecraft/resourcepacks/bad.zip").exists());
        let mr = src.path().join("pack.mrpack");
        std::fs::write(&mr, b"x").unwrap();
        assert_eq!(handle_dropped(d.path(), &[], &mr), DropOutcome::Import(mr.clone()));
        assert!(matches!(handle_dropped(d.path(), &[], src.path()), DropOutcome::Rejected { .. }));
    }
}
