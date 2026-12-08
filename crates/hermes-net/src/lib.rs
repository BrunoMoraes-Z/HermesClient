//! HTTP client, HTTP cache and hash-verifying downloader.
//!
//! Stable public API used by the other crates:
//! - [`HttpClient`]: `get_json`, `get_bytes`, `post_json`, `post_form`;
//! - [`Downloader`] + [`DownloadSpec`] + [`Hash`]: downloads to disk verifying hashes and writing atomically;
//!   retry with backoff, per-host limits, `Range` resume and [`Downloader::download_all`] with progress;
//! - [`HttpCache`]: on-disk cache for API GETs with revalidation (`ETag`/`Last-Modified`) and offline mode;
//! - [`RateLimit`]: per-host request rate limit ([`HttpClient::with_host_rate_limit`]).

mod cache;
mod download;
mod http;
mod ratelimit;

pub use cache::{Cached, HttpCache};
pub use download::{
    DownloadOutcome, DownloadReport, DownloadSpec, Downloader, DownloaderOptions, Hash, RetryPolicy, verify_file,
};
pub use http::{HttpClient, HttpClientConfig};
pub use ratelimit::RateLimit;

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("network error fetching {url}: {source}")]
    Request {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("{url} responded with HTTP {status}")]
    Status { url: String, status: u16, body: String },
    #[error("invalid response from {url}: {source}")]
    Decode {
        url: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("hash mismatch for {url}: expected {expected}, got {actual}")]
    HashMismatch { url: String, expected: String, actual: String },
    #[error("size mismatch for {url}: expected {expected}, got {actual}")]
    SizeMismatch { url: String, expected: u64, actual: u64 },
    #[error("response from {url} exceeds the {limit} byte limit")]
    TooLarge { url: String, limit: u64 },
    #[error("operation cancelled")]
    Cancelled,
    #[error("I/O error at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

impl NetError {
    /// Transient errors worth retrying (timeout, 5xx, 429, connection).
    pub fn is_transient(&self) -> bool {
        match self {
            NetError::Request { source, .. } => source.is_timeout() || source.is_connect() || source.is_request(),
            NetError::Status { status, .. } => *status == 429 || *status >= 500,
            _ => false,
        }
    }
}

impl hermes_core::Localize for NetError {
    fn message(&self) -> hermes_core::Message {
        use hermes_core::Message;
        let host = |url: &str| ratelimit::host_of(url).unwrap_or_else(|| url.to_owned());
        match self {
            NetError::Request { url, source } if source.is_connect() || source.is_timeout() => {
                Message::new("net-offline").arg("host", host(url))
            }
            NetError::Request { url, .. } => Message::new("net-request-failed").arg("host", host(url)),
            NetError::Status { status: 404, .. } => Message::new("net-not-found"),
            NetError::Status { url, status: 429, .. } => Message::new("net-rate-limited").arg("host", host(url)),
            NetError::Status { url, status, .. } if *status >= 500 => {
                Message::new("net-server-error").arg("host", host(url)).arg("status", u32::from(*status))
            }
            NetError::Status { url, status, .. } => {
                Message::new("net-http-error").arg("host", host(url)).arg("status", u32::from(*status))
            }
            NetError::Decode { url, .. } => Message::new("net-invalid-response").arg("host", host(url)),
            NetError::HashMismatch { url, .. } | NetError::SizeMismatch { url, .. } => {
                Message::new("net-integrity-failed").arg("host", host(url))
            }
            NetError::TooLarge { url, .. } => Message::new("net-response-too-large").arg("host", host(url)),
            NetError::Cancelled => Message::new("net-cancelled"),
            NetError::Io { path, .. } => Message::new("net-disk-error").arg("path", path.as_str()),
        }
    }
}

pub type Result<T, E = NetError> = std::result::Result<T, E>;

#[cfg(test)]
mod locale_tests {
    fn ids(ftl: &str) -> Vec<&str> {
        let mut v: Vec<&str> = ftl
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with(' ') && l.contains(" = "))
            .filter_map(|l| l.split(" = ").next())
            .collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn locales_have_the_same_ids_and_cover_emitted_messages() {
        let en = ids(include_str!("../locales/en-US/hermes-net.ftl"));
        let pt = ids(include_str!("../locales/pt-BR/hermes-net.ftl"));
        assert_eq!(en, pt);
        for id in EMITTED {
            assert!(en.contains(id), "missing Fluent id {id}");
        }
    }

    const EMITTED: &[&str] = &[
        "net-offline",
        "net-request-failed",
        "net-not-found",
        "net-rate-limited",
        "net-server-error",
        "net-http-error",
        "net-invalid-response",
        "net-integrity-failed",
        "net-response-too-large",
        "net-cancelled",
        "net-disk-error",
    ];
}
