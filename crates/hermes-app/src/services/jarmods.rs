//! Instance → Content → Jar mods (legacy versions): bridge to `hermes_launch::legacy::modloader`.
//!
//! The list lives in `instance.toml` (`InstanceConfig::jar_mods`); entries are identified by their
//! relative `path`. Everything here is pure or blocking; the UI runs the blocking parts through
//! `rt::spawn_blocking` or jobs and saves the edited config through `InstanceList::save_config`.
//!
//! Display order is the effective launch order: entries applied before the loader
//! (`before_loader`, e.g. ModLoader under early Forge) first, then the rest, each group in list
//! order. Reordering never crosses that boundary.

use std::path::{Path, PathBuf};

use hermes_core::instance::{InstanceConfig, JarMod};
use hermes_instance::{InstanceError, Trash};
use hermes_launch::legacy::modloader::{self, AddedJarMod, JarModKind, ModLoaderMpRelease};
use hermes_launch::legacy::{LegacyError, resolve_jar_mod_path};

/// Where a jar mod came from (display only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JarModOrigin {
    /// Added by the user ("Add to Minecraft.jar…").
    User,
    /// Downloaded from the Modrinth archive (ModLoaderMP).
    Modrinth,
    /// Part of a Technic pack (`bin/modpack.jar`).
    Technic,
    /// Imported (MultiMC/Prism export, URL...).
    Imported,
}

impl JarModOrigin {
    pub fn from_source(source: Option<&str>) -> Self {
        match source.map(str::trim) {
            None | Some("") | Some("user") => Self::User,
            Some(s) if s.starts_with("modrinth:") => Self::Modrinth,
            Some("technic") => Self::Technic,
            Some(_) => Self::Imported,
        }
    }
}

/// What the row reports about the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JarModStatus {
    /// An archived official ModLoader release for this Minecraft version.
    Verified,
    /// A ModLoader build for another Minecraft version.
    Mismatch { built_for: String },
    /// ModLoader, but not a known release.
    UnknownBuild,
    /// ModLoaderMP without ModLoader in the list.
    NeedsModLoader,
    /// The file listed in `instance.toml` is gone.
    Missing,
    /// Not a readable zip/jar (or unsafe path).
    Invalid,
    /// Any other jar mod, readable.
    Ok,
}

/// One row of the jar mods list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JarModVm {
    /// Relative path in `instance.toml` (identity).
    pub path: String,
    pub file_name: String,
    pub enabled: bool,
    pub before_loader: bool,
    pub origin: JarModOrigin,
    /// `None` when the file could not be read.
    pub kind: Option<JarModKind>,
    /// Version text found in `ModLoader.class` (`1.2.5`, `Beta 1.7.3`).
    pub version: Option<String>,
    pub status: JarModStatus,
    pub size: u64,
    /// Absolute path (reveal in the file manager). `None` in mock mode.
    pub abs: Option<PathBuf>,
}

/// Minecraft versions from the jar mod era: alpha/beta/classic ids and releases ≤ 1.5.2.
pub fn is_legacy_game(version: &str) -> bool {
    let v = version.trim();
    let old_id = |p: &str| v.strip_prefix(p).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    old_id("a")
        || old_id("b")
        || old_id("c")
        || v.starts_with("rd-")
        || v.starts_with("inf-")
        || hermes_launch::forge::is_jar_mod_era(v)
}

/// Should the instance show the Jar mods section? Legacy versions, or any instance that already
/// lists jar mods (imported packs).
pub fn applicable(game_version: &str, cfg: Option<&InstanceConfig>) -> bool {
    is_legacy_game(game_version) || cfg.is_some_and(|c| !c.jar_mods.is_empty())
}

/// Indexes of `list` in display (effective) order.
pub fn display_order(list: &[JarMod]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..list.len()).collect();
    idx.sort_by_key(|&i| !list[i].before_loader);
    idx
}

/// Reads the list with file inspection (blocking: hashes and opens every file).
pub fn load(instance_dir: &Path, cfg: &InstanceConfig) -> Vec<JarModVm> {
    let mut rows: Vec<JarModVm> = display_order(&cfg.jar_mods)
        .into_iter()
        .map(|i| inspect_row(instance_dir, &cfg.jar_mods[i], &cfg.game.version))
        .collect();
    let has_modloader = rows.iter().any(|r| r.enabled && r.kind == Some(JarModKind::ModLoader));
    for r in rows.iter_mut() {
        if r.kind == Some(JarModKind::ModLoaderMp) && !has_modloader && r.status == JarModStatus::Ok {
            r.status = JarModStatus::NeedsModLoader;
        }
    }
    rows
}

