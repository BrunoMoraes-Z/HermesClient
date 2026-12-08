//! Catalogs of every provider against wiremock fixtures (no internet).

use hermes_local_servers::catalog::{CatalogEndpoints, InstallPlan, Integrity};
use hermes_local_servers::{Catalog, LocalServerError, ServerKind};
use hermes_meta::{MetaClient, MetaEndpoints};
use hermes_net::{HttpCache, HttpClient, HttpClientConfig};
use hermes_store::DataDirs;
use serde_json::{Value, json};
use sha1::Digest;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SHA256: &str = "5ee4f542f628a14c644410b08c94ea42e772ef4d29fe92973636b6813d4eaffc";
const SHA1: &str = "0deb8e547a9e3f098a4c9f082903499703c52f5d";

struct Env {
    server: MockServer,
    catalog: Catalog,
    _dir: tempfile::TempDir,
}

async fn json_at(server: &MockServer, p: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(p))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

async fn text_at(server: &MockServer, p: &str, body: &str) {
    Mock::given(method("GET"))
        .and(path(p))
        .respond_with(ResponseTemplate::new(200).set_body_string(body.to_owned()))
        .mount(server)
        .await;
}

fn version_json(id: &str, java: u32, uri: &str, with_server: bool) -> Value {
    let mut downloads = json!({"client": {"sha1": "1".repeat(40), "size": 1, "url": format!("{uri}/client.jar")}});
    if with_server {
        downloads["server"] = json!({"sha1": SHA1, "size": 1234, "url": format!("{uri}/server-{id}.jar")});
    }
    json!({"id": id, "type": "release", "mainClass": "x", "downloads": downloads, "javaVersion": {"majorVersion": java}, "libraries": []})
}

