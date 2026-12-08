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
use hermes_platforms::curseforge::CurseForgeClient;
use hermes_platforms::modrinth::ModrinthClient;
use hermes_platforms::{
    DependencyKind, ManualDownload, Platform, PlatformError, ProjectType, ProjectVersion, ReleaseChannel, VersionFilter,
};
use tokio_util::sync::CancellationToken;

use crate::services::manual::PendingFile;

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

/// Project ids of every platform recorded in the instance's `hermes.lock` (Modrinth ids and
/// numeric CurseForge ids), for the "Installed" badge in Discover.
pub fn installed_projects(instance_dir: &Path) -> HashSet<String> {
    ContentLock::load(instance_dir)
        .map(|l| {
            l.entries
                .into_iter()
                .filter_map(|e| match e.source {
                    ContentSource::Modrinth { project_id, .. } => Some(project_id),
                    ContentSource::Curseforge { project_id, .. } => Some(project_id.to_string()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// CurseForge project ids already recorded in the instance's `hermes.lock`.
pub fn installed_curseforge_projects(instance_dir: &Path) -> HashSet<u64> {
    ContentLock::load(instance_dir)
        .map(|l| {
            l.entries
                .into_iter()
                .filter_map(|e| match e.source {
                    ContentSource::Curseforge { project_id, .. } => Some(project_id),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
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

/// CurseForge counterpart of [`resolve_with_dependencies`]: the newest compatible file of the
/// project plus every transitive required dependency (CurseForge dependencies name projects, not
/// files) that is not installed yet. The root comes first.
pub async fn resolve_curseforge_with_dependencies(
    client: &CurseForgeClient,
    project_id: &str,
    kind: ContentKind,
    target: &InstallTarget,
) -> Result<Vec<ProjectVersion>, InstallError> {
    let root_id: u64 = project_id.parse().map_err(|_| {
        InstallError::Platform(PlatformError::InvalidInput(format!("CurseForge ids are numeric: {project_id:?}")))
    })?;
    let installed = installed_curseforge_projects(&target.instance_dir);
    let filter = filter_for(kind, target);
    let mut out: Vec<ProjectVersion> = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let mut queue: VecDeque<u64> = VecDeque::from([root_id]);
    while let Some(pid) = queue.pop_front() {
        if out.len() >= MAX_DEPENDENCIES {
            break;
        }
        if !seen.insert(pid) {
            continue;
        }
        let root = pid == root_id;
        if !root && installed.contains(&pid) {
            continue;
        }
        let versions = client.files(pid, &filter).await?;
        let Some(version) = pick_version(&versions).cloned() else {
            if root {
                return Err(InstallError::NoCompatibleVersion(project_id.to_owned()));
            }
            tracing::warn!(project = pid, "required CurseForge dependency has no compatible file; skipped");
            continue;
        };
        for dep in version.dependencies.iter().filter(|d| d.kind == DependencyKind::Required) {
            if let Some(id) = dep.project_id.as_deref().and_then(|p| p.parse::<u64>().ok())
                && !seen.contains(&id)
                && !installed.contains(&id)
            {
                queue.push_back(id);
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

/// What [`install_versions`] did.
#[derive(Debug, Clone, Default)]
pub struct InstallOutcome {
    /// Installed paths relative to the game dir.
    pub installed: Vec<String>,
    /// Dependencies whose author disabled third-party downloads (CurseForge): the user has to
    /// download them from the file page ("Blocked mods" flow).
    pub manual: Vec<ManualDownload>,
}

/// Lock source of a downloaded platform file.
fn lock_source(platform: Platform, project_id: &str, version_id: &str) -> ContentSource {
    match (platform, project_id.parse::<u64>(), version_id.parse::<u64>()) {
        (Platform::CurseForge, Ok(project_id), Ok(file_id)) => ContentSource::Curseforge { project_id, file_id },
        _ => ContentSource::Modrinth { project_id: project_id.to_owned(), version_id: version_id.to_owned() },
    }
}

/// Folders searched for files the user downloaded by hand ("Blocked mods" flow): the user's
/// Downloads folder (OS known folder, else `~/Downloads`).
pub fn manual_search_dirs() -> Vec<PathBuf> {
    crate::services::manual::downloads_dirs()
}

/// Downloads the versions (hash verified) into the instance and updates `hermes.lock`.
///
/// Files whose author blocked third-party downloads (CurseForge) are taken from `manual_dirs`
/// when the user already downloaded them there (matched by hash). Otherwise a blocked first
/// version (the project the user picked) fails the install with the file page, and blocked
/// dependencies are skipped and returned in [`InstallOutcome::manual`].
#[allow(clippy::too_many_arguments)]
pub async fn install_versions(
    http: HttpClient,
    max_parallel: usize,
    versions: &[ProjectVersion],
    kind: ContentKind,
    target: &InstallTarget,
    manual_dirs: Vec<PathBuf>,
    progress: Arc<dyn ProgressSink>,
    cancel: &CancellationToken,
) -> Result<InstallOutcome, InstallError> {
    hermes_instance::lock::ensure_not_running(&target.instance_dir)?;
    let mut specs = Vec::new();
    let mut planned = Vec::new();
    // (is the root version, manual download, lock source)
    let mut blocked: Vec<(bool, ManualDownload, ContentSource)> = Vec::new();
    for (i, v) in versions.iter().enumerate() {
        let file = v.primary_file().ok_or_else(|| InstallError::NoHash(v.name.clone()))?;
        let name = hermes_platforms::pack::sanitize_file_name(&file.filename)
            .map_err(|_| InstallError::BadFileName(file.filename.clone()))?;
        let rel = format!("{}/{name}", kind.folder());
        let source = lock_source(v.platform, &v.project_id, &v.id);
        let url = match file.download_url() {
            Ok(u) => u.to_owned(),
            Err(PlatformError::ManualDownload(m)) => {
                let mut m = *m;
                m.dest_rel = Some(rel);
                blocked.push((i == 0, m, source));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let hash = file.hashes.best_download_hash().ok_or_else(|| InstallError::NoHash(v.name.clone()))?;
        let dest = target.game_dir.join(kind.folder()).join(&name);
        specs.push(DownloadSpec { url, dest: dest.clone(), hash: Some(hash), size: file.size });
        planned.push((rel, dest, source));
    }

    // Blocked files the user already downloaded by hand.
    let mut manual = Vec::new();
    if !blocked.is_empty() {
        let game_dir = target.game_dir.clone();
        let pending: Vec<ManualDownload> = blocked.iter().map(|(_, m, _)| m.clone()).collect();
        let placed = tokio::task::spawn_blocking(move || {
            hermes_platforms::pack::find_manual_downloads(&manual_dirs, &pending)
                .into_iter()
                .filter_map(|f| {
                    match hermes_platforms::pack::place_manual_download(&game_dir, &pending[f.index], &f.path) {
                        Ok(dest) => Some((f.index, dest)),
                        Err(e) => {
                            tracing::warn!("could not copy a manually downloaded file: {e}");
                            None
                        }
                    }
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|_| InstallError::Unsupported)?;
        let mut root_missing = None;
        for (i, (root, m, source)) in blocked.into_iter().enumerate() {
            match placed.iter().find(|(idx, _)| *idx == i) {
                Some((_, dest)) => planned.push((m.dest_rel.clone().unwrap_or_default(), dest.clone(), source)),
                None if root => root_missing = Some(m),
                None => manual.push(m),
            }
        }
        // Remember what is still missing: the Content tab lists it and the Downloads watcher
        // picks it up once the user downloads it.
        let record: Vec<PendingFile> =
            root_missing.iter().chain(manual.iter()).map(|m| PendingFile::new(m.clone(), None, true)).collect();
        if !record.is_empty() {
            let instance_dir = target.instance_dir.clone();
            let saved =
                tokio::task::spawn_blocking(move || crate::services::manual::add_pending(&instance_dir, record)).await;
            if let Ok(Err(e)) = saved {
                tracing::warn!("could not record the pending manual downloads: {e}");
            }
        }
        if let Some(m) = root_missing {
            return Err(PlatformError::ManualDownload(Box::new(m)).into());
        }
    }
    progress.stage(Stage::DownloadingContent);
    download_all(http, max_parallel, specs, progress.clone(), cancel.clone()).await?;

    progress.stage(Stage::VerifyingFiles);
    let instance_dir = target.instance_dir.clone();
    let rels = tokio::task::spawn_blocking(move || -> Result<Vec<String>, InstallError> {
        let mut lock = ContentLock::load(&instance_dir)?;
        let mut rels = Vec::new();
        for (rel, dest, source) in planned {
            let h = hash_file(&dest)?;
            lock.upsert(LockEntry {
                kind,
                path: rel.clone(),
                sha1: h.sha1,
                sha512: h.sha512,
                size: h.size,
                source,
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
    Ok(InstallOutcome { installed: rels, manual })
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

    fn blocked_cf(project: &str, file: &str, name: &str, data: &[u8]) -> ProjectVersion {
        let h = hermes_platforms::FileHashes::compute(data);
        let hashes = hermes_platforms::FileHashes { sha1: h.sha1, murmur2: h.murmur2, ..Default::default() };
        let manual = ManualDownload {
            platform: Platform::CurseForge,
            page_url: format!("https://www.curseforge.com/minecraft/mc-mods/x/download/{file}"),
            file_name: name.into(),
            project_id: project.into(),
            file_id: file.into(),
            size: Some(data.len() as u64),
            hashes: hashes.clone(),
            dest_rel: None,
        };
        ProjectVersion {
            platform: Platform::CurseForge,
            id: file.into(),
            project_id: project.into(),
            files: vec![hermes_platforms::VersionFile {
                url: None,
                filename: name.into(),
                size: Some(data.len() as u64),
                hashes,
                primary: true,
                manual: Some(manual),
            }],
            ..v(file, ReleaseChannel::Release)
        }
    }

    #[tokio::test]
    async fn blocked_files_are_picked_up_from_downloads() {
        let d = tempfile::tempdir().unwrap();
        let downloads = d.path().join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(downloads.join("root-1.0.jar"), b"root jar").unwrap();
        let target = InstallTarget {
            instance_dir: d.path().join("inst"),
            game_dir: d.path().join("inst").join(".minecraft"),
            game_version: "1.20.1".into(),
            loader: LoaderKind::Fabric,
        };
        std::fs::create_dir_all(&target.game_dir).unwrap();
        let root = blocked_cf("10", "100", "root-1.0.jar", b"root jar");
        let dep = blocked_cf("20", "200", "dep-2.0.jar", b"dependency jar");
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        let progress: Arc<dyn ProgressSink> = Arc::new(hermes_core::NullProgress);
        let out = install_versions(
            http.clone(),
            2,
            &[root.clone(), dep],
            ContentKind::Mod,
            &target,
            vec![downloads.clone()],
            progress.clone(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(out.installed, vec!["mods/root-1.0.jar".to_owned()]);
        assert_eq!(out.manual.len(), 1);
        assert_eq!(out.manual[0].dest_rel.as_deref(), Some("mods/dep-2.0.jar"));
        assert!(target.game_dir.join("mods/root-1.0.jar").is_file());
        assert!(installed_curseforge_projects(&target.instance_dir).contains(&10));
        // The missing dependency is remembered for the Content tab and the Downloads watcher.
        let pending = crate::services::manual::load_pending(&target.instance_dir);
        assert_eq!(pending.iter().map(|p| p.dest_rel()).collect::<Vec<_>>(), vec!["mods/dep-2.0.jar"]);

        // The picked project itself not downloaded yet: the error carries the file page.
        std::fs::remove_file(downloads.join("root-1.0.jar")).unwrap();
        let err = install_versions(
            http,
            2,
            &[root],
            ContentKind::Mod,
            &target,
            vec![downloads],
            progress,
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, InstallError::Platform(PlatformError::ManualDownload(_))), "{err:?}");
        let pending = crate::services::manual::load_pending(&target.instance_dir);
        assert_eq!(pending.len(), 2, "the blocked root is remembered too");
    }

    #[test]
    fn lock_source_follows_the_platform() {
        assert_eq!(
            lock_source(Platform::CurseForge, "238222", "9205046"),
            ContentSource::Curseforge { project_id: 238_222, file_id: 9_205_046 }
        );
        assert_eq!(
            lock_source(Platform::Modrinth, "AANobbMI", "abc"),
            ContentSource::Modrinth { project_id: "AANobbMI".into(), version_id: "abc".into() }
        );
    }

    #[test]
    fn installed_projects_include_curseforge() {
        let dir = tempfile::tempdir().unwrap();
        let mut lock = ContentLock::default();
        lock.upsert(LockEntry {
            kind: ContentKind::Mod,
            path: "mods/jei.jar".into(),
            sha1: "x".into(),
            sha512: "y".into(),
            size: 1,
            source: ContentSource::Curseforge { project_id: 238_222, file_id: 1 },
            enabled: true,
            env: None,
        });
        lock.save(dir.path()).unwrap();
        assert!(installed_projects(dir.path()).contains("238222"));
        assert!(installed_curseforge_projects(dir.path()).contains(&238_222));
        assert!(installed_modrinth_projects(dir.path()).is_empty());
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
