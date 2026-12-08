//! Downloader and HTTP cache tests against a local fake server (wiremock).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use hermes_core::{LogLevel, ProgressSink, Stage};
use hermes_net::{
    DownloadSpec, Downloader, DownloaderOptions, Hash, HttpCache, HttpClient, HttpClientConfig, NetError, RateLimit,
    RetryPolicy,
};
use sha1::Digest;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{header, header_exists, method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn sha1_hex(b: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(b))
}

fn client() -> HttpClient {
    HttpClient::new(HttpClientConfig::default()).unwrap()
}

fn fast_retry() -> RetryPolicy {
    RetryPolicy { max_attempts: 3, base_delay: Duration::from_millis(10), max_delay: Duration::from_millis(50) }
}

fn downloader() -> Downloader {
    Downloader::with_options(client(), DownloaderOptions { retry: fast_retry(), ..Default::default() })
}

fn spec(url: String, dest: std::path::PathBuf, body: &[u8]) -> DownloadSpec {
    DownloadSpec { url, dest, hash: Some(Hash::Sha1(sha1_hex(body))), size: Some(body.len() as u64) }
}

#[tokio::test]
async fn downloads_with_correct_hash_and_skips_existing() {
    let server = MockServer::start().await;
    let body = b"artifact contents".to_vec();
    Mock::given(method("GET"))
        .and(path("/a.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("libs/a.jar");
    let s = spec(format!("{}/a.jar", server.uri()), dest.clone(), &body);
    let d = downloader();
    let cancel = CancellationToken::new();
    d.download(&s, &cancel).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert!(!dir.path().join("libs/a.jar.part").exists());
    // Second time: already present with the right hash, no request (expect(1)).
    d.download(&s, &cancel).await.unwrap();
}

#[tokio::test]
async fn wrong_hash_is_rejected_and_not_retried() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"corrupted".to_vec()))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("x.jar");
    let mut s = spec(format!("{}/x.jar", server.uri()), dest.clone(), b"corrupted");
    s.hash = Some(Hash::Sha1(sha1_hex(b"original")));
    let err = downloader().download(&s, &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, NetError::HashMismatch { .. }), "{err:?}");
    assert!(!dest.exists());
    assert!(!dir.path().join("x.jar.part").exists());
}

#[tokio::test]
async fn wrong_size_is_rejected() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"12345".to_vec()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("x.bin");
    let s = DownloadSpec { url: format!("{}/x.bin", server.uri()), dest: dest.clone(), hash: None, size: Some(3) };
    let err = downloader().download(&s, &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, NetError::SizeMismatch { expected: 3, .. }), "{err:?}");
    let s = DownloadSpec { size: Some(10), ..s };
    let err = downloader().download(&s, &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, NetError::SizeMismatch { expected: 10, actual: 5, .. }), "{err:?}");
    assert!(!dest.exists());
}

#[tokio::test]
async fn cancellation_stops_download() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"slow".to_vec()).set_delay(Duration::from_secs(10)))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("slow.bin");
    let s = spec(format!("{}/slow.bin", server.uri()), dest.clone(), b"slow");
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        c2.cancel();
    });
    let started = std::time::Instant::now();
    let err = downloader().download(&s, &cancel).await.unwrap_err();
    assert!(matches!(err, NetError::Cancelled), "{err:?}");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!dest.exists());
}

