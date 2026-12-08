//! Worlds of a server and their data packs.
//!
//! A server keeps its worlds at the top of its folder: `level-name` (default `world`) is the
//! active one; Bukkit-family servers store the other dimensions as sibling folders
//! `<level>_nether` / `<level>_the_end`, reported as part of their world. World reading,
//! backups and zip import reuse `hermes_instance::worlds` (zip-slip safe, size-capped).
//!
//! Every operation that writes refuses while the server runs (`running` comes from
//! [`crate::process::ServerManager::is_running`]), except data pack toggles, which return the
//! console command to send instead ([`DatapackToggle::SendCommand`]).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use hermes_instance::Trash;
use hermes_instance::datapack_library::{self, LibraryEntry, LibraryPack};
use hermes_instance::worlds::{self as iw, BackupInfo, DataPack, LEVEL_DAT, WorldInfo};
use hermes_net::Hash;
use serde::{Deserialize, Serialize};

use crate::error::{LocalServerError, Result, io_err};
use crate::properties::Properties;
use crate::server::HERMES_DIR;

pub const DEFAULT_LEVEL_NAME: &str = "world";
const DIMENSION_SUFFIXES: [&str; 2] = ["_nether", "_the_end"];

/// A world folder of the server.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerWorld {
    pub folder: String,
    pub info: WorldInfo,
    /// It is `level-name`.
    pub active: bool,
    /// Bukkit-style dimension folders that belong to it.
    pub dimensions: Vec<String>,
    /// World plus dimension folders.
    pub total_size_bytes: u64,
    pub last_modified: Option<SystemTime>,
}

/// `level-name` of the server (default `world`).
pub fn active_level(server_dir: &Path) -> Result<String> {
    let p = Properties::load(&server_dir.join("server.properties"))?;
    Ok(p.get("level-name").map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_LEVEL_NAME).to_owned())
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path.join(LEVEL_DAT)).and_then(|m| m.modified()).ok()
}

/// Worlds in the server folder (folders with `level.dat`), active first, then by name.
pub fn list_worlds(server_dir: &Path) -> Result<Vec<ServerWorld>> {
    let active = active_level(server_dir)?;
    let rd = match std::fs::read_dir(server_dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_err(server_dir)(e)),
    };
    let folders: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.') && server_dir.join(n).join(LEVEL_DAT).is_file())
        .collect();
    let is_dimension = |n: &str| {
        DIMENSION_SUFFIXES.iter().any(|s| n.strip_suffix(s).is_some_and(|base| folders.iter().any(|f| f == base)))
    };
    let mut out: Vec<ServerWorld> = folders
        .iter()
        .filter(|n| !is_dimension(n))
        .map(|n| {
            let path = server_dir.join(n);
            let info = iw::read_world(&path);
            let dimensions: Vec<String> =
                DIMENSION_SUFFIXES.iter().map(|s| format!("{n}{s}")).filter(|d| folders.contains(d)).collect();
            let total = info.size_bytes + dimensions.iter().map(|d| iw::dir_size(&server_dir.join(d))).sum::<u64>();
            ServerWorld {
                active: *n == active,
                last_modified: modified(&path),
                total_size_bytes: total,
                dimensions,
                folder: n.clone(),
                info,
            }
        })
        .collect();
    out.sort_by(|a, b| b.active.cmp(&a.active).then_with(|| a.folder.to_lowercase().cmp(&b.folder.to_lowercase())));
    Ok(out)
}

fn ensure_stopped(running: bool) -> Result<()> {
    if running { Err(LocalServerError::Running) } else { Ok(()) }
}

/// A world folder name that is safe and not one of the server's own files.
pub fn check_world_folder(name: &str) -> Result<&str> {
    datapack_library::plain_name(name).map_err(|_| LocalServerError::invalid("world folder", name))?;
    let lower = name.to_ascii_lowercase();
    const RESERVED: [&str; 9] =
        ["plugins", "mods", "config", "libraries", "logs", "crash-reports", "versions", "cache", "defaultconfigs"];
    if name.starts_with('.') || RESERVED.contains(&lower.as_str()) || name.chars().any(|c| c.is_control()) {
        return Err(LocalServerError::invalid("world folder", name));
    }
    Ok(name)
}

/// Imports a world zip (`level.dat` at the root or inside one folder) as a new folder.
/// Zip-slip safe and size-capped (`hermes_instance::worlds::restore_backup`). Returns the folder.
pub fn import_zip(server_dir: &Path, zip: &Path, running: bool) -> Result<String> {
    ensure_stopped(running)?;
    let dest = iw::restore_backup(zip, server_dir)?;
    folder_name(&dest)
}

