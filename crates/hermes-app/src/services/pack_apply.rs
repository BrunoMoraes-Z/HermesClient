//! Whole-modpack update (and version switch): download the chosen pack version, diff it against
//! what the installed version put in the instance (`hermes_instance::modpack`), apply the changes
//! through a rollback journal, then switch the game/loader version when the pack needs it
//! (reusing [`crate::services::loader_change::run`]). Design: `crates/hermes-app/docs/modpack-updates.md`.

#![allow(clippy::result_large_err)]

use std::io::BufReader;
use std::path::{Path, PathBuf};

use hermes_core::instance::{Platform as SourcePlatform, SourceSpec};
use hermes_core::jobs::UserFacingError;
use hermes_core::{InstanceConfig, InstanceId, Message, Stage};
use hermes_instance::content::{ContentLock, hash_file};
use hermes_instance::modpack::{
    self, ConflictPolicy, PackChannel, PackFile, PackFileOrigin, PackState, TargetFile, UpdatePlan, UpdateSummary,
};
use hermes_instance::{InstanceError, InstanceLock, InstanceRepo, worlds};
use hermes_net::{DownloadSpec, HttpClient};
use hermes_platforms::curseforge::{CurseForgeClient, CurseForgeConfig};
use hermes_platforms::modrinth::ModrinthClient;
use hermes_platforms::pack::{
    MrpackOptions, OpenedPack, PackError, PackFormat, PackLimits, PackPlan, SafeArchive, open_pack,
    resolve_curseforge_pack, sanitize_file_name,
};
use hermes_platforms::{Platform, PlatformError, ProjectVersion};
use hermes_store::{DataDirs, GlobalConfig};

use super::errors::{internal_error, user_error, user_error_from};
use super::jobs::JobCtx;
use super::loader_change::{self, GameLoaderChange};

/// Platform of a recorded source, when updates are supported there.
pub fn platform_of(p: SourcePlatform) -> Option<Platform> {
    match p {
        SourcePlatform::Modrinth => Some(Platform::Modrinth),
        SourcePlatform::Curseforge => Some(Platform::CurseForge),
        _ => None,
    }
}

fn source_platform(p: PackFormat) -> SourcePlatform {
    match p {
        PackFormat::Modrinth => SourcePlatform::Modrinth,
        PackFormat::CurseForge => SourcePlatform::Curseforge,
        PackFormat::Ftb => SourcePlatform::Ftb,
    }
}

fn pack_err(e: PackError) -> UserFacingError {
    PlatformError::Pack(e).to_user_error()
}

fn inst_err(e: InstanceError) -> UserFacingError {
    user_error(&e)
}

fn io_err(path: &Path, e: std::io::Error) -> UserFacingError {
    inst_err(InstanceError::Io { path: path.to_path_buf(), source: e })
}

/// The pack's files (what the pack would put in the game folder). Download hashes come from the
/// manifest; overrides are hashed from `override_root/<path>` (the staging folder, or the game
/// folder right after an install). An override replaces a download at the same path.
pub fn pack_targets(plan: &PackPlan, override_root: &Path) -> Vec<TargetFile> {
    let mut out: Vec<TargetFile> = Vec::new();
    let put = |t: TargetFile, out: &mut Vec<TargetFile>| match out.iter_mut().find(|x| x.path == t.path) {
        Some(x) => *x = t,
        None => out.push(t),
    };
    for d in plan.downloads.iter().filter(|d| !d.optional || d.enabled_by_default) {
        let t = TargetFile {
            path: d.dest_rel.clone(),
            sha1: d.hashes.sha1.clone().map(|h| h.to_ascii_lowercase()),
            size: d.size,
            origin: PackFileOrigin::Download,
            optional: d.optional,
            project: d
                .source
                .as_ref()
                .map(|s| s.project_id.clone())
                .or_else(|| d.urls.iter().find_map(|u| modrinth_project_of(u))),
        };
        put(t, &mut out);
    }
    for m in &plan.manual {
        let Some(path) = m.dest_rel.clone() else { continue };
        let t = TargetFile {
            path,
            sha1: m.hashes.sha1.clone().map(|h| h.to_ascii_lowercase()),
            size: m.size,
            origin: PackFileOrigin::Manual,
            optional: false,
            project: Some(m.project_id.clone()),
        };
        put(t, &mut out);
    }
    for o in &plan.overrides {
        let file = override_root.join(&o.dest_rel);
        let Ok(h) = hash_file(&file) else { continue };
        let t = TargetFile {
            path: o.dest_rel.clone(),
            sha1: Some(h.sha1),
            size: Some(h.size),
            origin: PackFileOrigin::Override,
            optional: false,
            project: None,
        };
        put(t, &mut out);
    }
    out.retain(|t| modpack::is_safe_rel(&t.path));
    out
}

/// Project id in a Modrinth CDN URL (`https://cdn.modrinth.com/data/<project>/versions/...`):
/// `.mrpack` entries carry no project id, and summaries pair old and new files by project.
fn modrinth_project_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://cdn.modrinth.com/data/")?;
    let (project, tail) = rest.split_once('/')?;
    (tail.starts_with("versions/") && !project.is_empty() && project.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| project.to_owned())
}

/// Records which files the pack put in a freshly installed instance (`.hermes/pack.json`).
/// Called by the modpack import right after the overrides were extracted.
pub fn record_install(
    instance_dir: &Path,
    game_dir: &Path,
    plan: &PackPlan,
    source: Option<&SourceSpec>,
) -> Result<PackState, InstanceError> {
    let files: Vec<PackFile> = pack_targets(plan, game_dir)
        .into_iter()
        .filter_map(|t| {
            let sha1 = t.sha1.clone().or_else(|| hash_file(&game_dir.join(&t.path)).ok().map(|h| h.sha1))?;
            Some(t.to_pack_file(sha1))
        })
        .collect();
    let state = PackState {
        schema_version: modpack::PACK_STATE_SCHEMA_VERSION,
        platform: source.map(|s| s.platform).unwrap_or_else(|| source_platform(plan.format)),
        project_id: source.map(|s| s.project_id.clone()),
        version_id: source.and_then(|s| s.version_id.clone()),
        version_name: plan.version.clone(),
        pack_name: plan.name.clone(),
        game_version: plan.game_version.clone(),
        loader: plan.loader,
        loader_version: plan.loader_version.clone(),
        channel: PackChannel::default(),
        installed: time::OffsetDateTime::now_utc(),
        files: Some(files),
    };
    state.save(instance_dir)?;
    Ok(state)
}

