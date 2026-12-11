//! Import of MultiMC / Prism Launcher instance exports (zip of one instance folder).
//!
//! Original implementation from the format as documented by MultiMC's wiki ("JSON Patches",
//! "Folder structure", "Jar Modding") and observed in published instance exports; no launcher
//! code was used. An export holds:
//!
//! - `instance.cfg`: INI-style `key=value` (`name`, `IntendedVersion`, `notes`, `JvmArgs`,
//!   `MaxMemAlloc`/`MinMemAlloc` with `OverrideMemory`, `OverrideJavaArgs`...), optionally under
//!   a `[General]` section, values optionally quoted;
//! - `mmc-pack.json`: `{"formatVersion":1,"components":[{"uid","version","cachedVersion",
//!   "disabled","dependencyOnly"...}]}` in load order;
//! - `patches/<uid>.json`: component JSONs; jar mods are components `org.multimc.jarmod.<id>`
//!   whose patch lists `jarMods: [{"name":"org.multimc.jarmods:<id>:1","MMC-filename":...}]`,
//!   the file living in `jarmods/<id>.jar`; "Replace Minecraft.jar" is the `customjar`
//!   component with `libraries/customjar-1.jar`;
//! - `minecraft/` or `.minecraft/`: the game directory;
//! - old (pre-component) MultiMC instances: no `mmc-pack.json`, `IntendedVersion` and jar mods in
//!   `instMods/`.
//!
//! Mapping onto [`InstanceConfig`]: `net.minecraft` → game version; `net.minecraftforge`,
//! `net.neoforged`, `net.fabricmc.fabric-loader`, `org.quiltmc.quilt-loader` → loader; jar mod
//! components → `jar_mods` in component order (`before_loader` when listed before the loader
//! component); LWJGL/intermediary components are implied by Hermes; anything else is reported
//! ([`MmcNotice::UnsupportedComponent`]). Technic `bin/modpack.jar` layouts inside the game
//! directory are handled by [`super::technic`].

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use hermes_core::instance::{InstanceConfig, JarMod};
use hermes_core::{GroupId, LoaderKind, Localize, Message, SandboxProfile};
use hermes_instance::{InstanceRepo, NewInstance};
use serde::Deserialize;
use zip::ZipArchive;

use super::error::{LegacyError, Result, io_err};
use super::jarmod::{normalize_entry_name, sha1_file};
use super::modloader::JARMODS_DIR;

/// Limits for an instance export.
const MAX_ARCHIVE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 300_000;
const MAX_ENTRY_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;

/// A jar mod of the export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MmcJarMod {
    /// Entry name inside the zip.
    pub entry: String,
    /// Name shown by the source launcher.
    pub display: String,
    pub enabled: bool,
    pub before_loader: bool,
}

/// Something the user should know about an import (localized).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MmcNotice {
    /// A component Hermes does not install (LiteLoader, custom patches...).
    UnsupportedComponent { uid: String, name: String },
    /// A jar mod listed by a component but missing from the export.
    MissingJarMod { file: String },
    /// Old MultiMC instance: jar mod order guessed from file names.
    JarModOrderGuessed,
    /// "Replace Minecraft.jar" mapped to a jar mod applied first.
    CustomJar,
    /// More than one loader component; only the first is used.
    ExtraLoader { uid: String },
}

impl Localize for MmcNotice {
    fn message(&self) -> Message {
        match self {
            Self::UnsupportedComponent { uid, name } => Message::new("launch-legacy-mmc-unsupported-component")
                .arg("name", name.as_str())
                .arg("uid", uid.as_str()),
            Self::MissingJarMod { file } => {
                Message::new("launch-legacy-mmc-missing-jar-mod").arg("file", file.as_str())
            }
            Self::JarModOrderGuessed => Message::new("launch-legacy-mmc-order-guessed"),
            Self::CustomJar => Message::new("launch-legacy-mmc-custom-jar"),
            Self::ExtraLoader { uid } => Message::new("launch-legacy-mmc-extra-loader").arg("uid", uid.as_str()),
        }
    }
}

/// Fluent ids of [`MmcNotice`].
pub const NOTICE_IDS: &[&str] = &[
    "launch-legacy-mmc-unsupported-component",
    "launch-legacy-mmc-missing-jar-mod",
    "launch-legacy-mmc-order-guessed",
    "launch-legacy-mmc-custom-jar",
    "launch-legacy-mmc-extra-loader",
];

/// What an export contains (see [`inspect_mmc_zip`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MmcPack {
    /// Prefix of the instance folder inside the zip (`""` or `My Pack/`).
    pub root: String,
    pub name: Option<String>,
    pub game_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub jar_mods: Vec<MmcJarMod>,
    /// Game directory prefix inside the zip (`<root>minecraft/` or `<root>.minecraft/`).
    pub game_dir: Option<String>,
    /// Files under the game directory.
    pub game_files: usize,
    pub max_memory_mb: Option<u32>,
    pub min_memory_mb: Option<u32>,
    pub jvm_args: Vec<String>,
    pub notes: String,
    pub notices: Vec<MmcNotice>,
}

