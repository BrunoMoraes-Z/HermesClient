//! CurseForge client against a fake server (fixtures hand-written from the public API schema).

use hermes_core::LoaderKind;
use hermes_core::jobs::ErrorAction;
use hermes_core::{Localize, Message};
use hermes_net::{HttpClient, HttpClientConfig};
use hermes_platforms::curseforge::{self, CurseForgeClient, CurseForgeConfig};
use hermes_platforms::{
    ContentProvider, DependencyKind, FileHashes, Platform, PlatformError, ProjectType, ReleaseChannel, SearchQuery,
    SearchSort, VersionFilter,
};
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn json(name: &str) -> ResponseTemplate {
    let body =
        std::fs::read_to_string(format!("{}/tests/fixtures/curseforge/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    ResponseTemplate::new(200).set_body_raw(body, "application/json")
}

fn client(server: &MockServer) -> CurseForgeClient {
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let cfg = CurseForgeConfig { base_url: server.uri(), ..CurseForgeConfig::with_key("test-key") };
    CurseForgeClient::new(http, cfg)
}

#[test]
fn loader_kind_to_mod_loader_type() {
    assert_eq!(curseforge::mod_loader_type(LoaderKind::Forge), Some(1));
    assert_eq!(curseforge::mod_loader_type(LoaderKind::Fabric), Some(4));
    assert_eq!(curseforge::mod_loader_type(LoaderKind::Quilt), Some(5));
    assert_eq!(curseforge::mod_loader_type(LoaderKind::NeoForge), Some(6));
    assert_eq!(curseforge::mod_loader_type(LoaderKind::Vanilla), None);
    for l in [LoaderKind::Forge, LoaderKind::Fabric, LoaderKind::Quilt, LoaderKind::NeoForge] {
        assert_eq!(curseforge::loader_from_mod_loader_type(curseforge::mod_loader_type(l).unwrap()), Some(l));
    }
    assert_eq!(ProjectType::Mod.curseforge_class_id(), 6);
    assert_eq!(ProjectType::Modpack.curseforge_class_id(), 4471);
    assert_eq!(ProjectType::ResourcePack.curseforge_class_id(), 12);
    assert_eq!(ProjectType::Shader.curseforge_class_id(), 6552);
    assert_eq!(ProjectType::DataPack.curseforge_class_id(), 6945);

    // modLoaderType is only sent together with gameVersion.
    let q = SearchQuery { loader: Some(LoaderKind::Fabric), ..SearchQuery::default() };
    assert!(!CurseForgeClient::search_params(&q).iter().any(|(k, _)| *k == "modLoaderType"));
    let q = SearchQuery {
        loader: Some(LoaderKind::Fabric),
        game_version: Some("1.20.1".into()),
        limit: 500,
        ..SearchQuery::default()
    };
    let p = CurseForgeClient::search_params(&q);
    assert!(p.contains(&("modLoaderType", "4".into())));
    assert!(p.contains(&("pageSize", "50".into())));
    assert!(p.contains(&("gameId", "432".into())));
}

#[tokio::test]
async fn missing_key_disables_provider_with_friendly_error() {
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let c = CurseForgeClient::new(http, CurseForgeConfig::default());
    assert!(!ContentProvider::is_enabled(&c));
    let err = ContentProvider::search(&c, &SearchQuery::default()).await.unwrap_err();
    assert!(matches!(err, PlatformError::Disabled { platform: Platform::CurseForge, .. }));
    assert_eq!(err.message(), Message::new("platforms-curseforge-key-missing").arg("env", curseforge::API_KEY_ENV));
    assert_eq!(err.to_user_error().title, Message::new("platforms-provider-disabled-title"));
    assert!(
        !CurseForgeClient::new(HttpClient::new(HttpClientConfig::default()).unwrap(), CurseForgeConfig::with_key("  "))
            .is_enabled()
    );
}

#[tokio::test]
async fn search_sends_key_and_filters() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .and(header("x-api-key", "test-key"))
        .and(query_param("gameId", "432"))
        .and(query_param("classId", "6"))
        .and(query_param("searchFilter", "jei"))
        .and(query_param("gameVersion", "1.20.1"))
        .and(query_param("modLoaderType", "1"))
        .and(query_param("sortField", "6"))
        .and(query_param("sortOrder", "desc"))
        .respond_with(json("search.json"))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    let q = SearchQuery {
        text: "jei".into(),
        game_version: Some("1.20.1".into()),
        loader: Some(LoaderKind::Forge),
        sort: SearchSort::Downloads,
        ..SearchQuery::default()
    };
    let res = c.search(&q).await.unwrap();
    assert_eq!(res.total, 1);
    let h = &res.hits[0];
    assert_eq!(h.platform, Platform::CurseForge);
    assert_eq!(h.id, "238222");
    assert_eq!(h.author, "mezz");
    assert_eq!(h.project_type, Some(ProjectType::Mod));
    assert_eq!(h.page_url, "https://www.curseforge.com/minecraft/mc-mods/jei");
    assert!(h.icon_url.as_deref().unwrap().contains("/thumbnails/"));
    assert_eq!(h.game_versions, vec!["1.20.1"]);
}

#[tokio::test]
async fn files_mark_blocked_downloads_as_manual() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/238222/files"))
        .and(query_param("gameVersion", "1.20.1"))
        .and(query_param("modLoaderType", "1"))
        .respond_with(json("files.json"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/mods"))
        .and(body_json(serde_json::json!({ "modIds": [238222] })))
        .respond_with(json("mods.json"))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    let vs = ContentProvider::versions(
        &c,
        "238222",
        &VersionFilter { game_version: Some("1.20.1".into()), loader: Some(LoaderKind::Forge) },
    )
    .await
    .unwrap();
    assert_eq!(vs.len(), 2);
    let ok = &vs[0];
    assert_eq!(ok.id, "4712345");
    assert_eq!(ok.channel, ReleaseChannel::Release);
    assert_eq!(ok.game_versions, vec!["1.20.1"]);
    assert_eq!(ok.loaders, vec!["forge"]);
    let f = ok.primary_file().unwrap();
    assert_eq!(f.hashes.sha1.as_deref(), Some("aabbccddeeff00112233445566778899aabbccdd"));
    assert_eq!(f.hashes.md5.as_deref(), Some("0123456789abcdef0123456789abcdef"));
    assert_eq!(f.hashes.murmur2, Some(3_608_431_418));
    assert!(f.download_url().is_ok());
    let kinds: Vec<_> = ok.dependencies.iter().map(|d| d.kind).collect();
    assert_eq!(kinds, vec![DependencyKind::Required, DependencyKind::Optional, DependencyKind::Embedded]);

    let blocked = &vs[1];
    assert_eq!(blocked.channel, ReleaseChannel::Beta);
    let bf = blocked.primary_file().unwrap();
    assert!(bf.url.is_none());
    let err = bf.download_url().unwrap_err();
    let PlatformError::ManualDownload(m) = &err else { panic!("expected manual download, got {err:?}") };
    assert_eq!(m.page_url, "https://www.curseforge.com/minecraft/mc-mods/jei/download/4700000");
    assert_eq!(m.file_name, "jei-1.20.1-forge-15.1.0.jar");
    assert_eq!(
        err.to_user_error().actions,
        vec![ErrorAction::ManualDownload {
            url: "https://www.curseforge.com/minecraft/mc-mods/jei/download/4700000".into(),
            file_name: "jei-1.20.1-forge-15.1.0.jar".into()
        }]
    );
    assert_eq!(err.message().id, "platforms-manual-download");
}

#[tokio::test]
async fn fingerprint_lookup() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/fingerprints/432"))
        .and(body_json(serde_json::json!({ "fingerprints": [3608431418u32] })))
        .respond_with(json("fingerprints.json"))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    let hashes = FileHashes { murmur2: Some(3_608_431_418), ..FileHashes::default() };
    let v = c.version_by_hash(&hashes).await.unwrap().expect("exact match");
    assert_eq!(v.project_id, "238222");
    assert_eq!(v.id, "4712345");
    assert!(c.version_by_hash(&FileHashes::default()).await.is_err());
}

#[tokio::test]
async fn data_pack_class_is_looked_up() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/categories"))
        .and(query_param("gameId", "432"))
        .and(query_param("classesOnly", "true"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": [
            { "id": 6, "name": "Mods", "slug": "mc-mods", "isClass": true },
            { "id": 9999, "name": "Data Packs", "slug": "data-packs", "isClass": true },
        ]})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .and(query_param("classId", "9999"))
        .and(query_param("gameVersion", "1.21.1"))
        .respond_with(json("search.json"))
        .expect(2)
        .mount(&server)
        .await;
    let c = client(&server);
    assert_eq!(c.class_id(ProjectType::Mod).await, 6, "other types keep their built-in ids");
    let q = SearchQuery {
        project_type: ProjectType::DataPack,
        game_version: Some("1.21.1".into()),
        loader: Some(LoaderKind::Fabric),
        ..SearchQuery::default()
    };
    c.search(&q).await.unwrap();
    // Second search: the class id comes from the cache (the categories mock expects one call).
    c.search(&q).await.unwrap();
    let p = CurseForgeClient::search_params_with_class(&q, 9999);
    assert!(!p.iter().any(|(k, _)| *k == "modLoaderType"), "data packs are not filtered by loader");
}

#[tokio::test]
async fn data_pack_class_falls_back_when_the_lookup_fails() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/categories"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    assert_eq!(client(&server).class_id(ProjectType::DataPack).await, 6945);
}

#[tokio::test]
async fn file_changelog_is_returned_or_none() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/925200/files/6000001/changelog"))
        .and(header("x-api-key", "test-key"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(r#"{"data":"<p>Updated <b>Create</b></p>"}"#, "application/json"),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/925200/files/6000002/changelog"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"data":"  "}"#, "application/json"))
        .mount(&server)
        .await;
    let c = client(&server);
    assert_eq!(c.file_changelog(925_200, 6_000_001).await.unwrap().as_deref(), Some("<p>Updated <b>Create</b></p>"));
    assert_eq!(c.file_changelog(925_200, 6_000_002).await.unwrap(), None);
    assert_eq!(c.file_changelog(925_200, 404).await.unwrap(), None, "unknown file: no changelog");
}
