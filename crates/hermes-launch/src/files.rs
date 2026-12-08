//! Game files: client jar, libraries, log4j config and assets, all
//! hash-verified through `hermes_net::Downloader::download_all` (docs/01 §6.5–6.7).
//!
//! Libraries without a published SHA-1 (Quilt, some Maven repos) are pinned on
//! first download (trust on first use) in `<data>/meta/library-pins.json`; later
//! launches verify against the pin.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hermes_core::{ProgressSink, Stage};
use hermes_meta::{AssetIndex, AssetLayout, ResolvedLibrary, VersionJson};
use hermes_net::{DownloadSpec, Hash};
use hermes_store::DataDirs;
use serde::{Deserialize, Serialize};
use sha1::Digest;
use tokio_util::sync::CancellationToken;

use crate::LaunchContext;
use crate::error::{LaunchError, LaunchWarning, Result, io_err};

/// TOFU hashes of libraries without a published SHA-1 (path relative to `libraries/` → SHA-1).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryPins {
    pub version: u32,
    pub pins: BTreeMap<String, String>,
}

impl LibraryPins {
    pub fn path(dirs: &DataDirs) -> PathBuf {
        dirs.meta().join("library-pins.json")
    }

    pub fn load(dirs: &DataDirs) -> Self {
        let p = Self::path(dirs);
        if !p.is_file() {
            return Self { version: 1, pins: BTreeMap::new() };
        }
        hermes_store::read_json(&p).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "invalid library pin file; starting empty");
            Self { version: 1, pins: BTreeMap::new() }
        })
    }

    pub fn save(&self, dirs: &DataDirs) -> Result<()> {
        hermes_store::write_json(&Self::path(dirs), self)?;
        Ok(())
    }
}

/// Where the downloaded files are.
#[derive(Debug, Clone)]
pub struct GameFiles {
    pub client_jar: PathBuf,
    /// `(argument template with ${path}, file)`.
    pub log_config: Option<(String, PathBuf)>,
    pub asset_index_id: String,
    pub asset_layout: AssetLayout,
    /// `${game_assets}` (virtual / resources / assets root).
    pub game_assets: PathBuf,
}

pub(crate) fn sha1_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = sha1::Sha1::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| LaunchError::Io { path: PathBuf::new(), source: std::io::Error::other(e) })?
}

/// Downloads/verifies everything the game needs. `game_version` is the vanilla
/// id (the client jar lives in `versions/<game>/<game>.jar`).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn ensure_game_files(
    ctx: &LaunchContext,
    merged: &VersionJson,
    game_version: &str,
    libs: &[ResolvedLibrary],
    game_dir: &Path,
    progress: &Arc<dyn ProgressSink>,
    cancel: &CancellationToken,
    warnings: &mut Vec<LaunchWarning>,
) -> Result<GameFiles> {
    let dirs = &ctx.dirs;

    // ---- client jar + libraries + log config
    progress.stage(Stage::DownloadingLibraries);
    let mut specs = Vec::new();
    let client_jar = dirs.versions().join(game_version).join(format!("{game_version}.jar"));
    match merged.client_download() {
        Some(d) => specs.push(DownloadSpec {
            url: d.url.clone(),
            dest: client_jar.clone(),
            hash: d.sha1.clone().map(Hash::Sha1),
            size: d.size,
        }),
        None if client_jar.is_file() => {}
        None => {
            return Err(LaunchError::InvalidVersion {
                version: merged.id.clone(),
                detail: "no client download".into(),
            });
        }
    }

    let mut pins = LibraryPins::load(dirs);
    let mut to_pin: Vec<(String, PathBuf, String)> = Vec::new();
    let mut pins_changed = false;
    for lib in libs {
        let dest = dirs.libraries().join(&lib.path);
        let hash = match (&lib.sha1, pins.pins.get(&lib.path)) {
            (Some(h), _) => Some(Hash::Sha1(h.clone())),
            (None, Some(pinned)) => Some(Hash::Sha1(pinned.clone())),
            (None, None) if dest.is_file() => {
                let d = dest.clone();
                let h = blocking(move || sha1_file(&d).map_err(io_err(&d))).await?;
                pins.pins.insert(lib.path.clone(), h.clone());
                pins_changed = true;
                warnings.push(LaunchWarning::LibraryPinned { name: lib.name.clone() });
                Some(Hash::Sha1(h))
            }
            (None, None) => {
                to_pin.push((lib.path.clone(), dest.clone(), lib.name.clone()));
                None
            }
        };
        match &lib.url {
            Some(url) => specs.push(DownloadSpec { url: url.clone(), dest, hash, size: lib.size }),
            None if dest.is_file() => {}
            None => return Err(LaunchError::MissingLibrary { name: lib.name.clone(), path: dest }),
        }
    }
    let log_config = match merged.logging.as_ref().and_then(|l| l.client.as_ref()) {
        Some(cfg) if hermes_meta_safe_name(&cfg.file.id) => {
            let dest = dirs.assets().join("log_configs").join(&cfg.file.id);
            specs.push(DownloadSpec {
                url: cfg.file.url.clone(),
                dest: dest.clone(),
                hash: Some(Hash::Sha1(cfg.file.sha1.clone())),
                size: Some(cfg.file.size),
            });
            Some((cfg.argument.clone(), dest))
        }
        _ => None,
    };
    crate::check_cancelled(cancel)?;
    crate::send_boxed(ctx.downloader.download_all(specs, progress.clone(), cancel))
        .await
        .map_err(|e| LaunchError::from(e).normalize())?;

    for (rel, dest, name) in to_pin {
        let d = dest.clone();
        let h = blocking(move || sha1_file(&d).map_err(io_err(&d))).await?;
        pins.pins.insert(rel, h);
        pins_changed = true;
        warnings.push(LaunchWarning::LibraryPinned { name });
    }
    if pins_changed {
        pins.save(dirs)?;
    }

    // ---- assets
    progress.stage(Stage::DownloadingAssets);
    crate::check_cancelled(cancel)?;
    let index = ctx.meta.asset_index(merged).await?;
    let index_id = merged.asset_index_id().to_owned();
    let objects_dir = dirs.assets().join("objects");
    let specs = {
        let objects_dir = objects_dir.clone();
        let index = index.clone();
        blocking(move || Ok(missing_objects(&index, &objects_dir))).await?
    };
    tracing::debug!(missing = specs.len(), total = index.objects.len(), "asset objects");
    crate::check_cancelled(cancel)?;
    crate::send_boxed(ctx.downloader.download_all(specs, progress.clone(), cancel))
        .await
        .map_err(|e| LaunchError::from(e).normalize())?;

    let layout = index.layout();
    let game_assets = match layout {
        AssetLayout::Modern => dirs.assets(),
        AssetLayout::Virtual => dirs.assets().join("virtual").join(&index_id),
        AssetLayout::MapToResources => game_dir.join("resources"),
    };
    if layout != AssetLayout::Modern {
        let (idx, objs, target) = (index.clone(), objects_dir.clone(), game_assets.clone());
        blocking(move || materialize_assets(&idx, &objs, &target)).await?;
    }
    Ok(GameFiles { client_jar, log_config, asset_index_id: index_id, asset_layout: layout, game_assets })
}