#[derive(Debug, Deserialize)]
struct PackFile {
    #[serde(default)]
    components: Vec<Component>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Component {
    uid: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    cached_version: Option<String>,
    #[serde(default)]
    cached_name: Option<String>,
    #[serde(default)]
    disabled: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Patch {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    jar_mods: Vec<PatchJarMod>,
}

#[derive(Debug, Deserialize)]
struct PatchJarMod {
    name: String,
    #[serde(rename = "MMC-filename", default)]
    filename: Option<String>,
    #[serde(rename = "MMC-displayname", default)]
    displayname: Option<String>,
}

/// Parses `instance.cfg` (INI-like; the `[General]` section header is ignored, quoted values
/// are unquoted).
pub fn parse_instance_cfg(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with('[') || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let mut v = v.trim().to_owned();
        if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
            v = v[1..v.len() - 1].replace("\\\"", "\"").replace("\\n", "\n").replace("\\\\", "\\");
        }
        out.insert(k.trim().to_owned(), v);
    }
    out
}

type Archive = ZipArchive<BufReader<File>>;

fn open(path: &Path) -> Result<Archive> {
    let len = std::fs::metadata(path).map_err(io_err(path))?.len();
    if len > MAX_ARCHIVE_BYTES {
        return Err(LegacyError::TooLarge { path: path.to_owned(), what: "file size", limit: MAX_ARCHIVE_BYTES });
    }
    let a = ZipArchive::new(BufReader::new(File::open(path).map_err(io_err(path))?))
        .map_err(|e| LegacyError::InvalidArchive { path: path.to_owned(), detail: e.to_string() })?;
    if a.len() > MAX_ENTRIES {
        return Err(LegacyError::TooLarge { path: path.to_owned(), what: "entry count", limit: MAX_ENTRIES as u64 });
    }
    Ok(a)
}

/// Normalized entry names → index (rejects unsafe names).
fn index(archive: &mut Archive, path: &Path) -> Result<BTreeMap<String, usize>> {
    let mut out = BTreeMap::new();
    for i in 0..archive.len() {
        let e = archive
            .by_index_raw(i)
            .map_err(|e| LegacyError::InvalidArchive { path: path.to_owned(), detail: e.to_string() })?;
        let raw = e.name().to_owned();
        let Some(n) = normalize_entry_name(&raw) else {
            return Err(LegacyError::InvalidArchive {
                path: path.to_owned(),
                detail: format!("unsafe entry name {raw:?}"),
            });
        };
        out.insert(n, i);
    }
    Ok(out)
}

fn invalid(detail: impl Into<String>) -> LegacyError {
    LegacyError::MmcInvalid { detail: detail.into() }
}

/// Where an instance is read from: an export zip, or the instance folder of an installed
/// MultiMC/Prism. Entry names are relative, `/`-separated and already checked (no `..`, no
/// absolute paths).
trait Source {
    fn names(&self) -> &BTreeSet<String>;
    fn read_text(&mut self, name: &str) -> Result<String>;
    /// Copies entry `name` to `dest`, adding its size to `total` (bounded by the size limits).
    fn copy(&mut self, name: &str, dest: &Path, total: &mut u64) -> Result<()>;
}

struct ZipSource {
    path: PathBuf,
    archive: Archive,
    index: BTreeMap<String, usize>,
    names: BTreeSet<String>,
}

impl ZipSource {
    fn open(path: &Path) -> Result<Self> {
        let mut archive = open(path)?;
        let index = index(&mut archive, path)?;
        let names = index.keys().cloned().collect();
        Ok(Self { path: path.to_owned(), archive, index, names })
    }

    fn entry(&mut self, name: &str) -> Result<zip::read::ZipFile<'_, BufReader<File>>> {
        let idx = *self.index.get(name).ok_or_else(|| invalid(format!("missing entry {name}")))?;
        self.archive
            .by_index(idx)
            .map_err(|e| LegacyError::InvalidArchive { path: self.path.clone(), detail: e.to_string() })
    }
}

impl Source for ZipSource {
    fn names(&self) -> &BTreeSet<String> {
        &self.names
    }

