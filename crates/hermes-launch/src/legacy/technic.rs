//! Technic packs with the legacy layout (`docs/03-integrations.md` §5.3).
//!
//! A Technic pack (zip, or the Solder "mods" which are zips extracted at the pack root — the
//! instance's `.minecraft/`) may carry the loader in `bin/`:
//!
//! 1. `bin/modpack.jar` **with** a `version.json` inside: a packaged Forge ≥ 1.6 universal jar;
//!    the loader and its version are read from that version JSON and installed normally.
//! 2. `bin/modpack.jar` **without** `version.json`: a jar mod (Tekkit Classic/Lite era: Forge,
//!    ModLoader and mods already merged). It is added to the instance's `jar_mods`; the game
//!    version comes from `fmlversion.properties` inside it, or from the platform API.
//! 3. `bin/version.json`: same as 1.
//! 4. Otherwise vanilla at the platform's Minecraft version.
//!
//! [`detect_technic_pack`] only reads files; [`apply_to_config`] updates an instance
//! configuration accordingly.

use std::path::{Path, PathBuf};

use hermes_core::LoaderKind;
use hermes_core::instance::{InstanceConfig, JarMod};
use hermes_meta::{MavenCoord, VersionJson};

use super::error::{LegacyError, Result, io_err};
use super::fml::{FML_VERSION_PROPERTIES, parse_properties};
use super::jarmod::{open_archive, read_entry_from};

const MAX_VERSION_JSON_BYTES: u64 = 4 * 1024 * 1024;

/// What a legacy Technic pack needs to run.
#[derive(Debug, Clone, PartialEq)]
pub struct TechnicLegacyPack {
    /// Minecraft version (pack metadata first, then the platform's `minecraft` field).
    pub minecraft: Option<String>,
    pub loader: LoaderKind,
    /// Loader version as installable by Hermes (`1.7.10-10.13.4.1614-1.7.10`, `9.11.1.1345`).
    pub loader_version: Option<String>,
    /// `bin/modpack.jar` to apply as a jar mod (case 2), relative to the game directory.
    pub jar_mod: Option<String>,
    /// The version JSON found (cases 1 and 3).
    pub version_json: Option<VersionJson>,
}

/// Loader and version from the libraries of a (Forge/Fabric/Quilt/NeoForge) version JSON.
pub fn loader_from_version_json(v: &VersionJson) -> Option<(LoaderKind, String)> {
    for lib in &v.libraries {
        let Ok(c) = MavenCoord::parse(&lib.name) else { continue };
        let found = match (c.group.as_str(), c.artifact.as_str()) {
            ("net.minecraftforge", "forge" | "minecraftforge") => Some(LoaderKind::Forge),
            ("net.minecraftforge", "fmlloader") => Some(LoaderKind::Forge),
            ("net.neoforged", "neoforge") | ("net.neoforged.fancymodloader", _) => Some(LoaderKind::NeoForge),
            ("net.fabricmc", "fabric-loader") => Some(LoaderKind::Fabric),
            ("org.quiltmc", "quilt-loader") => Some(LoaderKind::Quilt),
            _ => None,
        };
        if let Some(kind) = found {
            return Some((kind, c.version));
        }
    }
    None
}

/// Game version of a loader version JSON: `inheritsFrom`, then `jar`, then a `<mc>-` prefix of
/// the Forge version.
fn game_from_version_json(v: &VersionJson, loader_version: Option<&str>) -> Option<String> {
    v.inherits_from
        .clone()
        .or_else(|| v.jar.clone())
        .or_else(|| loader_version.and_then(|l| l.split_once('-')).map(|(mc, _)| mc.to_owned()))
        .filter(|s| !s.is_empty())
}

