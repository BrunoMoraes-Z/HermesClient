//! Legacy Minecraft support: jar mods, Forge ≤ 1.5.2, FML 1.3–1.5 runtime files and Technic
//! packs with the `bin/` layout. Original implementation from the public file formats, the
//! Forge Maven metadata and analysis of the official artifacts (no code from other launchers).
//!
//! Pieces:
//! - [`jarmod`]: merges an ordered list of zips/jars over the client jar (later wins, signatures
//!   stripped, zip-slip safe, cached by input hashes in `<instance>/.hermes/jarmod/<key>.jar`);
//! - [`forge`]: resolves/downloads the jar-mod Forge artifact (`-universal.zip` /
//!   `-client.zip`) from the official Forge Maven, verified against its `.sha1`;
//! - [`fml`]: reads what FML 1.3–1.5 will download at runtime (`CoreFMLLibraries`,
//!   `fmlversion.properties`) and pre-places those files in `<gameDir>/lib/` from the verified
//!   sources of `hermes_meta::library_corrections()`;
//! - [`technic`]: detects the loader of a Technic pack (`bin/modpack.jar`, `bin/version.json`);
//! - [`modloader`]: the "add ModLoader / jar mod" flow and the archived ModLoaderMP download;
//! - [`mmc`]: import of MultiMC/Prism instance exports;
//! - [`fixes`]: the launcher's legacy jar (Java agent for retired services, applet-style launch);
//! - [`textures`]: the player's own skin/cape fetched by the launcher for the agent when the
//!   sandbox gives the game no internet access (Strict).
//!
//! Pipeline hook: [`prepare_legacy`] runs after the vanilla files are downloaded and returns the
//! jar to put on the classpath instead of the vanilla client jar.
//!
//! Very old versions, handled elsewhere or documented (see `crates/hermes-launch/README.md`):
//! `map_to_resources`/`virtual` assets are materialized by the pipeline; Mojang's JSONs for
//! ≤ 1.5.2 start through LaunchWrapper (its default `VanillaTweaker`), except ModLoader jars (see
//! [`fixes`]), and ≤ 1.12.2 need Java 8. Research notes: `docs/legacy-research.md`.

pub mod error;
pub mod fixes;
pub mod fml;
pub mod forge;
pub mod jarmod;
pub mod mmc;
pub mod modloader;
pub mod technic;
pub mod textures;

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use hermes_core::instance::InstanceConfig;
use hermes_core::{LogLevel, ProgressSink};
use hermes_net::{DownloadSpec, Hash};
use tokio_util::sync::CancellationToken;

use crate::LaunchContext;

pub use error::{EMITTED_IDS, LegacyError, Result};
pub use fml::FmlRequirement;
pub use forge::{FORGE_MAVEN, JarModForgeArtifact, fetch_jar_mod_forge, is_jar_mod_forge, jar_mod_forge_candidates};
pub use jarmod::build_patched_jar;
pub use technic::{TechnicLegacyPack, apply_to_config, detect_technic_pack};

/// Folder of the patched jars: `<instance>/.hermes/jarmod/`.
pub fn jarmod_dir(instance_dir: &Path) -> PathBuf {
    instance_dir.join(".hermes").join("jarmod")
}

/// Applet-era versions (`pre-1.6` assets, `map_to_resources`) on Windows resolve their home as
/// `%APPDATA%\.minecraft` (`Minecraft.getMinecraftDir()`), and FML 1.3–1.5 does so *before*
/// LaunchWrapper sets the game directory: its `lib/`, `mods/` and `coremods/` would end up in
/// the sandbox's `home`. Pointing `APPDATA` at the instance folder makes that path the game
/// directory (`<instance>/.minecraft`). Returns the folder to use, if any.
pub fn appdata_override(layout: hermes_meta::AssetLayout, instance_dir: &Path, game_dir: &Path) -> Option<PathBuf> {
    let fits = game_dir.parent() == Some(instance_dir) && game_dir.file_name().is_some_and(|n| n == ".minecraft");
    (cfg!(windows) && layout == hermes_meta::AssetLayout::MapToResources && fits).then(|| instance_dir.to_path_buf())
}

/// Launch changes for legacy versions (see [`legacy_launch_adjustments`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegacyLaunchAdjustments {
    /// `-javaagent` for the legacy fixes.
    pub jvm_args: Vec<String>,
    /// Main class replacing LaunchWrapper (applet-style launch).
    pub main_class: Option<String>,
    /// Extra classpath entries (the launcher's legacy jar).
    pub classpath: Vec<PathBuf>,
}

