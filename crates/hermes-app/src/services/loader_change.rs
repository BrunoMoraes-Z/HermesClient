//! Changing the game version and mod loader of an existing instance (Settings → Game & loader).
//!
//! - Availability: the loaders offered for a game version are those whose `hermes-meta` loader
//!   list is non-empty (same source as the New instance screen).
//! - [`GameLoaderChange`] is applied to `instance.toml`; the job ([`run`]) holds the instance lock
//!   while it optionally backs the worlds up and writes the config, then installs everything through
//!   `hermes_launch::prepare` (Fabric/Quilt profiles, Forge/NeoForge installers whose processors run
//!   sandboxed, libraries, Java) without starting the game. On failure the previous config is
//!   restored.
//! - Mod compatibility: each mod's metadata format tells which loaders can load it, so switching
//!   loaders (or removing the loader) can point out the mods that will no longer load and offer to
//!   disable them.

#![allow(clippy::result_large_err)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use hermes_core::jobs::UserFacingError;
use hermes_core::{InstanceConfig, InstanceId, LoaderKind, Message, Stage};
use hermes_instance::content::{self, ContentKind, ModFormat};
use hermes_instance::{InstanceError, InstanceLock, InstanceRepo, worlds};
use hermes_launch::{Credentials, LaunchContext};
use hermes_meta::LoaderVersion;
use hermes_net::HttpClient;
use hermes_store::{DataDirs, GlobalConfig};

use super::errors::{internal_error, user_error};
use super::jobs::JobCtx;

/// How the loader version is chosen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LoaderPick {
    /// The loader's recommended build (Forge promotions), else the newest stable one.
    #[default]
    Recommended,
    /// The newest build (Forge `latest` promotion, else the first of the list).
    Latest,
    Specific(String),
}

/// Loaders that can be picked for a game version: Vanilla plus every loader whose version list
/// (from `hermes-meta`) is known and non-empty, in [`LoaderKind::ALL`] order.
pub fn supported_loaders(lists: &HashMap<LoaderKind, Vec<LoaderVersion>>) -> Vec<LoaderKind> {
    LoaderKind::ALL
        .into_iter()
        .filter(|k| *k == LoaderKind::Vanilla || lists.get(k).is_some_and(|l| !l.is_empty()))
        .collect()
}

/// Resolves `pick` against a newest-first loader list (as `hermes-meta` returns it).
pub fn resolve_pick(pick: &LoaderPick, list: &[LoaderVersion]) -> Option<String> {
    let found = match pick {
        LoaderPick::Recommended => {
            list.iter().find(|l| l.recommended).or_else(|| list.iter().find(|l| l.stable)).or(list.first())
        }
        LoaderPick::Latest => list.iter().find(|l| l.latest).or(list.first()),
        LoaderPick::Specific(v) => list.iter().find(|l| &l.version == v),
    };
    found.map(|l| l.version.clone())
}

/// The new game version / loader of an instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameLoaderChange {
    pub game_version: String,
    pub loader: LoaderKind,
    /// `None` for Vanilla.
    pub loader_version: Option<String>,
}

impl GameLoaderChange {
    /// The instance's current values.
    pub fn current(cfg: &InstanceConfig) -> Self {
        Self {
            game_version: cfg.game.version.clone(),
            loader: cfg.loader.kind,
            loader_version: cfg.loader.version.clone().filter(|_| cfg.loader.kind != LoaderKind::Vanilla),
        }
    }

    /// `true` when applying would change nothing.
    pub fn is_noop(&self, cfg: &InstanceConfig) -> bool {
        Self::current(cfg) == *self
    }

    pub fn changes_game_version(&self, cfg: &InstanceConfig) -> bool {
        self.game_version != cfg.game.version
    }

    /// Writes the change into `cfg`. A loader without a version is refused (`false`), as is an
    /// empty game version.
    pub fn apply(&self, cfg: &mut InstanceConfig) -> bool {
        let version = self.loader_version.clone().filter(|v| !v.trim().is_empty());
        if self.game_version.trim().is_empty() || (self.loader != LoaderKind::Vanilla && version.is_none()) {
            return false;
        }
        if cfg.game.version != self.game_version {
            cfg.game.version = self.game_version.clone();
            // The pinned client hash belongs to the old version.
            cfg.game.version_sha1 = None;
        }
        cfg.loader.kind = self.loader;
        cfg.loader.version = if self.loader == LoaderKind::Vanilla { None } else { version };
        true
    }
}

