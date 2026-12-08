//! Simple HTTP cache for API/metadata GETs — `docs/01-architecture.md` §7.3.
//!
//! Layout: `<cache>/http/<sha256(url)>.body` + `<sha256(url)>.meta.json`
//! (`{ url, etag, last_modified, fetched_at }`). Within `max_age` the local copy is used with
//! no network access; after that it revalidates with `If-None-Match`/`If-Modified-Since`
//! (`304` reuses the body). If the network fails (transient error), the last copy is returned
//! marked `stale`.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::StatusCode;
use reqwest::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::{HttpClient, NetError, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheMeta {
    url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_modified: Option<String>,
    /// Unix seconds of the last valid response (200 or 304).
    fetched_at: u64,
}

/// Response served through the cache.
#[derive(Debug, Clone)]
pub struct Cached<T> {
    pub value: T,
    /// When the server last confirmed the content.
    pub fetched_at: SystemTime,
    /// Came from disk (fresh, `304` or offline) instead of a new `200` response.
    pub from_cache: bool,
    /// The network failed and this is the last known copy (the UI shows it as outdated).
    pub stale: bool,
}

/// On-disk HTTP cache (cheap to clone).
#[derive(Debug, Clone)]
pub struct HttpCache {
    http: HttpClient,
    dir: PathBuf,
}

impl HttpCache {
    /// `dir` is the HTTP cache folder (usually `DataDirs::http_cache()`).
    pub fn new(http: HttpClient, dir: impl Into<PathBuf>) -> Self {
        Self { http, dir: dir.into() }
    }

    pub fn from_dirs(http: HttpClient, dirs: &hermes_store::DataDirs) -> Self {
        Self::new(http, dirs.http_cache())
    }

    pub fn http(&self) -> &HttpClient {
        &self.http
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Cached JSON GET. See the module docs.
    pub async fn get_json_cached<T: DeserializeOwned>(&self, url: &str, max_age: Duration) -> Result<Cached<T>> {
        let c = self.get_bytes_cached(url, max_age).await?;
        let value =
            serde_json::from_slice(&c.value).map_err(|e| NetError::Decode { url: url.to_owned(), source: e })?;
        Ok(Cached { value, fetched_at: c.fetched_at, from_cache: c.from_cache, stale: c.stale })
    }

    /// Cached bytes GET.
    pub async fn get_bytes_cached(&self, url: &str, max_age: Duration) -> Result<Cached<Vec<u8>>> {
        let (body_path, meta_path) = self.paths(url);
        let cached = self.load(url, &body_path, &meta_path).await;
        let now = unix_now();

        if let Some((meta, body)) = &cached
            && now.saturating_sub(meta.fetched_at) < max_age.as_secs()
        {
            return Ok(Cached {
                value: body.clone(),
                fetched_at: to_system(meta.fetched_at),
                from_cache: true,
                stale: false,
            });
        }

        let mut req = self.http.raw().get(url);
        if let Some((meta, _)) = &cached {
            if let Some(etag) = &meta.etag {
                req = req.header(IF_NONE_MATCH, etag);
            }
            if let Some(lm) = &meta.last_modified {
                req = req.header(IF_MODIFIED_SINCE, lm);
            }
        }
        self.http.throttle(url).await;
        let result = self.fetch(req, url).await;

        match (result, cached) {
            (Ok(Fetched::NotModified), Some((mut meta, body))) => {
                meta.fetched_at = now;
                self.store_meta(&meta_path, &meta).await;
                Ok(Cached { value: body, fetched_at: to_system(now), from_cache: true, stale: false })
            }
            (Ok(Fetched::NotModified), None) => {
                Err(NetError::Status { url: url.to_owned(), status: 304, body: "304 without a cached copy".to_owned() })
            }
            (Ok(Fetched::Fresh { body, etag, last_modified }), _) => {
                let meta = CacheMeta { url: url.to_owned(), etag, last_modified, fetched_at: now };
                self.store(&body_path, &meta_path, &body, &meta).await;
                Ok(Cached { value: body, fetched_at: to_system(now), from_cache: false, stale: false })
            }
            (Err(e), Some((meta, body))) if is_offline_error(&e) => {
                tracing::warn!(url, error = %e, "network unavailable; serving cached copy");
                Ok(Cached { value: body, fetched_at: to_system(meta.fetched_at), from_cache: true, stale: true })
            }
            (Err(e), _) => Err(e),
        }
    }

    /// Removes the cache entry for `url`.
    pub async fn invalidate(&self, url: &str) {
        let (b, m) = self.paths(url);
        let _ = tokio::fs::remove_file(m).await;
        let _ = tokio::fs::remove_file(b).await;
    }

    fn paths(&self, url: &str) -> (PathBuf, PathBuf) {
        let key = hex::encode(sha2::Sha256::digest(url.as_bytes()));
        (self.dir.join(format!("{key}.body")), self.dir.join(format!("{key}.meta.json")))
    }

    async fn load(&self, url: &str, body_path: &Path, meta_path: &Path) -> Option<(CacheMeta, Vec<u8>)> {
        let meta_bytes = tokio::fs::read(meta_path).await.ok()?;
        let meta: CacheMeta = serde_json::from_slice(&meta_bytes).ok()?;
        if meta.url != url {
            return None;
        }
        let len = tokio::fs::metadata(body_path).await.ok()?.len();
        if len > self.http.config().max_body_bytes {
            return None;
        }
        let body = tokio::fs::read(body_path).await.ok()?;
        Some((meta, body))
    }

    async fn fetch(&self, req: reqwest::RequestBuilder, url: &str) -> Result<Fetched> {
        let resp = req.send().await.map_err(|e| NetError::Request { url: url.to_owned(), source: e })?;
        let status = resp.status();
        if status == StatusCode::NOT_MODIFIED {
            return Ok(Fetched::NotModified);
        }
        let limit = self.http.config().max_body_bytes;
        if let Some(len) = resp.content_length()
            && len > limit
        {
            return Err(NetError::TooLarge { url: url.to_owned(), limit });
        }
        let header = |name| {
            resp.headers().get(name).and_then(|v: &reqwest::header::HeaderValue| v.to_str().ok()).map(str::to_owned)
        };
        let etag = header(ETAG);
        let last_modified = header(LAST_MODIFIED);
        let bytes = resp.bytes().await.map_err(|e| NetError::Request { url: url.to_owned(), source: e })?;
        if bytes.len() as u64 > limit {
            return Err(NetError::TooLarge { url: url.to_owned(), limit });
        }
        if !status.is_success() {
            let body = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).into_owned();
            return Err(NetError::Status { url: url.to_owned(), status: status.as_u16(), body });
        }
        Ok(Fetched::Fresh { body: bytes.to_vec(), etag, last_modified })
    }

    async fn store(&self, body_path: &Path, meta_path: &Path, body: &[u8], meta: &CacheMeta) {
        let (bp, mp, body, meta) = (body_path.to_owned(), meta_path.to_owned(), body.to_vec(), meta.clone());
        let r = tokio::task::spawn_blocking(move || -> hermes_store::Result<()> {
            // Body first: metadata only ever points to a complete body.
            hermes_store::write_atomic(&bp, &body)?;
            hermes_store::write_json(&mp, &meta)
        })
        .await;
        if let Ok(Err(e)) = r {
            tracing::warn!(error = %e, "failed to write HTTP cache");
        }
    }

    async fn store_meta(&self, meta_path: &Path, meta: &CacheMeta) {
        let (mp, meta) = (meta_path.to_owned(), meta.clone());
        let r = tokio::task::spawn_blocking(move || hermes_store::write_json(&mp, &meta)).await;
        if let Ok(Err(e)) = r {
            tracing::warn!(error = %e, "failed to write HTTP cache");
        }
    }
}

enum Fetched {
    NotModified,
    Fresh { body: Vec<u8>, etag: Option<String>, last_modified: Option<String> },
}

/// Failures where serving the old copy makes sense: network unavailable and 5xx/429.
fn is_offline_error(e: &NetError) -> bool {
    matches!(e, NetError::Request { .. }) || e.is_transient()
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn to_system(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}
