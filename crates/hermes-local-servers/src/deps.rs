//! Dependencies of server plugins and mods: the shared walk ([`hermes_core::deps::resolve`]) over
//! Modrinth, Hangar and CurseForge versions filtered for the server (loaders + Minecraft
//! version), what is already installed in `plugins/`/`mods/`, the search of installed jars'
//! missing dependencies on the platforms, and the hash-verified download of a plan.
//!
//! - Modrinth: version `dependencies` (`required`/`optional`/`incompatible`/`embedded`, by project
//!   or pinned version), versions filtered by the server's loaders (`paper`/`purpur`/`folia`/
//!   `spigot`/`bukkit` or `fabric`/`forge`/`neoforge`/`quilt`) and game version.
//! - CurseForge: file `dependencies` (`relationType` 3 required, 2 optional, 5 incompatible; 1, 4
//!   and 6 need no download) for Bukkit plugins (class 5) and mods (class 6), files filtered by
//!   game version (+ mod loader).
//! - Hangar: version `pluginDependencies` of the server's platform (`required` or optional); a
//!   dependency is a Hangar project (`projectId`, else its name) or an external page
//!   (`externalUrl`), which cannot be installed automatically and is reported with its link.
//!
//! Nothing is downloaded while resolving; a dependency that is already installed (same platform
//! project recorded for the server, same file hash, or a jar answering to the same plugin/mod
//! name) is skipped.

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use hermes_core::deps::{
    DepKind, DepPlan, DepRef, DepSource, DepVersion, ExternalDep, InstalledSet, ResolveError, WalkSpec,
};
use hermes_net::Downloader;
use sha1::Digest as _;
use tokio_util::sync::CancellationToken;

use crate::content::{self, ContentFolder, ContentJar, normalize_name};
use crate::error::{LocalServerError, Result};
use crate::kind::ServerKind;
use crate::sources::{ContentSources, ContentType, ContentVersion, DependencyType, Source};

/// The plan of a server install: versions to download (target first), what was skipped and why.
pub type ServerPlan = DepPlan<ContentVersion>;

impl DepVersion for ContentVersion {
    fn project_id(&self) -> &str {
        &self.project_id
    }

    fn dependency_refs(&self) -> Vec<(DepKind, DepRef)> {
        self.dependencies
            .iter()
            .filter(|d| d.project_id.is_some() || d.version_id.is_some())
            .map(|d| {
                let kind = match d.kind {
                    DependencyType::Required => DepKind::Required,
                    DependencyType::Optional => DepKind::Optional,
                    DependencyType::Incompatible => DepKind::Incompatible,
                    DependencyType::Embedded => DepKind::Embedded,
                };
                (kind, DepRef { project: d.project_id.clone(), version: d.version_id.clone() })
            })
            .collect()
    }

    fn external_dependencies(&self) -> Vec<ExternalDep> {
        self.dependencies
            .iter()
            .filter(|d| d.project_id.is_none() && d.version_id.is_none())
            .filter(|d| matches!(d.kind, DependencyType::Required | DependencyType::Optional))
            .filter_map(|d| {
                Some(ExternalDep {
                    name: d.name.clone()?,
                    url: d.external_url.clone().unwrap_or_default(),
                    required: d.kind == DependencyType::Required,
                })
            })
            .collect()
    }
}

// --------------------------------------------------------------------------- installed

/// What `plugins/` or `mods/` already holds.
#[derive(Debug, Clone, Default)]
pub struct InstalledServerContent {
    /// Platform projects recorded for the server (`<server>/.hermes/content-sources.json`).
    pub projects: HashSet<(Source, String)>,
    /// Lowercase hex SHA-1, SHA-256 and SHA-512 of every jar.
    pub hashes: HashSet<String>,
    /// Normalized names the jars answer to ([`content::provided_names`]).
    pub names: HashSet<String>,
}

const MAX_HASH_BYTES: u64 = 512 * 1024 * 1024;

fn hash_jar(path: &Path) -> Option<[String; 3]> {
    if std::fs::metadata(path).ok()?.len() > MAX_HASH_BYTES {
        return None;
    }
    let mut f = std::fs::File::open(path).ok()?;
    let (mut a, mut b, mut c) = (sha1::Sha1::new(), sha2::Sha256::new(), sha2::Sha512::new());
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        a.update(&buf[..n]);
        b.update(&buf[..n]);
        c.update(&buf[..n]);
    }
    Some([hex::encode(a.finalize()), hex::encode(b.finalize()), hex::encode(c.finalize())])
}

