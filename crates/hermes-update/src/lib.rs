//! Signed self-update of the launcher (`docs/06-release.md`).
//!
//! Flow: [`Updater::check`] downloads the release manifest (`latest.json`) and its minisign signature,
//! verifies the signature with the public key embedded in the binary *before* parsing, validates the
//! manifest (schema, channel, expiry, URLs, hashes) and compares versions (downgrades are never
//! offered). [`Updater::download`] fetches the package for this platform through `hermes-net`
//! (size + SHA-256 verified, atomic write) and stages it with a `pending.json` record.
//! [`apply`] re-verifies the staged file and hands over to the installer (silent) or swaps the
//! portable executable (with rollback); the caller then exits. On the next start,
//! [`finish_previous_update`] removes the old executable and [`Updater::cleanup_staged`] the
//! staged files.
//!
//! This crate has no UI: errors implement [`hermes_core::Localize`] (`update-*` Fluent ids).

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod apply;
mod manifest;
pub mod minisign;

use std::path::{Path, PathBuf};

use hermes_core::{Localize, Message, UpdateChannel};
use hermes_net::{DownloadSpec, Downloader, Hash, HttpClient, NetError};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;

pub use apply::{
    INSTALLER_MARKER, InstallKind, OLD_EXE_SUFFIX, PORTABLE_MARKER, apply, detect_install_kind,
    finish_previous_update, swap_executable,
};
pub use manifest::{
    Asset, MANIFEST_FILE, MANIFEST_SCHEMA, MAX_ASSET_SIZE, Manifest, PlatformAssets,
    SIGNATURE_FILE, UpdateInfo, current_platform,
};
pub use minisign::{PublicKey, SecretKey, SignatureBox, SignatureError};
pub use semver;

/// GitHub repository that publishes the releases.
pub const GITHUB_REPO: &str = "BrunoMoraes-Z/HermesClient";
/// Committed release public key (minisign `.pub` format). Contains only comments until the
/// maintainer generates the key (see `docs/06-release.md`).
const EMBEDDED_PUBLIC_KEY: &str = include_str!("../keys/release.pub");
/// Size limits of the manifest and its signature.
const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_SIGNATURE_BYTES: usize = 4 * 1024;
const PENDING_FILE: &str = "pending.json";

/// Public key embedded at build time: `HERMES_UPDATE_PUBKEY` (build environment) if set, else
/// `keys/release.pub`. `None` when no key is configured: updates are then disabled.
pub fn embedded_public_key() -> Option<PublicKey> {
    let text = option_env!("HERMES_UPDATE_PUBKEY")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(EMBEDDED_PUBLIC_KEY);
    PublicKey::parse(text).ok()
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error("no update signing key is embedded in this build")]
    NoPublicKey,
    #[error("release manifest signature rejected: {0}")]
    Signature(#[from] SignatureError),
    #[error("invalid release manifest: {0}")]
    InvalidManifest(String),
    #[error("unsupported release manifest schema {0}")]
    UnsupportedManifest(u32),
    #[error("the release manifest has expired")]
    ManifestExpired,
    #[error("the release manifest is a pre-release but the stable channel is selected")]
    ChannelMismatch,
    #[error("no published release was found")]
    NoRelease,
    #[error("refusing to install {offered} over {current} (not newer)")]
    Downgrade { current: String, offered: String },
    #[error("the release has no package for this platform and installation type")]
    NoPackage,
    #[error("this copy was not installed by the installer or the portable package")]
    NotManaged,
    #[error("applying updates is not supported on this platform")]
    Unsupported,
    #[error("the staged update failed its integrity check")]
    Integrity,
    #[error("invalid update package: {0}")]
    BadPackage(String),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("operation cancelled")]
    Cancelled,
}

impl UpdateError {
    pub(crate) fn io(path: &Path, source: std::io::Error) -> Self {
        UpdateError::Io {
            path: path.display().to_string(),
            source,
        }
    }
}

