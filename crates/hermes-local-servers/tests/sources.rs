//! Modrinth, Hangar and CurseForge server content against wiremock (no internet).

use hermes_core::SecretString;
use hermes_local_servers::ServerKind;
use hermes_local_servers::sources::{ContentSources, ContentType, Source};
use hermes_net::{Downloader, HttpClient, HttpClientConfig};
use serde_json::json;
use sha2::Digest;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn http() -> HttpClient {
    HttpClient::new(HttpClientConfig::default()).unwrap()
}

#[tokio::test]
async fn modrinth_plugins_use_server_loaders_and_sha512() {
    let server = MockServer::start().await;
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .and(query_param(
            "facets",
            r#"[["project_type:plugin"],["categories:paper","categories:spigot","categories:bukkit"],["versions:1.21.4"],["server_side:required","server_side:optional"]]"#,
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"hits": [{
            "project_id": "Vebnzrzj", "slug": "luckperms", "title": "LuckPerms", "author": "Luck",
            "description": "Permissions", "downloads": 10, "project_type": "plugin"}]})))
        .expect(1)
        .mount(&server)
        .await;
    let jar = b"plugin jar".to_vec();
    let sha512 = hex::encode(sha2::Sha512::digest(&jar));
    Mock::given(method("GET"))
        .and(path("/v2/project/Vebnzrzj/version"))
        .and(query_param("loaders", r#"["paper","spigot","bukkit"]"#))
        .and(query_param("game_versions", r#"["1.21.4"]"#))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "b1", "project_id": "Vebnzrzj", "name": "5.5 beta", "version_number": "5.5", "version_type": "beta",
             "game_versions": ["1.21.4"], "loaders": ["paper"], "files": [{"url": format!("{uri}/f/lp.jar"), "filename": "LuckPerms.jar", "primary": true, "size": 10, "hashes": {"sha512": sha512, "sha1": "a".repeat(40)}}], "dependencies": []},
            {"id": "r1", "project_id": "Vebnzrzj", "name": "5.4", "version_number": "5.4", "version_type": "release",
             "game_versions": ["1.21.4"], "loaders": ["bukkit"], "files": [{"url": format!("{uri}/f/lp.jar"), "filename": "LuckPerms.jar", "primary": true, "size": 10, "hashes": {"sha512": sha512}}],
             "dependencies": [{"project_id": "vault", "dependency_type": "required"}]}
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/f/lp.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(jar.clone()))
        .mount(&server)
        .await;

    let src = ContentSources::with_bases(http(), format!("{uri}/v2"), format!("{uri}/hangar"));
    let hits = src.search_modrinth("luck", ContentType::Plugin, ServerKind::Paper, "1.21.4", 0, 20).await.unwrap();
    assert_eq!(hits[0].title, "LuckPerms");
    assert_eq!(hits[0].page_url, "https://modrinth.com/plugin/luckperms");
    assert!(
        src.search_modrinth("x", ContentType::Mod, ServerKind::Paper, "1.21.4", 0, 20).await.unwrap().is_empty(),
        "Paper loads no mods"
    );
    let versions = src.modrinth_versions("Vebnzrzj", ContentType::Plugin, ServerKind::Paper, "1.21.4").await.unwrap();
    let pick = ContentSources::pick(&versions).unwrap();
    assert_eq!(pick.version_id, "r1", "stable release preferred");
    assert_eq!(pick.required, ["vault"]);
    let dir = tempfile::tempdir().unwrap();
    let dl = Downloader::new(http(), 2);
    let file = src.download(&dl, pick, dir.path(), &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(file).unwrap(), jar);

    let mut tampered = pick.clone();
    tampered.sha512 = Some("0".repeat(128));
    tampered.file_name = "other.jar".into();
    assert!(src.download(&dl, &tampered, dir.path(), &CancellationToken::new()).await.is_err());
    assert!(!dir.path().join("other.jar").exists());
    let mut evil = pick.clone();
    evil.file_name = "../evil.jar".into();
    assert!(src.download(&dl, &evil, dir.path(), &CancellationToken::new()).await.is_err());
}

#[tokio::test]
async fn hangar_versions_need_a_sha256() {
    let server = MockServer::start().await;
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path("/hangar/projects"))
        .and(query_param("platform", "PAPER"))
        .and(query_param("version", "1.21.4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"pagination": {"count": 1}, "result": [{
            "id": 12, "name": "ViaVersion", "namespace": {"owner": "ViaVersion", "slug": "ViaVersion"},
            "description": "Protocol", "stats": {"downloads": 5}, "avatarUrl": null}]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/hangar/projects/ViaVersion/versions"))
        .and(query_param("platformVersion", "1.21.4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result": [
            {"id": 2, "name": "5.2.0", "channel": {"name": "Release"}, "downloads": {"PAPER": {
                "fileInfo": {"name": "ViaVersion-5.2.0.jar", "sizeBytes": 10, "sha256Hash": "ab".repeat(32)},
                "externalUrl": null, "downloadUrl": format!("{uri}/cdn/ViaVersion-5.2.0.jar")}},
             "platformDependencies": {"PAPER": ["1.21.4"]},
             "pluginDependencies": {"PAPER": [{"name": "ViaBackwards", "required": false}]}},
            {"id": 1, "name": "ext", "channel": {"name": "Release"}, "downloads": {"PAPER": {
                "fileInfo": null, "externalUrl": "https://example.com/x.jar", "downloadUrl": null}}}
        ]})))
        .mount(&server)
        .await;
    let src = ContentSources::with_bases(http(), format!("{uri}/v2"), format!("{uri}/hangar"));
    let hits = src.search_hangar("via", ServerKind::Paper, "1.21.4", 0, 10).await.unwrap();
    assert_eq!((hits[0].slug.as_str(), hits[0].source), ("ViaVersion", Source::Hangar));
    assert!(src.search_hangar("via", ServerKind::Fabric, "1.21.4", 0, 10).await.unwrap().is_empty());
    let v = src.hangar_versions("ViaVersion", ServerKind::Paper, "1.21.4").await.unwrap();
    assert_eq!(v.len(), 1, "external downloads without a hash are skipped");
    assert_eq!(v[0].sha256.as_deref(), Some("ab".repeat(32).as_str()));
    assert!(v[0].required.is_empty());
}

