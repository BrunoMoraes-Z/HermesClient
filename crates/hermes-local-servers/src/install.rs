//! Installing a resolved build into a server folder.
//!
//! - Every artifact is downloaded with `hermes-net` and verified: SHA-1/SHA-256 when the
//!   source publishes one; otherwise (Fabric launcher, older GitHub assets) and for MD5-only
//!   sources (Purpur) the SHA-256 is **pinned on first use** per URL in
//!   `<data>/meta/server-pins.json` and any later download of the same URL must match (TOFU,
//!   like `hermes-launch`'s library pins).
//! - Forge/NeoForge: the official installer runs with `--installServer` through
//!   [`crate::spawn`] (AppContainer by default: network allowed, writes only into the server
//!   folder). It downloads the libraries and the vanilla server itself (verifying them against
//!   its own embedded hashes). For ≤ 1.12.2, the vanilla `minecraft_server.<game>.jar` is placed
//!   first (SHA-1 verified) because those installers fetch it from retired Amazon S3 URLs.
//!   Result: 1.17+ → `libraries/.../win_args.txt`/`unix_args.txt` ([`LaunchTarget::ArgsFile`]);
//!   older → `forge-*.jar` / `forge-*-universal.jar` ([`LaunchTarget::Jar`]).
//! - Fabric: launcher jar + vanilla `server.jar`, with `fabric-server-launcher.properties`
//!   pointing at it (so the launcher never downloads the vanilla jar itself).
//! - Crucible: `libraries.zip` is extracted (zip-slip safe, size-capped).
//!
//! Installing never touches `eula.txt`.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use hermes_core::{LogLevel, ProgressSink, Stage};
use hermes_net::{DownloadSpec, Downloader, Hash};
use hermes_store::DataDirs;
use serde::{Deserialize, Serialize};
use sha2::Digest;
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use crate::catalog::{Artifact, InstallPlan, Integrity, ResolvedServer, safe_file_name};
use crate::error::{LocalServerError, Result, io_err};
use crate::java::ServerRuntime;
use crate::server::{LaunchTarget, ServerConfig, ServerIsolation};
use crate::spawn::{SpawnRequest, installer_identity, spawn};

/// Largest single artifact accepted.
pub const MAX_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;
/// Limits for extracted archives.
pub const MAX_EXTRACT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_EXTRACT_ENTRIES: usize = 100_000;
/// Time limit of a Forge/NeoForge installer run.
pub const INSTALLER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// TOFU pins: URL → SHA-256.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArtifactPins {
    pub version: u32,
    pub pins: BTreeMap<String, String>,
}

impl ArtifactPins {
    pub fn path(dirs: &DataDirs) -> PathBuf {
        dirs.meta().join("server-pins.json")
    }

    pub fn load(dirs: &DataDirs) -> Self {
        let p = Self::path(dirs);
        if !p.is_file() {
            return Self { version: 1, pins: BTreeMap::new() };
        }
        hermes_store::read_json(&p).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "invalid server pin file; starting empty");
            Self { version: 1, pins: BTreeMap::new() }
        })
    }

    pub fn save(&self, dirs: &DataDirs) -> Result<()> {
        hermes_store::write_json(&Self::path(dirs), self)?;
        Ok(())
    }
}

/// Installer services.
#[derive(Clone)]
pub struct Installer {
    pub dirs: DataDirs,
    pub downloader: Downloader,
    /// Run Forge/NeoForge installers in an AppContainer (default `true`). If the
    /// AppContainer fails, the error says so and the UI may explicitly retry with `false`.
    pub sandbox_installers: bool,
    pins: Arc<tokio::sync::Mutex<()>>,
}

impl std::fmt::Debug for Installer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Installer")
            .field("dirs", &self.dirs)
            .field("sandbox_installers", &self.sandbox_installers)
            .finish()
    }
}

impl Installer {
    pub fn new(dirs: DataDirs, downloader: Downloader) -> Self {
        Self { dirs, downloader, sandbox_installers: true, pins: Arc::new(tokio::sync::Mutex::new(())) }
    }

