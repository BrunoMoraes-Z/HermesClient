//! Installing platform content into an instance (Discover → "Install"): resolves the version that
//! matches the instance (game version + loader), walks the Modrinth `required` dependencies,
//! downloads every file hash-verified into `gameDir/<folder>/` and records it in `hermes.lock`.
//! Also the modpack import flow (`.mrpack` / CurseForge zip → [`PackPlan`] → new instance).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hermes_core::{LoaderKind, ProgressSink, Stage};
use hermes_instance::content::{ContentKind, ContentLock, ContentSource, LockEntry, hash_file};
use hermes_net::{DownloadSpec, Downloader, HttpClient};
use hermes_platforms::curseforge::CurseForgeClient;
use hermes_platforms::modrinth::ModrinthClient;
use hermes_platforms::{
    ManualDownload, Platform, PlatformError, ProjectType, ProjectVersion, ReleaseChannel, VersionFilter,
};
use tokio_util::sync::CancellationToken;

use crate::services::manual::PendingFile;

/// Hard cap on the dependency walk (a malicious or broken graph must not loop forever).
pub use hermes_core::deps::MAX_DEPENDENCIES;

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

/// What is already in the instance, for the dependency walk: platform project ids recorded in
/// `hermes.lock` and the SHA-1 of every content file (indexed or not, so files copied in by hand
/// also count).
#[derive(Debug, Clone, Default)]
pub struct InstalledContent {
    pub modrinth: HashSet<String>,
    /// CurseForge project ids (decimal strings, like [`ProjectVersion::project_id`]).
    pub curseforge: HashSet<String>,
    pub sha1: HashSet<String>,
}

impl InstalledContent {
    /// Reads `hermes.lock` and hashes the content files it does not index yet (blocking).
    pub fn scan(instance_dir: &Path, game_dir: &Path) -> Self {
        let lock = ContentLock::load(instance_dir).unwrap_or_default();
        let mut out = Self::default();
        for e in &lock.entries {
            out.sha1.insert(e.sha1.to_ascii_lowercase());
            match &e.source {
                ContentSource::Modrinth { project_id, .. } => {
                    out.modrinth.insert(project_id.clone());
                }
                ContentSource::Curseforge { project_id, .. } => {
                    out.curseforge.insert(project_id.to_string());
                }
                _ => {}
            }
        }
        for kind in ContentKind::ALL {
            let Ok(entries) = hermes_instance::content::list_content(game_dir, kind) else { continue };
            for e in entries.into_iter().filter(|e| !e.is_dir) {
                let rel = format!("{}/{}", kind.folder(), e.file_name);
                if lock.get(&rel).is_some_and(|l| l.size == e.size) {
                    continue;
                }
                if let Ok(h) = hash_file(&e.path) {
                    out.sha1.insert(h.sha1.to_ascii_lowercase());
                }
            }
        }
        out
    }

    fn projects(&self, platform: Platform) -> &HashSet<String> {
        if platform == Platform::CurseForge { &self.curseforge } else { &self.modrinth }
    }

    /// The version's project, or the exact file, is already in the instance.
    fn has(&self, v: &ProjectVersion) -> bool {
        self.projects(v.platform).contains(&v.project_id)
            || v.primary_file()
                .and_then(|f| f.hashes.sha1.as_deref())
                .is_some_and(|sha| self.sha1.contains(&sha.to_ascii_lowercase()))
    }
}

/// The versions to download (the picked project first, then its required dependencies) plus what
/// the dependency walk found, for the job detail and the end-of-install toast. The walk itself is
/// [`hermes_core::deps::resolve`], shared with local servers.
pub type InstallPlan = hermes_core::deps::DepPlan<ProjectVersion>;

/// A dependency to resolve: a project (newest compatible version) or a pinned version.
pub use hermes_core::deps::DepRef;

impl hermes_core::deps::InstalledSet<ProjectVersion> for InstalledContent {
    fn has_project(&self, project_id: &str) -> bool {
        self.modrinth.contains(project_id) || self.curseforge.contains(project_id)
    }

    fn has_version(&self, v: &ProjectVersion) -> bool {
        self.has(v)
    }

    fn conflicts(&self, v: &ProjectVersion, project_id: &str) -> bool {
        self.projects(v.platform).contains(project_id)
    }
}

/// Where the dependency walk gets versions and titles from (Modrinth or CurseForge).
pub trait DependencySource: Sync {
    /// Candidate versions for the reference, newest first: the pinned version alone, else the
    /// project's versions matching `filter`. Empty when nothing is compatible.
    fn fetch(
        &self,
        dep: &DepRef,
        filter: &VersionFilter,
    ) -> impl std::future::Future<Output = Result<Vec<ProjectVersion>, PlatformError>> + Send;

