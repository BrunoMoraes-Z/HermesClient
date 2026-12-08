//! Artifact downloader — `docs/01-architecture.md` §7.
//!
//! - bounded parallelism: global semaphore + per-host semaphore;
//! - writes to `<dest>.part`, streaming hash, `fsync` and atomic rename;
//! - retry with exponential backoff + jitter for transient errors (`429` honours `Retry-After`);
//! - `Range`/`If-Range` resume for large files when the server advertises
//!   `Accept-Ranges: bytes` and a validator (`ETag`/`Last-Modified`). Resume state lives in
//!   `<dest>.part.json`; on resume the already downloaded prefix is re-hashed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use hermes_core::{LogLevel, ProgressSink};
use reqwest::StatusCode;
use reqwest::header::{
    ACCEPT_ENCODING, ACCEPT_RANGES, CONTENT_RANGE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE, RETRY_AFTER,
};
use serde::{Deserialize, Serialize};
use sha1::Digest;
use tokio::io::AsyncWriteExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::ratelimit::host_of;
use crate::{HttpClient, NetError, Result};

/// Expected hash of an artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hash {
    Sha1(String),
    Sha256(String),
    Sha512(String),
}

impl Hash {
    pub fn hex(&self) -> &str {
        match self {
            Hash::Sha1(h) | Hash::Sha256(h) | Hash::Sha512(h) => h,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DownloadSpec {
    pub url: String,
    pub dest: PathBuf,
    /// `None` is only accepted for content without a published hash (e.g. icons); game artifacts always have one.
    pub hash: Option<Hash>,
    pub size: Option<u64>,
}

/// Retry policy for transient errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Total attempts (1 = no retry).
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self { max_attempts: 3, base_delay: Duration::from_millis(500), max_delay: Duration::from_secs(10) }
    }
}

impl RetryPolicy {
    /// No retry.
    pub fn none() -> Self {
        Self { max_attempts: 1, ..Self::default() }
    }

    /// Delay before attempt `attempt + 1` (`attempt` starts at 1): exponential backoff capped
    /// at `max_delay`, with uniform jitter over the upper half (`[d/2, d]`).
    pub fn delay_for(&self, attempt: u32) -> Duration {
        let exp = self.base_delay.saturating_mul(1u32 << attempt.saturating_sub(1).min(16));
        let d = exp.min(self.max_delay);
        d / 2 + d.mul_f64(fastrand::f64() / 2.0)
    }
}

/// [`Downloader`] options.
#[derive(Debug, Clone)]
pub struct DownloaderOptions {
    /// Total concurrent downloads.
    pub max_parallel: usize,
    /// Concurrent downloads per host (default for hosts without an entry in `host_limits`).
    pub max_per_host: usize,
    /// Host-specific limits (e.g. `"resources.download.minecraft.net" => 8`).
    pub host_limits: HashMap<String, usize>,
    pub retry: RetryPolicy,
    /// Files smaller than this are never resumed (default 1 MiB).
    pub resume_min_size: u64,
}

impl Default for DownloaderOptions {
    fn default() -> Self {
        Self {
            max_parallel: 16,
            max_per_host: 8,
            host_limits: HashMap::new(),
            retry: RetryPolicy::default(),
            resume_min_size: 1024 * 1024,
        }
    }
}

/// Result of [`Downloader::download_all`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DownloadReport {
    /// Files downloaded.
    pub downloaded: usize,
    /// Files that already existed with the correct hash.
    pub skipped: usize,
    /// Bytes downloaded or verified.
    pub bytes: u64,
}

/// Outcome of a single download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadOutcome {
    Downloaded,
    /// `dest` already existed and matches the hash.
    AlreadyPresent,
}

/// Downloads files with bounded parallelism, hash verification and atomic writes (`.part` + rename).
#[derive(Debug, Clone)]
pub struct Downloader {
    http: HttpClient,
    permits: Arc<Semaphore>,
    hosts: Arc<Mutex<HashMap<String, Arc<Semaphore>>>>,
    opts: Arc<DownloaderOptions>,
}

impl Downloader {
    /// Same as [`Downloader::with_options`] with `max_parallel` and every other option at its default.
    pub fn new(http: HttpClient, max_parallel: usize) -> Self {
        Self::with_options(http, DownloaderOptions { max_parallel, ..DownloaderOptions::default() })
    }

