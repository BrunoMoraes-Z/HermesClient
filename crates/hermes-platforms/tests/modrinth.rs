//! Modrinth client against a fake server serving real (trimmed) API responses.

use hermes_core::LoaderKind;
use hermes_net::{HttpClient, HttpClientConfig};
use hermes_platforms::modrinth::{self, HashAlgorithm, ModrinthClient};
use hermes_platforms::{
    ContentProvider, FileHashes, Platform, ProjectType, ReleaseChannel, SearchQuery, SearchSort, VersionFilter,
};
use wiremock::matchers::{body_json, header_exists, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/fixtures/modrinth/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn json(name: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(fixture(name), "application/json")
}

async fn client(server: &MockServer) -> ModrinthClient {
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    ModrinthClient::with_base_url(http, format!("{}/v2", server.uri()))
}

#[test]
fn loader_kind_to_facets() {
    assert_eq!(modrinth::loader_values(LoaderKind::Fabric), vec!["fabric"]);
    assert_eq!(modrinth::loader_values(LoaderKind::Quilt), vec!["quilt", "fabric"]);
    assert_eq!(modrinth::loader_values(LoaderKind::Forge), vec!["forge"]);
    assert_eq!(modrinth::loader_values(LoaderKind::NeoForge), vec!["neoforge"]);
    assert!(modrinth::loader_values(LoaderKind::Vanilla).is_empty());

    let q = SearchQuery {
        text: "sodium".into(),
        project_type: ProjectType::Mod,
        game_version: Some("1.20.1".into()),
        loader: Some(LoaderKind::Quilt),
        categories: vec!["optimization".into()],
        client_side: true,
        ..SearchQuery::default()
    };
    let facets = serde_json::to_string(&modrinth::search_facets(&q)).unwrap();
    assert_eq!(
        facets,
        r#"[["project_type:mod"],["categories:quilt","categories:fabric"],["versions:1.20.1"],["categories:optimization"],["client_side:required","client_side:optional"]]"#
    );

    // Loader is ignored for resource packs/shaders.
    let q = SearchQuery {
        project_type: ProjectType::Shader,
        loader: Some(LoaderKind::Fabric),
        client_side: false,
        ..SearchQuery::default()
    };
    assert_eq!(serde_json::to_string(&modrinth::search_facets(&q)).unwrap(), r#"[["project_type:shader"]]"#);
}

#[tokio::test]
async fn search_parses_hits_and_sends_facets() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .and(query_param("query", "sodium"))
        .and(query_param("index", "downloads"))
        .and(query_param(
            "facets",
            r#"[["project_type:mod"],["categories:fabric"],["client_side:required","client_side:optional"]]"#,
        ))
        .and(header_exists("user-agent"))
        .respond_with(json("search.json"))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server).await;
    let q = SearchQuery {
        text: "sodium".into(),
        loader: Some(LoaderKind::Fabric),
        sort: SearchSort::Downloads,
        limit: 2,
        ..SearchQuery::default()
    };
    let res = ContentProvider::search(&c, &q).await.unwrap();
    assert!(res.total > 0);
    let hit = &res.hits[0];
    assert_eq!(hit.platform, Platform::Modrinth);
    assert_eq!(hit.id, "AANobbMI");
    assert_eq!(hit.slug, "sodium");
    assert_eq!(hit.title, "Sodium");
    assert_eq!(hit.project_type, Some(ProjectType::Mod));
    assert_eq!(hit.page_url, "https://modrinth.com/mod/sodium");
    assert!(hit.icon_url.as_deref().unwrap().starts_with("https://cdn.modrinth.com/"));
    assert!(hit.game_versions.iter().any(|v| v == "1.20.1"));
    assert!(hit.downloads > 1_000_000);
}