#[tokio::test]
async fn retries_on_503_then_succeeds() {
    let server = MockServer::start().await;
    let body = b"ok after failing".to_vec();
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(2)
        .with_priority(1)
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
        .with_priority(2)
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("r.bin");
    downloader()
        .download(&spec(format!("{}/r.bin", server.uri()), dest.clone(), &body), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
}

#[tokio::test]
async fn gives_up_after_max_attempts_and_does_not_retry_404() {
    let server = MockServer::start().await;
    Mock::given(path("/busy")).respond_with(ResponseTemplate::new(503)).expect(3).mount(&server).await;
    Mock::given(path("/missing")).respond_with(ResponseTemplate::new(404)).expect(1).mount(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let d = downloader();
    let c = CancellationToken::new();
    let err = d.download(&spec(format!("{}/busy", server.uri()), dir.path().join("a"), b"x"), &c).await.unwrap_err();
    assert!(matches!(err, NetError::Status { status: 503, .. }));
    let err = d.download(&spec(format!("{}/missing", server.uri()), dir.path().join("b"), b"x"), &c).await.unwrap_err();
    assert!(matches!(err, NetError::Status { status: 404, .. }));
}

/// Server supporting `Range` requests (validated with `If-Range: "v1"`), to exercise resume.
struct RangeResponder {
    body: Vec<u8>,
    calls: Arc<AtomicU32>,
    ranged: Arc<AtomicU32>,
}

impl Respond for RangeResponder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let range = req.headers.get("range").and_then(|v| v.to_str().ok());
        let if_range = req.headers.get("if-range").and_then(|v| v.to_str().ok());
        match (range, if_range) {
            (Some(r), Some("\"v1\"")) => {
                self.ranged.fetch_add(1, Ordering::SeqCst);
                let start: usize = r.trim_start_matches("bytes=").trim_end_matches('-').parse().unwrap();
                let total = self.body.len();
                ResponseTemplate::new(206)
                    .insert_header("content-range", format!("bytes {start}-{}/{total}", total - 1))
                    .insert_header("etag", "\"v1\"")
                    .set_body_bytes(self.body[start..].to_vec())
            }
            _ => ResponseTemplate::new(200)
                .insert_header("accept-ranges", "bytes")
                .insert_header("etag", "\"v1\"")
                .set_body_bytes(self.body.clone()),
        }
    }
}

