//! `MetaClient` against a local fake HTTP server (no internet access).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hermes_core::LoaderKind;
use hermes_meta::*;
use hermes_net::{HttpClient, HttpClientConfig};
use hermes_store::DataDirs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

#[derive(Clone, Default)]
struct FakeServer {
    routes: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    hits: Arc<Mutex<HashMap<String, usize>>>,
    total: Arc<AtomicUsize>,
    base: String,
}

impl FakeServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = FakeServer {
            base,
            ..Default::default()
        };
        let s = server.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let s = s.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let path = req.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    s.total.fetch_add(1, Ordering::SeqCst);
                    *s.hits.lock().unwrap().entry(path.clone()).or_default() += 1;
                    let body = s.routes.lock().unwrap().get(&path).cloned();
                    let (status, body) = match body {
                        Some(b) => ("200 OK", b),
                        None => ("404 Not Found", b"not found".to_vec()),
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        server
    }

    fn route(&self, path: &str, body: Vec<u8>) {
        self.routes.lock().unwrap().insert(path.to_owned(), body);
    }

    fn unroute_all(&self) {
        self.routes.lock().unwrap().clear();
    }

    fn hits(&self, path: &str) -> usize {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }
}

/// Manifest fixture with URLs rewritten to the fake server.
fn local_manifest(server: &FakeServer) -> VersionManifest {
    let mut m: VersionManifest =
        serde_json::from_slice(&fixture("version_manifest_v2.json")).unwrap();
    for v in &mut m.versions {
        v.url = server.url(&format!("/v/{}.json", v.id));
    }
    m
}

async fn setup() -> (FakeServer, MetaClient, tempfile::TempDir) {
    let server = FakeServer::start().await;
    let manifest = local_manifest(&server);
    server.route("/manifest.json", serde_json::to_vec(&manifest).unwrap());
    for id in ["1.21.1", "1.12.2", "b1.7.3"] {
        server.route(&format!("/v/{id}.json"), fixture(&format!("{id}.json")));
    }
    server.route(
        "/fabric/v2/versions/loader/1.21.1",
        fixture("fabric_loaders_1.21.1.json"),
    );
    server.route(
        "/fabric/v2/versions/loader/1.21.1/0.16.10/profile/json",
        fixture("fabric-loader-0.16.10-1.21.1.json"),
    );
    server.route(
        "/quilt/v3/versions/loader/1.21.1",
        fixture("quilt_loaders_1.21.1.json"),
    );
    server.route(
        "/quilt/v3/versions/loader/1.21.1/0.27.1/profile/json",
        fixture("quilt-loader-0.27.1-1.21.1.json"),
    );
    server.route(
        "/forge/maven-metadata.xml",
        fixture("forge_maven-metadata.xml"),
    );
    server.route(
        "/forge/promotions_slim.json",
        fixture("forge_promotions_slim.json"),
    );
    server.route("/neoforge/neoforge", fixture("neoforge_versions.json"));
    server.route(
        "/neoforge/forge",
        fixture("neoforge_legacy_forge_versions.json"),
    );

    let dir = tempfile::tempdir().unwrap();
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let endpoints = MetaEndpoints {
        mojang_manifest: server.url("/manifest.json"),
        fabric_meta: server.url("/fabric"),
        quilt_meta: server.url("/quilt/"),
        forge_maven_metadata: server.url("/forge/maven-metadata.xml"),
        forge_promotions: server.url("/forge/promotions_slim.json"),
        neoforge_versions: server.url("/neoforge/neoforge"),
        neoforge_legacy_versions: server.url("/neoforge/forge"),
    };
    let client = MetaClient::new(http, DataDirs::at(dir.path())).with_endpoints(endpoints);
    (server, client, dir)
}

