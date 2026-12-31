//! Technic modpacks from Discover (`docs/03-integrations.md` §5.3): details (Platform API + Solder
//! builds) and the install job that creates a new instance.
//!
//! - **Solder packs:** every "mod" of the chosen build is a zip downloaded into
//!   `<cache>/technic/<slug>/<build>/`, verified against the MD5 Solder publishes, then extracted
//!   in order at the root of the game directory (the Technic layout: `mods/`, `config/`, `bin/`…).
//! - **Packs without Solder:** the single pack zip (`url`) is downloaded and extracted the same way
//!   (no hash is published for it; the zip is still checked for traversal and size limits).
//! - **Loader / legacy:** after extraction, `hermes_launch::legacy::detect_technic_pack` reads
//!   `bin/modpack.jar` / `bin/version.json` and `apply_to_config` sets the game version, the loader
//!   and, for old packs, `bin/modpack.jar` as a jar mod.
//!
//! A failed install moves the half-created instance to the trash, so a retry starts clean.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hermes_core::instance::SourceSpec;
use hermes_core::{LoaderKind, Localize, Message, SandboxProfile, Stage};
use hermes_instance::{IconLibrary, InstanceRepo, NewInstance};
use hermes_net::{DownloadSpec, HttpClient};
use hermes_platforms::PlatformError;
use hermes_platforms::pack::{PackError, PackLimits, SafeArchive};
use hermes_platforms::technic::{SolderBuild, SolderClient, SolderModpack, TechnicClient, TechnicModpack, verify_md5};

use crate::services::JobCtx;

/// Largest pack icon downloaded for the instance.
const MAX_ICON_BYTES: usize = 2 * 1024 * 1024;

/// Pack details shown in the Discover panel.
#[derive(Debug, Clone)]
pub struct TechnicDetails {
    pub pack: TechnicModpack,
    /// `None` when the pack has no Solder (single zip) or Solder could not be reached.
    pub solder: Option<SolderModpack>,
    /// Solder was declared but failed (the message is shown; installing is not possible).
    pub solder_error: Option<Message>,
}

impl TechnicDetails {
    /// Builds offered in the version list, newest first.
    pub fn builds(&self) -> Vec<String> {
        self.solder.as_ref().map(|s| s.builds.clone()).unwrap_or_default()
    }

    /// What can be installed: a Solder build, or the pack zip.
    pub fn installable(&self) -> bool {
        match &self.solder {
            Some(s) => !s.builds.is_empty(),
            None => self.solder_error.is_none() && direct_url(&self.pack).is_some(),
        }
    }
}

fn direct_url(p: &TechnicModpack) -> Option<&str> {
    p.url.as_deref().filter(|u| u.starts_with("https://") || u.starts_with("http://"))
}

/// Loads the platform details and, for Solder packs, the build list.
pub async fn load_details(http: HttpClient, slug: &str) -> Result<TechnicDetails, PlatformError> {
    let pack = TechnicClient::new(http.clone()).modpack(slug).await?;
    let (mut solder, mut solder_error) = (None, None);
    if let Some(base) = pack.solder_url() {
        match SolderClient::new(http).modpack(base, slug).await {
            Ok(s) => solder = Some(s),
            Err(e) => solder_error = Some(e.message()),
        }
    }
    Ok(TechnicDetails { pack, solder, solder_error })
}

/// The build to install: the requested one if Solder lists it, else `recommended`, else `latest`,
/// else the first listed.
pub fn pick_build(s: &SolderModpack, wanted: Option<&str>) -> Option<String> {
    let listed = |b: &str| s.builds.iter().any(|x| x == b);
    wanted
        .filter(|w| listed(w))
        .or(s.recommended.as_deref().filter(|r| listed(r)))
        .or(s.latest.as_deref().filter(|l| listed(l)))
        .or(s.builds.first().map(String::as_str))
        .map(str::to_owned)
}

