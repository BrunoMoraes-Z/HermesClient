//! Worlds of an instance (`<gameDir>/saves/<world>/`) and their data packs
//! (`docs/04-java-and-instances.md` §6.3).
//!
//! - Listing reads `level.dat` (GZIP NBT): `Data.LevelName`, `Data.LastPlayed` (ms since the
//!   epoch), `Data.GameType`, `Data.hardcore`, `Data.Version.Name`, plus the folder size and
//!   `icon.png`.
//! - Backups are zips in `<instance>/.hermes/backups/` named `<folder>-<UTC stamp>.zip` holding the
//!   world under its folder name, rotated per world. Restoring never overwrites: it extracts into
//!   a free folder name (zip-slip safe, bounded sizes).
//! - Data packs: zips or folders in `<world>/datapacks/`. Enabling/disabling edits the
//!   `Data.DataPacks.Enabled`/`Disabled` lists of `level.dat` (what the game's own data pack screen
//!   does); the previous file is kept as `level.dat_old`, like the game.
//!
//! Synchronous: call from a blocking task. Every write is refused while the caller says the game
//! runs (checked by the app through the instance lock).

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};

use time::OffsetDateTime;

use crate::error::{InstanceError, Result, io_err};
use crate::fsutil::{CopyMode, Trash, copy_tree};
use crate::nbt::{self, NbtRoot};

pub const SAVES_DIR: &str = "saves";
pub const LEVEL_DAT: &str = "level.dat";
pub const DATAPACKS_DIR: &str = "datapacks";
/// Backups kept per world by [`backup_world`].
pub const DEFAULT_BACKUPS_KEPT: usize = 10;
/// Limits when restoring a backup (untrusted zip).
pub const MAX_RESTORE_ENTRIES: usize = 200_000;
pub const MAX_RESTORE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// `level.dat` larger than this is not read.
const MAX_LEVEL_DAT: u64 = 16 * 1024 * 1024;

/// Game mode stored in `level.dat` (`GameType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMode {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

impl GameMode {
    pub fn from_id(id: i64) -> Option<Self> {
        match id {
            0 => Some(Self::Survival),
            1 => Some(Self::Creative),
            2 => Some(Self::Adventure),
            3 => Some(Self::Spectator),
            _ => None,
        }
    }
}

/// A world folder.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldInfo {
    /// Folder name under `saves/`.
    pub folder: String,
    pub path: PathBuf,
    /// `LevelName` (falls back to the folder name).
    pub name: String,
    pub game_mode: Option<GameMode>,
    pub hardcore: bool,
    /// `LastPlayed`, milliseconds since the Unix epoch.
    pub last_played_ms: Option<i64>,
    /// `Version.Name` (absent before 1.9).
    pub version: Option<String>,
    pub size_bytes: u64,
    /// `icon.png`, when present.
    pub icon: Option<PathBuf>,
    /// `level.dat` could not be read (the world is still listed).
    pub damaged: bool,
}

fn read_level(world: &Path) -> Result<NbtRoot> {
    let path = world.join(LEVEL_DAT);
    let meta = std::fs::metadata(&path).map_err(io_err(&path))?;
    if meta.len() > MAX_LEVEL_DAT {
        return Err(InstanceError::LimitExceeded(format!("{} is larger than {MAX_LEVEL_DAT} bytes", path.display())));
    }
    let bytes = std::fs::read(&path).map_err(io_err(&path))?;
    nbt::read_auto(&bytes)
}

/// Total size of a folder (symlinks not followed).
pub fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                total += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    total
}

/// Fields read from `level.dat` (shared by the full and the lightweight listings).
#[derive(Debug, Default)]
struct LevelFields {
    name: Option<String>,
    game_mode: Option<GameMode>,
    hardcore: bool,
    last_played_ms: Option<i64>,
    version: Option<String>,
}

/// Reads the listing fields of `<world>/level.dat`; `None` when it cannot be read.
fn read_level_fields(world: &Path) -> Option<LevelFields> {
    match read_level(world) {
        Ok(root) => {
            let data = root.compound.get_compound("Data").unwrap_or(&root.compound);
            Some(LevelFields {
                name: data.get_str("LevelName").map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned),
                game_mode: data.get_i64("GameType").and_then(GameMode::from_id),
                hardcore: data.get_i64("hardcore").is_some_and(|h| h != 0),
                last_played_ms: data.get_i64("LastPlayed").filter(|v| *v > 0),
                version: data.get_compound("Version").and_then(|v| v.get_str("Name")).map(str::to_owned),
            })
        }
        Err(e) => {
            tracing::debug!(world = %world.display(), error = %e, "unreadable level.dat");
            None
        }
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Reads one world folder.
pub fn read_world(path: &Path) -> WorldInfo {
    let folder = folder_name(path);
    let icon = Some(path.join("icon.png")).filter(|p| p.is_file());
    let size_bytes = dir_size(path);
    let level = read_level_fields(path);
    let damaged = level.is_none();
    let level = level.unwrap_or_default();
    WorldInfo {
        name: level.name.unwrap_or_else(|| folder.clone()),
        folder,
        path: path.to_owned(),
        game_mode: level.game_mode,
        hardcore: level.hardcore,
        last_played_ms: level.last_played_ms,
        version: level.version,
        size_bytes,
        icon,
        damaged,
    }
}

/// World folders of a game directory (folders under `saves/` holding a `level.dat`). A missing
/// `saves/` is an empty list.
fn world_dirs(game_dir: &Path) -> Result<Vec<PathBuf>> {
    let saves = game_dir.join(SAVES_DIR);
    let rd = match std::fs::read_dir(&saves) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_err(&saves)(e)),
    };
    Ok(rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .filter(|p| p.join(LEVEL_DAT).is_file())
        .collect())
}