impl InstalledServerContent {
    /// From already listed jars (hashes read from disk, blocking) and the recorded projects.
    pub fn from_jars(jars: &[ContentJar], recorded: impl IntoIterator<Item = (Source, String)>) -> Self {
        let mut out = Self { projects: recorded.into_iter().collect(), ..Self::default() };
        out.names = content::provided_names(jars);
        for j in jars {
            if let Some(h) = hash_jar(&j.path) {
                out.hashes.extend(h);
            }
        }
        out
    }

    /// Lists `folder` of the server and hashes it (blocking).
    pub fn scan(
        server_dir: &Path,
        folder: ContentFolder,
        recorded: impl IntoIterator<Item = (Source, String)>,
    ) -> Result<Self> {
        let jars = content::list(server_dir, folder)?;
        Ok(Self::from_jars(&jars, recorded))
    }

    /// Adds the projects of a plan (a second walk must not plan them again).
    pub fn with_planned(mut self, versions: &[ContentVersion]) -> Self {
        self.projects.extend(versions.iter().map(|v| (v.source, v.project_id.clone())));
        self
    }

    fn view(&self, source: Source) -> InstalledView<'_> {
        InstalledView { inner: self, source }
    }
}

/// [`InstalledServerContent`] seen from one platform.
struct InstalledView<'a> {
    inner: &'a InstalledServerContent,
    source: Source,
}

impl InstalledSet<ContentVersion> for InstalledView<'_> {
    fn has_project(&self, project_id: &str) -> bool {
        self.inner.projects.contains(&(self.source, project_id.to_owned()))
            || (self.source == Source::Hangar
                && !project_id.bytes().all(|b| b.is_ascii_digit())
                && self.inner.names.contains(&normalize_name(project_id)))
    }

    fn has_version(&self, v: &ContentVersion) -> bool {
        let i = self.inner;
        i.projects.contains(&(v.source, v.project_id.clone()))
            || [&v.sha1, &v.sha256, &v.sha512].into_iter().flatten().any(|h| i.hashes.contains(&h.to_ascii_lowercase()))
            || [&v.project_title, &v.project_slug]
                .into_iter()
                .flatten()
                .map(|n| normalize_name(n))
                .any(|n| !n.is_empty() && i.names.contains(&n))
    }

    fn has_name(&self, name: &str) -> bool {
        self.inner.names.contains(&normalize_name(name))
    }
}

// ------------------------------------------------------------------------------ source

/// What the content is for.
#[derive(Debug, Clone)]
pub struct ServerTarget {
    pub kind: ServerKind,
    /// Minecraft version (empty: any).
    pub game: String,
    pub ty: ContentType,
}

/// One platform of [`ContentSources`] as a [`DepSource`] for a server.
struct PlatformSource<'a> {
    src: &'a ContentSources,
    source: Source,
    target: &'a ServerTarget,
    titles: Mutex<HashMap<String, String>>,
}

impl PlatformSource<'_> {
    fn remember(&self, id: &str, title: &str) {
        if let Ok(mut t) = self.titles.lock() {
            t.insert(id.to_owned(), title.to_owned());
        }
    }

    fn loaders_fit(&self, loaders: &[String]) -> bool {
        let want = crate::sources::loaders_for(self.target.kind, self.target.ty);
        loaders.is_empty() || want.is_empty() || loaders.iter().any(|l| want.contains(&l.as_str()))
    }

    async fn fetch_modrinth(&self, dep: &DepRef) -> Result<Option<ContentVersion>> {
        let t = self.target;
        if let Some(vid) = &dep.version
            && let Some(v) = self.src.modrinth_version(vid).await?
            && self.loaders_fit(&v.loaders)
            && (t.game.is_empty() || v.game_versions.iter().any(|g| g == &t.game))
        {
            let project = self.src.modrinth_project(&v.project_id).await.ok();
            return Ok(Some(self.named(v, project)));
        }
        let Some(p) = &dep.project else { return Ok(None) };
        let project = self.src.modrinth_project(p).await?;
        let versions = self.src.modrinth_versions(&project.id, t.ty, t.kind, &t.game).await?;
        Ok(ContentSources::pick(&versions).cloned().map(|v| self.named(v, Some(project))))
    }

    async fn fetch_hangar(&self, dep: &DepRef) -> Result<Option<ContentVersion>> {
        let Some(p) = &dep.project else { return Ok(None) };
        let project = self.src.hangar_project(p).await?;
        let versions = self.src.hangar_versions(&project.slug, self.target.kind, &self.target.game).await?;
        Ok(ContentSources::pick(&versions).cloned().map(|v| self.named(v, Some(project))))
    }

    async fn fetch_curseforge(&self, dep: &DepRef) -> Result<Option<ContentVersion>> {
        let Some(p) = &dep.project else { return Ok(None) };
        let t = self.target;
        let project = self.src.curseforge_project(p).await?;
        let versions = self.src.curseforge_versions(p, t.ty, t.kind, &t.game).await?;
        Ok(ContentSources::pick(&versions).cloned().map(|v| self.named(v, Some(project))))
    }

    fn named(&self, mut v: ContentVersion, project: Option<crate::sources::ProjectInfo>) -> ContentVersion {
        if let Some(p) = project {
            self.remember(&v.project_id, &p.title);
            v.project_title = Some(p.title);
            v.project_slug = Some(p.slug);
        }
        v
    }
}