    /// Project titles by id (best effort).
    fn titles(
        &self,
        ids: &[String],
    ) -> impl std::future::Future<Output = Result<HashMap<String, String>, PlatformError>> + Send;
}

impl DependencySource for ModrinthClient {
    async fn fetch(&self, dep: &DepRef, filter: &VersionFilter) -> Result<Vec<ProjectVersion>, PlatformError> {
        match (&dep.version, &dep.project) {
            (Some(v), _) => self.version(v).await.map(|v| vec![v]),
            (None, Some(p)) => self.versions(p, filter).await,
            (None, None) => Ok(Vec::new()),
        }
    }

    async fn titles(&self, ids: &[String]) -> Result<HashMap<String, String>, PlatformError> {
        Ok(self.projects(ids).await?.into_iter().map(|p| (p.id, p.title)).collect())
    }
}

impl DependencySource for CurseForgeClient {
    async fn fetch(&self, dep: &DepRef, filter: &VersionFilter) -> Result<Vec<ProjectVersion>, PlatformError> {
        let Some(id) = dep.project.as_deref() else { return Ok(Vec::new()) };
        let id: u64 =
            id.parse().map_err(|_| PlatformError::InvalidInput(format!("CurseForge ids are numeric: {id:?}")))?;
        self.files(id, filter).await
    }

    async fn titles(&self, ids: &[String]) -> Result<HashMap<String, String>, PlatformError> {
        let numeric: Vec<u64> = ids.iter().filter_map(|i| i.parse().ok()).collect();
        Ok(self.projects(&numeric).await?.into_iter().map(|p| (p.details.id, p.details.title)).collect())
    }
}

/// What a dependency walk looks for.
#[derive(Debug, Clone)]
pub struct ResolveSpec {
    /// Game version (+ loader for mods) sent to the platform.
    pub filter: VersionFilter,
    /// Follow `required` dependencies.
    pub walk_dependencies: bool,
    /// Data packs: only Modrinth versions published for the `datapack` loader are usable (the
    /// same project can also ship mod jars).
    pub datapack: bool,
}

impl ResolveSpec {
    /// Instance content of `kind` (mods walk dependencies; resource packs and shaders do not:
    /// their folder cannot hold mod dependencies).
    pub fn content(kind: ContentKind, target: &InstallTarget) -> Self {
        Self { filter: filter_for(kind, target), walk_dependencies: kind == ContentKind::Mod, datapack: false }
    }

    /// World data packs for a game version (dependencies are data packs too).
    pub fn datapack(game_version: &str) -> Self {
        Self {
            filter: VersionFilter { game_version: Some(game_version.to_owned()), loader: None },
            walk_dependencies: true,
            datapack: true,
        }
    }

    fn accepts(&self, v: &ProjectVersion) -> bool {
        !self.datapack || v.platform != Platform::Modrinth || v.loaders.iter().any(|l| l == "datapack")
    }
}

/// [`DependencySource`] + [`ResolveSpec`] as a [`hermes_core::deps::DepSource`]: filters the
/// candidates and picks the best channel.
struct SpecSource<'a, S> {
    source: &'a S,
    spec: &'a ResolveSpec,
}

impl<S: DependencySource> hermes_core::deps::DepSource for SpecSource<'_, S> {
    type Version = ProjectVersion;
    type Error = PlatformError;

    async fn fetch(&self, dep: &DepRef) -> Result<Option<ProjectVersion>, PlatformError> {
        let candidates = self.source.fetch(dep, &self.spec.filter).await?;
        let usable: Vec<ProjectVersion> = candidates.into_iter().filter(|v| self.spec.accepts(v)).collect();
        Ok(pick_version(&usable).cloned())
    }

    fn is_not_found(e: &PlatformError) -> bool {
        e.is_not_found()
    }

    async fn titles(&self, ids: &[String]) -> HashMap<String, String> {
        match self.source.titles(ids).await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("could not look up project titles: {e}");
                HashMap::new()
            }
        }
    }
}

