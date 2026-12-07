//! Forge and NeoForge installation (`docs/03-integrations.md` §4.3–4.4).
//!
//! Original implementation of the **public installer format** (`install_profile.json` +
//! embedded `version.json` + bundled `maven/` artifacts + processors). No code was taken from
//! other launchers.
//!
//! Supported:
//! - Forge ≥ 1.13 and the late 1.12.2 builds (modern installer, `spec` 0/1, processors);
//! - Forge 1.6 – 1.12.2 (legacy installer: `install` + `versionInfo`, universal jar);
//! - NeoForge for 1.20.1 (`net.neoforged:forge`), 1.20.2+ (`net.neoforged:neoforge`) and the
//!   four-component scheme (`26.1.0.x`).
//!
//! Not handled here: Forge ≤ 1.5.2 is a jar mod ([`ForgeError::LegacyJarMod`]); the launch
//! pipeline installs it through [`crate::legacy`] instead.
//!
//! Legacy installer libraries that only existed as `.pack.xz` or on dead hosts are downloaded
//! from the verified replacements of `hermes_meta::library_corrections()`.
//!
//! Flow of [`ForgeInstaller::install`]:
//! 1. valid cache (`<data>/meta/{forge,neoforge}/installed/<game>/<maven>.json` plus a
//!    `.files.json` manifest whose files all exist with the recorded SHA-1) → returned as is;
//! 2. download the installer from the official Maven, verified against the published
//!    `.sha256`/`.sha1`;
//! 3. read it as untrusted input ([`archive`]): `install_profile.json`, `version.json`,
//!    `maven/**` (into `<data>/libraries`), client `data/` files (into a work dir);
//! 4. download every library of the install profile and of `version.json` (hash-verified);
//! 5. run the client processors through a [`ProcessorRunner`] (the sandboxed one in
//!    production), verifying the declared `outputs` SHA-1s. `installertools --task
//!    DOWNLOAD_MOJMAPS` is performed natively (it would need the network): the
//!    `client_mappings` of the vanilla version JSON are downloaded and SHA-1-verified;
//! 6. write the resulting version JSON (`inheritsFrom` = vanilla, locally produced libraries
//!    annotated with their SHA-1/size) and the file manifest.

mod archive;
mod error;
mod processors;
mod profile;

#[cfg(test)]
mod e2e;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hermes_core::{LoaderKind, LogLevel, ProgressSink, Stage};
use hermes_meta::library::resolve_library;
use hermes_meta::loaders::{forge_like_maven_version, installed_profile_path, neoforge_prefix};
use hermes_meta::version::{Artifact, LibraryDownloads};
use hermes_meta::{Library, MavenCoord, RuleContext, VersionJson};
use hermes_net::{DownloadSpec, Downloader, Hash, HttpClient, NetError};
use hermes_store::DataDirs;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

pub use error::{ForgeError, Result};
pub use processors::{
    ProcessorInvocation, ProcessorOutput, ProcessorRunner, SandboxedProcessorRunner,
    installer_sandbox_id,
};
pub use profile::{
    InstallProfile, LegacyInstall, LegacyLibrary, LegacyProfile, MAX_SUPPORTED_SPEC, ModernProfile,
    Processor, SidedData,
};

use archive::{Extracted, UntrustedZip, file_sha1, join_relative};
use processors::{maven_file, path_string, resolve_data_value, substitute};

/// Maven repositories (configurable for tests and mirrors). Bases end with `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeEndpoints {
    pub forge_maven: String,
    pub neoforge_maven: String,
    /// Default repository for legacy libraries without `url`.
    pub mojang_libraries: String,
}

impl Default for ForgeEndpoints {
    fn default() -> Self {
        Self {
            forge_maven: "https://maven.minecraftforge.net/".into(),
            neoforge_maven: "https://maven.neoforged.net/releases/".into(),
            mojang_libraries: "https://libraries.minecraft.net/".into(),
        }
    }
}

/// Which installer artifact a request maps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ForgeFlavor {
    /// `net.minecraftforge:forge`.
    Forge,
    /// `net.neoforged:forge` (NeoForge for 1.20.1).
    NeoForgeLegacy,
    /// `net.neoforged:neoforge` (1.20.2+, including `26.1.0.x`).
    NeoForge,
}

/// Installer jar location for a loader version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallerArtifact {
    pub flavor: ForgeFlavor,
    /// Exact Maven version (`1.20.1-47.3.0`, `21.1.77`).
    pub maven_version: String,
    /// `group:artifact:version:installer`.
    pub coord: String,
    pub url: String,
}

/// Maps a request to its installer artifact, rejecting combinations that cannot exist.
pub fn installer_artifact(
    kind: LoaderKind,
    game: &str,
    loader: &str,
    endpoints: &ForgeEndpoints,
) -> Result<InstallerArtifact> {
    let (flavor, group, artifact, base) = match kind {
        LoaderKind::Forge => {
            if is_jar_mod_era(game) {
                return Err(ForgeError::LegacyJarMod {
                    game: game.to_owned(),
                });
            }
            (
                ForgeFlavor::Forge,
                "net.minecraftforge",
                "forge",
                &endpoints.forge_maven,
            )
        }
        LoaderKind::NeoForge if neoforge_prefix(game).is_some() && !is_before_1_20(game) => (
            ForgeFlavor::NeoForge,
            "net.neoforged",
            "neoforge",
            &endpoints.neoforge_maven,
        ),
        LoaderKind::NeoForge if game == "1.20.1" => (
            ForgeFlavor::NeoForgeLegacy,
            "net.neoforged",
            "forge",
            &endpoints.neoforge_maven,
        ),
        LoaderKind::NeoForge => {
            return Err(ForgeError::UnsupportedGameVersion {
                kind,
                game: game.to_owned(),
            });
        }
        other => return Err(ForgeError::NotForgeLike(other)),
    };
    let maven_version = forge_like_maven_version(kind, game, loader);
    let coord = format!("{group}:{artifact}:{maven_version}:installer");
    let parsed = MavenCoord::parse(&coord)?;
    Ok(InstallerArtifact {
        flavor,
        url: format!("{}{}", with_slash(base), parsed.path()),
        maven_version,
        coord,
    })
}

