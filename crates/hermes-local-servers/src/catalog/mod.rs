//! Version catalogs: for each [`ServerKind`], the Minecraft versions it supports, the builds of
//! a version and how to download/install a build (URL + hash).
//!
//! All metadata goes through `hermes-net` ([`HttpCache`]: on-disk cache with revalidation and
//! offline fallback) with a size cap ([`MAX_METADATA_BYTES`]). Mojang and loader metadata reuse
//! [`MetaClient`] (SHA-1 verified version JSONs).
//!
//! | Kind | Source (public API) | Hash |
//! | --- | --- | --- |
//! | Vanilla | `piston-meta.mojang.com` manifest → version JSON `downloads.server` | SHA-1 |
//! | Paper, Folia | `fill.papermc.io/v3` | SHA-256 |
//! | Purpur | `api.purpurmc.org/v2` | MD5 + TOFU SHA-256 pin |
//! | Fabric | `meta.fabricmc.net/v2` server launcher (+ vanilla `server.jar`) | TOFU (launcher), SHA-1 (vanilla) |
//! | Forge, NeoForge | official Maven installers (`.sha1` sidecar) | SHA-1 |
//! | Mohist, Youer, Banner | `api.mohistmc.com` | SHA-256 |
//! | Magma, Crucible, Thermos, Arclight | GitHub Releases API | SHA-256 asset `digest` when GitHub has one, else TOFU |

mod github;
mod mohist;
mod paper;
mod purpur;

use std::time::Duration;

use hermes_core::LoaderKind;
use hermes_meta::{CachePolicy, MetaClient, VersionType};
use hermes_net::HttpCache;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::{LocalServerError, Result};
use crate::kind::ServerKind;

pub use github::{ARCLIGHT_REPO, CRUCIBLE_REPO, MAGMA_REPOS, THERMOS_REPO};

/// Cap for any metadata response.
pub const MAX_METADATA_BYTES: usize = 8 * 1024 * 1024;

/// API base URLs (no trailing slash; configurable for tests and mirrors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEndpoints {
    pub paper_fill: String,
    pub purpur: String,
    pub mohist: String,
    pub github_api: String,
    pub forge_maven: String,
    pub neoforge_maven: String,
}

impl Default for CatalogEndpoints {
    fn default() -> Self {
        Self {
            paper_fill: "https://fill.papermc.io/v3".into(),
            purpur: "https://api.purpurmc.org/v2".into(),
            mohist: "https://api.mohistmc.com".into(),
            github_api: "https://api.github.com".into(),
            forge_maven: "https://maven.minecraftforge.net".into(),
            neoforge_maven: "https://maven.neoforged.net/releases".into(),
        }
    }
}

/// A Minecraft version a server kind supports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameVersion {
    pub id: String,
    /// Snapshot / pre-release / release candidate.
    pub snapshot: bool,
    /// Minimum Java major when the source says so (Paper); otherwise from the version JSON at
    /// install time.
    pub java_major: Option<u32>,
}

/// A build of a server kind for one Minecraft version, newest first in lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerBuild {
    /// What [`Catalog::resolve`] takes (`232`, `0.16.10`, `47.3.0`, `v5.4`, `1003`).
    pub id: String,
    pub stable: bool,
    /// Recommended/promoted by the project.
    pub recommended: bool,
    /// RFC 3339 time, when known.
    pub time: Option<String>,
    /// Underlying loader version for hybrids (`forge 47.4.29`).
    pub note: Option<String>,
}

/// How a download is verified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "hex", rename_all = "kebab-case")]
pub enum Integrity {
    Sha1(String),
    Sha256(String),
    /// Published MD5 (weak): verified, and the SHA-256 is pinned on first download (TOFU).
    Md5(String),
    /// No published hash: trust on first use, SHA-256 pinned per URL.
    Tofu,
}

/// One file to download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub url: String,
    /// File name inside the server folder.
    pub file_name: String,
    pub size: Option<u64>,
    pub integrity: Integrity,
}