/// Inspects an extracted pack (`game_dir` = the folder holding `bin/`, `mods/`, `config/`).
/// `platform_minecraft` is the Technic API's `minecraft` field, used as a fallback.
pub fn detect_technic_pack(game_dir: &Path, platform_minecraft: Option<&str>) -> Result<TechnicLegacyPack> {
    let fallback = platform_minecraft.map(str::to_owned).filter(|s| !s.is_empty());
    let modpack = game_dir.join("bin").join("modpack.jar");
    let from_json = |v: VersionJson| -> TechnicLegacyPack {
        let loader = loader_from_version_json(&v);
        let minecraft = game_from_version_json(&v, loader.as_ref().map(|(_, l)| l.as_str())).or(fallback.clone());
        let (loader, loader_version) = match loader {
            Some((k, l)) => (k, Some(l)),
            None => (LoaderKind::Vanilla, None),
        };
        TechnicLegacyPack { minecraft, loader, loader_version, jar_mod: None, version_json: Some(v) }
    };
    if modpack.is_file() {
        let mut archive = open_archive(&modpack)?;
        if let Some(bytes) = read_entry_from(&mut archive, &modpack, "version.json", MAX_VERSION_JSON_BYTES)? {
            let v = VersionJson::parse(&bytes)
                .map_err(|e| LegacyError::TechnicInvalid { detail: format!("bin/modpack.jar version.json: {e}") })?;
            return Ok(from_json(v));
        }
        let props = read_entry_from(&mut archive, &modpack, FML_VERSION_PROPERTIES, 64 * 1024)?
            .map(|b| parse_properties(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();
        let fml_mc = props
            .iter()
            .find(|(k, _)| k == "fmlbuild.mcversion" || k == "fmlbuild.mcclientversion")
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty());
        return Ok(TechnicLegacyPack {
            minecraft: fml_mc.or(fallback),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            jar_mod: Some("bin/modpack.jar".into()),
            version_json: None,
        });
    }
    let json = game_dir.join("bin").join("version.json");
    if json.is_file() {
        let meta = std::fs::metadata(&json).map_err(io_err(&json))?;
        if meta.len() > MAX_VERSION_JSON_BYTES {
            return Err(LegacyError::TooLarge { path: json, what: "file size", limit: MAX_VERSION_JSON_BYTES });
        }
        let bytes = std::fs::read(&json).map_err(io_err(&json))?;
        let v = VersionJson::parse(&bytes)
            .map_err(|e| LegacyError::TechnicInvalid { detail: format!("bin/version.json: {e}") })?;
        return Ok(from_json(v));
    }
    Ok(TechnicLegacyPack {
        minecraft: fallback,
        loader: LoaderKind::Vanilla,
        loader_version: None,
        jar_mod: None,
        version_json: None,
    })
}

/// Updates an instance configuration for the detected pack: game version, loader, and the
/// `modpack.jar` jar mod (path relative to the instance folder, `game_dir_name` being the
/// instance's game folder, normally `.minecraft`). Idempotent.
pub fn apply_to_config(pack: &TechnicLegacyPack, cfg: &mut InstanceConfig, game_dir_name: &str) -> Result<()> {
    let minecraft = pack
        .minecraft
        .clone()
        .ok_or_else(|| LegacyError::TechnicInvalid { detail: "unknown Minecraft version".into() })?;
    cfg.game.version = minecraft;
    cfg.game.version_sha1 = None;
    cfg.loader.kind = pack.loader;
    cfg.loader.version = pack.loader_version.clone();
    if let Some(rel) = &pack.jar_mod {
        let path = PathBuf::from(game_dir_name).join(rel).to_string_lossy().replace('\\', "/");
        cfg.jar_mods.retain(|j| j.path != path);
        cfg.jar_mods.push(JarMod {
            path,
            source: Some("technic".into()),
            sha1: None,
            enabled: true,
            before_loader: false,
        });
    }
    Ok(())
}

/// Import hook for Technic packs: call once the pack files (modpack zip or every Solder mod) are
/// extracted into the instance's game directory. Detects the layout, updates and saves the
/// instance configuration and returns what was found. `minecraft` is the build's Minecraft
/// version (Solder `minecraft`, else the platform API's), used when the pack does not say.
/// Synchronous: run in `spawn_blocking`.
pub fn finalize_technic_import(
    repo: &hermes_instance::InstanceRepo,
    id: &hermes_core::InstanceId,
    minecraft: Option<&str>,
) -> Result<TechnicLegacyPack> {
    let li = repo.load(id).map_err(|e| LegacyError::TechnicInvalid { detail: format!("load instance: {e}") })?;
    let pack = detect_technic_pack(&li.game_dir(), minecraft)?;
    let mut cfg = li.config.clone();
    apply_to_config(&pack, &mut cfg, hermes_instance::repo::GAME_DIR)?;
    repo.save(&cfg).map_err(|e| LegacyError::TechnicInvalid { detail: format!("save instance: {e}") })?;
    Ok(pack)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy::jarmod::tests::write_zip;

    #[test]
    fn modpack_jar_with_version_json_is_forge() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("bin")).unwrap();
        let json = br#"{"id":"1.7.10-Forge10.13.4.1614-1.7.10","inheritsFrom":"1.7.10","mainClass":"net.minecraft.launchwrapper.Launch",
            "libraries":[{"name":"net.minecraft:launchwrapper:1.12"},{"name":"net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10"}]}"#;
        write_zip(&d.path().join("bin/modpack.jar"), &[("version.json", json), ("a.class", b"a")]);
        let p = detect_technic_pack(d.path(), Some("1.7.10")).unwrap();
        assert_eq!(p.loader, LoaderKind::Forge);
        assert_eq!(p.loader_version.as_deref(), Some("1.7.10-10.13.4.1614-1.7.10"));
        assert_eq!(p.minecraft.as_deref(), Some("1.7.10"));
        assert!(p.jar_mod.is_none());
    }

    #[test]
    fn old_style_forge_1_6_without_inherits_from() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("bin")).unwrap();
        std::fs::write(
            d.path().join("bin/version.json"),
            br#"{"id":"1.6.4-Forge9.11.1.1345","libraries":[{"name":"net.minecraftforge:minecraftforge:9.11.1.1345"}]}"#,
        )
        .unwrap();
        let p = detect_technic_pack(d.path(), Some("1.6.4")).unwrap();
        assert_eq!(
            (p.loader, p.loader_version.as_deref(), p.minecraft.as_deref()),
            (LoaderKind::Forge, Some("9.11.1.1345"), Some("1.6.4"))
        );
    }

    #[test]
    fn jar_mod_pack_and_config() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("bin")).unwrap();
        write_zip(
            &d.path().join("bin/modpack.jar"),
            &[("ModLoader.class", b"ml"), ("fmlversion.properties", b"fmlbuild.mcclientversion=1.2.5\n")],
        );
        let p = detect_technic_pack(d.path(), None).unwrap();
        assert_eq!(p.minecraft.as_deref(), Some("1.2.5"));
        assert_eq!(p.jar_mod.as_deref(), Some("bin/modpack.jar"));

        let mut cfg: InstanceConfig = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "instance": { "id": "tekkit-1a2b", "name": "Tekkit", "created": "2026-12-07T00:00:00Z" },
            "game": { "version": "1.0" }
        }))
        .unwrap();
        apply_to_config(&p, &mut cfg, ".minecraft").unwrap();
        apply_to_config(&p, &mut cfg, ".minecraft").unwrap();
        assert_eq!(cfg.game.version, "1.2.5");
        assert_eq!(cfg.jar_mods.len(), 1);
        assert_eq!(cfg.jar_mods[0].path, ".minecraft/bin/modpack.jar");

        // Import hook: Solder mods already extracted into a new instance's game directory.
        let data = tempfile::tempdir().unwrap();
        let dirs = hermes_store::DataDirs::at(data.path());
        dirs.ensure().unwrap();
        let repo = hermes_instance::InstanceRepo::new(dirs);
        let li = repo.create(hermes_instance::NewInstance::vanilla("Tekkit", "1.4.7")).unwrap();
        std::fs::create_dir_all(li.game_dir().join("bin")).unwrap();
        std::fs::copy(d.path().join("bin/modpack.jar"), li.game_dir().join("bin/modpack.jar")).unwrap();
        let found = finalize_technic_import(&repo, &li.id, Some("1.4.7")).unwrap();
        assert_eq!(found.minecraft.as_deref(), Some("1.2.5"));
        let saved = repo.load(&li.id).unwrap().config;
        assert_eq!(saved.game.version, "1.2.5");
        assert_eq!(saved.jar_mods[0].path, ".minecraft/bin/modpack.jar");

        let empty = tempfile::tempdir().unwrap();
        let v = detect_technic_pack(empty.path(), Some("1.5.2")).unwrap();
        assert_eq!((v.loader, v.minecraft.as_deref()), (LoaderKind::Vanilla, Some("1.5.2")));
        assert!(apply_to_config(&detect_technic_pack(empty.path(), None).unwrap(), &mut cfg, ".minecraft").is_err());
    }
}
