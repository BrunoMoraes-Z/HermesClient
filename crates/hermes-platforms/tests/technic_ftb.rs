//! Technic, Solder and FTB (experimental, read-only) clients against a fake server, plus icons.

use hermes_net::{HttpClient, HttpClientConfig};
use hermes_platforms::ftb::FtbClient;
use hermes_platforms::icons;
use hermes_platforms::technic::{SolderClient, TechnicClient, verify_md5};
use hermes_platforms::{Platform, PlatformError};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn json(name: &str) -> ResponseTemplate {
    let body = std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    ResponseTemplate::new(200).set_body_raw(body, "application/json")
}

fn http() -> HttpClient {
    HttpClient::new(HttpClientConfig::default()).unwrap()
}

#[tokio::test]
async fn technic_modpack_and_search() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/modpack/tekkitmain"))
        .and(query_param("build", "hermes"))
        .respond_with(json("technic/modpack.json"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/search"))
        .and(query_param("build", "hermes"))
        .and(query_param("q", "tekkit"))
        .respond_with(json("technic/search.json"))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/modpack/nope")).respond_with(ResponseTemplate::new(404)).mount(&server).await;
    let c = TechnicClient::with_base_url(http(), server.uri(), "hermes");

    let p = c.modpack("tekkitmain").await.unwrap();
    assert_eq!(p.id, "552547");
    assert_eq!(p.display_name, "Tekkit");
    assert_eq!(p.minecraft.as_deref(), Some("1.4.7"));
    assert!(p.url.is_none());
    assert_eq!(p.solder_url(), Some("https://solder.technicpack.net/api/"));
    let icon = icons::technic_icon(&p).unwrap();
    assert!(icon.url.contains("/pack-icons/"));
    assert_eq!(icon.library_key(), "packs/technic-552547");

    let hits = c.search("tekkit").await.unwrap();
    assert!(hits.iter().any(|h| h.slug == "tekkitmain" && h.id == "552547"));

    assert!(matches!(
        c.modpack("nope").await.unwrap_err(),
        PlatformError::NotFound { platform: Platform::Technic, .. }
    ));
}

#[tokio::test]
async fn solder_builds_and_md5() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/modpack/tekkitmain"))
        .respond_with(json("technic/solder_modpack.json"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/modpack/tekkitmain/1.2.9i"))
        .respond_with(json("technic/solder_build.json"))
        .mount(&server)
        .await;
    let c = SolderClient::new(http());
    let base = format!("{}/api/", server.uri());
    let pack = c.modpack(&base, "tekkitmain").await.unwrap();
    assert_eq!(pack.recommended.as_deref(), Some("1.2.9i"));
    assert!(pack.builds.contains(&"1.2.9i".to_string()));

    let build = c.build(&base, "tekkitmain", "1.2.9i").await.unwrap();
    assert_eq!(build.minecraft, "1.6.4");
    assert_eq!(build.java, None);
    assert_eq!(build.memory, None);
    let m = &build.mods[0];
    assert_eq!(m.md5.len(), 32);
    let dir = tempfile::tempdir().unwrap();
    let spec = m.to_download_spec(dir.path()).unwrap();
    assert_eq!(spec.url, m.url);
    assert!(spec.dest.starts_with(dir.path()));
    assert_eq!(spec.size, m.filesize);

    let f = dir.path().join("x.zip");
    std::fs::write(&f, b"abc").unwrap();
    assert!(verify_md5(&f, "900150983CD24FB0D6963F7D28E17F72").unwrap());
    assert!(!verify_md5(&f, "00000000000000000000000000000000").unwrap());
}

#[tokio::test]
async fn ftb_read_only_listing() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/modpack/all")).respond_with(json("ftb/all.json")).mount(&server).await;
    Mock::given(method("GET")).and(path("/modpack/126")).respond_with(json("ftb/modpack.json")).mount(&server).await;
    Mock::given(method("GET"))
        .and(path("/modpack/1"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(r#"{"status":"error","message":"Modpack not found"}"#, "application/json"),
        )
        .mount(&server)
        .await;
    let c = FtbClient::with_base_url(http(), server.uri());
    let ids = c.list_all().await.unwrap();
    assert_eq!(ids.len(), 5);

    let p = c.modpack(126).await.unwrap();
    assert_eq!(p.name, "FTB Presents Direwolf20 1.21");
    let v = &p.versions[0];
    assert!(v.targets.iter().any(|t| t.name == "minecraft" && t.version == "1.21.1"));
    assert!(v.targets.iter().any(|t| t.kind == "modloader" && t.name == "neoforge"));
    let icon = icons::ftb_icon(&p).unwrap();
    assert!(icon.url.starts_with("https://cdn.feed-the-beast.com/"));
    assert_eq!(icon.file_name(), "ftb-126.png");

    assert!(matches!(c.modpack(1).await.unwrap_err(), PlatformError::InvalidResponse { platform: Platform::Ftb, .. }));
}