/// The pack state of an instance: `.hermes/pack.json`, else one derived from `instance.toml`'s
/// `[source]` (instances installed before the file existed; their file list is unknown).
pub fn load_state(instance_dir: &Path, source: Option<&SourceSpec>) -> Option<PackState> {
    match PackState::load(instance_dir) {
        Ok(Some(s)) => return Some(s),
        Ok(None) => {}
        Err(e) => tracing::warn!("unreadable pack.json in {}: {e}", instance_dir.display()),
    }
    let s = source?;
    platform_of(s.platform)?;
    Some(PackState {
        schema_version: modpack::PACK_STATE_SCHEMA_VERSION,
        platform: s.platform,
        project_id: Some(s.project_id.clone()),
        version_id: s.version_id.clone(),
        version_name: None,
        pack_name: String::new(),
        game_version: String::new(),
        loader: Default::default(),
        loader_version: None,
        channel: PackChannel::default(),
        installed: time::OffsetDateTime::UNIX_EPOCH,
        files: None,
    })
}

/// API clients used by the update flow.
#[derive(Clone)]
pub struct Clients {
    pub http: HttpClient,
    pub modrinth: ModrinthClient,
    pub curseforge: CurseForgeClient,
}

impl Clients {
    pub fn new(http: HttpClient) -> Self {
        Self {
            modrinth: ModrinthClient::new(http.clone()),
            curseforge: CurseForgeClient::new(http.clone(), CurseForgeConfig::from_env()),
            http,
        }
    }

    /// Every version of a pack project (newest first).
    pub async fn versions(&self, platform: Platform, project: &str) -> Result<Vec<ProjectVersion>, PlatformError> {
        let mut v = match platform {
            Platform::Modrinth => self.modrinth.versions(project, &Default::default()).await?,
            Platform::CurseForge => {
                let id = project.parse().map_err(|_| PlatformError::InvalidInput(format!("mod id {project:?}")))?;
                self.curseforge.files(id, &Default::default()).await?
            }
            other => return Err(PlatformError::InvalidInput(format!("{other:?} packs cannot be updated"))),
        };
        super::pack_updates::sort_newest_first(&mut v);
        Ok(v)
    }

    /// One version by id (to reconstruct what an older install shipped).
    pub async fn version(&self, platform: Platform, id: &str) -> Result<ProjectVersion, PlatformError> {
        match platform {
            Platform::Modrinth => self.modrinth.version(id).await,
            Platform::CurseForge => {
                let fid = id.parse().map_err(|_| PlatformError::InvalidInput(format!("file id {id:?}")))?;
                self.curseforge
                    .files_by_id(&[fid])
                    .await?
                    .into_iter()
                    .next()
                    .ok_or_else(|| PlatformError::InvalidInput(format!("file {id} not found")))
            }
            other => Err(PlatformError::InvalidInput(format!("{other:?} packs cannot be updated"))),
        }
    }

    /// Changelog of a version as plain text (Modrinth: markdown as is; CurseForge: HTML stripped).
    pub async fn changelog(&self, v: &ProjectVersion) -> Option<String> {
        if let Some(c) = v.changelog.as_ref().filter(|c| !c.trim().is_empty()) {
            return Some(super::pack_updates::plain_changelog(c));
        }
        if v.platform == Platform::CurseForge
            && let (Ok(m), Ok(f)) = (v.project_id.parse(), v.id.parse())
        {
            return match self.curseforge.file_changelog(m, f).await {
                Ok(c) => c.map(|c| super::pack_updates::plain_changelog(&c)),
                Err(e) => {
                    tracing::debug!("changelog unavailable: {e}");
                    None
                }
            };
        }
        None
    }
}

/// A pack version downloaded to the cache and parsed.
pub struct FetchedPack {
    pub zip: PathBuf,
    pub plan: PackPlan,
}

/// Downloads (unless already cached with the right hash) and opens a pack version.
pub async fn fetch_pack(
    clients: &Clients,
    cache: &Path,
    version: &ProjectVersion,
    parallel: usize,
    ctx: &JobCtx,
) -> Result<FetchedPack, UserFacingError> {
    let file = version.primary_file().cloned().ok_or_else(|| {
        user_error_from(
            Message::new("pack-update-failed"),
            Message::new("pack-update-error-no-file").arg("version", version.version_number.as_str()),
            "the version has no file",
        )
    })?;
    let name = sanitize_file_name(&file.filename).map_err(pack_err)?;
    let zip = cache.join("packs").join(name);
    let cached = match (&file.hashes.sha1, zip.is_file()) {
        (Some(want), true) => {
            let z = zip.clone();
            let got = tokio::task::spawn_blocking(move || hash_file(&z).ok().map(|h| h.sha1)).await.ok().flatten();
            got.is_some_and(|g| g.eq_ignore_ascii_case(want))
        }
        _ => false,
    };
    if !cached {
        let url = file.download_url().map_err(|e| e.to_user_error())?.to_owned();
        let spec = DownloadSpec { url, dest: zip.clone(), hash: file.hashes.best_download_hash(), size: file.size };
        crate::ui::content_install::download_all(
            clients.http.clone(),
            parallel,
            vec![spec],
            ctx.sink(),
            ctx.cancel.clone(),
        )
        .await
        .map_err(|e| user_error(&e))?;
    }
    let z = zip.clone();
    let opened = tokio::task::spawn_blocking(move || {
        let f = std::fs::File::open(&z).map_err(|e| PackError::Io { path: z.display().to_string(), source: e })?;
        open_pack(BufReader::new(f), PackLimits::default(), &MrpackOptions::default())
    })
    .await
    .map_err(internal_error)?
    .map_err(pack_err)?;
    let plan = match opened {
        OpenedPack::Modrinth { plan, .. } => plan,
        OpenedPack::CurseForge { pack, .. } => {
            resolve_curseforge_pack(&clients.curseforge, &pack).await.map_err(|e| e.to_user_error())?
        }
    };
    Ok(FetchedPack { zip, plan })
}

