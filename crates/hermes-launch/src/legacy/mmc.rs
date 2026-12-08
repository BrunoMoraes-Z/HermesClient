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

use std::collections::BTreeMap;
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

fn read_text(archive: &mut Archive, path: &Path, idx: usize) -> Result<String> {
    let mut e = archive
        .by_index(idx)
        .map_err(|e| LegacyError::InvalidArchive { path: path.to_owned(), detail: e.to_string() })?;
    let mut buf = Vec::new();
    (&mut e).take(MAX_TEXT_BYTES + 1).read_to_end(&mut buf).map_err(io_err(path))?;
    if buf.len() as u64 > MAX_TEXT_BYTES {
        return Err(LegacyError::TooLarge { path: path.to_owned(), what: "entry size", limit: MAX_TEXT_BYTES });
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn invalid(detail: impl Into<String>) -> LegacyError {
    LegacyError::MmcInvalid { detail: detail.into() }
}

/// Reads an export without extracting anything (synchronous).
pub fn inspect_mmc_zip(path: &Path) -> Result<MmcPack> {
    let mut archive = open(path)?;
    let names = index(&mut archive, path)?;
    let cfg_entry = names
        .keys()
        .filter(|n| n.rsplit('/').next() == Some("instance.cfg"))
        .min_by_key(|n| n.matches('/').count())
        .cloned()
        .ok_or_else(|| invalid("no instance.cfg"))?;
    let root = cfg_entry.strip_suffix("instance.cfg").unwrap_or("").to_owned();
    let cfg = parse_instance_cfg(&read_text(&mut archive, path, names[&cfg_entry])?);
    let get = |k: &str| cfg.get(k).map(String::as_str).filter(|v| !v.is_empty());
    let mut notices = Vec::new();

    let mut game_version = get("IntendedVersion").unwrap_or("").to_owned();
    let mut loader = LoaderKind::Vanilla;
    let mut loader_version = None;
    let mut jar_mods = Vec::new();
    let mut loader_seen = false;

    if let Some(&pack_idx) = names.get(&format!("{root}mmc-pack.json")) {
        let pack: PackFile = serde_json::from_str(&read_text(&mut archive, path, pack_idx)?)
            .map_err(|e| invalid(format!("mmc-pack.json: {e}")))?;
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
            let patch: Patch = match names.get(&format!("{root}patches/{}.json", c.uid)) {
                Some(&i) => serde_json::from_str(&read_text(&mut archive, path, i)?).unwrap_or_default(),
                None => Patch::default(),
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
                    if file.contains(['/', '\\']) || !names.contains_key(&entry) {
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
                    .keys()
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
        let mut legacy: Vec<&String> = names.keys().filter(|n| n.starts_with(&prefix) && !n.ends_with('/')).collect();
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
        .find(|d| names.keys().any(|n| n.starts_with(d.as_str())));
    let game_files = game_dir
        .as_ref()
        .map_or(0, |d| names.keys().filter(|n| n.starts_with(d.as_str()) && !n.ends_with('/')).count());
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

/// Options of [`import_mmc_zip`].
#[derive(Debug, Clone, Default)]
pub struct MmcImportOptions {
    /// Instance name (defaults to the export's `name`, then the file name).
    pub name: Option<String>,
    pub group: Option<GroupId>,
    pub icon: Option<String>,
    pub sandbox: Option<SandboxProfile>,
}

/// Result of [`import_mmc_zip`].
#[derive(Debug, Clone)]
pub struct MmcImported {
    pub id: hermes_core::InstanceId,
    pub pack: MmcPack,
    /// The game directory held a Technic `bin/` layout that was applied.
    pub technic: bool,
}

fn copy_entry(archive: &mut Archive, zip: &Path, idx: usize, dest: &Path, total: &mut u64) -> Result<()> {
    let mut e = archive
        .by_index(idx)
        .map_err(|e| LegacyError::InvalidArchive { path: zip.to_owned(), detail: e.to_string() })?;
    if e.size() > MAX_ENTRY_BYTES {
        return Err(LegacyError::TooLarge { path: zip.to_owned(), what: "entry size", limit: MAX_ENTRY_BYTES });
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    let mut out = File::create(dest).map_err(io_err(dest))?;
    let n = std::io::copy(&mut (&mut e).take(MAX_ENTRY_BYTES + 1), &mut out).map_err(io_err(dest))?;
    *total = total.saturating_add(n);
    if n > MAX_ENTRY_BYTES || *total > MAX_TOTAL_BYTES {
        return Err(LegacyError::TooLarge { path: zip.to_owned(), what: "total size", limit: MAX_TOTAL_BYTES });
    }
    Ok(())
}

/// Creates an instance from a MultiMC/Prism export (synchronous; run in `spawn_blocking`).
/// On failure the half-created instance is deleted.
pub fn import_mmc_zip(repo: &InstanceRepo, zip: &Path, opts: &MmcImportOptions) -> Result<MmcImported> {
    let pack = inspect_mmc_zip(zip)?;
    let name = opts
        .name
        .clone()
        .or_else(|| pack.name.clone())
        .or_else(|| zip.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "Imported".into());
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
    let result = fill(repo, &created, zip, &pack, opts);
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
    zip: &Path,
    pack: &MmcPack,
    opts: &MmcImportOptions,
) -> Result<bool> {
    let mut archive = open(zip)?;
    let names = index(&mut archive, zip)?;
    let game_dir = created.game_dir();
    let mut total = 0u64;
    if let Some(prefix) = &pack.game_dir {
        for (name, &idx) in names.range(prefix.clone()..) {
            let Some(rel) = name.strip_prefix(prefix.as_str()) else { break };
            if rel.is_empty() || name.ends_with('/') {
                continue;
            }
            copy_entry(&mut archive, zip, idx, &game_dir.join(rel), &mut total)?;
        }
    }
    let mut cfg: InstanceConfig = created.config.clone();
    let jar_dir = created.dir.join(JARMODS_DIR);
    for j in &pack.jar_mods {
        let file = j.entry.rsplit('/').next().unwrap_or("jarmod.jar");
        let dest = jar_dir.join(file);
        copy_entry(&mut archive, zip, names[&j.entry], &dest, &mut total)?;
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