#[tokio::test]
async fn curseforge_bukkit_plugins_with_api_key() {
    let server = MockServer::start().await;
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .and(header("x-api-key", "test-key"))
        .and(query_param("gameId", "432"))
        .and(query_param("classId", "5"))
        .and(query_param("gameVersion", "1.21.4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{
            "id": 31043, "name": "WorldEdit", "slug": "worldedit", "summary": "Edit", "downloadCount": 1e7,
            "logo": {"url": "https://media.forgecdn.net/x.png"}, "links": {"websiteUrl": "https://www.curseforge.com/minecraft/bukkit-plugins/worldedit"},
            "authors": [{"name": "sk89q"}]}]})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/31043/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": 2, "displayName": "WorldEdit 7.3", "fileName": "worldedit-bukkit-7.3.jar", "fileDate": "2025-02-01T00:00:00Z", "releaseType": 1,
             "hashes": [{"value": "c".repeat(40), "algo": 1}, {"value": "d".repeat(32), "algo": 2}],
             "downloadUrl": format!("{uri}/files/worldedit.jar"), "fileLength": 10, "gameVersions": ["1.21.4"],
             "dependencies": [{"modId": 99, "relationType": 3}, {"modId": 100, "relationType": 2}]},
            {"id": 1, "displayName": "Old", "fileName": "old.jar", "fileDate": "2024-01-01T00:00:00Z", "releaseType": 1,
             "hashes": [{"value": "e".repeat(40), "algo": 1}], "downloadUrl": null, "gameVersions": ["1.21.4"]}
        ]})))
        .mount(&server)
        .await;
    let plain = ContentSources::with_bases(http(), format!("{uri}/v2"), format!("{uri}/hangar"));
    assert!(
        plain.search_curseforge("we", ContentType::Plugin, ServerKind::Paper, "1.21.4", 0, 10).await.is_err(),
        "no key configured"
    );
    let src = plain.with_curseforge(uri.clone(), SecretString::new("test-key"));
    let hits = src.search_curseforge("we", ContentType::Plugin, ServerKind::Paper, "1.21.4", 0, 10).await.unwrap();
    assert_eq!((hits[0].id.as_str(), hits[0].author.as_str()), ("31043", "sk89q"));
    let v = src.curseforge_versions("31043", ContentType::Plugin, ServerKind::Paper, "1.21.4").await.unwrap();
    assert_eq!(v[0].file_name, "worldedit-bukkit-7.3.jar");
    assert_eq!(v[0].sha1.as_deref(), Some("c".repeat(40).as_str()));
    assert_eq!(v[0].required, ["99"]);
    assert!(v[1].manual_download, "downloadUrl null → manual download");
    let dl = Downloader::new(http(), 2);
    let dir = tempfile::tempdir().unwrap();
    assert!(src.download(&dl, &v[1], dir.path(), &CancellationToken::new()).await.is_err());
    assert!(src.curseforge_versions("../x", ContentType::Plugin, ServerKind::Paper, "").await.is_err());
}