/// File names from metadata used as a single path component.
fn hermes_meta_safe_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', ':', '\0']) && name != "." && name != ".."
}

/// Objects missing or with the wrong size. The file name is the SHA-1, so an
/// existing file of the right size is trusted (full rehash: "Verify files").
fn missing_objects(index: &AssetIndex, objects_dir: &Path) -> Vec<DownloadSpec> {
    let mut seen = std::collections::HashSet::new();
    index
        .objects
        .values()
        .filter(|o| seen.insert(o.hash.clone()))
        .filter_map(|o| {
            let dest = objects_dir.join(o.object_path());
            let ok = std::fs::metadata(&dest).is_ok_and(|m| m.len() == o.size);
            (!ok).then(|| DownloadSpec {
                url: o.url(),
                dest,
                hash: Some(Hash::Sha1(o.hash.clone())),
                size: Some(o.size),
            })
        })
        .collect()
}

/// Copies objects to their logical paths (`virtual`/`map_to_resources` layouts).
/// Paths were validated by `AssetIndex::validate`.
fn materialize_assets(index: &AssetIndex, objects_dir: &Path, target: &Path) -> Result<()> {
    for (logical, obj) in &index.objects {
        let dest = target.join(logical);
        if !dest.starts_with(target) {
            continue;
        }
        if std::fs::metadata(&dest).is_ok_and(|m| m.len() == obj.size) {
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        let src = objects_dir.join(obj.object_path());
        std::fs::copy(&src, &dest).map_err(io_err(&src))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_roundtrip_and_sha1() {
        let d = tempfile::tempdir().unwrap();
        let dirs = DataDirs::at(d.path());
        let mut p = LibraryPins::load(&dirs);
        assert!(p.pins.is_empty());
        p.pins.insert("a/b.jar".into(), "00".into());
        p.save(&dirs).unwrap();
        assert_eq!(LibraryPins::load(&dirs).pins.get("a/b.jar").map(String::as_str), Some("00"));
        let f = d.path().join("x");
        std::fs::write(&f, b"abc").unwrap();
        assert_eq!(sha1_file(&f).unwrap(), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn missing_objects_and_virtual_materialization() {
        let d = tempfile::tempdir().unwrap();
        let objects = d.path().join("objects");
        let index = AssetIndex::parse(
            br#"{"virtual":true,"objects":{
                "sounds/a.ogg":{"hash":"a9993e364706816aba3e25717850c26c9cd0d89d","size":3},
                "lang/en.lang":{"hash":"0000000000000000000000000000000000000001","size":5}}}"#,
        )
        .unwrap();
        assert_eq!(missing_objects(&index, &objects).len(), 2);
        let p = objects.join("a9").join("a9993e364706816aba3e25717850c26c9cd0d89d");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"abc").unwrap();
        let m = missing_objects(&index, &objects);
        assert_eq!(m.len(), 1);
        assert!(m[0].url.ends_with("/00/0000000000000000000000000000000000000001"));
        let p2 = objects.join("00").join("0000000000000000000000000000000000000001");
        std::fs::create_dir_all(p2.parent().unwrap()).unwrap();
        std::fs::write(&p2, b"hello").unwrap();
        let target = d.path().join("virtual").join("legacy");
        materialize_assets(&index, &objects, &target).unwrap();
        assert_eq!(std::fs::read(target.join("sounds").join("a.ogg")).unwrap(), b"abc");
        assert_eq!(std::fs::read(target.join("lang").join("en.lang")).unwrap(), b"hello");
    }
}