    /// Downloads one artifact to `dest` and verifies it (see the module docs).
    pub async fn fetch(&self, a: &Artifact, dest: &Path, cancel: &CancellationToken) -> Result<()> {
        let hash = match &a.integrity {
            Integrity::Sha1(h) => Some(Hash::Sha1(h.clone())),
            Integrity::Sha256(h) => Some(Hash::Sha256(h.clone())),
            Integrity::Md5(_) | Integrity::Tofu => None,
        };
        if let Some(size) = a.size
            && size > MAX_ARTIFACT_BYTES
        {
            return Err(LocalServerError::LimitExceeded(format!("{} is {size} bytes", a.url)));
        }
        if hash.is_some() {
            let spec = DownloadSpec { url: a.url.clone(), dest: dest.to_path_buf(), hash, size: a.size };
            self.downloader.download(&spec, cancel).await.map_err(map_cancel)?;
            return Ok(());
        }
        // Unverified download to a side file, verified/pinned, then renamed into place.
        let side = dest.with_extension("unverified");
        let spec = DownloadSpec { url: a.url.clone(), dest: side.clone(), hash: None, size: a.size };
        self.downloader.download(&spec, cancel).await.map_err(map_cancel)?;
        let result = self.verify_unpublished(a, &side).await;
        if let Err(e) = result {
            let _ = std::fs::remove_file(&side);
            return Err(e);
        }
        std::fs::rename(&side, dest).map_err(io_err(dest))?;
        Ok(())
    }

    async fn verify_unpublished(&self, a: &Artifact, file: &Path) -> Result<()> {
        let (sha256, md5, len) = hash_file(file).await?;
        if len > MAX_ARTIFACT_BYTES {
            return Err(LocalServerError::LimitExceeded(format!("{} is {len} bytes", a.url)));
        }
        if let Integrity::Md5(expected) = &a.integrity
            && !expected.eq_ignore_ascii_case(&md5)
        {
            return Err(LocalServerError::ChecksumMismatch {
                url: a.url.clone(),
                expected: expected.clone(),
                actual: md5,
            });
        }
        let _guard = self.pins.lock().await;
        let mut pins = ArtifactPins::load(&self.dirs);
        match pins.pins.get(&a.url) {
            Some(pinned) if !pinned.eq_ignore_ascii_case(&sha256) => {
                return Err(LocalServerError::PinMismatch {
                    url: a.url.clone(),
                    pinned: pinned.clone(),
                    actual: sha256,
                });
            }
            Some(_) => {}
            None => {
                tracing::info!(url = %a.url, sha256 = %sha256, "pinning server artifact without a published SHA-256 (TOFU)");
                pins.version = 1;
                pins.pins.insert(a.url.clone(), sha256);
                pins.save(&self.dirs)?;
            }
        }
        Ok(())
    }

