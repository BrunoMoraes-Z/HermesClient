//! Managed Java runtimes: download from the Mojang runtime manifest, with Eclipse Adoptium
//! (Temurin) as fallback, or from the distribution the user picks (Temurin, Azul Zulu). Installed under `<data>/java/<vendor>-<major>-<os>-<arch>/`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use futures::StreamExt;
use hermes_core::{LogLevel, ProgressSink, Stage};
use hermes_net::{DownloadSpec, Downloader, Hash, HttpClient, NetError};
use serde::{Deserialize, Serialize};
use sha1::Digest;
use tokio_util::sync::CancellationToken;

use crate::extract::{
    ExtractLimits, create_symlinks, extract_tar_gz, extract_zip, flatten_single_dir, safe_relative_path, set_executable,
};
use crate::model::{Arch, OsKind, java_in_bin, launch_binary_for, parse_major};
use crate::{JavaError, Result, io_err};

/// Mojang Java runtime index.
pub const MOJANG_RUNTIME_INDEX: &str =
    "https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
/// Adoptium API base URL.
pub const ADOPTIUM_API: &str = "https://api.adoptium.net";
/// Azul metadata API base URL.
pub const AZUL_API: &str = "https://api.azul.com";
/// Metadata file written next to an installed runtime.
pub(crate) const META_FILE: &str = ".hermes-runtime.json";
const PARALLEL_DOWNLOADS: usize = 8;

/// Provider endpoints (overridable for tests and mirrors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderUrls {
    pub mojang_index: String,
    pub adoptium_api: String,
    pub azul_api: String,
}

impl Default for ProviderUrls {
    fn default() -> Self {
        Self {
            mojang_index: MOJANG_RUNTIME_INDEX.to_owned(),
            adoptium_api: ADOPTIUM_API.to_owned(),
            azul_api: AZUL_API.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeProvider {
    Mojang,
    Adoptium,
    /// Azul Zulu (only installed when the user asks for it).
    Azul,
    /// Copied from a system installation by [`crate::import_runtime`].
    Imported,
}

impl RuntimeProvider {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Mojang => "mojang",
            Self::Adoptium => "adoptium",
            Self::Azul => "azul",
            Self::Imported => "imported",
        }
    }
}

/// What to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeRequest {
    pub major: u32,
    /// Mojang component from the version JSON (`javaVersion.component`), e.g. `java-runtime-delta`.
    pub component: Option<String>,
    pub os: OsKind,
    pub arch: Arch,
}

impl RuntimeRequest {
    /// Request for the current OS/architecture.
    pub fn native(major: u32, component: Option<String>) -> Self {
        Self { major, component, os: OsKind::current(), arch: Arch::current() }
    }
}

/// Contents of `.hermes-runtime.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeMeta {
    pub provider: RuntimeProvider,
    pub major: u32,
    /// Provider version name (`21.0.7`, `jdk-21.0.5+11`).
    pub version_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    pub os: OsKind,
    pub arch: Arch,
    /// Unix seconds.
    pub installed_at: u64,
}

/// Result of an installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledRuntime {
    /// `<data>/java/<vendor>-<major>-<os>-<arch>`.
    pub dir: PathBuf,
    /// `JAVA_HOME` inside `dir` (may be nested, e.g. `jre.bundle/Contents/Home` on macOS).
    pub home: PathBuf,
    /// `java`/`java.exe` (validation).
    pub java_bin: PathBuf,
    /// `javaw.exe` on Windows when present, otherwise `java`.
    pub launch_bin: PathBuf,
    pub meta: RuntimeMeta,
}