/// Most recently played first, then by name.
fn newest_first(a: (Option<i64>, &str), b: (Option<i64>, &str)) -> std::cmp::Ordering {
    b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
}

/// Worlds of a game directory, most recently played first. A missing `saves/` is an empty list.
pub fn list_worlds(game_dir: &Path) -> Result<Vec<WorldInfo>> {
    let mut out: Vec<WorldInfo> = world_dirs(game_dir)?.iter().map(|p| read_world(p)).collect();
    out.sort_by(|a, b| newest_first((a.last_played_ms, &a.name), (b.last_played_ms, &b.name)));
    Ok(out)
}

/// A world as listed by [`list_world_summaries`]: only what a "join world" menu needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldSummary {
    /// Folder name under `saves/` (what the game's quick play option expects).
    pub folder: String,
    /// `LevelName` (falls back to the folder name).
    pub name: String,
    /// `LastPlayed`, milliseconds since the Unix epoch.
    pub last_played_ms: Option<i64>,
    /// `level.dat` could not be read.
    pub damaged: bool,
}

impl From<&WorldInfo> for WorldSummary {
    fn from(w: &WorldInfo) -> Self {
        Self { folder: w.folder.clone(), name: w.name.clone(), last_played_ms: w.last_played_ms, damaged: w.damaged }
    }
}

/// Lightweight [`list_worlds`]: reads `level.dat` only (no folder sizes, no icons), most recently
/// played first. A missing `saves/` is an empty list.
pub fn list_world_summaries(game_dir: &Path) -> Result<Vec<WorldSummary>> {
    let mut out: Vec<WorldSummary> = world_dirs(game_dir)?
        .iter()
        .map(|path| {
            let folder = folder_name(path);
            match read_level_fields(path) {
                Some(level) => WorldSummary {
                    name: level.name.unwrap_or_else(|| folder.clone()),
                    folder,
                    last_played_ms: level.last_played_ms,
                    damaged: false,
                },
                None => WorldSummary { name: folder.clone(), folder, last_played_ms: None, damaged: true },
            }
        })
        .collect();
    out.sort_by(|a, b| newest_first((a.last_played_ms, &a.name), (b.last_played_ms, &b.name)));
    Ok(out)
}

/// Whether a Minecraft version can open a singleplayer world straight from the launcher
/// (`--quickPlaySingleplayer`, added in snapshot 23w14a / release 1.20).
///
/// The launch pipeline only passes the option when the version JSON declares the
/// `is_quick_play_singleplayer` feature, and older games ignore it silently (they open the title
/// screen). This answers from the version id alone, conservatively: releases, pre-releases and
/// release candidates from 1.20 on, weekly snapshots from 23w14a on; anything else (old alphas and
/// betas, April Fools versions, unknown ids) is `false`.
pub fn supports_quick_play_singleplayer(mc_version: &str) -> bool {
    let v = mc_version.trim();
    if let Some((yy, ww, suffix)) = weekly_snapshot(v) {
        return suffix.len() == 1 && (yy, ww) >= (23, 14);
    }
    // `1.20.1`, `1.20-pre1`, `1.20-rc1`, `1.20 Pre-release 1`, `26.1`, `26.1-snapshot-1`.
    let base = v.split(['-', ' ']).next().unwrap_or_default();
    let nums: Option<Vec<u32>> = base.split('.').map(|p| p.parse().ok()).collect();
    match nums.as_deref() {
        Some([major, minor, ..]) => (*major, *minor) >= (1, 20),
        _ => false,
    }
}

/// `YYwWWx` → `(YY, WW, "x")`.
fn weekly_snapshot(v: &str) -> Option<(u32, u32, &str)> {
    let (yy, rest) = v.split_once('w')?;
    if yy.len() != 2 || rest.len() < 3 {
        return None;
    }
    let (ww, suffix) = rest.split_at(2);
    let yy = yy.parse().ok().filter(|_| yy.bytes().all(|b| b.is_ascii_digit()))?;
    let ww = ww.parse().ok().filter(|_| ww.bytes().all(|b| b.is_ascii_digit()))?;
    suffix.bytes().all(|b| b.is_ascii_lowercase()).then_some((yy, ww, suffix))
}