#[tokio::test]
async fn resumes_partial_download_with_range() {
    let server = MockServer::start().await;
    let body: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let calls = Arc::new(AtomicU32::new(0));
    let ranged = Arc::new(AtomicU32::new(0));
    Mock::given(method("GET"))
        .respond_with(RangeResponder { body: body.clone(), calls: calls.clone(), ranged: ranged.clone() })
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("big.bin");
    let url = format!("{}/big.bin", server.uri());
    // Simulates an interrupted previous run: `.part` with the prefix plus the resume state.
    std::fs::write(dir.path().join("big.bin.part"), &body[..70_000]).unwrap();
    std::fs::write(
        dir.path().join("big.bin.part.json"),
        serde_json::json!({ "url": url, "etag": "\"v1\"", "total": body.len() }).to_string(),
    )
    .unwrap();

    let d = Downloader::with_options(client(), DownloaderOptions { resume_min_size: 1, ..Default::default() });
    d.download(&spec(url, dest.clone(), &body), &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert_eq!(ranged.load(Ordering::SeqCst), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!dir.path().join("big.bin.part.json").exists());
}

#[tokio::test]
async fn stale_partial_without_validator_restarts() {
    let server = MockServer::start().await;
    let body = b"brand new complete file".to_vec();
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    std::fs::write(dir.path().join("f.bin.part"), b"old garbage").unwrap();
    downloader()
        .download(&spec(format!("{}/f.bin", server.uri()), dest.clone(), &body), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
}

#[derive(Default)]
struct CountingProgress {
    bytes: AtomicU64,
    items: AtomicU32,
    errors: AtomicU32,
}

impl ProgressSink for CountingProgress {
    fn stage(&self, _: Stage) {}
    fn bytes(&self, done: u64, _: Option<u64>) {
        self.bytes.store(done, Ordering::SeqCst);
    }
    fn items(&self, done: u32, _: u32) {
        self.items.store(done, Ordering::SeqCst);
    }
    fn log(&self, level: LogLevel, _: &str) {
        if level == LogLevel::Error {
            self.errors.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[tokio::test]
async fn download_all_reports_progress() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mut specs = Vec::new();
    let mut total = 0u64;
    for i in 0..20 {
        let body = format!("object number {i}").repeat(i + 1).into_bytes();
        total += body.len() as u64;
        Mock::given(path(format!("/o/{i}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
            .mount(&server)
            .await;
        specs.push(spec(format!("{}/o/{i}", server.uri()), dir.path().join(format!("o/{i}")), &body));
    }
    let progress = Arc::new(CountingProgress::default());
    let d = Downloader::with_options(
        client(),
        DownloaderOptions { max_parallel: 4, max_per_host: 2, retry: fast_retry(), ..Default::default() },
    );
    let report = d.download_all(specs.clone(), progress.clone(), &CancellationToken::new()).await.unwrap();
    assert_eq!(report.downloaded, 20);
    assert_eq!(report.bytes, total);
    assert_eq!(progress.items.load(Ordering::SeqCst), 20);
    assert_eq!(progress.bytes.load(Ordering::SeqCst), total);

    // Everything present: only verifies.
    let report = d.download_all(specs, progress.clone(), &CancellationToken::new()).await.unwrap();
    assert_eq!((report.downloaded, report.skipped), (0, 20));
}

#[tokio::test]
async fn download_all_fails_fast_on_integrity_error() {
    let server = MockServer::start().await;
    Mock::given(path("/bad"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"x".to_vec()))
        .mount(&server)
        .await;
    Mock::given(path("/slow"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"y".to_vec()).set_delay(Duration::from_secs(10)))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let mut bad = spec(format!("{}/bad", server.uri()), dir.path().join("bad"), b"x");
    bad.hash = Some(Hash::Sha1(sha1_hex(b"z")));
    let slow = spec(format!("{}/slow", server.uri()), dir.path().join("slow"), b"y");
    let progress = Arc::new(CountingProgress::default());
    let started = std::time::Instant::now();
    let err =
        downloader().download_all(vec![slow, bad], progress.clone(), &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, NetError::HashMismatch { .. }), "{err:?}");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(progress.errors.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn http_cache_revalidates_with_304_and_works_offline() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(header("if-none-match", "\"abc\""))
        .respond_with(ResponseTemplate::new(304))
        .with_priority(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"abc\"")
                .set_body_json(serde_json::json!({"version": 1})),
        )
        .with_priority(2)
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let cache = HttpCache::new(client(), dir.path().join("http"));
    let url = format!("{}/manifest.json", server.uri());

    let first = cache.get_json_cached::<serde_json::Value>(&url, Duration::ZERO).await.unwrap();
    assert_eq!(first.value["version"], 1);
    assert!(!first.from_cache);

    // max_age = 0: revalidates with If-None-Match and gets 304.
    let second = cache.get_json_cached::<serde_json::Value>(&url, Duration::ZERO).await.unwrap();
    assert_eq!(second.value["version"], 1);
    assert!(second.from_cache && !second.stale);

    // Fresh: no request (expect() checks the count).
    let third = cache.get_json_cached::<serde_json::Value>(&url, Duration::from_secs(3600)).await.unwrap();
    assert!(third.from_cache);

    server.verify().await;

    // Server failing: return the cached copy marked as stale.
    server.reset().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(503)).mount(&server).await;
    let offline = cache.get_json_cached::<serde_json::Value>(&url, Duration::ZERO).await.unwrap();
    assert_eq!(offline.value["version"], 1);
    assert!(offline.stale);

    // Network unreachable (closed port): same, using a pre-populated cache entry.
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/gone.json", l.local_addr().unwrap())
    };
    let key = hex::encode(sha2::Sha256::digest(dead.as_bytes()));
    std::fs::write(dir.path().join(format!("http/{key}.body")), br#"{"version":2}"#).unwrap();
    std::fs::write(
        dir.path().join(format!("http/{key}.meta.json")),
        serde_json::json!({ "url": dead, "fetched_at": 0 }).to_string(),
    )
    .unwrap();
    let offline = cache.get_json_cached::<serde_json::Value>(&dead, Duration::ZERO).await.unwrap();
    assert_eq!(offline.value["version"], 2);
    assert!(offline.stale);
}

#[tokio::test]
async fn http_cache_does_not_mask_404_without_copy() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(404)).mount(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let cache = HttpCache::new(client(), dir.path().join("http"));
    let err =
        cache.get_json_cached::<serde_json::Value>(&format!("{}/x", server.uri()), Duration::ZERO).await.unwrap_err();
    assert!(matches!(err, NetError::Status { status: 404, .. }));
}

#[tokio::test]
async fn rate_limit_spaces_requests_per_host() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(header_exists("user-agent"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!(1)))
        .mount(&server)
        .await;
    let host = url::Url::parse(&server.uri()).unwrap().host_str().unwrap().to_owned();
    let http = client().with_host_rate_limit(&host, RateLimit { requests: 2, per: Duration::from_millis(400) });
    let started = std::time::Instant::now();
    for _ in 0..4 {
        let _: serde_json::Value = http.get_json(&format!("{}/api", server.uri())).await.unwrap();
    }
    // burst of 2, then 1 every 200 ms.
    assert!(started.elapsed() >= Duration::from_millis(350), "{:?}", started.elapsed());
}