fn not_found(e: &LocalServerError) -> bool {
    matches!(e, LocalServerError::NotFound(_) | LocalServerError::Net(hermes_net::NetError::Status { status: 404, .. }))
}

impl DepSource for PlatformSource<'_> {
    type Version = ContentVersion;
    type Error = LocalServerError;

    async fn fetch(&self, dep: &DepRef) -> Result<Option<ContentVersion>> {
        match self.source {
            Source::Modrinth => self.fetch_modrinth(dep).await,
            Source::Hangar => self.fetch_hangar(dep).await,
            Source::CurseForge => self.fetch_curseforge(dep).await,
        }
    }

    fn is_not_found(e: &LocalServerError) -> bool {
        not_found(e)
    }

    async fn titles(&self, ids: &[String]) -> HashMap<String, String> {
        let mut known = self.titles.lock().map(|t| t.clone()).unwrap_or_default();
        let unknown: Vec<String> = ids.iter().filter(|i| !known.contains_key(*i)).cloned().collect();
        if unknown.is_empty() {
            return known;
        }
        let looked_up = match self.source {
            Source::Modrinth => self.src.modrinth_titles(&unknown).await,
            Source::CurseForge => self.src.curseforge_titles(&unknown).await,
            Source::Hangar => {
                let mut out = Vec::new();
                for id in unknown.iter().take(16) {
                    match self.src.hangar_project(id).await {
                        Ok(p) => out.push((id.clone(), p.title)),
                        Err(e) => tracing::debug!("Hangar title of {id}: {e}"),
                    }
                }
                Ok(out)
            }
        };
        match looked_up {
            Ok(list) => known.extend(list),
            Err(e) => tracing::warn!("could not look up project titles: {e}"),
        }
        known
    }
}

/// Resolves `roots` on `source` for the server. With `first_is_target`, the first root is the
/// project the user picked (it fails the walk when nothing fits); otherwise every root is a
/// dependency (missing dependencies, selected optional ones).
pub async fn resolve(
    src: &ContentSources,
    source: Source,
    target: &ServerTarget,
    roots: &[DepRef],
    first_is_target: bool,
    installed: &InstalledServerContent,
) -> Result<ServerPlan> {
    let ps = PlatformSource { src, source, target, titles: Mutex::new(HashMap::new()) };
    let walk = WalkSpec { walk_dependencies: true, first_is_target };
    match hermes_core::deps::resolve(&ps, roots, walk, &installed.view(source)).await {
        Ok(plan) => {
            if plan.truncated {
                tracing::warn!("dependency walk stopped at {} files", hermes_core::deps::MAX_DEPENDENCIES);
            }
            Ok(plan)
        }
        Err(ResolveError::NoCompatibleVersion(id)) => Err(LocalServerError::NotFound(id)),
        Err(ResolveError::Source(e)) => Err(e),
    }
}

// ---------------------------------------------------------------------- missing deps

/// A dependency name found on a platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundProject {
    pub name: String,
    pub source: Source,
    pub project_id: String,
    pub title: String,
}

