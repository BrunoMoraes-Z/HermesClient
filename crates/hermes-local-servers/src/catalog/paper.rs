//! Paper and Folia: PaperMC "Fill" downloads API v3 (`https://fill.papermc.io/v3`; the v2
//! `api.papermc.io` API is deprecated). Documented at <https://docs.papermc.io/misc/downloads-api>.
//!
//! - `GET /projects/{project}/versions` → `[{version: {id, support, java: {version: {minimum}}}, builds: [..]}]`
//!   newest first;
//! - `GET /projects/{project}/versions/{version}/builds` → `[{id, time, channel, downloads}]`
//!   newest first;
//! - `GET /projects/{project}/versions/{version}/builds/{id}` → one build;
//!   `downloads["server:default"] = {name, checksums: {sha256}, size, url}`.

use serde::Deserialize;

use super::{Artifact, Catalog, GameVersion, InstallPlan, Integrity, ServerBuild, enc, https_url, safe_file_name};
use crate::error::{LocalServerError, Result};
use crate::kind::ServerKind;

#[derive(Deserialize)]
struct VersionEntry {
    version: VersionInfo,
}

#[derive(Deserialize)]
struct VersionInfo {
    id: String,
    #[serde(default)]
    java: Option<JavaInfo>,
}

#[derive(Deserialize)]
struct JavaInfo {
    version: JavaVersion,
}

#[derive(Deserialize)]
struct JavaVersion {
    minimum: Option<u32>,
}

#[derive(Deserialize)]
struct Build {
    id: u64,
    #[serde(default)]
    time: Option<String>,
    #[serde(default)]
    channel: String,
    #[serde(default)]
    downloads: std::collections::BTreeMap<String, Download>,
}

#[derive(Deserialize)]
struct Download {
    name: String,
    checksums: Checksums,
    #[serde(default)]
    size: Option<u64>,
    url: String,
}

#[derive(Deserialize)]
struct Checksums {
    sha256: String,
}

fn project(kind: ServerKind) -> &'static str {
    if kind == ServerKind::Folia { "folia" } else { "paper" }
}

fn is_prerelease(id: &str) -> bool {
    let l = id.to_ascii_lowercase();
    l.contains("-pre") || l.contains("-rc") || l.contains("snapshot") || l.contains('w')
}

impl Catalog {
    pub(super) async fn paper_versions(&self, kind: ServerKind) -> Result<Vec<GameVersion>> {
        let url = format!("{}/projects/{}/versions", self.endpoints.paper_fill.trim_end_matches('/'), project(kind));
        #[derive(Deserialize)]
        struct Wrapper {
            versions: Vec<VersionEntry>,
        }
        let list: Wrapper = self.get_json(&url, "PaperMC").await?;
        Ok(list
            .versions
            .into_iter()
            .map(|v| GameVersion {
                snapshot: is_prerelease(&v.version.id),
                java_major: v.version.java.and_then(|j| j.version.minimum),
                id: v.version.id,
            })
            .collect())
    }

    pub(super) async fn paper_builds(&self, kind: ServerKind, game: &str) -> Result<Vec<ServerBuild>> {
        let url = format!(
            "{}/projects/{}/versions/{}/builds",
            self.endpoints.paper_fill.trim_end_matches('/'),
            project(kind),
            enc(game)
        );
        let builds: Vec<Build> = match self.get_json(&url, "PaperMC").await {
            Err(LocalServerError::Net(hermes_net::NetError::Status { status: 404, .. })) => Vec::new(),
            other => other?,
        };
        let mut out: Vec<ServerBuild> = builds
            .into_iter()
            .map(|b| ServerBuild {
                id: b.id.to_string(),
                stable: matches!(b.channel.as_str(), "STABLE" | "RECOMMENDED"),
                recommended: b.channel == "RECOMMENDED",
                time: b.time,
                note: None,
            })
            .collect();
        out.sort_by_key(|b| std::cmp::Reverse(b.id.parse::<u64>().unwrap_or(0)));
        Ok(out)
    }

    pub(super) async fn paper_resolve(
        &self,
        kind: ServerKind,
        game: &str,
        build: &str,
    ) -> Result<(InstallPlan, Option<u32>)> {
        let not_found = || LocalServerError::BuildNotFound { kind, game: game.to_owned(), build: build.to_owned() };
        let id: u64 = build.parse().map_err(|_| not_found())?;
        let base = format!(
            "{}/projects/{}/versions/{}",
            self.endpoints.paper_fill.trim_end_matches('/'),
            project(kind),
            enc(game)
        );
        let b: Build = match self.get_json(&format!("{base}/builds/{id}"), "PaperMC").await {
            Err(LocalServerError::Net(hermes_net::NetError::Status { status: 404, .. })) => return Err(not_found()),
            other => other?,
        };
        let d = b.downloads.get("server:default").ok_or_else(not_found)?;
        let sha256 = d.checksums.sha256.to_ascii_lowercase();
        if sha256.len() != 64 || !sha256.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(LocalServerError::bad_meta("PaperMC", "invalid sha256"));
        }
        let jar = Artifact {
            url: https_url(&d.url)?,
            file_name: safe_file_name(&d.name)?,
            size: d.size,
            integrity: Integrity::Sha256(sha256),
        };
        // Java minimum of the version (best effort).
        #[derive(Deserialize)]
        struct One {
            version: VersionInfo,
        }
        let java = self.get_json::<One>(&base, "PaperMC").await.ok().and_then(|v| v.version.java?.version.minimum);
        Ok((InstallPlan::Jar { jar }, java))
    }
}