    /// Installs `resolved` into `server_dir` and updates `cfg` (kind, version, build, Java,
    /// launch target). `runtime` is needed by Forge/NeoForge installers (pass the runtime the
    /// server will use).
    pub async fn install(
        &self,
        cfg: &mut ServerConfig,
        server_dir: &Path,
        resolved: &ResolvedServer,
        runtime: Option<&ServerRuntime>,
        progress: &dyn ProgressSink,
        cancel: &CancellationToken,
    ) -> Result<()> {
        std::fs::create_dir_all(server_dir).map_err(io_err(server_dir))?;
        progress.stage(Stage::Custom("server-download".into()));
        let launch = match &resolved.plan {
            InstallPlan::Jar { jar } => {
                let name = safe_file_name(&jar.file_name)?;
                self.fetch(jar, &server_dir.join(&name), cancel).await?;
                LaunchTarget::Jar { jar: name }
            }
            InstallPlan::JarWithLibraries { jar, libraries } => {
                let name = safe_file_name(&jar.file_name)?;
                self.fetch(jar, &server_dir.join(&name), cancel).await?;
                let zip = server_dir.join(safe_file_name(&libraries.file_name)?);
                self.fetch(libraries, &zip, cancel).await?;
                progress.stage(Stage::Custom("server-extract".into()));
                let dir = server_dir.to_path_buf();
                let z = zip.clone();
                tokio::task::spawn_blocking(move || extract_zip(&z, &dir))
                    .await
                    .map_err(|e| LocalServerError::Io { path: zip.clone(), source: std::io::Error::other(e) })??;
                let _ = std::fs::remove_file(&zip);
                LaunchTarget::Jar { jar: name }
            }
            InstallPlan::FabricLauncher { launcher, vanilla } => {
                let name = safe_file_name(&launcher.file_name)?;
                self.fetch(vanilla, &server_dir.join(safe_file_name(&vanilla.file_name)?), cancel).await?;
                self.fetch(launcher, &server_dir.join(&name), cancel).await?;
                hermes_store::write_atomic(
                    &server_dir.join("fabric-server-launcher.properties"),
                    format!("serverJar={}\n", vanilla.file_name).as_bytes(),
                )?;
                LaunchTarget::Jar { jar: name }
            }
            InstallPlan::ForgeJarMod { vanilla, universal, maven_version } => {
                let work = server_dir.join(crate::server::HERMES_DIR).join("jarmod");
                std::fs::create_dir_all(&work).map_err(io_err(&work))?;
                let base = work.join(safe_file_name(&vanilla.file_name)?);
                let zip = work.join(safe_file_name(&universal.file_name)?);
                self.fetch(vanilla, &base, cancel).await?;
                self.fetch(universal, &zip, cancel).await?;
                progress.stage(Stage::InstallingLoader);
                let name = safe_file_name(&format!("forge-{maven_version}-server.jar"))?;
                let dest = server_dir.join(&name);
                let out_dir = work.join("patched");
                let patched = tokio::task::spawn_blocking(move || {
                    hermes_launch::legacy::build_patched_jar(&base, &[zip], &out_dir)
                })
                .await
                .map_err(|e| LocalServerError::Io { path: work.clone(), source: std::io::Error::other(e) })??;
                let main = main_class_of(&work.join(safe_file_name(&vanilla.file_name)?))?
                    .unwrap_or_else(|| "net.minecraft.server.MinecraftServer".to_owned());
                with_main_class(&patched, &dest, &main)?;
                self.place_fml_libraries(&dest, server_dir, progress, cancel).await?;
                LaunchTarget::Jar { jar: name }
            }
            InstallPlan::ForgeInstaller { installer, maven_version, neoforge, vanilla } => {
                let runtime = runtime.ok_or(LocalServerError::JavaMissing { major: resolved.java_major })?;
                if let Some(v) = vanilla {
                    self.fetch(v, &server_dir.join(safe_file_name(&v.file_name)?), cancel).await?;
                }
                let inst = server_dir.join(safe_file_name(&installer.file_name)?);
                self.fetch(installer, &inst, cancel).await?;
                progress.stage(Stage::InstallingLoader);
                let out = self.run_forge_installer(runtime, &inst, server_dir, progress, cancel).await;
                let _ = std::fs::remove_file(&inst);
                let (code, tail) = out?;
                if code != 0 {
                    return Err(LocalServerError::InstallerFailed { code, log_tail: tail });
                }
                forge_launch_target(server_dir, maven_version, *neoforge)?
            }
        };
        cfg.kind = resolved.kind;
        cfg.game_version = resolved.game.clone();
        cfg.build = Some(resolved.build.clone());
        cfg.java_major = Some(resolved.java_major);
        cfg.launch = Some(launch);
        progress.log(LogLevel::Info, "server installed");
        Ok(())
    }

    /// FML 1.3–1.5 downloads its runtime files from the dead `files.minecraftforge.net/fmllibs`
    /// at startup; place the verified copies (`hermes_meta::library_corrections`) in `lib/`.
    async fn place_fml_libraries(
        &self,
        jar: &Path,
        server_dir: &Path,
        progress: &dyn ProgressSink,
        cancel: &CancellationToken,
    ) -> Result<()> {
        use hermes_launch::legacy::fml;
        let j = jar.to_path_buf();
        let requirements = tokio::task::spawn_blocking(move || fml::fml_requirements(&j))
            .await
            .map_err(|e| LocalServerError::Io { path: jar.to_path_buf(), source: std::io::Error::other(e) })??;
        if requirements.is_empty() {
            return Ok(());
        }
        let cache = fml::cache_dir(&self.dirs.meta());
        let table = hermes_meta::library_corrections();
        for e in requirements.iter().filter_map(|r| table.fml_library(&r.file)) {
            let spec = DownloadSpec {
                url: e.url.clone(),
                dest: cache.join(&e.file),
                hash: Some(Hash::Sha1(e.sha1.clone())),
                size: Some(e.size),
            };
            self.downloader.download(&spec, cancel).await.map_err(map_cancel)?;
        }
        progress.log(LogLevel::Info, &format!("placing {} FML runtime file(s) in lib/", requirements.len()));
        let dir = server_dir.to_path_buf();
        tokio::task::spawn_blocking(move || fml::place(&requirements, &cache, &dir))
            .await
            .map_err(|e| LocalServerError::Io { path: server_dir.to_path_buf(), source: std::io::Error::other(e) })??;
        Ok(())
    }