/// Loaders able to load a mod with this metadata format. Quilt also loads Fabric mods; NeoForge
/// also reads the legacy `META-INF/mods.toml` (before 20.5).
pub fn format_loaders(format: ModFormat) -> &'static [LoaderKind] {
    match format {
        ModFormat::Fabric => &[LoaderKind::Fabric, LoaderKind::Quilt],
        ModFormat::Quilt => &[LoaderKind::Quilt],
        ModFormat::ModsToml => &[LoaderKind::Forge, LoaderKind::NeoForge],
        ModFormat::NeoForgeModsToml => &[LoaderKind::NeoForge],
        ModFormat::McModInfo => &[LoaderKind::Forge],
    }
}

/// Whether a mod declaring `formats` loads on `loader`; `None` when unknown (no metadata).
pub fn runs_on(formats: &[ModFormat], loader: LoaderKind) -> Option<bool> {
    if formats.is_empty() {
        return None;
    }
    Some(formats.iter().any(|f| format_loaders(*f).contains(&loader)))
}

/// The loader a mod was made for (for messages): the first loader of its first format.
pub fn made_for(formats: &[ModFormat]) -> Option<LoaderKind> {
    formats.first().and_then(|f| format_loaders(*f).first().copied())
}

/// An enabled mod of the instance with what its metadata says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedMod {
    pub path: PathBuf,
    pub name: String,
    pub formats: Vec<ModFormat>,
}

/// Enabled mods with their metadata formats (blocking: opens every jar's metadata files).
pub fn scan_mods(game_dir: &Path) -> Result<Vec<ScannedMod>, InstanceError> {
    let mut out = Vec::new();
    for e in content::list_content(game_dir, ContentKind::Mod)?.into_iter().filter(|e| e.enabled && !e.is_dir) {
        let meta = content::read_mod_metadata(&e.path).unwrap_or_default();
        let mut formats = Vec::new();
        for f in meta.iter().filter_map(|m| m.format) {
            if !formats.contains(&f) {
                formats.push(f);
            }
        }
        let name = meta.iter().find_map(|m| m.name.clone()).unwrap_or_else(|| e.file_name.clone());
        out.push(ScannedMod { path: e.path, name, formats });
    }
    Ok(out)
}

/// Enabled mods that will not load on `loader` (unknown ones are left alone).
pub fn incompatible(mods: &[ScannedMod], loader: LoaderKind) -> Vec<&ScannedMod> {
    mods.iter().filter(|m| runs_on(&m.formats, loader) == Some(false)).collect()
}

/// Disables (`.disabled`) the given mods; refuses while the instance runs. Returns how many.
pub fn disable_mods(instance_dir: &Path, paths: &[PathBuf]) -> Result<usize, InstanceError> {
    let mut n = 0;
    for p in paths {
        content::set_enabled(instance_dir, p, false)?;
        n += 1;
    }
    Ok(n)
}

/// Everything the job needs (cloned into the tokio task).
#[derive(Clone)]
pub struct ApplyRequest {
    pub instance_id: String,
    pub dir: PathBuf,
    pub change: GameLoaderChange,
    /// Zip every world into `.hermes/backups/` first (offered when the game version changes).
    pub backup_worlds: bool,
    pub dirs: DataDirs,
    pub http: HttpClient,
    pub global: GlobalConfig,
}