/// Mojang manifest with 1.21.4, 24w14a, 1.7.10, 1.5.2, 1.2.5 and 1.2.4 (no server jar).
async fn env() -> Env {
    let server = MockServer::start().await;
    let uri = server.uri();
    let dir = tempfile::tempdir().unwrap();
    let versions = [
        ("1.21.4", "release", "2024-12-03T10:12:57+00:00", 21, true),
        ("1.21.1", "release", "2024-08-08T12:24:45+00:00", 21, true),
        ("24w14a", "snapshot", "2024-04-03T12:00:00+00:00", 21, true),
        ("1.20.4", "release", "2023-12-07T12:56:20+00:00", 17, true),
        ("1.20.1", "release", "2023-06-12T13:25:51+00:00", 17, true),
        ("1.7.10", "release", "2014-05-14T17:29:23+00:00", 8, true),
        ("1.5.2", "release", "2013-04-25T15:45:00+00:00", 8, true),
        ("1.2.5", "release", "2012-03-29T22:00:00+00:00", 8, true),
        ("1.2.4", "release", "2012-03-21T22:00:00+00:00", 8, false),
    ];
    let mut entries = Vec::new();
    for (id, kind, time, java, srv) in versions {
        let body = serde_json::to_vec(&version_json(id, java, &uri, srv)).unwrap();
        let sha = hex::encode(sha1::Sha1::digest(&body));
        Mock::given(method("GET"))
            .and(path(format!("/v/{id}.json")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&server)
            .await;
        entries.push(json!({"id": id, "type": kind, "url": format!("{uri}/v/{id}.json"), "time": time, "releaseTime": time, "sha1": sha, "complianceLevel": 1}));
    }
    json_at(
        &server,
        "/mc/manifest.json",
        json!({"latest": {"release": "1.21.4", "snapshot": "24w14a"}, "versions": entries}),
    )
    .await;

    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let dirs = DataDirs::at(dir.path());
    let meta = MetaClient::new(http.clone(), dirs.clone()).with_endpoints(MetaEndpoints {
        mojang_manifest: format!("{uri}/mc/manifest.json"),
        fabric_meta: format!("{uri}/fabric"),
        quilt_meta: format!("{uri}/quilt"),
        forge_maven_metadata: format!("{uri}/forge/maven-metadata.xml"),
        forge_promotions: format!("{uri}/forge/promotions_slim.json"),
        neoforge_versions: format!("{uri}/neo/neoforge.json"),
        neoforge_legacy_versions: format!("{uri}/neo/forge.json"),
    });
    let catalog = Catalog::new(HttpCache::new(http, dirs.http_cache()), meta).with_endpoints(CatalogEndpoints {
        paper_fill: format!("{uri}/fill/v3"),
        purpur: format!("{uri}/purpur/v2"),
        mohist: format!("{uri}/mohist"),
        github_api: format!("{uri}/gh"),
        forge_maven: format!("{uri}/maven"),
        neoforge_maven: format!("{uri}/neomaven"),
    });
    Env { server, catalog, _dir: dir }
}

#[tokio::test]
async fn vanilla_versions_builds_and_server_jar() {
    let e = env().await;
    let releases = e.catalog.game_versions(ServerKind::Vanilla, false).await.unwrap();
    let ids: Vec<&str> = releases.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(
        ids,
        ["1.21.4", "1.21.1", "1.20.4", "1.20.1", "1.7.10", "1.5.2", "1.2.5"],
        "1.2.4 predates server jars in the manifest"
    );
    let all = e.catalog.game_versions(ServerKind::Vanilla, true).await.unwrap();
    assert!(all.iter().any(|v| v.id == "24w14a" && v.snapshot));

    let r = e.catalog.resolve(ServerKind::Vanilla, "1.21.4", None).await.unwrap();
    assert_eq!(r.java_major, 21);
    let InstallPlan::Jar { jar } = r.plan else { panic!("{:?}", r.plan) };
    assert_eq!(jar.integrity, Integrity::Sha1(SHA1.into()));
    assert_eq!(jar.file_name, "server.jar");
    assert_eq!(e.catalog.resolve(ServerKind::Vanilla, "1.7.10", None).await.unwrap().java_major, 8);
    assert!(matches!(
        e.catalog.resolve(ServerKind::Vanilla, "1.2.4", None).await,
        Err(LocalServerError::NoServerJar { .. })
    ));
    assert!(e.catalog.resolve(ServerKind::Vanilla, "../etc", None).await.is_err());
}

#[tokio::test]
async fn paper_and_folia_fill_v3() {
    let e = env().await;
    let uri = e.server.uri();
    json_at(
        &e.server,
        "/fill/v3/projects/paper/versions",
        json!({"versions": [
            {"version": {"id": "1.21.4", "support": {"status": "SUPPORTED"}, "java": {"version": {"minimum": 21}}}, "builds": [232, 231]},
            {"version": {"id": "1.21.4-rc1", "support": {"status": "UNSUPPORTED"}, "java": {"version": {"minimum": 21}}}, "builds": [1]}
        ]}),
    )
    .await;
    let build = |id: u64, channel: &str| {
        json!({"id": id, "time": "2025-06-09T10:18:55Z", "channel": channel, "downloads": {"server:default": {
            "name": format!("paper-1.21.4-{id}.jar"), "checksums": {"sha256": SHA256}, "size": 51437498,
            "url": format!("{uri}/objects/paper-1.21.4-{id}.jar")}}})
    };
    json_at(
        &e.server,
        "/fill/v3/projects/paper/versions/1.21.4/builds",
        json!([build(232, "STABLE"), build(231, "BETA")]),
    )
    .await;
    json_at(&e.server, "/fill/v3/projects/paper/versions/1.21.4/builds/232", build(232, "STABLE")).await;
    json_at(
        &e.server,
        "/fill/v3/projects/paper/versions/1.21.4",
        json!({"version": {"id": "1.21.4", "java": {"version": {"minimum": 21}}}, "builds": [232]}),
    )
    .await;

    let v = e.catalog.game_versions(ServerKind::Paper, false).await.unwrap();
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].java_major, Some(21));
    let builds = e.catalog.builds(ServerKind::Paper, "1.21.4").await.unwrap();
    assert_eq!(builds.iter().map(|b| (b.id.as_str(), b.stable)).collect::<Vec<_>>(), [("232", true), ("231", false)]);
    let r = e.catalog.resolve(ServerKind::Paper, "1.21.4", None).await.unwrap();
    assert_eq!(r.build, "232");
    let InstallPlan::Jar { jar } = r.plan else { panic!() };
    assert_eq!(jar.integrity, Integrity::Sha256(SHA256.into()));
    assert_eq!(jar.file_name, "paper-1.21.4-232.jar");
    assert!(matches!(
        e.catalog.resolve(ServerKind::Paper, "1.21.4", Some("999")).await,
        Err(LocalServerError::BuildNotFound { .. })
    ));
    // Folia uses the `folia` project.
    json_at(&e.server, "/fill/v3/projects/folia/versions", json!({"versions": []})).await;
    assert!(e.catalog.game_versions(ServerKind::Folia, true).await.unwrap().is_empty());
}