/// `1.x` with `x < 20` (NeoForge starts at 1.20.1).
fn is_before_1_20(game: &str) -> bool {
    let mut parts = game.split('.');
    parts.next() == Some("1")
        && parts
            .next()
            .and_then(|m| m.parse::<u32>().ok())
            .is_some_and(|m| m < 20)
}

/// Forge ≤ 1.5.2 was distributed as a jar mod (no installer).
pub fn is_jar_mod_era(game: &str) -> bool {
    let nums: Vec<Option<u32>> = game.split('.').map(|p| p.parse().ok()).collect();
    match nums.as_slice() {
        [Some(1), Some(minor)] => *minor <= 5,
        [Some(1), Some(minor), Some(patch)] => *minor < 5 || (*minor == 5 && *patch <= 2),
        _ => false,
    }
}

/// What to install.
#[derive(Debug, Clone)]
pub struct ForgeInstallRequest {
    /// [`LoaderKind::Forge`] or [`LoaderKind::NeoForge`].
    pub kind: LoaderKind,
    pub game_version: String,
    /// Short (`47.3.0`) or full Maven version (`1.20.1-47.3.0`; required for old Forge builds
    /// with a branch suffix such as `1.7.10-10.13.4.1614-1.7.10`).
    pub loader_version: String,
    /// Vanilla version JSON of `game_version` (unmerged), for the client jar and mappings.
    pub vanilla: VersionJson,
    /// Vanilla client jar (`{MINECRAFT_JAR}`). Downloaded (SHA-1-verified) if missing.
    pub minecraft_jar: PathBuf,
    /// Java executable used for processors (the runtime selected for the game version).
    pub java: PathBuf,
}

/// Why a file is part of an installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileOrigin {
    /// Extracted from the installer (`maven/**` or the legacy universal jar).
    Bundled,
    /// Downloaded from a Maven repository.
    Downloaded,
    /// Produced by a processor (or the native `DOWNLOAD_MOJMAPS`).
    Processor,
}

/// A file the installed loader needs at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProducedFile {
    /// Relative to the data root, with `/` (`libraries/net/minecraftforge/...`).
    pub path: String,
    pub sha1: String,
    pub size: u64,
    pub origin: FileOrigin,
}

/// Result of an installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledLoader {
    pub kind: LoaderKind,
    pub flavor: ForgeFlavor,
    pub game_version: String,
    pub maven_version: String,
    /// Loader profile (`inheritsFrom` = vanilla). Merge it with
    /// `hermes_meta::MetaClient::resolve` / `merge_inherited`.
    pub version: VersionJson,
    pub files: Vec<ProducedFile>,
    /// `true` when the cached installation was reused (nothing was downloaded or run).
    pub from_cache: bool,
    /// Where the profile is cached (also read by `MetaClient::loader_profile`).
    pub profile_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FilesManifest {
    format: u32,
    flavor: ForgeFlavor,
    game_version: String,
    maven_version: String,
    files: Vec<ProducedFile>,
}

const MANIFEST_FORMAT: u32 = 1;

/// Installs Forge/NeoForge. Cheap to clone pieces are held by value.
pub struct ForgeInstaller {
    http: HttpClient,
    downloader: Downloader,
    dirs: DataDirs,
    endpoints: ForgeEndpoints,
    runner: Arc<dyn ProcessorRunner>,
}

impl ForgeInstaller {
    /// `runner`: normally [`SandboxedProcessorRunner::default()`].
    pub fn new(http: HttpClient, dirs: DataDirs, runner: Arc<dyn ProcessorRunner>) -> Self {
        Self {
            downloader: Downloader::new(http.clone(), 8),
            http,
            dirs,
            endpoints: ForgeEndpoints::default(),
            runner,
        }
    }