/// A folder name under `dir` that does not exist yet: `base`, `base (2)`, `base (3)`…
pub fn unique_folder(dir: &Path, base: &str) -> PathBuf {
    let base = sanitize_folder(base);
    let first = dir.join(&base);
    if !first.exists() {
        return first;
    }
    (2..).map(|n| dir.join(format!("{base} ({n})"))).find(|p| !p.exists()).unwrap_or(first)
}

/// Removes characters Windows forbids in folder names.
fn sanitize_folder(s: &str) -> String {
    let cleaned: String =
        s.chars()
            .map(|c| {
                if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() || trimmed == ".." { "World".into() } else { trimmed.to_owned() }
}

/// Copies a world into another `saves/` folder (e.g. another instance). Returns the new folder.
pub fn copy_world(world: &Path, dest_saves: &Path) -> Result<PathBuf> {
    let folder = world.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "World".into());
    std::fs::create_dir_all(dest_saves).map_err(io_err(dest_saves))?;
    let dest = unique_folder(dest_saves, &folder);
    // `session.lock` belongs to a running game; never copied.
    copy_tree(world, &dest, &|rel| if rel == Path::new("session.lock") { CopyMode::Skip } else { CopyMode::Copy })?;
    Ok(dest)
}

/// Moves a world to the trash. Returns its location there (for undo with [`Trash::restore`]).
pub fn trash_world(world: &Path, trash: &Trash) -> Result<PathBuf> {
    trash.put(world)
}

// ------------------------------------------------------------------------------------ backups

/// A backup zip of [`backup_world`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupInfo {
    pub path: PathBuf,
    /// World folder the backup was made from.
    pub world_folder: String,
    /// UTC creation time (from the file name), seconds since the epoch.
    pub created: Option<i64>,
    pub size_bytes: u64,
}

/// `<instance>/.hermes/backups/`.
pub fn backups_dir(instance_dir: &Path) -> PathBuf {
    instance_dir.join(".hermes").join("backups")
}

fn stamp(now: OffsetDateTime) -> String {
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

fn parse_stamp(s: &str) -> Option<i64> {
    let (d, t) = s.split_once('-')?;
    if d.len() != 8 || t.len() != 6 || !d.bytes().chain(t.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |s: &str| s.parse::<u32>().ok();
    let date = time::Date::from_calendar_date(
        n(&d[..4])? as i32,
        time::Month::try_from(n(&d[4..6])? as u8).ok()?,
        n(&d[6..])? as u8,
    )
    .ok()?;
    let tm = time::Time::from_hms(n(&t[..2])? as u8, n(&t[2..4])? as u8, n(&t[4..])? as u8).ok()?;
    Some(time::PrimitiveDateTime::new(date, tm).assume_utc().unix_timestamp())
}

/// `<folder>-YYYYMMDD-HHMMSS[-N].zip` → `(folder, timestamp)`.
fn parse_backup_name(name: &str) -> Option<(String, i64)> {
    let mut stem = name.strip_suffix(".zip")?;
    // Drop a `-N` collision counter.
    if let Some((head, n)) = stem.rsplit_once('-')
        && !n.is_empty()
        && n.len() < 6
        && n.bytes().all(|b| b.is_ascii_digit())
    {
        stem = head;
    }
    let (rest, time_part) = stem.rsplit_once('-')?;
    let (folder, date_part) = rest.rsplit_once('-')?;
    let ts = parse_stamp(&format!("{date_part}-{time_part}"))?;
    (!folder.is_empty()).then(|| (folder.to_owned(), ts))
}

/// Backups in `dir`, newest first. `world_folder` filters by world.
pub fn list_backups(dir: &Path, world_folder: Option<&str>) -> Vec<BackupInfo> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<BackupInfo> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let (folder, ts) = parse_backup_name(&name)?;
            Some(BackupInfo {
                path: e.path(),
                world_folder: folder,
                created: Some(ts),
                size_bytes: e.metadata().map(|m| m.len()).unwrap_or(0),
            })
        })
        .filter(|b| world_folder.is_none_or(|w| b.world_folder == w))
        .collect();
    out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.path.cmp(&a.path)));
    out
}