    async fn run_forge_installer(
        &self,
        runtime: &ServerRuntime,
        installer: &Path,
        server_dir: &Path,
        progress: &dyn ProgressSink,
        cancel: &CancellationToken,
    ) -> Result<(i64, String)> {
        let (home, tmp) = crate::spawn::scratch_dirs(server_dir)?;
        let req = SpawnRequest {
            identity: installer_identity(),
            program: runtime.java.clone(),
            args: vec![
                format!("-Djava.io.tmpdir={}", tmp.display()),
                format!("-Duser.home={}", home.display()),
                "-jar".into(),
                installer.display().to_string(),
                "--installServer".into(),
                server_dir.display().to_string(),
            ],
            cwd: server_dir.to_path_buf(),
            read_write: vec![server_dir.to_path_buf()],
            read_only: Vec::new(),
            env: BTreeMap::new(),
            isolation: if self.sandbox_installers { ServerIsolation::AppContainer } else { ServerIsolation::JobOnly },
            network: true,
            inbound: false,
            stdin: false,
            memory_limit_mb: Some(4096),
            data_root: self.dirs.root.clone(),
            java_major: Some(runtime.major),
        };
        let mut spawned = spawn(&req)?;
        let stdout = spawned.process.take_stdout();
        let stderr = spawned.process.take_stderr();
        let tail = Arc::new(std::sync::Mutex::new(String::new()));
        let pump = |out: Option<hermes_sandbox::ProcessOutput>, tail: Arc<std::sync::Mutex<String>>| async move {
            let Some(mut o) = out else { return };
            let mut buf = vec![0u8; 8192];
            loop {
                match o.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut t) = tail.lock() {
                            t.push_str(&String::from_utf8_lossy(&buf[..n]));
                            if t.len() > 32 * 1024 {
                                let cut = t.len() - 16 * 1024;
                                let cut = (cut..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(t.len());
                                t.drain(..cut);
                            }
                        }
                    }
                }
            }
        };
        let readers = tokio::spawn(futures::future::join(pump(stdout, tail.clone()), pump(stderr, tail.clone())));
        progress.log(LogLevel::Info, "running the server installer");
        let status = tokio::select! {
            s = spawned.process.wait() => s?,
            _ = cancel.cancelled() => {
                let _ = spawned.process.kill();
                return Err(LocalServerError::Cancelled);
            }
            _ = tokio::time::sleep(INSTALLER_TIMEOUT) => {
                let _ = spawned.process.kill();
                return Err(LocalServerError::InstallerFailed { code: -1, log_tail: "timed out".into() });
            }
        };
        let _ = readers.await;
        let tail = tail.lock().map(|t| t.clone()).unwrap_or_default();
        Ok((status.code, tail))
    }
}

fn map_cancel(e: hermes_net::NetError) -> LocalServerError {
    match e {
        hermes_net::NetError::Cancelled => LocalServerError::Cancelled,
        other => other.into(),
    }
}

/// `(sha256, md5, length)` of a file.
pub async fn hash_file(path: &Path) -> Result<(String, String, u64)> {
    let mut f = tokio::fs::File::open(path).await.map_err(io_err(path))?;
    let mut sha = sha2::Sha256::new();
    let mut md5 = md5::Md5::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut len = 0u64;
    loop {
        let n = f.read(&mut buf).await.map_err(io_err(path))?;
        if n == 0 {
            break;
        }
        len += n as u64;
        sha.update(&buf[..n]);
        md5.update(&buf[..n]);
    }
    Ok((hex::encode(sha.finalize()), hex::encode(md5.finalize()), len))
}