#[tokio::test]
async fn purpur_md5_is_tofu_pinned() {
    let e = env().await;
    json_at(&e.server, "/purpur/v2/purpur", json!({"project": "purpur", "versions": ["1.20.1", "1.21.4"]})).await;
    json_at(&e.server, "/purpur/v2/purpur/1.21.4", json!({"builds": {"latest": "2416", "all": ["2415", "2416"]}}))
        .await;
    json_at(
        &e.server,
        "/purpur/v2/purpur/1.21.4/2416",
        json!({"build": "2416", "result": "SUCCESS", "md5": "e3832b46efa4a2a56d31bc7ce26df6f0"}),
    )
    .await;
    json_at(&e.server, "/purpur/v2/purpur/1.21.4/2415", json!({"build": "2415", "result": "FAILURE", "md5": null}))
        .await;
    let v = e.catalog.game_versions(ServerKind::Purpur, false).await.unwrap();
    assert_eq!(v[0].id, "1.21.4");
    let b = e.catalog.builds(ServerKind::Purpur, "1.21.4").await.unwrap();
    assert_eq!(b[0].id, "2416");
    assert!(b[0].recommended);
    let r = e.catalog.resolve(ServerKind::Purpur, "1.21.4", None).await.unwrap();
    let InstallPlan::Jar { jar } = r.plan else { panic!() };
    assert_eq!(jar.integrity, Integrity::Md5("e3832b46efa4a2a56d31bc7ce26df6f0".into()));
    assert!(jar.url.ends_with("/purpur/v2/purpur/1.21.4/2416/download"));
    assert!(e.catalog.resolve(ServerKind::Purpur, "1.21.4", Some("2415")).await.is_err(), "failed builds are refused");
}

#[tokio::test]
async fn fabric_launcher_plus_vanilla_jar() {
    let e = env().await;
    json_at(
        &e.server,
        "/fabric/v2/versions/game",
        json!([{"version": "1.21.4", "stable": true}, {"version": "24w14a", "stable": false}]),
    )
    .await;
    json_at(
        &e.server,
        "/fabric/v2/versions/loader/1.21.4",
        json!([{"loader": {"version": "0.16.10", "stable": true, "maven": "net.fabricmc:fabric-loader:0.16.10"}}]),
    )
    .await;
    json_at(
        &e.server,
        "/fabric/v2/versions/installer",
        json!([{"version": "1.1.2", "stable": true, "url": "x", "maven": "x"}]),
    )
    .await;
    let v = e.catalog.game_versions(ServerKind::Fabric, false).await.unwrap();
    assert_eq!(v.len(), 1);
    let b = e.catalog.builds(ServerKind::Fabric, "1.21.4").await.unwrap();
    assert_eq!(b[0].id, "0.16.10");
    let r = e.catalog.resolve(ServerKind::Fabric, "1.21.4", Some("0.16.10")).await.unwrap();
    let InstallPlan::FabricLauncher { launcher, vanilla } = r.plan else { panic!() };
    assert!(launcher.url.ends_with("/fabric/v2/versions/loader/1.21.4/0.16.10/1.1.2/server/jar"));
    assert_eq!(launcher.integrity, Integrity::Tofu);
    assert_eq!(vanilla.integrity, Integrity::Sha1(SHA1.into()));
    assert!(e.catalog.resolve(ServerKind::Fabric, "1.21.4", Some("9.9.9")).await.is_err());
}