impl Localize for UpdateError {
    fn message(&self) -> Message {
        match self {
            UpdateError::Net(e) => e.message(),
            UpdateError::NoPublicKey => Message::new("update-no-key"),
            UpdateError::Signature(_) => Message::new("update-bad-signature"),
            UpdateError::InvalidManifest(_) | UpdateError::UnsupportedManifest(_) => {
                Message::new("update-bad-manifest")
            }
            UpdateError::ManifestExpired => Message::new("update-manifest-expired"),
            UpdateError::ChannelMismatch => Message::new("update-channel-mismatch"),
            UpdateError::NoRelease => Message::new("update-no-release"),
            UpdateError::Downgrade { current, offered } => Message::new("update-downgrade")
                .arg("current", current.as_str())
                .arg("offered", offered.as_str()),
            UpdateError::NoPackage => Message::new("update-no-package"),
            UpdateError::NotManaged => Message::new("update-not-managed"),
            UpdateError::Unsupported => Message::new("update-unsupported"),
            UpdateError::Integrity => Message::new("update-integrity"),
            UpdateError::BadPackage(_) => Message::new("update-bad-package"),
            UpdateError::Io { path, .. } => Message::new("update-io").arg("path", path.as_str()),
            UpdateError::Cancelled => Message::new("update-cancelled"),
        }
    }
}

pub type Result<T, E = UpdateError> = std::result::Result<T, E>;

/// Where the manifests are published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseEndpoints {
    /// Manifest of the newest stable release (GitHub's `releases/latest/download/` redirect);
    /// the signature is at the same URL + `.minisig`.
    pub stable_manifest: String,
    /// GitHub REST "list releases" endpoint, used by the pre-release channel.
    pub releases_api: String,
}

impl ReleaseEndpoints {
    /// Endpoints of a GitHub repository (`owner/name`).
    pub fn github(repo: &str) -> Self {
        Self::with_hosts("https://github.com", "https://api.github.com", repo)
    }

    /// Same layout on other hosts (tests use a local fake server).
    pub fn with_hosts(web: &str, api: &str, repo: &str) -> Self {
        let web = web.trim_end_matches('/');
        let api = api.trim_end_matches('/');
        Self {
            stable_manifest: format!("{web}/{repo}/releases/latest/download/{MANIFEST_FILE}"),
            releases_api: format!("{api}/repos/{repo}/releases?per_page=30"),
        }
    }
}

impl Default for ReleaseEndpoints {
    fn default() -> Self {
        Self::github(GITHUB_REPO)
    }
}

#[derive(Debug, Clone)]
pub struct UpdaterConfig {
    pub current_version: Version,
    pub channel: UpdateChannel,
    /// Platform id ([`current_platform`]).
    pub platform: String,
    pub public_key: PublicKey,
    pub endpoints: ReleaseEndpoints,
    /// Directory for staged packages (e.g. `<data root>/updates`).
    pub staging_dir: PathBuf,
}

/// Result of [`Updater::check`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    /// Nothing newer than the running version (`latest` is what the server offers).
    UpToDate {
        latest: Version,
    },
    Available(UpdateInfo),
}

/// Package flavour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PackageKind {
    Installer,
    Portable,
}

/// A downloaded, verified package waiting for [`apply`] (`<staging>/pending.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedUpdate {
    pub version: String,
    pub kind: PackageKind,
    pub file: PathBuf,
    pub size: u64,
    pub sha256: String,
}

impl StagedUpdate {
    pub fn version(&self) -> Option<Version> {
        Version::parse(&self.version).ok()
    }

    /// Re-hashes the staged file (blocking). Called again right before applying.
    pub fn verify(&self) -> Result<()> {
        let mut f = std::fs::File::open(&self.file).map_err(|e| UpdateError::io(&self.file, e))?;
        let mut h = sha2::Sha256::new();
        let n = std::io::copy(&mut f, &mut h).map_err(|e| UpdateError::io(&self.file, e))?;
        if n != self.size || hex::encode(h.finalize()) != self.sha256 {
            return Err(UpdateError::Integrity);
        }
        Ok(())
    }
}

/// Checks, downloads and stages updates. Cheap to clone pieces into tasks.
#[derive(Debug, Clone)]
pub struct Updater {
    http: HttpClient,
    downloader: Downloader,
    cfg: UpdaterConfig,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

impl Updater {
    pub fn new(http: HttpClient, cfg: UpdaterConfig) -> Self {
        let downloader = Downloader::new(http.clone(), 1);
        Self {
            http,
            downloader,
            cfg,
        }
    }