    pub fn with_options(http: HttpClient, opts: DownloaderOptions) -> Self {
        let max = opts.max_parallel.max(1);
        Self {
            http,
            permits: Arc::new(Semaphore::new(max)),
            hosts: Arc::new(Mutex::new(HashMap::new())),
            opts: Arc::new(opts),
        }
    }

    pub fn options(&self) -> &DownloaderOptions {
        &self.opts
    }

    /// Downloads one file. If `dest` already exists and matches the hash, nothing is downloaded.
    pub async fn download(&self, spec: &DownloadSpec, cancel: &CancellationToken) -> Result<()> {
        self.download_one(spec, cancel, &mut |_| {}).await.map(|_| ())
    }

    /// Like [`Downloader::download`], reporting the outcome and byte progress (`on_bytes`
    /// receives the total obtained so far for this file; it may go down if the download restarts).
    pub async fn download_one(
        &self,
        spec: &DownloadSpec,
        cancel: &CancellationToken,
        on_bytes: &mut (dyn FnMut(u64) + Send),
    ) -> Result<DownloadOutcome> {
        if let Some(hash) = &spec.hash
            && spec.dest.is_file()
            && verify_file(&spec.dest, hash).await.unwrap_or(false)
        {
            let len = tokio::fs::metadata(&spec.dest).await.map(|m| m.len()).unwrap_or(0);
            on_bytes(len);
            return Ok(DownloadOutcome::AlreadyPresent);
        }
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }
        // Host first: do not hold global slots while waiting for a saturated host.
        let _host = acquire(self.host_semaphore(&spec.url), cancel).await?;
        let _global = acquire(self.permits.clone(), cancel).await?;