#[tokio::test]
async fn project_and_versions() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/v2/project/sodium")).respond_with(json("project.json")).mount(&server).await;
    Mock::given(method("GET"))
        .and(path("/v2/project/sodium/version"))
        .and(query_param("loaders", r#"["fabric"]"#))
        .and(query_param("game_versions", r#"["1.20.1"]"#))
        .respond_with(json("versions.json"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/project/missing"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let c = client(&server).await;

    let p = c.project("sodium").await.unwrap();
    assert_eq!(p.id, "AANobbMI");
    assert_eq!(p.project_type, Some(ProjectType::Mod));
    assert!(p.loaders.iter().any(|l| l == "fabric"));
    assert!(p.icon_url.is_some());
    assert!(p.source_url.is_some());

    let vs = c
        .versions("sodium", &VersionFilter { game_version: Some("1.20.1".into()), loader: Some(LoaderKind::Fabric) })
        .await
        .unwrap();
    assert_eq!(vs.len(), 2);
    let v = &vs[0];
    assert_eq!(v.project_id, "AANobbMI");
    assert_eq!(v.channel, ReleaseChannel::Release);
    assert!(v.game_versions.contains(&"1.20.1".to_string()));
    assert!(v.loader_kinds().contains(&LoaderKind::Fabric));
    let f = v.primary_file().unwrap();
    assert!(f.primary);
    assert!(f.url.as_deref().unwrap().starts_with("https://cdn.modrinth.com/"));
    assert_eq!(f.hashes.sha1.as_deref().map(str::len), Some(40));
    assert_eq!(f.hashes.sha512.as_deref().map(str::len), Some(128));
    assert!(f.size.unwrap() > 0);
    assert_eq!(f.download_url().unwrap(), f.url.as_deref().unwrap());

    let err = c.project("missing").await.unwrap_err();
    assert!(err.is_not_found());
}

#[tokio::test]
async fn hash_lookups_and_update_check() {
    let server = MockServer::start().await;
    let hash = "9aef1bde780a608724bc707e2124907a12399ea118dc4dbc70efe6234ec8f13ab7bd53ebaab424d8cf91eab98934be7e8f175bf615820d4ee3a08ec0f925964f";
    Mock::given(method("GET"))
        .and(path(format!("/v2/version_file/{hash}")))
        .and(query_param("algorithm", "sha512"))
        .respond_with(json("version_file.json"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/version_file/deadbeef"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .and(body_json(serde_json::json!({ "hashes": [hash], "algorithm": "sha512" })))
        .respond_with(json("version_files.json"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .and(body_json(serde_json::json!({
            "hashes": [hash], "algorithm": "sha512", "loaders": ["quilt", "fabric"], "game_versions": ["1.20.1"]
        })))
        .respond_with(json("version_files_update.json"))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server).await;

    let hashes = FileHashes { sha512: Some(hash.into()), ..FileHashes::default() };
    let v = c.version_by_hash(&hashes).await.unwrap().expect("known file");
    assert_eq!(v.project_id, "AANobbMI");
    assert!(v.files.iter().any(|f| f.hashes.sha512.as_deref() == Some(hash)));
    assert!(c.version_from_hash("deadbeef", HashAlgorithm::Sha1).await.unwrap().is_none());
    assert!(c.version_by_hash(&FileHashes::default()).await.is_err());

    let map = c.versions_from_hashes(&[hash.to_string()], HashAlgorithm::Sha512).await.unwrap();
    assert_eq!(map[hash].project_id, "AANobbMI");

    let upd = c
        .latest_versions_from_hashes(
            &[hash.to_string()],
            HashAlgorithm::Sha512,
            &[LoaderKind::Quilt],
            &["1.20.1".into()],
        )
        .await
        .unwrap();
    assert_eq!(upd[hash].version_number, "mc1.20.1-0.5.13-fabric");
}

#[tokio::test]
async fn categories() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/v2/tag/category")).respond_with(json("categories.json")).mount(&server).await;
    let cats = client(&server).await.categories().await.unwrap();
    assert!(!cats.is_empty());
    assert!(cats.iter().all(|c| !c.name.is_empty() && !c.project_type.is_empty()));
}