/// Zips a world into `backups` (the folder name is the zip's top-level folder) and keeps the
/// newest `keep` backups of that world. `progress(done, total)` is called with bytes; returning
/// `false` from `keep_going` cancels (the partial file is removed).
pub fn backup_world(
    world: &Path,
    backups: &Path,
    keep: usize,
    progress: &dyn Fn(u64, u64),
    keep_going: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    let folder = world
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| InstanceError::InvalidPath(world.display().to_string()))?;
    std::fs::create_dir_all(backups).map_err(io_err(backups))?;
    let mut dest = backups.join(format!("{folder}-{}.zip", stamp(OffsetDateTime::now_utc())));
    let mut n = 2;
    while dest.exists() {
        dest = backups.join(format!("{folder}-{}-{n}.zip", stamp(OffsetDateTime::now_utc())));
        n += 1;
    }
    let total = dir_size(world);
    let part = dest.with_extension("zip.part");
    let result = (|| -> Result<()> {
        let file = File::create(&part).map_err(io_err(&part))?;
        let mut zip = zip::ZipWriter::new(BufWriter::new(file));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(total > u32::MAX as u64);
        let mut done = 0u64;
        let mut stack = vec![PathBuf::new()];
        let mut buf = vec![0u8; 256 * 1024];
        while let Some(rel) = stack.pop() {
            let dir = world.join(&rel);
            let mut entries: Vec<_> = std::fs::read_dir(&dir).map_err(io_err(&dir))?.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                if !keep_going() {
                    return Err(InstanceError::LimitExceeded("cancelled".into()));
                }
                let child = rel.join(e.file_name());
                let Ok(ft) = e.file_type() else { continue };
                let name = format!("{folder}/{}", child.to_string_lossy().replace('\\', "/"));
                if ft.is_dir() {
                    zip.add_directory(format!("{name}/"), opts).map_err(|e| zip_err(&part, e))?;
                    stack.push(child);
                } else if ft.is_file() {
                    if child == Path::new("session.lock") {
                        continue;
                    }
                    zip.start_file(name, opts).map_err(|e| zip_err(&part, e))?;
                    let p = e.path();
                    let mut f = BufReader::new(File::open(&p).map_err(io_err(&p))?);
                    loop {
                        let n = f.read(&mut buf).map_err(io_err(&p))?;
                        if n == 0 {
                            break;
                        }
                        zip.write_all(&buf[..n]).map_err(io_err(&part))?;
                        done += n as u64;
                        progress(done, total);
                    }
                }
            }
        }
        zip.finish().map_err(|e| zip_err(&part, e))?.flush().map_err(io_err(&part))?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &dest).map_err(io_err(&dest))?;
    for old in list_backups(backups, Some(&folder)).into_iter().skip(keep.max(1)) {
        if let Err(e) = std::fs::remove_file(&old.path) {
            tracing::warn!(path = %old.path.display(), error = %e, "could not rotate an old world backup");
        }
    }
    Ok(dest)
}

fn zip_err(path: &Path, e: zip::result::ZipError) -> InstanceError {
    InstanceError::Zip { path: path.to_owned(), message: e.to_string() }
}

/// Safe relative path of a zip entry (`None` when absolute, escaping or empty).
fn safe_entry(name: &str) -> Option<PathBuf> {
    let norm = name.replace('\\', "/");
    if norm.is_empty() || norm.starts_with('/') || norm.contains(['\0', ':']) {
        return None;
    }
    let p = PathBuf::from(norm.trim_end_matches('/'));
    p.components().all(|c| matches!(c, Component::Normal(_))).then_some(p)
}

/// Extracts a world backup (or any world zip: `level.dat` at the root or under one folder) into a
/// new folder of `saves`. Never overwrites. Returns the restored folder.
pub fn restore_backup(zip_path: &Path, saves: &Path) -> Result<PathBuf> {
    let file = File::open(zip_path).map_err(io_err(zip_path))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| zip_err(zip_path, e))?;
    if zip.len() > MAX_RESTORE_ENTRIES {
        return Err(InstanceError::LimitExceeded(format!("more than {MAX_RESTORE_ENTRIES} entries")));
    }
    // Locate level.dat: the shallowest one decides the root prefix.
    let mut root: Option<PathBuf> = None;
    let mut declared = 0u64;
    for i in 0..zip.len() {
        let f = zip.by_index_raw(i).map_err(|e| zip_err(zip_path, e))?;
        declared = declared.saturating_add(f.size());
        let Some(p) = safe_entry(f.name()) else {
            return Err(InstanceError::Zip {
                path: zip_path.to_owned(),
                message: format!("unsafe entry {:?}", f.name()),
            });
        };
        if p.file_name().is_some_and(|n| n == LEVEL_DAT) {
            let parent = p.parent().map(Path::to_path_buf).unwrap_or_default();
            if root.as_ref().is_none_or(|r| parent.components().count() < r.components().count()) {
                root = Some(parent);
            }
        }
    }
    if declared > MAX_RESTORE_BYTES {
        return Err(InstanceError::LimitExceeded(format!("backup expands to more than {MAX_RESTORE_BYTES} bytes")));
    }
    let root = root.ok_or_else(|| InstanceError::Zip {
        path: zip_path.to_owned(),
        message: "no level.dat in the archive".into(),
    })?;
    let base = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .or_else(|| parse_backup_name(&zip_path.file_name()?.to_string_lossy()).map(|(f, _)| f))
        .unwrap_or_else(|| "World".into());
    std::fs::create_dir_all(saves).map_err(io_err(saves))?;
    let dest = unique_folder(saves, &base);
    let staging = saves.join(format!(".restore-{}", crate::fsutil::random_suffix()));
    let result = (|| -> Result<()> {
        std::fs::create_dir_all(&staging).map_err(io_err(&staging))?;
        let mut written = 0u64;
        let mut buf = vec![0u8; 256 * 1024];
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).map_err(|e| zip_err(zip_path, e))?;
            let Some(p) = safe_entry(f.name()) else { continue };
            let Ok(rel) = p.strip_prefix(&root) else { continue };
            if rel.as_os_str().is_empty() {
                continue;
            }
            let out = staging.join(rel);
            if f.is_dir() {
                std::fs::create_dir_all(&out).map_err(io_err(&out))?;
                continue;
            }
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent).map_err(io_err(parent))?;
            }
            let mut w = BufWriter::new(File::create(&out).map_err(io_err(&out))?);
            loop {
                let n = f.read(&mut buf).map_err(io_err(zip_path))?;
                if n == 0 {
                    break;
                }
                written += n as u64;
                if written > MAX_RESTORE_BYTES {
                    return Err(InstanceError::LimitExceeded(format!(
                        "backup expands to more than {MAX_RESTORE_BYTES} bytes"
                    )));
                }
                w.write_all(&buf[..n]).map_err(io_err(&out))?;
            }
            w.flush().map_err(io_err(&out))?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    std::fs::rename(&staging, &dest).map_err(io_err(&dest))?;
    Ok(dest)
}