/// Resolves the picked project plus (when `spec` walks them) every transitive `required`
/// dependency (Modrinth `dependency_type: required`, CurseForge `relationType 3`) for the
/// instance's game version and loader, through the shared walk [`hermes_core::deps::resolve`]:
/// breadth-first with a visited set (cycles and diamonds resolve once); dependencies already
/// installed (same project id, or the same file by SHA-1) are skipped. A dependency with no
/// compatible version does not fail the install: it is reported in [`InstallPlan::unavailable`].
/// Optional dependencies are only listed; `embedded`/`include` ones are ignored; installed
/// projects declared `incompatible` are reported.
pub async fn resolve_plan<S: DependencySource>(
    source: &S,
    project_id: &str,
    spec: &ResolveSpec,
    installed: &InstalledContent,
) -> Result<InstallPlan, InstallError> {
    use hermes_core::deps::{ResolveError, WalkSpec};
    let adapter = SpecSource { source, spec };
    let walk = WalkSpec { walk_dependencies: spec.walk_dependencies, first_is_target: true };
    match hermes_core::deps::resolve(&adapter, &[DepRef::project(project_id)], walk, installed).await {
        Ok(plan) => {
            if plan.truncated {
                tracing::warn!(project = %project_id, "dependency walk stopped at {MAX_DEPENDENCIES} files");
            }
            for id in &plan.unavailable {
                tracing::warn!(project = %id, "required dependency has no compatible version; skipped");
            }
            Ok(plan)
        }
        Err(ResolveError::NoCompatibleVersion(_)) => Err(InstallError::NoCompatibleVersion(project_id.to_owned())),
        Err(ResolveError::Source(e)) => Err(e.into()),
    }
}

async fn scan_installed(target: &InstallTarget) -> InstalledContent {
    let (instance_dir, game_dir) = (target.instance_dir.clone(), target.game_dir.clone());
    tokio::task::spawn_blocking(move || InstalledContent::scan(&instance_dir, &game_dir)).await.unwrap_or_default()
}

/// Modrinth: [`resolve_plan`] against what the instance already has.
pub async fn resolve_with_dependencies(
    client: &ModrinthClient,
    project_id: &str,
    kind: ContentKind,
    target: &InstallTarget,
) -> Result<InstallPlan, InstallError> {
    let installed = scan_installed(target).await;
    resolve_plan(client, project_id, &ResolveSpec::content(kind, target), &installed).await
}