/// Where the Forge/NeoForge installer left the server.
pub fn forge_launch_target(server_dir: &Path, maven_version: &str, neoforge: bool) -> Result<LaunchTarget> {
    let candidates: [(&str, &str); 3] = [
        ("net/neoforged/neoforge", "neoforge"),
        ("net/neoforged/forge", "forge"),
        ("net/minecraftforge/forge", "forge"),
    ];
    for (group, _) in candidates.iter().filter(|(g, _)| neoforge || g.contains("minecraftforge")) {
        let dir = format!("libraries/{group}/{maven_version}");
        if server_dir.join(&dir).join("win_args.txt").is_file() || server_dir.join(&dir).join("unix_args.txt").is_file()
        {
            return Ok(LaunchTarget::ArgsFile {
                windows: format!("{dir}/win_args.txt"),
                unix: format!("{dir}/unix_args.txt"),
            });
        }
    }
    // Pre-1.17: a runnable jar in the server folder.
    let mut jars: Vec<String> = std::fs::read_dir(server_dir)
        .map_err(io_err(server_dir))?
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|n| n.ends_with(".jar") && !n.contains("installer") && n.contains(maven_version))
        .filter(|n| n.starts_with("forge-") || n.starts_with("neoforge-") || n.starts_with("minecraftforge-"))
        .collect();
    jars.sort_by_key(|n| (!n.contains("universal"), n.len()));
    jars.into_iter().next().map(|jar| LaunchTarget::Jar { jar }).ok_or(LocalServerError::NotInstalled)
}

/// `Main-Class` of a jar's manifest.
pub fn main_class_of(jar: &Path) -> Result<Option<String>> {
    let file = std::fs::File::open(jar).map_err(io_err(jar))?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| LocalServerError::invalid("jar", e.to_string()))?;
    let Ok(mf) = z.by_name("META-INF/MANIFEST.MF") else { return Ok(None) };
    let mut text = String::new();
    mf.take(64 * 1024).read_to_string(&mut text).map_err(io_err(jar))?;
    Ok(text.lines().find_map(|l| l.strip_prefix("Main-Class:")).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()))
}

/// Copies `src` to `dest` with a manifest whose `Main-Class` is `main` (the jar-mod merge
/// drops the vanilla manifest).
pub fn with_main_class(src: &Path, dest: &Path, main: &str) -> Result<()> {
    if main.is_empty() || main.contains(['\r', '\n', ' ']) {
        return Err(LocalServerError::invalid("main class", main));
    }
    let file = std::fs::File::open(src).map_err(io_err(src))?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| LocalServerError::invalid("jar", e.to_string()))?;
    let tmp = dest.with_extension("jar.part");
    let result = (|| -> Result<()> {
        let out = std::fs::File::create(&tmp).map_err(io_err(&tmp))?;
        let mut w = zip::ZipWriter::new(std::io::BufWriter::new(out));
        let zerr = |e: zip::result::ZipError| LocalServerError::invalid("jar", e.to_string());
        w.start_file("META-INF/MANIFEST.MF", zip::write::SimpleFileOptions::default()).map_err(zerr)?;
        let manifest = format!("Manifest-Version: 1.0\r\nMain-Class: {main}\r\n\r\n");
        std::io::Write::write_all(&mut w, manifest.as_bytes()).map_err(io_err(&tmp))?;
        for i in 0..z.len() {
            let e = z.by_index_raw(i).map_err(zerr)?;
            if e.name().eq_ignore_ascii_case("META-INF/MANIFEST.MF") {
                continue;
            }
            w.raw_copy_file(e).map_err(zerr)?;
        }
        let mut inner = w.finish().map_err(zerr)?;
        std::io::Write::flush(&mut inner).map_err(io_err(&tmp))?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, dest).map_err(io_err(dest))
}

/// Safe relative path of an archive entry (`None`: absolute, escaping, drive letters, NUL).
pub fn safe_entry_path(name: &str) -> Option<PathBuf> {
    let norm = name.replace('\\', "/");
    if norm.is_empty() || norm.starts_with('/') || norm.contains(['\0', ':']) {
        return None;
    }
    let p = PathBuf::from(norm.trim_end_matches('/'));
    (p.components().all(|c| matches!(c, Component::Normal(_))) && p.components().next().is_some()).then_some(p)
}