#[tokio::test]
async fn manifest_is_cached_with_ttl() {
    let (server, client, dir) = setup().await;
    let m = client.manifest(CachePolicy::Normal).await.unwrap();
    assert_eq!(m.latest.release, "26.3");
    assert!(
        dir.path()
            .join("meta/mojang/version_manifest_v2.json")
            .is_file()
    );

    client.manifest(CachePolicy::Normal).await.unwrap();
    assert_eq!(
        server.hits("/manifest.json"),
        1,
        "fresh cache must not hit the network"
    );

    client.manifest(CachePolicy::Refresh).await.unwrap();
    assert_eq!(server.hits("/manifest.json"), 2);

    // Zero TTL: always refetch.
    let client0 = client.clone().with_ttls(Duration::ZERO, Duration::ZERO);
    client0.manifest(CachePolicy::Normal).await.unwrap();
    assert_eq!(server.hits("/manifest.json"), 3);

    // Server gone: stale cache is used; offline policy works without network.
    server.unroute_all();
    assert_eq!(
        client0
            .manifest(CachePolicy::Refresh)
            .await
            .unwrap()
            .latest
            .release,
        "26.3"
    );
    let before = server.total.load(Ordering::SeqCst);
    assert_eq!(
        client0
            .manifest(CachePolicy::Offline)
            .await
            .unwrap()
            .latest
            .release,
        "26.3"
    );
    assert_eq!(server.total.load(Ordering::SeqCst), before);
}

#[tokio::test]
async fn offline_without_cache_fails() {
    let (_server, client, _dir) = setup().await;
    assert!(matches!(
        client.manifest(CachePolicy::Offline).await,
        Err(MetaError::NotCached(_))
    ));
}

#[tokio::test]
async fn version_json_is_verified_and_cached() {
    let (server, client, dir) = setup().await;
    let v = client
        .version_json_by_id("1.21.1", CachePolicy::Normal)
        .await
        .unwrap();
    assert_eq!(v.id, "1.21.1");
    assert!(
        dir.path()
            .join("meta/mojang/versions/1.21.1.json")
            .is_file()
    );
    client
        .version_json_by_id("1.21.1", CachePolicy::Normal)
        .await
        .unwrap();
    assert_eq!(server.hits("/v/1.21.1.json"), 1);

    // Tampered cache is detected and replaced.
    std::fs::write(
        dir.path().join("meta/mojang/versions/1.21.1.json"),
        b"{\"id\":\"evil\"}",
    )
    .unwrap();
    assert_eq!(
        client
            .version_json_by_id("1.21.1", CachePolicy::Normal)
            .await
            .unwrap()
            .id,
        "1.21.1"
    );
    assert_eq!(server.hits("/v/1.21.1.json"), 2);

    // Tampered upstream is rejected and not cached.
    let mut bad = fixture("1.12.2.json");
    bad.extend_from_slice(b" ");
    server.route("/v/1.12.2.json", bad);
    let err = client
        .version_json_by_id("1.12.2", CachePolicy::Normal)
        .await
        .unwrap_err();
    assert!(matches!(err, MetaError::HashMismatch { .. }), "{err}");
    assert!(!dir.path().join("meta/mojang/versions/1.12.2.json").exists());

    assert!(matches!(
        client
            .version_json_by_id("9.9.9", CachePolicy::Normal)
            .await,
        Err(MetaError::UnknownVersion(_))
    ));
}

#[tokio::test]
async fn asset_index_is_verified_and_stored_for_the_game() {
    let (server, client, dir) = setup().await;
    let mut v = client
        .version_json_by_id("b1.7.3", CachePolicy::Normal)
        .await
        .unwrap();
    let body = fixture("assets_pre-1.6.json");
    server.route("/assets/pre-1.6.json", body.clone());
    let r = v.asset_index.as_mut().unwrap();
    r.url = server.url("/assets/pre-1.6.json");
    // The fixture is trimmed, so point the expected hash at the trimmed bytes.
    r.sha1 = {
        use sha1::Digest;
        hex::encode(sha1::Sha1::digest(&body))
    };
    let index = client.asset_index(&v).await.unwrap();
    assert!(index.map_to_resources);
    assert!(dir.path().join("assets/indexes/pre-1.6.json").is_file());

    // Wrong expected hash: rejected and not written.
    let r = v.asset_index.as_mut().unwrap();
    r.id = "other".into();
    r.sha1 = "0".repeat(40);
    assert!(matches!(
        client.asset_index(&v).await,
        Err(MetaError::HashMismatch { .. })
    ));
    assert!(!dir.path().join("assets/indexes/other.json").exists());
}

