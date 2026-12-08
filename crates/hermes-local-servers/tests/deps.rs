//! Dependency resolution of server plugins/mods against wiremock fixtures (no internet):
//! recursion, cycles, skipping what is installed (recorded project, hash, plugin name),
//! optional/incompatible/external dependencies, missing dependencies of installed jars.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::Path;

use hermes_core::SecretString;
use hermes_core::deps::DepRef;
use hermes_local_servers::ServerKind;
use hermes_local_servers::content::{self, ContentFolder};
use hermes_local_servers::deps::{self, InstalledServerContent, ServerTarget};
use hermes_local_servers::sources::{ContentSources, ContentType, Source};
use hermes_net::{Downloader, HttpClient, HttpClientConfig};
use serde_json::{Value, json};
use sha2::Digest;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn http() -> HttpClient {
    HttpClient::new(HttpClientConfig::default()).unwrap()
}

fn jar_bytes(files: &[(&str, &str)]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        for (n, c) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(c.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

fn plugin_jar(name: &str, extra: &str) -> Vec<u8> {
    jar_bytes(&[("plugin.yml", &format!("name: {name}\nversion: 1\nmain: x.Y\n{extra}"))])
}

fn sha512(b: &[u8]) -> String {
    hex::encode(sha2::Sha512::digest(b))
}

fn paper() -> ServerTarget {
    ServerTarget { kind: ServerKind::Paper, game: "1.21.4".into(), ty: ContentType::Plugin }
}

fn mr_version(uri: &str, id: &str, project: &str, jar: &[u8], deps: Value) -> Value {
    json!({
        "id": id, "project_id": project, "name": id, "version_number": id, "version_type": "release",
        "game_versions": ["1.21.4"], "loaders": ["paper"],
        "files": [{"url": format!("{uri}/f/{id}.jar"), "filename": format!("{id}.jar"), "primary": true,
                   "size": jar.len(), "hashes": {"sha512": sha512(jar)}}],
        "dependencies": deps
    })
}

/// `/project/{id}`, `/project/{id}/version` and the file of one Modrinth project.
async fn mr_project(server: &MockServer, id: &str, slug: &str, title: &str, jar: &[u8], deps: Value) {
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"id": id, "slug": slug, "title": title, "project_type": "plugin", "loaders": ["paper"]}),
        ))
        .mount(server)
        .await;
    if slug != id {
        Mock::given(method("GET"))
            .and(path(format!("/v2/project/{slug}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"id": id, "slug": slug, "title": title, "project_type": "plugin", "loaders": ["paper"]}),
            ))
            .mount(server)
            .await;
    }
    let vid = format!("{id}-v1");
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{id}/version")))
        .and(query_param("loaders", r#"["paper","spigot","bukkit"]"#))
        .and(query_param("game_versions", r#"["1.21.4"]"#))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([mr_version(&uri, &vid, id, jar, deps)])))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/f/{vid}.jar")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(jar.to_vec()))
        .mount(server)
        .await;
}

fn dep(project: &str, kind: &str) -> Value {
    json!({"project_id": project, "dependency_type": kind})
}

fn sources(server: &MockServer) -> ContentSources {
    let uri = server.uri();
    ContentSources::with_bases(http(), format!("{uri}/v2"), format!("{uri}/hangar"))
}

#[tokio::test]
async fn modrinth_walks_skips_installed_and_downloads_the_plan() {
    let server = MockServer::start().await;
    let (a, b, c, d) = (plugin_jar("A", ""), plugin_jar("B", ""), plugin_jar("C", ""), plugin_jar("D", ""));
    // A → B, C (+ optional O, incompatible X, embedded E); B → C, A (cycle), gone (404);
    // C → D (installed: same file), Vault (installed by hand: plugin.yml name).
    mr_project(
        &server,
        "AAAA",
        "a",
        "A",
        &a,
        json!([
            dep("BBBB", "required"),
            dep("CCCC", "required"),
            dep("OOOO", "optional"),
            dep("XXXX", "incompatible"),
            dep("EEEE", "embedded")
        ]),
    )
    .await;
    mr_project(
        &server,
        "BBBB",
        "b",
        "B",
        &b,
        json!([dep("CCCC", "required"), dep("AAAA", "required"), dep("gone", "required")]),
    )
    .await;
    mr_project(&server, "CCCC", "c", "C", &c, json!([dep("DDDD", "required"), dep("VVVV", "required")])).await;
    mr_project(&server, "DDDD", "d", "D", &d, json!([])).await;
    mr_project(&server, "VVVV", "vault", "Vault", &plugin_jar("Vault", ""), json!([])).await;
    Mock::given(method("GET"))
        .and(path("/v2/project/gone"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "OOOO", "slug": "o", "title": "Optional Thing"},
            {"id": "XXXX", "slug": "x", "title": "Rival"}
        ])))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let srv = tmp.path().join("srv");
    let plugins = srv.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::write(plugins.join("d-copy.jar"), &d).unwrap();
    std::fs::write(plugins.join("Vault.jar"), plugin_jar("Vault", "")).unwrap();
    std::fs::write(plugins.join("rival.jar"), plugin_jar("Rival", "")).unwrap();
    let installed =
        InstalledServerContent::scan(&srv, ContentFolder::Plugins, [(Source::Modrinth, "XXXX".to_owned())]).unwrap();

    let src = sources(&server);
    let plan =
        deps::resolve(&src, Source::Modrinth, &paper(), &[DepRef::project("AAAA")], true, &installed).await.unwrap();
    let ids: Vec<&str> = plan.versions.iter().map(|v| v.project_id.as_str()).collect();
    assert_eq!(ids, ["AAAA", "BBBB", "CCCC"]);
    assert_eq!(plan.dependency_titles(), ["B", "C"]);
    assert_eq!(plan.unavailable, ["gone"]);
    assert!(plan.already_installed.contains(&"DDDD".to_owned()), "same file hash");
    assert!(plan.already_installed.contains(&"VVVV".to_owned()), "plugin.yml name");
    assert_eq!(plan.optional, ["OOOO"]);
    assert_eq!(plan.title("OOOO"), "Optional Thing");
    assert_eq!(plan.incompatible, ["XXXX"]);
    assert!(plan.external.is_empty());

    // Install the whole plan, hash verified.
    let staging = srv.join(".hermes").join("downloads");
    let dl = Downloader::new(http(), 2);
    let done = deps::download_plan(&src, &dl, &plan.versions, &staging, &CancellationToken::new()).await.unwrap();
    assert_eq!(done.files.len(), 3);
    assert!(done.manual.is_empty());
    assert_eq!(std::fs::read(staging.join("BBBB-v1.jar")).unwrap(), b);

    // The optional one, selected afterwards, resolves as a dependency of the planned set.
    mr_project(&server, "OOOO", "o", "Optional Thing", &plugin_jar("O", ""), json!([dep("BBBB", "required")])).await;
    let installed2 = installed.clone().with_planned(&plan.versions);
    let extra =
        deps::resolve(&src, Source::Modrinth, &paper(), &[DepRef::project("OOOO")], false, &installed2).await.unwrap();
    assert_eq!(extra.versions.iter().map(|v| v.project_id.as_str()).collect::<Vec<_>>(), ["OOOO"]);
    assert_eq!(extra.already_installed, ["BBBB"]);

    // A target without a compatible version fails.
    Mock::given(method("GET"))
        .and(path("/v2/project/NONE"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "NONE", "slug": "none", "title": "None"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/project/NONE/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    let err = deps::resolve(&src, Source::Modrinth, &paper(), &[DepRef::project("NONE")], true, &installed).await;
    assert!(err.is_err());
}

#[tokio::test]
async fn hangar_plugin_dependencies_projects_and_external_pages() {
    let server = MockServer::start().await;
    let uri = server.uri();
    let root = plugin_jar("ViaBackwards", "");
    let via = plugin_jar("ViaVersion", "");
    let sha256 = |b: &[u8]| hex::encode(sha2::Sha256::digest(b));
    let project = |id: u64, slug: &str| json!({"id": id, "name": slug, "namespace": {"owner": "Team", "slug": slug}, "description": "", "stats": {"downloads": 1}});
    let version = |id: u64, jar: &[u8], name: &str, deps: Value| {
        json!({"id": id, "name": "5.0", "channel": {"name": "Release"},
            "downloads": {"PAPER": {"fileInfo": {"name": format!("{name}.jar"), "sizeBytes": jar.len(), "sha256Hash": sha256(jar)},
                                    "externalUrl": null, "downloadUrl": format!("{uri}/dl/{name}.jar")}},
            "platformDependencies": {"PAPER": ["1.21.4"]},
            "pluginDependencies": {"PAPER": deps}})
    };
    for (id, slug) in [(7u64, "ViaBackwards"), (31, "ViaVersion"), (112, "ViaRewind")] {
        for key in [id.to_string(), slug.to_owned()] {
            Mock::given(method("GET"))
                .and(path(format!("/hangar/projects/{key}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(project(id, slug)))
                .mount(&server)
                .await;
        }
    }
    Mock::given(method("GET"))
        .and(path("/hangar/projects/ViaBackwards/versions"))
        .and(query_param("platform", "PAPER"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result": [version(1, &root, "ViaBackwards", json!([
            {"name": "ViaVersion", "projectId": 31, "required": true, "externalUrl": null, "platform": "PAPER"},
            {"name": "ViaRewind", "projectId": 112, "required": false, "externalUrl": null, "platform": "PAPER"},
            {"name": "ProtocolLib", "projectId": null, "required": true, "externalUrl": "https://example.org/protocollib", "platform": "PAPER"},
            {"name": "Geyser", "projectId": null, "required": false, "externalUrl": "https://example.org/geyser", "platform": "PAPER"},
            {"name": "Vault", "required": true, "platform": "PAPER"}
        ]))]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/hangar/projects/ViaVersion/versions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"result": [version(2, &via, "ViaVersion", json!([
                // A cycle back to the root.
                {"name": "ViaBackwards", "projectId": 7, "required": true, "platform": "PAPER"}
            ]))]}),
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/dl/ViaVersion.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(via.clone()))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let srv = tmp.path().join("srv");
    std::fs::create_dir_all(srv.join("plugins")).unwrap();
    std::fs::write(srv.join("plugins").join("Vault.jar"), plugin_jar("Vault", "")).unwrap();
    let installed = InstalledServerContent::scan(&srv, ContentFolder::Plugins, []).unwrap();
    let src = sources(&server);
    let plan = deps::resolve(&src, Source::Hangar, &paper(), &[DepRef::project("ViaBackwards")], true, &installed)
        .await
        .unwrap();
    let ids: Vec<&str> = plan.versions.iter().map(|v| v.project_id.as_str()).collect();
    assert_eq!(ids, ["ViaBackwards", "ViaVersion"], "Hangar projects are recorded by slug");
    assert_eq!(plan.dependency_titles(), ["ViaVersion"]);
    assert_eq!(plan.optional, ["112"]);
    assert_eq!(plan.title("112"), "ViaRewind");
    assert_eq!(plan.already_installed, ["Vault"], "installed by hand, matched by name");
    let ext: Vec<(&str, &str, bool)> =
        plan.external.iter().map(|e| (e.name.as_str(), e.url.as_str(), e.required)).collect();
    assert_eq!(
        ext,
        [("ProtocolLib", "https://example.org/protocollib", true), ("Geyser", "https://example.org/geyser", false)]
    );
    let dl = Downloader::new(http(), 2);
    let done =
        deps::download_plan(&src, &dl, plan.dependencies(), &tmp.path().join("stage"), &CancellationToken::new())
            .await
            .unwrap();
    assert_eq!(done.files.len(), 1);
}

#[tokio::test]
async fn curseforge_relation_types_for_mods() {
    let server = MockServer::start().await;
    let uri = server.uri();
    let jars: HashMap<u64, Vec<u8>> =
        [100u64, 200, 300].into_iter().map(|i| (i, jar_bytes(&[("x", &i.to_string())]))).collect();
    let file = |mod_id: u64, deps: &[(u64, u32)], manual: bool| {
        let jar = &jars[&mod_id];
        json!({"id": mod_id * 10, "displayName": format!("m{mod_id}"), "fileName": format!("m{mod_id}.jar"),
               "fileDate": "2026-01-01T00:00:00Z", "releaseType": 1,
               "hashes": [{"value": hex::encode(sha1::Sha1::digest(jar)), "algo": 1}],
               "downloadUrl": if manual { Value::Null } else { json!(format!("{uri}/cf/m{mod_id}.jar")) },
               "fileLength": jar.len(), "gameVersions": ["1.21.1", "NeoForge"],
               "dependencies": deps.iter().map(|(m, r)| json!({"modId": m, "relationType": r})).collect::<Vec<_>>()})
    };
    let files: Vec<(u64, Value)> = vec![
        // 3 required, 2 optional, 5 incompatible, 1 embedded, 4 tool, 6 include.
        (100, file(100, &[(200, 3), (300, 2), (400, 5), (500, 1), (600, 4), (700, 6)], false)),
        (200, file(200, &[(100, 3), (800, 3)], true)),
    ];
    for (id, f) in files {
        Mock::given(method("GET"))
            .and(path(format!("/cf/v1/mods/{id}/files")))
            .and(query_param("gameVersion", "1.21.1"))
            .and(query_param("modLoaderType", "6"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [f]})))
            .mount(&server)
            .await;
    }
    for id in [100u64, 200, 800] {
        Mock::given(method("GET"))
            .and(path(format!("/cf/v1/mods/{id}")))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    json!({"data": {"id": id, "name": format!("Mod {id}"), "slug": format!("mod-{id}")}}),
                ),
            )
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/cf/v1/mods/800/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": []})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/cf/v1/mods"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": 300, "name": "Optional Mod"}, {"id": 400, "name": "Rival Mod"}
        ]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cf/m100.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(jars[&100].clone()))
        .mount(&server)
        .await;

    let src = sources(&server).with_curseforge(format!("{uri}/cf"), SecretString::new(String::from("k")));
    let target = ServerTarget { kind: ServerKind::NeoForge, game: "1.21.1".into(), ty: ContentType::Mod };
    let installed =
        InstalledServerContent { projects: [(Source::CurseForge, "400".to_owned())].into(), ..Default::default() };
    let plan =
        deps::resolve(&src, Source::CurseForge, &target, &[DepRef::project("100")], true, &installed).await.unwrap();
    let ids: Vec<&str> = plan.versions.iter().map(|v| v.project_id.as_str()).collect();
    assert_eq!(ids, ["100", "200"]);
    assert_eq!(plan.dependency_titles(), ["Mod 200"]);
    assert_eq!(plan.optional, ["300"]);
    assert_eq!(plan.title("300"), "Optional Mod");
    assert_eq!(plan.incompatible, ["400"]);
    assert_eq!(plan.unavailable, ["800"]);
    let dl = Downloader::new(http(), 2);
    let done = deps::download_plan(
        &src,
        &dl,
        &plan.versions,
        &tempfile::tempdir().unwrap().path().join("s"),
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(done.files.len(), 1);
    assert_eq!(done.manual.len(), 1, "third-party downloads disabled: reported, not downloaded");
    assert_eq!(done.manual[0].project_id, "200");
}