/// What the installer does with the artifacts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum InstallPlan {
    /// A runnable server jar.
    Jar { jar: Artifact },
    /// A runnable jar plus a libraries zip extracted into the server folder (Crucible).
    JarWithLibraries { jar: Artifact, libraries: Artifact },
    /// Fabric server launcher + the vanilla `server.jar` it loads.
    FabricLauncher { launcher: Artifact, vanilla: Artifact },
    /// Forge/NeoForge installer run with `--installServer`. `vanilla` is pre-placed as
    /// `minecraft_server.<game>.jar` for old installers whose download URL is gone.
    ForgeInstaller { installer: Artifact, maven_version: String, neoforge: bool, vanilla: Option<Artifact> },
    /// Forge 1.3.2–1.5.2 ("jar-mod era", no installer): the `universal.zip` is merged into the
    /// vanilla server jar and FML's runtime files are placed in `lib/`.
    ForgeJarMod { vanilla: Artifact, universal: Artifact, maven_version: String },
}

/// Everything needed to install one build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedServer {
    pub kind: ServerKind,
    pub game: String,
    pub build: String,
    pub plan: InstallPlan,
    /// Java major to run it with.
    pub java_major: u32,
    /// Forge-era servers that break on Java 9+.
    pub java8_only: bool,
}

/// The catalog service (cheap to clone).
#[derive(Debug, Clone)]
pub struct Catalog {
    cache: HttpCache,
    meta: MetaClient,
    endpoints: CatalogEndpoints,
    ttl: Duration,
}

impl Catalog {
    pub fn new(cache: HttpCache, meta: MetaClient) -> Self {
        Self { cache, meta, endpoints: CatalogEndpoints::default(), ttl: Duration::from_secs(30 * 60) }
    }

    pub fn with_endpoints(mut self, endpoints: CatalogEndpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    /// Freshness window of cached metadata (default 30 min).
    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    pub fn endpoints(&self) -> &CatalogEndpoints {
        &self.endpoints
    }

    pub fn meta(&self) -> &MetaClient {
        &self.meta
    }

    pub(crate) async fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        let c = self.cache.get_bytes_cached(url, self.ttl).await?;
        if c.value.len() > MAX_METADATA_BYTES {
            return Err(LocalServerError::LimitExceeded(format!(
                "{url}: metadata larger than {MAX_METADATA_BYTES} bytes"
            )));
        }
        Ok(c.value)
    }

    pub(crate) async fn get_json<T: DeserializeOwned>(&self, url: &str, source: &'static str) -> Result<T> {
        let bytes = self.get_bytes(url).await?;
        serde_json::from_slice(&bytes).map_err(|e| LocalServerError::bad_meta(source, e))
    }

    /// Minecraft versions supported by `kind`, newest first. Snapshots are included only with
    /// `include_snapshots`.
    pub async fn game_versions(&self, kind: ServerKind, include_snapshots: bool) -> Result<Vec<GameVersion>> {
        let mut all = match kind {
            ServerKind::Vanilla => self.vanilla_versions().await?,
            ServerKind::Paper | ServerKind::Folia => self.paper_versions(kind).await?,
            ServerKind::Purpur => self.purpur_versions().await?,
            ServerKind::Fabric => self.fabric_versions().await?,
            ServerKind::Forge => self.forge_versions().await?,
            ServerKind::NeoForge => self.neoforge_versions().await?,
            ServerKind::Mohist | ServerKind::Youer | ServerKind::Banner => self.mohist_versions(kind).await?,
            ServerKind::Magma | ServerKind::Crucible | ServerKind::Thermos => github::fixed_versions(kind),
            ServerKind::ArclightForge | ServerKind::ArclightNeoForge | ServerKind::ArclightFabric => {
                self.arclight_versions(kind).await?
            }
        };
        if !include_snapshots {
            all.retain(|v| !v.snapshot);
        }
        Ok(all)
    }