#[tokio::test]
async fn fabric_and_quilt_profiles_resolve_over_vanilla() {
    let (server, client, dir) = setup().await;

    let versions = client
        .loader_versions(LoaderKind::Fabric, "1.21.1", CachePolicy::Normal)
        .await
        .unwrap();
    assert_eq!(versions[0].version, "0.20.1");
    client
        .loader_versions(LoaderKind::Fabric, "1.21.1", CachePolicy::Normal)
        .await
        .unwrap();
    assert_eq!(server.hits("/fabric/v2/versions/loader/1.21.1"), 1);
    assert!(dir.path().join("meta/fabric/loaders/1.21.1.json").is_file());

    let resolved = client
        .resolved_loader_version(LoaderKind::Fabric, "1.21.1", "0.16.10")
        .await
        .unwrap();
    assert_eq!(resolved.id, "fabric-loader-0.16.10-1.21.1");
    assert_eq!(
        resolved.main_class.as_deref(),
        Some("net.fabricmc.loader.impl.launch.knot.KnotClient")
    );
    assert_eq!(resolved.asset_index_id(), "17");
    assert_eq!(required_java_major(&resolved), 21);
    assert!(
        dir.path()
            .join("meta/fabric/profiles/1.21.1/0.16.10.json")
            .is_file()
    );

    let quilt = client
        .loader_versions(LoaderKind::Quilt, "1.21.1", CachePolicy::Normal)
        .await
        .unwrap();
    assert_eq!(quilt[0].version, "0.24.0");
    let q = client
        .resolved_loader_version(LoaderKind::Quilt, "1.21.1", "0.27.1")
        .await
        .unwrap();
    assert_eq!(
        q.main_class.as_deref(),
        Some("org.quiltmc.loader.impl.launch.knot.KnotClient")
    );

    assert!(
        client
            .loader_versions(LoaderKind::Vanilla, "1.21.1", CachePolicy::Normal)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        client
            .loader_profile(LoaderKind::Forge, "1.20.1", "47.3.0")
            .await,
        Err(MetaError::Unsupported(_))
    ));
    // Unsafe ids never reach the filesystem.
    assert!(matches!(
        client.loader_profile(LoaderKind::Fabric, "../x", "1").await,
        Err(MetaError::UnsafePath(_))
    ));
}

#[tokio::test]
async fn forge_and_neoforge_lists() {
    let (_server, client, _dir) = setup().await;
    let forge = client
        .loader_versions(LoaderKind::Forge, "26.3", CachePolicy::Normal)
        .await
        .unwrap();
    assert!(forge.iter().any(|v| v.version == "66.1.9" && v.recommended));
    let neo = client
        .loader_versions(LoaderKind::NeoForge, "1.21.1", CachePolicy::Normal)
        .await
        .unwrap();
    assert_eq!(neo[0].version, "21.1.268");
    let neo_legacy = client
        .loader_versions(LoaderKind::NeoForge, "1.20.1", CachePolicy::Normal)
        .await
        .unwrap();
    assert_eq!(neo_legacy[0].maven_version, "1.20.1-47.1.106");
    assert!(
        client
            .loader_versions(LoaderKind::NeoForge, "1.12.2", CachePolicy::Normal)
            .await
            .unwrap()
            .is_empty()
    );
}