/// Looks for a plugin name / mod id on the platforms, `preferred` first, then Modrinth, Hangar
/// (plugin servers) and CurseForge (when configured). Only exact (normalized) title/slug matches
/// count.
pub async fn find_project(
    src: &ContentSources,
    target: &ServerTarget,
    name: &str,
    preferred: Option<Source>,
) -> Option<FoundProject> {
    let key = normalize_name(name);
    if key.is_empty() {
        return None;
    }
    let mut order = vec![Source::Modrinth, Source::Hangar, Source::CurseForge];
    if let Some(p) = preferred {
        order.retain(|s| *s != p);
        order.insert(0, p);
    }
    let found = |source: Source, id: String, title: String| FoundProject {
        name: name.to_owned(),
        source,
        project_id: id,
        title,
    };
    for source in order {
        match source {
            Source::Modrinth => {
                // Slugs usually are the mod id / lowercase plugin name.
                let slug = name.trim().to_ascii_lowercase().replace([' ', '_'], "-");
                if let Ok(p) = src.modrinth_project(&slug).await
                    && (p.project_type.is_empty()
                        || p.project_type == "mod"
                        || p.project_type == "plugin"
                        || target.ty == ContentType::Datapack)
                    && fits_loaders(&p.loaders, target)
                    && (normalize_name(&p.title) == key || normalize_name(&p.slug) == key)
                {
                    return Some(found(source, p.id, p.title));
                }
                if let Ok(hits) = src.search_modrinth(name, target.ty, target.kind, &target.game, 0, 10).await
                    && let Some(h) =
                        hits.into_iter().find(|h| normalize_name(&h.title) == key || normalize_name(&h.slug) == key)
                {
                    return Some(found(source, h.id, h.title));
                }
            }
            Source::Hangar => {
                if target.ty != ContentType::Plugin || target.kind.hangar_platform().is_none() {
                    continue;
                }
                if let Ok(p) = src.hangar_project(name.trim()).await
                    && (normalize_name(&p.title) == key || normalize_name(&p.slug) == key)
                {
                    return Some(found(source, p.slug, p.title));
                }
            }
            Source::CurseForge => {
                if !src.has_curseforge() {
                    continue;
                }
                if let Ok(hits) = src.search_curseforge(name, target.ty, target.kind, &target.game, 0, 10).await
                    && let Some(h) =
                        hits.into_iter().find(|h| normalize_name(&h.title) == key || normalize_name(&h.slug) == key)
                {
                    return Some(found(source, h.id, h.title));
                }
            }
        }
    }
    None
}

fn fits_loaders(loaders: &[String], target: &ServerTarget) -> bool {
    let want = crate::sources::loaders_for(target.kind, target.ty);
    loaders.is_empty() || loaders.iter().any(|l| want.contains(&l.as_str()))
}

/// Plans for installing missing dependencies (one per platform) and the names found nowhere.
#[derive(Debug, Clone, Default)]
pub struct MissingPlan {
    pub plans: Vec<(Source, ServerPlan)>,
    /// Names not found on any platform.
    pub not_found: Vec<String>,
}

/// Finds every missing dependency on the platforms and resolves them (with their own
/// dependencies) per platform. `preferred` gives, per dependency name, the platform of the jar
/// that needs it.
pub async fn resolve_missing(
    src: &ContentSources,
    target: &ServerTarget,
    missing: &[content::MissingDependency],
    preferred: &HashMap<String, Source>,
    installed: &InstalledServerContent,
) -> Result<MissingPlan> {
    let mut out = MissingPlan::default();
    // Per platform: the roots and their titles (project id, title).
    type Roots = (Source, Vec<DepRef>, Vec<(String, String)>);
    let mut roots: Vec<Roots> = Vec::new();
    for m in missing {
        match find_project(src, target, &m.name, preferred.get(&m.name).copied()).await {
            Some(f) => {
                let i = match roots.iter().position(|(s, ..)| *s == f.source) {
                    Some(i) => i,
                    None => {
                        roots.push((f.source, Vec::new(), Vec::new()));
                        roots.len() - 1
                    }
                };
                roots[i].1.push(DepRef::project(f.project_id.clone()));
                roots[i].2.push((f.project_id, f.title));
            }
            None => out.not_found.push(m.name.clone()),
        }
    }
    let mut installed = installed.clone();
    for (source, refs, titles) in roots {
        let mut plan = resolve(src, source, target, &refs, false, &installed).await?;
        for (id, title) in titles {
            plan.titles.entry(id).or_insert(title);
        }
        installed = installed.with_planned(&plan.versions);
        out.plans.push((source, plan));
    }
    Ok(out)
}

// ----------------------------------------------------------------------------- download

/// What [`download_plan`] did.
#[derive(Debug, Clone, Default)]
pub struct PlanDownload {
    /// Downloaded (hash verified) versions and their files in the staging folder.
    pub files: Vec<(ContentVersion, PathBuf)>,
    /// Versions whose author disabled third-party downloads (CurseForge): `url` is the file page.
    pub manual: Vec<ContentVersion>,
}

/// Downloads every version of the plan, hash verified, into `staging` (the caller moves them into
/// `plugins/`/`mods/`, staged while the server runs). Stops at the first failure.
pub async fn download_plan(
    src: &ContentSources,
    downloader: &Downloader,
    versions: &[ContentVersion],
    staging: &Path,
    cancel: &CancellationToken,
) -> Result<PlanDownload> {
    std::fs::create_dir_all(staging).map_err(crate::error::io_err(staging))?;
    let mut out = PlanDownload::default();
    for v in versions {
        if cancel.is_cancelled() {
            return Err(LocalServerError::Cancelled);
        }
        if v.manual_download {
            out.manual.push(v.clone());
            continue;
        }
        let path = src.download(downloader, v, staging, cancel).await?;
        out.files.push((v.clone(), path));
    }
    Ok(out)
}