/// Extracts the overrides of a fetched pack into `staging` and lists its files.
pub fn stage(fetched: &FetchedPack, staging: &Path) -> Result<Vec<TargetFile>, UserFacingError> {
    std::fs::create_dir_all(staging).map_err(|e| io_err(staging, e))?;
    let f = std::fs::File::open(&fetched.zip).map_err(|e| io_err(&fetched.zip, e))?;
    let mut archive = SafeArchive::open(BufReader::new(f), PackLimits::default()).map_err(pack_err)?;
    archive.extract_overrides(&fetched.plan.overrides, staging).map_err(pack_err)?;
    Ok(pack_targets(&fetched.plan, staging))
}

/// What the installed version shipped: the recorded list, else (older installs) the installed
/// version downloaded again, else nothing known (every pack file then counts as new).
async fn old_files(
    clients: &Clients,
    state: &PackState,
    cache: &Path,
    scratch: &Path,
    parallel: usize,
    ctx: &JobCtx,
) -> Result<Vec<PackFile>, UserFacingError> {
    if let Some(files) = &state.files {
        return Ok(files.clone());
    }
    let (Some(platform), Some(id)) = (platform_of(state.platform), state.version_id.as_deref()) else {
        return Ok(Vec::new());
    };
    let installed = match clients.version(platform, id).await {
        Ok(v) => v,
        Err(e) => {
            tracing::info!("installed pack version {id} not available ({e}); treating every file as new");
            return Ok(Vec::new());
        }
    };
    let fetched = fetch_pack(clients, cache, &installed, parallel, ctx).await?;
    let dir = scratch.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let targets = stage(&fetched, &dir)?;
        let _ = std::fs::remove_dir_all(&dir);
        Ok(targets.into_iter().filter_map(|t| t.sha1.clone().map(|s| t.to_pack_file(s))).collect())
    })
    .await
    .map_err(internal_error)?
}

/// Result of the dry run shown in the update dialog.
#[derive(Debug, Clone, Default)]
pub struct Analysis {
    pub summary: UpdateSummary,
    /// `(game version, loader, loader version)` when the new pack needs a different one.
    pub loader_change: Option<GameLoaderChange>,
    /// Bytes to download for the files that change.
    pub download_bytes: u64,
    /// Files its authors only allow downloading by hand.
    pub manual: usize,
    /// The installed version's file list was unknown and had to be reconstructed or guessed.
    pub reconstructed: bool,
}

/// Inputs of [`analyze`] and [`run`].
#[derive(Clone)]
pub struct UpdateRequest {
    pub instance_id: String,
    pub instance_dir: PathBuf,
    pub target: ProjectVersion,
    pub policy: ConflictPolicy,
    /// Back up the worlds and the settings (`config/`, `options.txt`...) first.
    pub backup: bool,
    pub dirs: DataDirs,
    pub http: HttpClient,
    pub global: GlobalConfig,
    pub parallel: usize,
}

fn work_dir(instance_dir: &Path) -> PathBuf {
    instance_dir.join(".hermes").join(modpack::UPDATE_WORK_DIR)
}

fn game_dir(instance_dir: &Path) -> PathBuf {
    instance_dir.join(hermes_instance::repo::GAME_DIR)
}

fn load_config(dirs: &DataDirs, id: &str) -> Result<InstanceConfig, UserFacingError> {
    let id = InstanceId::parse(id).ok_or_else(|| internal_error(format!("invalid instance id {id:?}")))?;
    Ok(InstanceRepo::new(dirs.clone()).load(&id).map_err(inst_err)?.config)
}

fn change_for(plan: &PackPlan, cfg: &InstanceConfig) -> Option<GameLoaderChange> {
    let change = GameLoaderChange {
        game_version: plan.game_version.clone(),
        loader: plan.loader,
        loader_version: plan.loader_version.clone().filter(|_| plan.loader != hermes_core::LoaderKind::Vanilla),
    };
    (!change.is_noop(cfg)).then_some(change)
}

/// Dry run for the dialog: downloads the target version, diffs it and summarizes (nothing in the
/// instance changes; the staging folder is removed again).
pub async fn analyze(req: UpdateRequest, ctx: JobCtx) -> Result<Analysis, UserFacingError> {
    let clients = Clients::new(req.http.clone());
    let cfg = load_config(&req.dirs, &req.instance_id)?;
    let state = load_state(&req.instance_dir, cfg.source.as_ref())
        .ok_or_else(|| internal_error("the instance has no modpack source"))?;
    ctx.stage(Stage::ResolvingVersion);
    let fetched = fetch_pack(&clients, &req.dirs.cache, &req.target, req.parallel, &ctx).await?;
    let scratch = req.dirs.cache.join("pack-preview").join(uuid::Uuid::new_v4().simple().to_string());
    let old = old_files(&clients, &state, &req.dirs.cache, &scratch.join("old"), req.parallel, &ctx).await?;
    let reconstructed = state.files.is_none();
    let change = change_for(&fetched.plan, &cfg);
    let (dir, policy) = (req.instance_dir.clone(), req.policy);
    ctx.stage(Stage::VerifyingFiles);
    tokio::task::spawn_blocking(move || {
        let staging = scratch.join("new");
        let result = (|| {
            let targets = stage(&fetched, &staging)?;
            let game = game_dir(&dir);
            let plan = modpack::plan_update(&old, &targets, &mut |p| modpack::disk_state(&game, p), policy)
                .map_err(inst_err)?;
            Ok(analysis_of(&plan, &fetched.plan, change, reconstructed))
        })();
        let _ = std::fs::remove_dir_all(&scratch);
        result
    })
    .await
    .map_err(internal_error)?
}