    pub fn config(&self) -> &UpdaterConfig {
        &self.cfg
    }

    /// Downloads, verifies and validates the manifest of the configured channel.
    pub async fn fetch_manifest(&self) -> Result<UpdateInfo> {
        let (manifest_url, sig_url) = match self.cfg.channel {
            UpdateChannel::Stable => {
                let m = self.cfg.endpoints.stable_manifest.clone();
                let s = format!("{m}.minisig");
                (m, s)
            }
            UpdateChannel::Prerelease => self.newest_release_manifest().await?,
        };
        let sig = self.http.get_bytes(&sig_url).await?;
        if sig.len() > MAX_SIGNATURE_BYTES {
            return Err(SignatureError::Malformed("signature").into());
        }
        let sig = SignatureBox::parse(&String::from_utf8_lossy(&sig))?;
        let bytes = self.http.get_bytes(&manifest_url).await?;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(UpdateError::InvalidManifest("manifest too large".into()));
        }
        // Verify before parsing: unsigned bytes never reach the JSON parser.
        self.cfg.public_key.verify(&bytes, &sig)?;
        Manifest::from_slice(&bytes)?.validate(
            self.cfg.channel,
            &self.cfg.platform,
            OffsetDateTime::now_utc(),
        )
    }

    /// Manifest/signature URLs of the newest non-draft release (pre-releases included) that
    /// publishes both files. The tag only orders candidates; the signed manifest is authoritative.
    async fn newest_release_manifest(&self) -> Result<(String, String)> {
        let releases: Vec<GhRelease> = self
            .http
            .get_json_with_headers(
                &self.cfg.endpoints.releases_api,
                &[("Accept", "application/vnd.github+json")],
            )
            .await?;
        let mut best: Option<(Version, String, String)> = None;
        for r in releases.into_iter().filter(|r| !r.draft) {
            let Ok(v) = Version::parse(r.tag_name.trim_start_matches('v')) else {
                continue;
            };
            let url = |name: &str| {
                r.assets
                    .iter()
                    .find(|a| a.name == name)
                    .map(|a| a.browser_download_url.clone())
            };
            let (Some(m), Some(s)) = (url(MANIFEST_FILE), url(SIGNATURE_FILE)) else {
                continue;
            };
            if manifest::check_url(&m).is_err() || manifest::check_url(&s).is_err() {
                continue;
            }
            if best.as_ref().is_none_or(|(b, _, _)| v > *b) {
                best = Some((v, m, s));
            }
        }
        best.map(|(_, m, s)| (m, s)).ok_or(UpdateError::NoRelease)
    }

    /// Checks for a newer version. Never offers the running version or an older one.
    pub async fn check(&self) -> Result<CheckOutcome> {
        let info = self.fetch_manifest().await?;
        if info.version > self.cfg.current_version {
            Ok(CheckOutcome::Available(info))
        } else {
            Ok(CheckOutcome::UpToDate {
                latest: info.version,
            })
        }
    }