/// Copies a world folder (must contain `level.dat`) into the server. Returns the folder.
pub fn import_folder(server_dir: &Path, source: &Path, running: bool) -> Result<String> {
    ensure_stopped(running)?;
    if !source.join(LEVEL_DAT).is_file() {
        return Err(LocalServerError::invalid("world folder", source.display().to_string()));
    }
    let dest = iw::copy_world(source, server_dir)?;
    folder_name(&dest)
}

fn folder_name(p: &Path) -> Result<String> {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| LocalServerError::invalid("world folder", p.display().to_string()))
}

/// `<server>/.hermes/backups`.
pub fn backups_dir(server_dir: &Path) -> PathBuf {
    server_dir.join(HERMES_DIR).join("backups")
}

/// Zips the world (and its dimension folders) into [`backups_dir`], keeping the newest `keep`
/// backups per folder. While the server runs, send `save-off` + `save-all flush` first and
/// `save-on` after (see [`backup_commands`]); this function itself only reads files.
pub fn backup_world(
    server_dir: &Path,
    folder: &str,
    keep: usize,
    progress: &dyn Fn(u64, u64),
    keep_going: &dyn Fn() -> bool,
) -> Result<Vec<PathBuf>> {
    check_world_folder(folder)?;
    let world = server_dir.join(folder);
    if !world.join(LEVEL_DAT).is_file() {
        return Err(LocalServerError::NotFound(folder.to_owned()));
    }
    let mut out = vec![iw::backup_world(&world, &backups_dir(server_dir), keep, progress, keep_going)?];
    for s in DIMENSION_SUFFIXES {
        let dim = server_dir.join(format!("{folder}{s}"));
        if dim.is_dir() {
            out.push(iw::backup_world(&dim, &backups_dir(server_dir), keep, progress, keep_going)?);
        }
    }
    Ok(out)
}

/// Console commands around a live backup: `(before, after)`.
pub fn backup_commands() -> (Vec<&'static str>, Vec<&'static str>) {
    (vec!["save-off", "save-all flush"], vec!["save-on"])
}

/// Backups, newest first (`folder` filters).
pub fn list_backups(server_dir: &Path, folder: Option<&str>) -> Vec<BackupInfo> {
    iw::list_backups(&backups_dir(server_dir), folder)
}

/// Restores a backup as a **new** folder (never overwrites). Returns the folder.
pub fn restore_backup(server_dir: &Path, zip: &Path, running: bool) -> Result<String> {
    import_zip(server_dir, zip, running)
}