/// Pipeline hook for pre-1.6 versions: installs the launcher's legacy jar ([`fixes`]) and returns
/// the `-javaagent` argument (unless the instance turned the fixes off) and, when the client jar
/// carries ModLoader without FML's relauncher, the applet-style main class that replaces
/// LaunchWrapper (whose `jar:` code sources break ModLoader's self-location).
/// When `policy` gives the game no internet access, the player's skin and cape are fetched here
/// into `<launch_dir>/legacy-textures/` for the agent ([`textures`]; failures only log).
#[allow(clippy::too_many_arguments)]
pub async fn legacy_launch_adjustments(
    ctx: &LaunchContext,
    cfg: &InstanceConfig,
    layout: hermes_meta::AssetLayout,
    main_class: &str,
    client_jar: &Path,
    credentials: &crate::account::Credentials,
    policy: &hermes_core::SandboxPolicy,
    launch_dir: &Path,
) -> Result<LegacyLaunchAdjustments> {
    let mut out = LegacyLaunchAdjustments::default();
    let fixes_on = fixes::applies(layout, cfg.launch.disable_legacy_fixes);
    let applet = layout == hermes_meta::AssetLayout::MapToResources && main_class == fixes::LAUNCHWRAPPER_MAIN && {
        let jar = client_jar.to_owned();
        blocking(move || fixes::needs_applet_launch(&jar)).await?
    };
    if !fixes_on && !applet {
        return Ok(out);
    }
    let libraries = ctx.dirs.libraries();
    let agent = blocking(move || fixes::install_agent(&libraries)).await?;
    if fixes_on {
        let dest = launch_dir.join(textures::DIR_NAME);
        let local = if textures::needed(policy) {
            match textures::prefetch_with_timeout(&ctx.http, &textures::TextureEndpoints::default(), credentials, &dest)
                .await
            {
                Ok(t) => {
                    tracing::info!(
                        skin = t.skin.is_some(),
                        cape = t.cape.is_some(),
                        "legacy textures fetched for the sandboxed game"
                    );
                    true
                }
                Err(e) => {
                    tracing::warn!(error = %e, "could not fetch the player's textures; the game will use the default skin");
                    let _ = textures::clear(&dest);
                    false
                }
            }
        } else {
            let _ = std::fs::remove_dir_all(&dest);
            false
        };
        out.jvm_args.push(fixes::agent_jvm_arg(credentials, local));
    }
    if applet {
        out.main_class = Some(fixes::APPLET_MAIN.to_owned());
        out.classpath.push(agent);
    }
    Ok(out)
}

/// Result of [`prepare_legacy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyLaunch {
    /// Patched jar to use instead of the vanilla client jar (classpath and read-only grant).
    pub client_jar: PathBuf,
    /// Inputs applied over the vanilla jar, in order (the Forge zip included).
    pub jar_mods: Vec<PathBuf>,
    /// FML runtime files placed in `<gameDir>/lib/`.
    pub fml_libraries: Vec<PathBuf>,
}

/// Resolves a jar mod path of `instance.toml` (relative, inside the instance folder).
pub fn resolve_jar_mod_path(instance_dir: &Path, rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    let safe = !rel.trim().is_empty()
        && !rel.contains(':')
        && p.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if !safe {
        return Err(LegacyError::JarModUnsafePath { path: rel.to_owned() });
    }
    Ok(instance_dir.join(p))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| LegacyError::Io { path: PathBuf::new(), source: std::io::Error::other(e) })?
}