/// The job body: lock, back up, write `instance.toml`, then install with `hermes_launch::prepare`
/// (the previous config comes back if anything fails or the job is cancelled).
pub async fn run(req: ApplyRequest, ctx: JobCtx) -> Result<(), UserFacingError> {
    let Some(id) = InstanceId::parse(&req.instance_id) else {
        return Err(internal_error(format!("invalid instance id {:?}", req.instance_id)));
    };
    let repo = InstanceRepo::new(req.dirs.clone());
    let (r, i, d, change, backup) = (repo.clone(), id.clone(), req.dir.clone(), req.change.clone(), req.backup_worlds);
    let sink = ctx.sink();
    let cancel = ctx.cancel.clone();
    let previous = tokio::task::spawn_blocking(move || -> Result<InstanceConfig, InstanceError> {
        // Refused while the game runs (someone else holds the lock).
        let lock = InstanceLock::acquire(&d)?;
        let mut cfg = r.load(&i)?.config;
        let previous = cfg.clone();
        if backup && change.changes_game_version(&cfg) {
            let game_dir = d.join(hermes_instance::repo::GAME_DIR);
            for w in worlds::list_worlds(&game_dir)? {
                worlds::backup_world(
                    &w.path,
                    &worlds::backups_dir(&d),
                    worlds::DEFAULT_BACKUPS_KEPT,
                    &|done, total| sink.bytes(done, Some(total)),
                    &|| !cancel.is_cancelled(),
                )?;
            }
        }
        if !change.apply(&mut cfg) {
            return Err(InstanceError::InvalidConfig {
                path: d.join("instance.toml"),
                message: "the loader version is missing".into(),
            });
        }
        r.save(&cfg)?;
        drop(lock);
        Ok(previous)
    })
    .await
    .map_err(internal_error)?
    .map_err(|e| user_error(&e))?;

    // Vanilla on the same game version needs nothing installed.
    if req.change.loader == LoaderKind::Vanilla && !req.change.changes_game_version(&previous) {
        return Ok(());
    }
    ctx.stage(Stage::InstallingLoader);
    let launch_ctx =
        LaunchContext::new(req.dirs.clone(), req.http.clone()).with_global_config(&req.global).with_forge_installer();
    // Offline credentials: `prepare` only needs a name; nothing is launched.
    let request = hermes_launch::LaunchRequest::new(id, Credentials::offline("Player"));
    let sink = ctx.sink();
    let cancel = ctx.cancel.clone();
    let installed = tokio::spawn(async move {
        // Dropping the prepared launch releases the instance lock it holds.
        hermes_launch::prepare(&launch_ctx, request, sink, &cancel).await.map(drop)
    })
    .await
    .map_err(internal_error)
    .and_then(|r| r.map_err(|e| user_error(&e)));
    if let Err(err) = installed {
        let restore = tokio::task::spawn_blocking(move || repo.save(&previous)).await;
        if !matches!(restore, Ok(Ok(()))) {
            tracing::warn!("could not restore instance.toml after a failed loader change");
        }
        return Err(err);
    }
    Ok(())
}

