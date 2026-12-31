//! "Reinstall" of a Technic or FTB instance: downloads the installed pack version again and puts
//! its content back (`hermes_instance::modpack::plan_reinstall`), keeping worlds, options,
//! configs, servers and the files the user added. The changes are journaled: a failure leaves the
//! instance as it was.

use std::path::{Path, PathBuf};

use hermes_core::instance::{Platform as SourcePlatform, SourceSpec};
use hermes_core::jobs::UserFacingError;
use hermes_core::{InstanceId, Message, Stage};
use hermes_instance::content::{ContentLock, hash_file};
use hermes_instance::modpack::{self, PackFile, PackState, TargetFile};
use hermes_instance::{InstanceLock, InstanceRepo, worlds};
use hermes_net::HttpClient;
use hermes_platforms::curseforge::{CurseForgeClient, CurseForgeConfig};
use hermes_platforms::ftb::{FtbClient, resolve_ftb_pack};
use hermes_platforms::pack::PackPlan;
use hermes_store::DataDirs;

use super::errors::{internal_error, user_error};
use super::jobs::JobCtx;
use super::pack_apply::{pack_targets, record_install};
use crate::ui::technic_install;

/// `true` when the instance's source can be reinstalled.
pub fn supports(source: Option<&SourceSpec>) -> bool {
    source.is_some_and(|s| matches!(s.platform, SourcePlatform::Technic | SourcePlatform::Ftb))
}

#[derive(Clone)]
pub struct ReinstallRequest {
    pub instance_id: String,
    pub instance_dir: PathBuf,
    pub dirs: DataDirs,
    pub http: HttpClient,
    pub parallel: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct Reinstalled {
    /// Files put back or replaced, and duplicated mods removed.
    pub changed: usize,
    /// Manual downloads still missing (listed in the Content tab).
    pub missing: usize,
}

/// The pack's files, downloaded and extracted into the staging folder.
struct Staged {
    targets: Vec<TargetFile>,
    /// FTB only: the pack has a manifest.
    plan: Option<PackPlan>,
    /// Technic packs without builds only offer the current zip: the version that was staged and
    /// its Minecraft version, when they differ from the installed one.
    new_version: Option<(String, Option<String>)>,
}

pub async fn run(req: ReinstallRequest, ctx: JobCtx) -> Result<Reinstalled, UserFacingError> {
    let id = InstanceId::parse(&req.instance_id).ok_or_else(|| internal_error("invalid instance id"))?;
    let repo = InstanceRepo::new(req.dirs.clone());
    let config = repo.load(&id).map_err(|e| user_error(&e))?.config;
    let source = config.source.clone().filter(|s| supports(Some(s)));
    let source = source.ok_or_else(|| internal_error("the instance has no Technic or FTB source"))?;
    let dir = req.instance_dir.clone();
    // Refused while the game runs; held until the files are in place.
    let d = dir.clone();
    let lock = tokio::task::spawn_blocking(move || InstanceLock::acquire(&d))
        .await
        .map_err(internal_error)?
        .map_err(|e| user_error(&e))?;
    let work = dir.join(".hermes").join("reinstall");
    let _ = std::fs::remove_dir_all(&work);
    let staging = work.join("staging");

    ctx.stage(Stage::ResolvingVersion);
    let staged = match source.platform {
        SourcePlatform::Technic => stage_technic(&req, &source, &staging, &ctx).await,
        _ => stage_ftb(&req, &source, &staging, &ctx).await,
    };
    // Nothing was changed yet: do not leave a half-downloaded pack behind (also on cancel).
    let staged = staged.inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&work);
    })?;

    ctx.stage(Stage::VerifyingFiles);
    let result = tokio::task::spawn_blocking(move || -> Result<Reinstalled, UserFacingError> {
        let _lock = lock;
        let game = dir.join(hermes_instance::repo::GAME_DIR);
        let inst_err = |e: hermes_instance::InstanceError| user_error(&e);
        // What the pack ships, hashed before the staged files move: the record for later updates.
        let files: Vec<PackFile> = staged
            .targets
            .iter()
            .filter_map(|t| {
                let sha1 = t.sha1.clone().or_else(|| hash_file(&staging.join(&t.path)).ok().map(|h| h.sha1))?;
                Some(t.to_pack_file(sha1))
            })
            .collect();
        let plan = modpack::plan_reinstall(&game, &staged.targets, &staging).map_err(inst_err)?;
        let changed =
            plan.actions.iter().filter(|a| a.kind.installs() || a.kind == modpack::ActionKind::Remove).count();
        let applied = modpack::apply_plan(&game, &plan, &staging, &work.join("journal")).map_err(inst_err)?;

        let record = || -> Result<(), UserFacingError> {
            let previous = ContentLock::load(&dir).unwrap_or_default();
            let mut content = ContentLock::rebuild(&game, &previous).map_err(inst_err)?;
            if let Some(pack) = &staged.plan {
                crate::ui::pack_import::assign_pack_sources(&mut content, pack);
                let channel = PackState::load(&dir).ok().flatten().map(|s| s.channel);
                let mut state = record_install(&dir, &game, pack, Some(&source)).map_err(inst_err)?;
                state.files = Some(files.clone());
                state.channel = channel.unwrap_or_default();
                state.save(&dir).map_err(inst_err)?;
                let pending: Vec<_> = pack
                    .manual
                    .iter()
                    .filter(|m| m.dest_rel.as_ref().is_some_and(|p| applied.missing.contains(p)))
                    .map(|m| crate::services::manual::PendingFile::new(m.clone(), None, true))
                    .collect();
                if !pending.is_empty()
                    && let Err(e) = crate::services::manual::add_pending(&dir, pending)
                {
                    tracing::warn!("could not record the pending manual downloads: {e}");
                }
            }
            content.save(&dir).map_err(inst_err)?;
            if let Some((version, minecraft)) = &staged.new_version {
                let mut cfg = config.clone();
                technic_install::apply_layout(&game, minecraft.as_deref(), &mut cfg).map_err(|e| user_error(&e))?;
                cfg.source = Some(SourceSpec { version_id: Some(version.clone()), ..source.clone() });
                repo.save(&cfg).map_err(inst_err)?;
            }
            Ok(())
        };
        let missing = applied.missing.len();
        if let Err(e) = record() {
            if let Err(rollback) = applied.journal.rollback(&game) {
                tracing::error!("reinstall rollback incomplete: {rollback}");
            }
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
        // Removed copies of pack mods may hold something the user wants: keep them in the backups.
        let kept =
            worlds::backups_dir(&dir).join(format!("reinstall-{}", time::OffsetDateTime::now_utc().unix_timestamp()));
        for removed in plan.actions.iter().filter(|a| a.kind == modpack::ActionKind::Remove) {
            let rel = removed.disk_rel();
            let target = kept.join(&rel);
            let copied = target.parent().map_or(Ok(()), std::fs::create_dir_all);
            if let Err(e) =
                copied.and_then(|()| std::fs::copy(applied.journal.dir.join("files").join(&rel), &target).map(drop))
            {
                // The journal keeps the file: do not delete it.
                tracing::warn!("could not back up {rel}: {e}");
                let _ = std::fs::remove_dir_all(&staging);
                return Ok(Reinstalled { changed, missing });
            }
        }
        if let Err(e) = applied.journal.commit() {
            tracing::warn!("could not remove the reinstall journal: {e}");
        }
        let _ = std::fs::remove_dir_all(&work);
        Ok(Reinstalled { changed, missing })
    })
    .await
    .map_err(internal_error)??;
    Ok(result)
}