/// Mojang platform key for an OS/architecture.
pub fn mojang_platform(os: OsKind, arch: Arch) -> Option<&'static str> {
    Some(match (os, arch) {
        (OsKind::Windows, Arch::X64) => "windows-x64",
        (OsKind::Windows, Arch::X86) => "windows-x86",
        (OsKind::Windows, Arch::Arm64) => "windows-arm64",
        (OsKind::Linux, Arch::X64) => "linux",
        (OsKind::Linux, Arch::X86) => "linux-i386",
        (OsKind::MacOs, Arch::X64) => "mac-os",
        (OsKind::MacOs, Arch::Arm64) => "mac-os-arm64",
        _ => return None,
    })
}

/// Finds the `JAVA_HOME` inside an extracted runtime (root, macOS bundles, or one level down).
pub fn locate_java_home(root: &Path) -> Option<PathBuf> {
    let has_java = |home: &Path| java_in_bin(&home.join("bin")).is_file();
    let nested = |p: &Path| [p.to_owned(), p.join("jre.bundle/Contents/Home"), p.join("Contents/Home")];
    if let Some(h) = nested(root).into_iter().find(|h| has_java(h)) {
        return Some(h);
    }
    let mut children: Vec<PathBuf> =
        std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    children.sort();
    children.iter().flat_map(|c| nested(c)).find(|h| has_java(h))
}