    /// Builds of `kind` for `game`, newest first. Vanilla has a single implicit build
    /// (`"release"`).
    pub async fn builds(&self, kind: ServerKind, game: &str) -> Result<Vec<ServerBuild>> {
        check_id(game)?;
        let builds = match kind {
            ServerKind::Vanilla => {
                vec![ServerBuild { id: "release".into(), stable: true, recommended: true, time: None, note: None }]
            }
            ServerKind::Paper | ServerKind::Folia => self.paper_builds(kind, game).await?,
            ServerKind::Purpur => self.purpur_builds(game).await?,
            ServerKind::Fabric | ServerKind::Forge | ServerKind::NeoForge => {
                let loader = kind.mod_loader().unwrap_or(LoaderKind::Fabric);
                self.meta
                    .loader_versions(loader, game, CachePolicy::Normal)
                    .await?
                    .into_iter()
                    .map(|l| ServerBuild {
                        id: if kind == ServerKind::Forge { l.maven_version } else { l.version },
                        stable: l.stable,
                        recommended: l.recommended,
                        time: None,
                        note: None,
                    })
                    .collect()
            }
            ServerKind::Mohist | ServerKind::Youer | ServerKind::Banner => self.mohist_builds(kind, game).await?,
            ServerKind::Magma | ServerKind::Crucible | ServerKind::Thermos => self.github_builds(kind, game).await?,
            ServerKind::ArclightForge | ServerKind::ArclightNeoForge | ServerKind::ArclightFabric => {
                self.github_builds(kind, game).await?
            }
        };
        if builds.is_empty() {
            return Err(LocalServerError::UnsupportedVersion { kind, game: game.to_owned() });
        }
        Ok(builds)
    }

    /// Download plan of one build (`build = None`: newest stable build).
    pub async fn resolve(&self, kind: ServerKind, game: &str, build: Option<&str>) -> Result<ResolvedServer> {
        check_id(game)?;
        let build = match build {
            Some(b) => {
                check_id(b)?;
                b.to_owned()
            }
            None => {
                let builds = self.builds(kind, game).await?;
                builds
                    .iter()
                    .find(|b| b.recommended)
                    .or_else(|| builds.iter().find(|b| b.stable))
                    .or_else(|| builds.first())
                    .map(|b| b.id.clone())
                    .ok_or_else(|| LocalServerError::UnsupportedVersion { kind, game: game.to_owned() })?
            }
        };
        let vanilla_java = self.vanilla_java_major(game).await;
        let (plan, api_java) = match kind {
            ServerKind::Vanilla => (InstallPlan::Jar { jar: self.vanilla_server(game, "server.jar").await? }, None),
            ServerKind::Paper | ServerKind::Folia => self.paper_resolve(kind, game, &build).await?,
            ServerKind::Purpur => (self.purpur_resolve(game, &build).await?, None),
            ServerKind::Fabric => (self.fabric_resolve(game, &build).await?, None),
            ServerKind::Forge | ServerKind::NeoForge => (self.forge_resolve(kind, game, &build).await?, None),
            ServerKind::Mohist | ServerKind::Youer | ServerKind::Banner => {
                (self.mohist_resolve(kind, game, &build).await?, None)
            }
            _ => (self.github_resolve(kind, game, &build).await?, None),
        };
        let loader = kind.mod_loader().unwrap_or(LoaderKind::Vanilla);
        let java8_only = matches!(loader, LoaderKind::Forge | LoaderKind::NeoForge)
            && hermes_java::requires_java8_only(LoaderKind::Forge, game);
        let java_major = if java8_only { 8 } else { api_java.unwrap_or(0).max(vanilla_java.unwrap_or(8)) };
        Ok(ResolvedServer { kind, game: game.to_owned(), build, plan, java_major, java8_only })
    }

    // ------------------------------------------------------------------ Mojang

    async fn vanilla_versions(&self) -> Result<Vec<GameVersion>> {
        let manifest = self.meta.manifest(CachePolicy::Normal).await?;
        // Oldest version with a server jar in the manifest (1.2.5, 2012-03-29); older
        // releases, alphas and betas have none (verified 2026-12).
        let cutoff = manifest.get("1.2.5").map(|v| v.release_time.clone());
        Ok(manifest
            .versions
            .iter()
            .filter(|v| matches!(v.kind, VersionType::Release | VersionType::Snapshot))
            .filter(|v| {
                cutoff.as_deref().is_none_or(|c| {
                    hermes_meta::manifest::compare_release_time(&v.release_time, c)
                        .is_none_or(|o| o != std::cmp::Ordering::Less)
                })
            })
            .map(|v| GameVersion { id: v.id.clone(), snapshot: v.kind == VersionType::Snapshot, java_major: None })
            .collect())
    }

