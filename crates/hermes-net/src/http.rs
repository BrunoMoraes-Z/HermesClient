use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::ratelimit::{HostLimits, RateLimit};
use crate::{NetError, Result};

#[derive(Debug, Clone)]
pub struct HttpClientConfig {
    /// User-Agent (required by Modrinth and good practice in general).
    pub user_agent: String,
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    /// Body limit for `get_json`/`get_bytes` (protection against huge responses).
    pub max_body_bytes: u64,
}

impl Default for HttpClientConfig {
    fn default() -> Self {
        Self {
            user_agent: format!("HermesClient/{}", env!("CARGO_PKG_VERSION")),
            connect_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(30),
            max_body_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Shared HTTP client (cheap to clone).
#[derive(Debug, Clone)]
pub struct HttpClient {
    inner: reqwest::Client,
    cfg: HttpClientConfig,
    limits: HostLimits,
}

impl HttpClient {
    pub fn new(cfg: HttpClientConfig) -> Result<Self> {
        let inner = reqwest::Client::builder()
            .user_agent(cfg.user_agent.clone())
            .connect_timeout(cfg.connect_timeout)
            .read_timeout(cfg.read_timeout)
            .https_only(false)
            .build()
            .map_err(|e| NetError::Request { url: String::new(), source: e })?;
        Ok(Self { inner, cfg, limits: HostLimits::default() })
    }

    /// Enables a rate limit for a host (e.g. `api.modrinth.com` with [`RateLimit::MODRINTH`]).
    /// Applies to every request made by this client (downloads included) and is shared by the
    /// clones made after this call.
    pub fn with_host_rate_limit(mut self, host: &str, limit: RateLimit) -> Self {
        self.limits.insert(host, limit);
        self
    }

    /// Waits for the rate limit of `url`'s host (if configured). Call it before requests made
    /// directly through [`HttpClient::raw`].
    pub async fn throttle(&self, url: &str) {
        self.limits.acquire(url).await;
    }

    pub fn config(&self) -> &HttpClientConfig {
        &self.cfg
    }

    /// Access to the `reqwest::Client` for advanced cases (streaming in the downloader).
    pub fn raw(&self) -> &reqwest::Client {
        &self.inner
    }

    pub async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        self.get_json_with_headers(url, &[]).await
    }

    pub async fn get_json_with_headers<T: DeserializeOwned>(&self, url: &str, headers: &[(&str, &str)]) -> Result<T> {
        let bytes = self.request_bytes(self.inner.get(url).headers(to_headers(headers)), url).await?;
        serde_json::from_slice(&bytes).map_err(|e| NetError::Decode { url: url.to_owned(), source: e })
    }

    pub async fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        self.request_bytes(self.inner.get(url), url).await
    }

    pub async fn post_json<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        url: &str,
        body: &B,
        headers: &[(&str, &str)],
    ) -> Result<T> {
        let req = self.inner.post(url).headers(to_headers(headers)).json(body);
        let bytes = self.request_bytes(req, url).await?;
        serde_json::from_slice(&bytes).map_err(|e| NetError::Decode { url: url.to_owned(), source: e })
    }

    /// POST `application/x-www-form-urlencoded` (OAuth).
    pub async fn post_form<T: DeserializeOwned>(&self, url: &str, form: &[(&str, &str)]) -> Result<T> {
        let req = self.inner.post(url).form(form);
        let bytes = self.request_bytes(req, url).await?;
        serde_json::from_slice(&bytes).map_err(|e| NetError::Decode { url: url.to_owned(), source: e })
    }

    async fn request_bytes(&self, req: reqwest::RequestBuilder, url: &str) -> Result<Vec<u8>> {
        self.throttle(url).await;
        let resp = req.send().await.map_err(|e| NetError::Request { url: url.to_owned(), source: e })?;
        let status = resp.status();
        if let Some(len) = resp.content_length()
            && len > self.cfg.max_body_bytes
        {
            return Err(NetError::TooLarge { url: url.to_owned(), limit: self.cfg.max_body_bytes });
        }
        let bytes = resp.bytes().await.map_err(|e| NetError::Request { url: url.to_owned(), source: e })?;
        if bytes.len() as u64 > self.cfg.max_body_bytes {
            return Err(NetError::TooLarge { url: url.to_owned(), limit: self.cfg.max_body_bytes });
        }
        if !status.is_success() {
            let body = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).into_owned();
            return Err(NetError::Status { url: url.to_owned(), status: status.as_u16(), body });
        }
        Ok(bytes.to_vec())
    }
}

pub(crate) fn to_headers(headers: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in headers {
        if let (Ok(name), Ok(value)) = (HeaderName::try_from(*k), HeaderValue::try_from(*v)) {
            map.insert(name, value);
        }
    }
    map
}
