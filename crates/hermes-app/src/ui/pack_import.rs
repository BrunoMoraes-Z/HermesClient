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
}

impl ImportPreview {
    pub fn format_id(&self) -> &'static str {
        match self.kind {
            ImportKind::Modrinth => "newinst-format-mrpack",
            ImportKind::CurseForge => "newinst-format-curseforge",
            ImportKind::Prism => "newinst-format-prism",
        }
    }

    fn from_plan(plan: PackPlan) -> Self {
        let kind = match plan.format {
            PackFormat::Modrinth => ImportKind::Modrinth,
            PackFormat::CurseForge => ImportKind::CurseForge,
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

/// Creates the instance and applies the plan. Returns the new instance id.
#[allow(clippy::too_many_arguments)]
pub async fn install(
    repo: Arc<InstanceRepo>,
    http: HttpClient,
    parallel: usize,
    path: PathBuf,
    preview: Arc<ImportPreview>,
    name: String,
    group: Option<GroupId>,
    icon: Option<String>,
    sandbox: SandboxProfile,
    ctx: JobCtx,
) -> Result<String, ImportError> {
    if preview.kind == ImportKind::Prism {
        ctx.stage(Stage::Custom("overrides".into()));
        let opts =
            hermes_launch::legacy::mmc::MmcImportOptions { name: Some(name), group, icon, sandbox: Some(sandbox) };
        let imported =
            tokio::task::spawn_blocking(move || hermes_launch::legacy::mmc::import_mmc_zip(&repo, &path, &opts))
                .await
                .map_err(|_| ImportError::Task)??;
        return Ok(imported.id.as_str().to_owned());
    }
    let plan = preview.plan.clone().ok_or(ImportError::Task)?;
    ctx.stage(Stage::ResolvingVersion);
    let spec = NewInstance {
        name,
        group,
        icon,
        game_version: plan.game_version.clone(),
        loader: plan.loader,
        loader_version: plan.loader_version.clone(),
        source: None,
    };
    let repo2 = repo.clone();
    let loaded = tokio::task::spawn_blocking(move || -> Result<_, ImportError> {
        let mut li = repo2.create(spec)?;
        li.config.sandbox.profile = sandbox;
        repo2.save(&li.config)?;
        Ok(li)
    })
    .await
    .map_err(|_| ImportError::Task)??;
    let game_dir = loaded.game_dir();

    let specs: Vec<_> = plan
        .downloads
        .iter()
        .filter(|d| !d.optional || d.enabled_by_default)
        .filter_map(|d| d.to_download_spec(&game_dir))
        .collect();
    ctx.stage(Stage::DownloadingContent);
    crate::ui::content_install::download_all(http, parallel, specs, ctx.sink(), ctx.cancel.clone()).await?;

    ctx.stage(Stage::Custom("overrides".into()));
    let (plan2, game2, dir) = (plan.clone(), game_dir.clone(), loaded.dir.clone());
    // "Blocked mods": files the user downloaded by hand into Downloads (or next to the pack zip).
    let mut manual_dirs = crate::ui::content_install::manual_search_dirs();
    if let Some(parent) = path.parent().filter(|p| !manual_dirs.iter().any(|d| d == p)) {
        manual_dirs.push(parent.to_path_buf());
    }
    tokio::task::spawn_blocking(move || -> Result<(), ImportError> {
        let placed = place_manual_files(&plan2.manual, &manual_dirs, &game2);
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
        let mut archive = SafeArchive::open(open(&path)?, PackLimits::default())?;
        archive.extract_overrides(&plan2.overrides, &game2)?;
        let mut lock = ContentLock::rebuild(&game2, &ContentLock::default())?;
        for e in &mut lock.entries {
            if let Some(m) = plan2.manual.iter().find(|m| m.dest_rel.as_deref() == Some(e.path.as_str()))
                && let (Ok(project_id), Ok(file_id)) = (m.project_id.parse(), m.file_id.parse())
            {
                e.source = ContentSource::Curseforge { project_id, file_id };
                continue;
            }
            let Some(src) = plan2.downloads.iter().find(|d| d.dest_rel == e.path).and_then(|d| d.source.as_ref())
            else {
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
        lock.save(&dir)?;
        Ok(())
    })
    .await
    .map_err(|_| ImportError::Task)??;
    Ok(loaded.id.as_str().to_owned())
}

/// Copies the manually downloaded files found in `dirs` (matched by hash) to their place in the
/// game dir. Returns the indexes (into `manual`) of the files placed.
pub fn place_manual_files(manual: &[ManualDownload], dirs: &[PathBuf], game_dir: &std::path::Path) -> Vec<usize> {
    if manual.is_empty() {
        return Vec::new();
    }
    hermes_platforms::pack::find_manual_downloads(dirs, manual)
        .into_iter()
        .filter(|f| match hermes_platforms::pack::place_manual_download(game_dir, &manual[f.index], &f.path) {
            Ok(_) => true,
            Err(e) => {
                tracing::warn!("could not copy a manually downloaded file: {e}");
                false
            }
        })
        .map(|f| f.index)
        .collect()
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
        assert_eq!(place_manual_files(std::slice::from_ref(&m), std::slice::from_ref(&downloads), &game), vec![0]);
        assert_eq!(std::fs::read(game.join("mods/blocked-mod-1.0.jar")).unwrap(), b"blocked bytes");
        assert!(place_manual_files(&[m], &[d.path().join("nowhere")], &d.path().join("game2")).is_empty());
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
        let id = install(
            repo.clone(),
            http(),
            6,
            zip_path,
            Arc::new(p.clone()),
            name,
            None,
            None,
            SandboxProfile::Balanced,
            ctx,
        )
        .await
        .unwrap();
        let li = repo.load(&hermes_core::InstanceId::parse(&id).unwrap()).unwrap();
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