    /// Java major from the vanilla version JSON (`None` when the version is unknown to Mojang).
    pub async fn vanilla_java_major(&self, game: &str) -> Option<u32> {
        let v = self.meta.version_json_by_id(game, CachePolicy::Normal).await.ok()?;
        Some(hermes_meta::required_java_major(&v))
    }

    /// `downloads.server` of the vanilla version JSON (SHA-1 verified).
    pub async fn vanilla_server(&self, game: &str, file_name: &str) -> Result<Artifact> {
        let v = self.meta.version_json_by_id(game, CachePolicy::Normal).await?;
        let d = v.downloads.get("server").ok_or_else(|| LocalServerError::NoServerJar { game: game.to_owned() })?;
        let sha1 =
            d.sha1.clone().ok_or_else(|| LocalServerError::bad_meta("Mojang", "server download without sha1"))?;
        Ok(Artifact {
            url: https_url(&d.url)?,
            file_name: file_name.to_owned(),
            size: d.size,
            integrity: Integrity::Sha1(sha1),
        })
    }

    /// Release time of `game` in the manifest (for [`crate::eula::eula_required`]).
    pub async fn release_time(&self, game: &str) -> Option<String> {
        let m = self.meta.manifest(CachePolicy::Normal).await.ok()?;
        m.get(game).map(|v| v.release_time.clone())
    }

    // ------------------------------------------------------------------ Fabric

    async fn fabric_versions(&self) -> Result<Vec<GameVersion>> {
        #[derive(Deserialize)]
        struct Game {
            version: String,
            stable: bool,
        }
        let url = format!("{}/v2/versions/game", self.meta.endpoints().fabric_meta.trim_end_matches('/'));
        let games: Vec<Game> = self.get_json(&url, "Fabric meta").await?;
        Ok(games.into_iter().map(|g| GameVersion { id: g.version, snapshot: !g.stable, java_major: None }).collect())
    }

    async fn fabric_resolve(&self, game: &str, loader: &str) -> Result<InstallPlan> {
        #[derive(Deserialize)]
        struct Installer {
            version: String,
            stable: bool,
        }
        let base = self.meta.endpoints().fabric_meta.trim_end_matches('/').to_owned();
        let installers: Vec<Installer> = self.get_json(&format!("{base}/v2/versions/installer"), "Fabric meta").await?;
        let installer = installers
            .iter()
            .find(|i| i.stable)
            .or_else(|| installers.first())
            .ok_or_else(|| LocalServerError::bad_meta("Fabric meta", "no installer versions"))?;
        check_id(&installer.version)?;
        let known = self.meta.loader_versions(LoaderKind::Fabric, game, CachePolicy::Normal).await?;
        if !known.iter().any(|l| l.version == loader) {
            return Err(LocalServerError::BuildNotFound {
                kind: ServerKind::Fabric,
                game: game.to_owned(),
                build: loader.to_owned(),
            });
        }
        let launcher = Artifact {
            url: format!(
                "{base}/v2/versions/loader/{}/{}/{}/server/jar",
                enc(game),
                enc(loader),
                enc(&installer.version)
            ),
            file_name: "fabric-server-launch.jar".into(),
            size: None,
            // meta.fabricmc.net publishes no hash for the generated launcher jar.
            integrity: Integrity::Tofu,
        };
        let vanilla = self.vanilla_server(game, "server.jar").await?;
        Ok(InstallPlan::FabricLauncher { launcher, vanilla })
    }

    // ------------------------------------------------------------- Forge family

    async fn forge_versions(&self) -> Result<Vec<GameVersion>> {
        let url = self.meta.endpoints().forge_maven_metadata.clone();
        let xml = String::from_utf8_lossy(&self.get_bytes(&url).await?).into_owned();
        let mut games: Vec<String> = Vec::new();
        for v in hermes_meta::loaders::xml_versions(&xml) {
            let game = v.split('-').next().unwrap_or_default().to_owned();
            if !game.is_empty() && !games.contains(&game) && !before_forge_server_support(&game) {
                games.push(game);
            }
        }
        self.order_by_manifest(games).await
    }