    pub fn with_endpoints(mut self, endpoints: ForgeEndpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    pub fn with_downloader(mut self, downloader: Downloader) -> Self {
        self.downloader = downloader;
        self
    }

    /// Previously completed installation, if its profile and every recorded file are intact.
    pub async fn cached(
        &self,
        kind: LoaderKind,
        game: &str,
        loader: &str,
    ) -> Result<Option<InstalledLoader>> {
        let artifact = installer_artifact(kind, game, loader, &self.endpoints)?;
        let profile_path =
            installed_profile_path(&self.dirs.meta(), kind, game, &artifact.maven_version)?;
        Ok(self.load_cached(kind, game, &profile_path).await)
    }

    /// Installs (or reuses) the loader. See the module docs for the steps.
    pub async fn install(
        &self,
        req: &ForgeInstallRequest,
        progress: Arc<dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Result<InstalledLoader> {
        let game = req.game_version.as_str();
        let artifact = installer_artifact(req.kind, game, &req.loader_version, &self.endpoints)?;
        let profile_path =
            installed_profile_path(&self.dirs.meta(), req.kind, game, &artifact.maven_version)?;
        if let Some(cached) = self.load_cached(req.kind, game, &profile_path).await {
            tracing::info!(loader = %req.kind, version = %artifact.maven_version, "loader already installed; skipping");
            return Ok(cached);
        }
        progress.stage(Stage::InstallingLoader);
        progress.log(
            LogLevel::Info,
            &format!("installing {} {}", req.kind, artifact.maven_version),
        );

        let source = source_dir(req.kind);
        let base = self.dirs.meta().join(source);
        let (installer_path, artifact) = self.fetch_installer(req, artifact, &base, cancel).await?;

        let work_parent = base.join("work");
        create_dir_all(&work_parent).await?;
        let work = tempfile::Builder::new()
            .prefix("install-")
            .tempdir_in(&work_parent)
            .map_err(|e| ForgeError::io(&work_parent, e))?;

        let libraries = self.dirs.libraries();
        let staged = {
            let (installer, libraries, work) = (
                installer_path.clone(),
                libraries.clone(),
                work.path().to_owned(),
            );
            blocking(move || stage_installer(&installer, &libraries, &work)).await?
        };
        if cancel.is_cancelled() {
            return Err(ForgeError::Cancelled);
        }

        let ctx = Ctx {
            req,
            progress: progress.as_ref(),
            cancel,
            libraries: &libraries,
            installer: &installer_path,
            work: work.path(),
        };
        let (version, files) = match staged.profile {
            InstallProfile::Modern(profile) => {
                self.finish_modern(&ctx, &profile, staged.version, staged.bundled, &progress)
                    .await?
            }
            InstallProfile::Legacy(profile) => {
                self.finish_legacy(&ctx, &profile, staged.bundled, &progress)
                    .await?
            }
        };

        let manifest = FilesManifest {
            format: MANIFEST_FORMAT,
            flavor: artifact.flavor,
            game_version: game.to_owned(),
            maven_version: artifact.maven_version.clone(),
            files: files.clone(),
        };
        write_json(&manifest_path(&profile_path), &manifest).await?;
        write_json(&profile_path, &version).await?;
        if let Err(e) = work.close() {
            tracing::warn!(error = %e, "could not remove the installer work directory");
        }
        progress.log(
            LogLevel::Info,
            &format!("installed {} {}", req.kind, artifact.maven_version),
        );
        Ok(InstalledLoader {
            kind: req.kind,
            flavor: artifact.flavor,
            game_version: game.to_owned(),
            maven_version: artifact.maven_version,
            version,
            files,
            from_cache: false,
            profile_path,
        })
    }

    // ------------------------------------------------------------------ cache

    async fn load_cached(
        &self,
        kind: LoaderKind,
        game: &str,
        profile_path: &Path,
    ) -> Option<InstalledLoader> {
        let profile = tokio::fs::read(profile_path).await.ok()?;
        let manifest = tokio::fs::read(manifest_path(profile_path)).await.ok()?;
        let version = VersionJson::parse(&profile).ok()?;
        let manifest: FilesManifest = serde_json::from_slice(&manifest).ok()?;
        // The path is keyed by the requested version; `manifest.maven_version` may carry the
        // branch suffix found by `fetch_installer`.
        if manifest.format != MANIFEST_FORMAT || manifest.game_version != game {
            return None;
        }
        let root = self.dirs.root.clone();
        let files = manifest.files.clone();
        let intact = blocking(move || {
            for f in &files {
                let path = join_relative(&root, &f.path)?;
                match file_sha1(&path)? {
                    Some((sha1, size)) if size == f.size && sha1.eq_ignore_ascii_case(&f.sha1) => {}
                    _ => {
                        tracing::info!(file = %f.path, "installed loader file missing or modified");
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        })
        .await
        .unwrap_or(false);
        intact.then(|| InstalledLoader {
            kind,
            flavor: manifest.flavor,
            game_version: game.to_owned(),
            maven_version: manifest.maven_version,
            version,
            files: manifest.files,
            from_cache: true,
            profile_path: profile_path.to_owned(),
        })
    }

    // -------------------------------------------------------------- installer

    /// Downloads the installer jar (verified against the published checksum).
    /// Old Forge builds carry a branch suffix (`1.7.10-10.13.4.1614-1.7.10`): on 404 the
    /// suffixed version is tried too.
    async fn fetch_installer(
        &self,
        req: &ForgeInstallRequest,
        artifact: InstallerArtifact,
        base: &Path,
        cancel: &CancellationToken,
    ) -> Result<(PathBuf, InstallerArtifact)> {
        let mut candidates = vec![artifact.clone()];
        if artifact.flavor == ForgeFlavor::Forge
            && !artifact
                .maven_version
                .ends_with(&format!("-{}", req.game_version))
        {
            let suffixed = format!("{}-{}", artifact.maven_version, req.game_version);
            candidates.push(installer_artifact(
                req.kind,
                &req.game_version,
                &suffixed,
                &self.endpoints,
            )?);
        }
        for candidate in candidates {
            let coord = MavenCoord::parse(&candidate.coord)?;
            let file_name = coord
                .path()
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            let dest = join_relative(&base.join("installers"), &file_name)?;
            let hash = match self.published_hash(&candidate.url, true).await {
                Ok(h) => h,
                Err(NetError::Status { status: 404, .. }) => None,
                Err(e) => return Err(e.into()),
            };
            if hash.is_none() {
                tracing::warn!(url = %candidate.url, "installer has no published checksum");
            }
            let spec = DownloadSpec {
                url: candidate.url.clone(),
                dest: dest.clone(),
                hash,
                size: None,
            };
            match self.downloader.download(&spec, cancel).await {
                Ok(()) => return Ok((dest, candidate)),
                Err(NetError::Status { status: 404, .. }) => continue,
                Err(NetError::Cancelled) => return Err(ForgeError::Cancelled),
                Err(e) => return Err(e.into()),
            }
        }
        Err(ForgeError::InstallerNotFound {
            kind: req.kind,
            version: artifact.maven_version,
        })
    }

    /// `<url>.sha256` (if `prefer_sha256`) or `<url>.sha1`, as published by the Maven
    /// repository. `Ok(None)` when neither exists.
    async fn published_hash(
        &self,
        url: &str,
        prefer_sha256: bool,
    ) -> std::result::Result<Option<Hash>, NetError> {
        let mut kinds: Vec<(&str, usize)> = Vec::new();
        if prefer_sha256 {
            kinds.push(("sha256", 64));
        }
        kinds.push(("sha1", 40));
        for (ext, len) in kinds {
            match self.http.get_bytes(&format!("{url}.{ext}")).await {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    let token = text.split_whitespace().next().unwrap_or("");
                    if token.len() == len && token.bytes().all(|b| b.is_ascii_hexdigit()) {
                        let hex = token.to_ascii_lowercase();
                        return Ok(Some(if len == 64 {
                            Hash::Sha256(hex)
                        } else {
                            Hash::Sha1(hex)
                        }));
                    }
                    tracing::warn!(url, ext, "malformed published checksum ignored");
                }
                Err(NetError::Status { status: 404, .. }) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }

    // ----------------------------------------------------------------- modern

    async fn finish_modern(
        &self,
        ctx: &Ctx<'_>,
        profile: &ModernProfile,
        version: Option<VersionJson>,
        bundled: Vec<(PathBuf, Extracted)>,
        progress: &Arc<dyn ProgressSink>,
    ) -> Result<(VersionJson, Vec<ProducedFile>)> {
        let req = ctx.req;
        if profile.minecraft != req.game_version {
            return Err(ForgeError::invalid(
                "install_profile.json",
                format!(
                    "installer targets Minecraft {}, expected {}",
                    profile.minecraft, req.game_version
                ),
            ));
        }
        let mut version =
            version.ok_or_else(|| ForgeError::invalid("version.json", "missing from installer"))?;
        let rules = RuleContext::current();

        // 1. Libraries of the install profile (processor tools) and of the version JSON.
        let mut specs = Vec::new();
        let mut local: Vec<(String, PathBuf, Option<String>)> = Vec::new();
        let mut seen = BTreeSet::new();
        let version_libs: BTreeSet<String> =
            version.libraries.iter().map(|l| l.name.clone()).collect();
        let mut runtime_paths: BTreeSet<PathBuf> = BTreeSet::new();
        for (lib, runtime) in profile
            .libraries
            .iter()
            .map(|l| (l, version_libs.contains(&l.name)))
            .chain(version.libraries.iter().map(|l| (l, true)))
        {
            if !lib.is_allowed(&rules) {
                continue;
            }
            for r in resolve_library(lib, &rules)? {
                let dest = join_relative(ctx.libraries, &r.path)?;
                if runtime {
                    runtime_paths.insert(dest.clone());
                }
                if !seen.insert(dest.clone()) {
                    continue;
                }
                match r.url {
                    Some(url) => specs.push(self.library_spec(url, dest, r.sha1, r.size).await?),
                    None => local.push((r.name, dest, r.sha1)),
                }
            }
        }
        progress.stage(Stage::DownloadingLibraries);
        self.download_all(specs, progress.clone(), ctx.cancel)
            .await?;

        // 2. Vanilla client jar.
        self.ensure_minecraft_jar(req, ctx.cancel).await?;

        // 3. Processors.
        progress.stage(Stage::InstallingLoader);
        let data = build_data(profile, ctx)?;
        let mut produced: BTreeSet<PathBuf> = BTreeSet::new();
        let client: Vec<(usize, &Processor)> = profile
            .processors
            .iter()
            .enumerate()
            .filter(|(_, p)| p.runs_on_client())
            .collect();
        let total = u32::try_from(client.len()).unwrap_or(u32::MAX);
        for (n, (index, processor)) in client.into_iter().enumerate() {
            if ctx.cancel.is_cancelled() {
                return Err(ForgeError::Cancelled);
            }
            progress.items(u32::try_from(n).unwrap_or(u32::MAX), total);
            let outputs = self.run_processor(ctx, index, processor, &data).await?;
            produced.extend(outputs);
        }
        progress.items(total, total);

        // 4. Locally provided libraries must exist now (bundled or produced).
        let mut hashes: BTreeMap<PathBuf, (String, u64)> = BTreeMap::new();
        for (name, path, declared) in &local {
            let p = path.clone();
            match blocking(move || file_sha1(&p)).await? {
                Some((sha1, size)) => {
                    if let Some(expected) = declared.as_deref().filter(|d| !d.trim().is_empty())
                        && !expected.eq_ignore_ascii_case(&sha1)
                    {
                        return Err(ForgeError::HashMismatch {
                            what: name.clone(),
                            expected: expected.to_owned(),
                            actual: sha1,
                        });
                    }
                    hashes.insert(path.clone(), (sha1, size));
                }
                None => return Err(ForgeError::MissingLibrary(name.clone())),
            }
        }

        // 5. Final profile.
        if version.inherits_from.is_none() {
            version.inherits_from = Some(req.game_version.clone());
        }
        annotate_local_libraries(&mut version, ctx.libraries, &hashes, &rules);

        // 6. Files the runtime needs: runtime libraries, bundled artifacts, processor outputs.
        let bundled_paths: BTreeSet<PathBuf> = bundled.iter().map(|(p, _)| p.clone()).collect();
        let mut wanted: BTreeMap<PathBuf, FileOrigin> = BTreeMap::new();
        for p in &runtime_paths {
            let origin = if bundled_paths.contains(p) {
                FileOrigin::Bundled
            } else if hashes.contains_key(p) {
                FileOrigin::Processor
            } else {
                FileOrigin::Downloaded
            };
            wanted.insert(p.clone(), origin);
        }
        for p in bundled_paths {
            wanted.entry(p).or_insert(FileOrigin::Bundled);
        }
        for p in produced {
            wanted.entry(p).or_insert(FileOrigin::Processor);
        }
        let files = self.describe_files(wanted).await?;
        Ok((version, files))
    }

    /// Runs (or skips) one client processor; returns its declared output paths.
    async fn run_processor(
        &self,
        ctx: &Ctx<'_>,
        index: usize,
        processor: &Processor,
        data: &BTreeMap<String, String>,
    ) -> Result<Vec<PathBuf>> {
        let libraries = ctx.libraries;
        let mut outputs: Vec<(PathBuf, String)> = Vec::new();
        for (k, v) in &processor.outputs {
            let path = PathBuf::from(substitute(k, data, libraries)?);
            let sha1 = substitute(v, data, libraries)?;
            outputs.push((path, sha1.to_ascii_lowercase()));
        }
        if !outputs.is_empty() && outputs_match(&outputs).await? {
            tracing::info!(processor = %processor.jar, index, "processor outputs already valid; skipped");
            return Ok(outputs.into_iter().map(|(p, _)| p).collect());
        }

        if processor.task() == Some("DOWNLOAD_MOJMAPS") {
            let path = self.download_mojmaps(ctx, processor, data).await?;
            let mut out: Vec<PathBuf> = outputs.into_iter().map(|(p, _)| p).collect();
            out.push(path);
            return Ok(out);
        }

        let jar = maven_file(libraries, &processor.jar)?;
        let main_class = {
            let jar = jar.clone();
            blocking(move || archive::jar_main_class(&jar)).await?
        }
        .ok_or_else(|| ForgeError::NoMainClass(processor.jar.clone()))?;
        let mut classpath = vec![jar];
        for c in &processor.classpath {
            classpath.push(maven_file(libraries, c)?);
        }
        let mut args = Vec::with_capacity(processor.args.len());
        for a in &processor.args {
            args.push(substitute(a, data, libraries)?);
        }

        // Grants: everything readable that the processor may need; writable only the work dir
        // and the folders of outputs (declared, or path arguments that do not exist yet).
        let mut read_write: BTreeSet<PathBuf> = BTreeSet::new();
        read_write.insert(ctx.work.to_owned());
        let mut candidates: Vec<PathBuf> = outputs.iter().map(|(p, _)| p.clone()).collect();
        for a in &args {
            let p = Path::new(a);
            if p.is_absolute()
                && (p.starts_with(libraries) || p.starts_with(ctx.work))
                && !p.exists()
            {
                candidates.push(p.to_owned());
            }
        }
        for p in candidates {
            if !(p.starts_with(libraries) || p.starts_with(ctx.work)) {
                return Err(ForgeError::UnsafePath(path_string(&p)));
            }
            if let Some(parent) = p.parent() {
                create_dir_all(parent).await?;
                read_write.insert(parent.to_owned());
            }
        }
        let mut read_only = vec![libraries.to_owned()];
        for p in [ctx.installer, ctx.req.minecraft_jar.as_path()] {
            if let Some(parent) = p.parent() {
                read_only.push(parent.to_owned());
            }
        }
        let invocation = ProcessorInvocation {
            index,
            jar: processor.jar.clone(),
            java: ctx.req.java.clone(),
            main_class,
            classpath,
            args,
            work_dir: ctx.work.to_owned(),
            read_only,
            read_write: read_write.into_iter().collect(),
        };
        ctx.progress.log(
            LogLevel::Info,
            &format!("running processor {}", processor.jar),
        );
        let started = std::time::Instant::now();
        let output = self.runner.run(&invocation, ctx.cancel).await?;
        tracing::info!(processor = %processor.jar, index, code = output.exit_code, elapsed = ?started.elapsed(), "processor finished");
        if output.exit_code != 0 {
            return Err(ForgeError::ProcessorFailed {
                index,
                jar: processor.jar.clone(),
                code: Some(output.exit_code),
                detail: processors::tail(&output.log_tail, 4000),
            });
        }
        for (path, expected) in &outputs {
            let p = path.clone();
            let actual = blocking(move || file_sha1(&p)).await?;
            let actual = actual.map(|(h, _)| h).unwrap_or_else(|| "missing".into());
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(ForgeError::ProcessorOutputMismatch {
                    jar: processor.jar.clone(),
                    path: path.clone(),
                    expected: expected.clone(),
                    actual,
                });
            }
        }
        Ok(outputs.into_iter().map(|(p, _)| p).collect())
    }

    /// Native `installertools --task DOWNLOAD_MOJMAPS`: the official Mojang mappings of the
    /// vanilla version JSON, SHA-1-verified (the processor itself would need the network).
    async fn download_mojmaps(
        &self,
        ctx: &Ctx<'_>,
        processor: &Processor,
        data: &BTreeMap<String, String>,
    ) -> Result<PathBuf> {
        let side = match processor.arg_after("--side") {
            Some(s) => substitute(s, data, ctx.libraries)?,
            None => "client".to_owned(),
        };
        let output = processor.arg_after("--output").ok_or_else(|| {
            ForgeError::invalid(&processor.jar, "DOWNLOAD_MOJMAPS without --output")
        })?;
        let output = PathBuf::from(substitute(output, data, ctx.libraries)?);
        if !(output.starts_with(ctx.libraries) || output.starts_with(ctx.work)) {
            return Err(ForgeError::UnsafePath(path_string(&output)));
        }
        let key = format!("{side}_mappings");
        let download = ctx.req.vanilla.downloads.get(&key).ok_or_else(|| {
            ForgeError::invalid(
                format!("version JSON {}", ctx.req.vanilla.id),
                format!("no {key} download"),
            )
        })?;
        let spec = DownloadSpec {
            url: download.url.clone(),
            dest: output.clone(),
            hash: download.sha1.clone().map(Hash::Sha1),
            size: download.size,
        };
        ctx.progress.log(
            LogLevel::Info,
            "downloading official mappings (DOWNLOAD_MOJMAPS)",
        );
        self.downloader
            .download(&spec, ctx.cancel)
            .await
            .map_err(net_err)?;
        Ok(output)
    }

    // ----------------------------------------------------------------- legacy

    async fn finish_legacy(
        &self,
        ctx: &Ctx<'_>,
        profile: &LegacyProfile,
        bundled: Vec<(PathBuf, Extracted)>,
        progress: &Arc<dyn ProgressSink>,
    ) -> Result<(VersionJson, Vec<ProducedFile>)> {
        let req = ctx.req;
        if let Some(mc) = &profile.install.minecraft
            && mc != &req.game_version
        {
            return Err(ForgeError::invalid(
                "install_profile.json",
                format!(
                    "installer targets Minecraft {mc}, expected {}",
                    req.game_version
                ),
            ));
        }
        let mut version = profile.version_info.clone();
        let legacy = profile.legacy_libraries();
        let vanilla_names: BTreeSet<&str> = req
            .vanilla
            .libraries
            .iter()
            .map(|l| l.name.as_str())
            .collect();
        let universal = MavenCoord::parse(&profile.install.path)?;

        let mut kept: Vec<Library> = Vec::new();
        let mut specs = Vec::new();
        let mut wanted: BTreeMap<PathBuf, FileOrigin> = BTreeMap::new();
        for (bundled_path, _) in &bundled {
            wanted.insert(bundled_path.clone(), FileOrigin::Bundled);
        }
        for (i, mut lib) in std::mem::take(&mut version.libraries)
            .into_iter()
            .enumerate()
        {
            let extra = legacy.get(i).filter(|l| l.name == lib.name);
            if lib.natives.is_some() {
                // Classic natives: same entries as vanilla; resolved by the launch pipeline.
                kept.push(lib);
                continue;
            }
            if vanilla_names.contains(lib.name.as_str()) {
                // Identical to a vanilla library: the parent provides it (with hashes).
                continue;
            }
            let coord = MavenCoord::parse(&lib.name)?;
            let rel = coord.path();
            let dest = join_relative(ctx.libraries, &rel)?;
            if coord.group == universal.group
                && coord.artifact == universal.artifact
                && coord.version == universal.version
            {
                let (_, x) = bundled
                    .first()
                    .ok_or_else(|| ForgeError::invalid("installer", "missing universal jar"))?;
                lib.url = None;
                lib.downloads = Some(LibraryDownloads {
                    artifact: Some(Artifact {
                        path: Some(rel),
                        sha1: Some(x.sha1.clone()),
                        size: Some(x.size),
                        url: String::new(),
                    }),
                    classifiers: None,
                });
                kept.push(lib);
                continue;
            }
            let base = self.legacy_repository(lib.url.as_deref());
            let mut url = format!("{base}{rel}");
            let mut checksums: Vec<String> = extra
                .map(|e| {
                    e.checksums
                        .iter()
                        .filter(|c| c.len() == 40 && c.bytes().all(|b| b.is_ascii_hexdigit()))
                        .map(|c| c.to_ascii_lowercase())
                        .collect()
                })
                .unwrap_or_default();
            // Verified replacement for dead/`.pack.xz`-only artifacts (hermes-meta corrections),
            // used only when it is one of the hashes the installer accepts.
            let mut size = None;
            if let Some(c) = hermes_meta::library_corrections().find(&lib.name)
                && (checksums.is_empty() || checksums.contains(&c.sha1))
            {
                url = c.url.clone();
                checksums = vec![c.sha1.clone()];
                size = Some(c.size);
            }
            let declared = (checksums.len() == 1).then(|| checksums[0].clone());
            lib.sha1 = declared.clone();
            lib.size = size;
            let mut spec = self.library_spec(url, dest.clone(), declared, size).await?;
            if checksums.len() > 1 {
                // Several accepted hashes: verify after download.
                spec.hash = None;
            }
            specs.push((spec, checksums));
            wanted.insert(dest, FileOrigin::Downloaded);
            lib.url = Some(base);
            kept.push(lib);
        }
        version.libraries = kept;
        if version.inherits_from.is_none() {
            version.inherits_from = Some(req.game_version.clone());
        }
        if version.jar.is_none() {
            version.jar = Some(req.game_version.clone());
        }

        progress.stage(Stage::DownloadingLibraries);
        let multi: Vec<(PathBuf, Vec<String>)> = specs
            .iter()
            .filter(|(_, c)| c.len() > 1)
            .map(|(s, c)| (s.dest.clone(), c.clone()))
            .collect();
        self.download_all(
            specs.into_iter().map(|(s, _)| s).collect(),
            progress.clone(),
            ctx.cancel,
        )
        .await?;
        for (path, accepted) in multi {
            let p = path.clone();
            let actual = blocking(move || file_sha1(&p))
                .await?
                .map(|(h, _)| h)
                .unwrap_or_default();
            if !accepted.iter().any(|a| a.eq_ignore_ascii_case(&actual)) {
                let _ = tokio::fs::remove_file(&path).await;
                return Err(ForgeError::HashMismatch {
                    what: path_string(&path),
                    expected: accepted.join(","),
                    actual,
                });
            }
        }
        let files = self.describe_files(wanted).await?;
        Ok((version, files))
    }

    /// Repository base for a legacy library (`url` of the entry; the dead
    /// `files.minecraftforge.net/maven` is redirected to the current Forge Maven).
    fn legacy_repository(&self, url: Option<&str>) -> String {
        match url.map(str::trim).filter(|u| !u.is_empty()) {
            None => with_slash(&self.endpoints.mojang_libraries),
            Some(u) => {
                let u = with_slash(u);
                let lower = u.to_ascii_lowercase();
                if lower.contains("files.minecraftforge.net/maven/")
                    || lower.contains("maven.minecraftforge.net/")
                {
                    with_slash(&self.endpoints.forge_maven)
                } else {
                    u
                }
            }
        }
    }

    // ---------------------------------------------------------------- helpers

    /// Download spec for a library; without a declared SHA-1, the Maven `.sha1` is used when
    /// published (and the file is not already present).
    async fn library_spec(
        &self,
        url: String,
        dest: PathBuf,
        sha1: Option<String>,
        size: Option<u64>,
    ) -> Result<DownloadSpec> {
        let hash = match sha1.filter(|s| !s.trim().is_empty()) {
            Some(s) => Some(Hash::Sha1(s.to_ascii_lowercase())),
            None if dest.is_file() => None,
            None => self.published_hash(&url, false).await.map_err(net_err)?,
        };
        Ok(DownloadSpec {
            url,
            dest,
            hash,
            size,
        })
    }

    async fn download_all(
        &self,
        specs: Vec<DownloadSpec>,
        progress: Arc<dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        // Without a hash the downloader cannot tell an existing file is complete; keep it.
        let specs: Vec<DownloadSpec> = specs
            .into_iter()
            .filter(|s| s.hash.is_some() || !s.dest.is_file())
            .collect();
        if specs.is_empty() {
            return Ok(());
        }
        // Each file is downloaded on its own task (the downloader bounds the parallelism).
        // Not `Downloader::download_all`: its future trips rustc's higher-ranked `Send`
        // inference once boxed behind `async_trait` ("FnOnce is not general enough").
        let total = u32::try_from(specs.len()).unwrap_or(u32::MAX);
        progress.items(0, total);
        let child = cancel.child_token();
        let mut set = tokio::task::JoinSet::new();
        for spec in specs {
            let (downloader, cancel) = (self.downloader.clone(), child.clone());
            set.spawn(async move { downloader.download(&spec, &cancel).await });
        }
        let mut done = 0u32;
        let mut first_err: Option<ForgeError> = None;
        while let Some(joined) = set.join_next().await {
            let result = joined
                .map_err(|e| ForgeError::io(PathBuf::new(), std::io::Error::other(e)))
                .and_then(|r| r.map_err(net_err));
            match result {
                Ok(()) => {
                    done += 1;
                    progress.items(done, total);
                }
                Err(e) => {
                    if first_err.is_none() {
                        child.cancel();
                        first_err = Some(e);
                    }
                }
            }
        }
        match first_err {
            // A sibling's cancellation is not the root cause.
            Some(ForgeError::Cancelled) if !cancel.is_cancelled() => Err(ForgeError::Cancelled),
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    async fn ensure_minecraft_jar(
        &self,
        req: &ForgeInstallRequest,
        cancel: &CancellationToken,
    ) -> Result<()> {
        match req.vanilla.client_download() {
            Some(d) => {
                let spec = DownloadSpec {
                    url: d.url.clone(),
                    dest: req.minecraft_jar.clone(),
                    hash: d.sha1.clone().map(Hash::Sha1),
                    size: d.size,
                };
                if spec.hash.is_none() && spec.dest.is_file() {
                    return Ok(());
                }
                self.downloader
                    .download(&spec, cancel)
                    .await
                    .map_err(net_err)
            }
            None if req.minecraft_jar.is_file() => Ok(()),
            None => Err(ForgeError::invalid(
                format!("version JSON {}", req.vanilla.id),
                "no client download and the Minecraft jar is missing",
            )),
        }
    }

    async fn describe_files(
        &self,
        wanted: BTreeMap<PathBuf, FileOrigin>,
    ) -> Result<Vec<ProducedFile>> {
        let root = self.dirs.root.clone();
        blocking(move || {
            let mut out = Vec::with_capacity(wanted.len());
            for (path, origin) in wanted {
                let Some((sha1, size)) = file_sha1(&path)? else {
                    return Err(ForgeError::MissingLibrary(path_string(&path)));
                };
                let rel = path
                    .strip_prefix(&root)
                    .map_err(|_| ForgeError::UnsafePath(path_string(&path)))?;
                let rel = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push(ProducedFile {
                    path: rel,
                    sha1,
                    size,
                    origin,
                });
            }
            Ok(out)
        })
        .await
    }
}

/// Shared state of one installation.
struct Ctx<'a> {
    req: &'a ForgeInstallRequest,
    progress: &'a dyn ProgressSink,
    cancel: &'a CancellationToken,
    libraries: &'a Path,
    installer: &'a Path,
    work: &'a Path,
}

/// Everything read from the installer jar.
struct Staged {
    profile: InstallProfile,
    version: Option<VersionJson>,
    /// Files extracted into `libraries/` (bundled `maven/**`, legacy universal jar).
    bundled: Vec<(PathBuf, Extracted)>,
}

/// Reads the installer (blocking): profile, version JSON, bundled artifacts, client data files.
fn stage_installer(installer: &Path, libraries: &Path, work: &Path) -> Result<Staged> {
    let mut zip = UntrustedZip::open(installer)?;
    let names = zip.file_names()?;
    let profile_bytes = zip
        .read("install_profile.json", archive::MAX_JSON_BYTES)?
        .ok_or_else(|| ForgeError::invalid("installer", "missing install_profile.json"))?;
    let profile = InstallProfile::parse(&profile_bytes)?;
    let mut bundled = Vec::new();
    let version = match &profile {
        InstallProfile::Modern(p) => {
            let bytes = zip
                .read(&p.json, archive::MAX_JSON_BYTES)?
                .ok_or_else(|| ForgeError::invalid("installer", format!("missing {}", p.json)))?;
            let version = VersionJson::parse(&bytes)?;
            for name in names.iter().filter(|n| n.starts_with("maven/")) {
                let rel = &name["maven/".len()..];
                let dest = join_relative(libraries, rel)?;
                if let Some(x) = zip.extract(name, &dest)? {
                    bundled.push((dest, x));
                }
            }
            for value in p.data.values().filter_map(|d| d.client.as_deref()) {
                if let Some(rel) = value.strip_prefix('/') {
                    let dest = join_relative(work, rel)?;
                    if zip.extract(rel, &dest)?.is_none() {
                        return Err(ForgeError::invalid(
                            "installer",
                            format!("missing data file {value}"),
                        ));
                    }
                }
            }
            Some(version)
        }
        InstallProfile::Legacy(p) => {
            let coord = MavenCoord::parse(&p.install.path)?;
            let dest = join_relative(libraries, &coord.path())?;
            let x = zip.extract(&p.install.file_path, &dest)?.ok_or_else(|| {
                ForgeError::invalid("installer", format!("missing {}", p.install.file_path))
            })?;
            bundled.push((dest, x));
            None
        }
    };
    tracing::debug!(installer = %zip.path().display(), bundled = bundled.len(), "installer staged");
    Ok(Staged {
        profile,
        version,
        bundled,
    })
}

/// `{KEY}` values for processors: client `data` entries plus the built-ins.
fn build_data(profile: &ModernProfile, ctx: &Ctx<'_>) -> Result<BTreeMap<String, String>> {
    let mut data = BTreeMap::new();
    for (key, value) in &profile.data {
        if let Some(v) = &value.client {
            data.insert(key.clone(), resolve_data_value(v, ctx.libraries, ctx.work)?);
        }
    }
    let root = ctx
        .libraries
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| ctx.libraries.to_owned());
    for (k, v) in [
        ("SIDE", "client".to_owned()),
        ("MINECRAFT_JAR", path_string(&ctx.req.minecraft_jar)),
        ("MINECRAFT_VERSION", ctx.req.game_version.clone()),
        ("ROOT", path_string(&root)),
        ("INSTALLER", path_string(ctx.installer)),
        ("LIBRARY_DIR", path_string(ctx.libraries)),
    ] {
        data.insert(k.to_owned(), v);
    }
    Ok(data)
}

/// Fills SHA-1/size of locally produced libraries (no URL) so the launch pipeline can verify
/// them without trying to download.
fn annotate_local_libraries(
    version: &mut VersionJson,
    libraries: &Path,
    hashes: &BTreeMap<PathBuf, (String, u64)>,
    rules: &RuleContext,
) {
    for lib in &mut version.libraries {
        let Ok(resolved) = resolve_library(lib, rules) else {
            continue;
        };
        let Some(r) = resolved.first() else { continue };
        if r.url.is_some() || lib.natives.is_some() {
            continue;
        }
        let Ok(path) = join_relative(libraries, &r.path) else {
            continue;
        };
        let Some((sha1, size)) = hashes.get(&path) else {
            continue;
        };
        let downloads = lib.downloads.get_or_insert_with(LibraryDownloads::default);
        let artifact = downloads.artifact.get_or_insert_with(Artifact::default);
        artifact.path = Some(r.path.clone());
        artifact.sha1 = Some(sha1.clone());
        artifact.size = Some(*size);
    }
}

async fn outputs_match(outputs: &[(PathBuf, String)]) -> Result<bool> {
    let outputs = outputs.to_vec();
    blocking(move || {
        for (path, expected) in &outputs {
            match file_sha1(path)? {
                Some((h, _)) if h.eq_ignore_ascii_case(expected) => {}
                _ => return Ok(false),
            }
        }
        Ok(true)
    })
    .await
}

fn source_dir(kind: LoaderKind) -> &'static str {
    if kind == LoaderKind::NeoForge {
        "neoforge"
    } else {
        "forge"
    }
}

fn manifest_path(profile_path: &Path) -> PathBuf {
    profile_path.with_extension("files.json")
}

fn with_slash(base: &str) -> String {
    if base.ends_with('/') {
        base.to_owned()
    } else {
        format!("{base}/")
    }
}

fn net_err(e: NetError) -> ForgeError {
    match e {
        NetError::Cancelled => ForgeError::Cancelled,
        other => ForgeError::Net(other),
    }
}

async fn create_dir_all(path: &Path) -> Result<()> {
    tokio::fs::create_dir_all(path)
        .await
        .map_err(|e| ForgeError::io(path, e))
}

async fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| ForgeError::io(path, std::io::Error::other(e)))?;
    let owned = path.to_owned();
    blocking(move || {
        hermes_store::write_atomic(&owned, &bytes)
            .map_err(|e| ForgeError::io(&owned, std::io::Error::other(e)))
    })
    .await
}

async fn blocking<T, F>(f: F) -> Result<T>
where
    F: FnOnce() -> Result<T> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ForgeError::io(PathBuf::new(), std::io::Error::other(e)))?
}
