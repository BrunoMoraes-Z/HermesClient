//! "Import file" of the new instance modal: `.mrpack` / CurseForge zip → plan preview → job that
//! creates the instance, downloads the files (hash verified), extracts the overrides and indexes the
//! content in `hermes.lock`. Prism/MultiMC instance exports (`instance.cfg` + `mmc-pack.json`, jar
//! mods, old `instMods/` instances) go through `hermes_launch::legacy::mmc`.

use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::Arc;

use hermes_core::{GroupId, LoaderKind, Localize, Message, SandboxProfile, Stage};
use hermes_instance::content::{ContentLock, ContentSource};
use hermes_instance::{InstanceRepo, NewInstance};
use hermes_net::HttpClient;
use hermes_platforms::curseforge::{CurseForgeClient, CurseForgeConfig};
use hermes_platforms::pack::{
    MrpackOptions, OpenedPack, PackError, PackFormat, PackLimits, PackPlan, SafeArchive, open_pack,
    resolve_curseforge_pack,
};
use hermes_platforms::{ManualDownload, Platform, PlatformError};

use crate::services::JobCtx;

pub mod icon;

/// Summary shown before importing.
#[derive(Debug, Clone)]
pub struct ImportPreview {
    pub name: String,
    pub kind: ImportKind,
    pub game_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub downloads: usize,
    pub overrides: usize,
    /// Files that must be downloaded manually (CurseForge "blocked" mods): name and file page.
    pub manual: Vec<ManualDownload>,
    pub bytes: u64,
    pub warnings: Vec<Message>,
    pub supported: bool,
    pub plan: Option<Arc<PackPlan>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    Modrinth,
    CurseForge,
    Prism,
    /// FTB pack installed from Discover (no file: the plan comes from the version manifest).
    Ftb,
}