/// Pipeline hook: builds the patched client jar when the instance has jar mods or uses
/// Forge ≤ 1.5.2, and pre-places FML's runtime files. `Ok(None)` when nothing applies (the
/// vanilla jar is used as is).
#[allow(clippy::too_many_arguments)]
pub async fn prepare_legacy(
    ctx: &LaunchContext,
    cfg: &InstanceConfig,
    instance_dir: &Path,
    game_dir: &Path,
    vanilla_jar: &Path,
    progress: &Arc<dyn ProgressSink>,
    cancel: &CancellationToken,
) -> Result<Option<LegacyLaunch>> {
    let game = cfg.game.version.as_str();
    let mut before = Vec::new();
    let mut after = Vec::new();
    for j in cfg.jar_mods.iter().filter(|j| j.enabled) {
        let path = resolve_jar_mod_path(instance_dir, &j.path)?;
        if !path.is_file() {
            return Err(LegacyError::JarModMissing { path });
        }
        if let Some(expected) = j.sha1.as_deref().filter(|s| !s.trim().is_empty()) {
            let p = path.clone();
            let actual = blocking(move || jarmod::sha1_file(&p)).await?;
            if !actual.eq_ignore_ascii_case(expected.trim()) {
                return Err(LegacyError::JarModHashMismatch { path, expected: expected.to_owned(), actual });
            }
        }
        if j.before_loader { before.push(path) } else { after.push(path) }
    }

    let loader_jar = if is_jar_mod_forge(cfg.loader.kind, game) {
        let version = cfg
            .loader
            .version
            .clone()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| LegacyError::ForgeNotFound { game: game.to_owned(), version: String::new() })?;
        progress.log(LogLevel::Info, &format!("installing Forge {version} (jar mod)"));
        let jar =
            fetch_jar_mod_forge(&ctx.http, &ctx.downloader, &ctx.dirs.libraries(), game, &version, FORGE_MAVEN, cancel)
                .await?;
        if forge::may_need_modloader(game) {
            // ModLoader must sit under early Forge: a ModLoader zip listed after the loader is
            // moved in front of it (Forge 1.2.x client zips patch ModLoader's classes).
            let (forge_jar, after_list) = (jar.clone(), after.clone());
            let (bundled, misplaced) = blocking(move || {
                let bundled = jarmod::archive_contains(&forge_jar, "ModLoader.class")?;
                let mut misplaced = Vec::new();
                for (i, m) in after_list.iter().enumerate() {
                    if jarmod::archive_contains(m, "ModLoader.class")? && jarmod::archive_contains(m, "BaseMod.class")?
                    {
                        misplaced.push(i);
                    }
                }
                Ok((bundled, misplaced))
            })
            .await?;
            for i in misplaced.into_iter().rev() {
                let m = after.remove(i);
                progress.log(LogLevel::Info, &format!("applying {} before Forge (ModLoader)", m.display()));
                before.insert(0, m);
            }
            let in_before = {
                let list = before.clone();
                blocking(move || {
                    for m in &list {
                        if jarmod::archive_contains(m, "ModLoader.class")? {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                })
                .await?
            };
            if !bundled && !in_before {
                return Err(LegacyError::ModLoaderRequired { game: game.to_owned(), version });
            }
        }
        Some(jar)
    } else {
        None
    };

    let mods: Vec<PathBuf> = before.into_iter().chain(loader_jar).chain(after).collect();
    if mods.is_empty() {
        return Ok(None);
    }
    if cancel.is_cancelled() {
        return Err(LegacyError::Cancelled);
    }
    progress.log(LogLevel::Info, &format!("applying {} jar mod(s) to the client jar", mods.len()));
    let client_jar = {
        let (base, list, out) = (vanilla_jar.to_owned(), mods.clone(), jarmod_dir(instance_dir));
        blocking(move || build_patched_jar(&base, &list, &out)).await?
    };

    // FML 1.3–1.5 runtime files.
    let requirements = {
        let jar = client_jar.clone();
        blocking(move || fml::fml_requirements(&jar)).await?
    };
    let mut fml_libraries = Vec::new();
    if !requirements.is_empty() {
        let cache = fml::cache_dir(&ctx.dirs.meta());
        let table = hermes_meta::library_corrections();
        let specs: Vec<DownloadSpec> = requirements
            .iter()
            .filter_map(|r| table.fml_library(&r.file))
            .map(|e| DownloadSpec {
                url: e.url.clone(),
                dest: cache.join(&e.file),
                hash: Some(Hash::Sha1(e.sha1.clone())),
                size: Some(e.size),
            })
            .collect();
        progress.log(LogLevel::Info, &format!("placing {} FML runtime file(s) in lib/", requirements.len()));
        ctx.downloader.download_all(specs, progress.clone(), cancel).await.map_err(error::net_err)?;
        let game_dir = game_dir.to_owned();
        fml_libraries = blocking(move || fml::place(&requirements, &cache, &game_dir)).await?;
    }
    Ok(Some(LegacyLaunch { client_jar, jar_mods: mods, fml_libraries }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jar_mod_paths_stay_inside_the_instance() {
        let dir = Path::new("/data/instances/a");
        assert_eq!(resolve_jar_mod_path(dir, "jarmods/ml.zip").unwrap(), dir.join("jarmods/ml.zip"));
        assert!(resolve_jar_mod_path(dir, ".minecraft/bin/modpack.jar").is_ok());
        for bad in ["../x.zip", "/abs.zip", "C:/x.zip", "a/../../x", ""] {
            assert!(resolve_jar_mod_path(dir, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn localized_ids_exist() {
        use hermes_core::Localize;
        let en = crate::FLUENT_EN_US;
        let pt = crate::FLUENT_PT_BR;
        for id in EMITTED_IDS.iter().chain(modloader::NOTICE_IDS).chain(mmc::NOTICE_IDS) {
            assert!(en.contains(&format!("\n{id} =")), "en-US missing {id}");
            assert!(pt.contains(&format!("\n{id} =")), "pt-BR missing {id}");
        }
        let e = LegacyError::ModLoaderRequired { game: "1.2.5".into(), version: "3.1.3.107".into() };
        assert_eq!(e.message().id, "launch-legacy-modloader-required");
    }
}
