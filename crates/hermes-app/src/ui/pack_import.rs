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
use hermes_platforms::{Platform, PlatformError};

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
    /// File names that must be downloaded manually (CurseForge "blocked" mods).
    pub manual: Vec<String>,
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
            manual: plan.manual.iter().map(|m| m.file_name.clone()).collect(),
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
    let opened = tokio::task::spawn_blocking(move || -> Result<Result<OpenedPack<BufReader<File>>, ImportPreview>, ImportError> {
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
    })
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
        let opts = hermes_launch::legacy::mmc::MmcImportOptions { name: Some(name), group, icon, sandbox: Some(sandbox) };
        let imported = tokio::task::spawn_blocking(move || hermes_launch::legacy::mmc::import_mmc_zip(&repo, &path, &opts))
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
    tokio::task::spawn_blocking(move || -> Result<(), ImportError> {
        let mut archive = SafeArchive::open(open(&path)?, PackLimits::default())?;
        archive.extract_overrides(&plan2.overrides, &game2)?;
        let mut lock = ContentLock::rebuild(&game2, &ContentLock::default())?;
        for e in &mut lock.entries {
            let Some(src) = plan2.downloads.iter().find(|d| d.dest_rel == e.path).and_then(|d| d.source.as_ref()) else {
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
        let f = zip_with(&[("My Pack/instance.cfg", "name=Old"), ("My Pack/mmc-pack.json", pack), ("My Pack/.minecraft/options.txt", "x")]);
        let p = preview(http(), f.path().to_path_buf()).await.unwrap();
        assert!(p.supported);
        assert_eq!((p.name.as_str(), p.game_version.as_str(), p.loader), ("Old", "1.2.5", LoaderKind::Forge));
    }

    #[tokio::test]
    async fn rejects_unknown_zip() {
        let f = zip_with(&[("readme.txt", "hi")]);
        assert!(preview(http(), f.path().to_path_buf()).await.is_err());
    }
}