#[tokio::test]
async fn forge_and_neoforge_installers_and_jar_mod_era() {
    let e = env().await;
    let xml = "<metadata><versioning><versions>\
        <version>1.20.1-47.3.0</version><version>1.20.1-47.2.0</version>\
        <version>1.7.10-10.13.4.1614-1.7.10</version>\
        <version>1.5.2-7.8.1.738</version><version>1.2.5-3.4.9.171</version>\
        </versions></versioning></metadata>";
    text_at(&e.server, "/forge/maven-metadata.xml", xml).await;
    json_at(&e.server, "/forge/promotions_slim.json", json!({"promos": {"1.20.1-recommended": "47.3.0"}})).await;
    text_at(&e.server, "/maven/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-installer.jar.sha1", SHA1)
        .await;
    text_at(
        &e.server,
        "/maven/net/minecraftforge/forge/1.7.10-10.13.4.1614-1.7.10/forge-1.7.10-10.13.4.1614-1.7.10-installer.jar.sha1",
        "fccafccf8ad4ce6d9f008e786b48ff53172bf9de",
    )
    .await;
    text_at(
        &e.server,
        "/maven/net/minecraftforge/forge/1.5.2-7.8.1.738/forge-1.5.2-7.8.1.738-universal.zip.sha1",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    )
    .await;

    let games: Vec<String> =
        e.catalog.game_versions(ServerKind::Forge, false).await.unwrap().into_iter().map(|g| g.id).collect();
    assert_eq!(games, ["1.20.1", "1.7.10", "1.5.2"], "pre-1.3.2 Forge is not offered");
    let r = e.catalog.resolve(ServerKind::Forge, "1.20.1", None).await.unwrap();
    assert_eq!(r.build, "1.20.1-47.3.0", "recommended build");
    let InstallPlan::ForgeInstaller { installer, vanilla, neoforge, .. } = &r.plan else { panic!() };
    assert!(!neoforge && vanilla.is_none());
    assert_eq!(installer.integrity, Integrity::Sha1(SHA1.into()));
    assert_eq!(r.java_major, 17);

    let old = e.catalog.resolve(ServerKind::Forge, "1.7.10", None).await.unwrap();
    assert!(old.java8_only && old.java_major == 8);
    let InstallPlan::ForgeInstaller { vanilla, .. } = &old.plan else { panic!() };
    assert_eq!(vanilla.as_ref().unwrap().file_name, "minecraft_server.1.7.10.jar", "pre-placed for legacy installers");

    let jarmod = e.catalog.resolve(ServerKind::Forge, "1.5.2", None).await.unwrap();
    let InstallPlan::ForgeJarMod { universal, vanilla, maven_version } = &jarmod.plan else {
        panic!("{:?}", jarmod.plan)
    };
    assert_eq!(maven_version, "1.5.2-7.8.1.738");
    assert!(universal.url.ends_with("forge-1.5.2-7.8.1.738-universal.zip"));
    assert_eq!(vanilla.integrity, Integrity::Sha1(SHA1.into()));

    json_at(&e.server, "/neo/neoforge.json", json!({"versions": ["20.4.237", "21.1.76", "21.1.77"]})).await;
    json_at(&e.server, "/neo/forge.json", json!({"versions": ["1.20.1-47.1.106"]})).await;
    text_at(&e.server, "/neomaven/net/neoforged/neoforge/21.1.77/neoforge-21.1.77-installer.jar.sha1", SHA1).await;
    let neo: Vec<String> =
        e.catalog.game_versions(ServerKind::NeoForge, true).await.unwrap().into_iter().map(|g| g.id).collect();
    assert!(
        neo.contains(&"1.21.1".to_owned()) && neo.contains(&"1.20.4".to_owned()) && neo.contains(&"1.20.1".to_owned())
    );
}

#[tokio::test]
async fn mohist_family_sha256() {
    let e = env().await;
    json_at(
        &e.server,
        "/mohist/project/mohist/versions",
        json!([{"name": "1.7.10"}, {"name": "1.20.1"}, {"name": "1.12.2"}]),
    )
    .await;
    json_at(
        &e.server,
        "/mohist/project/mohist/1.20.1/builds",
        json!([
            {"id": 995, "file_sha256": SHA256, "build_date": "2026-11-12T14:01:42Z", "loader": {"forge_version": "47.4.28"}},
            {"id": 1003, "file_sha256": SHA256, "build_date": "2026-11-21T22:06:13Z", "loader": {"forge_version": "47.4.29"}}
        ]),
    )
    .await;
    let v: Vec<String> =
        e.catalog.game_versions(ServerKind::Mohist, false).await.unwrap().into_iter().map(|g| g.id).collect();
    assert_eq!(v, ["1.20.1", "1.12.2", "1.7.10"]);
    let b = e.catalog.builds(ServerKind::Mohist, "1.20.1").await.unwrap();
    assert_eq!(b[0].id, "1003");
    assert_eq!(b[0].note.as_deref(), Some("forge 47.4.29"));
    let r = e.catalog.resolve(ServerKind::Mohist, "1.20.1", None).await.unwrap();
    let InstallPlan::Jar { jar } = r.plan else { panic!() };
    assert_eq!(jar.integrity, Integrity::Sha256(SHA256.into()));
    assert!(jar.url.ends_with("/mohist/project/mohist/1.20.1/builds/1003/download"));
}