fn inspect_row(instance_dir: &Path, j: &JarMod, game: &str) -> JarModVm {
    let file_name = Path::new(&j.path).file_name().map_or_else(|| j.path.clone(), |n| n.to_string_lossy().into_owned());
    let mut row = JarModVm {
        path: j.path.clone(),
        file_name,
        enabled: j.enabled,
        before_loader: j.before_loader,
        origin: JarModOrigin::from_source(j.source.as_deref()),
        kind: None,
        version: None,
        status: JarModStatus::Invalid,
        size: 0,
        abs: None,
    };
    let Ok(abs) = resolve_jar_mod_path(instance_dir, &j.path) else { return row };
    row.abs = Some(abs.clone());
    let Ok(meta) = std::fs::metadata(&abs) else {
        row.status = JarModStatus::Missing;
        return row;
    };
    row.size = meta.len();
    let Ok(info) = modloader::inspect_jar_mod(&abs) else { return row };
    row.kind = Some(info.kind);
    row.version = info.modloader_version.clone();
    row.status = match (&info.game, info.kind) {
        (Some(g), _) if g != game => JarModStatus::Mismatch { built_for: g.clone() },
        (_, JarModKind::ModLoader) if info.known.is_some() => JarModStatus::Verified,
        (_, JarModKind::ModLoader) => JarModStatus::UnknownBuild,
        _ => JarModStatus::Ok,
    };
    row
}

/// "Add to Minecraft.jar…": validates and copies `src`, returns the edited config to save.
pub fn add(
    instance_dir: &Path,
    cfg: &InstanceConfig,
    src: &Path,
) -> Result<(InstanceConfig, AddedJarMod), LegacyError> {
    let mut cfg = cfg.clone();
    let added = modloader::add_jar_mod(instance_dir, &mut cfg, src, None)?;
    Ok((cfg, added))
}

/// The ModLoaderMP build offered for this instance, unless it is already listed.
pub fn modloader_mp_offer(game_version: &str, rows: &[JarModVm]) -> Option<&'static ModLoaderMpRelease> {
    if rows.iter().any(|r| r.kind == Some(JarModKind::ModLoaderMp)) {
        return None;
    }
    modloader::modloader_mp_for(game_version)
}

/// Moves the entry one place up/down in display order, within its group (before/after the
/// loader). Returns `false` when it cannot move.
pub fn move_entry(cfg: &mut InstanceConfig, path: &str, up: bool) -> bool {
    let order = display_order(&cfg.jar_mods);
    let Some(pos) = order.iter().position(|&i| cfg.jar_mods[i].path == path) else { return false };
    let other = if up { pos.checked_sub(1) } else { Some(pos + 1).filter(|p| *p < order.len()) };
    let Some(other) = other else { return false };
    let (a, b) = (order[pos], order[other]);
    if cfg.jar_mods[a].before_loader != cfg.jar_mods[b].before_loader {
        return false;
    }
    cfg.jar_mods.swap(a, b);
    true
}

/// Can the entry move up/down? (`(up, down)`)
pub fn can_move(rows: &[JarModVm], index: usize) -> (bool, bool) {
    let Some(r) = rows.get(index) else { return (false, false) };
    let up = index > 0 && rows[index - 1].before_loader == r.before_loader;
    let down = rows.get(index + 1).is_some_and(|n| n.before_loader == r.before_loader);
    (up, down)
}

pub fn set_enabled(cfg: &mut InstanceConfig, path: &str, enabled: bool) -> bool {
    match cfg.jar_mods.iter_mut().find(|j| j.path == path) {
        Some(j) if j.enabled != enabled => {
            j.enabled = enabled;
            true
        }
        _ => false,
    }
}

/// A removed entry, for "Undo".
#[derive(Debug, Clone)]
pub struct Removed {
    pub entry: JarMod,
    pub index: usize,
    /// `(trashed, original)` when the file was moved to the trash.
    pub file: Option<(PathBuf, PathBuf)>,
}