fn analysis_of(plan: &UpdatePlan, pack: &PackPlan, change: Option<GameLoaderChange>, reconstructed: bool) -> Analysis {
    let installs: Vec<&str> = plan.installs().map(|a| a.path.as_str()).collect();
    let download_bytes =
        pack.downloads.iter().filter(|d| installs.contains(&d.dest_rel.as_str())).filter_map(|d| d.size).sum();
    let manual = pack.manual.iter().filter(|m| m.dest_rel.as_deref().is_some_and(|p| installs.contains(&p))).count();
    Analysis { summary: plan.summary(), loader_change: change, download_bytes, manual, reconstructed }
}

/// What the job did.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub version: String,
    /// Manual downloads still missing (listed in the Content tab).
    pub missing: usize,
    pub summary: UpdateSummary,
}

/// Snapshot taken before changing anything, restored on failure.
struct Previous {
    config: InstanceConfig,
    state: Option<PackState>,
    lock: Option<ContentLock>,
}

fn restore(dirs: &DataDirs, dir: &Path, prev: &Previous, journal: Option<&modpack::Journal>) {
    let game = game_dir(dir);
    if let Some(j) = journal
        && let Err(e) = j.rollback(&game)
    {
        tracing::error!("modpack update rollback incomplete: {e}");
    }
    if let Err(e) = InstanceRepo::new(dirs.clone()).save(&prev.config) {
        tracing::error!("could not restore instance.toml: {e}");
    }
    let state = match &prev.state {
        Some(s) => s.save(dir),
        None => PackState::remove(dir),
    };
    if let Err(e) = state {
        tracing::warn!("could not restore pack.json: {e}");
    }
    if let Some(l) = &prev.lock
        && let Err(e) = l.save(dir)
    {
        tracing::warn!("could not restore hermes.lock: {e}");
    }
}

