//! Minimal Technic Platform API and Solder clients.
//!
//! Neither API is officially documented; behaviour follows `docs/03-integrations.md` §5.3 and
//! responses observed from the public endpoints. The `build` query parameter identifies the
//! client; `hermes` is currently accepted by the Platform API (decision D12).

use std::path::Path;

use hermes_net::{DownloadSpec, HttpClient, NetError};
use serde::{Deserialize, Deserializer};

use crate::model::Platform;
use crate::urlutil::build_url;
use crate::{PlatformError, Result};

pub const DEFAULT_BASE_URL: &str = "https://api.technicpack.net";
pub const DEFAULT_BUILD: &str = "hermes";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TechnicImage {
    #[serde(default)]
    pub url: Option<String>,
}

/// `GET /modpack/{slug}?build=…`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TechnicModpack {
    #[serde(deserialize_with = "string_or_number")]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub user: Option<String>,
    /// Direct pack zip when the pack does not use Solder.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub platform_url: Option<String>,
    #[serde(default)]
    pub minecraft: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    /// Solder API base URL, when the pack uses Solder.
    #[serde(default)]
    pub solder: Option<String>,
    #[serde(default)]
    pub icon: Option<TechnicImage>,
    #[serde(default)]
    pub logo: Option<TechnicImage>,
    #[serde(default)]
    pub background: Option<TechnicImage>,
    #[serde(default)]
    pub is_official: bool,
    #[serde(default)]
    pub installs: u64,
}

impl TechnicModpack {
    /// Icon for the instance icon picker: `icon`, then `logo`.
    pub fn icon_url(&self) -> Option<&str> {
        [&self.icon, &self.logo]
            .into_iter()
            .filter_map(|i| i.as_ref()?.url.as_deref())
            .find(|u| u.starts_with("https://"))
    }

    pub fn solder_url(&self) -> Option<&str> {
        self.solder.as_deref().filter(|s| s.starts_with("https://") || s.starts_with("http://"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TechnicSearchHit {
    #[serde(deserialize_with = "string_or_number")]
    pub id: String,
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    modpacks: Vec<TechnicSearchHit>,
}

#[derive(Debug, Clone)]
pub struct TechnicClient {
    http: HttpClient,
    base: String,
    build: String,
}

impl TechnicClient {
    pub fn new(http: HttpClient) -> Self {
        Self::with_base_url(http, DEFAULT_BASE_URL, DEFAULT_BUILD)
    }

    pub fn with_base_url(http: HttpClient, base: impl Into<String>, build: impl Into<String>) -> Self {
        Self { http, base: base.into(), build: build.into() }
    }

    pub async fn modpack(&self, slug: &str) -> Result<TechnicModpack> {
        let url = build_url(&self.base, &["modpack", slug], &[("build", self.build.clone())])?;
        match self.http.get_json(&url).await {
            Ok(p) => Ok(p),
            Err(NetError::Status { status: 404, .. }) => {
                Err(PlatformError::NotFound { platform: Platform::Technic, what: slug.to_owned() })
            }
            Err(e) => Err(e.into()),
        }
    }

    pub async fn search(&self, query: &str) -> Result<Vec<TechnicSearchHit>> {
        let url = build_url(&self.base, &["search"], &[("build", self.build.clone()), ("q", query.to_owned())])?;
        let resp: SearchResponse = self.http.get_json(&url).await?;
        Ok(resp.modpacks)
    }
}

/// `GET {solder}/modpack/{slug}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SolderModpack {
    pub name: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub recommended: Option<String>,
    #[serde(default)]
    pub latest: Option<String>,
    #[serde(default)]
    pub builds: Vec<String>,
}

/// `GET {solder}/modpack/{slug}/{build}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SolderBuild {
    pub minecraft: String,
    #[serde(default)]
    pub forge: Option<String>,
    #[serde(default)]
    pub java: Option<String>,
    #[serde(default)]
    pub memory: Option<u64>,
    #[serde(default)]
    pub mods: Vec<SolderMod>,
}

/// A Solder "mod": a zip extracted at the instance root, verified by MD5.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SolderMod {
    pub name: String,
    pub version: String,
    pub md5: String,
    pub url: String,
    #[serde(default)]
    pub filesize: Option<u64>,
}

impl SolderMod {
    /// Download spec into `dir` (the downloader cannot check MD5: call [`verify_md5`] afterwards).
    pub fn to_download_spec(&self, dir: &Path) -> Result<DownloadSpec> {
        if !(self.url.starts_with("https://") || self.url.starts_with("http://")) {
            return Err(PlatformError::InvalidResponse {
                platform: Platform::Technic,
                message: format!("invalid mod URL {}", self.url),
            });
        }
        let file_name = crate::pack::sanitize_file_name(&format!("{}-{}.zip", self.name, self.version))?;
        Ok(DownloadSpec { url: self.url.clone(), dest: dir.join(file_name), hash: None, size: self.filesize })
    }
}

/// Checks a downloaded file against the MD5 published by Solder.
pub fn verify_md5(path: &Path, expected: &str) -> std::io::Result<bool> {
    let f = std::fs::File::open(path)?;
    let actual = crate::hashes::md5_reader(std::io::BufReader::new(f))?;
    Ok(actual.eq_ignore_ascii_case(expected.trim()))
}

#[derive(Debug, Clone)]
pub struct SolderClient {
    http: HttpClient,
}

impl SolderClient {
    pub fn new(http: HttpClient) -> Self {
        Self { http }
    }

    pub async fn modpack(&self, solder_base: &str, slug: &str) -> Result<SolderModpack> {
        let url = build_url(solder_base, &["modpack", slug], &[])?;
        Ok(self.http.get_json(&url).await?)
    }

    pub async fn build(&self, solder_base: &str, slug: &str, build: &str) -> Result<SolderBuild> {
        let url = build_url(solder_base, &["modpack", slug, build], &[])?;
        let mut b: SolderBuild = self.http.get_json(&url).await?;
        if b.java.as_deref().is_some_and(str::is_empty) {
            b.java = None;
        }
        if b.memory == Some(0) {
            b.memory = None;
        }
        Ok(b)
    }
}

fn string_or_number<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) => Ok(s),
        serde_json::Value::Number(n) => Ok(n.to_string()),
        other => Err(serde::de::Error::custom(format!("expected string or number, got {other}"))),
    }
}