// ---------------------------------------------------------------------------------- data packs

/// A data pack of a world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPack {
    /// File or folder name in `datapacks/`.
    pub file_name: String,
    /// Id used by the game in `level.dat` (`file/<name>`).
    pub id: String,
    pub is_zip: bool,
    /// `pack.mcmeta` description (plain text of the JSON component, best effort).
    pub description: Option<String>,
    pub enabled: bool,
}

fn pack_id(file_name: &str) -> String {
    format!("file/{file_name}")
}

/// Plain text of a JSON text component (string, `{text, extra}` or an array).
fn component_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(a) => a.iter().map(component_text).collect(),
        serde_json::Value::Object(o) => {
            let mut s = o.get("text").and_then(|t| t.as_str()).unwrap_or("").to_owned();
            if let Some(extra) = o.get("extra") {
                s.push_str(&component_text(extra));
            }
            s
        }
        _ => String::new(),
    }
}

fn description_from_mcmeta(bytes: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let text = component_text(v.get("pack")?.get("description")?);
    // Strip legacy `§x` formatting codes.
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    let out = out.trim().to_owned();
    (!out.is_empty()).then_some(out)
}

fn read_mcmeta(path: &Path, is_zip: bool) -> Option<Vec<u8>> {
    const MAX: u64 = 256 * 1024;
    if is_zip {
        let mut z = zip::ZipArchive::new(BufReader::new(File::open(path).ok()?)).ok()?;
        let f = z.by_name("pack.mcmeta").ok()?;
        if f.size() > MAX {
            return None;
        }
        let mut b = Vec::new();
        f.take(MAX).read_to_end(&mut b).ok()?;
        Some(b)
    } else {
        let p = path.join("pack.mcmeta");
        (std::fs::metadata(&p).ok()?.len() <= MAX).then(|| std::fs::read(&p).ok()).flatten()
    }
}

/// `(enabled, disabled)` lists of `level.dat` (`Data.DataPacks`).
fn datapack_lists(root: &NbtRoot) -> (Vec<String>, Vec<String>) {
    let packs = root.compound.get_compound("Data").and_then(|d| d.get_compound("DataPacks"));
    (
        packs.and_then(|p| p.get_string_list("Enabled")).unwrap_or_default(),
        packs.and_then(|p| p.get_string_list("Disabled")).unwrap_or_default(),
    )
}

/// Data packs in `<world>/datapacks/`, sorted by name. A pack is enabled unless `level.dat` lists
/// it as disabled (new packs are enabled by the game on load).
pub fn list_datapacks(world: &Path) -> Result<Vec<DataPack>> {
    let dir = world.join(DATAPACKS_DIR);
    let (_, disabled) = read_level(world).map(|r| datapack_lists(&r)).unwrap_or_default();
    let rd = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_err(&dir)(e)),
    };
    let mut out: Vec<DataPack> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ft = e.file_type().ok()?;
            let is_zip = ft.is_file() && name.to_ascii_lowercase().ends_with(".zip");
            if !(is_zip || (ft.is_dir() && e.path().join("pack.mcmeta").is_file())) {
                return None;
            }
            let id = pack_id(&name);
            Some(DataPack {
                description: read_mcmeta(&e.path(), is_zip).and_then(|b| description_from_mcmeta(&b)),
                enabled: !disabled.contains(&id),
                file_name: name,
                id,
                is_zip,
            })
        })
        .collect();
    out.sort_by_key(|p| p.file_name.to_lowercase());
    Ok(out)
}