    fn read_text(&mut self, name: &str) -> Result<String> {
        let path = self.path.clone();
        let mut e = self.entry(name)?;
        let mut buf = Vec::new();
        (&mut e).take(MAX_TEXT_BYTES + 1).read_to_end(&mut buf).map_err(io_err(&path))?;
        if buf.len() as u64 > MAX_TEXT_BYTES {
            return Err(LegacyError::TooLarge { path, what: "entry size", limit: MAX_TEXT_BYTES });
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    fn copy(&mut self, name: &str, dest: &Path, total: &mut u64) -> Result<()> {
        let zip = self.path.clone();
        let mut e = self.entry(name)?;
        if e.size() > MAX_ENTRY_BYTES {
            return Err(LegacyError::TooLarge { path: zip, what: "entry size", limit: MAX_ENTRY_BYTES });
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        let mut out = File::create(dest).map_err(io_err(dest))?;
        let n = std::io::copy(&mut (&mut e).take(MAX_ENTRY_BYTES + 1), &mut out).map_err(io_err(dest))?;
        *total = total.saturating_add(n);
        if n > MAX_ENTRY_BYTES || *total > MAX_TOTAL_BYTES {
            return Err(LegacyError::TooLarge { path: zip, what: "total size", limit: MAX_TOTAL_BYTES });
        }
        Ok(())
    }
}

/// An instance folder on disk. Only regular files are listed: symbolic links (and junctions) are
/// skipped, never followed, so the import cannot be pointed outside the folder.
struct DirSource {
    root: PathBuf,
    names: BTreeSet<String>,
}

impl DirSource {
    fn open(root: &Path) -> Result<Self> {
        let mut names = BTreeSet::new();
        let mut stack = vec![(root.to_path_buf(), String::new())];
        while let Some((dir, prefix)) = stack.pop() {
            for e in std::fs::read_dir(&dir).map_err(io_err(&dir))? {
                let e = e.map_err(io_err(&dir))?;
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_symlink() || is_reparse_point(&e) {
                    continue;
                }
                let Some(file) = e.file_name().to_str().map(str::to_owned) else {
                    tracing::warn!(path = %e.path().display(), "skipping a file whose name is not valid UTF-8");
                    continue;
                };
                let name = format!("{prefix}{file}");
                if ft.is_dir() {
                    stack.push((e.path(), format!("{name}/")));
                } else if ft.is_file() && normalize_entry_name(&name).is_some() {
                    names.insert(name);
                    if names.len() > MAX_ENTRIES {
                        return Err(LegacyError::TooLarge {
                            path: root.to_owned(),
                            what: "file count",
                            limit: MAX_ENTRIES as u64,
                        });
                    }
                }
            }
        }
        Ok(Self { root: root.to_owned(), names })
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        if !self.names.contains(name) {
            return Err(invalid(format!("missing file {name}")));
        }
        Ok(self.root.join(name))
    }
}

/// Windows junctions and other reparse points are not reported as symlinks by `file_type`.
#[cfg(windows)]
fn is_reparse_point(e: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    std::fs::symlink_metadata(e.path()).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_reparse_point(_: &std::fs::DirEntry) -> bool {
    false
}

impl Source for DirSource {
    fn names(&self) -> &BTreeSet<String> {
        &self.names
    }

    fn read_text(&mut self, name: &str) -> Result<String> {
        let path = self.path(name)?;
        let len = std::fs::metadata(&path).map_err(io_err(&path))?.len();
        if len > MAX_TEXT_BYTES {
            return Err(LegacyError::TooLarge { path, what: "file size", limit: MAX_TEXT_BYTES });
        }
        let bytes = std::fs::read(&path).map_err(io_err(&path))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn copy(&mut self, name: &str, dest: &Path, total: &mut u64) -> Result<()> {
        let src = self.path(name)?;
        let len = std::fs::metadata(&src).map_err(io_err(&src))?.len();
        *total = total.saturating_add(len);
        if len > MAX_ENTRY_BYTES || *total > MAX_TOTAL_BYTES {
            return Err(LegacyError::TooLarge { path: src, what: "total size", limit: MAX_TOTAL_BYTES });
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        std::fs::copy(&src, dest).map_err(io_err(&src))?;
        Ok(())
    }
}

/// Reads an instance from `src` without copying anything.
fn inspect(src: &mut dyn Source) -> Result<MmcPack> {
    let names = src.names().clone();
    let cfg_entry = names
        .iter()
        .filter(|n| n.rsplit('/').next() == Some("instance.cfg"))
        .min_by_key(|n| n.matches('/').count())
        .cloned()
        .ok_or_else(|| invalid("no instance.cfg"))?;
    let root = cfg_entry.strip_suffix("instance.cfg").unwrap_or("").to_owned();
    let cfg = parse_instance_cfg(&src.read_text(&cfg_entry)?);
    let get = |k: &str| cfg.get(k).map(String::as_str).filter(|v| !v.is_empty());
    let mut notices = Vec::new();

    let mut game_version = get("IntendedVersion").unwrap_or("").to_owned();
    let mut loader = LoaderKind::Vanilla;
    let mut loader_version = None;
    let mut jar_mods = Vec::new();
    let mut loader_seen = false;

    let pack_entry = format!("{root}mmc-pack.json");
    if names.contains(&pack_entry) {
        let pack: PackFile =
            serde_json::from_str(&src.read_text(&pack_entry)?).map_err(|e| invalid(format!("mmc-pack.json: {e}")))?;
        for c in &pack.components {
            let version = c.version.clone().or_else(|| c.cached_version.clone()).filter(|v| !v.is_empty());
            let kind = match c.uid.as_str() {
                "net.minecraft" => {
                    if let Some(v) = version.clone() {
                        game_version = v;
                    }
                    continue;
                }
                "org.lwjgl" | "org.lwjgl3" | "net.fabricmc.intermediary" | "org.quiltmc.hashed" => continue,
                "net.minecraftforge" => Some(LoaderKind::Forge),
                "net.neoforged" => Some(LoaderKind::NeoForge),
                "net.fabricmc.fabric-loader" => Some(LoaderKind::Fabric),
                "org.quiltmc.quilt-loader" => Some(LoaderKind::Quilt),
                _ => None,
            };
            if let Some(kind) = kind {
                if c.disabled {
                    continue;
                }
                if loader_seen {
                    notices.push(MmcNotice::ExtraLoader { uid: c.uid.clone() });
                } else {
                    loader_seen = true;
                    loader = kind;
                    loader_version = version;
                }
                continue;
            }
            let patch_entry = format!("{root}patches/{}.json", c.uid);
            let patch: Patch = if names.contains(&patch_entry) {
                serde_json::from_str(&src.read_text(&patch_entry)?).unwrap_or_default()
            } else {
                Patch::default()
            };
            let display = c.cached_name.clone().or(patch.name.clone()).unwrap_or_else(|| c.uid.clone());
            if let Some(id) = c.uid.strip_prefix("org.multimc.jarmod.") {
                let files: Vec<(String, String)> = if patch.jar_mods.is_empty() {
                    vec![(format!("{id}.jar"), display.clone())]
                } else {
                    patch
                        .jar_mods
                        .iter()
                        .map(|j| {
                            let file = j.filename.clone().unwrap_or_else(|| {
                                let parts: Vec<&str> = j.name.split(':').collect();
                                format!("{}.jar", parts.get(1).copied().unwrap_or(id))
                            });
                            (file, j.displayname.clone().unwrap_or_else(|| display.clone()))
                        })
                        .collect()
                };
                for (file, shown) in files {
                    let entry = format!("{root}jarmods/{file}");
                    if file.contains(['/', '\\']) || !names.contains(&entry) {
                        notices.push(MmcNotice::MissingJarMod { file });
                        continue;
                    }
                    jar_mods.push(MmcJarMod {
                        entry,
                        display: shown,
                        enabled: !c.disabled,
                        before_loader: !loader_seen,
                    });
                }
            } else if c.uid == "customjar" {
                let entry = names
                    .iter()
                    .find(|n| n.starts_with(&format!("{root}libraries/customjar")) && n.ends_with(".jar"))
                    .cloned();
                match entry {
                    Some(entry) => {
                        jar_mods.insert(0, MmcJarMod { entry, display, enabled: !c.disabled, before_loader: true });
                        notices.push(MmcNotice::CustomJar);
                    }
                    None => notices.push(MmcNotice::MissingJarMod { file: "customjar".into() }),
                }
            } else if !c.disabled {
                notices.push(MmcNotice::UnsupportedComponent { uid: c.uid.clone(), name: display });
            }
        }
    } else {
        // Old MultiMC instance: jar mods in instMods/.
        let prefix = format!("{root}instMods/");
        let mut legacy: Vec<&String> = names.iter().filter(|n| n.starts_with(&prefix) && !n.ends_with('/')).collect();
        legacy.sort();
        if !legacy.is_empty() {
            notices.push(MmcNotice::JarModOrderGuessed);
        }
        for e in legacy {
            let display = e.rsplit('/').next().unwrap_or(e).to_owned();
            jar_mods.push(MmcJarMod { entry: e.clone(), display, enabled: true, before_loader: false });
        }
    }
    if game_version.is_empty() {
        return Err(invalid("unknown Minecraft version"));
    }

    let game_dir = [".minecraft/", "minecraft/"]
        .iter()
        .map(|d| format!("{root}{d}"))
        .find(|d| names.iter().any(|n| n.starts_with(d.as_str())));
    let game_files = game_dir
        .as_ref()
        .map_or(0, |d| names.iter().filter(|n| n.starts_with(d.as_str()) && !n.ends_with('/')).count());
    let flag = |k: &str| get(k).is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let mem = |k: &str| get(k).and_then(|v| v.parse::<u32>().ok()).filter(|m| *m >= 256);
    let (max_memory_mb, min_memory_mb) =
        if flag("OverrideMemory") { (mem("MaxMemAlloc"), mem("MinMemAlloc")) } else { (None, None) };
    let jvm_args = if flag("OverrideJavaArgs") {
        get("JvmArgs").map(|a| a.split_whitespace().map(str::to_owned).collect()).unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(MmcPack {
        root,
        name: get("name").map(str::to_owned),
        game_version,
        loader,
        loader_version,
        jar_mods,
        game_dir,
        game_files,
        max_memory_mb,
        min_memory_mb,
        jvm_args,
        notes: get("notes").unwrap_or("").to_owned(),
        notices,
    })
}

/// Reads an export without extracting anything (synchronous).
pub fn inspect_mmc_zip(path: &Path) -> Result<MmcPack> {
    inspect(&mut ZipSource::open(path)?)
}

/// Reads the folder of an instance of an installed MultiMC/Prism (the folder holding
/// `instance.cfg`) without copying anything (synchronous).
pub fn inspect_mmc_dir(dir: &Path) -> Result<MmcPack> {
    inspect(&mut DirSource::open(dir)?).map_err(folder_error)
}

/// Errors about an instance folder say "folder", not "export file".
fn folder_error(e: LegacyError) -> LegacyError {
    match e {
        LegacyError::MmcInvalid { detail } => LegacyError::MmcFolderInvalid { detail },
        other => other,
    }
}

/// Options of [`import_mmc_zip`] and [`import_mmc_dir`].
#[derive(Debug, Clone, Default)]
pub struct MmcImportOptions {
    /// Instance name (defaults to the export's `name`, then the file name).
    pub name: Option<String>,
    pub group: Option<GroupId>,
    pub icon: Option<String>,
    pub sandbox: Option<SandboxProfile>,
}

/// Result of [`import_mmc_zip`] and [`import_mmc_dir`].
#[derive(Debug, Clone)]
pub struct MmcImported {
    pub id: hermes_core::InstanceId,
    pub pack: MmcPack,
    /// The game directory held a Technic `bin/` layout that was applied.
    pub technic: bool,
}

/// Creates an instance from a MultiMC/Prism export (synchronous; run in `spawn_blocking`).
/// On failure the half-created instance is deleted.
pub fn import_mmc_zip(repo: &InstanceRepo, zip: &Path, opts: &MmcImportOptions) -> Result<MmcImported> {
    let fallback = zip.file_stem().map(|s| s.to_string_lossy().into_owned());
    import(repo, &mut ZipSource::open(zip)?, fallback, opts)
}

/// Creates an instance from the folder of an instance of an installed MultiMC/Prism (synchronous;
/// run in `spawn_blocking`). The source folder is only read: the game directory and jar mods are
/// copied. On failure the half-created instance is deleted.
pub fn import_mmc_dir(repo: &InstanceRepo, dir: &Path, opts: &MmcImportOptions) -> Result<MmcImported> {
    let fallback = dir.file_name().map(|s| s.to_string_lossy().into_owned());
    import(repo, &mut DirSource::open(dir)?, fallback, opts).map_err(folder_error)
}

fn import(
    repo: &InstanceRepo,
    src: &mut dyn Source,
    fallback_name: Option<String>,
    opts: &MmcImportOptions,
) -> Result<MmcImported> {
    let pack = inspect(src)?;
    let name = opts.name.clone().or_else(|| pack.name.clone()).or(fallback_name).unwrap_or_else(|| "Imported".into());
    let spec = NewInstance {
        name,
        group: opts.group.clone(),
        icon: opts.icon.clone(),
        game_version: pack.game_version.clone(),
        loader: pack.loader,
        loader_version: pack.loader_version.clone(),
        source: None,
    };
    let created = repo.create(spec).map_err(|e| invalid(format!("create instance: {e}")))?;
    let result = fill(repo, &created, src, &pack, opts);
    if result.is_err()
        && let Err(e) = repo.delete(&created.id)
    {
        tracing::warn!(error = %e, "could not remove the half-imported instance");
    }
    result.map(|technic| MmcImported { id: created.id.clone(), pack, technic })
}

fn fill(
    repo: &InstanceRepo,
    created: &hermes_instance::LoadedInstance,
    src: &mut dyn Source,
    pack: &MmcPack,
    opts: &MmcImportOptions,
) -> Result<bool> {
    let names = src.names().clone();
    let game_dir = created.game_dir();
    let mut total = 0u64;
    if let Some(prefix) = &pack.game_dir {
        for name in names.range(prefix.clone()..) {
            let Some(rel) = name.strip_prefix(prefix.as_str()) else { break };
            if rel.is_empty() || name.ends_with('/') {
                continue;
            }
            src.copy(name, &game_dir.join(rel), &mut total)?;
        }
    }
    let mut cfg: InstanceConfig = created.config.clone();
    let jar_dir = created.dir.join(JARMODS_DIR);
    for j in &pack.jar_mods {
        let file = j.entry.rsplit('/').next().unwrap_or("jarmod.jar");
        let dest = jar_dir.join(file);
        src.copy(&j.entry, &dest, &mut total)?;
        cfg.jar_mods.push(JarMod {
            path: format!("{JARMODS_DIR}/{file}"),
            source: Some(format!("import: {}", j.display)),
            sha1: Some(sha1_file(&dest)?),
            enabled: j.enabled,
            before_loader: j.before_loader,
        });
    }
    // Jar mods listed before the loader go first, the others keep their order.
    cfg.jar_mods.sort_by_key(|j| !j.before_loader);
    if pack.max_memory_mb.is_some() {
        cfg.java.max_memory_mb = pack.max_memory_mb;
        cfg.java.min_memory_mb = pack.min_memory_mb;
    }
    cfg.java.extra_jvm_args.extend(pack.jvm_args.iter().cloned());
    cfg.instance.notes = pack.notes.clone();
    if let Some(p) = opts.sandbox {
        cfg.sandbox.profile = p;
    }
    // Technic layout (bin/modpack.jar) inside a vanilla export.
    let mut technic = false;
    if cfg.loader.kind == LoaderKind::Vanilla && game_dir.join("bin").join("modpack.jar").is_file() {
        let detected = super::technic::detect_technic_pack(&game_dir, Some(&pack.game_version))?;
        super::technic::apply_to_config(&detected, &mut cfg, hermes_instance::repo::GAME_DIR)?;
        technic = true;
    }
    repo.save(&cfg).map_err(|e| invalid(format!("save instance: {e}")))?;
    Ok(technic)
}

/// Which launcher an installation folder belongs to (from its settings file).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmcLauncher {
    Prism,
    MultiMc,
    PolyMc,
    /// No settings file: the folder was taken as an instances folder.
    Unknown,
}

/// An instance found in a MultiMC/Prism installation (see [`find_mmc_instances`]). Read from
/// `instance.cfg` and `mmc-pack.json` only, so listing a large installation stays fast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MmcFound {
    /// The instance folder (holds `instance.cfg`).
    pub dir: PathBuf,
    /// Display name (`name` in `instance.cfg`, else the folder name).
    pub name: String,
    /// `None` when the instance does not say (it can still fail to import).
    pub game_version: Option<String>,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    /// Group in the source launcher (`instgroups.json`).
    pub group: Option<String>,
}

/// Instances of a MultiMC/Prism installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MmcInstall {
    pub launcher: MmcLauncher,
    /// The folder the instances were listed from.
    pub instances_dir: PathBuf,
    /// Sorted by name (case-insensitive).
    pub instances: Vec<MmcFound>,
}

/// Settings files of the launchers, with the launcher they identify.
const LAUNCHER_CONFIGS: &[(&str, MmcLauncher)] = &[
    ("prismlauncher.cfg", MmcLauncher::Prism),
    ("multimc.cfg", MmcLauncher::MultiMc),
    ("polymc.cfg", MmcLauncher::PolyMc),
];

/// Most instances listed from one folder (a sanity bound for hand-picked folders).
const MAX_LISTED: usize = 2_000;

/// Lists the instances of a MultiMC/Prism installation. `path` may be the launcher's folder (the
/// one with `prismlauncher.cfg`/`multimc.cfg`, whose `InstanceDir` is honored), its `instances`
/// folder, or a single instance folder. Nothing is written.
pub fn find_mmc_instances(path: &Path) -> Result<MmcInstall> {
    if path.join("instance.cfg").is_file() {
        let found = peek_instance(path, &BTreeMap::new())?;
        let instances_dir = path.parent().unwrap_or(path).to_owned();
        return Ok(MmcInstall { launcher: MmcLauncher::Unknown, instances_dir, instances: vec![found] });
    }
    let mut launcher = MmcLauncher::Unknown;
    let mut instances_dir = None;
    for (file, kind) in LAUNCHER_CONFIGS {
        let cfg_path = path.join(file);
        if !cfg_path.is_file() {
            continue;
        }
        launcher = *kind;
        let len = std::fs::metadata(&cfg_path).map_err(io_err(&cfg_path))?.len();
        let dir = if len <= MAX_TEXT_BYTES {
            let text = std::fs::read_to_string(&cfg_path).map_err(io_err(&cfg_path))?;
            parse_instance_cfg(&text).get("InstanceDir").filter(|v| !v.trim().is_empty()).cloned()
        } else {
            None
        };
        let dir = PathBuf::from(dir.unwrap_or_else(|| "instances".to_owned()));
        instances_dir = Some(if dir.is_absolute() { dir } else { path.join(dir) });
        break;
    }
    let instances_dir = match instances_dir {
        Some(d) => d,
        None if path.join("instances").is_dir() => path.join("instances"),
        None => path.to_owned(),
    };
    let groups = read_groups(&instances_dir);
    let mut instances = Vec::new();
    let entries = std::fs::read_dir(&instances_dir).map_err(io_err(&instances_dir))?;
    for e in entries.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        // `_LAUNCHER_TEMP`, `.tmp`, `_MMC_TEMP`: the launchers' scratch folders.
        if !ft.is_dir() || ft.is_symlink() || name.starts_with('.') || name.starts_with('_') {
            continue;
        }
        let dir = e.path();
        if !dir.join("instance.cfg").is_file() {
            continue;
        }
        match peek_instance(&dir, &groups) {
            Ok(found) => instances.push(found),
            Err(err) => tracing::warn!(dir = %dir.display(), error = %err, "skipping an unreadable instance"),
        }
        if instances.len() >= MAX_LISTED {
            break;
        }
    }
    if instances.is_empty() {
        return Err(LegacyError::MmcNoInstances { path: path.to_owned() });
    }
    instances.sort_by_key(|i| i.name.to_lowercase());
    Ok(MmcInstall { launcher, instances_dir, instances })
}

/// `instgroups.json`: `{"groups":{"<group>":{"instances":["<folder>",...]}}}` → folder → group.
fn read_groups(instances_dir: &Path) -> BTreeMap<String, String> {
    #[derive(Deserialize)]
    struct Groups {
        #[serde(default)]
        groups: BTreeMap<String, Group>,
    }
    #[derive(Deserialize)]
    struct Group {
        #[serde(default)]
        instances: Vec<String>,
    }
    let path = instances_dir.join("instgroups.json");
    let Ok(meta) = std::fs::metadata(&path) else { return BTreeMap::new() };
    if meta.len() > MAX_TEXT_BYTES {
        return BTreeMap::new();
    }
    let Ok(text) = std::fs::read_to_string(&path) else { return BTreeMap::new() };
    let Ok(parsed) = serde_json::from_str::<Groups>(&text) else { return BTreeMap::new() };
    let mut out = BTreeMap::new();
    for (group, g) in parsed.groups {
        for inst in g.instances {
            out.insert(inst, group.clone());
        }
    }
    out
}

/// Name, version and loader of an instance folder, from `instance.cfg` and `mmc-pack.json`.
fn peek_instance(dir: &Path, groups: &BTreeMap<String, String>) -> Result<MmcFound> {
    let read = |file: &str| -> Result<Option<String>> {
        let p = dir.join(file);
        if !p.is_file() {
            return Ok(None);
        }
        let len = std::fs::metadata(&p).map_err(io_err(&p))?.len();
        if len > MAX_TEXT_BYTES {
            return Err(LegacyError::TooLarge { path: p, what: "file size", limit: MAX_TEXT_BYTES });
        }
        Ok(Some(String::from_utf8_lossy(&std::fs::read(&p).map_err(io_err(&p))?).into_owned()))
    };
    let cfg = parse_instance_cfg(&read("instance.cfg")?.unwrap_or_default());
    let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut game_version = cfg.get("IntendedVersion").filter(|v| !v.is_empty()).cloned();
    let (mut loader, mut loader_version) = (LoaderKind::Vanilla, None);
    if let Some(text) = read("mmc-pack.json")? {
        let pack: PackFile = serde_json::from_str(&text).map_err(|e| invalid(format!("mmc-pack.json: {e}")))?;
        let mut loader_seen = false;
        for c in pack.components.iter().filter(|c| !c.disabled) {
            let version = c.version.clone().or_else(|| c.cached_version.clone()).filter(|v| !v.is_empty());
            let kind = match c.uid.as_str() {
                "net.minecraft" => {
                    game_version = version.or(game_version);
                    continue;
                }
                "net.minecraftforge" => LoaderKind::Forge,
                "net.neoforged" => LoaderKind::NeoForge,
                "net.fabricmc.fabric-loader" => LoaderKind::Fabric,
                "org.quiltmc.quilt-loader" => LoaderKind::Quilt,
                _ => continue,
            };
            if !loader_seen {
                loader_seen = true;
                (loader, loader_version) = (kind, version);
            }
        }
    }
    Ok(MmcFound {
        dir: dir.to_owned(),
        name: cfg.get("name").filter(|n| !n.trim().is_empty()).cloned().unwrap_or_else(|| folder.clone()),
        game_version,
        loader,
        loader_version,
        group: groups.get(&folder).cloned(),
    })
}

/// Path of the instance's jar mod folder.
pub fn jarmods_dir(instance_dir: &Path) -> PathBuf {
    instance_dir.join(JARMODS_DIR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy::jarmod::tests::write_zip;

    const PACK: &str = r#"{"components":[
        {"cachedName":"LWJGL 2","uid":"org.lwjgl","version":"2.9.0","dependencyOnly":true},
        {"cachedName":"Minecraft","uid":"net.minecraft","version":"1.2.5","important":true},
        {"cachedName":"ModLoader","uid":"org.multimc.jarmod.aaaa"},
        {"cachedName":"Forge","uid":"net.minecraftforge","version":"3.2.3.108"},
        {"cachedName":"Some mod (jar mod)","uid":"org.multimc.jarmod.bbbb"},
        {"cachedName":"Off","uid":"org.multimc.jarmod.cccc","disabled":true},
        {"cachedName":"LiteLoader","uid":"com.mumfrey.liteloader","version":"1.5.2"}
    ],"formatVersion":1}"#;
    const PATCH_A: &str = r#"{"formatVersion":1,"jarMods":[{"MMC-displayname":"ModLoader 1.2.5","MMC-filename":"aaaa.jar","MMC-hint":"local","name":"org.multimc.jarmods:aaaa:1"}],"name":"ModLoader","uid":"org.multimc.jarmod.aaaa"}"#;

    fn export(dir: &Path) -> PathBuf {
        let zip = dir.join("Old Pack.zip");
        write_zip(
            &zip,
            &[
                ("Old Pack/instance.cfg", b"[General]\nInstanceType=OneSix\nname=\"Old \\\"Pack\\\"\"\nOverrideMemory=true\nMaxMemAlloc=3072\nMinMemAlloc=512\nOverrideJavaArgs=true\nJvmArgs=-Dfoo=1 -Dbar=2\nnotes=hello\n"),
                ("Old Pack/mmc-pack.json", PACK.as_bytes()),
                ("Old Pack/patches/org.multimc.jarmod.aaaa.json", PATCH_A.as_bytes()),
                ("Old Pack/jarmods/aaaa.jar", b"PK-not-checked-here"),
                ("Old Pack/jarmods/bbbb.jar", b"bbbb"),
                ("Old Pack/.minecraft/options.txt", b"music:0.5"),
                ("Old Pack/.minecraft/mods/x.zip", b"x"),
            ],
        );
        zip
    }

    #[test]
    fn cfg_parser() {
        let c = parse_instance_cfg("[General]\nname=\"A \\\"b\\\"\"\nx=1\r\nnotes=\n");
        assert_eq!(c["name"], "A \"b\"");
        assert_eq!(c["x"], "1");
    }

    #[test]
    fn inspects_components_and_jar_mods() {
        let d = tempfile::tempdir().unwrap();
        let p = inspect_mmc_zip(&export(d.path())).unwrap();
        assert_eq!(p.root, "Old Pack/");
        assert_eq!(p.name.as_deref(), Some("Old \"Pack\""));
        assert_eq!(
            (p.game_version.as_str(), p.loader, p.loader_version.as_deref()),
            ("1.2.5", LoaderKind::Forge, Some("3.2.3.108"))
        );
        let mods: Vec<(&str, bool, bool)> =
            p.jar_mods.iter().map(|j| (j.entry.as_str(), j.enabled, j.before_loader)).collect();
        assert_eq!(mods, [("Old Pack/jarmods/aaaa.jar", true, true), ("Old Pack/jarmods/bbbb.jar", true, false)]);
        assert_eq!(p.jar_mods[0].display, "ModLoader 1.2.5");
        assert!(p.notices.contains(&MmcNotice::MissingJarMod { file: "cccc.jar".into() }));
        assert!(
            p.notices
                .iter()
                .any(|n| matches!(n, MmcNotice::UnsupportedComponent { uid, .. } if uid == "com.mumfrey.liteloader"))
        );
        assert_eq!(p.game_dir.as_deref(), Some("Old Pack/.minecraft/"));
        assert_eq!(p.game_files, 2);
        assert_eq!((p.max_memory_mb, p.min_memory_mb), (Some(3072), Some(512)));
        assert_eq!(p.jvm_args, ["-Dfoo=1", "-Dbar=2"]);
    }

    #[test]
    fn imports_into_a_new_instance() {
        let d = tempfile::tempdir().unwrap();
        let zip = export(d.path());
        let dirs = hermes_store::DataDirs::at(d.path().join("data"));
        dirs.ensure().unwrap();
        let repo = InstanceRepo::new(dirs);
        let imported = import_mmc_zip(&repo, &zip, &MmcImportOptions::default()).unwrap();
        let li = repo.load(&imported.id).unwrap();
        assert_eq!(li.config.game.version, "1.2.5");
        assert_eq!(li.config.loader.kind, LoaderKind::Forge);
        assert_eq!(li.config.jar_mods.len(), 2);
        assert_eq!(li.config.jar_mods[0].path, "jarmods/aaaa.jar");
        assert!(li.config.jar_mods[0].before_loader);
        assert!(li.dir.join("jarmods/bbbb.jar").is_file());
        assert_eq!(std::fs::read(li.game_dir().join("options.txt")).unwrap(), b"music:0.5");
        assert!(li.game_dir().join("mods/x.zip").is_file());
        assert_eq!(li.config.java.max_memory_mb, Some(3072));
        assert!(li.config.java.extra_jvm_args.contains(&"-Dfoo=1".to_owned()));
    }

    /// An installed Prism: settings file with a custom `InstanceDir`, groups, a scratch folder.
    fn install(root: &Path) {
        std::fs::write(root.join("prismlauncher.cfg"), "[General]\nInstanceDir=insts\n").unwrap();
        let a = root.join("insts/Old Pack");
        for (rel, data) in [
            ("instance.cfg", "[General]\nname=Old Pack\nOverrideMemory=true\nMaxMemAlloc=3072\n".as_bytes()),
            ("mmc-pack.json", PACK.as_bytes()),
            ("patches/org.multimc.jarmod.aaaa.json", PATCH_A.as_bytes()),
            ("jarmods/aaaa.jar", b"aaaa"),
            ("jarmods/bbbb.jar", b"bbbb"),
            (".minecraft/options.txt", b"music:0.5"),
            (".minecraft/mods/x.jar", b"x"),
        ] {
            let p = a.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, data).unwrap();
        }
        let b = root.join("insts/fabric1");
        std::fs::create_dir_all(b.join("minecraft")).unwrap();
        std::fs::write(b.join("instance.cfg"), "name=\"A Fabric\"\n").unwrap();
        std::fs::write(
            b.join("mmc-pack.json"),
            r#"{"components":[{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.5"}]}"#,
        )
        .unwrap();
        std::fs::create_dir_all(root.join("insts/_LAUNCHER_TEMP/x")).unwrap();
        std::fs::write(root.join("insts/_LAUNCHER_TEMP/x/instance.cfg"), "name=temp").unwrap();
        std::fs::write(
            root.join("insts/instgroups.json"),
            r#"{"formatVersion":"1","groups":{"Modded":{"hidden":false,"instances":["fabric1"]}}}"#,
        )
        .unwrap();
    }

    #[test]
    fn finds_instances_of_an_installation() {
        let d = tempfile::tempdir().unwrap();
        install(d.path());
        let found = find_mmc_instances(d.path()).unwrap();
        assert_eq!(found.launcher, MmcLauncher::Prism);
        assert_eq!(found.instances_dir, d.path().join("insts"));
        let summary: Vec<_> = found
            .instances
            .iter()
            .map(|i| (i.name.as_str(), i.game_version.as_deref(), i.loader, i.group.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                ("A Fabric", Some("1.21.1"), LoaderKind::Fabric, Some("Modded")),
                ("Old Pack", Some("1.2.5"), LoaderKind::Forge, None),
            ]
        );
        // The instances folder and a single instance folder work too.
        assert_eq!(find_mmc_instances(&d.path().join("insts")).unwrap().instances.len(), 2);
        let one = find_mmc_instances(&d.path().join("insts/fabric1")).unwrap();
        assert_eq!(one.instances.len(), 1);
        let empty = tempfile::tempdir().unwrap();
        assert!(matches!(find_mmc_instances(empty.path()), Err(LegacyError::MmcNoInstances { .. })));
    }

    #[test]
    fn imports_an_instance_folder() {
        let d = tempfile::tempdir().unwrap();
        install(d.path());
        let src = d.path().join("insts/Old Pack");
        let p = inspect_mmc_dir(&src).unwrap();
        assert_eq!(p.root, "");
        assert_eq!(p.game_dir.as_deref(), Some(".minecraft/"));
        assert_eq!(p.game_files, 2);
        let dirs = hermes_store::DataDirs::at(d.path().join("data"));
        dirs.ensure().unwrap();
        let repo = InstanceRepo::new(dirs);
        let imported = import_mmc_dir(&repo, &src, &MmcImportOptions::default()).unwrap();
        let li = repo.load(&imported.id).unwrap();
        assert_eq!(li.config.instance.name, "Old Pack");
        assert_eq!((li.config.game.version.as_str(), li.config.loader.kind), ("1.2.5", LoaderKind::Forge));
        assert_eq!(li.config.jar_mods.len(), 2);
        assert!(li.game_dir().join("mods/x.jar").is_file());
        assert_eq!(li.config.java.max_memory_mb, Some(3072));
        // The source is left untouched.
        assert!(src.join(".minecraft/options.txt").is_file());
        let empty = tempfile::tempdir().unwrap();
        assert!(matches!(inspect_mmc_dir(empty.path()), Err(LegacyError::MmcFolderInvalid { .. })));
    }

    #[test]
    fn legacy_instance_and_garbage() {
        let d = tempfile::tempdir().unwrap();
        let zip = d.path().join("legacy.zip");
        write_zip(
            &zip,
            &[
                ("instance.cfg", b"InstanceType=Legacy\nIntendedVersion=1.5.2\nname=Legacy\n"),
                ("instMods/b.zip", b"b"),
                ("instMods/a.zip", b"a"),
                ("minecraft/saves/w/level.dat", b"x"),
            ],
        );
        let p = inspect_mmc_zip(&zip).unwrap();
        assert_eq!(p.game_version, "1.5.2");
        assert_eq!(p.jar_mods.iter().map(|j| j.display.as_str()).collect::<Vec<_>>(), ["a.zip", "b.zip"]);
        assert!(p.notices.contains(&MmcNotice::JarModOrderGuessed));
        assert_eq!(p.game_dir.as_deref(), Some("minecraft/"));

        let none = d.path().join("none.zip");
        write_zip(&none, &[("readme.txt", b"x")]);
        assert!(matches!(inspect_mmc_zip(&none), Err(LegacyError::MmcInvalid { .. })));
        let evil = d.path().join("evil.zip");
        write_zip(&evil, &[("instance.cfg", b"IntendedVersion=1.2.5"), ("../x", b"x")]);
        assert!(inspect_mmc_zip(&evil).is_err());
    }
}
