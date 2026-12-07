//! [`MetaClient`]: fetches metadata with an on-disk cache.
//!
//! Cache layout (`docs/01-architecture.md` §5.2):
//! - `meta/mojang/version_manifest_v2.json` (TTL, default 10 min);
//! - `meta/mojang/versions/<id>.json` (verified by the manifest SHA-1; immutable);
//! - `assets/indexes/<id>.json` (verified by SHA-1; read by the game itself);
//! - `meta/{fabric,quilt}/loaders/<game>.json` (TTL, default 1 h);
//! - `meta/{fabric,quilt}/profiles/<game>/<loader>.json` (immutable);
//! - `meta/forge/{maven-metadata.xml,promotions_slim.json}`, `meta/neoforge/*.json` (TTL);
//! - `meta/{forge,neoforge}/installed/<game>/<maven version>.json`: profiles written by the
//!   Forge/NeoForge installer in `hermes-launch` (read-only here).
//!
//! Without network it falls back to the cache (even if stale) and only fails when there is
//! no local copy.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use hermes_core::LoaderKind;
use hermes_net::HttpClient;
use hermes_store::DataDirs;

use crate::assets::AssetIndex;
use crate::error::{MetaError, Result};
use crate::loaders::{self, LoaderVersion};
use crate::manifest::{ManifestVersion, VersionManifest};
use crate::merge::{fold_chain, next_parent};
use crate::util::{encode_path_segment, is_safe_component, is_sha1_hex, sha1_hex};
use crate::version::VersionJson;

/// Metadata source URLs (configurable for tests and mirrors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaEndpoints {
    /// Full URL of `version_manifest_v2.json`.
    pub mojang_manifest: String,
    /// Fabric API base (no trailing slash), e.g. `https://meta.fabricmc.net`.
    pub fabric_meta: String,
    /// Quilt API base (no trailing slash), e.g. `https://meta.quiltmc.org`.
    pub quilt_meta: String,
    pub forge_maven_metadata: String,
    pub forge_promotions: String,
    /// Version list of the `net.neoforged:neoforge` artifact.
    pub neoforge_versions: String,
    /// Version list of the `net.neoforged:forge` artifact (NeoForge for 1.20.1).
    pub neoforge_legacy_versions: String,
}

impl Default for MetaEndpoints {
    fn default() -> Self {
        Self {
            mojang_manifest: "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json"
                .into(),
            fabric_meta: "https://meta.fabricmc.net".into(),
            quilt_meta: "https://meta.quiltmc.org".into(),
            forge_maven_metadata:
                "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml"
                    .into(),
            forge_promotions:
                "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json"
                    .into(),
            neoforge_versions:
                "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge"
                    .into(),
            neoforge_legacy_versions:
                "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/forge".into(),
        }
    }
}

/// How to treat the cache for TTL resources (manifest, loader lists).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CachePolicy {
    /// Use the cache within its TTL; otherwise fetch (falling back to a stale cache on failure).
    #[default]
    Normal,
    /// Ignore the TTL and fetch (falling back to the cache on failure).
    Refresh,
    /// Local cache only (offline mode).
    Offline,
}

#[derive(Debug, Clone)]
pub struct MetaClient {
    http: HttpClient,
    dirs: DataDirs,
    endpoints: MetaEndpoints,
    manifest_ttl: Duration,
    loader_ttl: Duration,
}

impl MetaClient {
    pub fn new(http: HttpClient, dirs: DataDirs) -> Self {
        Self {
            http,
            dirs,
            endpoints: MetaEndpoints::default(),
            manifest_ttl: Duration::from_secs(10 * 60),
            loader_ttl: Duration::from_secs(60 * 60),
        }
    }