/// Moves the world and its dimension folders to the trash.
pub fn delete_world(server_dir: &Path, folder: &str, trash: &Trash, running: bool) -> Result<Vec<PathBuf>> {
    ensure_stopped(running)?;
    check_world_folder(folder)?;
    let world = server_dir.join(folder);
    if !world.join(LEVEL_DAT).is_file() {
        return Err(LocalServerError::NotFound(folder.to_owned()));
    }
    let mut out = vec![trash.put(&world)?];
    for s in DIMENSION_SUFFIXES {
        let dim = server_dir.join(format!("{folder}{s}"));
        if dim.is_dir() {
            out.push(trash.put(&dim)?);
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------------------ data packs

/// Release time of 17w43a, the first snapshot with data packs (1.13 line).
pub const DATAPACKS_SINCE_RELEASE_TIME: &str = "2017-10-25T13:33:26+00:00";

/// Data packs exist from 1.13 (snapshot 17w43a). `release_time` (manifest) decides for
/// snapshots; release ids are compared numerically.
pub fn supports_datapacks(game: &str, release_time: Option<&str>) -> bool {
    if let Some(o) = crate::schema::compare_releases(game, "1.13") {
        return o != std::cmp::Ordering::Less;
    }
    match release_time.and_then(|rt| hermes_meta::manifest::compare_release_time(rt, DATAPACKS_SINCE_RELEASE_TIME)) {
        Some(o) => o != std::cmp::Ordering::Less,
        // Unknown ids (modern snapshots like `24w14a`) are newer than 1.13.
        None => !(game.starts_with('a') || game.starts_with('b') || game.starts_with("rd-") || game.starts_with('c')),
    }
}

fn world_path(server_dir: &Path, folder: &str) -> Result<PathBuf> {
    check_world_folder(folder)?;
    let w = server_dir.join(folder);
    if w.join(LEVEL_DAT).is_file() { Ok(w) } else { Err(LocalServerError::NotFound(folder.to_owned())) }
}

/// Data packs of a world with their enabled state (from `level.dat`).
pub fn list_datapacks(server_dir: &Path, folder: &str) -> Result<Vec<DataPack>> {
    Ok(iw::list_datapacks(&world_path(server_dir, folder)?)?)
}

/// Result of [`set_datapack_enabled`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatapackToggle {
    /// `level.dat` was updated (server stopped).
    Applied,
    /// The server runs: send this console command instead (its in-memory list wins over
    /// `level.dat`, which it rewrites on save).
    SendCommand(String),
}

/// `datapack enable "file/<name>"` / `datapack disable "file/<name>"` (quotes and
/// backslashes escaped as the command parser expects).
pub fn datapack_command(file_name: &str, enabled: bool) -> String {
    let id = format!("file/{file_name}").replace('\\', "\\\\").replace('"', "\\\"");
    format!("datapack {} \"{id}\"", if enabled { "enable" } else { "disable" })
}

/// Enables/disables a data pack of a world.
pub fn set_datapack_enabled(
    server_dir: &Path,
    folder: &str,
    file_name: &str,
    enabled: bool,
    running: bool,
) -> Result<DatapackToggle> {
    datapack_library::plain_name(file_name).map_err(|_| LocalServerError::invalid("data pack", file_name))?;
    if running {
        return Ok(DatapackToggle::SendCommand(datapack_command(file_name, enabled)));
    }
    iw::set_datapack_enabled(&world_path(server_dir, folder)?, file_name, enabled)?;
    Ok(DatapackToggle::Applied)
}

/// Moves a world's data pack to the trash (server stopped).
pub fn remove_datapack(
    server_dir: &Path,
    folder: &str,
    file_name: &str,
    trash: &Trash,
    running: bool,
) -> Result<PathBuf> {
    ensure_stopped(running)?;
    Ok(iw::remove_datapack(&world_path(server_dir, folder)?, file_name, trash)?)
}

/// The data pack library is shared by every instance and local server of this PC
/// (`hermes_instance::datapack_library::shared_library_dir`, `<data>/datapacks/`).
pub use hermes_instance::datapack_library::shared_library_dir;

pub fn list_datapack_library(library: &Path) -> Vec<LibraryPack> {
    datapack_library::list_library(library)
}

pub fn remove_from_datapack_library(library: &Path, file_name: &str, trash: &Trash) -> Result<PathBuf> {
    Ok(datapack_library::remove_from_library(library, file_name, trash)?)
}

/// What adding data packs to worlds did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatapackInstall {
    /// Library file names installed.
    pub files: Vec<String>,
    /// Copies made into worlds.
    pub copies: usize,
    /// The server runs: the packs were copied but stay **disabled** until the user applies
    /// them with these console commands (`reload` discovers them, `datapack enable` turns
    /// them on). Empty when the server is stopped (the game enables new packs on next load).
    pub apply_commands: Vec<String>,
}

/// Commands that apply packs copied while the server runs.
pub fn apply_commands(files: &[String]) -> Vec<String> {
    let mut v = vec!["reload".to_owned()];
    v.extend(files.iter().map(|f| datapack_command(f, true)));
    v
}

/// Copies library packs into worlds. While the server runs the copy is allowed but the packs
/// stay disabled until [`DatapackInstall::apply_commands`] are sent.
pub fn add_library_packs_to_worlds(
    server_dir: &Path,
    library: &Path,
    files: &[String],
    folders: &[String],
    running: bool,
) -> Result<DatapackInstall> {
    let worlds = folders.iter().map(|f| world_path(server_dir, f)).collect::<Result<Vec<_>>>()?;
    let copies = datapack_library::add_to_worlds(library, files, &worlds)?;
    Ok(DatapackInstall {
        files: files.to_vec(),
        copies,
        apply_commands: if running && copies > 0 { apply_commands(files) } else { Vec::new() },
    })
}

/// Installs a data pack zip: verifies `expected` (when it came from Modrinth/CurseForge),
/// checks it (zip-slip, `pack.mcmeta`), keeps it in the shared `library` (recording `entry`)
/// and copies it into `folders` (see [`add_library_packs_to_worlds`] for a running server).
pub async fn install_datapack_zip(
    server_dir: &Path,
    library: &Path,
    zip: &Path,
    expected: Option<&Hash>,
    entry: Option<LibraryEntry>,
    folders: &[String],
    running: bool,
) -> Result<DatapackInstall> {
    if let Some(h) = expected
        && !hermes_net::verify_file(zip, h).await.map_err(io_err(zip))?
    {
        return Err(LocalServerError::ChecksumMismatch {
            url: zip.display().to_string(),
            expected: h.hex().to_owned(),
            actual: "different".into(),
        });
    }
    let name = datapack_library::import_to_library(library, zip, entry)?;
    add_library_packs_to_worlds(server_dir, library, std::slice::from_ref(&name), folders, running)
}

// ---------------------------------------------------------------------------- pending worlds

/// Experimental feature packs known in 2026 (chosen at world creation through
/// `initial-enabled-packs`, never toggled later). Which ones a given version has varies; the
/// UI should only offer those the server lists in `datapack list available`.
pub const KNOWN_FEATURE_PACKS: [&str; 6] =
    ["bundle", "trade_rebalance", "update_1_21", "winter_drop", "minecart_improvements", "redstone_experiments"];

/// A world created in Hermes but not generated yet: generated by the server when activated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingWorld {
    pub folder: String,
    #[serde(default)]
    pub seed: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generate_structures: Option<bool>,
    /// Feature packs enabled at generation (1.19.3+), e.g. `trade_rebalance`.
    #[serde(default)]
    pub feature_packs: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PendingFile {
    #[serde(default)]
    worlds: Vec<PendingWorld>,
}

fn pending_path(server_dir: &Path) -> PathBuf {
    server_dir.join(HERMES_DIR).join("pending-worlds.toml")
}

/// Worlds created but not generated yet.
pub fn pending_worlds(server_dir: &Path) -> Vec<PendingWorld> {
    hermes_store::read_toml::<PendingFile>(&pending_path(server_dir)).map(|f| f.worlds).unwrap_or_default()
}

fn save_pending(server_dir: &Path, worlds: Vec<PendingWorld>) -> Result<()> {
    hermes_store::write_toml(&pending_path(server_dir), &PendingFile { worlds })?;
    Ok(())
}

/// Records a new world (seed, type, feature packs) **without activating it**. The server
/// generates it the first time it starts with it active ([`set_active`]). Allowed while the
/// server runs (nothing the server reads changes).
pub fn create_world(server_dir: &Path, new: PendingWorld) -> Result<()> {
    check_world_folder(&new.folder)?;
    for f in &new.feature_packs {
        datapack_library::plain_name(f).map_err(|_| LocalServerError::invalid("feature pack", f.as_str()))?;
        if f.contains([',', ' ']) {
            return Err(LocalServerError::invalid("feature pack", f.as_str()));
        }
    }
    let mut all = pending_worlds(server_dir);
    if server_dir.join(&new.folder).exists() || all.iter().any(|w| w.folder.eq_ignore_ascii_case(&new.folder)) {
        return Err(LocalServerError::AlreadyExists(new.folder));
    }
    all.push(new);
    save_pending(server_dir, all)
}

/// Forgets a pending world.
pub fn discard_pending_world(server_dir: &Path, folder: &str) -> Result<bool> {
    let mut all = pending_worlds(server_dir);
    let before = all.len();
    all.retain(|w| w.folder != folder);
    let removed = all.len() != before;
    if removed {
        save_pending(server_dir, all)?;
    }
    Ok(removed)
}

/// Makes `folder` the active world (`level-name`). For a pending world it also writes its
/// generation settings (`level-seed`, `level-type`, `generate-structures`,
/// `initial-enabled-packs` = `vanilla` + feature packs) so the server generates it on next
/// start, and forgets it from the pending list.
pub fn set_active(server_dir: &Path, folder: &str, running: bool) -> Result<()> {
    ensure_stopped(running)?;
    check_world_folder(folder)?;
    let pending = pending_worlds(server_dir);
    let entry = pending.iter().find(|w| w.folder == folder).cloned();
    if entry.is_none() && !server_dir.join(folder).join(LEVEL_DAT).is_file() {
        return Err(LocalServerError::NotFound(folder.to_owned()));
    }
    let path = server_dir.join("server.properties");
    let mut p = Properties::load(&path)?;
    p.set("level-name", folder);
    if let Some(w) = &entry {
        p.set("level-seed", &w.seed);
        if let Some(t) = &w.level_type {
            p.set("level-type", t);
        }
        if let Some(g) = w.generate_structures {
            p.set("generate-structures", if g { "true" } else { "false" });
        }
        let mut packs = vec!["vanilla".to_owned()];
        packs.extend(w.feature_packs.iter().cloned());
        p.set("initial-enabled-packs", &packs.join(","));
    }
    p.save(&path)?;
    if entry.is_some() {
        discard_pending_world(server_dir, folder)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datapack_support_and_commands() {
        assert!(!supports_datapacks("1.12.2", None));
        assert!(supports_datapacks("1.13", None));
        assert!(supports_datapacks("26.1", None));
        assert!(supports_datapacks("17w43a", Some("2017-10-25T13:33:26+00:00")));
        assert!(!supports_datapacks("17w31a", Some("2017-08-03T00:00:00+00:00")));
        assert!(supports_datapacks("24w14a", None));
        assert_eq!(datapack_command("my pack.zip", true), "datapack enable \"file/my pack.zip\"");
        assert_eq!(datapack_command("a\"b.zip", false), "datapack disable \"file/a\\\"b.zip\"");
    }

    #[test]
    fn world_folder_names() {
        assert!(check_world_folder("world").is_ok());
        assert!(check_world_folder("../x").is_err());
        assert!(check_world_folder("plugins").is_err());
        assert!(check_world_folder(".hermes").is_err());
    }
}