        let policy = &self.opts.retry;
        let mut attempt = 1;
        loop {
            if cancel.is_cancelled() {
                return Err(NetError::Cancelled);
            }
            match self.attempt(spec, cancel, on_bytes).await {
                Ok(()) => return Ok(DownloadOutcome::Downloaded),
                Err(f) if attempt < policy.max_attempts.max(1) && is_retryable(&f.err) => {
                    let delay = f.retry_after.unwrap_or_else(|| policy.delay_for(attempt));
                    tracing::debug!(url = %spec.url, attempt, ?delay, error = %f.err, "transient error; retrying");
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        _ = cancel.cancelled() => return Err(NetError::Cancelled),
                    }
                    attempt += 1;
                }
                Err(f) => return Err(f.err),
            }
        }
    }

    /// Downloads everything in parallel (within the limits), reporting bytes and items to `progress`.
    /// Fails fast: on the first definitive error the rest is cancelled and that error is returned.
    pub async fn download_all(
        &self,
        specs: Vec<DownloadSpec>,
        progress: Arc<dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Result<DownloadReport> {
        let total_items = u32::try_from(specs.len()).unwrap_or(u32::MAX);
        let total_bytes: Option<u64> = specs.iter().map(|s| s.size).sum();
        progress.items(0, total_items);
        progress.bytes(0, total_bytes);

        let done_bytes = AtomicU64::new(0);
        let done_items = AtomicU32::new(0);
        let child = cancel.child_token();
        let concurrency = self.opts.max_parallel.max(1) * 2;

        // Indices, not `specs.iter()`: a closure taking `&DownloadSpec` makes callers'
        // futures fail `tokio::spawn` ("`FnOnce`/`Send` is not general enough").
        let mut stream = futures::stream::iter(0..specs.len())
            .map(|i| {
                let spec = &specs[i];
                let (child, progress, done_bytes) = (&child, &progress, &done_bytes);
                async move {
                    let mut last = 0u64;
                    let mut on_bytes = |now: u64| {
                        let total = if now >= last {
                            done_bytes.fetch_add(now - last, Ordering::Relaxed) + (now - last)
                        } else {
                            done_bytes.fetch_sub(last - now, Ordering::Relaxed) - (last - now)
                        };
                        last = now;
                        progress.bytes(total, total_bytes);
                    };
                    let r = self.download_one(spec, child, &mut on_bytes).await;
                    (spec, r)
                }
            })
            .buffer_unordered(concurrency);

        let mut report = DownloadReport::default();
        let mut first_err: Option<NetError> = None;
        while let Some((spec, r)) = stream.next().await {
            match r {
                Ok(outcome) => {
                    match outcome {
                        DownloadOutcome::Downloaded => report.downloaded += 1,
                        DownloadOutcome::AlreadyPresent => report.skipped += 1,
                    }
                    let n = done_items.fetch_add(1, Ordering::Relaxed) + 1;
                    progress.items(n, total_items);
                }
                Err(NetError::Cancelled) => {}
                Err(e) => {
                    if first_err.is_none() {
                        progress.log(LogLevel::Error, &format!("failed to download {}: {e}", spec.url));
                        child.cancel();
                        first_err = Some(e);
                    }
                }
            }
        }
        drop(stream);
        if let Some(e) = first_err {
            return Err(e);
        }
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }
        report.bytes = done_bytes.load(Ordering::Relaxed);
        Ok(report)
    }

    fn host_semaphore(&self, url: &str) -> Arc<Semaphore> {
        let host = host_of(url).unwrap_or_default();
        let mut map = self.hosts.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        map.entry(host)
            .or_insert_with_key(|h| {
                let n = self.opts.host_limits.get(h).copied().unwrap_or(self.opts.max_per_host);
                Arc::new(Semaphore::new(n.max(1)))
            })
            .clone()
    }

    /// One download attempt (resuming if there is a valid `.part`).
    async fn attempt(
        &self,
        spec: &DownloadSpec,
        cancel: &CancellationToken,
        on_bytes: &mut (dyn FnMut(u64) + Send),
    ) -> Result<(), Fail> {
        let url = spec.url.as_str();
        let io = |path: &Path, e| NetError::Io { path: path.display().to_string(), source: e };
        if let Some(parent) = spec.dest.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|e| io(parent, e))?;
        }
        let part = suffixed(&spec.dest, ".part");
        let meta_path = suffixed(&spec.dest, ".part.json");

        let mut resume = load_resume(&part, &meta_path, url).await;
        if resume.is_none() {
            remove_quiet(&part).await;
            remove_quiet(&meta_path).await;
        }

        // At most two rounds: resuming and, if the server refuses, from scratch.
        let (resp, offset) = loop {
            self.http.throttle(url).await;
            let mut req = self.http.raw().get(url).header(ACCEPT_ENCODING, "identity");
            if let Some((offset, meta)) = &resume {
                req = req.header(RANGE, format!("bytes={offset}-")).header(IF_RANGE, meta.validator());
            }
            let resp = tokio::select! {
                r = req.send() => r.map_err(|e| NetError::Request { url: url.to_owned(), source: e })?,
                _ = cancel.cancelled() => return Err(NetError::Cancelled.into()),
            };
            let status = resp.status();
            match (&resume, status) {
                (Some((offset, _)), StatusCode::PARTIAL_CONTENT) => {
                    if content_range_start(&resp) == Some(*offset) {
                        break (resp, *offset);
                    }
                }
                (Some(_), StatusCode::RANGE_NOT_SATISFIABLE) => {}
                (_, s) if s.is_success() && s != StatusCode::PARTIAL_CONTENT => break (resp, 0),
                (_, s) => {
                    let retry_after = parse_retry_after(&resp);
                    return Err(Fail {
                        err: NetError::Status { url: url.to_owned(), status: s.as_u16(), body: String::new() },
                        retry_after,
                    });
                }
            }
            // Resume refused: start from scratch.
            tracing::debug!(url, "server refused resume; restarting");
            resume = None;
            remove_quiet(&part).await;
            remove_quiet(&meta_path).await;
        };

        // Hasher and file: continue the `.part` or start a new one.
        let mut hasher = spec.hash.as_ref().map(Hasher::for_hash);
        let mut written = offset;
        let mut file = if offset > 0 {
            if let Some(h) = hasher.take() {
                hasher = Some(hash_prefix(&part, h).await.map_err(|e| io(&part, e))?);
            }
            tokio::fs::OpenOptions::new().append(true).open(&part).await.map_err(|e| io(&part, e))?
        } else {
            remove_quiet(&meta_path).await;
            let file = tokio::fs::File::create(&part).await.map_err(|e| io(&part, e))?;
            if let Some(meta) = ResumeMeta::from_response(&resp, url, spec.size)
                && meta.total >= self.opts.resume_min_size
                && let Ok(bytes) = serde_json::to_vec(&meta)
            {
                let _ = tokio::fs::write(&meta_path, bytes).await;
            }
            file
        };
        let resumable = tokio::fs::try_exists(&meta_path).await.unwrap_or(false);
        on_bytes(written);

        let mut stream = resp.bytes_stream();
        let result: Result<()> = async {
            while let Some(chunk) = tokio::select! {
                c = stream.next() => c,
                _ = cancel.cancelled() => return Err(NetError::Cancelled),
            } {
                let chunk = chunk.map_err(|e| NetError::Request { url: url.to_owned(), source: e })?;
                written += chunk.len() as u64;
                if let Some(expected) = spec.size
                    && written > expected
                {
                    return Err(NetError::SizeMismatch { url: url.to_owned(), expected, actual: written });
                }
                if let Some(h) = hasher.as_mut() {
                    h.update(&chunk);
                }
                file.write_all(&chunk).await.map_err(|e| io(&part, e))?;
                on_bytes(written);
            }
            file.flush().await.map_err(|e| io(&part, e))?;
            file.sync_all().await.map_err(|e| io(&part, e))?;
            Ok(())
        }
        .await;
        let _ = file.flush().await;
        drop(file);

        let discard = || async {
            remove_quiet(&part).await;
            remove_quiet(&meta_path).await;
        };
        if let Err(e) = result {
            // Keep the `.part` for resuming if the failure was network/cancellation.
            let keep = resumable && (matches!(e, NetError::Cancelled) || is_retryable(&e));
            if !keep {
                discard().await;
            }
            return Err(e.into());
        }
        if let Some(expected) = spec.size
            && written != expected
        {
            discard().await;
            return Err(NetError::SizeMismatch { url: url.to_owned(), expected, actual: written }.into());
        }
        if let (Some(h), Some(expected)) = (hasher, &spec.hash) {
            let actual = h.finish();
            if !actual.eq_ignore_ascii_case(expected.hex()) {
                discard().await;
                return Err(NetError::HashMismatch {
                    url: url.to_owned(),
                    expected: expected.hex().to_owned(),
                    actual,
                }
                .into());
            }
        }
        tokio::fs::rename(&part, &spec.dest).await.map_err(|e| io(&spec.dest, e))?;
        remove_quiet(&meta_path).await;
        Ok(())
    }
}

