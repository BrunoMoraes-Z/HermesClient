//! Hybrids distributed only as GitHub release assets, read through the GitHub REST API
//! (`GET /repos/{owner}/{repo}/releases?per_page=100`, unauthenticated: 60 requests/hour,
//! hence the cache). Pre-releases are skipped.
//!
//! - Magma: the maintained builds of `magmamaintained/MagmaMaintained-<game>` (1.12.2, 1.18.2,
//!   1.19.3, 1.20.1); asset `*-server.jar`. The original `magmafoundation` repos and API are
//!   discontinued.
//! - Crucible: `CrucibleMC/Crucible` (1.7.10); assets `Crucible-1.7.10-<v>[-server].jar` and
//!   `libraries.zip` (extracted into the server folder).
//! - Thermos: `CyberdyneCC/Thermos` (1.7.10, final release 2018); each release has one jar per
//!   Forge build (`Thermos-1.7.10-<forge build>-server.jar`) and `libraries.zip`. Build id:
//!   `<tag>-<forge build>` (`57-1614`).
//! - Not implemented: MCPC+ and Cauldron (GitHub repositories DMCA-blocked since 2014-09-05, no
//!   official mirror) and KCauldron (its Maven `repo.prok.pw` is gone; only unofficial
//!   re-uploads exist). No trustworthy source → not offered.
//! - Arclight: `IzzelAliz/Arclight`; assets `arclight-<forge|neoforge|fabric>-<game>-<version>.jar`.
//!
//! GitHub reports a `digest` (`sha256:<hex>`) for assets uploaded since mid-2025; older assets
//! have none and are pinned on first use (TOFU).

use serde::Deserialize;

use super::{Artifact, Catalog, GameVersion, InstallPlan, Integrity, ServerBuild, https_url, safe_file_name};
use crate::error::{LocalServerError, Result};
use crate::kind::ServerKind;

pub const MAGMA_REPOS: [(&str, &str); 4] = [
    ("1.20.1", "magmamaintained/MagmaMaintained-1.20.1"),
    ("1.19.3", "magmamaintained/MagmaMaintained-1.19.3"),
    ("1.18.2", "magmamaintained/MagmaMaintained-1.18.2"),
    ("1.12.2", "magmamaintained/MagmaMaintained-1.12.2"),
];
pub const CRUCIBLE_REPO: &str = "CrucibleMC/Crucible";
pub const THERMOS_REPO: &str = "CyberdyneCC/Thermos";
pub const ARCLIGHT_REPO: &str = "IzzelAliz/Arclight";

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Release {
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    digest: Option<String>,
}

impl Asset {
    fn artifact(&self, file_name: Option<&str>) -> Result<Artifact> {
        let integrity = match self.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")) {
            Some(h) if h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()) => {
                Integrity::Sha256(h.to_ascii_lowercase())
            }
            _ => Integrity::Tofu,
        };
        Ok(Artifact {
            url: https_url(&self.browser_download_url)?,
            file_name: safe_file_name(file_name.unwrap_or(&self.name))?,
            size: self.size,
            integrity,
        })
    }
}

pub(super) fn fixed_versions(kind: ServerKind) -> Vec<GameVersion> {
    let ids: Vec<&str> = match kind {
        ServerKind::Magma => MAGMA_REPOS.iter().map(|(g, _)| *g).collect(),
        _ => vec!["1.7.10"],
    };
    ids.into_iter().map(|id| GameVersion { id: id.into(), snapshot: false, java_major: None }).collect()
}

fn arclight_loader(kind: ServerKind) -> &'static str {
    match kind {
        ServerKind::ArclightNeoForge => "neoforge",
        ServerKind::ArclightFabric => "fabric",
        _ => "forge",
    }
}

/// `arclight-forge-1.20.1-1.0.6.jar` → `("1.20.1", "1.0.6")` for loader `forge`.
fn parse_arclight_asset(name: &str, loader: &str) -> Option<(String, String)> {
    let rest = name.strip_prefix(&format!("arclight-{loader}-"))?.strip_suffix(".jar")?;
    let (game, version) = rest.split_once('-')?;
    (super::check_id(game).is_ok() && super::check_id(version).is_ok()).then(|| (game.to_owned(), version.to_owned()))
}

/// `Thermos-1.7.10-1614-server.jar` → `1614`.
fn thermos_forge_build(name: &str) -> Option<String> {
    let b = name.strip_prefix("Thermos-1.7.10-")?.strip_suffix("-server.jar")?;
    b.bytes().all(|c| c.is_ascii_digit()).then(|| b.to_owned())
}

fn is_server_jar(kind: ServerKind, name: &str) -> bool {
    match kind {
        ServerKind::Magma => name.ends_with("-server.jar"),
        ServerKind::Crucible => name.starts_with("Crucible-1.7.10-") && name.ends_with(".jar"),
        _ => false,
    }
}

impl Catalog {
    pub(crate) async fn releases(&self, repo: &str) -> Result<Vec<Release>> {
        let url = format!("{}/repos/{repo}/releases?per_page=100", self.endpoints.github_api.trim_end_matches('/'));
        let list: Vec<Release> = self.get_json(&url, "GitHub").await?;
        Ok(list.into_iter().filter(|r| !r.prerelease && !r.draft).collect())
    }

