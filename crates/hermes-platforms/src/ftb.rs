//! Feed The Beast (FTB) — **experimental, read-only** client.
//!
//! Policy (decision D11, `docs/03-integrations.md` §5.4): until FTB grants written authorization,
//! Hermes only lists/shows FTB packs and imports instances created by the FTB App. This module
//! deliberately exposes no version manifest or download API.
//!
//! The API at `api.feed-the-beast.com` is not officially documented; fields follow observed responses.

use hermes_net::{HttpClient, NetError};
use serde::Deserialize;

use crate::model::Platform;
use crate::urlutil::build_url;
use crate::{PlatformError, Result};

pub const DEFAULT_BASE_URL: &str = "https://api.feed-the-beast.com/v1/modpacks/public";
/// Marker for the UI: features backed by this module must be labelled experimental.
pub const EXPERIMENTAL: bool = true;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbArt {
    pub url: String,
    /// `square`, `logo`, `splash`, …
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbAuthor {
    pub name: String,
    #[serde(default)]
    pub website: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbTag {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbTarget {
    /// `minecraft`, `neoforge`, `forge`, `fabric`, `java`, …
    pub name: String,
    pub version: String,
    /// `game`, `modloader`, `runtime`.
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbVersion {
    pub id: i64,
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub updated: Option<i64>,
    #[serde(default)]
    pub targets: Vec<FtbTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbModpack {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub synopsis: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub art: Vec<FtbArt>,
    #[serde(default)]
    pub authors: Vec<FtbAuthor>,
    #[serde(default)]
    pub tags: Vec<FtbTag>,
    #[serde(default)]
    pub versions: Vec<FtbVersion>,
    #[serde(default)]
    pub installs: u64,
    #[serde(default)]
    pub plays: u64,
}

impl FtbModpack {
    /// Square art for the icon picker (falls back to `logo`).
    pub fn icon_url(&self) -> Option<&str> {
        ["square", "logo"]
            .into_iter()
            .find_map(|k| self.art.iter().find(|a| a.kind == k && a.url.starts_with("https://")))
            .map(|a| a.url.as_str())
    }

    /// Public page of the pack on the FTB website (where users install it with the FTB App).
    pub fn website_url(&self) -> String {
        website_url(self.id, self.slug.as_deref())
    }
}

/// `https://www.feed-the-beast.com/modpacks/<id>-<slug>` (the site resolves the id alone too).
pub fn website_url(id: i64, slug: Option<&str>) -> String {
    let slug: String =
        slug.unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(120).collect();
    if slug.is_empty() {
        format!("https://www.feed-the-beast.com/modpacks/{id}")
    } else {
        format!("https://www.feed-the-beast.com/modpacks/{id}-{slug}")
    }
}

#[cfg(test)]
mod website_tests {
    #[test]
    fn website_urls() {
        assert_eq!(
            super::website_url(126, Some("ftb-presents-direwolf20-121")),
            "https://www.feed-the-beast.com/modpacks/126-ftb-presents-direwolf20-121"
        );
        assert_eq!(super::website_url(5, Some("../x?y")), "https://www.feed-the-beast.com/modpacks/5-xy");
        assert_eq!(super::website_url(5, None), "https://www.feed-the-beast.com/modpacks/5");
    }
}

#[derive(Debug, Deserialize)]
struct Status {
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PackList {
    #[serde(default)]
    packs: Vec<i64>,
}

#[derive(Debug, Clone)]
pub struct FtbClient {
    http: HttpClient,
    base: String,
}

impl FtbClient {
    pub fn new(http: HttpClient) -> Self {
        Self::with_base_url(http, DEFAULT_BASE_URL)
    }

    pub fn with_base_url(http: HttpClient, base: impl Into<String>) -> Self {
        Self { http, base: base.into() }
    }

    async fn get_checked<T: serde::de::DeserializeOwned>(&self, url: &str, what: &str) -> Result<T> {
        let value: serde_json::Value = match self.http.get_json(url).await {
            Ok(v) => v,
            Err(NetError::Status { status: 404, .. }) => {
                return Err(PlatformError::NotFound { platform: Platform::Ftb, what: what.to_owned() });
            }
            Err(e) => return Err(e.into()),
        };
        let status: Status = serde_json::from_value(value.clone())
            .map_err(|e| PlatformError::InvalidResponse { platform: Platform::Ftb, message: e.to_string() })?;
        if status.status != "success" {
            return Err(PlatformError::InvalidResponse {
                platform: Platform::Ftb,
                message: status.message.unwrap_or_else(|| format!("status {:?}", status.status)),
            });
        }
        serde_json::from_value(value)
            .map_err(|e| PlatformError::InvalidResponse { platform: Platform::Ftb, message: e.to_string() })
    }

    /// Ids of all public packs.
    pub async fn list_all(&self) -> Result<Vec<i64>> {
        let url = build_url(&self.base, &["modpack", "all"], &[])?;
        Ok(self.get_checked::<PackList>(&url, "all").await?.packs)
    }

    /// Ids of packs matching `term`.
    pub async fn search(&self, term: &str, limit: u32) -> Result<Vec<i64>> {
        let url = build_url(
            &self.base,
            &["modpack", "search", &limit.clamp(1, 100).to_string()],
            &[("term", term.to_owned())],
        )?;
        Ok(self.get_checked::<PackList>(&url, term).await?.packs)
    }

    /// Ids of the most installed packs.
    pub async fn popular(&self, limit: u32) -> Result<Vec<i64>> {
        let url = build_url(&self.base, &["modpack", "popular", "installs", &limit.clamp(1, 100).to_string()], &[])?;
        Ok(self.get_checked::<PackList>(&url, "popular").await?.packs)
    }

    /// Pack details and version list (no version manifests / downloads by design).
    pub async fn modpack(&self, id: i64) -> Result<FtbModpack> {
        let id = id.to_string();
        let url = build_url(&self.base, &["modpack", &id], &[])?;
        self.get_checked(&url, &id).await
    }
}