fn write(p: &Path, b: &[u8]) {
    std::fs::write(p, b).unwrap();
}

#[tokio::test]
async fn missing_dependencies_of_installed_jars_are_found_and_resolved() {
    let server = MockServer::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let srv = tmp.path().join("srv");
    let plugins = srv.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    write(
        &plugins.join("ChestShop.jar"),
        &plugin_jar("ChestShop", "depend: [Vault, Essentials]\nsoftdepend: [WorldGuard]\n"),
    );
    write(&plugins.join("Shops.jar"), &plugin_jar("Shops", "depend:\n  - vault\n  - NoSuchPlugin\n"));
    write(&plugins.join("EssX.jar"), &plugin_jar("EssentialsX", "provides: [Essentials]\n"));
    let jars = content::list(&srv, ContentFolder::Plugins).unwrap();
    let missing = content::missing_dependencies(&jars);
    let names: Vec<(&str, Vec<&str>)> =
        missing.iter().map(|m| (m.name.as_str(), m.needed_by.iter().map(String::as_str).collect())).collect();
    assert_eq!(names, [("Vault", vec!["ChestShop", "Shops"]), ("NoSuchPlugin", vec!["Shops"])]);

    mr_project(&server, "VVVV", "vault", "Vault", &plugin_jar("Vault", ""), json!([])).await;
    for p in ["/v2/project/nosuchplugin", "/hangar/projects/NoSuchPlugin"] {
        Mock::given(method("GET")).and(path(p)).respond_with(ResponseTemplate::new(404)).mount(&server).await;
    }
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"hits": [
            {"project_id": "zzzz", "slug": "no-such-plugin-plus", "title": "NoSuchPlugin Plus"}
        ]})))
        .mount(&server)
        .await;
    let src = sources(&server);
    let installed = InstalledServerContent::from_jars(&jars, []);
    let plan = deps::resolve_missing(&src, &paper(), &missing, &HashMap::new(), &installed).await.unwrap();
    assert_eq!(plan.not_found, ["NoSuchPlugin"], "only exact name matches count");
    assert_eq!(plan.plans.len(), 1);
    let (source, p) = &plan.plans[0];
    assert_eq!(*source, Source::Modrinth);
    assert_eq!(p.versions.iter().map(|v| v.project_id.as_str()).collect::<Vec<_>>(), ["VVVV"]);
    assert_eq!(p.title("VVVV"), "Vault");
}