/// Lists Hermes-managed runtimes (folders of `java_dir` with a `.hermes-runtime.json`).
pub fn list_managed(java_dir: &Path) -> Vec<(PathBuf, RuntimeMeta)> {
    let Ok(rd) = std::fs::read_dir(java_dir) else { return Vec::new() };
    let mut out: Vec<(PathBuf, RuntimeMeta)> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
        .filter_map(|p| hermes_store::read_json::<RuntimeMeta>(&p.join(META_FILE)).ok().map(|m| (p, m)))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// [`list_managed`] in the order the launcher should try them for a major: a runtime the user
/// downloaded from another distribution never replaces an imported or Mojang one by itself.
pub fn list_managed_preferred(java_dir: &Path) -> Vec<(PathBuf, RuntimeMeta)> {
    let mut out = list_managed(java_dir);
    // Stable: folders of the same provider stay in name order.
    out.sort_by_key(|(_, m)| match m.provider {
        RuntimeProvider::Imported => 0,
        RuntimeProvider::Mojang => 1,
        RuntimeProvider::Adoptium => 2,
        RuntimeProvider::Azul => 3,
    });
    out
}

// ---- Mojang wire format ----

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct MojangFileRef {
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct MojangVersion {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct MojangEntry {
    pub manifest: MojangFileRef,
    pub version: MojangVersion,
}

pub(crate) type MojangIndex = HashMap<String, HashMap<String, Vec<MojangEntry>>>;

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct MojangDownloads {
    /// Only the raw download is used (`lzma` is ignored).
    pub raw: MojangFileRef,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum MojangFile {
    File {
        #[serde(default)]
        executable: bool,
        downloads: MojangDownloads,
    },
    Directory,
    Link {
        target: String,
    },
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct MojangManifest {
    pub files: BTreeMap<String, MojangFile>,
}

/// Picks the Mojang component for a request on one platform.
pub(crate) fn choose_component<'a>(
    platform: &'a HashMap<String, Vec<MojangEntry>>,
    req: &RuntimeRequest,
) -> Option<(String, &'a MojangEntry)> {
    let first = |name: &str| platform.get(name).and_then(|v| v.first()).map(|e| (name.to_owned(), e));
    if let Some(c) = &req.component {
        return first(c);
    }
    let preferred: &[&str] = match req.major {
        8 => &["jre-legacy"],
        16 => &["java-runtime-alpha"],
        17 => &["java-runtime-gamma", "java-runtime-beta"],
        21 => &["java-runtime-delta"],
        25 => &["java-runtime-epsilon"],
        _ => &[],
    };
    if let Some(found) = preferred.iter().find_map(|n| first(n)) {
        return Some(found);
    }
    let mut names: Vec<&String> = platform.keys().filter(|n| !n.contains("snapshot")).collect();
    names.sort();
    names.into_iter().find_map(|n| {
        let e = platform.get(n)?.first()?;
        (parse_major(&e.version.name) == Some(req.major)).then(|| (n.clone(), e))
    })
}

/// Validated Mojang install plan.
#[derive(Debug, Default)]
pub(crate) struct MojangPlan {
    pub dirs: Vec<PathBuf>,
    pub files: Vec<PlannedFile>,
    pub links: Vec<(PathBuf, String)>,
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct PlannedFile {
    pub rel: PathBuf,
    pub url: String,
    pub sha1: String,
    pub size: u64,
    pub executable: bool,
}

fn check_url(url: &str) -> Result<()> {
    let parsed = url::Url::parse(url).map_err(|_| JavaError::Manifest(format!("invalid URL {url}")))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(JavaError::Manifest(format!("unsupported URL scheme in {url}")));
    }
    Ok(())
}

fn check_sha1(hex: &str) -> Result<()> {
    if hex.len() == 40 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(JavaError::Manifest(format!("invalid sha1 {hex}")))
    }
}

/// Validates every path, URL, hash and the size/entry limits of a Mojang manifest.
pub(crate) fn plan_mojang(manifest: &MojangManifest, limits: &ExtractLimits) -> Result<MojangPlan> {
    if manifest.files.len() > limits.max_entries {
        return Err(JavaError::LimitExceeded(format!("more than {} entries", limits.max_entries)));
    }
    let mut plan = MojangPlan::default();
    for (name, file) in &manifest.files {
        let rel = safe_relative_path(name)?;
        match file {
            MojangFile::Directory => plan.dirs.push(rel),
            MojangFile::Link { target } => plan.links.push((rel, target.clone())),
            MojangFile::File { executable, downloads } => {
                let raw = &downloads.raw;
                check_url(&raw.url)?;
                check_sha1(&raw.sha1)?;
                if raw.size > limits.max_file_bytes {
                    return Err(JavaError::LimitExceeded(format!("file {name} too large")));
                }
                plan.total_bytes += raw.size;
                if plan.total_bytes > limits.max_total_bytes {
                    return Err(JavaError::LimitExceeded("total runtime size".into()));
                }
                plan.files.push(PlannedFile {
                    rel,
                    url: raw.url.clone(),
                    sha1: raw.sha1.clone(),
                    size: raw.size,
                    executable: *executable,
                });
            }
        }
    }
    Ok(plan)
}

// ---- Adoptium wire format ----

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct AzulListed {
    pub package_uuid: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct AzulPackage {
    pub name: String,
    pub download_url: String,
    pub sha256_hash: String,
    pub size: u64,
    pub java_version: Vec<u32>,
}

/// One downloadable zip/tar.gz of a runtime.
struct ArchivePackage {
    name: String,
    url: String,
    sha256: String,
    size: u64,
    /// Whether `size` is exact enough to reject a download. Azul's metadata is off by a few bytes
    /// for some packages, so there the SHA-256 alone decides.
    exact_size: bool,
    version_name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct AdoptiumPackage {
    pub checksum: String,
    pub link: String,
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct AdoptiumBinary {
    #[serde(default)]
    pub package: Option<AdoptiumPackage>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct AdoptiumAsset {
    pub binary: AdoptiumBinary,
    pub release_name: String,
}

fn adoptium_arch(arch: Arch) -> Option<&'static str> {
    Some(match arch {
        Arch::X64 => "x64",
        Arch::X86 => "x32",
        Arch::Arm64 => "aarch64",
        Arch::Arm32 => "arm",
        Arch::Other => return None,
    })
}

fn adoptium_os(os: OsKind) -> &'static str {
    match os {
        OsKind::Windows => "windows",
        OsKind::Linux => "linux",
        OsKind::MacOs => "mac",
    }
}

enum ArchiveKind {
    Zip,
    TarGz,
}

/// Validates the archive file name from the API (plain file name, known extension).
fn archive_kind(name: &str) -> Result<ArchiveKind> {
    let ok_chars = name.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c));
    if !ok_chars || name.starts_with('.') || name.len() > 200 {
        return Err(JavaError::UnsafePath(name.to_owned()));
    }
    if name.ends_with(".zip") {
        Ok(ArchiveKind::Zip)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Ok(ArchiveKind::TarGz)
    } else {
        Err(JavaError::Archive(format!("unsupported package format {name}")))
    }
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(crate) fn unique_suffix() -> String {
    let nanos =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| JavaError::Io { path: PathBuf::new(), source: std::io::Error::other(e) })?
}

/// Writes the metadata, checks a Java binary exists and atomically swaps `staging` into `final_dir`.
pub(crate) fn finalize(staging: &Path, final_dir: &Path, meta: RuntimeMeta) -> Result<InstalledRuntime> {
    hermes_store::write_json(&staging.join(META_FILE), &meta)?;
    if locate_java_home(staging).is_none() {
        return Err(JavaError::Manifest("runtime has no java binary".into()));
    }
    let old = final_dir.with_file_name(format!(
        ".old-{}-{}",
        final_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        unique_suffix()
    ));
    let had_old = final_dir.exists();
    if had_old {
        std::fs::rename(final_dir, &old).map_err(io_err(final_dir))?;
    }
    if let Err(e) = std::fs::rename(staging, final_dir) {
        if had_old {
            let _ = std::fs::rename(&old, final_dir);
        }
        return Err(JavaError::Io { path: final_dir.to_owned(), source: e });
    }
    if had_old {
        let _ = std::fs::remove_dir_all(&old);
    }
    let home = locate_java_home(final_dir).ok_or_else(|| JavaError::Manifest("runtime has no java binary".into()))?;
    let java_bin = java_in_bin(&home.join("bin"));
    Ok(InstalledRuntime { dir: final_dir.to_owned(), launch_bin: launch_binary_for(&java_bin), java_bin, home, meta })
}

/// Downloads and installs managed runtimes.
#[derive(Debug, Clone)]
pub struct RuntimeInstaller {
    http: HttpClient,
    downloader: Downloader,
    java_dir: PathBuf,
    urls: ProviderUrls,
    limits: ExtractLimits,
}

impl RuntimeInstaller {
    /// `java_dir` is `DataDirs::java()` (`<data>/java`).
    pub fn new(http: HttpClient, java_dir: impl Into<PathBuf>) -> Self {
        Self {
            downloader: Downloader::new(http.clone(), PARALLEL_DOWNLOADS),
            http,
            java_dir: java_dir.into(),
            urls: ProviderUrls::default(),
            limits: ExtractLimits::default(),
        }
    }

    pub fn with_urls(mut self, urls: ProviderUrls) -> Self {
        self.urls = urls;
        self
    }

    pub fn with_limits(mut self, limits: ExtractLimits) -> Self {
        self.limits = limits;
        self
    }

    /// `<java_dir>/<vendor>-<major>-<os>-<arch>`.
    pub fn install_dir(&self, provider: RuntimeProvider, major: u32, os: OsKind, arch: Arch) -> PathBuf {
        self.java_dir.join(format!("{}-{major}-{}-{}", provider.slug(), os.slug(), arch.slug()))
    }

    fn staging_dir(&self, name: &str) -> PathBuf {
        self.java_dir.join(format!(".staging-{name}-{}", unique_suffix()))
    }

    /// Installs a runtime: Mojang first, Adoptium when Mojang has no build for the platform or fails.
    pub async fn install(
        &self,
        req: &RuntimeRequest,
        progress: &dyn ProgressSink,
        cancel: &CancellationToken,
    ) -> Result<InstalledRuntime> {
        progress.stage(Stage::InstallingJava);
        match self.install_mojang(req, progress, cancel).await {
            Ok(r) => Ok(r),
            Err(JavaError::Cancelled) | Err(JavaError::Net(NetError::Cancelled)) => Err(JavaError::Cancelled),
            Err(e) => {
                tracing::info!(error = %e, major = req.major, "Mojang runtime unavailable, falling back to Adoptium");
                progress.log(LogLevel::Info, &format!("Mojang runtime unavailable ({e}); trying Adoptium"));
                self.install_adoptium(req, progress, cancel).await
            }
        }
    }

    /// Installs from one distribution, without falling back to another.
    pub async fn install_from(
        &self,
        provider: RuntimeProvider,
        req: &RuntimeRequest,
        progress: &dyn ProgressSink,
        cancel: &CancellationToken,
    ) -> Result<InstalledRuntime> {
        progress.stage(Stage::InstallingJava);
        match provider {
            RuntimeProvider::Mojang => self.install_mojang(req, progress, cancel).await,
            RuntimeProvider::Adoptium => self.install_adoptium(req, progress, cancel).await,
            RuntimeProvider::Azul => self.install_azul(req, progress, cancel).await,
            RuntimeProvider::Imported => Err(JavaError::NoRuntime { major: req.major, platform: "imported".into() }),
        }
    }

    /// Installs from the Mojang runtime manifest (raw files, sha1-verified).
    pub async fn install_mojang(
        &self,
        req: &RuntimeRequest,
        progress: &dyn ProgressSink,
        cancel: &CancellationToken,
    ) -> Result<InstalledRuntime> {
        let platform = mojang_platform(req.os, req.arch).ok_or_else(|| JavaError::NoRuntime {
            major: req.major,
            platform: format!("{}-{}", req.os.slug(), req.arch),
        })?;
        let index: MojangIndex = self.http.get_json(&self.urls.mojang_index).await?;
        let no_runtime = || JavaError::NoRuntime { major: req.major, platform: platform.to_owned() };
        let comps = index.get(platform).ok_or_else(no_runtime)?;
        let (component, entry) = choose_component(comps, req).ok_or_else(no_runtime)?;
        check_url(&entry.manifest.url)?;
        let manifest_bytes = self.http.get_bytes(&entry.manifest.url).await?;
        let actual = hex::encode(sha1::Sha1::digest(&manifest_bytes));
        if !actual.eq_ignore_ascii_case(&entry.manifest.sha1) {
            return Err(JavaError::Net(NetError::HashMismatch {
                url: entry.manifest.url.clone(),
                expected: entry.manifest.sha1.clone(),
                actual,
            }));
        }
        let manifest: MojangManifest =
            serde_json::from_slice(&manifest_bytes).map_err(|e| JavaError::Manifest(e.to_string()))?;
        let plan = plan_mojang(&manifest, &self.limits)?;

        let final_dir = self.install_dir(RuntimeProvider::Mojang, req.major, req.os, req.arch);
        let staging = self.staging_dir(&format!("mojang-{}", req.major));
        let meta = RuntimeMeta {
            provider: RuntimeProvider::Mojang,
            major: req.major,
            version_name: entry.version.name.clone(),
            component: Some(component),
            os: req.os,
            arch: req.arch,
            installed_at: unix_now(),
        };
        let result = self.run_mojang_plan(plan, &staging, &final_dir, meta, progress, cancel).await;
        if result.is_err() {
            let s = staging.clone();
            let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(s)).await;
        }
        result
    }

    async fn run_mojang_plan(
        &self,
        plan: MojangPlan,
        staging: &Path,
        final_dir: &Path,
        meta: RuntimeMeta,
        progress: &dyn ProgressSink,
        cancel: &CancellationToken,
    ) -> Result<InstalledRuntime> {
        {
            let staging = staging.to_owned();
            let dirs = plan.dirs.clone();
            blocking(move || {
                std::fs::create_dir_all(&staging).map_err(io_err(&staging))?;
                for d in dirs {
                    let p = staging.join(d);
                    std::fs::create_dir_all(&p).map_err(io_err(&p))?;
                }
                Ok(())
            })
            .await?;
        }
        let total_items = u32::try_from(plan.files.len()).unwrap_or(u32::MAX);
        let done_items = AtomicU32::new(0);
        let done_bytes = AtomicU64::new(0);
        progress.items(0, total_items);
        // Indices, not `plan.files.iter()`: a closure taking `&RuntimeFile` makes callers'
        // futures fail `tokio::spawn` ("`FnOnce` is not general enough").
        let results: Vec<Result<()>> = futures::stream::iter(0..plan.files.len())
            .map(|i| {
                let f = &plan.files[i];
                let spec = DownloadSpec {
                    url: f.url.clone(),
                    dest: staging.join(&f.rel),
                    hash: Some(Hash::Sha1(f.sha1.clone())),
                    size: Some(f.size),
                };
                let done_items = &done_items;
                let done_bytes = &done_bytes;
                async move {
                    if cancel.is_cancelled() {
                        return Err(JavaError::Cancelled);
                    }
                    self.downloader.download(&spec, cancel).await.map_err(|e| match e {
                        NetError::Cancelled => JavaError::Cancelled,
                        other => JavaError::Net(other),
                    })?;
                    let n = done_items.fetch_add(1, Ordering::Relaxed) + 1;
                    let b = done_bytes.fetch_add(f.size, Ordering::Relaxed) + f.size;
                    progress.items(n, total_items);
                    progress.bytes(b, Some(plan.total_bytes));
                    Ok(())
                }
            })
            .buffer_unordered(PARALLEL_DOWNLOADS)
            .collect()
            .await;
        if let Some(err) = results.into_iter().find_map(|r| r.err()) {
            return Err(err);
        }
        let staging = staging.to_owned();
        let final_dir = final_dir.to_owned();
        blocking(move || {
            for f in plan.files.iter().filter(|f| f.executable) {
                set_executable(&staging.join(&f.rel))?;
            }
            let mut stats = crate::extract::ExtractStats::default();
            create_symlinks(&staging, &plan.links, &mut stats)?;
            finalize(&staging, &final_dir, meta)
        })
        .await
    }

    /// Queries the Adoptium API for the latest `jre` (then `jdk`) build of a major.
    pub(crate) async fn adoptium_asset(&self, req: &RuntimeRequest) -> Result<(AdoptiumAsset, AdoptiumPackage)> {
        let platform = format!("{}-{}", adoptium_os(req.os), req.arch);
        let arch = adoptium_arch(req.arch)
            .ok_or_else(|| JavaError::NoRuntime { major: req.major, platform: platform.clone() })?;
        for image in ["jre", "jdk"] {
            let url = format!(
                "{}/v3/assets/latest/{}/hotspot?architecture={arch}&image_type={image}&os={}&vendor=eclipse",
                self.urls.adoptium_api.trim_end_matches('/'),
                req.major,
                adoptium_os(req.os)
            );
            let assets: Vec<AdoptiumAsset> = match self.http.get_json(&url).await {
                Ok(a) => a,
                Err(NetError::Status { status: 404, .. }) => continue,
                Err(e) => return Err(e.into()),
            };
            if let Some((asset, pkg)) = assets.into_iter().find_map(|a| a.binary.package.clone().map(|p| (a, p))) {
                return Ok((asset, pkg));
            }
        }
        Err(JavaError::NoRuntime { major: req.major, platform })
    }

    /// Installs the latest Temurin build (zip/tar.gz, sha256-verified, safely extracted).
    pub async fn install_adoptium(
        &self,
        req: &RuntimeRequest,
        progress: &dyn ProgressSink,
        cancel: &CancellationToken,
    ) -> Result<InstalledRuntime> {
        let (asset, pkg) = self.adoptium_asset(req).await?;
        let pkg = ArchivePackage {
            name: pkg.name,
            url: pkg.link,
            sha256: pkg.checksum,
            size: pkg.size,
            exact_size: true,
            version_name: asset.release_name,
        };
        self.install_archive(RuntimeProvider::Adoptium, pkg, req, progress, cancel).await
    }

    /// Queries the Azul metadata API for the latest `jre` (then `jdk`) build of a major.
    async fn azul_package(&self, req: &RuntimeRequest) -> Result<ArchivePackage> {
        let no_runtime =
            || JavaError::NoRuntime { major: req.major, platform: format!("{}-{}", req.os.slug(), req.arch) };
        let os = match req.os {
            OsKind::Windows => "windows",
            OsKind::Linux => "linux-glibc",
            OsKind::MacOs => "macos",
        };
        let arch = match req.arch {
            Arch::X64 => "x64",
            Arch::X86 => "i686",
            Arch::Arm64 => "aarch64",
            Arch::Arm32 | Arch::Other => return Err(no_runtime()),
        };
        let archive = if req.os == OsKind::Windows { "zip" } else { "tar.gz" };
        let base = self.urls.azul_api.trim_end_matches('/');
        for image in ["jre", "jdk"] {
            let url = format!(
                "{base}/metadata/v1/zulu/packages/?java_version={}&os={os}&arch={arch}&archive_type={archive}\
                 &java_package_type={image}&javafx_bundled=false&crac_supported=false&latest=true\
                 &release_status=ga&availability_types=CA&page=1&page_size=1",
                req.major
            );
            let found: Vec<AzulListed> = match self.http.get_json(&url).await {
                Ok(f) => f,
                Err(NetError::Status { status: 404, .. }) => continue,
                Err(e) => return Err(e.into()),
            };
            let Some(listed) = found.into_iter().next() else { continue };
            // The id becomes part of the URL.
            let id = listed.package_uuid;
            if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return Err(JavaError::Manifest("invalid package id".into()));
            }
            // Only the package details carry the checksum.
            let p: AzulPackage = self.http.get_json(&format!("{base}/metadata/v1/zulu/packages/{id}")).await?;
            let version_name = p.java_version.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
            return Ok(ArchivePackage {
                name: p.name,
                url: p.download_url,
                sha256: p.sha256_hash,
                size: p.size,
                exact_size: false,
                version_name,
            });
        }
        Err(no_runtime())
    }

    /// Installs the latest Azul Zulu build (zip/tar.gz, sha256-verified, safely extracted).
    pub async fn install_azul(
        &self,
        req: &RuntimeRequest,
        progress: &dyn ProgressSink,
        cancel: &CancellationToken,
    ) -> Result<InstalledRuntime> {
        let pkg = self.azul_package(req).await?;
        self.install_archive(RuntimeProvider::Azul, pkg, req, progress, cancel).await
    }

    /// Downloads, verifies and extracts a packaged runtime.
    async fn install_archive(
        &self,
        provider: RuntimeProvider,
        pkg: ArchivePackage,
        req: &RuntimeRequest,
        progress: &dyn ProgressSink,
        cancel: &CancellationToken,
    ) -> Result<InstalledRuntime> {
        let kind = archive_kind(&pkg.name)?;
        check_url(&pkg.url)?;
        if pkg.sha256.len() != 64 || !pkg.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(JavaError::Manifest(format!("invalid sha256 {}", pkg.sha256)));
        }
        if pkg.size > self.limits.max_total_bytes {
            return Err(JavaError::LimitExceeded("package size".into()));
        }
        let archive = self.java_dir.join(".downloads").join(&pkg.name);
        let spec = DownloadSpec {
            url: pkg.url,
            dest: archive.clone(),
            hash: Some(Hash::Sha256(pkg.sha256.to_ascii_lowercase())),
            size: pkg.exact_size.then_some(pkg.size),
        };
        progress.items(0, 1);
        let total = pkg.size;
        let mut on_bytes = |now: u64| progress.bytes(now, Some(total.max(now)));
        self.downloader.download_one(&spec, cancel, &mut on_bytes).await.map_err(|e| match e {
            NetError::Cancelled => JavaError::Cancelled,
            other => JavaError::Net(other),
        })?;
        progress.items(1, 1);
        if cancel.is_cancelled() {
            return Err(JavaError::Cancelled);
        }
        let final_dir = self.install_dir(provider, req.major, req.os, req.arch);
        let staging = self.staging_dir(&format!("{}-{}", provider.slug(), req.major));
        let meta = RuntimeMeta {
            provider,
            major: req.major,
            version_name: pkg.version_name,
            component: None,
            os: req.os,
            arch: req.arch,
            installed_at: unix_now(),
        };
        let limits = self.limits;
        let staging2 = staging.clone();
        let archive2 = archive.clone();
        let result = blocking(move || {
            match kind {
                ArchiveKind::Zip => extract_zip(&archive2, &staging2, limits)?,
                ArchiveKind::TarGz => extract_tar_gz(&archive2, &staging2, limits)?,
            };
            flatten_single_dir(&staging2)?;
            finalize(&staging2, &final_dir, meta)
        })
        .await;
        let _ = tokio::fs::remove_file(&archive).await;
        if result.is_err() {
            let _ = tokio::fs::remove_dir_all(&staging).await;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_mojang_platforms() {
        assert_eq!(mojang_platform(OsKind::Windows, Arch::X64), Some("windows-x64"));
        assert_eq!(mojang_platform(OsKind::MacOs, Arch::Arm64), Some("mac-os-arm64"));
        assert_eq!(mojang_platform(OsKind::Linux, Arch::Arm64), None);
    }

    #[test]
    fn validates_archive_names() {
        assert!(archive_kind("OpenJDK21U-jre_x64_windows_hotspot_21.0.5_11.zip").is_ok());
        assert!(archive_kind("OpenJDK21U-jre_x64_linux_hotspot_21.0.5_11.tar.gz").is_ok());
        assert!(archive_kind("../evil.zip").is_err());
        assert!(archive_kind("a/b.zip").is_err());
        assert!(archive_kind("setup.msi").is_err());
    }

    #[test]
    fn plans_reject_traversal() {
        let json = r#"{"files":{"../x":{"type":"directory"}}}"#;
        let m: MojangManifest = serde_json::from_str(json).unwrap();
        assert!(plan_mojang(&m, &ExtractLimits::default()).is_err());
    }

    #[test]
    fn chooses_component_by_major() {
        let json = r#"{
          "java-runtime-delta": [{"manifest":{"sha1":"0000000000000000000000000000000000000000","size":1,"url":"https://x/m.json"},"version":{"name":"21.0.7","released":"2025"}}],
          "jre-legacy": [{"manifest":{"sha1":"0000000000000000000000000000000000000000","size":1,"url":"https://x/l.json"},"version":{"name":"8u51","released":"2015"}}],
          "java-runtime-zeta": [{"manifest":{"sha1":"0000000000000000000000000000000000000000","size":1,"url":"https://x/z.json"},"version":{"name":"29.0.1","released":"2027"}}]
        }"#;
        let platform: HashMap<String, Vec<MojangEntry>> = serde_json::from_str(json).unwrap();
        let req = |major, component: Option<&str>| RuntimeRequest {
            major,
            component: component.map(str::to_owned),
            os: OsKind::Windows,
            arch: Arch::X64,
        };
        assert_eq!(choose_component(&platform, &req(21, None)).unwrap().0, "java-runtime-delta");
        assert_eq!(choose_component(&platform, &req(8, None)).unwrap().0, "jre-legacy");
        assert_eq!(choose_component(&platform, &req(29, None)).unwrap().0, "java-runtime-zeta");
        assert!(choose_component(&platform, &req(17, None)).is_none());
        assert!(choose_component(&platform, &req(21, Some("java-runtime-epsilon"))).is_none());
    }
}