/// CurseForge: [`resolve_plan`] against what the instance already has (CurseForge dependencies
/// name projects, not files: the newest compatible file of each is picked).
pub async fn resolve_curseforge_with_dependencies(
    client: &CurseForgeClient,
    project_id: &str,
    kind: ContentKind,
    target: &InstallTarget,
) -> Result<InstallPlan, InstallError> {
    if project_id.parse::<u64>().is_err() {
        return Err(InstallError::Platform(PlatformError::InvalidInput(format!(
            "CurseForge ids are numeric: {project_id:?}"
        ))));
    }
    let installed = scan_installed(target).await;
    resolve_plan(client, project_id, &ResolveSpec::content(kind, target), &installed).await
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
    // Allowed while the game runs: new files only (mods load at the next start).
    let mut specs = Vec::new();
    let mut planned = Vec::new();
    // (is the root version, manual download, lock source)
    let mut blocked: Vec<(bool, ManualDownload, ContentSource)> = Vec::new();

    // Files another instance already has (same hash) are copied from there instead of being
    // downloaded again; this also covers CurseForge files that need a manual download.
    let mut wanted = Vec::new();
    for v in versions {
        let Some(file) = v.primary_file() else { continue };
        let Ok(name) = hermes_platforms::pack::sanitize_file_name(&file.filename) else { continue };
        wanted.push(LocalCopy {
            sha1: file.hashes.sha1.clone(),
            sha512: file.hashes.sha512.clone(),
            dest: target.game_dir.join(kind.folder()).join(&name),
        });
    }
    let instance_dir = target.instance_dir.clone();
    let reused = tokio::task::spawn_blocking(move || reuse_local_copies(&instance_dir, &wanted))
        .await
        .map_err(|_| InstallError::Unsupported)?;

    for (i, v) in versions.iter().enumerate() {
        let file = v.primary_file().ok_or_else(|| InstallError::NoHash(v.name.clone()))?;
        let name = hermes_platforms::pack::sanitize_file_name(&file.filename)
            .map_err(|_| InstallError::BadFileName(file.filename.clone()))?;
        let rel = format!("{}/{name}", kind.folder());
        let source = lock_source(v.platform, &v.project_id, &v.id);
        let dest = target.game_dir.join(kind.folder()).join(&name);
        if reused.contains(&dest) {
            planned.push((rel, dest, source));
            continue;
        }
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

/// A file [`install_versions`] would download, looked up in the other instances first.
#[derive(Debug, Clone)]
struct LocalCopy {
    sha1: Option<String>,
    sha512: Option<String>,
    dest: PathBuf,
}

/// Most sibling instances read while looking for a local copy.
const MAX_SIBLING_INSTANCES: usize = 512;

/// Copies into place every wanted file that a sibling instance (same parent folder) recorded in
/// its `hermes.lock` with the same hash, verifying the copy. Returns the destinations filled.
/// Best effort: anything that cannot be read or does not verify is simply downloaded.
fn reuse_local_copies(instance_dir: &Path, wanted: &[LocalCopy]) -> HashSet<PathBuf> {
    let mut done = HashSet::new();
    let usable: Vec<&LocalCopy> = wanted.iter().filter(|w| w.sha1.is_some() || w.sha512.is_some()).collect();
    if usable.is_empty() {
        return done;
    }
    let Some(root) = instance_dir.parent() else { return done };
    let Ok(dirs) = std::fs::read_dir(root) else { return done };
    let me = instance_dir.file_name();
    for dir in dirs.flatten().take(MAX_SIBLING_INSTANCES) {
        if done.len() == usable.len() {
            break;
        }
        if Some(dir.file_name().as_os_str()) == me || !dir.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let other = dir.path();
        let Ok(lock) = ContentLock::load(&other) else { continue };
        let game_dir = other.join(hermes_instance::repo::GAME_DIR);
        for w in &usable {
            if done.contains(&w.dest) {
                continue;
            }
            let Some(entry) = lock.entries.iter().find(|e| same_file(e, w)) else { continue };
            let Some(src) = safe_join(&game_dir, &entry.path) else { continue };
            let disabled = PathBuf::from(format!("{}.disabled", src.display()));
            let src = if src.is_file() { src } else { disabled };
            match copy_verified(&src, &w.dest, entry) {
                Ok(()) => {
                    done.insert(w.dest.clone());
                }
                Err(e) => tracing::debug!("could not reuse {}: {e}", src.display()),
            }
        }
    }
    done
}

fn same_file(e: &LockEntry, w: &LocalCopy) -> bool {
    match (&w.sha512, &w.sha1) {
        (Some(h), _) if !e.sha512.is_empty() => e.sha512.eq_ignore_ascii_case(h),
        (_, Some(h)) => !e.sha1.is_empty() && e.sha1.eq_ignore_ascii_case(h),
        _ => false,
    }
}

/// `base/rel` when `rel` is a plain relative path (no `..`, root or prefix): lock files are
/// untrusted input.
fn safe_join(base: &Path, rel: &str) -> Option<PathBuf> {
    use std::path::Component;
    let rel = Path::new(rel);
    if rel.as_os_str().is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(base.join(rel))
}

/// Copies `src` to `dest` through a temporary file and keeps it only when its hashes match the
/// lock entry it was found by.
fn copy_verified(src: &Path, dest: &Path, entry: &LockEntry) -> std::io::Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = PathBuf::from(format!("{}.hermes-copy", dest.display()));
    std::fs::copy(src, &tmp)?;
    let ok = hash_file(&tmp).is_ok_and(|h| {
        h.size == entry.size && h.sha1.eq_ignore_ascii_case(&entry.sha1) && h.sha512.eq_ignore_ascii_case(&entry.sha512)
    });
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        return Err(std::io::Error::other("hash mismatch"));
    }
    std::fs::rename(&tmp, dest).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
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

    /// Records `data` at `rel` in a sibling instance (`enabled: false` stores it as `.disabled`).
    fn sibling_with(instance_dir: &Path, rel: &str, data: &[u8], enabled: bool) {
        let game_dir = instance_dir.join(".minecraft");
        let on_disk = if enabled { rel.to_owned() } else { format!("{rel}.disabled") };
        let path = game_dir.join(&on_disk);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, data).unwrap();
        let h = hash_file(&path).unwrap();
        let mut lock = ContentLock::load(instance_dir).unwrap();
        lock.upsert(LockEntry {
            kind: ContentKind::Mod,
            path: rel.into(),
            sha1: h.sha1,
            sha512: h.sha512,
            size: h.size,
            source: ContentSource::Curseforge { project_id: 1, file_id: 1 },
            enabled,
            env: None,
        });
        lock.save(instance_dir).unwrap();
    }

    #[tokio::test]
    async fn files_already_in_another_instance_are_copied_not_downloaded() {
        let d = tempfile::tempdir().unwrap();
        // Another instance has both files (one disabled); one with a tampered copy is skipped.
        sibling_with(&d.path().join("a-tampered"), "mods/root-1.0.jar", b"root jar", true);
        std::fs::write(d.path().join("a-tampered/.minecraft/mods/root-1.0.jar"), b"evil").unwrap();
        sibling_with(&d.path().join("other"), "mods/root-1.0.jar", b"root jar", true);
        sibling_with(&d.path().join("other"), "mods/dep-2.0.jar", b"dependency jar", false);
        let target = InstallTarget {
            instance_dir: d.path().join("inst"),
            game_dir: d.path().join("inst").join(".minecraft"),
            game_version: "1.20.1".into(),
            loader: LoaderKind::Fabric,
        };
        std::fs::create_dir_all(&target.game_dir).unwrap();
        // Both are blocked downloads with no Downloads folder: only the local copies can work.
        let root = blocked_cf("10", "100", "root-1.0.jar", b"root jar");
        let dep = blocked_cf("20", "200", "dep-2.0.jar", b"dependency jar");
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        let progress: Arc<dyn ProgressSink> = Arc::new(hermes_core::NullProgress);
        let out = install_versions(
            http,
            2,
            &[root, dep],
            ContentKind::Mod,
            &target,
            Vec::new(),
            progress,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(out.installed, vec!["mods/root-1.0.jar".to_owned(), "mods/dep-2.0.jar".to_owned()]);
        assert!(out.manual.is_empty());
        assert_eq!(std::fs::read(target.game_dir.join("mods/root-1.0.jar")).unwrap(), b"root jar");
        assert_eq!(std::fs::read(target.game_dir.join("mods/dep-2.0.jar")).unwrap(), b"dependency jar");
        assert!(installed_curseforge_projects(&target.instance_dir).contains(&20));
    }

    #[test]
    fn lock_paths_outside_the_game_dir_are_rejected() {
        let base = Path::new("game");
        assert!(safe_join(base, "mods/a.jar").is_some());
        assert!(safe_join(base, "../a.jar").is_none());
        assert!(safe_join(base, "/etc/passwd").is_none());
        assert!(safe_join(base, "").is_none());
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

/// Dependency resolution against fake Modrinth / CurseForge servers (no internet).
#[cfg(test)]
mod dependency_tests {
    use super::*;
    use hermes_net::HttpClientConfig;
    use hermes_platforms::FileHashes;
    use hermes_platforms::curseforge::CurseForgeConfig;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn http() -> HttpClient {
        HttpClient::new(HttpClientConfig::default()).unwrap()
    }

    fn target(dir: &Path) -> InstallTarget {
        InstallTarget {
            instance_dir: dir.to_path_buf(),
            game_dir: dir.join(hermes_instance::repo::GAME_DIR),
            game_version: "1.21.1".into(),
            loader: LoaderKind::Fabric,
        }
    }

    fn jar(name: &str) -> Vec<u8> {
        format!("jar of {name}").into_bytes()
    }

    /// Modrinth version JSON with one primary file served by `base`.
    fn mr_version(base: &str, id: &str, project: &str, deps: Value) -> Value {
        let data = jar(project);
        let h = FileHashes::compute(&data);
        json!({
            "id": id,
            "project_id": project,
            "name": format!("{project} {id}"),
            "version_number": id,
            "version_type": "release",
            "loaders": ["fabric"],
            "game_versions": ["1.21.1"],
            "date_published": "2026-01-01T00:00:00Z",
            "dependencies": deps,
            "files": [{
                "url": format!("{base}/cdn/{project}.jar"),
                "filename": format!("{project}-{id}.jar"),
                "primary": true,
                "size": data.len(),
                "hashes": { "sha1": h.sha1, "sha512": h.sha512 },
            }],
        })
    }

    fn dep(project: Option<&str>, version: Option<&str>, kind: &str) -> Value {
        json!({ "project_id": project, "version_id": version, "dependency_type": kind })
    }

    /// `GET /v2/project/{p}/version` filtered by the instance's loader and game version.
    async fn mr_versions(server: &MockServer, project: &str, body: Value) {
        Mock::given(method("GET"))
            .and(path(format!("/v2/project/{project}/version")))
            .and(query_param("loaders", r#"["fabric"]"#))
            .and(query_param("game_versions", r#"["1.21.1"]"#))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    async fn mr_titles(server: &MockServer, titles: &[(&str, &str)]) {
        let body: Vec<Value> = titles.iter().map(|(id, t)| json!({ "id": id, "title": t })).collect();
        Mock::given(method("GET"))
            .and(path("/v2/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    fn modrinth(server: &MockServer) -> ModrinthClient {
        ModrinthClient::with_base_url(http(), format!("{}/v2", server.uri()))
    }

    fn lock_with(dir: &Path, entries: &[(&str, ContentSource, &str)]) {
        let mut lock = ContentLock::default();
        for (rel, source, sha1) in entries {
            lock.upsert(LockEntry {
                kind: ContentKind::Mod,
                path: (*rel).into(),
                sha1: (*sha1).into(),
                sha512: String::new(),
                size: 1,
                source: source.clone(),
                enabled: true,
                env: None,
            });
        }
        lock.save(dir).unwrap();
    }

    #[tokio::test]
    async fn modrinth_walks_required_dependencies_recursively() {
        let server = MockServer::start().await;
        let base = server.uri();
        // root → (required) libA → (pinned version) libB; libB → root (cycle) and → libA (diamond).
        // root also: optional "extra", embedded "inside" (ignored), incompatible "rival" (installed).
        mr_versions(
            &server,
            "root",
            json!([mr_version(
                &base,
                "r1",
                "root",
                json!([
                    dep(Some("libA"), None, "required"),
                    dep(Some("extra"), None, "optional"),
                    dep(Some("inside"), None, "embedded"),
                    dep(Some("rival"), None, "incompatible"),
                ])
            )]),
        )
        .await;
        mr_versions(
            &server,
            "libA",
            json!([
                // Newest first: a beta, then the release that must be picked.
                { "id": "a-beta", "project_id": "libA", "version_type": "beta", "files": [] },
                mr_version(&base, "a1", "libA", json!([dep(None, Some("b7"), "required")])),
            ]),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/v2/version/b7"))
            .respond_with(ResponseTemplate::new(200).set_body_json(mr_version(
                &base,
                "b7",
                "libB",
                json!([dep(Some("root"), None, "required"), dep(Some("libA"), None, "required")]),
            )))
            .expect(1)
            .mount(&server)
            .await;
        mr_titles(&server, &[("root", "Root Mod"), ("libA", "Library A"), ("libB", "Library B"), ("extra", "Extra")])
            .await;

        let d = tempfile::tempdir().unwrap();
        lock_with(
            d.path(),
            &[("mods/rival.jar", ContentSource::Modrinth { project_id: "rival".into(), version_id: "x".into() }, "00")],
        );
        let plan =
            resolve_with_dependencies(&modrinth(&server), "root", ContentKind::Mod, &target(d.path())).await.unwrap();
        let ids: Vec<&str> = plan.versions.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids, ["r1", "a1", "b7"], "root first, each dependency once");
        assert_eq!(plan.dependency_titles(), ["Library A", "Library B"]);
        assert_eq!(plan.optional, ["extra"]);
        assert_eq!(plan.incompatible, ["rival"]);
        assert!(plan.unavailable.is_empty() && plan.already_installed.is_empty() && !plan.truncated);
    }

    #[tokio::test]
    async fn modrinth_skips_installed_and_reports_unavailable() {
        let server = MockServer::start().await;
        let base = server.uri();
        mr_versions(
            &server,
            "root",
            json!([mr_version(
                &base,
                "r1",
                "root",
                json!([
                    dep(Some("byProject"), None, "required"),
                    dep(Some("byHash"), None, "required"),
                    dep(Some("noVersion"), None, "required"),
                    dep(Some("gone"), None, "required"),
                ])
            )]),
        )
        .await;
        // `byProject` is recorded in hermes.lock: never even fetched.
        Mock::given(method("GET"))
            .and(path("/v2/project/byProject/version"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;
        mr_versions(&server, "byHash", json!([mr_version(&base, "h1", "byHash", json!([]))])).await;
        mr_versions(&server, "noVersion", json!([])).await;
        Mock::given(method("GET"))
            .and(path("/v2/project/gone/version"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        mr_titles(&server, &[("root", "Root Mod"), ("noVersion", "No Version Lib")]).await;

        let d = tempfile::tempdir().unwrap();
        let t = target(d.path());
        lock_with(
            d.path(),
            &[("mods/p.jar", ContentSource::Modrinth { project_id: "byProject".into(), version_id: "v".into() }, "11")],
        );
        // `byHash` was copied in by hand: same bytes, not in the lock.
        let mods = t.game_dir.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("by-hash-copy.jar"), jar("byHash")).unwrap();

        let plan = resolve_with_dependencies(&modrinth(&server), "root", ContentKind::Mod, &t).await.unwrap();
        assert_eq!(plan.versions.len(), 1, "nothing to download besides the root");
        assert_eq!(plan.already_installed, ["byProject", "byHash"]);
        assert_eq!(plan.unavailable, ["noVersion", "gone"]);
        assert_eq!(plan.title("noVersion"), "No Version Lib");
        assert_eq!(plan.title("gone"), "gone", "ids stand in for unknown titles");
    }

    #[tokio::test]
    async fn modrinth_root_without_compatible_version_fails() {
        let server = MockServer::start().await;
        mr_versions(&server, "root", json!([])).await;
        let d = tempfile::tempdir().unwrap();
        let err = resolve_with_dependencies(&modrinth(&server), "root", ContentKind::Mod, &target(d.path()))
            .await
            .unwrap_err();
        assert!(matches!(err, InstallError::NoCompatibleVersion(ref p) if p == "root"), "{err:?}");
    }

    #[tokio::test]
    async fn resource_packs_install_alone() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v2/project/pack/version"))
            .and(query_param("game_versions", r#"["1.21.1"]"#))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([mr_version(
                &server.uri(),
                "p1",
                "pack",
                json!([dep(Some("someMod"), None, "required")])
            )])))
            .mount(&server)
            .await;
        mr_titles(&server, &[]).await;
        let d = tempfile::tempdir().unwrap();
        let plan = resolve_with_dependencies(&modrinth(&server), "pack", ContentKind::ResourcePack, &target(d.path()))
            .await
            .unwrap();
        assert_eq!(plan.versions.len(), 1);
    }

    /// CurseForge file JSON (`relationType` 2 = optional, 3 = required).
    fn cf_file(base: &str, file_id: u64, mod_id: u64, deps: &[(u64, u32)]) -> Value {
        let data = jar(&mod_id.to_string());
        let h = FileHashes::compute(&data);
        json!({
            "id": file_id,
            "modId": mod_id,
            "displayName": format!("mod {mod_id}"),
            "fileName": format!("mod-{mod_id}.jar"),
            "releaseType": 1,
            "hashes": [{ "value": h.sha1, "algo": 1 }],
            "fileDate": "2026-01-01T00:00:00Z",
            "fileLength": data.len(),
            "downloadUrl": format!("{base}/cdn/{mod_id}.jar"),
            "gameVersions": ["1.21.1", "Fabric"],
            "dependencies": deps.iter().map(|(m, r)| json!({ "modId": m, "relationType": r })).collect::<Vec<_>>(),
        })
    }

    async fn cf_files(server: &MockServer, mod_id: u64, files: Vec<Value>) {
        let n = files.len();
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{mod_id}/files")))
            .and(query_param("gameVersion", "1.21.1"))
            .and(query_param("modLoaderType", "4"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": files,
                "pagination": { "index": 0, "pageSize": 50, "totalCount": n },
            })))
            .mount(server)
            .await;
    }

    fn curseforge(server: &MockServer) -> CurseForgeClient {
        CurseForgeClient::new(
            http(),
            CurseForgeConfig { base_url: server.uri(), ..CurseForgeConfig::with_key("test-key") },
        )
    }

    #[tokio::test]
    async fn curseforge_walks_required_dependencies() {
        let server = MockServer::start().await;
        let base = server.uri();
        // 100 → 200 (required) → 300 (required) and → 100 (cycle); 100 → 400 optional, → 500
        // required but installed, → 600 required without a compatible file, → 700 incompatible
        // and installed.
        cf_files(&server, 100, vec![cf_file(&base, 1000, 100, &[(200, 3), (400, 2), (500, 3), (600, 3), (700, 5)])])
            .await;
        cf_files(&server, 200, vec![cf_file(&base, 2000, 200, &[(300, 3), (100, 3)])]).await;
        cf_files(&server, 300, vec![cf_file(&base, 3000, 300, &[(200, 3)])]).await;
        cf_files(&server, 600, vec![]).await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/500/files"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;
        let names = [(100, "Root"), (200, "Lib Two"), (300, "Lib Three"), (400, "Optional Four"), (600, "Six")];
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": names.iter().map(|(id, n)| json!({ "id": id, "name": n })).collect::<Vec<_>>(),
            })))
            .mount(&server)
            .await;

        let d = tempfile::tempdir().unwrap();
        lock_with(
            d.path(),
            &[
                ("mods/five.jar", ContentSource::Curseforge { project_id: 500, file_id: 5 }, "55"),
                ("mods/seven.jar", ContentSource::Curseforge { project_id: 700, file_id: 7 }, "77"),
            ],
        );
        let plan =
            resolve_curseforge_with_dependencies(&curseforge(&server), "100", ContentKind::Mod, &target(d.path()))
                .await
                .unwrap();
        let ids: Vec<&str> = plan.versions.iter().map(|v| v.project_id.as_str()).collect();
        assert_eq!(ids, ["100", "200", "300"]);
        assert_eq!(plan.dependency_titles(), ["Lib Two", "Lib Three"]);
        assert_eq!(plan.already_installed, ["500"]);
        assert_eq!(plan.unavailable, ["600"]);
        assert_eq!(plan.optional, ["400"]);
        assert_eq!(plan.incompatible, ["700"]);
        assert_eq!(plan.title("400"), "Optional Four");
    }

    #[tokio::test]
    async fn curseforge_rejects_non_numeric_ids() {
        let server = MockServer::start().await;
        let d = tempfile::tempdir().unwrap();
        let err =
            resolve_curseforge_with_dependencies(&curseforge(&server), "sodium", ContentKind::Mod, &target(d.path()))
                .await
                .unwrap_err();
        assert!(matches!(err, InstallError::Platform(PlatformError::InvalidInput(_))), "{err:?}");
    }

    /// The whole flow on a fake server: resolve, download (hash-verified), record in hermes.lock,
    /// and the Content tab's listing shows the mod and its dependency.
    #[tokio::test]
    async fn install_with_dependency_lands_in_the_content_list() {
        let server = MockServer::start().await;
        let base = server.uri();
        mr_versions(
            &server,
            "root",
            json!([mr_version(&base, "r1", "root", json!([dep(Some("api"), None, "required")]))]),
        )
        .await;
        mr_versions(&server, "api", json!([mr_version(&base, "f1", "api", json!([]))])).await;
        mr_titles(&server, &[("root", "Root Mod"), ("api", "Fabric API")]).await;
        for p in ["root", "api"] {
            Mock::given(method("GET"))
                .and(path(format!("/cdn/{p}.jar")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(jar(p)))
                .mount(&server)
                .await;
        }
        let d = tempfile::tempdir().unwrap();
        let t = target(d.path());
        std::fs::create_dir_all(&t.game_dir).unwrap();
        let before = crate::services::content_watch::folder_signature(&t.game_dir);
        let plan = resolve_with_dependencies(&modrinth(&server), "root", ContentKind::Mod, &t).await.unwrap();
        let progress: Arc<dyn ProgressSink> = Arc::new(hermes_core::NullProgress);
        let out = install_versions(
            http(),
            2,
            &plan.versions,
            ContentKind::Mod,
            &t,
            Vec::new(),
            progress,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(out.installed, ["mods/root-r1.jar", "mods/api-f1.jar"]);
        assert_ne!(before, crate::services::content_watch::folder_signature(&t.game_dir), "the watcher sees it");
        let listed = crate::services::content::load(d.path(), ContentKind::Mod).unwrap();
        let mut names: Vec<&str> = listed.iter().map(|m| m.file_name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["api-f1.jar", "root-r1.jar"]);
        assert!(listed.iter().all(|m| m.source == crate::model::ContentSource::Modrinth));
        // A second install of the same mod finds the dependency installed.
        let again = resolve_with_dependencies(&modrinth(&server), "root", ContentKind::Mod, &t).await.unwrap();
        assert_eq!(again.versions.len(), 1);
        assert_eq!(again.already_installed, ["api"]);
    }
}

/// Real check against modrinth.com (network): Mod Menu into a Fabric 1.21.1 game dir pulls in
/// Fabric API, and the Content tab's listing shows both. Gated: `#[ignore]` **and**
/// `HERMES_E2E=1`; works in `HERMES_E2E_ROOT` or `%TEMP%\hermes-e2e-content` (never the user's
/// data folder).
///
/// ```text
/// $env:HERMES_E2E="1"; cargo test -p hermes-app --lib content_install::live -- --ignored --nocapture
/// ```
#[cfg(test)]
mod live {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "network: modrinth.com"]
    async fn mod_with_fabric_api_dependency() {
        if std::env::var("HERMES_E2E").as_deref() != Ok("1") {
            return;
        }
        let root = std::env::var_os("HERMES_E2E_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("hermes-e2e-content"));
        let _ = std::fs::remove_dir_all(&root);
        let instance_dir = root.join("instances/fabric-1.21.1");
        let target = InstallTarget {
            game_dir: instance_dir.join(hermes_instance::repo::GAME_DIR),
            instance_dir: instance_dir.clone(),
            game_version: "1.21.1".into(),
            loader: LoaderKind::Fabric,
        };
        std::fs::create_dir_all(&target.game_dir).unwrap();
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        let client = ModrinthClient::new(http.clone());
        let before = crate::services::content_watch::folder_signature(&target.game_dir);
        let plan = resolve_with_dependencies(&client, "modmenu", ContentKind::Mod, &target).await.unwrap();
        println!("install: {:?}", plan.versions.iter().map(|v| (&v.project_id, &v.version_number)).collect::<Vec<_>>());
        println!("dependencies: {:?}; optional: {:?}", plan.dependency_titles(), plan.optional);
        assert!(plan.dependencies().iter().any(|v| v.project_id == "P7dR8mSH"), "Fabric API is pulled in");
        let progress: Arc<dyn ProgressSink> = Arc::new(hermes_core::NullProgress);
        let out = install_versions(
            http,
            4,
            &plan.versions,
            ContentKind::Mod,
            &target,
            Vec::new(),
            progress,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        println!("installed: {:?}", out.installed);
        assert_ne!(before, crate::services::content_watch::folder_signature(&target.game_dir));
        let listed = crate::services::content::load(&instance_dir, ContentKind::Mod).unwrap();
        println!("content list: {:?}", listed.iter().map(|m| (&m.name, &m.version)).collect::<Vec<_>>());
        assert_eq!(listed.len(), plan.versions.len());
    }
}
