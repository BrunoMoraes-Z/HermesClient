//! MohistMC projects (Mohist, Youer, Banner): `https://api.mohistmc.com` (OpenAPI document at
//! `https://api.mohistmc.com/docs`; the old `mohistmc.com/api/v2` answers 410 Gone):
//!
//! - `GET /project/{project}/versions` → `[{name}]` (unordered);
//! - `GET /project/{project}/{version}/builds` → `[{id, file_sha256, build_date, loader: {forge_version, neoforge_version, fabric_version}}]`;
//! - `GET /project/{project}/{version}/builds/{id}/download` → 302 to the jar.
//!
//! The jars are self-installing: on first start they download their libraries (needs network).

use serde::Deserialize;

use super::{Artifact, Catalog, GameVersion, InstallPlan, Integrity, ServerBuild, enc};
use crate::error::{LocalServerError, Result};
use crate::kind::ServerKind;

#[derive(Deserialize)]
struct Build {
    id: u64,
    file_sha256: Option<String>,
    #[serde(default)]
    build_date: Option<String>,
    #[serde(default)]
    loader: Option<Loader>,
}

#[derive(Deserialize)]
struct Loader {
    forge_version: Option<String>,
    neoforge_version: Option<String>,
    fabric_version: Option<String>,
}

fn project(kind: ServerKind) -> &'static str {
    match kind {
        ServerKind::Youer => "youer",
        ServerKind::Banner => "banner",
        _ => "mohist",
    }
}

impl Catalog {
    fn mohist_base(&self, kind: ServerKind) -> String {
        format!("{}/project/{}", self.endpoints.mohist.trim_end_matches('/'), project(kind))
    }

    pub(super) async fn mohist_versions(&self, kind: ServerKind) -> Result<Vec<GameVersion>> {
        #[derive(Deserialize)]
        struct V {
            name: String,
        }
        let list: Vec<V> = self.get_json(&format!("{}/versions", self.mohist_base(kind)), "MohistMC").await?;
        let mut ids: Vec<String> = list.into_iter().map(|v| v.name).filter(|n| super::check_id(n).is_ok()).collect();
        ids.sort_by(|a, b| crate::schema::compare_releases(b, a).unwrap_or(std::cmp::Ordering::Equal));
        Ok(ids.into_iter().map(|id| GameVersion { id, snapshot: false, java_major: None }).collect())
    }

    async fn mohist_build_list(&self, kind: ServerKind, game: &str) -> Result<Vec<Build>> {
        let url = format!("{}/{}/builds", self.mohist_base(kind), enc(game));
        match self.get_json(&url, "MohistMC").await {
            Err(LocalServerError::Net(hermes_net::NetError::Status { status: 404, .. })) => Ok(Vec::new()),
            other => other,
        }
    }

    pub(super) async fn mohist_builds(&self, kind: ServerKind, game: &str) -> Result<Vec<ServerBuild>> {
        let mut builds = self.mohist_build_list(kind, game).await?;
        builds.sort_by_key(|b| std::cmp::Reverse(b.id));
        Ok(builds
            .into_iter()
            .enumerate()
            .map(|(i, b)| ServerBuild {
                id: b.id.to_string(),
                stable: true,
                recommended: i == 0,
                time: b.build_date,
                note: b.loader.and_then(|l| {
                    l.forge_version
                        .map(|v| format!("forge {v}"))
                        .or(l.neoforge_version.map(|v| format!("neoforge {v}")))
                        .or(l.fabric_version.map(|v| format!("fabric {v}")))
                }),
            })
            .collect())
    }

    pub(super) async fn mohist_resolve(&self, kind: ServerKind, game: &str, build: &str) -> Result<InstallPlan> {
        let not_found = || LocalServerError::BuildNotFound { kind, game: game.to_owned(), build: build.to_owned() };
        let id: u64 = build.parse().map_err(|_| not_found())?;
        let b = self.mohist_build_list(kind, game).await?.into_iter().find(|b| b.id == id).ok_or_else(not_found)?;
        let sha = b
            .file_sha256
            .map(|s| s.to_ascii_lowercase())
            .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()));
        let jar = Artifact {
            url: format!("{}/{}/builds/{id}/download", self.mohist_base(kind), enc(game)),
            file_name: format!("{}-{game}-{id}-server.jar", project(kind)),
            size: None,
            integrity: sha.map_or(Integrity::Tofu, Integrity::Sha256),
        };
        super::safe_file_name(&jar.file_name)?;
        Ok(InstallPlan::Jar { jar })
    }
}