/// Writes `level.dat` atomically, keeping the previous one as `level.dat_old`.
fn write_level(world: &Path, root: &NbtRoot) -> Result<()> {
    let path = world.join(LEVEL_DAT);
    let bytes = nbt::write_gzip(root)?;
    let tmp = world.join("level.dat.hermes-tmp");
    std::fs::write(&tmp, &bytes).map_err(io_err(&tmp))?;
    let old = world.join("level.dat_old");
    std::fs::copy(&path, &old).map_err(io_err(&old))?;
    std::fs::rename(&tmp, &path).map_err(io_err(&path))
}

/// Enables or disables a data pack in `level.dat` (the game must be closed).
pub fn set_datapack_enabled(world: &Path, file_name: &str, enabled: bool) -> Result<()> {
    check_pack_name(file_name)?;
    let mut root = read_level(world)?;
    let id = pack_id(file_name);
    let data = root
        .compound
        .get_compound_mut("Data")
        .ok_or_else(|| InstanceError::Nbt("level.dat has no Data compound".into()))?;
    if data.get_compound("DataPacks").is_none() {
        let mut c = nbt::Compound::new();
        c.set_string_list("Enabled", vec!["vanilla".into()]);
        c.set_string_list("Disabled", Vec::new());
        data.insert("DataPacks", nbt::Tag::Compound(c));
    }
    let packs = data.get_compound_mut("DataPacks").ok_or_else(|| InstanceError::Nbt("DataPacks".into()))?;
    let mut en = packs.get_string_list("Enabled").unwrap_or_default();
    let mut dis = packs.get_string_list("Disabled").unwrap_or_default();
    en.retain(|p| p != &id);
    dis.retain(|p| p != &id);
    if enabled {
        en.push(id)
    } else {
        dis.push(id)
    }
    packs.set_string_list("Enabled", en);
    packs.set_string_list("Disabled", dis);
    write_level(world, &root)
}

fn check_pack_name(name: &str) -> Result<()> {
    let ok = !name.is_empty() && safe_entry(name).is_some_and(|p| p.components().count() == 1);
    if ok { Ok(()) } else { Err(InstanceError::InvalidPath(name.to_owned())) }
}

/// Copies a data pack (zip or folder with `pack.mcmeta`) into the world. Returns the new path.
pub fn add_datapack(world: &Path, source: &Path) -> Result<PathBuf> {
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| InstanceError::InvalidPath(source.display().to_string()))?;
    let is_zip = source.is_file() && name.to_ascii_lowercase().ends_with(".zip");
    if !is_zip && !(source.is_dir() && source.join("pack.mcmeta").is_file()) {
        return Err(InstanceError::InvalidPath(format!("{} is not a data pack", source.display())));
    }
    if is_zip {
        check_pack_zip(source)?;
    }
    if read_mcmeta(source, is_zip).is_none() {
        return Err(InstanceError::InvalidPath(format!("{} has no pack.mcmeta", source.display())));
    }
    let dir = world.join(DATAPACKS_DIR);
    std::fs::create_dir_all(&dir).map_err(io_err(&dir))?;
    let dest = if is_zip {
        let stem = name[..name.len() - 4].to_owned();
        let mut d = dir.join(&name);
        let mut n = 2;
        while d.exists() {
            d = dir.join(format!("{stem} ({n}).zip"));
            n += 1;
        }
        d
    } else {
        unique_folder(&dir, &name)
    };
    copy_tree(source, &dest, &|_| CopyMode::Copy)?;
    Ok(dest)
}

/// Rejects data pack zips with entries that would escape the pack when extracted (absolute
/// paths, `..`): the game reads them in place, but such an archive is not a well-formed pack.
pub fn check_pack_zip(path: &Path) -> Result<()> {
    let bad = || InstanceError::InvalidPath(format!("{} is not a valid zip data pack", path.display()));
    let mut z = zip::ZipArchive::new(BufReader::new(File::open(path).map_err(io_err(path))?)).map_err(|_| bad())?;
    for i in 0..z.len() {
        let entry = z.by_index_raw(i).map_err(|_| bad())?;
        if entry.enclosed_name().is_none() {
            return Err(bad());
        }
    }
    Ok(())
}