#[test]
fn mod_metadata_dependencies() {
    let tmp = tempfile::tempdir().unwrap();
    let srv = tmp.path().join("srv");
    let mods = srv.join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    let fabric = r#"{"schemaVersion":1,"id":"waystones","name":"Waystones","version":"1",
        "depends":{"fabricloader":">=0.15","minecraft":"1.21.1","java":">=21","fabric-networking-api-v1":"*",
                   "balm":"*","cloth-config":"*"},
        "jars":[{"file":"META-INF/jars/cloth-config-15.0.140.jar"}]}"#;
    write(&mods.join("waystones.jar"), &jar_bytes(&[("fabric.mod.json", fabric)]));
    let neo = "modLoader=\"javafml\"\n[[mods]]\nmodId=\"create\"\n\
        [[dependencies.create]]\nmodId=\"neoforge\"\ntype=\"required\"\n\
        [[dependencies.create]]\nmodId=\"flywheel\"\ntype=\"required\"\nside=\"BOTH\"\n\
        [[dependencies.create]]\nmodId=\"jei\"\ntype=\"optional\"\n\
        [[dependencies.create]]\nmodId=\"ponder_ui\"\nmandatory=true\nside=\"CLIENT\"\n";
    write(&mods.join("create.jar"), &jar_bytes(&[("META-INF/neoforge.mods.toml", neo)]));
    write(
        &mods.join("balm.jar"),
        &jar_bytes(&[("fabric.mod.json", r#"{"schemaVersion":1,"id":"balm","version":"1","name":"Balm"}"#)]),
    );
    let jars = content::list(&srv, ContentFolder::Mods).unwrap();
    let way = jars.iter().find(|j| j.file_name == "waystones.jar").unwrap();
    assert_eq!(way.mod_depends, ["balm", "fabric-api"]);
    let create = jars.iter().find(|j| j.file_name == "create.jar").unwrap();
    assert_eq!(create.mod_depends, ["flywheel"]);
    let missing: Vec<String> = content::missing_dependencies(&jars).into_iter().map(|m| m.name).collect();
    assert_eq!(missing, ["flywheel", "fabric-api"]);
}