/// The job body: download, diff, back up, apply (journaled), record, then switch the loader.
/// Any failure leaves the instance as it was.
pub async fn run(req: UpdateRequest, ctx: JobCtx) -> Result<Outcome, UserFacingError> {
    let clients = Clients::new(req.http.clone());
    let dir = req.instance_dir.clone();
    let game = game_dir(&dir);
    let work = work_dir(&dir);
    let config = load_config(&req.dirs, &req.instance_id)?;
    let state =
        load_state(&dir, config.source.as_ref()).ok_or_else(|| internal_error("the instance has no modpack source"))?;
    // Refused while the game runs; held until the files are in place.
    let d = dir.clone();
    let lock = tokio::task::spawn_blocking(move || InstanceLock::acquire(&d))
        .await
        .map_err(internal_error)?
        .map_err(inst_err)?;

    ctx.stage(Stage::ResolvingVersion);
    let fetched = fetch_pack(&clients, &req.dirs.cache, &req.target, req.parallel, &ctx).await?;
    // A journal left by an interrupted update belongs to an update whose files are in place.
    let _ = std::fs::remove_dir_all(&work);
    let old = old_files(&clients, &state, &req.dirs.cache, &work.join("old"), req.parallel, &ctx).await?;
    let staging = work.join("staging");
    let (g, s, policy) = (game.clone(), staging.clone(), req.policy);
    let (fetched, targets, plan) = tokio::task::spawn_blocking(move || -> Result<_, UserFacingError> {
        let targets = stage(&fetched, &s)?;
        let plan =
            modpack::plan_update(&old, &targets, &mut |p| modpack::disk_state(&g, p), policy).map_err(inst_err)?;
        Ok((fetched, targets, plan))
    })
    .await
    .map_err(internal_error)??;

    // Downloads of the files that change, into the staging folder (hash verified).
    ctx.stage(Stage::DownloadingContent);
    let installs: Vec<String> = plan.installs().map(|a| a.path.clone()).collect();
    let specs: Vec<DownloadSpec> = fetched
        .plan
        .downloads
        .iter()
        .filter(|d| installs.contains(&d.dest_rel))
        .filter_map(|d| d.to_download_spec(&staging))
        .collect();
    crate::ui::content_install::download_all(req.http.clone(), req.parallel, specs, ctx.sink(), ctx.cancel.clone())
        .await
        .map_err(|e| user_error(&e))?;
    let manual: Vec<_> = fetched
        .plan
        .manual
        .iter()
        .filter(|m| m.dest_rel.as_ref().is_some_and(|p| installs.contains(p)))
        .cloned()
        .collect();

    ctx.stage(Stage::Custom(String::new()));
    let (dirs, d, s, w, sink, cancel) =
        (req.dirs.clone(), dir.clone(), staging.clone(), work.clone(), ctx.sink(), ctx.cancel.clone());
    let (target, backup, pack) = (req.target.clone(), req.backup, fetched.plan.clone());
    let committed = tokio::task::spawn_blocking(move || -> Result<_, UserFacingError> {
        let _lock = lock;
        let game = game_dir(&d);
        // Blocked files the user already downloaded (Downloads folder): staged like the others.
        let manual_dirs = crate::ui::pack_import::manual_dirs_for(None);
        crate::ui::pack_import::place_manual_files(&manual, &[], &manual_dirs, &s);
        let previous = Previous {
            config: config.clone(),
            state: PackState::load(&d).ok().flatten(),
            lock: ContentLock::load(&d).ok(),
        };
        if backup {
            let backups = worlds::backups_dir(&d);
            for world in worlds::list_worlds(&game).map_err(inst_err)? {
                worlds::backup_world(
                    &world.path,
                    &backups,
                    worlds::DEFAULT_BACKUPS_KEPT,
                    &|done, total| sink.bytes(done, Some(total)),
                    &|| !cancel.is_cancelled(),
                )
                .map_err(inst_err)?;
            }
            let label = format!("pack-{}", state.version_name.as_deref().unwrap_or("settings"));
            modpack::backup_settings(&game, &backups, &label, &|| !cancel.is_cancelled()).map_err(inst_err)?;
        }
        let summary = plan.summary();
        let applied = modpack::apply_plan(&game, &plan, &s, &w.join("journal")).map_err(inst_err)?;
        let record = (|| -> Result<(), UserFacingError> {
            // The record keeps the pack's hashes (not the user's) so the next update still sees
            // which files the user changed.
            let files: Vec<PackFile> = targets
                .iter()
                .filter_map(|t| {
                    let sha1 = t.sha1.clone().or_else(|| hash_file(&game.join(&t.path)).ok().map(|h| h.sha1))?;
                    Some(t.to_pack_file(sha1))
                })
                .collect();
            let new_state = PackState {
                schema_version: modpack::PACK_STATE_SCHEMA_VERSION,
                platform: state.platform,
                project_id: state.project_id.clone().or_else(|| Some(target.project_id.clone())),
                version_id: Some(target.id.clone()),
                version_name: pack.version.clone().or_else(|| Some(target.version_number.clone())),
                pack_name: pack.name.clone(),
                game_version: pack.game_version.clone(),
                loader: pack.loader,
                loader_version: pack.loader_version.clone(),
                channel: state.channel,
                installed: time::OffsetDateTime::now_utc(),
                files: Some(files),
            };
            new_state.save(&d).map_err(inst_err)?;
            let mut cfg = config.clone();
            cfg.source = Some(SourceSpec {
                platform: state.platform,
                project_id: new_state.project_id.clone().unwrap_or_default(),
                version_id: Some(target.id.clone()),
            });
            InstanceRepo::new(dirs.clone()).save(&cfg).map_err(inst_err)?;
            let mut lock = ContentLock::rebuild(&game, previous.lock.as_ref().unwrap_or(&ContentLock::default()))
                .map_err(inst_err)?;
            crate::ui::pack_import::assign_pack_sources(&mut lock, &pack);
            lock.save(&d).map_err(inst_err)?;
            if !applied.missing.is_empty() {
                let pending: Vec<_> = pack
                    .manual
                    .iter()
                    .filter(|m| m.dest_rel.as_ref().is_some_and(|p| applied.missing.contains(p)))
                    .map(|m| crate::services::manual::PendingFile::new(m.clone(), None, true))
                    .collect();
                if let Err(e) = crate::services::manual::add_pending(&d, pending) {
                    tracing::warn!("could not record the pending manual downloads: {e}");
                }
            }
            Ok(())
        })();
        if let Err(e) = record {
            restore(&dirs, &d, &previous, Some(&applied.journal));
            return Err(e);
        }
        let _ = std::fs::remove_dir_all(&s);
        Ok((applied, previous, summary))
    })
    .await
    .map_err(internal_error)??;
    let (applied, previous, summary) = committed;

    // The pack needs another game/loader version: install it (the loader-change service writes
    // `instance.toml` and runs the installers). Failing that, everything above is undone.
    if let Some(change) = change_for(&fetched.plan, &previous.config) {
        let apply = loader_change::ApplyRequest {
            instance_id: req.instance_id.clone(),
            dir: dir.clone(),
            change,
            backup_worlds: false,
            dirs: req.dirs.clone(),
            http: req.http.clone(),
            global: req.global.clone(),
        };
        if let Err(e) = loader_change::run(apply, ctx.clone()).await {
            let (dirs, d) = (req.dirs.clone(), dir.clone());
            let journal = applied.journal.clone();
            let _ = tokio::task::spawn_blocking(move || match InstanceLock::acquire(&d) {
                Ok(_lock) => restore(&dirs, &d, &previous, Some(&journal)),
                Err(err) => tracing::error!("cannot roll the modpack update back: {err}"),
            })
            .await;
            return Err(e);
        }
    }
    let missing = applied.missing.len();
    if let Err(e) = applied.journal.commit() {
        tracing::warn!("could not remove the update journal: {e}");
    }
    let _ = std::fs::remove_dir_all(&work);
    Ok(Outcome { version: req.target.version_number.clone(), missing, summary })
}