/// Removes the entry from the list; files Hermes copied (`jarmods/`) go to the trash, files that
/// belong to something else (a Technic `bin/modpack.jar`) stay. Blocking.
pub fn remove(
    instance_dir: &Path,
    cfg: &mut InstanceConfig,
    path: &str,
    trash: &Trash,
) -> Result<Option<Removed>, InstanceError> {
    let Some(index) = cfg.jar_mods.iter().position(|j| j.path == path) else { return Ok(None) };
    let owned = path.starts_with(&format!("{}/", modloader::JARMODS_DIR));
    let mut file = None;
    if owned
        && let Ok(abs) = resolve_jar_mod_path(instance_dir, path)
        && abs.is_file()
    {
        let trashed = trash.put(&abs)?;
        file = Some((trashed, abs));
    }
    let entry = cfg.jar_mods.remove(index);
    Ok(Some(Removed { entry, index, file }))
}

/// Undo of [`remove`]: puts the file back and returns the entry to its position.
pub fn restore(cfg: &mut InstanceConfig, removed: &Removed, trash: &Trash) -> Result<(), InstanceError> {
    if let Some((trashed, original)) = &removed.file {
        trash.restore(trashed, original)?;
    }
    if !cfg.jar_mods.iter().any(|j| j.path == removed.entry.path) {
        let at = removed.index.min(cfg.jar_mods.len());
        cfg.jar_mods.insert(at, removed.entry.clone());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    fn cfg(game: &str) -> InstanceConfig {
        serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "instance": { "id": "old-1a2b", "name": "Old", "created": "2026-12-07T00:00:00Z" },
            "game": { "version": game }
        }))
        .unwrap()
    }

    /// Minimal class file whose constant pool holds `strings` (UTF-8 entries).
    fn fake_class(strings: &[&str]) -> Vec<u8> {
        let mut pool: Vec<u8> = Vec::new();
        let mut count: u16 = 1;
        for s in strings {
            pool.push(1);
            pool.extend((s.len() as u16).to_be_bytes());
            pool.extend(s.as_bytes());
            count += 1;
        }
        pool.extend([7u8, 0, 1]);
        count += 1;
        let mut out = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 50];
        out.extend(count.to_be_bytes());
        out.extend(pool);
        out.extend([0u8; 10]);
        out
    }

    fn write_zip(path: &Path, entries: &[(&str, Vec<u8>)]) {
        let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, data) in entries {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
    }

    fn modloader_zip(path: &Path, version_text: &str) {
        write_zip(path, &[("ModLoader.class", fake_class(&[version_text])), ("BaseMod.class", fake_class(&[]))]);
    }

    #[test]
    fn legacy_detection() {
        for v in ["b1.7.3", "a1.2.6", "c0.30_01c", "rd-132211", "inf-20100618", "1.2.5", "1.5.2", "1.4"] {
            assert!(is_legacy_game(v), "{v}");
        }
        for v in ["1.6.1", "1.7.10", "1.21.1", "25w14a", "beta", ""] {
            assert!(!is_legacy_game(v), "{v}");
        }
        let mut c = cfg("1.7.10");
        assert!(!applicable("1.7.10", Some(&c)));
        c.jar_mods.push(JarMod {
            path: "jarmods/x.zip".into(),
            source: None,
            sha1: None,
            enabled: true,
            before_loader: false,
        });
        assert!(applicable("1.7.10", Some(&c)));
        assert!(applicable("1.2.5", None));
    }

    #[test]
    fn origin_from_source() {
        assert_eq!(JarModOrigin::from_source(None), JarModOrigin::User);
        assert_eq!(JarModOrigin::from_source(Some("user")), JarModOrigin::User);
        assert_eq!(JarModOrigin::from_source(Some("modrinth:modloadermp/1.2.5-v1")), JarModOrigin::Modrinth);
        assert_eq!(JarModOrigin::from_source(Some("technic")), JarModOrigin::Technic);
        assert_eq!(JarModOrigin::from_source(Some("https://example.invalid/a.zip")), JarModOrigin::Imported);
    }

    #[test]
    fn add_load_reorder_toggle_remove_restore() {
        let inst = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let trash = Trash::new(inst.path().join("trash-root"));
        let mut c = cfg("1.2.5");

        // A plain mod first, then a ModLoader built for another version: ModLoader goes first.
        let other = src.path().join("Rei's Minimap.zip");
        write_zip(&other, &[("mod_ReiMinimap.class", fake_class(&["x"]))]);
        let (c2, added) = add(inst.path(), &c, &other).unwrap();
        c = c2;
        assert_eq!(added.info.kind, JarModKind::Other);
        let ml = src.path().join("ModLoader 1.2.4.zip");
        modloader_zip(&ml, "ModLoader 1.2.4");
        let (c2, _) = add(inst.path(), &c, &ml).unwrap();
        c = c2;

        let rows = load(inst.path(), &c);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].kind, Some(JarModKind::ModLoader));
        assert!(rows[0].before_loader);
        assert_eq!(rows[0].version.as_deref(), Some("1.2.4"));
        assert_eq!(rows[0].status, JarModStatus::Mismatch { built_for: "1.2.4".into() });
        assert_eq!(rows[1].status, JarModStatus::Ok);
        assert_eq!(rows[1].origin, JarModOrigin::User);
        assert!(rows[1].size > 0);

        // ModLoader cannot move below the boundary; the plain mod cannot move above it.
        assert_eq!(can_move(&rows, 0), (false, false));
        assert!(!move_entry(&mut c, &rows[0].path, false));
        assert!(!move_entry(&mut c, &rows[1].path, true));

        // A second plain mod can swap with the first.
        let third = src.path().join("TooManyItems.zip");
        write_zip(&third, &[("TMI.class", fake_class(&["y"]))]);
        let (c2, _) = add(inst.path(), &c, &third).unwrap();
        c = c2;
        let rows = load(inst.path(), &c);
        assert_eq!(rows[2].file_name, "TooManyItems.zip");
        assert_eq!(can_move(&rows, 2), (true, false));
        assert!(move_entry(&mut c, &rows[2].path, true));
        let rows = load(inst.path(), &c);
        assert_eq!(rows[1].file_name, "TooManyItems.zip");

        assert!(set_enabled(&mut c, &rows[1].path, false));
        assert!(!set_enabled(&mut c, &rows[1].path, false));
        assert!(!load(inst.path(), &c)[1].enabled);

        // Remove (file goes to the trash) and undo.
        let path = rows[1].path.clone();
        let removed = remove(inst.path(), &mut c, &path, &trash).unwrap().unwrap();
        assert_eq!(c.jar_mods.len(), 2);
        let (_, original) = removed.file.clone().unwrap();
        assert!(!original.exists());
        restore(&mut c, &removed, &trash).unwrap();
        assert!(original.exists());
        assert_eq!(load(inst.path(), &c)[1].path, path);

        // A missing file shows as missing.
        std::fs::remove_file(&original).unwrap();
        assert_eq!(load(inst.path(), &c)[1].status, JarModStatus::Missing);
    }

    #[test]
    fn non_owned_files_stay_on_remove() {
        let inst = tempfile::tempdir().unwrap();
        let trash = Trash::new(inst.path().join("trash-root"));
        let bin = inst.path().join(".minecraft/bin");
        std::fs::create_dir_all(&bin).unwrap();
        write_zip(&bin.join("modpack.jar"), &[("a.class", fake_class(&[]))]);
        let mut c = cfg("1.2.5");
        c.jar_mods.push(JarMod {
            path: ".minecraft/bin/modpack.jar".into(),
            source: Some("technic".into()),
            sha1: None,
            enabled: true,
            before_loader: false,
        });
        let removed = remove(inst.path(), &mut c, ".minecraft/bin/modpack.jar", &trash).unwrap().unwrap();
        assert!(removed.file.is_none());
        assert!(bin.join("modpack.jar").exists());
        assert!(c.jar_mods.is_empty());
    }

    #[test]
    fn modloader_mp_offer_only_when_missing() {
        assert!(modloader_mp_offer("1.2.5", &[]).is_some());
        assert!(modloader_mp_offer("b1.7.3", &[]).is_none());
        let row = JarModVm {
            path: "jarmods/mp.zip".into(),
            file_name: "mp.zip".into(),
            enabled: true,
            before_loader: true,
            origin: JarModOrigin::Modrinth,
            kind: Some(JarModKind::ModLoaderMp),
            version: None,
            status: JarModStatus::Ok,
            size: 1,
            abs: None,
        };
        assert!(modloader_mp_offer("1.2.5", &[row]).is_none());
    }

    #[test]
    fn invalid_and_unsafe_entries() {
        let inst = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(inst.path().join("jarmods")).unwrap();
        std::fs::write(inst.path().join("jarmods/bad.zip"), b"not a zip").unwrap();
        let mut c = cfg("1.2.5");
        for p in ["jarmods/bad.zip", "../escape.zip"] {
            c.jar_mods.push(JarMod { path: p.into(), source: None, sha1: None, enabled: true, before_loader: false });
        }
        let rows = load(inst.path(), &c);
        assert_eq!(rows[0].status, JarModStatus::Invalid);
        assert_eq!(rows[1].status, JarModStatus::Invalid);
        assert!(rows[1].abs.is_none());
    }
}