/// Moves a data pack to the trash (returns its location there).
pub fn remove_datapack(world: &Path, file_name: &str, trash: &Trash) -> Result<PathBuf> {
    check_pack_name(file_name)?;
    trash.put(&world.join(DATAPACKS_DIR).join(file_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt::{Compound, Tag};

    fn make_world(saves: &Path, folder: &str, name: &str, last: i64, mode: i32) -> PathBuf {
        let w = saves.join(folder);
        std::fs::create_dir_all(w.join("region")).unwrap();
        std::fs::write(w.join("region/r.0.0.mca"), vec![7u8; 4096]).unwrap();
        let mut data = Compound::new();
        data.insert("LevelName", Tag::String(name.into()));
        data.insert("LastPlayed", Tag::Long(last));
        data.insert("GameType", Tag::Int(mode));
        data.insert("hardcore", Tag::Byte(0));
        let mut v = Compound::new();
        v.insert("Name", Tag::String("1.21.1".into()));
        data.insert("Version", Tag::Compound(v));
        let mut packs = Compound::new();
        packs.set_string_list("Enabled", vec!["vanilla".into()]);
        packs.set_string_list("Disabled", Vec::new());
        data.insert("DataPacks", Tag::Compound(packs));
        data.insert("UnknownKeep", Tag::IntArray(vec![1, 2, 3]));
        let mut root = Compound::new();
        root.insert("Data", Tag::Compound(data));
        std::fs::write(w.join(LEVEL_DAT), nbt::write_gzip(&NbtRoot { name: String::new(), compound: root }).unwrap())
            .unwrap();
        std::fs::write(w.join("icon.png"), b"png").unwrap();
        w
    }

    #[test]
    fn lists_worlds_newest_first() {
        let d = tempfile::tempdir().unwrap();
        let saves = d.path().join(SAVES_DIR);
        make_world(&saves, "old", "Old World", 1_000, 1);
        make_world(&saves, "new", "New World", 2_000, 0);
        std::fs::create_dir_all(saves.join("not-a-world")).unwrap();
        let broken = saves.join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join(LEVEL_DAT), b"garbage").unwrap();
        let w = list_worlds(d.path()).unwrap();
        assert_eq!(w.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(), ["New World", "Old World", "broken"]);
        assert_eq!(w[0].game_mode, Some(GameMode::Survival));
        assert_eq!(w[1].game_mode, Some(GameMode::Creative));
        assert_eq!(w[0].version.as_deref(), Some("1.21.1"));
        assert!(w[0].size_bytes >= 4096 && w[0].icon.is_some());
        assert!(w[2].damaged);
        assert!(list_worlds(&d.path().join("nothing")).unwrap().is_empty());
    }

    #[test]
    fn world_summaries_match_the_full_listing() {
        let d = tempfile::tempdir().unwrap();
        let saves = d.path().join(SAVES_DIR);
        make_world(&saves, "old", "Old World", 1_000, 1);
        make_world(&saves, "new", "New World", 2_000, 0);
        std::fs::create_dir_all(saves.join("not-a-world")).unwrap();
        let broken = saves.join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join(LEVEL_DAT), b"garbage").unwrap();
        let s = list_world_summaries(d.path()).unwrap();
        assert_eq!(
            s,
            [
                WorldSummary {
                    folder: "new".into(),
                    name: "New World".into(),
                    last_played_ms: Some(2_000),
                    damaged: false
                },
                WorldSummary {
                    folder: "old".into(),
                    name: "Old World".into(),
                    last_played_ms: Some(1_000),
                    damaged: false
                },
                WorldSummary { folder: "broken".into(), name: "broken".into(), last_played_ms: None, damaged: true },
            ]
        );
        let full: Vec<WorldSummary> = list_worlds(d.path()).unwrap().iter().map(WorldSummary::from).collect();
        assert_eq!(s, full);
        assert!(list_world_summaries(&d.path().join("nothing")).unwrap().is_empty());
    }

    #[test]
    fn quick_play_singleplayer_versions() {
        for v in ["1.20", "1.20.1", "1.21.4", "1.20-pre1", "1.20-rc1", "1.20 Pre-release 1", "26.1", "26.1-snapshot-1"]
        {
            assert!(supports_quick_play_singleplayer(v), "{v}");
        }
        for v in ["23w14a", "23w51b", "24w14a", " 1.21.1 "] {
            assert!(supports_quick_play_singleplayer(v), "{v}");
        }
        for v in [
            "1.19.4",
            "1.19.4-pre1",
            "1.12.2",
            "1.7.10",
            "1.2.5",
            "23w13a",
            "22w45a",
            "23w13a_or_b",
            "24w14potato",
            "b1.7.3",
            "a1.2.6",
            "rd-132211",
            "3D Shareware v1.34",
            "1",
            "",
        ] {
            assert!(!supports_quick_play_singleplayer(v), "{v}");
        }
    }

    #[test]
    fn backup_rotate_and_restore() {
        let d = tempfile::tempdir().unwrap();
        let saves = d.path().join(SAVES_DIR);
        let w = make_world(&saves, "My World", "My World", 5, 0);
        std::fs::write(w.join("session.lock"), b"x").unwrap();
        let backups = d.path().join("backups");
        let b1 = backup_world(&w, &backups, 2, &|_, _| {}, &|| true).unwrap();
        let _b2 = backup_world(&w, &backups, 2, &|_, _| {}, &|| true).unwrap();
        let _b3 = backup_world(&w, &backups, 2, &|_, _| {}, &|| true).unwrap();
        let list = list_backups(&backups, Some("My World"));
        assert_eq!(list.len(), 2, "rotated: {list:?}");
        assert!(list[0].created.is_some());
        assert!(!b1.exists() || list.iter().any(|b| b.path == b1));
        // Cancelled backup leaves nothing behind.
        assert!(backup_world(&w, &backups, 5, &|_, _| {}, &|| false).is_err());
        assert_eq!(list_backups(&backups, None).len(), 2);

        let restored = restore_backup(&list[0].path, &saves).unwrap();
        assert_eq!(restored, saves.join("My World (2)"));
        assert!(restored.join("region/r.0.0.mca").is_file());
        assert!(!restored.join("session.lock").exists());
        assert_eq!(read_world(&restored).name, "My World");
    }

    #[test]
    fn restore_rejects_zip_slip_and_non_worlds() {
        let d = tempfile::tempdir().unwrap();
        let mk = |name: &str, entries: &[&str]| {
            let p = d.path().join(name);
            let mut z = zip::ZipWriter::new(File::create(&p).unwrap());
            for e in entries {
                z.start_file(*e, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(b"x").unwrap();
            }
            z.finish().unwrap();
            p
        };
        let saves = d.path().join("saves");
        assert!(restore_backup(&mk("evil.zip", &["../level.dat", "w/level.dat"]), &saves).is_err());
        assert!(restore_backup(&mk("none.zip", &["readme.txt"]), &saves).is_err());
        let ok = restore_backup(&mk("flat.zip", &["level.dat", "region/a"]), &saves).unwrap();
        assert!(ok.join("region/a").is_file());
    }

    #[test]
    fn copy_world_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let w = make_world(&d.path().join("a"), "W", "W", 1, 0);
        let other = d.path().join("b");
        let c1 = copy_world(&w, &other).unwrap();
        let c2 = copy_world(&w, &other).unwrap();
        assert_eq!(c1, other.join("W"));
        assert_eq!(c2, other.join("W (2)"));
        assert!(c2.join(LEVEL_DAT).is_file());
    }

    #[test]
    fn datapacks_enable_disable_add_remove() {
        let d = tempfile::tempdir().unwrap();
        let w = make_world(&d.path().join("saves"), "W", "W", 1, 0);
        let src = d.path().join("src");
        std::fs::create_dir_all(src.join("folderpack")).unwrap();
        std::fs::write(
            src.join("folderpack/pack.mcmeta"),
            br#"{"pack":{"pack_format":48,"description":{"text":"\u00a7aGreen ","extra":["pack"]}}}"#,
        )
        .unwrap();
        let zp = src.join("zipped.zip");
        let mut z = zip::ZipWriter::new(File::create(&zp).unwrap());
        z.start_file("pack.mcmeta", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(br#"{"pack":{"pack_format":48,"description":"Zipped"}}"#).unwrap();
        z.finish().unwrap();
        add_datapack(&w, &src.join("folderpack")).unwrap();
        add_datapack(&w, &zp).unwrap();
        assert!(add_datapack(&w, &src).is_err(), "not a pack");
        // A zip with an entry escaping the pack is refused.
        let evil = src.join("evil.zip");
        let mut z = zip::ZipWriter::new(File::create(&evil).unwrap());
        z.start_file("pack.mcmeta", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(br#"{"pack":{"pack_format":48,"description":"x"}}"#).unwrap();
        z.start_file("../../escape.txt", zip::write::SimpleFileOptions::default()).unwrap();
        z.finish().unwrap();
        assert!(add_datapack(&w, &evil).is_err(), "zip-slip entry");
        let packs = list_datapacks(&w).unwrap();
        assert_eq!(packs.len(), 2);
        assert_eq!(packs[0].description.as_deref(), Some("Green pack"));
        assert!(packs.iter().all(|p| p.enabled));

        set_datapack_enabled(&w, "zipped.zip", false).unwrap();
        let packs = list_datapacks(&w).unwrap();
        assert!(!packs.iter().find(|p| p.file_name == "zipped.zip").unwrap().enabled);
        assert!(w.join("level.dat_old").is_file());
        // Unknown tags survive the rewrite.
        let root = read_level(&w).unwrap();
        assert!(root.compound.get_compound("Data").unwrap().get("UnknownKeep").is_some());
        set_datapack_enabled(&w, "zipped.zip", true).unwrap();
        let (en, dis) = datapack_lists(&read_level(&w).unwrap());
        assert!(en.contains(&"file/zipped.zip".to_owned()) && dis.is_empty());
        assert!(set_datapack_enabled(&w, "../x", true).is_err());

        let trash = Trash::new(d.path().join("trash"));
        remove_datapack(&w, "folderpack", &trash).unwrap();
        assert_eq!(list_datapacks(&w).unwrap().len(), 1);
    }

    #[test]
    fn backup_names_parse() {
        assert_eq!(
            parse_backup_name("My-World-20261207-101112.zip"),
            Some(("My-World".into(), parse_stamp("20261207-101112").unwrap()))
        );
        assert_eq!(parse_backup_name("x.zip"), None);
        assert_eq!(unique_folder(Path::new("/nonexistent-dir"), "a:b").file_name().unwrap(), "a_b");
    }
}
