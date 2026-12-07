//! Installing platform content into an instance (Discover → "Install"): resolves the version that
//! matches the instance (game version + loader), walks the Modrinth `required` dependencies,
//! downloads every file hash-verified into `gameDir/<folder>/` and records it in `hermes.lock`.
//! Also the modpack import flow (`.mrpack` / CurseForge zip → [`PackPlan`] → new instance).

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hermes_core::{LoaderKind, ProgressSink, Stage};
use hermes_instance::content::{ContentKind, ContentLock, ContentSource, LockEntry, hash_file};
use hermes_net::{DownloadSpec, Downloader, HttpClient};
use hermes_platforms::modrinth::ModrinthClient;
use hermes_platforms::{DependencyKind, PlatformError, ProjectType, ProjectVersion, ReleaseChannel, VersionFilter};
use tokio_util::sync::CancellationToken;

/// Hard cap on the dependency walk (a malicious or broken graph must not loop forever).
pub const MAX_DEPENDENCIES: usize = 64;

/// What the content is installed into.
#[derive(Debug, Clone)]
pub struct InstallTarget {
    pub instance_dir: PathBuf,
    pub game_dir: PathBuf,
    pub game_version: String,
    pub loader: LoaderKind,
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error(transparent)]
    Net(#[from] hermes_net::NetError),
    #[error(transparent)]
    Instance(#[from] hermes_instance::InstanceError),
    #[error("no version of {0} is compatible with this instance")]
    NoCompatibleVersion(String),
    #[error("{0} has no file with a published hash")]
    NoHash(String),
    #[error("unsupported content type")]
    Unsupported,
    #[error("invalid file name: {0}")]
    BadFileName(String),
}

impl hermes_core::Localize for InstallError {
    /// Fluent id + args shown to the user (`screens.ftl`).
    fn message(&self) -> hermes_core::Message {
        use hermes_core::Message;
        match self {
            Self::Platform(e) => e.message(),
            Self::Net(e) => e.message(),
            Self::Instance(e) => e.message(),
            Self::NoCompatibleVersion(p) => Message::new("discover-error-no-compatible").arg("project", p.as_str()),
            Self::NoHash(p) => Message::new("discover-error-no-hash").arg("project", p.as_str()),
            Self::Unsupported => Message::new("discover-error-unsupported"),
            Self::BadFileName(f) => Message::new("discover-error-bad-file").arg("file", f.as_str()),
        }
    }
}

pub fn content_kind(t: ProjectType) -> Option<ContentKind> {
    match t {
        ProjectType::Mod => Some(ContentKind::Mod),
        ProjectType::ResourcePack => Some(ContentKind::ResourcePack),
        ProjectType::Shader => Some(ContentKind::ShaderPack),
        ProjectType::DataPack | ProjectType::Modpack => None,
    }
}

/// Picks the best version: newest release, else newest beta, else newest alpha (input is newest first).
pub fn pick_version(versions: &[ProjectVersion]) -> Option<&ProjectVersion> {
    [ReleaseChannel::Release, ReleaseChannel::Beta, ReleaseChannel::Alpha]
        .into_iter()
        .find_map(|ch| versions.iter().find(|v| v.channel == ch))
}

fn filter_for(kind: ContentKind, target: &InstallTarget) -> VersionFilter {
    VersionFilter {
        game_version: Some(target.game_version.clone()),
        // Only mods are loader specific; resource packs and shaders use their own "loaders".
        loader: (kind == ContentKind::Mod && target.loader != LoaderKind::Vanilla).then_some(target.loader),
    }
}

/// Modrinth project ids already recorded in the instance's `hermes.lock`.
pub fn installed_modrinth_projects(instance_dir: &Path) -> HashSet<String> {
    ContentLock::load(instance_dir)
        .map(|l| {
            l.entries
                .into_iter()
                .filter_map(|e| match e.source {
                    ContentSource::Modrinth { project_id, .. } => Some(project_id),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Resolves the project's version plus every transitive `required` dependency not yet installed.
/// The root comes first.
pub async fn resolve_with_dependencies(
    client: &ModrinthClient,
    project_id: &str,
    kind: ContentKind,
    target: &InstallTarget,
) -> Result<Vec<ProjectVersion>, InstallError> {
    let installed = installed_modrinth_projects(&target.instance_dir);
    let filter = filter_for(kind, target);
    let mut out: Vec<ProjectVersion> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(Option<String>, Option<String>)> = VecDeque::new();
    queue.push_back((Some(project_id.to_owned()), None));
    let mut root = true;
    while let Some((pid, vid)) = queue.pop_front() {
        if out.len() >= MAX_DEPENDENCIES {
            break;
        }
        let version = match (&vid, &pid) {
            (Some(v), _) => client.version(v).await?,
            (None, Some(p)) => {
                let versions = client.versions(p, &filter).await?;
                match pick_version(&versions) {
                    Some(v) => v.clone(),
                    None if root => return Err(InstallError::NoCompatibleVersion(p.clone())),
                    None => {
                        tracing::warn!(project = %p, "required dependency has no compatible version; skipped");
                        continue;
                    }
                }
            }
            (None, None) => continue,
        };
        root = false;
        if !seen.insert(version.project_id.clone()) || installed.contains(&version.project_id) && !out.is_empty() {
            continue;
        }
        for dep in version.dependencies.iter().filter(|d| d.kind == DependencyKind::Required) {
            let known = dep.project_id.as_ref().is_some_and(|p| seen.contains(p) || installed.contains(p));
            if !known && (dep.project_id.is_some() || dep.version_id.is_some()) {
                queue.push_back((dep.project_id.clone(), dep.version_id.clone()));
            }
        }
        out.push(version);
    }
    Ok(out)
}

/// Downloads every spec (hash verified, bounded parallelism) reporting bytes/items to `progress`.
///
/// Same contract as `Downloader::download_all`, built on `download_one` with owned specs: the
/// future of `download_all` cannot be proven `Send` inside a job future (a higher-ranked closure
/// lifetime in `hermes-net` trips rustc's inference), this one can.
pub async fn download_all(
    http: HttpClient,
    max_parallel: usize,
    specs: Vec<DownloadSpec>,
    progress: Arc<dyn ProgressSink>,
    cancel: CancellationToken,
) -> Result<(), hermes_net::NetError> {
    use futures::StreamExt as _;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    let downloader = Downloader::new(http, max_parallel.max(1));
    let total_items = u32::try_from(specs.len()).unwrap_or(u32::MAX);
    let total_bytes: Option<u64> = specs.iter().map(|s| s.size).sum();
    progress.items(0, total_items);
    progress.bytes(0, total_bytes);
    let done_bytes = Arc::new(AtomicU64::new(0));
    let done_items = Arc::new(AtomicU32::new(0));
    let child = cancel.child_token();
    let mut stream = futures::stream::iter(specs.into_iter().map(|spec| {
        let (downloader, child, progress, done_bytes, done_items) =
            (downloader.clone(), child.clone(), progress.clone(), done_bytes.clone(), done_items.clone());
        async move {
            let mut last = 0u64;
            let p2 = progress.clone();
            let db = done_bytes.clone();
            let mut on_bytes = move |n: u64| {
                let delta = n as i64 - last as i64;
                last = n;
                let now = if delta >= 0 {
                    db.fetch_add(delta as u64, Ordering::Relaxed) + delta as u64
                } else {
                    db.fetch_sub((-delta) as u64, Ordering::Relaxed) - (-delta) as u64
                };
                p2.bytes(now, total_bytes);
            };
            downloader.download_one(&spec, &child, &mut on_bytes).await?;
            let items = done_items.fetch_add(1, Ordering::Relaxed) + 1;
            progress.items(items, total_items);
            Ok::<(), hermes_net::NetError>(())
        }
    }))
    .buffer_unordered(max_parallel.max(1) * 2);
    while let Some(r) = stream.next().await {
        if let Err(e) = r {
            child.cancel();
            return Err(e);
        }
    }
    Ok(())
}

/// Downloads the versions (hash verified) into the instance and updates `hermes.lock`.
/// Returns the installed relative paths.
pub async fn install_versions(
    http: HttpClient,
    max_parallel: usize,
    versions: &[ProjectVersion],
    kind: ContentKind,
    target: &InstallTarget,
    progress: Arc<dyn ProgressSink>,
    cancel: &CancellationToken,
) -> Result<Vec<String>, InstallError> {
    hermes_instance::lock::ensure_not_running(&target.instance_dir)?;
    let mut specs = Vec::new();
    let mut planned = Vec::new();
    for v in versions {
        let file = v.primary_file().ok_or_else(|| InstallError::NoHash(v.name.clone()))?;
        let url = file.download_url()?.to_owned();
        let hash = file.hashes.best_download_hash().ok_or_else(|| InstallError::NoHash(v.name.clone()))?;
        let name = hermes_platforms::pack::sanitize_file_name(&file.filename)
            .map_err(|_| InstallError::BadFileName(file.filename.clone()))?;
        let rel = format!("{}/{name}", kind.folder());
        let dest = target.game_dir.join(kind.folder()).join(&name);
        specs.push(DownloadSpec { url, dest: dest.clone(), hash: Some(hash), size: file.size });
        planned.push((rel, dest, v.project_id.clone(), v.id.clone()));
    }
    progress.stage(Stage::DownloadingContent);
    download_all(http, max_parallel, specs, progress.clone(), cancel.clone()).await?;

    progress.stage(Stage::VerifyingFiles);
    let instance_dir = target.instance_dir.clone();
    let rels = tokio::task::spawn_blocking(move || -> Result<Vec<String>, InstallError> {
        let mut lock = ContentLock::load(&instance_dir)?;
        let mut rels = Vec::new();
        for (rel, dest, project_id, version_id) in planned {
            let h = hash_file(&dest)?;
            lock.upsert(LockEntry {
                kind,
                path: rel.clone(),
                sha1: h.sha1,
                sha512: h.sha512,
                size: h.size,
                source: ContentSource::Modrinth { project_id, version_id },
                enabled: true,
                env: None,
            });
            rels.push(rel);
        }
        lock.save(&instance_dir)?;
        Ok(rels)
    })
    .await
    .map_err(|_| InstallError::Unsupported)??;
    Ok(rels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(id: &str, ch: ReleaseChannel) -> ProjectVersion {
        ProjectVersion {
            platform: hermes_platforms::Platform::Modrinth,
            id: id.into(),
            project_id: "p".into(),
            name: id.into(),
            version_number: id.into(),
            channel: ch,
            game_versions: vec![],
            loaders: vec![],
            date: String::new(),
            files: vec![],
            dependencies: vec![],
            changelog: None,
        }
    }

    #[test]
    fn picks_newest_release_then_beta() {
        let vs = vec![v("a3", ReleaseChannel::Alpha), v("b2", ReleaseChannel::Beta), v("r1", ReleaseChannel::Release)];
        assert_eq!(pick_version(&vs).unwrap().id, "r1");
        let vs = vec![v("a3", ReleaseChannel::Alpha), v("b2", ReleaseChannel::Beta)];
        assert_eq!(pick_version(&vs).unwrap().id, "b2");
        assert!(pick_version(&[]).is_none());
    }

    #[test]
    fn only_mods_filter_by_loader() {
        let t = InstallTarget {
            instance_dir: PathBuf::new(),
            game_dir: PathBuf::new(),
            game_version: "1.21.1".into(),
            loader: LoaderKind::Fabric,
        };
        assert_eq!(filter_for(ContentKind::Mod, &t).loader, Some(LoaderKind::Fabric));
        assert_eq!(filter_for(ContentKind::ResourcePack, &t).loader, None);
        assert_eq!(content_kind(ProjectType::Modpack), None);
    }

    #[test]
    fn lock_records_modrinth_projects() {
        let dir = tempfile::tempdir().unwrap();
        let mut lock = ContentLock::default();
        lock.upsert(LockEntry {
            kind: ContentKind::Mod,
            path: "mods/a.jar".into(),
            sha1: "x".into(),
            sha512: "y".into(),
            size: 1,
            source: ContentSource::Modrinth { project_id: "AANobbMI".into(), version_id: "v".into() },
            enabled: true,
            env: None,
        });
        lock.save(dir.path()).unwrap();
        assert!(installed_modrinth_projects(dir.path()).contains("AANobbMI"));
    }
}