async fn stage_technic(
    req: &ReinstallRequest,
    source: &SourceSpec,
    staging: &Path,
    ctx: &JobCtx,
) -> Result<Staged, UserFacingError> {
    let found = technic_install::stage_installed(
        &req.http,
        &req.dirs.cache,
        req.parallel,
        &source.project_id,
        source.version_id.as_deref(),
        staging,
        ctx,
    )
    .await
    .map_err(|e| user_error(&e))?;
    let dir = staging.to_path_buf();
    let targets = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        list_files(&dir, "", &mut out);
        out
    })
    .await
    .map_err(internal_error)?;
    let new_version = found.version.filter(|v| source.version_id.as_ref() != Some(v)).map(|v| (v, found.minecraft));
    Ok(Staged { targets, plan: None, new_version })
}

/// Every file extracted from a Technic pack.
fn list_files(dir: &Path, rel: &str, out: &mut Vec<TargetFile>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let child = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        match entry.file_type() {
            Ok(t) if t.is_dir() => list_files(&entry.path(), &child, out),
            Ok(t) if t.is_file() && modpack::is_safe_rel(&child) => out.push(TargetFile {
                path: child,
                sha1: None,
                size: None,
                origin: modpack::PackFileOrigin::Override,
                optional: false,
                project: None,
            }),
            _ => {}
        }
    }
}

async fn stage_ftb(
    req: &ReinstallRequest,
    source: &SourceSpec,
    staging: &Path,
    ctx: &JobCtx,
) -> Result<Staged, UserFacingError> {
    let (Ok(pack_id), Some(Ok(version_id))) =
        (source.project_id.parse::<i64>(), source.version_id.as_deref().map(str::parse::<i64>))
    else {
        return Err(internal_error("the FTB source has no numeric pack and version"));
    };
    let ftb = FtbClient::new(req.http.clone());
    let pack = ftb.modpack(pack_id).await.map_err(|e| e.to_user_error())?;
    let curseforge = CurseForgeClient::new(req.http.clone(), CurseForgeConfig::from_env());
    let plan = resolve_ftb_pack(&ftb, Some(&curseforge), &pack, version_id).await.map_err(|e| e.to_user_error())?;

    ctx.stage(Stage::DownloadingContent);
    let specs = plan
        .downloads
        .iter()
        .filter(|d| !d.optional || d.enabled_by_default)
        .filter_map(|d| d.to_download_spec(staging));
    // FTB's own hosts reject parallel requests.
    let (own, other): (Vec<_>, Vec<_>) = specs.partition(|s| hermes_platforms::ftb::is_ftb_host(&s.url));
    for (parallel, specs) in [(req.parallel, other), (1, own)] {
        crate::ui::content_install::download_all(req.http.clone(), parallel, specs, ctx.sink(), ctx.cancel.clone())
            .await
            .map_err(|e| user_error(&e))?;
    }
    let (manual, dir) = (plan.manual.clone(), staging.to_path_buf());
    let plan = tokio::task::spawn_blocking(move || {
        let dirs = crate::ui::pack_import::manual_dirs_for(None);
        crate::ui::pack_import::place_manual_files(&manual, &[], &dirs, &dir);
        plan
    })
    .await
    .map_err(internal_error)?;
    let targets = pack_targets(&plan, staging);
    Ok(Staged { targets, plan: Some(plan), new_version: None })
}

/// Localized job title.
pub fn job_title(name: &str) -> Message {
    Message::new("pack-reinstall-job").arg("name", name.to_owned())
}