/// Error of one attempt + delay requested by the server (`Retry-After`).
struct Fail {
    err: NetError,
    retry_after: Option<Duration>,
}

impl From<NetError> for Fail {
    fn from(err: NetError) -> Self {
        Self { err, retry_after: None }
    }
}

/// Transient for the downloader: includes connections dropped mid-body.
fn is_retryable(e: &NetError) -> bool {
    e.is_transient() || matches!(e, NetError::Request { source, .. } if source.is_body() || source.is_decode())
}

async fn acquire(sem: Arc<Semaphore>, cancel: &CancellationToken) -> Result<OwnedSemaphorePermit> {
    tokio::select! {
        p = sem.acquire_owned() => p.map_err(|_| NetError::Cancelled),
        _ = cancel.cancelled() => Err(NetError::Cancelled),
    }
}

fn parse_retry_after(resp: &reqwest::Response) -> Option<Duration> {
    let secs: u64 = resp.headers().get(RETRY_AFTER)?.to_str().ok()?.trim().parse().ok()?;
    Some(Duration::from_secs(secs.min(60)))
}

fn content_range_start(resp: &reqwest::Response) -> Option<u64> {
    // "bytes <start>-<end>/<total>"
    let v = resp.headers().get(CONTENT_RANGE)?.to_str().ok()?;
    let rest = v.trim().strip_prefix("bytes ")?;
    rest.split('-').next()?.trim().parse().ok()
}

/// Persisted state for resuming a `.part`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ResumeMeta {
    url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_modified: Option<String>,
    total: u64,
}