    pub fn with_endpoints(mut self, endpoints: MetaEndpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    pub fn with_ttls(mut self, manifest: Duration, loaders: Duration) -> Self {
        self.manifest_ttl = manifest;
        self.loader_ttl = loaders;
        self
    }

    pub fn endpoints(&self) -> &MetaEndpoints {
        &self.endpoints
    }

    fn meta_dir(&self, source: &str) -> PathBuf {
        self.dirs.meta().join(source)
    }

    // ---------------------------------------------------------------- Mojang

    /// `version_manifest_v2.json`, with TTL.
    pub async fn manifest(&self, policy: CachePolicy) -> Result<VersionManifest> {
        let path = self.meta_dir("mojang").join("version_manifest_v2.json");
        let url = self.endpoints.mojang_manifest.clone();
        self.cached_ttl(&path, &url, self.manifest_ttl, policy, |b| {
            serde_json::from_slice::<VersionManifest>(b)
                .map_err(|e| MetaError::json("version manifest", e))
        })
        .await
    }

    /// Version JSON of a manifest entry, verified against the manifest SHA-1.
    pub async fn version_json(&self, entry: &ManifestVersion) -> Result<VersionJson> {
        let path = self
            .meta_dir("mojang")
            .join("versions")
            .join(format!("{}.json", safe(&entry.id)?));
        let bytes = self
            .cached_sha1(
                &path,
                &entry.url,
                &entry.sha1,
                &format!("version JSON {}", entry.id),
            )
            .await?;
        VersionJson::parse(&bytes)
    }

    /// Vanilla version JSON by id (looked up in the manifest).
    pub async fn version_json_by_id(&self, id: &str, policy: CachePolicy) -> Result<VersionJson> {
        let manifest = self.manifest(policy).await?;
        let entry = manifest
            .get(id)
            .ok_or_else(|| MetaError::UnknownVersion(id.to_owned()))?;
        self.version_json(entry).await
    }

    /// Resolves the `inheritsFrom` chain, fetching parents from the Mojang manifest.
    pub async fn resolve(&self, leaf: VersionJson) -> Result<VersionJson> {
        let mut chain = vec![leaf];
        let mut seen = HashSet::new();
        let mut manifest: Option<VersionManifest> = None;
        while let Some(parent_id) = next_parent(&chain, &mut seen)? {
            if manifest.is_none() {
                manifest = Some(self.manifest(CachePolicy::Normal).await?);
            }
            let entry = manifest
                .as_ref()
                .and_then(|m| m.get(&parent_id))
                .ok_or_else(|| MetaError::UnknownVersion(parent_id.clone()))?;
            chain.push(self.version_json(entry).await?);
        }
        Ok(fold_chain(chain))
    }

    /// Asset index of the (merged) version, stored at `assets/indexes/<id>.json`.
    pub async fn asset_index(&self, version: &VersionJson) -> Result<AssetIndex> {
        let r = version
            .asset_index
            .as_ref()
            .ok_or_else(|| MetaError::Invalid {
                what: format!("version JSON {}", version.id),
                message: "missing assetIndex".into(),
            })?;
        let path = self
            .dirs
            .assets()
            .join("indexes")
            .join(format!("{}.json", safe(&r.id)?));
        let bytes = self
            .cached_sha1(&path, &r.url, &r.sha1, &format!("asset index {}", r.id))
            .await?;
        AssetIndex::parse(&bytes)
    }

    // ---------------------------------------------------------------- Loaders

    /// Loader versions compatible with `game`, newest first. Vanilla → empty.
    pub async fn loader_versions(
        &self,
        kind: LoaderKind,
        game: &str,
        policy: CachePolicy,
    ) -> Result<Vec<LoaderVersion>> {
        match kind {
            LoaderKind::Vanilla => Ok(Vec::new()),
            LoaderKind::Fabric => {
                self.fabric_like_versions(
                    "fabric",
                    &self.endpoints.fabric_meta,
                    "v2",
                    game,
                    policy,
                    loaders::parse_fabric_loaders,
                )
                .await
            }
            LoaderKind::Quilt => {
                self.fabric_like_versions(
                    "quilt",
                    &self.endpoints.quilt_meta,
                    "v3",
                    game,
                    policy,
                    loaders::parse_quilt_loaders,
                )
                .await
            }
            LoaderKind::Forge => self.forge_versions(game, policy).await,
            LoaderKind::NeoForge => self.neoforge_versions(game, policy).await,
        }
    }

    /// Loader launch profile (partial version JSON with `inheritsFrom`).
    /// Forge/NeoForge: only the profile already produced by the installer
    /// (`hermes_launch::forge`); this method never runs the installer itself.
    pub async fn loader_profile(
        &self,
        kind: LoaderKind,
        game: &str,
        loader: &str,
    ) -> Result<VersionJson> {
        let (source, base, api) = match kind {
            LoaderKind::Fabric => ("fabric", &self.endpoints.fabric_meta, "v2"),
            LoaderKind::Quilt => ("quilt", &self.endpoints.quilt_meta, "v3"),
            LoaderKind::Vanilla => {
                return Err(MetaError::Unsupported(
                    "vanilla has no loader profile".into(),
                ));
            }
            // Forge/NeoForge: the installer (install_profile.json + processors in the sandbox)
            // is run by `hermes_launch::forge`, which caches the resulting profile here.
            LoaderKind::Forge | LoaderKind::NeoForge => {
                return self.installed_forge_like_profile(kind, game, loader).await;
            }
        };
        let path = self
            .meta_dir(source)
            .join("profiles")
            .join(safe(game)?)
            .join(format!("{}.json", safe(loader)?));
        let url = format!(
            "{}/{api}/versions/loader/{}/{}/profile/json",
            base.trim_end_matches('/'),
            encode_path_segment(game),
            encode_path_segment(loader)
        );
        // Profiles for an exact version are immutable: cache without TTL.
        let profile = self
            .cached_ttl(
                &path,
                &url,
                Duration::MAX,
                CachePolicy::Normal,
                VersionJson::parse,
            )
            .await?;
        if profile.inherits_from.as_deref() != Some(game) {
            tracing::warn!(id = %profile.id, inherits = ?profile.inherits_from, game, "loader profile inherits from an unexpected version");
        }
        Ok(profile)
    }

    /// Forge/NeoForge profile produced by `hermes_launch::forge` (see
    /// [`loaders::installed_profile_path`]). Not installed yet → [`MetaError::Unsupported`]
    /// (the caller must run the installer first).
    async fn installed_forge_like_profile(
        &self,
        kind: LoaderKind,
        game: &str,
        loader: &str,
    ) -> Result<VersionJson> {
        let path = loaders::installed_profile_path(&self.dirs.meta(), kind, game, loader)?;
        match read_cached(&path).await {
            Some((bytes, _)) => VersionJson::parse(&bytes),
            None => Err(MetaError::Unsupported(format!(
                "{kind} {loader} for {game} is not installed yet (run the installer first)"
            ))),
        }
    }

    /// Shortcut: loader profile already merged on top of vanilla.
    pub async fn resolved_loader_version(
        &self,
        kind: LoaderKind,
        game: &str,
        loader: &str,
    ) -> Result<VersionJson> {
        let profile = self.loader_profile(kind, game, loader).await?;
        self.resolve(profile).await
    }

    async fn fabric_like_versions(
        &self,
        source: &str,
        base: &str,
        api: &str,
        game: &str,
        policy: CachePolicy,
        parse: fn(&[u8]) -> Result<Vec<LoaderVersion>>,
    ) -> Result<Vec<LoaderVersion>> {
        let path = self
            .meta_dir(source)
            .join("loaders")
            .join(format!("{}.json", safe(game)?));
        let url = format!(
            "{}/{api}/versions/loader/{}",
            base.trim_end_matches('/'),
            encode_path_segment(game)
        );
        self.cached_ttl(&path, &url, self.loader_ttl, policy, parse)
            .await
    }

    async fn forge_versions(&self, game: &str, policy: CachePolicy) -> Result<Vec<LoaderVersion>> {
        let dir = self.meta_dir("forge");
        let xml = self
            .cached_ttl(
                &dir.join("maven-metadata.xml"),
                &self.endpoints.forge_maven_metadata,
                self.loader_ttl,
                policy,
                |b| {
                    String::from_utf8(b.to_vec()).map_err(|e| MetaError::Invalid {
                        what: "Forge maven-metadata.xml".into(),
                        message: e.to_string(),
                    })
                },
            )
            .await?;
        // Promotions are optional: without them we just don't mark recommended/latest.
        let promos = self
            .cached_ttl(
                &dir.join("promotions_slim.json"),
                &self.endpoints.forge_promotions,
                self.loader_ttl,
                policy,
                |b| {
                    serde_json::from_slice::<serde_json::Value>(b)
                        .map_err(|e| MetaError::json("Forge promotions", e))?;
                    Ok(b.to_vec())
                },
            )
            .await;
        let promos = match promos {
            Ok(p) => Some(p),
            Err(e) => {
                tracing::warn!(error = %e, "Forge promotions_slim.json unavailable");
                None
            }
        };
        loaders::parse_forge_versions(&xml, promos.as_deref(), game)
    }

    async fn neoforge_versions(
        &self,
        game: &str,
        policy: CachePolicy,
    ) -> Result<Vec<LoaderVersion>> {
        let dir = self.meta_dir("neoforge");
        if loaders::neoforge_prefix(game).is_some() {
            let game = game.to_owned();
            self.cached_ttl(
                &dir.join("neoforge.json"),
                &self.endpoints.neoforge_versions,
                self.loader_ttl,
                policy,
                move |b| loaders::parse_neoforge_versions(b, &game),
            )
            .await
        } else if game == "1.20.1" {
            self.cached_ttl(
                &dir.join("forge.json"),
                &self.endpoints.neoforge_legacy_versions,
                self.loader_ttl,
                policy,
                |b| loaders::parse_neoforge_legacy_versions(b, "1.20.1"),
            )
            .await
        } else {
            Ok(Vec::new())
        }
    }

    // ---------------------------------------------------------------- Cache

    /// TTL resource: fresh cache → network → stale cache. Writes only after `parse` accepts it.
    async fn cached_ttl<T>(
        &self,
        path: &Path,
        url: &str,
        ttl: Duration,
        policy: CachePolicy,
        parse: impl Fn(&[u8]) -> Result<T>,
    ) -> Result<T> {
        let cached = read_cached(path).await;
        if let Some((bytes, modified)) = &cached {
            let fresh = modified.elapsed().map(|age| age < ttl).unwrap_or(false);
            if policy == CachePolicy::Offline || (policy == CachePolicy::Normal && fresh) {
                match parse(bytes) {
                    Ok(v) => return Ok(v),
                    Err(e) => {
                        tracing::warn!(path = %path.display(), error = %e, "corrupt metadata cache; fetching again")
                    }
                }
            }
        }
        if policy == CachePolicy::Offline {
            return Err(MetaError::NotCached(url.to_owned()));
        }
        let fetched = async {
            let bytes = self.http.get_bytes(url).await?;
            let value = parse(&bytes)?;
            write_cache(path, bytes).await?;
            Ok::<T, MetaError>(value)
        }
        .await;
        match fetched {
            Ok(v) => Ok(v),
            Err(err) => {
                if let Some((bytes, _)) = cached
                    && let Ok(v) = parse(&bytes)
                {
                    tracing::warn!(url, error = %err, "failed to refresh metadata; using local cache");
                    return Ok(v);
                }
                Err(err)
            }
        }
    }

    /// SHA-1-addressed resource: use the cache if the hash matches; otherwise download and verify.
    async fn cached_sha1(
        &self,
        path: &Path,
        url: &str,
        expected: &str,
        what: &str,
    ) -> Result<Vec<u8>> {
        if !is_sha1_hex(expected) {
            return Err(MetaError::Invalid {
                what: what.to_owned(),
                message: format!("invalid SHA-1: {expected}"),
            });
        }
        if let Some((bytes, _)) = read_cached(path).await {
            if sha1_hex(&bytes).eq_ignore_ascii_case(expected) {
                return Ok(bytes);
            }
            tracing::warn!(path = %path.display(), "cached file SHA-1 mismatch; downloading again");
        }
        let bytes = self.http.get_bytes(url).await?;
        let actual = sha1_hex(&bytes);
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(MetaError::HashMismatch {
                what: what.to_owned(),
                expected: expected.to_owned(),
                actual,
            });
        }
        write_cache(path, bytes.clone()).await?;
        Ok(bytes)
    }
}

fn safe(component: &str) -> Result<&str> {
    if is_safe_component(component) {
        Ok(component)
    } else {
        Err(MetaError::UnsafePath(component.to_owned()))
    }
}

async fn read_cached(path: &Path) -> Option<(Vec<u8>, SystemTime)> {
    let meta = tokio::fs::metadata(path).await.ok()?;
    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let bytes = tokio::fs::read(path).await.ok()?;
    Some((bytes, modified))
}

async fn write_cache(path: &Path, bytes: Vec<u8>) -> Result<()> {
    let owned = path.to_owned();
    tokio::task::spawn_blocking(move || hermes_store::write_atomic(&owned, &bytes))
        .await
        .map_err(|e| MetaError::Io {
            path: path.to_owned(),
            source: std::io::Error::other(e),
        })??;
    Ok(())
}