/// Extracts `zip` into `dest` refusing unsafe entries and enforcing the size/entry caps.
/// Existing files are overwritten (the archive is trusted to the extent of its hash/pin).
pub fn extract_zip(zip: &Path, dest: &Path) -> Result<u64> {
    let file = std::fs::File::open(zip).map_err(io_err(zip))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| LocalServerError::invalid("zip archive", e.to_string()))?;
    if archive.len() > MAX_EXTRACT_ENTRIES {
        return Err(LocalServerError::LimitExceeded(format!("{} entries", archive.len())));
    }
    let mut declared = 0u64;
    for i in 0..archive.len() {
        let f = archive.by_index_raw(i).map_err(|e| LocalServerError::invalid("zip archive", e.to_string()))?;
        if safe_entry_path(f.name()).is_none() {
            return Err(LocalServerError::UnsafeArchive(f.name().to_owned()));
        }
        declared = declared.saturating_add(f.size());
    }
    if declared > MAX_EXTRACT_BYTES {
        return Err(LocalServerError::LimitExceeded(format!("archive expands to {declared} bytes")));
    }
    let mut written = 0u64;
    let mut buf = vec![0u8; 256 * 1024];
    for i in 0..archive.len() {
        let mut f = archive.by_index(i).map_err(|e| LocalServerError::invalid("zip archive", e.to_string()))?;
        let Some(rel) = safe_entry_path(f.name()) else { continue };
        let out = dest.join(rel);
        if f.is_dir() {
            std::fs::create_dir_all(&out).map_err(io_err(&out))?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(io_err(p))?;
        }
        let mut w = std::fs::File::create(&out).map_err(io_err(&out))?;
        loop {
            let n = f.read(&mut buf).map_err(io_err(zip))?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > MAX_EXTRACT_BYTES {
                return Err(LocalServerError::LimitExceeded(format!(
                    "archive expands to more than {MAX_EXTRACT_BYTES} bytes"
                )));
            }
            std::io::Write::write_all(&mut w, &buf[..n]).map_err(io_err(&out))?;
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_paths() {
        assert!(safe_entry_path("libraries/a.jar").is_some());
        assert!(safe_entry_path("../evil").is_none());
        assert!(safe_entry_path("a/../../evil").is_none());
        assert!(safe_entry_path("/abs").is_none());
        assert!(safe_entry_path("C:/x").is_none());
        assert!(safe_entry_path("a\\..\\..\\x").is_none());
        assert!(safe_entry_path("").is_none());
    }

    #[test]
    fn forge_targets() {
        let dir = tempfile::tempdir().unwrap();
        let args = dir.path().join("libraries/net/minecraftforge/forge/1.20.1-47.3.0");
        std::fs::create_dir_all(&args).unwrap();
        std::fs::write(args.join("win_args.txt"), "x").unwrap();
        assert_eq!(
            forge_launch_target(dir.path(), "1.20.1-47.3.0", false).unwrap(),
            LaunchTarget::ArgsFile {
                windows: "libraries/net/minecraftforge/forge/1.20.1-47.3.0/win_args.txt".into(),
                unix: "libraries/net/minecraftforge/forge/1.20.1-47.3.0/unix_args.txt".into()
            }
        );
        let old = tempfile::tempdir().unwrap();
        std::fs::write(old.path().join("forge-1.7.10-10.13.4.1614-1.7.10-universal.jar"), "x").unwrap();
        std::fs::write(old.path().join("forge-1.7.10-10.13.4.1614-1.7.10-installer.jar"), "x").unwrap();
        std::fs::write(old.path().join("minecraft_server.1.7.10.jar"), "x").unwrap();
        assert_eq!(
            forge_launch_target(old.path(), "1.7.10-10.13.4.1614-1.7.10", false).unwrap(),
            LaunchTarget::Jar { jar: "forge-1.7.10-10.13.4.1614-1.7.10-universal.jar".into() }
        );
        let neo = tempfile::tempdir().unwrap();
        let d = neo.path().join("libraries/net/neoforged/neoforge/21.1.77");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("unix_args.txt"), "x").unwrap();
        assert!(matches!(forge_launch_target(neo.path(), "21.1.77", true).unwrap(), LaunchTarget::ArgsFile { .. }));
        assert!(forge_launch_target(tempfile::tempdir().unwrap().path(), "21.1.77", true).is_err());
    }
}