#[derive(Debug, thiserror::Error)]
pub enum TechnicError {
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error(transparent)]
    Net(#[from] hermes_net::NetError),
    #[error(transparent)]
    Instance(#[from] hermes_instance::InstanceError),
    #[error(transparent)]
    Legacy(#[from] hermes_launch::legacy::LegacyError),
    #[error("{file}: MD5 does not match the value published by Solder")]
    Md5Mismatch { file: String },
    #[error("the pack has no build and no download")]
    NothingToInstall,
    #[error("unknown Minecraft version")]
    NoMinecraftVersion,
    #[error("background task failed")]
    Task,
}

impl From<PackError> for TechnicError {
    fn from(e: PackError) -> Self {
        Self::Platform(PlatformError::Pack(e))
    }
}

impl Localize for TechnicError {
    fn message(&self) -> Message {
        match self {
            Self::Platform(e) => e.message(),
            Self::Net(e) => e.message(),
            Self::Instance(e) => e.message(),
            Self::Legacy(e) => e.message(),
            Self::Md5Mismatch { file } => Message::new("technic-error-md5").arg("file", file.as_str()),
            Self::NothingToInstall => Message::new("technic-error-nothing"),
            Self::NoMinecraftVersion => Message::new("technic-error-no-minecraft"),
            Self::Task => Message::new("newinst-import-internal"),
        }
    }
}

/// What to install.
#[derive(Debug, Clone)]
pub struct TechnicRequest {
    pub slug: String,
    /// Solder build (`None` = recommended).
    pub build: Option<String>,
    pub name: String,
    pub sandbox: SandboxProfile,
}

/// Services the job needs.
#[derive(Clone)]
pub struct TechnicDeps {
    pub repo: Arc<InstanceRepo>,
    pub icons: Arc<IconLibrary>,
    pub http: HttpClient,
    pub cache: PathBuf,
    pub parallel: usize,
}

/// One zip to extract, in order.
struct Piece {
    spec: DownloadSpec,
    md5: Option<String>,
    label: String,
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, TechnicError> + Send + 'static,
) -> Result<T, TechnicError> {
    tokio::task::spawn_blocking(f).await.map_err(|_| TechnicError::Task)?
}

fn safe_segment(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' })
        .take(64)
        .collect();
    if out.is_empty() || out.chars().all(|c| c == '.') { "_".into() } else { out }
}

/// Extracts a Technic zip at the root of the game directory (zip-slip safe, bounded).
pub fn extract_into(zip: &Path, game_dir: &Path) -> Result<u64, TechnicError> {
    let file = std::fs::File::open(zip).map_err(|e| PackError::Io { path: zip.display().to_string(), source: e })?;
    let mut archive = SafeArchive::open(std::io::BufReader::new(file), PackLimits::default())?;
    Ok(archive.extract_all(game_dir)?)
}

/// Detects the loader / jar mod of the extracted pack and updates the instance configuration.
pub fn apply_layout(
    game_dir: &Path,
    minecraft: Option<&str>,
    cfg: &mut hermes_core::instance::InstanceConfig,
) -> Result<(), TechnicError> {
    let pack = hermes_launch::legacy::detect_technic_pack(game_dir, minecraft)?;
    hermes_launch::legacy::apply_to_config(&pack, cfg, hermes_instance::repo::GAME_DIR)?;
    Ok(())
}

async fn fetch_icon(deps: &TechnicDeps, pack: &TechnicModpack) -> Option<String> {
    let icon = hermes_platforms::icons::technic_icon(pack)?;
    let bytes = deps.http.get_bytes(&icon.url).await.ok()?;
    if bytes.len() > MAX_ICON_BYTES {
        return None;
    }
    let icons = deps.icons.clone();
    let id = pack.id.clone();
    tokio::task::spawn_blocking(move || icons.save_pack_icon("technic", &id, &bytes).ok()).await.ok().flatten()
}

/// What [`stage_installed`] put in the folder.
pub struct StagedBuild {
    pub version: Option<String>,
    pub minecraft: Option<String>,
}

/// Downloads the installed version of a pack again and extracts it into `staging` (reinstall).
/// A Solder build that is no longer listed is an error: another one is never substituted. Packs
/// without Solder only publish their current zip.
pub async fn stage_installed(
    http: &HttpClient,
    cache: &Path,
    parallel: usize,
    slug: &str,
    version: Option<&str>,
    staging: &Path,
    ctx: &JobCtx,
) -> Result<StagedBuild, TechnicError> {
    let pack = TechnicClient::new(http.clone()).modpack(slug).await?;
    let slug_dir = cache.join("technic").join(safe_segment(slug));
    let mut pieces: Vec<Piece> = Vec::new();
    let mut minecraft = pack.minecraft.clone().filter(|m| !m.is_empty());
    let mut found = pack.version.clone();
    if let Some(base) = pack.solder_url() {
        let solder = SolderClient::new(http.clone());
        let list = solder.modpack(base, slug).await?;
        let build = version.filter(|v| list.builds.iter().any(|b| b == v)).ok_or(TechnicError::NothingToInstall)?;
        let b: SolderBuild = solder.build(base, slug, build).await?;
        if !b.minecraft.is_empty() {
            minecraft = Some(b.minecraft.clone());
        }
        let dir = slug_dir.join(safe_segment(build));
        for m in &b.mods {
            pieces.push(Piece {
                spec: m.to_download_spec(&dir)?,
                md5: Some(m.md5.clone()),
                label: format!("{}-{}", m.name, m.version),
            });
        }
        found = Some(build.to_owned());
    } else if let Some(url) = direct_url(&pack) {
        let dest = slug_dir.join(format!("{}.zip", safe_segment(pack.version.as_deref().unwrap_or("pack"))));
        // No hash is published: a cached copy cannot be trusted to be intact.
        let _ = std::fs::remove_file(&dest);
        pieces.push(Piece {
            spec: DownloadSpec { url: url.to_owned(), dest, hash: None, size: None },
            md5: None,
            label: pack.name.clone(),
        });
    } else {
        return Err(TechnicError::NothingToInstall);
    }

    ctx.stage(Stage::DownloadingContent);
    let specs: Vec<DownloadSpec> = pieces.iter().map(|p| p.spec.clone()).collect();
    crate::ui::content_install::download_all(http.clone(), parallel, specs, ctx.sink(), ctx.cancel.clone()).await?;

    ctx.stage(Stage::VerifyingFiles);
    let (staging, cancel) = (staging.to_path_buf(), ctx.cancel.clone());
    blocking(move || {
        std::fs::create_dir_all(&staging)
            .map_err(|e| PackError::Io { path: staging.display().to_string(), source: e })?;
        for Piece { spec, md5, label } in &pieces {
            if cancel.is_cancelled() {
                return Err(TechnicError::Task);
            }
            if let Some(expected) = md5 {
                let ok = verify_md5(&spec.dest, expected)
                    .map_err(|e| PackError::Io { path: spec.dest.display().to_string(), source: e })?;
                if !ok {
                    let _ = std::fs::remove_file(&spec.dest);
                    return Err(TechnicError::Md5Mismatch { file: label.clone() });
                }
            }
            extract_into(&spec.dest, &staging)?;
        }
        Ok(())
    })
    .await?;
    Ok(StagedBuild { version: found, minecraft })
}

/// Installs the pack as a new instance. Returns the instance id.
pub async fn install(deps: TechnicDeps, req: TechnicRequest, ctx: JobCtx) -> Result<String, TechnicError> {
    ctx.stage(Stage::ResolvingVersion);
    let pack = TechnicClient::new(deps.http.clone()).modpack(&req.slug).await?;
    let slug_dir = deps.cache.join("technic").join(safe_segment(&req.slug));
    let mut pieces: Vec<Piece> = Vec::new();
    let mut minecraft = pack.minecraft.clone().filter(|m| !m.is_empty());
    let mut version_id = pack.version.clone();
    if let Some(base) = pack.solder_url() {
        let solder = SolderClient::new(deps.http.clone());
        let list = solder.modpack(base, &req.slug).await?;
        let build = pick_build(&list, req.build.as_deref()).ok_or(TechnicError::NothingToInstall)?;
        let b: SolderBuild = solder.build(base, &req.slug, &build).await?;
        if !b.minecraft.is_empty() {
            minecraft = Some(b.minecraft.clone());
        }
        let dir = slug_dir.join(safe_segment(&build));
        for m in &b.mods {
            pieces.push(Piece {
                spec: m.to_download_spec(&dir)?,
                md5: Some(m.md5.clone()),
                label: format!("{}-{}", m.name, m.version),
            });
        }
        version_id = Some(build);
    } else if let Some(url) = direct_url(&pack) {
        let dest = slug_dir.join(format!("{}.zip", safe_segment(pack.version.as_deref().unwrap_or("pack"))));
        pieces.push(Piece {
            spec: DownloadSpec { url: url.to_owned(), dest, hash: None, size: None },
            md5: None,
            label: pack.name.clone(),
        });
    } else {
        return Err(TechnicError::NothingToInstall);
    }
    let minecraft_hint = minecraft.clone().ok_or(TechnicError::NoMinecraftVersion)?;

    let icon = fetch_icon(&deps, &pack).await;
    let spec = NewInstance {
        name: req.name.clone(),
        group: None,
        icon,
        game_version: minecraft_hint.clone(),
        loader: LoaderKind::Vanilla,
        loader_version: None,
        source: Some(SourceSpec {
            platform: hermes_core::instance::Platform::Technic,
            project_id: req.slug.clone(),
            version_id,
        }),
    };
    let (repo, sandbox) = (deps.repo.clone(), req.sandbox);
    let loaded = blocking(move || {
        let mut li = repo.create(spec)?;
        li.config.sandbox.profile = sandbox;
        repo.save(&li.config)?;
        Ok(li)
    })
    .await?;
    // The library shows the new instance as installing (Play disabled) until the job ends.
    ctx.bind_instance(loaded.id.as_str());

    let result = async {
        ctx.stage(Stage::DownloadingContent);
        ctx.detail(Message::new("discover-job-files").arg("count", pieces.len() as i64));
        let specs: Vec<DownloadSpec> = pieces.iter().map(|p| p.spec.clone()).collect();
        // Solder files are re-downloaded when the cached copy fails the MD5 below.
        crate::ui::content_install::download_all(
            deps.http.clone(),
            deps.parallel,
            specs,
            ctx.sink(),
            ctx.cancel.clone(),
        )
        .await?;

        ctx.stage(Stage::VerifyingFiles);
        let game_dir = loaded.game_dir();
        let checks: Vec<(PathBuf, Option<String>, String)> =
            pieces.iter().map(|p| (p.spec.dest.clone(), p.md5.clone(), p.label.clone())).collect();
        let mut cfg = loaded.config.clone();
        let mc = minecraft.clone();
        let cancel = ctx.cancel.clone();
        let cfg = blocking(move || {
            for (path, md5, label) in &checks {
                if let Some(expected) = md5 {
                    let ok = verify_md5(path, expected)
                        .map_err(|e| PackError::Io { path: path.display().to_string(), source: e })?;
                    if !ok {
                        let _ = std::fs::remove_file(path);
                        return Err(TechnicError::Md5Mismatch { file: label.clone() });
                    }
                }
            }
            std::fs::create_dir_all(&game_dir)
                .map_err(|e| PackError::Io { path: game_dir.display().to_string(), source: e })?;
            for (path, _, _) in &checks {
                if cancel.is_cancelled() {
                    return Err(TechnicError::Task);
                }
                extract_into(path, &game_dir)?;
            }
            apply_layout(&game_dir, mc.as_deref(), &mut cfg)?;
            Ok(cfg)
        })
        .await?;
        let repo = deps.repo.clone();
        blocking(move || Ok(repo.save(&cfg)?)).await
    }
    .await;
    if let Err(e) = result {
        let (repo, id) = (deps.repo.clone(), loaded.id.clone());
        let _ = tokio::task::spawn_blocking(move || repo.delete(&id)).await;
        return Err(e);
    }
    Ok(loaded.id.as_str().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn solder(builds: &[&str], rec: Option<&str>, latest: Option<&str>) -> SolderModpack {
        SolderModpack {
            name: "p".into(),
            display_name: None,
            recommended: rec.map(Into::into),
            latest: latest.map(Into::into),
            builds: builds.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn picks_requested_then_recommended_then_latest() {
        let s = solder(&["3.1.3", "3.1.2", "3.0.0"], Some("3.1.2"), Some("3.1.3"));
        assert_eq!(pick_build(&s, Some("3.0.0")).as_deref(), Some("3.0.0"));
        assert_eq!(pick_build(&s, Some("9.9")).as_deref(), Some("3.1.2"));
        assert_eq!(pick_build(&s, None).as_deref(), Some("3.1.2"));
        let s = solder(&["2", "1"], Some("gone"), None);
        assert_eq!(pick_build(&s, None).as_deref(), Some("2"));
        assert_eq!(pick_build(&solder(&[], None, None), None), None);
    }

    fn zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (n, b) in entries {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap();
    }

    fn config() -> hermes_core::instance::InstanceConfig {
        serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "instance": { "id": "tekkit-1a2b", "name": "Tekkit", "created": "2026-12-07T00:00:00Z" },
            "game": { "version": "1.4.7" }
        }))
        .unwrap()
    }

    #[test]
    fn old_pack_with_modpack_jar_becomes_a_jar_mod() {
        let d = tempfile::tempdir().unwrap();
        let game = d.path().join(".minecraft");
        // Inner modpack.jar (ModLoader-era, no version.json).
        let inner = d.path().join("modpack.jar");
        zip(&inner, &[("ModLoader.class", b"ml"), ("fmlversion.properties", b"fmlbuild.mcclientversion=1.2.5\n")]);
        let base = d.path().join("basemods.zip");
        zip(
            &base,
            &[("bin/modpack.jar", &std::fs::read(&inner).unwrap()), ("mods/a.zip", b"a"), ("config/x.cfg", b"x")],
        );
        extract_into(&base, &game).unwrap();
        assert!(game.join("mods/a.zip").is_file());
        let mut cfg = config();
        apply_layout(&game, Some("1.4.7"), &mut cfg).unwrap();
        assert_eq!(cfg.game.version, "1.2.5");
        assert_eq!(cfg.loader.kind, LoaderKind::Vanilla);
        assert_eq!(cfg.jar_mods.len(), 1);
        assert_eq!(cfg.jar_mods[0].path, ".minecraft/bin/modpack.jar");
    }

    #[test]
    fn forge_pack_with_version_json() {
        let d = tempfile::tempdir().unwrap();
        let game = d.path().join(".minecraft");
        let json = br#"{"id":"1.7.10-Forge","inheritsFrom":"1.7.10","libraries":[{"name":"net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10"}]}"#;
        let inner = d.path().join("modpack.jar");
        zip(&inner, &[("version.json", json)]);
        let pack = d.path().join("pack.zip");
        zip(&pack, &[("bin/modpack.jar", &std::fs::read(&inner).unwrap())]);
        extract_into(&pack, &game).unwrap();
        let mut cfg = config();
        apply_layout(&game, Some("1.7.10"), &mut cfg).unwrap();
        assert_eq!(cfg.loader.kind, LoaderKind::Forge);
        assert_eq!(cfg.loader.version.as_deref(), Some("1.7.10-10.13.4.1614-1.7.10"));
        assert!(cfg.jar_mods.is_empty());
    }

    #[test]
    fn rejects_traversal_in_pack_zip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("evil.zip");
        zip(&p, &[("../../evil.txt", b"x")]);
        assert!(extract_into(&p, &d.path().join("game")).is_err());
        assert!(!d.path().join("evil.txt").exists());
    }

    /// Real end-to-end install (network). Run explicitly:
    /// `HERMES_LIVE_DIR=<scratch> cargo test -p hermes-app --lib live_technic -- --ignored --nocapture`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "downloads from the Technic Platform API and Solder"]
    async fn live_technic_install() {
        let root = std::env::var_os("HERMES_LIVE_DIR").map(PathBuf::from).expect("HERMES_LIVE_DIR");
        let slug = std::env::var("HERMES_LIVE_TECHNIC").unwrap_or_else(|_| "tekkit".into());
        let dirs = hermes_store::DataDirs::at(root.clone());
        dirs.ensure().unwrap();
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        let deps = TechnicDeps {
            repo: Arc::new(InstanceRepo::new(dirs.clone())),
            icons: Arc::new(IconLibrary::for_data(&dirs)),
            http: http.clone(),
            cache: dirs.cache.clone(),
            parallel: 6,
        };
        let details = load_details(http, &slug).await.unwrap();
        println!(
            "details: name={} minecraft={:?} solder={:?} builds={:?}",
            details.pack.display_name,
            details.pack.minecraft,
            details.pack.solder_url(),
            details.builds()
        );
        let req = TechnicRequest {
            slug: slug.clone(),
            build: None,
            name: details.pack.display_name.clone(),
            sandbox: SandboxProfile::Balanced,
        };
        let id = install(deps.clone(), req, crate::services::JobCtx::detached()).await.unwrap();
        let li = deps.repo.load(&hermes_core::InstanceId::parse(&id).unwrap()).unwrap();
        println!(
            "instance {id}: game={} loader={:?} {:?} jar_mods={:?} source={:?}",
            li.config.game.version,
            li.config.loader.kind,
            li.config.loader.version,
            li.config.jar_mods,
            li.config.source
        );
        assert!(li.game_dir().join("mods").is_dir() || !li.config.jar_mods.is_empty());
    }

    #[test]
    fn errors_are_localized() {
        assert_eq!(TechnicError::Md5Mismatch { file: "a".into() }.message().id, "technic-error-md5");
        assert_eq!(safe_segment("../x y"), ".._x_y");
        assert_eq!(safe_segment(".."), "_");
    }
}