impl ImportPreview {
    pub fn format_id(&self) -> &'static str {
        match self.kind {
            ImportKind::Modrinth => "newinst-format-mrpack",
            ImportKind::CurseForge => "newinst-format-curseforge",
            ImportKind::Prism => "newinst-format-prism",
            ImportKind::Ftb => "newinst-format-ftb",
        }
    }

    pub fn from_plan(plan: PackPlan) -> Self {
        let kind = match plan.format {
            PackFormat::Modrinth => ImportKind::Modrinth,
            PackFormat::CurseForge => ImportKind::CurseForge,
            PackFormat::Ftb => ImportKind::Ftb,
        };
        Self {
            name: plan.name.clone(),
            kind,
            game_version: plan.game_version.clone(),
            loader: plan.loader,
            loader_version: plan.loader_version.clone(),
            downloads: plan.downloads.iter().filter(|d| !d.optional || d.enabled_by_default).count(),
            overrides: plan.overrides.len(),
            manual: plan.manual.clone(),
            bytes: plan.download_bytes(),
            warnings: plan.warnings.clone(),
            supported: true,
            plan: Some(Arc::new(plan)),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error(transparent)]
    Net(#[from] hermes_net::NetError),
    #[error(transparent)]
    Instance(#[from] hermes_instance::InstanceError),
    #[error("could not read {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    /// Prism/MultiMC export import.
    #[error(transparent)]
    Legacy(#[from] hermes_launch::legacy::LegacyError),
    #[error("background task failed")]
    Task,
}

impl From<PackError> for ImportError {
    fn from(e: PackError) -> Self {
        Self::Platform(PlatformError::Pack(e))
    }
}

impl Localize for ImportError {
    fn message(&self) -> Message {
        match self {
            Self::Platform(e) => e.message(),
            Self::Net(e) => e.message(),
            Self::Instance(e) => e.message(),
            Self::Legacy(e) => e.message(),
            Self::Io { .. } => Message::new("newinst-import-io"),
            Self::Task => Message::new("newinst-import-internal"),
        }
    }
}

fn open(path: &PathBuf) -> Result<BufReader<File>, ImportError> {
    File::open(path).map(BufReader::new).map_err(|source| ImportError::Io { path: path.clone(), source })
}

/// Preview of a CurseForge pack with blocked files (mock mode screenshots).
pub fn mock_preview() -> ImportPreview {
    let files = [
        ("Ars Nouveau", "ars_nouveau-1.21.1-5.3.6.jar", 1_253_101),
        ("Mekanism Generators", "MekanismGenerators-1.21.1-10.7.14.80.jar", 1_102_778),
        ("Applied Energistics 2 Wireless Terminals", "ae2wtlib-19.2.4.jar", 411_028),
        ("Create: Enchantment Industry", "create_enchantment_industry-1.21.1-2.1.6.jar", 865_312),
        ("Building Gadgets 2", "buildinggadgets2-1.3.8.jar", 309_741),
        ("Sophisticated Backpacks", "sophisticatedbackpacks-1.21.1-3.23.14.1218.jar", 1_640_220),
    ];
    let manual = files
        .iter()
        .enumerate()
        .map(|(i, (_, file, size))| ManualDownload {
            platform: Platform::CurseForge,
            page_url: format!("https://www.curseforge.com/minecraft/mc-mods/mock-{i}/download/{}", 5_000_000 + i),
            file_name: (*file).to_owned(),
            project_id: (100_000 + i).to_string(),
            file_id: (5_000_000 + i).to_string(),
            size: Some(*size),
            hashes: hermes_platforms::FileHashes::default(),
            dest_rel: Some(format!("mods/{file}")),
        })
        .collect();
    ImportPreview {
        name: "All the Mods 10".into(),
        kind: ImportKind::CurseForge,
        game_version: "1.21.1".into(),
        loader: LoaderKind::NeoForge,
        loader_version: Some("21.1.172".into()),
        downloads: 452,
        overrides: 3_118,
        manual,
        bytes: 1_472_000_000,
        warnings: Vec::new(),
        supported: true,
        plan: None,
    }
}

/// Reads the archive and builds the preview (CurseForge packs are resolved through the API).
pub async fn preview(http: HttpClient, path: PathBuf) -> Result<ImportPreview, ImportError> {
    let p = path.clone();
    let opened = tokio::task::spawn_blocking(
        move || -> Result<Result<OpenedPack<BufReader<File>>, ImportPreview>, ImportError> {
            // Validate the archive once; a Prism/MultiMC export has no pack manifest.
            let archive = SafeArchive::open(open(&p)?, PackLimits::default())?;
            if archive.detect_format().is_err() {
                let prism = archive.file_names().any(|n| n.ends_with("instance.cfg") || n.ends_with("mmc-pack.json"));
                if prism {
                    let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let unsupported = ImportPreview {
                        name: name.clone(),
                        kind: ImportKind::Prism,
                        game_version: String::new(),
                        loader: LoaderKind::Vanilla,
                        loader_version: None,
                        downloads: 0,
                        overrides: 0,
                        manual: Vec::new(),
                        bytes: 0,
                        warnings: Vec::new(),
                        supported: false,
                        plan: None,
                    };
                    return Ok(Err(match hermes_launch::legacy::mmc::inspect_mmc_zip(&p) {
                        Ok(pack) => ImportPreview {
                            name: pack.name.clone().unwrap_or(name),
                            game_version: pack.game_version.clone(),
                            loader: pack.loader,
                            loader_version: pack.loader_version.clone(),
                            overrides: pack.game_files + pack.jar_mods.len(),
                            warnings: pack.notices.iter().map(Localize::message).collect(),
                            supported: true,
                            ..unsupported
                        },
                        Err(e) => {
                            tracing::warn!(error = %e, "Prism/MultiMC export not readable");
                            unsupported
                        }
                    }));
                }
                return Err(PackError::UnknownFormat.into());
            }
            Ok(Ok(open_pack(open(&p)?, PackLimits::default(), &MrpackOptions::default())?))
        },
    )
    .await
    .map_err(|_| ImportError::Task)??;
    match opened {
        Err(prism) => Ok(prism),
        Ok(OpenedPack::Modrinth { plan, .. }) => Ok(ImportPreview::from_plan(plan)),
        Ok(OpenedPack::CurseForge { pack, .. }) => {
            let client = CurseForgeClient::new(http, CurseForgeConfig::from_env());
            let plan = resolve_curseforge_pack(&client, &pack).await?;
            Ok(ImportPreview::from_plan(plan))
        }
    }
}

/// Everything the import job needs besides the services.
#[derive(Debug, Clone)]
pub struct ImportRequest {
    pub path: PathBuf,
    pub preview: Arc<ImportPreview>,
    pub name: String,
    pub group: Option<GroupId>,
    /// Icon picked by the user; `None` = use the modpack's own icon when it can be found.
    pub icon: Option<String>,
    /// What the preview (or Discover) already knows about the pack; looked up again when `None`.
    pub identity: Option<icon::PackIdentity>,
    pub sandbox: SandboxProfile,
    /// Manual downloads already located while the preview was open (index into `manual`, file).
    pub found: Vec<(usize, PathBuf)>,
}

/// Services used by the import job.
#[derive(Clone)]
pub struct ImportDeps {
    pub repo: Arc<InstanceRepo>,
    pub icons: Arc<hermes_instance::icons::IconLibrary>,
    pub http: HttpClient,
    pub parallel: usize,
}

/// Icon and source of the new instance: the user's pick wins; otherwise the modpack's logo,
/// saved to the "Modpacks" icon library.
async fn pack_icon(
    deps: &ImportDeps,
    req: &ImportRequest,
) -> (Option<String>, Option<hermes_core::instance::SourceSpec>) {
    let identity = match &req.identity {
        Some(i) => Some(i.clone()),
        None => icon::identify(deps.http.clone(), req.path.clone(), req.preview.kind, req.preview.name.clone()).await,
    };
    let Some(identity) = identity else { return (req.icon.clone(), None) };
    let key = match (&req.icon, &identity.icon) {
        (Some(chosen), _) => Some(chosen.clone()),
        (None, Some(i)) => icon::fetch(&deps.http, deps.icons.clone(), i).await,
        (None, None) => None,
    };
    (key, identity.source)
}

/// Creates the instance and applies the plan. Returns the new instance id. The job is bound to the
/// instance as soon as it exists, so the library shows it as installing.
pub async fn install(deps: ImportDeps, req: ImportRequest, ctx: JobCtx) -> Result<String, ImportError> {
    let ImportDeps { repo, http, parallel, .. } = deps.clone();
    let preview = req.preview.clone();
    let path = req.path.clone();
    if preview.kind == ImportKind::Prism {
        ctx.stage(Stage::Custom("overrides".into()));
        let opts = hermes_launch::legacy::mmc::MmcImportOptions {
            name: Some(req.name.clone()),
            group: req.group.clone(),
            icon: req.icon.clone(),
            sandbox: Some(req.sandbox),
        };
        let imported =
            tokio::task::spawn_blocking(move || hermes_launch::legacy::mmc::import_mmc_zip(&repo, &path, &opts))
                .await
                .map_err(|_| ImportError::Task)??;
        ctx.bind_instance(imported.id.as_str());
        return Ok(imported.id.as_str().to_owned());
    }
    let plan = preview.plan.clone().ok_or(ImportError::Task)?;
    ctx.stage(Stage::ResolvingVersion);
    let (icon, source) = pack_icon(&deps, &req).await;
    let recorded = source.clone();
    let spec = NewInstance {
        name: req.name.clone(),
        group: req.group.clone(),
        icon,
        game_version: plan.game_version.clone(),
        loader: plan.loader,
        loader_version: plan.loader_version.clone(),
        source,
    };
    let sandbox = req.sandbox;
    let repo2 = repo.clone();
    let loaded = tokio::task::spawn_blocking(move || -> Result<_, ImportError> {
        let mut li = repo2.create(spec)?;
        li.config.sandbox.profile = sandbox;
        repo2.save(&li.config)?;
        Ok(li)
    })
    .await
    .map_err(|_| ImportError::Task)??;
    ctx.bind_instance(loaded.id.as_str());
    let game_dir = loaded.game_dir();

    let specs: Vec<_> = plan
        .downloads
        .iter()
        .filter(|d| !d.optional || d.enabled_by_default)
        .filter_map(|d| d.to_download_spec(&game_dir))
        .collect();
    ctx.stage(Stage::DownloadingContent);
    if plan.format == PackFormat::Ftb {
        // FTB's own hosts reject parallel requests: their files go one at a time, the rest (the
        // CurseForge CDN) with the usual parallelism.
        let (ftb, other): (Vec<_>, Vec<_>) =
            specs.into_iter().partition(|s| hermes_platforms::ftb::is_ftb_host(&s.url));
        crate::ui::content_install::download_all(http.clone(), parallel, other, ctx.sink(), ctx.cancel.clone()).await?;
        crate::ui::content_install::download_all(http, 1, ftb, ctx.sink(), ctx.cancel.clone()).await?;
    } else {
        crate::ui::content_install::download_all(http, parallel, specs, ctx.sink(), ctx.cancel.clone()).await?;
    }

    ctx.stage(Stage::Custom("overrides".into()));
    let (plan2, game2, dir) = (plan.clone(), game_dir.clone(), loaded.dir.clone());
    // "Blocked mods": files the user downloaded by hand into Downloads (or next to the pack zip).
    let manual_dirs = manual_dirs_for(Some(&path));
    let found = req.found.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ImportError> {
        let placed = place_manual_files(&plan2.manual, &found, &manual_dirs, &game2);
        if placed.len() < plan2.manual.len() {
            tracing::info!(
                missing = plan2.manual.len() - placed.len(),
                "modpack files blocked by their authors must be downloaded manually"
            );
            // Listed in the instance's Content tab; the Downloads watcher places them later.
            let pending: Vec<crate::services::manual::PendingFile> = plan2
                .manual
                .iter()
                .enumerate()
                .filter(|(i, _)| !placed.contains(i))
                .map(|(_, m)| crate::services::manual::PendingFile::new(m.clone(), None, true))
                .collect();
            if let Err(e) = crate::services::manual::add_pending(&dir, pending) {
                tracing::warn!("could not record the pending manual downloads: {e}");
            }
        }
        // FTB plans have no archive (and no overrides).
        if !plan2.overrides.is_empty() {
            let mut archive = SafeArchive::open(open(&path)?, PackLimits::default())?;
            archive.extract_overrides(&plan2.overrides, &game2)?;
        }
        let mut lock = ContentLock::rebuild(&game2, &ContentLock::default())?;
        assign_pack_sources(&mut lock, &plan2);
        // Which files came from the pack (and with which hashes): what a later update diffs against.
        if let Err(e) = crate::services::pack_apply::record_install(&dir, &game2, &plan2, recorded.as_ref()) {
            tracing::warn!("could not record the modpack's files: {e}");
        }
        lock.save(&dir)?;
        Ok(())
    })
    .await
    .map_err(|_| ImportError::Task)??;
    Ok(loaded.id.as_str().to_owned())
}

/// An FTB pack version to install from Discover.
#[derive(Debug, Clone)]
pub struct FtbRequest {
    pub pack_id: i64,
    /// `None` = the newest release (else the newest version).
    pub version_id: Option<i64>,
    pub icon_url: Option<String>,
    pub sandbox: SandboxProfile,
}

/// Newest release of an FTB pack (falls back to the newest version of any channel).
pub fn ftb_default_version(p: &hermes_platforms::ftb::FtbModpack) -> Option<i64> {
    let newest = |release_only: bool| {
        p.versions
            .iter()
            .filter(|v| !release_only || v.kind.eq_ignore_ascii_case("release"))
            .max_by(|a, b| a.updated.cmp(&b.updated).then(a.id.cmp(&b.id)))
            .map(|v| v.id)
    };
    newest(true).or_else(|| newest(false))
}

/// Installs an FTB pack version: resolves its manifest (CurseForge-only files through the
/// CurseForge API when a key is configured, else as manual downloads) and runs the same install
/// as an imported modpack (hash-verified downloads, blocked files, `hermes.lock`, pack state).
pub async fn install_ftb(deps: ImportDeps, req: FtbRequest, ctx: JobCtx) -> Result<String, ImportError> {
    use hermes_platforms::ftb::{FtbClient, resolve_ftb_pack};
    ctx.stage(Stage::ResolvingVersion);
    let ftb = FtbClient::new(deps.http.clone());
    let pack = ftb.modpack(req.pack_id).await?;
    let version_id = req
        .version_id
        .or_else(|| ftb_default_version(&pack))
        .ok_or_else(|| PlatformError::NotFound { platform: Platform::Ftb, what: pack.name.clone() })?;
    let curseforge = CurseForgeClient::new(deps.http.clone(), CurseForgeConfig::from_env());
    let plan = resolve_ftb_pack(&ftb, Some(&curseforge), &pack, version_id).await?;
    let icon_url = req.icon_url.clone().or_else(|| pack.icon_url().map(str::to_owned));
    let identity = icon::PackIdentity {
        icon: icon::from_discover(Platform::Ftb, &pack.id.to_string(), icon_url.as_deref()),
        source: Some(hermes_core::instance::SourceSpec {
            platform: hermes_core::instance::Platform::Ftb,
            project_id: pack.id.to_string(),
            version_id: Some(version_id.to_string()),
        }),
    };
    let request = ImportRequest {
        path: PathBuf::new(),
        name: pack.name.clone(),
        preview: Arc::new(ImportPreview::from_plan(plan)),
        group: None,
        icon: None,
        identity: Some(identity),
        sandbox: req.sandbox,
        found: Vec::new(),
    };
    install(deps, request, ctx).await
}

/// Sets the platform source of the `hermes.lock` entries the pack plan downloaded (or lists as
/// manual downloads), matched by path.
pub fn assign_pack_sources(lock: &mut ContentLock, plan: &PackPlan) {
    for e in &mut lock.entries {
        if let Some(m) = plan.manual.iter().find(|m| m.dest_rel.as_deref() == Some(e.path.as_str()))
            && let (Ok(project_id), Ok(file_id)) = (m.project_id.parse(), m.file_id.parse())
        {
            e.source = ContentSource::Curseforge { project_id, file_id };
            continue;
        }
        let Some(src) = plan.downloads.iter().find(|d| d.dest_rel == e.path).and_then(|d| d.source.as_ref()) else {
            continue;
        };
        e.source = match src.platform {
            Platform::Modrinth => {
                ContentSource::Modrinth { project_id: src.project_id.clone(), version_id: src.file_id.clone() }
            }
            Platform::CurseForge => match (src.project_id.parse(), src.file_id.parse()) {
                (Ok(project_id), Ok(file_id)) => ContentSource::Curseforge { project_id, file_id },
                _ => continue,
            },
            _ => continue,
        };
    }
}

/// Copies the manually downloaded files to their place in the game dir: first the ones the preview
/// already located (`found`, hash checked again), then any other match in `dirs`. Returns the
/// indexes (into `manual`) of the files placed.
pub fn place_manual_files(
    manual: &[ManualDownload],
    found: &[(usize, PathBuf)],
    dirs: &[PathBuf],
    game_dir: &std::path::Path,
) -> Vec<usize> {
    let place = |i: usize, file: &std::path::Path| match hermes_platforms::pack::place_manual_download(
        game_dir, &manual[i], file,
    ) {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!("could not copy a manually downloaded file: {e}");
            false
        }
    };
    let mut placed: Vec<usize> = Vec::new();
    for (i, file) in found {
        let i = *i;
        if i >= manual.len() || placed.contains(&i) {
            continue;
        }
        // The file may have changed since the preview saw it.
        let still_matches =
            hermes_platforms::pack::match_manual_file(file, std::slice::from_ref(&manual[i])) == Some(0);
        if still_matches && place(i, file) {
            placed.push(i);
        }
    }
    let rest: Vec<usize> = (0..manual.len()).filter(|i| !placed.contains(i)).collect();
    if rest.is_empty() {
        return placed;
    }
    let subset: Vec<ManualDownload> = rest.iter().map(|i| manual[*i].clone()).collect();
    for f in hermes_platforms::pack::find_manual_downloads(dirs, &subset) {
        if place(rest[f.index], &f.path) {
            placed.push(rest[f.index]);
        }
    }
    placed.sort_unstable();
    placed
}

/// One pass of the import preview's check for manual downloads: files found before stay found while
/// they exist; the others are looked for in `dirs` (a full scan without `watcher`, else the
/// watcher's incremental poll, which only hashes new files once they stop changing). Returns
/// `index into manual → file`.
pub fn scan_manual(
    manual: &[ManualDownload],
    known: &std::collections::HashMap<usize, PathBuf>,
    dirs: &[PathBuf],
    watcher: Option<&mut crate::services::manual::DownloadsWatcher>,
) -> std::collections::HashMap<usize, PathBuf> {
    let mut found: std::collections::HashMap<usize, PathBuf> =
        known.iter().filter(|(i, p)| **i < manual.len() && p.is_file()).map(|(i, p)| (*i, p.clone())).collect();
    let open: Vec<usize> = (0..manual.len()).filter(|i| !found.contains_key(i)).collect();
    if open.is_empty() {
        return found;
    }
    let subset: Vec<ManualDownload> = open.iter().map(|i| manual[*i].clone()).collect();
    let hits = match watcher {
        Some(w) => w.poll(dirs, &subset),
        None => hermes_platforms::pack::find_manual_downloads(dirs, &subset),
    };
    for h in hits {
        found.insert(open[h.index], h.path);
    }
    found
}

/// Folders searched for manual downloads of a pack: Downloads, then the folder of the pack file.
pub fn manual_dirs_for(pack: Option<&std::path::Path>) -> Vec<PathBuf> {
    let mut dirs = crate::ui::content_install::manual_search_dirs();
    if let Some(parent) = pack.and_then(std::path::Path::parent).filter(|p| !p.as_os_str().is_empty())
        && !dirs.iter().any(|d| d == parent)
    {
        dirs.push(parent.to_path_buf());
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_with(files: &[(&str, &str)]) -> tempfile::NamedTempFile {
        let f = tempfile::NamedTempFile::new().unwrap();
        let mut z = zip::ZipWriter::new(f.reopen().unwrap());
        for (name, body) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        f
    }

    fn http() -> HttpClient {
        HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap()
    }

    #[tokio::test]
    async fn previews_mrpack() {
        let index = r#"{"formatVersion":1,"game":"minecraft","versionId":"1.0","name":"Test Pack",
            "files":[{"path":"mods/a.jar","hashes":{"sha1":"0000000000000000000000000000000000000000","sha512":"00"},
            "downloads":["https://cdn.modrinth.com/data/x/a.jar"],"fileSize":10}],
            "dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.9"}}"#;
        let f = zip_with(&[("modrinth.index.json", index), ("overrides/config/a.txt", "x")]);
        let p = preview(http(), f.path().to_path_buf()).await.unwrap();
        assert_eq!(p.kind, ImportKind::Modrinth);
        assert_eq!(p.name, "Test Pack");
        assert_eq!(p.loader, LoaderKind::Fabric);
        assert_eq!(p.downloads, 1);
        assert!(p.supported);
    }

    #[tokio::test]
    async fn detects_prism_export() {
        let f = zip_with(&[("My Pack/instance.cfg", "name=x"), ("My Pack/mmc-pack.json", "{}")]);
        let p = preview(http(), f.path().to_path_buf()).await.unwrap();
        assert_eq!(p.kind, ImportKind::Prism);
        assert!(!p.supported, "no Minecraft version: not importable");

        let pack = r#"{"components":[{"uid":"net.minecraft","version":"1.2.5"},{"uid":"net.minecraftforge","version":"3.4.9.171"}],"formatVersion":1}"#;
        let f = zip_with(&[
            ("My Pack/instance.cfg", "name=Old"),
            ("My Pack/mmc-pack.json", pack),
            ("My Pack/.minecraft/options.txt", "x"),
        ]);
        let p = preview(http(), f.path().to_path_buf()).await.unwrap();
        assert!(p.supported);
        assert_eq!((p.name.as_str(), p.game_version.as_str(), p.loader), ("Old", "1.2.5", LoaderKind::Forge));
    }

    #[test]
    fn places_manual_files_found_by_hash() {
        let d = tempfile::tempdir().unwrap();
        let downloads = d.path().join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(downloads.join("blocked-mod-1.0 (1).jar"), b"blocked bytes").unwrap();
        let h = hermes_platforms::FileHashes::compute(b"blocked bytes");
        let m = ManualDownload {
            platform: Platform::CurseForge,
            page_url: "https://www.curseforge.com/minecraft/mc-mods/blocked/download/2".into(),
            file_name: "blocked-mod-1.0.jar".into(),
            project_id: "1".into(),
            file_id: "2".into(),
            size: Some(13),
            hashes: hermes_platforms::FileHashes { sha1: h.sha1, murmur2: h.murmur2, ..Default::default() },
            dest_rel: Some("mods/blocked-mod-1.0.jar".into()),
        };
        let game = d.path().join("game");
        assert_eq!(place_manual_files(std::slice::from_ref(&m), &[], std::slice::from_ref(&downloads), &game), vec![0]);
        assert_eq!(std::fs::read(game.join("mods/blocked-mod-1.0.jar")).unwrap(), b"blocked bytes");
        assert!(
            place_manual_files(std::slice::from_ref(&m), &[], &[d.path().join("nowhere")], &d.path().join("game2"))
                .is_empty()
        );

        // Located by the preview (anywhere): used directly, but only while the hash still matches.
        let elsewhere = d.path().join("elsewhere.jar");
        std::fs::write(&elsewhere, b"blocked bytes").unwrap();
        let found = vec![(0, elsewhere.clone()), (7, elsewhere.clone())];
        assert_eq!(place_manual_files(std::slice::from_ref(&m), &found, &[], &d.path().join("game3")), vec![0]);
        std::fs::write(&elsewhere, b"changed bytes").unwrap();
        assert!(place_manual_files(&[m], &found, &[], &d.path().join("game4")).is_empty());
    }

    #[test]
    fn preview_scan_tracks_found_and_missing_files() {
        let d = tempfile::tempdir().unwrap();
        let downloads = d.path().join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let manual: Vec<ManualDownload> = ["a", "b"]
            .iter()
            .map(|n| {
                let body = format!("bytes of {n}");
                let h = hermes_platforms::FileHashes::compute(body.as_bytes());
                ManualDownload {
                    platform: Platform::CurseForge,
                    page_url: format!("https://www.curseforge.com/minecraft/mc-mods/{n}/download/1"),
                    file_name: format!("{n}.jar"),
                    project_id: "1".into(),
                    file_id: "1".into(),
                    size: Some(body.len() as u64),
                    hashes: hermes_platforms::FileHashes { sha1: h.sha1, murmur2: h.murmur2, ..Default::default() },
                    dest_rel: Some(format!("mods/{n}.jar")),
                }
            })
            .collect();
        let dirs = vec![downloads.clone()];
        // Already in Downloads when the preview opens: the first (full) scan finds it.
        std::fs::write(downloads.join("a (1).jar"), b"bytes of a").unwrap();
        let found = scan_manual(&manual, &Default::default(), &dirs, None);
        assert_eq!(found.keys().copied().collect::<Vec<_>>(), vec![0]);

        // Downloaded while the dialog is open: the watcher picks it up once the file is stable.
        let mut w = crate::services::manual::DownloadsWatcher::new();
        let found = scan_manual(&manual, &found, &dirs, Some(&mut w));
        std::fs::write(downloads.join("b.jar"), b"bytes of b").unwrap();
        let found = scan_manual(&manual, &found, &dirs, Some(&mut w));
        assert!(!found.contains_key(&1), "first sighting: maybe still being written");
        let found = scan_manual(&manual, &found, &dirs, Some(&mut w));
        assert_eq!(found.len(), 2);
        assert_eq!(found[&1], downloads.join("b.jar"));

        // Deleted again: back to missing.
        std::fs::remove_file(downloads.join("a (1).jar")).unwrap();
        let found = scan_manual(&manual, &found, &dirs, Some(&mut w));
        assert_eq!(found.keys().copied().collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn manual_dirs_include_the_pack_folder_once() {
        let d = tempfile::tempdir().unwrap();
        let pack = d.path().join("pack.zip");
        let dirs = manual_dirs_for(Some(&pack));
        assert_eq!(dirs.iter().filter(|p| p.as_path() == d.path()).count(), 1);
        assert_eq!(manual_dirs_for(Some(std::path::Path::new("pack.zip"))), manual_dirs_for(None));
    }

    /// Real CurseForge pack install through this module (network + API key). Run explicitly:
    /// `HERMES_LIVE_DIR=<scratch> cargo test -p hermes-app --lib live_curseforge_pack -- --ignored --nocapture`.
    /// Optional: `HERMES_LIVE_CF_PACK_FILE=<pack file id>` (default: Fabulously Optimized 6.5.0, 1.21.1).
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "downloads a modpack through the CurseForge API (needs HERMES_CURSEFORGE_API_KEY)"]
    async fn live_curseforge_pack_install() {
        let root = std::env::var_os("HERMES_LIVE_DIR").map(PathBuf::from).expect("HERMES_LIVE_DIR");
        crate::load_env_file(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.env"));
        let cfg = CurseForgeConfig::from_env();
        assert!(cfg.api_key.is_some(), "no HERMES_CURSEFORGE_API_KEY");
        let file_id: u64 =
            std::env::var("HERMES_LIVE_CF_PACK_FILE").ok().and_then(|v| v.parse().ok()).unwrap_or(8_217_274);
        let dirs = hermes_store::DataDirs::at(root.clone());
        dirs.ensure().unwrap();
        let cf = CurseForgeClient::new(http(), cfg);
        let v = cf.files_by_id(&[file_id]).await.unwrap().remove(0);
        let file = v.primary_file().unwrap().clone();
        let zip_path = dirs.cache.join("packs").join(&file.filename);
        let spec = hermes_net::DownloadSpec {
            url: file.download_url().unwrap().to_owned(),
            dest: zip_path.clone(),
            hash: file.hashes.best_download_hash(),
            size: file.size,
        };
        let ctx = crate::services::JobCtx::detached();
        crate::ui::content_install::download_all(http(), 4, vec![spec], ctx.sink(), ctx.cancel.clone()).await.unwrap();

        let p = preview(http(), zip_path.clone()).await.unwrap();
        println!(
            "preview: {} mc {} {:?} {:?}: {} downloads, {} overrides, manual {:?}, {} bytes",
            p.name,
            p.game_version,
            p.loader,
            p.loader_version,
            p.downloads,
            p.overrides,
            p.manual.iter().map(|m| (&m.file_name, &m.page_url)).collect::<Vec<_>>(),
            p.bytes
        );
        assert_eq!(p.kind, ImportKind::CurseForge);
        let repo = Arc::new(InstanceRepo::new(dirs.clone()));
        let name = format!("{} (live)", p.name);
        let deps = ImportDeps {
            repo: repo.clone(),
            icons: Arc::new(hermes_instance::icons::IconLibrary::for_data(&dirs)),
            http: http(),
            parallel: 6,
        };
        let req = ImportRequest {
            path: zip_path,
            preview: Arc::new(p.clone()),
            name,
            group: None,
            icon: None,
            identity: None,
            sandbox: SandboxProfile::Balanced,
            found: Vec::new(),
        };
        let id = install(deps, req, ctx).await.unwrap();
        let li = repo.load(&hermes_core::InstanceId::parse(&id).unwrap()).unwrap();
        println!("icon {:?}, source {:?}", li.config.instance.icon, li.config.source);
        let mods: Vec<_> = std::fs::read_dir(li.game_dir().join("mods")).unwrap().flatten().collect();
        let lock = ContentLock::load(&li.dir).unwrap();
        let cf_entries = lock.entries.iter().filter(|e| matches!(e.source, ContentSource::Curseforge { .. })).count();
        println!(
            "instance {id} at {}: game {} {:?} {:?}; {} files in mods/, {} lock entries ({cf_entries} from CurseForge)",
            li.dir.display(),
            li.config.game.version,
            li.config.loader.kind,
            li.config.loader.version,
            mods.len(),
            lock.entries.len()
        );
        assert_eq!(li.config.game.version, p.game_version);
        assert_eq!(li.config.loader.kind, p.loader);
        assert!(mods.len() >= p.downloads.min(1));
        assert!(cf_entries > 0);
        for m in &p.manual {
            let placed = li.game_dir().join(m.dest_rel.as_deref().unwrap()).is_file();
            println!(
                "manual {}: {}",
                m.file_name,
                if placed { "picked up from Downloads" } else { "missing (download it manually)" }
            );
        }
    }

    #[tokio::test]
    async fn rejects_unknown_zip() {
        let f = zip_with(&[("readme.txt", "hi")]);
        assert!(preview(http(), f.path().to_path_buf()).await.is_err());
    }
}
