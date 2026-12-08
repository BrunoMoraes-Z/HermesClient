//! Purpur: `https://api.purpurmc.org/v2` (documented at <https://purpurmc.org/docs/purpur/>):
//!
//! - `GET /purpur` → `{versions: [..]}` oldest first;
//! - `GET /purpur/{version}` → `{builds: {latest, all: [..]}}` oldest first;
//! - `GET /purpur/{version}/{build}` → `{result, timestamp, md5}`;
//! - `GET /purpur/{version}/{build}/download` → the jar.
//!
//! Only an MD5 is published: it is verified and the SHA-256 is pinned on first download.

use serde::Deserialize;

use super::{Artifact, Catalog, GameVersion, InstallPlan, Integrity, ServerBuild, enc};
use crate::error::{LocalServerError, Result};
use crate::kind::ServerKind;

impl Catalog {
    fn purpur_base(&self) -> String {
        format!("{}/purpur", self.endpoints.purpur.trim_end_matches('/'))
    }

    pub(super) async fn purpur_versions(&self) -> Result<Vec<GameVersion>> {
        #[derive(Deserialize)]
        struct List {
            versions: Vec<String>,
        }
        let list: List = self.get_json(&self.purpur_base(), "Purpur").await?;
        Ok(list.versions.into_iter().rev().map(|id| GameVersion { id, snapshot: false, java_major: None }).collect())
    }

    pub(super) async fn purpur_builds(&self, game: &str) -> Result<Vec<ServerBuild>> {
        #[derive(Deserialize)]
        struct Builds {
            latest: String,
            all: Vec<String>,
        }
        #[derive(Deserialize)]
        struct Version {
            builds: Builds,
        }
        let url = format!("{}/{}", self.purpur_base(), enc(game));
        let v: Version = match self.get_json(&url, "Purpur").await {
            Err(LocalServerError::Net(hermes_net::NetError::Status { status: 404, .. })) => return Ok(Vec::new()),
            other => other?,
        };
        let latest = v.builds.latest;
        let mut out: Vec<ServerBuild> = v
            .builds
            .all
            .into_iter()
            .map(|b| ServerBuild { recommended: b == latest, id: b, stable: true, time: None, note: None })
            .collect();
        out.sort_by_key(|b| std::cmp::Reverse(b.id.parse::<u64>().unwrap_or(0)));
        Ok(out)
    }

    pub(super) async fn purpur_resolve(&self, game: &str, build: &str) -> Result<InstallPlan> {
        #[derive(Deserialize)]
        struct Build {
            #[serde(default)]
            result: String,
            md5: Option<String>,
        }
        let not_found = || LocalServerError::BuildNotFound {
            kind: ServerKind::Purpur,
            game: game.to_owned(),
            build: build.to_owned(),
        };
        let url = format!("{}/{}/{}", self.purpur_base(), enc(game), enc(build));
        let b: Build = match self.get_json(&url, "Purpur").await {
            Err(LocalServerError::Net(hermes_net::NetError::Status { status: 404, .. })) => return Err(not_found()),
            other => other?,
        };
        if b.result != "SUCCESS" {
            return Err(not_found());
        }
        let md5 =
            b.md5.map(|m| m.to_ascii_lowercase()).filter(|m| m.len() == 32 && m.bytes().all(|c| c.is_ascii_hexdigit()));
        let jar = Artifact {
            url: format!("{url}/download"),
            file_name: format!("purpur-{game}-{build}.jar"),
            size: None,
            integrity: md5.map_or(Integrity::Tofu, Integrity::Md5),
        };
        super::safe_file_name(&jar.file_name)?;
        Ok(InstallPlan::Jar { jar })
    }
}