/// Localized job title.
pub fn job_title(name: &str, change: &GameLoaderChange) -> Message {
    let target = match (&change.loader, &change.loader_version) {
        (LoaderKind::Vanilla, _) | (_, None) => format!("Minecraft {}", change.game_version),
        (loader, Some(v)) => format!("Minecraft {} · {} {v}", change.game_version, loader.display_name()),
    };
    Message::new("loader-job-title").arg("name", name.to_owned()).arg("target", target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lv(v: &str, stable: bool, recommended: bool, latest: bool) -> LoaderVersion {
        LoaderVersion { version: v.into(), maven_version: v.into(), stable, recommended, latest }
    }

    fn config(loader: LoaderKind, version: Option<&str>) -> InstanceConfig {
        let mut cfg = InstanceConfig {
            schema_version: 1,
            instance: hermes_core::instance::InstanceMeta {
                id: InstanceId::parse("test").unwrap(),
                name: "Test".into(),
                group: None,
                icon: None,
                created: time::OffsetDateTime::UNIX_EPOCH,
                notes: String::new(),
            },
            game: hermes_core::instance::GameSpec { version: "1.21.1".into(), version_sha1: Some("abc".into()) },
            loader: Default::default(),
            java: Default::default(),
            window: Default::default(),
            launch: Default::default(),
            source: None,
            sandbox: Default::default(),
            jar_mods: Vec::new(),
            bedrock: None,
        };
        cfg.loader.kind = loader;
        cfg.loader.version = version.map(Into::into);
        cfg
    }

    #[test]
    fn only_loaders_with_versions_are_offered() {
        let mut lists = HashMap::new();
        lists.insert(LoaderKind::Fabric, vec![lv("0.16.9", true, false, false)]);
        lists.insert(LoaderKind::Forge, Vec::new());
        lists.insert(LoaderKind::NeoForge, vec![lv("21.1.77", true, false, false)]);
        assert_eq!(supported_loaders(&lists), vec![LoaderKind::Vanilla, LoaderKind::Fabric, LoaderKind::NeoForge]);
        assert_eq!(supported_loaders(&HashMap::new()), vec![LoaderKind::Vanilla]);
    }

    #[test]
    fn picks_recommended_latest_and_specific() {
        let forge =
            vec![lv("52.0.40", true, false, true), lv("52.0.30", true, false, false), lv("52.0.28", true, true, false)];
        assert_eq!(resolve_pick(&LoaderPick::Recommended, &forge).as_deref(), Some("52.0.28"));
        assert_eq!(resolve_pick(&LoaderPick::Latest, &forge).as_deref(), Some("52.0.40"));
        assert_eq!(resolve_pick(&LoaderPick::Specific("52.0.30".into()), &forge).as_deref(), Some("52.0.30"));
        assert_eq!(resolve_pick(&LoaderPick::Specific("1.0".into()), &forge), None);
        // Fabric: no promotions; recommended = newest stable, latest = newest.
        let fabric = vec![lv("0.17.0-beta.1", false, false, false), lv("0.16.9", true, false, false)];
        assert_eq!(resolve_pick(&LoaderPick::Recommended, &fabric).as_deref(), Some("0.16.9"));
        assert_eq!(resolve_pick(&LoaderPick::Latest, &fabric).as_deref(), Some("0.17.0-beta.1"));
        assert_eq!(resolve_pick(&LoaderPick::Recommended, &[]), None);
    }

    #[test]
    fn applies_loader_and_version_changes() {
        let mut cfg = config(LoaderKind::Vanilla, None);
        let add_fabric = GameLoaderChange {
            game_version: "1.21.1".into(),
            loader: LoaderKind::Fabric,
            loader_version: Some("0.16.9".into()),
        };
        assert!(!add_fabric.is_noop(&cfg));
        assert!(add_fabric.apply(&mut cfg));
        assert_eq!((cfg.loader.kind, cfg.loader.version.as_deref()), (LoaderKind::Fabric, Some("0.16.9")));
        assert_eq!(cfg.game.version_sha1.as_deref(), Some("abc"), "same game version keeps the pin");
        assert!(add_fabric.is_noop(&cfg));

        // Removing the loader = Vanilla without a version; changing MC drops the client pin.
        let to_vanilla = GameLoaderChange {
            game_version: "1.20.1".into(),
            loader: LoaderKind::Vanilla,
            loader_version: Some("x".into()),
        };
        assert!(to_vanilla.changes_game_version(&cfg));
        assert!(to_vanilla.apply(&mut cfg));
        assert_eq!((cfg.loader.kind, cfg.loader.version.as_deref()), (LoaderKind::Vanilla, None));
        assert_eq!(cfg.game.version, "1.20.1");
        assert_eq!(cfg.game.version_sha1, None);

        // A loader without a version is refused and leaves the config alone.
        let before = cfg.clone();
        let broken =
            GameLoaderChange { game_version: "1.20.1".into(), loader: LoaderKind::Forge, loader_version: None };
        assert!(!broken.apply(&mut cfg));
        assert_eq!(cfg, before);
    }

    #[test]
    fn mod_compatibility_by_format() {
        use ModFormat::*;
        assert_eq!(runs_on(&[Fabric], LoaderKind::Quilt), Some(true));
        assert_eq!(runs_on(&[Fabric], LoaderKind::Forge), Some(false));
        assert_eq!(runs_on(&[ModsToml], LoaderKind::NeoForge), Some(true));
        assert_eq!(runs_on(&[NeoForgeModsToml], LoaderKind::Forge), Some(false));
        assert_eq!(runs_on(&[Fabric, ModsToml], LoaderKind::Forge), Some(true), "multi-loader jar");
        assert_eq!(runs_on(&[McModInfo], LoaderKind::Vanilla), Some(false));
        assert_eq!(runs_on(&[], LoaderKind::Fabric), None);
        assert_eq!(made_for(&[Quilt]), Some(LoaderKind::Quilt));
        let mods = vec![
            ScannedMod { path: "a.jar".into(), name: "A".into(), formats: vec![Fabric] },
            ScannedMod { path: "b.jar".into(), name: "B".into(), formats: vec![ModsToml] },
            ScannedMod { path: "c.jar".into(), name: "C".into(), formats: vec![] },
        ];
        let bad: Vec<&str> = incompatible(&mods, LoaderKind::Forge).iter().map(|m| m.name.as_str()).collect();
        assert_eq!(bad, vec!["A"]);
        assert_eq!(incompatible(&mods, LoaderKind::Vanilla).len(), 2);
    }

    #[test]
    fn scan_and_disable_mods_on_disk() {
        use std::io::Write as _;
        let d = tempfile::tempdir().unwrap();
        let mods = d.path().join(".minecraft/mods");
        std::fs::create_dir_all(&mods).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(mods.join("sodium.jar")).unwrap());
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(br#"{"id":"sodium","name":"Sodium"}"#).unwrap();
        zip.finish().unwrap();
        std::fs::write(mods.join("unknown.jar"), b"not a zip").unwrap();
        let scanned = scan_mods(&d.path().join(".minecraft")).unwrap();
        assert_eq!(scanned.len(), 2);
        let bad: Vec<PathBuf> = incompatible(&scanned, LoaderKind::Vanilla).iter().map(|m| m.path.clone()).collect();
        assert_eq!(bad.len(), 1);
        assert_eq!(disable_mods(d.path(), &bad).unwrap(), 1);
        assert!(mods.join("sodium.jar.disabled").is_file());
        assert_eq!(scan_mods(&d.path().join(".minecraft")).unwrap().len(), 1);
    }

    /// Real end-to-end check (network, GPU, desktop): a vanilla instance is switched to Fabric by
    /// the job body, then launched until the main menu. Gated: `#[ignore]` **and** `HERMES_E2E=1`;
    /// data root `HERMES_E2E_ROOT` or `%TEMP%\hermes-e2e` (never the user's data folder).
    ///
    /// ```text
    /// $env:HERMES_E2E="1"; cargo test -p hermes-app --lib loader_change::tests::e2e -- --ignored --nocapture
    /// ```
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "real install + launch: needs HERMES_E2E=1, network, a GPU and an interactive desktop"]
    async fn e2e_vanilla_to_fabric_launches() {
        use hermes_core::LogLevel;
        use hermes_launch::GameEvent;
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        if std::env::var("HERMES_E2E").as_deref() != Ok("1") {
            eprintln!("HERMES_E2E != 1; skipping");
            return;
        }
        let root = std::env::var_os("HERMES_E2E_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("hermes-e2e"));
        let dirs = DataDirs::at(root);
        dirs.ensure().unwrap();
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        let repo = InstanceRepo::new(dirs.clone());
        let game = "1.21.1";
        let name = format!("loader-change {}", uuid::Uuid::new_v4().simple());
        let inst = repo.create(hermes_instance::NewInstance::vanilla(name, game)).unwrap();
        assert_eq!(inst.config.loader.kind, LoaderKind::Vanilla);

        // The UI's choice: Fabric, "Recommended" build from hermes-meta.
        let meta = hermes_meta::MetaClient::new(http.clone(), dirs.clone());
        let list = meta.loader_versions(LoaderKind::Fabric, game, hermes_meta::CachePolicy::Normal).await.unwrap();
        let lists = HashMap::from([(LoaderKind::Fabric, list.clone())]);
        assert!(supported_loaders(&lists).contains(&LoaderKind::Fabric));
        let version = resolve_pick(&LoaderPick::Recommended, &list).unwrap();
        let change = GameLoaderChange {
            game_version: game.into(),
            loader: LoaderKind::Fabric,
            loader_version: Some(version.clone()),
        };
        let req = ApplyRequest {
            instance_id: inst.id.as_str().to_owned(),
            dir: inst.dir.clone(),
            change,
            backup_worlds: true,
            dirs: dirs.clone(),
            http: http.clone(),
            global: GlobalConfig::default(),
        };
        let t0 = Instant::now();
        run(req, JobCtx::detached()).await.unwrap_or_else(|e| panic!("loader change failed: {e:?}"));
        eprintln!("[e2e] switched to Fabric {version} in {:?}", t0.elapsed());
        let cfg = repo.load(&inst.id).unwrap().config;
        assert_eq!((cfg.loader.kind, cfg.loader.version.as_deref()), (LoaderKind::Fabric, Some(version.as_str())));
        assert!(!hermes_instance::is_running(&inst.dir), "the job released the instance lock");

        // Launch it like the Play button does.
        let ctx = LaunchContext::new(dirs.clone(), http.clone()).with_forge_installer();
        let prepared = hermes_launch::prepare(
            &ctx,
            hermes_launch::LaunchRequest::new(inst.id.clone(), Credentials::offline("HermesE2E")),
            Arc::new(hermes_core::NullProgress),
            &tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
        let mut session = hermes_launch::launch(prepared, hermes_launch::LaunchOptions::default()).await.unwrap();
        let mut events = session.take_events().unwrap();
        let (mut fabric, mut ready) = (false, false);
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(300) && !ready {
            match tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
                Ok(Some(GameEvent::Log(l))) => {
                    if l.message.contains("Fabric Loader") || l.message.contains("fabricloader") {
                        fabric = true;
                    }
                    if l.level >= LogLevel::Warn {
                        eprintln!("[game {:?}] {}", l.level, l.message.lines().next().unwrap_or(""));
                    }
                    // Sound may be unavailable on test machines: the block atlas also means the
                    // resources loaded and the title screen is up.
                    ready = ["Sound engine started", "OpenAL initialized"].iter().any(|p| l.message.contains(p))
                        || (l.message.contains("Created:") && l.message.contains("blocks.png-atlas"));
                }
                Ok(Some(GameEvent::Exited(info))) => panic!("game exited: {info:?}"),
                Ok(None) => break,
                _ => {}
            }
        }
        eprintln!("[e2e] main menu after {:?} (fabric seen: {fabric})", started.elapsed());
        let _ = session.kill();
        let _ = session.wait().await;
        assert!(ready, "the game did not reach the main menu");
        assert!(fabric, "the log does not mention Fabric Loader");
    }
}