impl ResumeMeta {
    /// Only when the server accepts ranges, there is a strong enough validator and the size is known.
    fn from_response(resp: &reqwest::Response, url: &str, size: Option<u64>) -> Option<Self> {
        let h = resp.headers();
        let accepts = h.get(ACCEPT_RANGES)?.to_str().ok()?.eq_ignore_ascii_case("bytes");
        if !accepts {
            return None;
        }
        let get = |n| h.get(n).and_then(|v: &reqwest::header::HeaderValue| v.to_str().ok()).map(str::to_owned);
        // Weak ETags cannot be used with If-Range.
        let etag = get(ETAG).filter(|e| !e.starts_with("W/"));
        let last_modified = get(LAST_MODIFIED);
        if etag.is_none() && last_modified.is_none() {
            return None;
        }
        let total = size.or(resp.content_length())?;
        Some(Self { url: url.to_owned(), etag, last_modified, total })
    }

    fn validator(&self) -> &str {
        self.etag.as_deref().or(self.last_modified.as_deref()).unwrap_or_default()
    }
}

async fn load_resume(part: &Path, meta_path: &Path, url: &str) -> Option<(u64, ResumeMeta)> {
    let bytes = tokio::fs::read(meta_path).await.ok()?;
    let meta: ResumeMeta = serde_json::from_slice(&bytes).ok()?;
    let len = tokio::fs::metadata(part).await.ok()?.len();
    (meta.url == url && len > 0 && len < meta.total && !meta.validator().is_empty()).then_some((len, meta))
}

async fn remove_quiet(path: &Path) {
    let _ = tokio::fs::remove_file(path).await;
}

fn suffixed(dest: &Path, suffix: &str) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

enum Hasher {
    Sha1(sha1::Sha1),
    Sha256(sha2::Sha256),
    Sha512(sha2::Sha512),
}

impl Hasher {
    fn for_hash(h: &Hash) -> Self {
        match h {
            Hash::Sha1(_) => Self::Sha1(sha1::Sha1::new()),
            Hash::Sha256(_) => Self::Sha256(sha2::Sha256::new()),
            Hash::Sha512(_) => Self::Sha512(sha2::Sha512::new()),
        }
    }
    fn update(&mut self, data: &[u8]) {
        match self {
            Self::Sha1(h) => h.update(data),
            Self::Sha256(h) => h.update(data),
            Self::Sha512(h) => h.update(data),
        }
    }
    fn finish(self) -> String {
        match self {
            Self::Sha1(h) => hex::encode(h.finalize()),
            Self::Sha256(h) => hex::encode(h.finalize()),
            Self::Sha512(h) => hex::encode(h.finalize()),
        }
    }
}

fn hash_reader(mut h: Hasher, mut r: impl std::io::Read) -> std::io::Result<Hasher> {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Ok(h);
        }
        h.update(&buf[..n]);
    }
}

/// Re-hashes the already downloaded prefix (resume).
async fn hash_prefix(path: &Path, h: Hasher) -> std::io::Result<Hasher> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || hash_reader(h, std::fs::File::open(&path)?))
        .await
        .map_err(std::io::Error::other)?
}

/// Verifies the hash of an existing file (reads in blocks, off the UI thread).
pub async fn verify_file(path: &Path, hash: &Hash) -> std::io::Result<bool> {
    let path = path.to_owned();
    let hash = hash.clone();
    tokio::task::spawn_blocking(move || {
        let h = hash_reader(Hasher::for_hash(&hash), std::fs::File::open(&path)?)?;
        Ok(h.finish().eq_ignore_ascii_case(hash.hex()))
    })
    .await
    .map_err(std::io::Error::other)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_is_capped() {
        let p =
            RetryPolicy { max_attempts: 5, base_delay: Duration::from_millis(100), max_delay: Duration::from_secs(1) };
        for _ in 0..50 {
            let d1 = p.delay_for(1);
            assert!(d1 >= Duration::from_millis(50) && d1 <= Duration::from_millis(100));
            let d3 = p.delay_for(3);
            assert!(d3 >= Duration::from_millis(200) && d3 <= Duration::from_millis(400));
            let d10 = p.delay_for(10);
            assert!(d10 >= Duration::from_millis(500) && d10 <= Duration::from_secs(1));
        }
    }
}