    fn repo_for(kind: ServerKind, game: &str) -> Option<&'static str> {
        match kind {
            ServerKind::Magma => MAGMA_REPOS.iter().find(|(g, _)| *g == game).map(|(_, r)| *r),
            ServerKind::Crucible => (game == "1.7.10").then_some(CRUCIBLE_REPO),
            ServerKind::Thermos => (game == "1.7.10").then_some(THERMOS_REPO),
            _ => Some(ARCLIGHT_REPO),
        }
    }

    pub(super) async fn arclight_versions(&self, kind: ServerKind) -> Result<Vec<GameVersion>> {
        let loader = arclight_loader(kind);
        let mut games: Vec<String> = Vec::new();
        for r in self.releases(ARCLIGHT_REPO).await? {
            for a in &r.assets {
                if let Some((g, _)) = parse_arclight_asset(&a.name, loader)
                    && !games.contains(&g)
                {
                    games.push(g);
                }
            }
        }
        games.sort_by(|a, b| crate::schema::compare_releases(b, a).unwrap_or(std::cmp::Ordering::Equal));
        Ok(games.into_iter().map(|id| GameVersion { id, snapshot: false, java_major: None }).collect())
    }

    pub(super) async fn github_builds(&self, kind: ServerKind, game: &str) -> Result<Vec<ServerBuild>> {
        let Some(repo) = Self::repo_for(kind, game) else { return Ok(Vec::new()) };
        let releases = self.releases(repo).await?;
        let mut out = Vec::new();
        for r in releases {
            if kind == ServerKind::Thermos {
                let mut jars: Vec<String> = r.assets.iter().filter_map(|a| thermos_forge_build(&a.name)).collect();
                jars.sort_by_key(|b| std::cmp::Reverse(b.parse::<u32>().unwrap_or(0)));
                for b in jars {
                    let id = format!("{}-{b}", r.tag_name);
                    if super::check_id(&id).is_ok() {
                        out.push(ServerBuild {
                            recommended: out.is_empty(),
                            id,
                            stable: true,
                            time: r.published_at.clone(),
                            note: Some(format!("forge {b}")),
                        });
                    }
                }
                continue;
            }
            let id = match kind {
                ServerKind::Magma | ServerKind::Crucible => {
                    if !r.assets.iter().any(|a| is_server_jar(kind, &a.name)) || super::check_id(&r.tag_name).is_err() {
                        continue;
                    }
                    r.tag_name.clone()
                }
                _ => {
                    let loader = arclight_loader(kind);
                    let Some(v) = r
                        .assets
                        .iter()
                        .filter_map(|a| parse_arclight_asset(&a.name, loader))
                        .find(|(g, _)| g == game)
                        .map(|(_, v)| v)
                    else {
                        continue;
                    };
                    v
                }
            };
            out.push(ServerBuild { recommended: out.is_empty(), id, stable: true, time: r.published_at, note: None });
        }
        Ok(out)
    }

    pub(super) async fn github_resolve(&self, kind: ServerKind, game: &str, build: &str) -> Result<InstallPlan> {
        let not_found = || LocalServerError::BuildNotFound { kind, game: game.to_owned(), build: build.to_owned() };
        let repo = Self::repo_for(kind, game).ok_or_else(not_found)?;
        let releases = self.releases(repo).await?;
        match kind {
            ServerKind::Thermos => {
                let (tag, forge) = build.split_once('-').ok_or_else(not_found)?;
                let r = releases.iter().find(|r| r.tag_name == tag).ok_or_else(not_found)?;
                let jar = r
                    .assets
                    .iter()
                    .find(|a| thermos_forge_build(&a.name).as_deref() == Some(forge))
                    .ok_or_else(not_found)?
                    .artifact(None)?;
                let libs = r.assets.iter().find(|a| a.name == "libraries.zip").ok_or_else(not_found)?;
                Ok(InstallPlan::JarWithLibraries { jar, libraries: libs.artifact(Some("thermos-libraries.zip"))? })
            }
            ServerKind::Magma | ServerKind::Crucible => {
                let r = releases.iter().find(|r| r.tag_name == build).ok_or_else(not_found)?;
                let jar =
                    r.assets.iter().find(|a| is_server_jar(kind, &a.name)).ok_or_else(not_found)?.artifact(None)?;
                match r.assets.iter().find(|a| a.name == "libraries.zip") {
                    Some(libs) if kind == ServerKind::Crucible => Ok(InstallPlan::JarWithLibraries {
                        jar,
                        libraries: libs.artifact(Some("crucible-libraries.zip"))?,
                    }),
                    _ => Ok(InstallPlan::Jar { jar }),
                }
            }
            _ => {
                let loader = arclight_loader(kind);
                let asset = releases
                    .iter()
                    .flat_map(|r| r.assets.iter())
                    .find(|a| parse_arclight_asset(&a.name, loader).is_some_and(|(g, v)| g == game && v == build))
                    .ok_or_else(not_found)?;
                Ok(InstallPlan::Jar { jar: asset.artifact(None)? })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arclight_asset_names() {
        assert_eq!(
            parse_arclight_asset("arclight-forge-1.20.1-1.0.6.jar", "forge"),
            Some(("1.20.1".into(), "1.0.6".into()))
        );
        assert_eq!(
            parse_arclight_asset("arclight-neoforge-1.21.1-1.0.1-8ec9529.jar", "neoforge"),
            Some(("1.21.1".into(), "1.0.1-8ec9529".into()))
        );
        assert_eq!(parse_arclight_asset("arclight-forge-1.20.1-1.0.6.jar", "fabric"), None);
        assert_eq!(thermos_forge_build("Thermos-1.7.10-1614-server.jar").as_deref(), Some("1614"));
        assert_eq!(thermos_forge_build("libraries.zip"), None);
    }
}