    async fn neoforge_versions(&self) -> Result<Vec<GameVersion>> {
        #[derive(Deserialize)]
        struct List {
            versions: Vec<String>,
        }
        let eps = self.meta.endpoints().clone();
        let list: List = self.get_json(&eps.neoforge_versions, "NeoForge Maven").await?;
        let mut games: Vec<String> = Vec::new();
        for v in &list.versions {
            if let Some(g) = neoforge_game(v)
                && !games.contains(&g)
            {
                games.push(g);
            }
        }
        if let Ok(legacy) = self.get_json::<List>(&eps.neoforge_legacy_versions, "NeoForge Maven").await
            && legacy.versions.iter().any(|v| v.starts_with("1.20.1-"))
        {
            games.push("1.20.1".into());
        }
        self.order_by_manifest(games).await
    }

    /// Sorts ids newest first using the Mojang manifest and marks snapshots. Ids Mojang does
    /// not know (Forge Maven has `1.4.0`) have no vanilla server jar and are dropped.
    async fn order_by_manifest(&self, ids: Vec<String>) -> Result<Vec<GameVersion>> {
        let manifest = self.meta.manifest(CachePolicy::Normal).await?;
        let mut v: Vec<(Option<usize>, GameVersion)> = ids
            .into_iter()
            .map(|id| {
                let pos = manifest.position(&id);
                let snapshot = manifest.get(&id).is_some_and(|m| m.kind == VersionType::Snapshot);
                (pos, GameVersion { id, snapshot, java_major: None })
            })
            .collect();
        v.retain(|(p, _)| p.is_some());
        v.sort_by_key(|(p, _)| p.unwrap_or(usize::MAX));
        Ok(v.into_iter().map(|(_, g)| g).collect())
    }

    async fn forge_resolve(&self, kind: ServerKind, game: &str, build: &str) -> Result<InstallPlan> {
        let neoforge = kind == ServerKind::NeoForge;
        let loader = if neoforge { LoaderKind::NeoForge } else { LoaderKind::Forge };
        if !neoforge && before_forge_server_support(game) {
            return Err(LocalServerError::UnsupportedVersion { kind, game: game.to_owned() });
        }
        let known = self.meta.loader_versions(loader, game, CachePolicy::Normal).await?;
        let entry = known
            .iter()
            .find(|l| l.version == build || l.maven_version == build)
            .ok_or_else(|| LocalServerError::BuildNotFound { kind, game: game.to_owned(), build: build.to_owned() })?;
        let maven = entry.maven_version.clone();
        check_id(&maven)?;
        if !neoforge && forge_jar_mod_era(game) {
            let file = format!("forge-{maven}-universal.zip");
            let url =
                format!("{}/net/minecraftforge/forge/{maven}/{file}", self.endpoints.forge_maven.trim_end_matches('/'));
            let sha1 = self.sidecar_sha1(&url).await?;
            return Ok(InstallPlan::ForgeJarMod {
                vanilla: self.vanilla_server(game, &format!("minecraft_server.{game}.jar")).await?,
                universal: Artifact { url, file_name: file, size: None, integrity: Integrity::Sha1(sha1) },
                maven_version: maven,
            });
        }
        let (base, group, artifact) = if !neoforge {
            (&self.endpoints.forge_maven, "net/minecraftforge", "forge")
        } else if hermes_meta::loaders::neoforge_prefix(game).is_some() {
            (&self.endpoints.neoforge_maven, "net/neoforged", "neoforge")
        } else {
            (&self.endpoints.neoforge_maven, "net/neoforged", "forge")
        };
        let file = format!("{artifact}-{maven}-installer.jar");
        let url = format!("{}/{group}/{artifact}/{maven}/{file}", base.trim_end_matches('/'));
        let sha1 = self.sidecar_sha1(&url).await?;
        let installer = Artifact { url, file_name: file, size: None, integrity: Integrity::Sha1(sha1) };
        // Legacy installers (≤ 1.12.2) download `minecraft_server.<game>.jar` from retired
        // Amazon S3 URLs; giving them the verified jar up front avoids that.
        let legacy = crate::schema::compare_releases(game, "1.13").is_some_and(|o| o == std::cmp::Ordering::Less);
        let vanilla =
            if legacy { Some(self.vanilla_server(game, &format!("minecraft_server.{game}.jar")).await?) } else { None };
        Ok(InstallPlan::ForgeInstaller { installer, maven_version: maven, neoforge, vanilla })
    }
}