    /// Downloads the `kind` package of `info` into the staging directory (size and SHA-256
    /// verified) and records it in `pending.json`. `on_progress(done, total)` reports bytes.
    pub async fn download(
        &self,
        info: &UpdateInfo,
        kind: PackageKind,
        cancel: &CancellationToken,
        on_progress: &mut (dyn FnMut(u64, u64) + Send),
    ) -> Result<StagedUpdate> {
        if info.version <= self.cfg.current_version {
            return Err(UpdateError::Downgrade {
                current: self.cfg.current_version.to_string(),
                offered: info.version.to_string(),
            });
        }
        let assets = info.assets.as_ref().ok_or(UpdateError::NoPackage)?;
        let asset = match kind {
            PackageKind::Installer => assets.installer.as_ref(),
            PackageKind::Portable => assets.portable.as_ref(),
        }
        .ok_or(UpdateError::NoPackage)?;
        let dir = &self.cfg.staging_dir;
        std::fs::create_dir_all(dir).map_err(|e| UpdateError::io(dir, e))?;
        // Only one staged update at a time.
        self.cleanup_staged_except(None);
        // The file name comes from the validated SemVer, never from the URL.
        let file = dir.join(match kind {
            PackageKind::Installer => format!("hermes-{}-setup.exe", info.version),
            PackageKind::Portable => format!("hermes-{}-portable.zip", info.version),
        });
        let spec = DownloadSpec {
            url: asset.url.clone(),
            dest: file.clone(),
            hash: Some(Hash::Sha256(asset.sha256.clone())),
            size: Some(asset.size),
        };
        let total = asset.size;
        on_progress(0, total);
        let mut cb = |done: u64| on_progress(done, total);
        self.downloader
            .download_one(&spec, cancel, &mut cb)
            .await
            .map_err(|e| match e {
                NetError::Cancelled => UpdateError::Cancelled,
                e => UpdateError::Net(e),
            })?;
        let staged = StagedUpdate {
            version: info.version.to_string(),
            kind,
            file,
            size: asset.size,
            sha256: asset.sha256.clone(),
        };
        let pending = dir.join(PENDING_FILE);
        let json = serde_json::to_vec_pretty(&staged)
            .map_err(|e| UpdateError::InvalidManifest(e.to_string()))?;
        std::fs::write(&pending, json).map_err(|e| UpdateError::io(&pending, e))?;
        Ok(staged)
    }

    /// The staged update, if it is newer than the running version and its file still exists.
    pub fn staged(&self) -> Option<StagedUpdate> {
        let text = std::fs::read(self.cfg.staging_dir.join(PENDING_FILE)).ok()?;
        let staged: StagedUpdate = serde_json::from_slice(&text).ok()?;
        let newer = staged
            .version()
            .is_some_and(|v| v > self.cfg.current_version);
        // Only files we put in the staging directory are ever executed.
        let inside = staged.file.parent() == Some(self.cfg.staging_dir.as_path());
        (newer && inside && staged.file.is_file()).then_some(staged)
    }

    /// Removes staged files that are no longer useful (already installed or stale).
    pub fn cleanup_staged(&self) {
        let keep = self.staged().map(|s| s.file);
        self.cleanup_staged_except(keep.as_deref());
    }

    fn cleanup_staged_except(&self, keep: Option<&Path>) {
        let Ok(rd) = std::fs::read_dir(&self.cfg.staging_dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if Some(p.as_path()) == keep || (keep.is_some() && e.file_name() == PENDING_FILE) {
                continue;
            }
            let r = if p.is_dir() {
                std::fs::remove_dir_all(&p)
            } else {
                std::fs::remove_file(&p)
            };
            if let Err(err) = r {
                tracing::debug!("could not remove {}: {err}", p.display());
            }
        }
    }
}

#[cfg(test)]
mod locale_tests {
    fn ids(ftl: &str) -> Vec<&str> {
        let mut v: Vec<&str> = ftl
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with(' ') && l.contains(" = "))
            .filter_map(|l| l.split(" = ").next())
            .collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn locales_have_the_same_ids_and_cover_emitted_messages() {
        let en = ids(include_str!("../locales/en-US/hermes-update.ftl"));
        let pt = ids(include_str!("../locales/pt-BR/hermes-update.ftl"));
        assert_eq!(en, pt);
        for id in EMITTED {
            assert!(en.contains(id), "missing Fluent id {id}");
        }
    }

    const EMITTED: &[&str] = &[
        "update-no-key",
        "update-bad-signature",
        "update-bad-manifest",
        "update-manifest-expired",
        "update-channel-mismatch",
        "update-no-release",
        "update-downgrade",
        "update-no-package",
        "update-not-managed",
        "update-unsupported",
        "update-integrity",
        "update-bad-package",
        "update-io",
        "update-cancelled",
    ];

    #[test]
    fn committed_key_file_parses_or_is_a_placeholder() {
        // Either a valid key or only comments (no key configured yet): never a broken key.
        let text = super::EMBEDDED_PUBLIC_KEY;
        let has_key_line = text.lines().any(|l| {
            let l = l.trim();
            !l.is_empty() && !l.starts_with('#') && !l.starts_with("untrusted comment:")
        });
        assert_eq!(has_key_line, super::PublicKey::parse(text).is_ok());
    }
}