/// Localized job title.
pub fn job_title(name: &str, version: &str) -> Message {
    Message::new("pack-update-job").arg("name", name.to_owned()).arg("version", version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermes_platforms::FileHashes;
    use hermes_platforms::pack::{OverrideEntry, PlannedDownload, PlannedSource};

    fn plan() -> PackPlan {
        PackPlan {
            format: PackFormat::Modrinth,
            name: "Pack".into(),
            version: Some("2.0".into()),
            summary: None,
            author: None,
            game_version: "1.21.1".into(),
            loader: hermes_core::LoaderKind::Fabric,
            loader_version: Some("0.16.9".into()),
            downloads: vec![
                PlannedDownload {
                    urls: vec!["https://cdn.modrinth.com/a.jar".into()],
                    dest_rel: "mods/a.jar".into(),
                    hashes: FileHashes { sha1: Some("AA".into()), ..Default::default() },
                    size: Some(10),
                    optional: false,
                    enabled_by_default: true,
                    source: Some(PlannedSource {
                        platform: Platform::Modrinth,
                        project_id: "P".into(),
                        file_id: "V".into(),
                    }),
                },
                PlannedDownload {
                    urls: vec!["https://cdn.modrinth.com/off.jar".into()],
                    dest_rel: "mods/off.jar".into(),
                    hashes: FileHashes::default(),
                    size: Some(5),
                    optional: true,
                    enabled_by_default: false,
                    source: None,
                },
                PlannedDownload {
                    urls: vec!["https://cdn.modrinth.com/c.txt".into()],
                    dest_rel: "config/c.txt".into(),
                    hashes: FileHashes { sha1: Some("bb".into()), ..Default::default() },
                    size: Some(1),
                    optional: false,
                    enabled_by_default: true,
                    source: None,
                },
            ],
            overrides: vec![OverrideEntry {
                zip_path: "overrides/config/c.txt".into(),
                dest_rel: "config/c.txt".into(),
            }],
            manual: Vec::new(),
            warnings: Vec::new(),
        }
    }

    #[test]
    fn targets_prefer_overrides_and_skip_unselected_optionals() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("config")).unwrap();
        std::fs::write(d.path().join("config/c.txt"), b"abc").unwrap();
        let t = pack_targets(&plan(), d.path());
        assert_eq!(t.len(), 2);
        let a = t.iter().find(|t| t.path == "mods/a.jar").unwrap();
        assert_eq!(
            (a.sha1.as_deref(), a.project.as_deref(), a.origin),
            (Some("aa"), Some("P"), PackFileOrigin::Download)
        );
        let c = t.iter().find(|t| t.path == "config/c.txt").unwrap();
        assert_eq!(c.origin, PackFileOrigin::Override);
        assert_eq!(c.sha1.as_deref(), Some("a9993e364706816aba3e25717850c26c9cd0d89d"));
    }

    #[test]
    fn modrinth_cdn_urls_name_the_project() {
        assert_eq!(
            modrinth_project_of("https://cdn.modrinth.com/data/AANobbMI/versions/abc/sodium.jar").as_deref(),
            Some("AANobbMI")
        );
        assert_eq!(modrinth_project_of("https://cdn.modrinth.com/data/../versions/x"), None);
        assert_eq!(modrinth_project_of("https://github.com/x/y/releases/a.jar"), None);
    }

    #[test]
    fn install_is_recorded() {
        let d = tempfile::tempdir().unwrap();
        let game = d.path().join(".minecraft");
        std::fs::create_dir_all(game.join("config")).unwrap();
        std::fs::write(game.join("config/c.txt"), b"abc").unwrap();
        let source =
            SourceSpec { platform: SourcePlatform::Modrinth, project_id: "proj".into(), version_id: Some("v2".into()) };
        record_install(d.path(), &game, &plan(), Some(&source)).unwrap();
        let s = load_state(d.path(), None).unwrap();
        assert_eq!(
            (s.project_id.as_deref(), s.version_id.as_deref(), s.version_name.as_deref()),
            (Some("proj"), Some("v2"), Some("2.0"))
        );
        assert_eq!(s.files.as_ref().unwrap().len(), 2);
        // Without pack.json the source alone is enough to check for updates.
        let other = tempfile::tempdir().unwrap();
        let legacy = load_state(other.path(), Some(&source)).unwrap();
        assert!(legacy.files.is_none());
        let technic = SourceSpec { platform: SourcePlatform::Technic, project_id: "x".into(), version_id: None };
        assert!(load_state(other.path(), Some(&technic)).is_none());
    }

    // --- End to end against a fake CDN serving two versions of a small `.mrpack` ---------------

    fn mrpack(version: &str, files: &[(&str, &str)]) -> Vec<u8> {
        use std::io::Write as _;
        let index = format!(
            r#"{{"formatVersion":1,"game":"minecraft","versionId":"{version}","name":"Tiny Pack","files":[],
               "dependencies":{{"minecraft":"1.21.1","fabric-loader":"0.16.9"}}}}"#
        );
        let mut out = std::io::Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut out);
        z.start_file("modrinth.index.json", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(index.as_bytes()).unwrap();
        for (path, body) in files {
            z.start_file(format!("overrides/{path}"), zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        out.into_inner()
    }

    fn version(server: &str, id: &str, bytes: &[u8]) -> ProjectVersion {
        ProjectVersion {
            platform: Platform::Modrinth,
            id: id.into(),
            project_id: "tinypack".into(),
            name: format!("Tiny Pack {id}"),
            version_number: id.into(),
            channel: hermes_platforms::ReleaseChannel::Release,
            game_versions: vec!["1.21.1".into()],
            loaders: vec!["fabric".into()],
            date: "2026-12-01T00:00:00Z".into(),
            files: vec![hermes_platforms::VersionFile {
                url: Some(format!("{server}/data/tinypack/{id}.mrpack")),
                filename: format!("tiny-{id}.mrpack"),
                size: Some(bytes.len() as u64),
                hashes: FileHashes::compute(bytes),
                primary: true,
                manual: None,
            }],
            dependencies: Vec::new(),
            changelog: None,
        }
    }

    fn read(game: &Path, rel: &str) -> Option<String> {
        std::fs::read_to_string(game.join(rel)).ok()
    }

    struct Fixture {
        _root: tempfile::TempDir,
        _server: wiremock::MockServer,
        dirs: DataDirs,
        instance: hermes_instance::LoadedInstance,
        v2: ProjectVersion,
    }

    /// An instance installed from v1 (recorded like the import does), touched by the user, and v2
    /// on the fake CDN.
    async fn fixture() -> Fixture {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let v1 = mrpack(
            "1.0",
            &[
                ("mods/old-mod.jar", "old mod"),
                ("mods/kept.jar", "kept"),
                ("config/plain.toml", "a=1"),
                ("config/edited.toml", "b=1"),
                ("options.txt", "version:3953"),
            ],
        );
        let v2 = mrpack(
            "2.0",
            &[
                ("mods/kept.jar", "kept"),
                ("mods/new-mod.jar", "new mod"),
                ("config/plain.toml", "a=2"),
                ("config/edited.toml", "b=2"),
                ("options.txt", "version:3953"),
            ],
        );
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/data/tinypack/2.0.mrpack"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(v2.clone()))
            .mount(&server)
            .await;
        let root = tempfile::tempdir().unwrap();
        let dirs = DataDirs::at(root.path().to_path_buf());
        dirs.ensure().unwrap();
        let repo = InstanceRepo::new(dirs.clone());
        let source = SourceSpec {
            platform: SourcePlatform::Modrinth,
            project_id: "tinypack".into(),
            version_id: Some("1.0".into()),
        };
        let instance = repo
            .create(hermes_instance::NewInstance {
                name: "Tiny".into(),
                group: None,
                icon: None,
                game_version: "1.21.1".into(),
                loader: hermes_core::LoaderKind::Fabric,
                loader_version: Some("0.16.9".into()),
                source: Some(source.clone()),
            })
            .unwrap();
        // Install v1 the way the import does.
        let game = instance.game_dir();
        let OpenedPack::Modrinth { plan, .. } =
            open_pack(std::io::Cursor::new(v1), PackLimits::default(), &MrpackOptions::default()).unwrap()
        else {
            panic!("not an mrpack")
        };
        let f = std::io::Cursor::new(mrpack(
            "1.0",
            &[
                ("mods/old-mod.jar", "old mod"),
                ("mods/kept.jar", "kept"),
                ("config/plain.toml", "a=1"),
                ("config/edited.toml", "b=1"),
                ("options.txt", "version:3953"),
            ],
        ));
        SafeArchive::open(f, PackLimits::default()).unwrap().extract_overrides(&plan.overrides, &game).unwrap();
        record_install(&instance.dir, &game, &plan, Some(&source)).unwrap();
        // The user edits a config, disables nothing, adds a mod and plays a world.
        std::fs::write(game.join("config/edited.toml"), "b=1 # mine").unwrap();
        std::fs::write(game.join("mods/user-added.jar"), "mine").unwrap();
        std::fs::create_dir_all(game.join("saves/World")).unwrap();
        std::fs::write(game.join("saves/World/level.dat"), "world").unwrap();
        let v2 = version(&server.uri(), "2.0", &v2);
        Fixture { _root: root, _server: server, dirs, instance, v2 }
    }

    fn request(f: &Fixture, policy: ConflictPolicy) -> UpdateRequest {
        UpdateRequest {
            instance_id: f.instance.id.as_str().to_owned(),
            instance_dir: f.instance.dir.clone(),
            target: f.v2.clone(),
            policy,
            backup: true,
            dirs: f.dirs.clone(),
            http: HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap(),
            global: GlobalConfig::default(),
            parallel: 2,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn analyze_then_update_keeps_user_changes() {
        let f = fixture().await;
        let game = f.instance.game_dir();
        let a = analyze(request(&f, ConflictPolicy::KeepMine), JobCtx::detached()).await.unwrap();
        assert_eq!(a.summary.mods_added, vec!["new-mod.jar"]);
        assert_eq!(a.summary.mods_removed, vec!["old-mod.jar"]);
        assert_eq!(a.summary.conflicts, vec!["config/edited.toml"]);
        assert_eq!(a.summary.files_changed, 1);
        assert!(a.loader_change.is_none());
        assert_eq!(read(&game, "mods/old-mod.jar").as_deref(), Some("old mod"), "a dry run changes nothing");

        let out = run(request(&f, ConflictPolicy::KeepMine), JobCtx::detached()).await.unwrap();
        assert_eq!((out.version.as_str(), out.missing), ("2.0", 0));
        assert_eq!(read(&game, "mods/old-mod.jar"), None);
        assert_eq!(read(&game, "mods/new-mod.jar").as_deref(), Some("new mod"));
        assert_eq!(read(&game, "mods/user-added.jar").as_deref(), Some("mine"));
        assert_eq!(read(&game, "config/plain.toml").as_deref(), Some("a=2"));
        assert_eq!(read(&game, "config/edited.toml").as_deref(), Some("b=1 # mine"));
        assert_eq!(read(&game, "saves/World/level.dat").as_deref(), Some("world"));
        let state = PackState::load(&f.instance.dir).unwrap().unwrap();
        assert_eq!((state.version_id.as_deref(), state.version_name.as_deref()), (Some("2.0"), Some("2.0")));
        let edited = state.files.unwrap().into_iter().find(|p| p.path == "config/edited.toml").unwrap();
        // The record keeps the pack's hash, so the next update still sees the user's edit.
        assert_eq!(Some(edited.sha1), FileHashes::compute(b"b=2").sha1);
        let cfg = load_config(&f.dirs, f.instance.id.as_str()).unwrap();
        assert_eq!(cfg.source.and_then(|s| s.version_id).as_deref(), Some("2.0"));
        let lock = ContentLock::load(&f.instance.dir).unwrap();
        assert!(lock.get("mods/new-mod.jar").is_some() && lock.get("mods/old-mod.jar").is_none());
        let backups: Vec<_> = std::fs::read_dir(worlds::backups_dir(&f.instance.dir)).unwrap().flatten().collect();
        assert_eq!(backups.len(), 2, "world + settings backups");
        assert!(!work_dir(&f.instance.dir).exists(), "journal and staging cleaned up");
        assert!(!hermes_instance::is_running(&f.instance.dir), "lock released");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn update_uses_pack_version_when_asked_and_is_refused_while_running() {
        let f = fixture().await;
        let game = f.instance.game_dir();
        let held = InstanceLock::acquire(&f.instance.dir).unwrap();
        let err = run(request(&f, ConflictPolicy::UsePack), JobCtx::detached()).await.unwrap_err();
        assert_eq!(err.message.id, "instance-error-running");
        assert_eq!(read(&game, "mods/old-mod.jar").as_deref(), Some("old mod"));
        drop(held);
        run(request(&f, ConflictPolicy::UsePack), JobCtx::detached()).await.unwrap();
        assert_eq!(read(&game, "config/edited.toml").as_deref(), Some("b=2"));
        assert_eq!(read(&game, "mods/user-added.jar").as_deref(), Some("mine"));
    }

    /// Real check (network): installs the second-newest 1.21.1 version of a small Modrinth pack
    /// through the import, finds the newer version with the update check and applies it. Run:
    /// `HERMES_LIVE_DIR=<scratch> cargo test -p hermes-app --lib live_modrinth_pack_update -- --ignored --nocapture`
    /// (`HERMES_LIVE_PACK`: project id or slug, default Fabulously Optimized).
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "downloads a modpack from Modrinth"]
    async fn live_modrinth_pack_update() {
        let root = std::env::var_os("HERMES_LIVE_DIR").map(PathBuf::from).expect("HERMES_LIVE_DIR");
        let project = std::env::var("HERMES_LIVE_PACK").unwrap_or_else(|_| "1KVo5zza".into());
        let game_version = std::env::var("HERMES_LIVE_GAME").unwrap_or_else(|_| "1.21.1".into());
        let dirs = DataDirs::at(root);
        dirs.ensure().unwrap();
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        let clients = Clients::new(http.clone());
        let all = clients.versions(Platform::Modrinth, &project).await.unwrap();
        let pick: Vec<&ProjectVersion> = all
            .iter()
            .filter(|v| {
                v.channel == hermes_platforms::ReleaseChannel::Release && v.game_versions.contains(&game_version)
            })
            .take(2)
            .collect();
        assert_eq!(pick.len(), 2, "two releases for {game_version}");
        let (new, old) = (pick[0].clone(), pick[1].clone());
        println!("installing {} then updating to {}", old.version_number, new.version_number);

        // Install the older version through the real import path.
        let ctx = JobCtx::detached();
        let fetched = fetch_pack(&clients, &dirs.cache, &old, 6, &ctx).await.unwrap();
        let preview = crate::ui::pack_import::preview(http.clone(), fetched.zip.clone()).await.unwrap();
        let repo = std::sync::Arc::new(InstanceRepo::new(dirs.clone()));
        let source = SourceSpec {
            platform: SourcePlatform::Modrinth,
            project_id: old.project_id.clone(),
            version_id: Some(old.id.clone()),
        };
        let deps = crate::ui::pack_import::ImportDeps {
            repo: repo.clone(),
            icons: std::sync::Arc::new(hermes_instance::icons::IconLibrary::for_data(&dirs)),
            http: http.clone(),
            parallel: 6,
        };
        let req = crate::ui::pack_import::ImportRequest {
            path: fetched.zip.clone(),
            preview: std::sync::Arc::new(preview),
            name: format!("pack-update live {}", uuid::Uuid::new_v4().simple()),
            group: None,
            icon: None,
            identity: Some(crate::ui::pack_import::icon::PackIdentity { icon: None, source: Some(source) }),
            sandbox: hermes_core::SandboxProfile::Balanced,
            found: Vec::new(),
        };
        let id = crate::ui::pack_import::install(deps, req, ctx.clone()).await.unwrap();
        let inst = repo.load(&InstanceId::parse(&id).unwrap()).unwrap();
        let game = inst.game_dir();
        let state = PackState::load(&inst.dir).unwrap().expect("pack.json recorded by the import");
        let recorded = state.files.as_ref().map(Vec::len).unwrap_or(0);
        println!("instance {} at {}: {recorded} pack files recorded", id, inst.dir.display());
        assert!(recorded > 0);

        // The user touches the instance.
        std::fs::write(game.join("mods").join("user-added-mod.jar"), b"user").unwrap();
        let edited = state
            .files
            .as_ref()
            .unwrap()
            .iter()
            .find(|f| f.origin == PackFileOrigin::Override && f.path.starts_with("config/"))
            .map(|f| f.path.clone());
        if let Some(p) = &edited {
            std::fs::write(game.join(p), b"# edited by the user\n").unwrap();
        }

        // Detection.
        let pr = crate::services::pack_updates::pack_ref(&id, &inst.dir, inst.config.source.as_ref()).unwrap();
        let cache = std::sync::Mutex::new(crate::services::pack_updates::VersionCache::default());
        let found = crate::services::pack_updates::check_packs(&clients, &[pr], &cache).await;
        let info = found.get(&id).cloned().flatten().expect("an update is detected");
        println!("detected update: {:?} -> {}", info.current, info.label());
        assert_eq!(info.latest.id, new.id);

        // Dry run + apply.
        let request = UpdateRequest {
            instance_id: id.clone(),
            instance_dir: inst.dir.clone(),
            target: new.clone(),
            policy: ConflictPolicy::KeepMine,
            backup: true,
            dirs: dirs.clone(),
            http: http.clone(),
            global: GlobalConfig::default(),
            parallel: 6,
        };
        let a = analyze(request.clone(), JobCtx::detached()).await.unwrap();
        println!("summary: {:?}; loader change {:?}; {} bytes", a.summary, a.loader_change, a.download_bytes);
        let out = run(request, JobCtx::detached()).await.unwrap();
        println!("updated to {} ({} manual missing)", out.version, out.missing);

        let state = PackState::load(&inst.dir).unwrap().unwrap();
        assert_eq!(state.version_id.as_deref(), Some(new.id.as_str()));
        let new_files = state.files.unwrap();
        let mut checked = 0;
        for f in new_files.iter().filter(|f| f.origin == PackFileOrigin::Download && !f.optional) {
            let h = hash_file(&game.join(&f.path)).unwrap_or_else(|_| panic!("{} missing", f.path));
            assert!(h.sha1.eq_ignore_ascii_case(&f.sha1), "{} has the pack's hash", f.path);
            checked += 1;
        }
        println!("{checked} downloaded files verified by SHA-1");
        assert!(game.join("mods/user-added-mod.jar").is_file(), "user-added mod kept");
        if let Some(p) = &edited {
            assert_eq!(std::fs::read(game.join(p)).unwrap(), b"# edited by the user\n", "user edit kept");
        }
        let cfg = repo.load(&inst.id).unwrap().config;
        println!("instance now {} {:?} {:?}", cfg.game.version, cfg.loader.kind, cfg.loader.version);
        assert_eq!(cfg.source.and_then(|s| s.version_id).as_deref(), Some(new.id.as_str()));
    }
}