impl Catalog {
    /// The `.sha1` file Maven publishes next to `url`.
    async fn sidecar_sha1(&self, url: &str) -> Result<String> {
        let text = String::from_utf8_lossy(&self.get_bytes(&format!("{url}.sha1")).await?).into_owned();
        let sha1 = text.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
        if sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(LocalServerError::bad_meta("Forge Maven", "invalid .sha1 sidecar"));
        }
        Ok(sha1)
    }
}

/// Forge 1.3.2–1.5.2: a jar mod (universal zip, FML relauncher), no installer.
pub fn forge_jar_mod_era(game: &str) -> bool {
    crate::schema::compare_releases(game, "1.6").is_some_and(|o| o == std::cmp::Ordering::Less)
}

/// Before 1.3.2 the Forge server needed separate server zips and ModLoaderMP: not offered.
fn before_forge_server_support(game: &str) -> bool {
    crate::schema::compare_releases(game, "1.3.2").is_some_and(|o| o == std::cmp::Ordering::Less)
}

/// Game version of a NeoForge (`net.neoforged:neoforge`) version: `21.1.77` → `1.21.1`,
/// `21.0.5` → `1.21`, `26.1.0.10-beta` → `26.1`, `26.1.1.3` → `26.1.1`.
pub fn neoforge_game(v: &str) -> Option<String> {
    let base = v.split(['-', '+']).next()?;
    let parts: Vec<u32> = base.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    match parts.as_slice() {
        [year, drop, hotfix, _build] if *year >= 25 => {
            Some(if *hotfix == 0 { format!("{year}.{drop}") } else { format!("{year}.{drop}.{hotfix}") })
        }
        [minor, patch, _build] if *minor >= 20 && *minor < 25 => {
            Some(if *patch == 0 { format!("1.{minor}") } else { format!("1.{minor}.{patch}") })
        }
        _ => None,
    }
}

/// Rejects ids that could break out of a URL path segment or a file name.
pub(crate) fn check_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+' | b' '))
        && !id.contains("..");
    ok.then_some(()).ok_or_else(|| LocalServerError::invalid("version id", id))
}

/// Only `https` URLs are downloaded (plus `http://127.0.0.1` / `localhost` in tests).
pub(crate) fn https_url(raw: &str) -> Result<String> {
    let u = url::Url::parse(raw).map_err(|e| LocalServerError::invalid("download URL", e.to_string()))?;
    let local = matches!(u.host_str(), Some("127.0.0.1" | "localhost"));
    if u.scheme() == "https" || (u.scheme() == "http" && local) {
        Ok(u.to_string())
    } else {
        Err(LocalServerError::invalid("download URL", raw))
    }
}

/// Safe file name for an artifact (no separators, no traversal).
pub(crate) fn safe_file_name(name: &str) -> Result<String> {
    let ok = !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'));
    ok.then(|| name.to_owned()).ok_or_else(|| LocalServerError::invalid("file name", name))
}

pub(crate) fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>().replace('+', "%20")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neoforge_versions_map_to_games() {
        assert_eq!(neoforge_game("21.1.77").as_deref(), Some("1.21.1"));
        assert_eq!(neoforge_game("21.0.167").as_deref(), Some("1.21"));
        assert_eq!(neoforge_game("20.4.237").as_deref(), Some("1.20.4"));
        assert_eq!(neoforge_game("20.2.3-beta").as_deref(), Some("1.20.2"));
        assert_eq!(neoforge_game("26.1.0.10-beta").as_deref(), Some("26.1"));
        assert_eq!(neoforge_game("26.1.1.3").as_deref(), Some("26.1.1"));
        assert_eq!(neoforge_game("garbage"), None);
    }

    #[test]
    fn ids_and_urls_are_checked() {
        assert!(check_id("1.20.1-47.3.0").is_ok());
        assert!(check_id("Dipper/1.1.0").is_err());
        assert!(check_id("../x").is_err());
        assert!(https_url("http://example.com/x.jar").is_err());
        assert!(https_url("https://example.com/x.jar").is_ok());
        assert!(https_url("http://127.0.0.1:8080/x.jar").is_ok());
        assert!(safe_file_name("paper-1.21.4-232.jar").is_ok());
        assert!(safe_file_name("../x.jar").is_err());
        assert!(safe_file_name("a/b.jar").is_err());
    }
}