#[tokio::test]
async fn github_hybrids_digest_or_tofu() {
    let e = env().await;
    let uri = e.server.uri();
    let asset = |name: &str, digest: Option<&str>| json!({"name": name, "browser_download_url": format!("{uri}/dl/{name}"), "size": 100, "digest": digest});
    json_at(
        &e.server,
        "/gh/repos/IzzelAliz/Arclight/releases",
        json!([
            {"tag_name": "Dipper/1.1.0-SNAPSHOT", "prerelease": true, "assets": [asset("arclight-forge-26.1.2-1.1.0.jar", None)]},
            {"tag_name": "FeudalKings/1.0.1", "prerelease": false, "published_at": "2025-01-01T00:00:00Z", "assets": [
                asset("arclight-forge-1.21.1-1.0.1-8ec9529.jar", Some(&format!("sha256:{SHA256}"))),
                asset("arclight-neoforge-1.21.1-1.0.1-8ec9529.jar", None)]},
            {"tag_name": "Trials/1.0.6", "prerelease": false, "assets": [asset("arclight-forge-1.20.1-1.0.6.jar", None)]}
        ]),
    )
    .await;
    let v: Vec<String> =
        e.catalog.game_versions(ServerKind::ArclightForge, false).await.unwrap().into_iter().map(|g| g.id).collect();
    assert_eq!(v, ["1.21.1", "1.20.1"], "pre-releases are skipped");
    let r = e.catalog.resolve(ServerKind::ArclightForge, "1.21.1", None).await.unwrap();
    let InstallPlan::Jar { jar } = r.plan else { panic!() };
    assert_eq!(jar.integrity, Integrity::Sha256(SHA256.into()));
    let r = e.catalog.resolve(ServerKind::ArclightNeoForge, "1.21.1", Some("1.0.1-8ec9529")).await.unwrap();
    let InstallPlan::Jar { jar } = r.plan else { panic!() };
    assert_eq!(jar.integrity, Integrity::Tofu);

    json_at(
        &e.server,
        "/gh/repos/CyberdyneCC/Thermos/releases",
        json!([{"tag_name": "57", "prerelease": false, "assets": [
            asset("libraries.zip", None), asset("Thermos-1.7.10-1558-server.jar", None), asset("Thermos-1.7.10-1614-server.jar", None)]}]),
    )
    .await;
    let b = e.catalog.builds(ServerKind::Thermos, "1.7.10").await.unwrap();
    assert_eq!(b.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), ["57-1614", "57-1558"]);
    let r = e.catalog.resolve(ServerKind::Thermos, "1.7.10", None).await.unwrap();
    assert!(r.java8_only);
    let InstallPlan::JarWithLibraries { jar, libraries } = r.plan else { panic!() };
    assert_eq!(jar.file_name, "Thermos-1.7.10-1614-server.jar");
    assert_eq!(libraries.file_name, "thermos-libraries.zip");

    json_at(
        &e.server,
        "/gh/repos/magmamaintained/MagmaMaintained-1.20.1/releases",
        json!([{"tag_name": "b4bdd80", "prerelease": false, "assets": [asset("magma-1.20.1-47.2.20-b4bdd80-server.jar", None)]}]),
    )
    .await;
    let r = e.catalog.resolve(ServerKind::Magma, "1.20.1", None).await.unwrap();
    assert_eq!(r.build, "b4bdd80");
    assert!(matches!(
        e.catalog.builds(ServerKind::Magma, "1.16.5").await,
        Err(LocalServerError::UnsupportedVersion { .. })
    ));
}
