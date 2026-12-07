//! Installer tests with fixtures built in-test: fake installer jars, a fake Maven repository
//! (wiremock) and a fake processor runner. No internet.

use std::io::Write;
use std::sync::Mutex;

use hermes_core::{Localize, NullProgress};
use hermes_meta::version::Download;
use hermes_net::HttpClientConfig;
use sha1::Digest;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

fn sha1_hex(bytes: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(bytes))
}

fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
    }
    buf.into_inner()
}

fn jar_with_main(main: &str) -> Vec<u8> {
    let manifest = format!("Manifest-Version: 1.0\r\nMain-Class: {main}\r\n\r\n");
    zip_bytes(&[
        ("META-INF/MANIFEST.MF", manifest.as_bytes()),
        ("test/Main.class", b"\xca\xfe\xba\xbe"),
    ])
}

async fn serve(server: &MockServer, url_path: &str, body: Vec<u8>) {
    Mock::given(method("GET"))
        .and(path(url_path.to_owned()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
        .mount(server)
        .await;
}

/// Serves `body` and its `.sha1`.
async fn serve_with_sha1(server: &MockServer, url_path: &str, body: Vec<u8>) {
    let sha = sha1_hex(&body);
    serve(server, url_path, body).await;
    serve(server, &format!("{url_path}.sha1"), sha.into_bytes()).await;
}

/// Fake runner: records invocations and writes `content` to the `--output` argument.
struct FakeRunner {
    calls: Mutex<Vec<ProcessorInvocation>>,
    content: Vec<u8>,
    exit_code: i64,
}

impl FakeRunner {
    fn new(content: &[u8]) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            content: content.to_vec(),
            exit_code: 0,
        })
    }

    fn calls(&self) -> Vec<ProcessorInvocation> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl ProcessorRunner for FakeRunner {
    async fn run(
        &self,
        inv: &ProcessorInvocation,
        _cancel: &CancellationToken,
    ) -> Result<ProcessorOutput> {
        self.calls.lock().unwrap().push(inv.clone());
        if let Some(i) = inv.args.iter().position(|a| a == "--output") {
            let out = PathBuf::from(&inv.args[i + 1]);
            // The runner may only write where it was granted.
            assert!(
                inv.read_write.iter().any(|g| out.starts_with(g)),
                "output {out:?} outside grants {:?}",
                inv.read_write
            );
            std::fs::write(out, &self.content).unwrap();
        }
        Ok(ProcessorOutput {
            exit_code: self.exit_code,
            log_tail: "fake processor log".into(),
        })
    }
}

struct Fixture {
    server: MockServer,
    dir: tempfile::TempDir,
    dirs: DataDirs,
}

impl Fixture {
    async fn new() -> Self {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let dirs = DataDirs::at(dir.path().join("data"));
        Self { server, dir, dirs }
    }

    fn endpoints(&self) -> ForgeEndpoints {
        ForgeEndpoints {
            forge_maven: format!("{}/forge/", self.server.uri()),
            neoforge_maven: format!("{}/neo/", self.server.uri()),
            mojang_libraries: format!("{}/mojang/", self.server.uri()),
        }
    }

    fn installer(&self, runner: Arc<dyn ProcessorRunner>) -> ForgeInstaller {
        let http = HttpClient::new(HttpClientConfig::default()).unwrap();
        ForgeInstaller::new(http, self.dirs.clone(), runner).with_endpoints(self.endpoints())
    }

    fn vanilla(&self, game: &str, client: &[u8], mappings: &[u8]) -> VersionJson {
        let mut v = VersionJson {
            id: game.to_owned(),
            ..VersionJson::default()
        };
        v.downloads.insert(
            "client".into(),
            Download {
                sha1: Some(sha1_hex(client)),
                size: Some(client.len() as u64),
                url: format!("{}/mc/{game}/client.jar", self.server.uri()),
            },
        );
        v.downloads.insert(
            "client_mappings".into(),
            Download {
                sha1: Some(sha1_hex(mappings)),
                size: Some(mappings.len() as u64),
                url: format!("{}/mc/{game}/client.txt", self.server.uri()),
            },
        );
        v
    }
}

const PATCHED: &[u8] = b"patched minecraft client";
const CLIENT: &[u8] = b"vanilla client jar";
const MAPPINGS: &[u8] = b"# mappings\nnet.minecraft.A -> a:\n";

/// Fake modern (spec 1) Forge 1.20.1 installer and its repository.
async fn modern_fixture(f: &Fixture, patched_sha: &str) -> Vec<u8> {
    let uri = f.server.uri();
    let tools = jar_with_main("test.Main");
    let dep = zip_bytes(&[("dep.txt", b"dep")]);
    let runtime = zip_bytes(&[("rt.txt", b"runtime")]);
    let universal = zip_bytes(&[("forge.txt", b"universal")]);
    serve(&f.server, "/forge/test/tools/1/tools-1.jar", tools.clone()).await;
    serve(&f.server, "/forge/test/dep/1/dep-1.jar", dep.clone()).await;
    // No declared hash: the published `.sha1` is used.
    serve_with_sha1(
        &f.server,
        "/forge/test/runtime/1/runtime-1.jar",
        runtime.clone(),
    )
    .await;
    serve(&f.server, "/mc/1.20.1/client.jar", CLIENT.to_vec()).await;
    serve(&f.server, "/mc/1.20.1/client.txt", MAPPINGS.to_vec()).await;

    let profile = serde_json::json!({
        "spec": 1,
        "profile": "forge",
        "version": "1.20.1-forge-47.3.0",
        "minecraft": "1.20.1",
        "json": "/version.json",
        "path": "net.minecraftforge:forge:1.20.1-47.3.0",
        "data": {
            "BINPATCH": {"client": "/data/client.lzma", "server": "/data/server.lzma"},
            "PATCHED": {"client": "[net.minecraftforge:forge:1.20.1-47.3.0:client]", "server": "[x:y:1]"},
            "PATCHED_SHA": {"client": format!("'{patched_sha}'"), "server": "'0'"},
            "MOJMAPS": {"client": "[net.minecraft:client:1.20.1:mappings@txt]", "server": "[x:y:1]"}
        },
        "processors": [
            {"sides": ["server"], "jar": "test:server-only:1", "args": ["--never"]},
            {"jar": "test:tools:1", "classpath": ["test:dep:1"],
             "args": ["--task", "DOWNLOAD_MOJMAPS", "--version", "{MINECRAFT_VERSION}", "--side", "{SIDE}", "--output", "{MOJMAPS}"]},
            {"jar": "test:tools:1", "classpath": ["test:dep:1"],
             "args": ["--clean", "{MINECRAFT_JAR}", "--apply", "{BINPATCH}", "--maps", "{MOJMAPS}", "--output", "{PATCHED}", "--root", "{ROOT}"],
             "outputs": {"{PATCHED}": "{PATCHED_SHA}"}}
        ],
        "libraries": [
            {"name": "test:tools:1", "downloads": {"artifact": {"path": "test/tools/1/tools-1.jar",
                "url": format!("{uri}/forge/test/tools/1/tools-1.jar"), "sha1": sha1_hex(&tools), "size": tools.len()}}},
            {"name": "test:dep:1", "downloads": {"artifact": {"path": "test/dep/1/dep-1.jar",
                "url": format!("{uri}/forge/test/dep/1/dep-1.jar"), "sha1": sha1_hex(&dep), "size": dep.len()}}},
            {"name": "net.minecraftforge:forge:1.20.1-47.3.0:universal", "downloads": {"artifact": {
                "path": "net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-universal.jar",
                "url": "", "sha1": sha1_hex(&universal), "size": universal.len()}}}
        ]
    });
    let version = serde_json::json!({
        "id": "1.20.1-forge-47.3.0",
        "inheritsFrom": "1.20.1",
        "type": "release",
        "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
        "arguments": {"game": ["--launchTarget", "forgeclient"], "jvm": ["-DignoreList=x"]},
        "libraries": [
            {"name": "net.minecraftforge:forge:1.20.1-47.3.0:universal", "downloads": {"artifact": {
                "path": "net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-universal.jar",
                "url": "", "sha1": sha1_hex(&universal), "size": universal.len()}}},
            {"name": "net.minecraftforge:forge:1.20.1-47.3.0:client", "downloads": {"artifact": {
                "path": "net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-client.jar", "url": ""}}},
            {"name": "test:runtime:1", "url": format!("{uri}/forge/")}
        ]
    });
    let installer = zip_bytes(&[
        ("install_profile.json", profile.to_string().as_bytes()),
        ("version.json", version.to_string().as_bytes()),
        ("data/client.lzma", b"binpatch"),
        ("data/server.lzma", b"server binpatch"),
        (
            "maven/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-universal.jar",
            &universal,
        ),
    ]);
    serve_with_sha1(
        &f.server,
        "/forge/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-installer.jar",
        installer.clone(),
    )
    .await;
    installer
}

fn request(
    f: &Fixture,
    kind: LoaderKind,
    game: &str,
    loader: &str,
    vanilla: VersionJson,
) -> ForgeInstallRequest {
    ForgeInstallRequest {
        kind,
        game_version: game.into(),
        loader_version: loader.into(),
        vanilla,
        minecraft_jar: f.dirs.versions().join(game).join(format!("{game}.jar")),
        java: f.dir.path().join("java").join("bin").join("java.exe"),
    }
}

fn progress() -> Arc<dyn ProgressSink> {
    Arc::new(NullProgress)
}

#[tokio::test]
async fn modern_spec1_install_runs_client_processors_and_caches() {
    let f = Fixture::new().await;
    modern_fixture(&f, &sha1_hex(PATCHED)).await;
    let runner = FakeRunner::new(PATCHED);
    let installer = f.installer(runner.clone());
    let vanilla = f.vanilla("1.20.1", CLIENT, MAPPINGS);
    let req = request(&f, LoaderKind::Forge, "1.20.1", "47.3.0", vanilla);
    let cancel = CancellationToken::new();

    let out = installer.install(&req, progress(), &cancel).await.unwrap();
    assert!(!out.from_cache);
    assert_eq!(out.maven_version, "1.20.1-47.3.0");
    assert_eq!(out.flavor, ForgeFlavor::Forge);
    assert_eq!(out.version.inherits_from.as_deref(), Some("1.20.1"));

    // Server-only processor skipped; DOWNLOAD_MOJMAPS done natively; one real processor run.
    let calls = runner.calls();
    assert_eq!(calls.len(), 1, "{calls:#?}");
    let call = &calls[0];
    let libs = f.dirs.libraries();
    assert_eq!(call.main_class, "test.Main");
    assert_eq!(
        call.classpath,
        vec![
            libs.join("test/tools/1/tools-1.jar"),
            libs.join("test/dep/1/dep-1.jar")
        ]
    );
    assert_eq!(call.args[1], path_string(&req.minecraft_jar));
    assert!(call.args[3].ends_with("client.lzma"));
    assert!(Path::new(&call.args[3]).starts_with(&call.work_dir));
    assert_eq!(
        PathBuf::from(&call.args[5]),
        libs.join("net/minecraft/client/1.20.1/client-1.20.1-mappings.txt")
    );
    assert_eq!(PathBuf::from(&call.args[9]), f.dirs.root);
    assert!(call.read_only.contains(&libs));
    let patched =
        libs.join("net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-client.jar");
    assert!(
        call.read_write
            .contains(&patched.parent().unwrap().to_owned())
    );
    assert!(
        !call.read_write.contains(&libs),
        "libraries must not be writable as a whole"
    );

    // Files on disk: bundled universal, downloaded runtime lib, mappings, patched jar.
    assert_eq!(std::fs::read(&patched).unwrap(), PATCHED);
    assert_eq!(
        std::fs::read(libs.join("net/minecraft/client/1.20.1/client-1.20.1-mappings.txt")).unwrap(),
        MAPPINGS
    );
    assert!(libs.join("test/runtime/1/runtime-1.jar").is_file());
    assert_eq!(std::fs::read(&req.minecraft_jar).unwrap(), CLIENT);

    // The produced library is annotated with its hash for the launch pipeline.
    let client_lib = out
        .version
        .libraries
        .iter()
        .find(|l| l.name.ends_with(":client"))
        .unwrap();
    let art = client_lib
        .downloads
        .as_ref()
        .unwrap()
        .artifact
        .as_ref()
        .unwrap();
    assert_eq!(art.sha1.as_deref(), Some(sha1_hex(PATCHED).as_str()));
    assert_eq!(art.url, "");

    let by_path = |suffix: &str| out.files.iter().find(|p| p.path.ends_with(suffix)).cloned();
    assert_eq!(
        by_path("forge-1.20.1-47.3.0-client.jar").unwrap().origin,
        FileOrigin::Processor
    );
    assert_eq!(
        by_path("forge-1.20.1-47.3.0-universal.jar").unwrap().origin,
        FileOrigin::Bundled
    );
    assert_eq!(
        by_path("runtime-1.jar").unwrap().origin,
        FileOrigin::Downloaded
    );
    assert!(by_path("client-1.20.1-mappings.txt").is_some());
    assert!(out.files.iter().all(|p| p.path.starts_with("libraries/")));

    // Cached under meta/forge/installed and readable by hermes-meta.
    assert_eq!(
        out.profile_path,
        f.dirs
            .meta()
            .join("forge/installed/1.20.1/1.20.1-47.3.0.json")
    );
    let cached = VersionJson::parse(&std::fs::read(&out.profile_path).unwrap()).unwrap();
    assert_eq!(cached, out.version);
    // Work directory cleaned up.
    let work = f.dirs.meta().join("forge/work");
    assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);

    // Reinstall is skipped.
    let again = installer.install(&req, progress(), &cancel).await.unwrap();
    assert!(again.from_cache);
    assert_eq!(again.version, out.version);
    assert_eq!(runner.calls().len(), 1);
    assert!(
        installer
            .cached(LoaderKind::Forge, "1.20.1", "1.20.1-47.3.0")
            .await
            .unwrap()
            .is_some()
    );

    // A modified produced file invalidates the cache and the processor runs again.
    std::fs::write(&patched, b"tampered").unwrap();
    let third = installer.install(&req, progress(), &cancel).await.unwrap();
    assert!(!third.from_cache);
    assert_eq!(runner.calls().len(), 2);
    assert_eq!(std::fs::read(&patched).unwrap(), PATCHED);
}

#[tokio::test]
async fn processor_output_hash_is_verified() {
    let f = Fixture::new().await;
    modern_fixture(&f, &sha1_hex(b"something else")).await;
    let runner = FakeRunner::new(PATCHED);
    let installer = f.installer(runner.clone());
    let req = request(
        &f,
        LoaderKind::Forge,
        "1.20.1",
        "47.3.0",
        f.vanilla("1.20.1", CLIENT, MAPPINGS),
    );
    let err = installer
        .install(&req, progress(), &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(
        matches!(err, ForgeError::ProcessorOutputMismatch { .. }),
        "{err:?}"
    );
    assert_eq!(err.message().id, "launch-forge-processor-output-mismatch");
    // Nothing cached.
    assert!(
        !f.dirs
            .meta()
            .join("forge/installed/1.20.1/1.20.1-47.3.0.json")
            .exists()
    );
}

#[tokio::test]
async fn failing_processor_is_reported() {
    let f = Fixture::new().await;
    modern_fixture(&f, &sha1_hex(PATCHED)).await;
    let runner = Arc::new(FakeRunner {
        calls: Mutex::new(Vec::new()),
        content: PATCHED.to_vec(),
        exit_code: 3,
    });
    let installer = f.installer(runner);
    let req = request(
        &f,
        LoaderKind::Forge,
        "1.20.1",
        "1.20.1-47.3.0",
        f.vanilla("1.20.1", CLIENT, MAPPINGS),
    );
    let err = installer
        .install(&req, progress(), &CancellationToken::new())
        .await
        .unwrap_err();
    match err {
        ForgeError::ProcessorFailed { code, detail, .. } => {
            assert_eq!(code, Some(3));
            assert!(detail.contains("fake processor log"));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn installer_hash_mismatch_is_rejected() {
    let f = Fixture::new().await;
    let p = "/forge/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-installer.jar";
    serve(&f.server, p, b"not the real installer".to_vec()).await;
    serve(
        &f.server,
        &format!("{p}.sha1"),
        sha1_hex(b"other").into_bytes(),
    )
    .await;
    let installer = f.installer(FakeRunner::new(b""));
    let req = request(
        &f,
        LoaderKind::Forge,
        "1.20.1",
        "47.3.0",
        VersionJson::default(),
    );
    let err = installer
        .install(&req, progress(), &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(
        matches!(err, ForgeError::Net(NetError::HashMismatch { .. })),
        "{err:?}"
    );
}

#[tokio::test]
async fn zip_slip_entries_are_rejected() {
    let f = Fixture::new().await;
    let profile = serde_json::json!({"spec": 1, "minecraft": "1.20.1", "json": "/version.json"});
    let version = serde_json::json!({"id": "x", "inheritsFrom": "1.20.1"});
    let installer = zip_bytes(&[
        ("install_profile.json", profile.to_string().as_bytes()),
        ("version.json", version.to_string().as_bytes()),
        ("maven/../../../evil.jar", b"evil"),
    ]);
    serve_with_sha1(
        &f.server,
        "/forge/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-installer.jar",
        installer,
    )
    .await;
    let installer = f.installer(FakeRunner::new(b""));
    let req = request(
        &f,
        LoaderKind::Forge,
        "1.20.1",
        "47.3.0",
        VersionJson::default(),
    );
    let err = installer
        .install(&req, progress(), &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err, ForgeError::UnsafePath(_)), "{err:?}");
    assert!(!f.dir.path().join("evil.jar").exists());
    assert!(!f.dirs.root.join("evil.jar").exists());
}

#[tokio::test]
async fn legacy_spec0_install_uses_universal_jar_and_version_info() {
    let f = Fixture::new().await;
    let uri = f.server.uri();
    let universal = zip_bytes(&[("cpw/mods/fml/Loader.class", b"x")]);
    let launchwrapper = b"launchwrapper jar".to_vec();
    let scala = b"scala library jar".to_vec();
    serve_with_sha1(
        &f.server,
        "/mojang/net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar",
        launchwrapper.clone(),
    )
    .await;
    serve(
        &f.server,
        "/forge/org/scala-lang/scala-library/2.11.1/scala-library-2.11.1.jar",
        scala.clone(),
    )
    .await;
    let full = "1.7.10-10.13.4.1614-1.7.10";
    let profile = serde_json::json!({
        "install": {
            "profileName": "Forge", "target": "1.7.10-Forge10.13.4.1614-1.7.10",
            "path": format!("net.minecraftforge:forge:{full}"),
            "version": "forge 1.7.10-10.13.4.1614", "filePath": format!("forge-{full}-universal.jar"),
            "minecraft": "1.7.10"
        },
        "versionInfo": {
            "id": "1.7.10-Forge10.13.4.1614-1.7.10",
            "type": "release",
            "minecraftArguments": "--username ${auth_player_name} --tweakClass cpw.mods.fml.common.launcher.FMLTweaker",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "libraries": [
                {"name": format!("net.minecraftforge:forge:{full}"), "url": "http://files.minecraftforge.net/maven/"},
                {"name": "net.minecraft:launchwrapper:1.12", "clientreq": true},
                {"name": "org.scala-lang:scala-library:2.11.1", "url": "http://files.minecraftforge.net/maven/",
                 "checksums": [sha1_hex(b"older build"), sha1_hex(&scala)], "clientreq": true, "serverreq": true},
                {"name": "com.google.code.gson:gson:2.2.4"},
                {"name": "org.lwjgl.lwjgl:lwjgl-platform:2.9.1", "natives": {"windows": "natives-windows"}}
            ]
        }
    });
    let installer = zip_bytes(&[
        ("install_profile.json", profile.to_string().as_bytes()),
        (&format!("forge-{full}-universal.jar"), &universal),
        ("big_logo.png", b"png"),
    ]);
    // Short version: the un-suffixed artifact does not exist, the branch-suffixed one does.
    serve_with_sha1(
        &f.server,
        &format!("/forge/net/minecraftforge/forge/{full}/forge-{full}-installer.jar"),
        installer,
    )
    .await;
    let mut vanilla = VersionJson {
        id: "1.7.10".into(),
        ..VersionJson::default()
    };
    vanilla.libraries.push(Library {
        name: "com.google.code.gson:gson:2.2.4".into(),
        ..Library::default()
    });
    let runner = FakeRunner::new(b"");
    let installer = f.installer(runner.clone());
    let req = request(&f, LoaderKind::Forge, "1.7.10", "10.13.4.1614", vanilla);
    let out = installer
        .install(&req, progress(), &CancellationToken::new())
        .await
        .unwrap();
    assert!(
        runner.calls().is_empty(),
        "legacy installers have no processors"
    );
    assert_eq!(out.maven_version, full);
    let v = &out.version;
    assert_eq!(v.inherits_from.as_deref(), Some("1.7.10"));
    assert_eq!(v.jar.as_deref(), Some("1.7.10"));
    assert_eq!(
        v.main_class.as_deref(),
        Some("net.minecraft.launchwrapper.Launch")
    );
    assert!(v.is_legacy_arguments());
    let names: Vec<&str> = v.libraries.iter().map(|l| l.name.as_str()).collect();
    assert!(
        !names.contains(&"com.google.code.gson:gson:2.2.4"),
        "vanilla duplicate dropped"
    );
    assert!(names.contains(&"org.lwjgl.lwjgl:lwjgl-platform:2.9.1"));
    let scala_lib = v
        .libraries
        .iter()
        .find(|l| l.name.starts_with("org.scala-lang"))
        .unwrap();
    assert_eq!(
        scala_lib.url.as_deref(),
        Some(format!("{uri}/forge/").as_str())
    );
    let universal_lib = v
        .libraries
        .iter()
        .find(|l| l.name.contains("forge:"))
        .unwrap();
    let art = universal_lib
        .downloads
        .as_ref()
        .unwrap()
        .artifact
        .as_ref()
        .unwrap();
    assert_eq!(art.sha1.as_deref(), Some(sha1_hex(&universal).as_str()));

    let libs = f.dirs.libraries();
    assert_eq!(
        std::fs::read(libs.join(format!("net/minecraftforge/forge/{full}/forge-{full}.jar")))
            .unwrap(),
        universal
    );
    assert_eq!(
        std::fs::read(libs.join("org/scala-lang/scala-library/2.11.1/scala-library-2.11.1.jar"))
            .unwrap(),
        scala
    );
    assert!(
        libs.join("net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar")
            .is_file()
    );
    assert_eq!(out.files.len(), 3);
    // Keyed by the requested version (what the instance stores).
    assert_eq!(
        out.profile_path,
        f.dirs
            .meta()
            .join("forge/installed/1.7.10/1.7.10-10.13.4.1614.json")
    );
    let again = installer
        .install(&req, progress(), &CancellationToken::new())
        .await
        .unwrap();
    assert!(again.from_cache);
    assert_eq!(again.maven_version, full);
}

#[tokio::test]
async fn legacy_multi_checksum_mismatch_is_rejected() {
    let f = Fixture::new().await;
    let full = "1.6.4-9.11.1.1345";
    serve(
        &f.server,
        "/forge/org/scala-lang/scala-library/2.10.2/scala-library-2.10.2.jar",
        b"tampered".to_vec(),
    )
    .await;
    let profile = serde_json::json!({
        "install": {"path": format!("net.minecraftforge:forge:{full}"), "filePath": "u.jar", "minecraft": "1.6.4"},
        "versionInfo": {"id": "1.6.4-Forge9.11.1.1345", "minecraftArguments": "x", "mainClass": "m",
            "libraries": [{"name": "org.scala-lang:scala-library:2.10.2", "url": "http://files.minecraftforge.net/maven/",
                "checksums": [sha1_hex(b"a"), sha1_hex(b"b")]}]}
    });
    let installer = zip_bytes(&[
        ("install_profile.json", profile.to_string().as_bytes()),
        ("u.jar", b"universal"),
    ]);
    serve_with_sha1(
        &f.server,
        &format!("/forge/net/minecraftforge/forge/{full}/forge-{full}-installer.jar"),
        installer,
    )
    .await;
    let installer = f.installer(FakeRunner::new(b""));
    let req = request(&f, LoaderKind::Forge, "1.6.4", full, VersionJson::default());
    let err = installer
        .install(&req, progress(), &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err, ForgeError::HashMismatch { .. }), "{err:?}");
    assert!(
        !f.dirs
            .libraries()
            .join("org/scala-lang/scala-library/2.10.2/scala-library-2.10.2.jar")
            .exists()
    );
}

#[tokio::test]
async fn missing_installer_is_reported() {
    let f = Fixture::new().await;
    let installer = f.installer(FakeRunner::new(b""));
    let req = request(
        &f,
        LoaderKind::NeoForge,
        "1.21.1",
        "21.1.999",
        VersionJson::default(),
    );
    let err = installer
        .install(&req, progress(), &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(
        matches!(err, ForgeError::InstallerNotFound { .. }),
        "{err:?}"
    );
    assert_eq!(err.message().id, "launch-forge-installer-not-found");
}

#[test]
fn installer_artifacts() {
    let e = ForgeEndpoints::default();
    let a = installer_artifact(LoaderKind::Forge, "1.20.1", "47.3.0", &e).unwrap();
    assert_eq!(
        a.url,
        "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-installer.jar"
    );
    let a = installer_artifact(LoaderKind::NeoForge, "1.20.1", "47.1.106", &e).unwrap();
    assert_eq!(a.flavor, ForgeFlavor::NeoForgeLegacy);
    assert_eq!(
        a.url,
        "https://maven.neoforged.net/releases/net/neoforged/forge/1.20.1-47.1.106/forge-1.20.1-47.1.106-installer.jar"
    );
    let a = installer_artifact(LoaderKind::NeoForge, "1.21.1", "21.1.77", &e).unwrap();
    assert_eq!(a.flavor, ForgeFlavor::NeoForge);
    assert_eq!(
        a.url,
        "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.77/neoforge-21.1.77-installer.jar"
    );
    let a = installer_artifact(LoaderKind::NeoForge, "26.1", "26.1.0.10-beta", &e).unwrap();
    assert!(
        a.url
            .ends_with("neoforge/26.1.0.10-beta/neoforge-26.1.0.10-beta-installer.jar")
    );

    let err = installer_artifact(LoaderKind::Forge, "1.5.2", "7.8.1.738", &e).unwrap_err();
    assert!(matches!(err, ForgeError::LegacyJarMod { .. }));
    assert_eq!(err.message().id, "launch-forge-jar-mod-unsupported");
    assert!(matches!(
        installer_artifact(LoaderKind::NeoForge, "1.19.2", "1", &e),
        Err(ForgeError::UnsupportedGameVersion { .. })
    ));
    assert!(matches!(
        installer_artifact(LoaderKind::Fabric, "1.21.1", "0.16.10", &e),
        Err(ForgeError::NotForgeLike(_))
    ));
    assert!(installer_artifact(LoaderKind::Forge, "1.20.1", "../../x", &e).is_err());
    assert!(is_jar_mod_era("1.5.2"));
    assert!(is_jar_mod_era("1.4.7"));
    assert!(is_jar_mod_era("1.5"));
    assert!(!is_jar_mod_era("1.6.4"));
    assert!(!is_jar_mod_era("1.20.1"));
}

fn ftl_ids(ftl: &str) -> Vec<&str> {
    let mut v: Vec<&str> = ftl
        .lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with(' ') && l.contains(" = "))
        .filter_map(|l| l.split(" = ").next())
        .filter(|id| id.starts_with("launch-forge-"))
        .collect();
    v.sort_unstable();
    v
}

#[test]
fn locales_define_every_forge_message() {
    let en = ftl_ids(include_str!("../../locales/en-US/hermes-launch.ftl"));
    let pt = ftl_ids(include_str!("../../locales/pt-BR/hermes-launch.ftl"));
    assert_eq!(en, pt);
    for id in error::EMITTED_IDS {
        assert!(en.contains(id), "missing Fluent id {id}");
    }
}

/// The installer future must be `Send` (it is boxed behind `async_trait` by the pipeline).
#[allow(dead_code)]
fn install_future_is_send(
    i: &ForgeInstaller,
    r: &ForgeInstallRequest,
    p: Arc<dyn ProgressSink>,
    c: &CancellationToken,
) {
    fn is_send<T: Send>(_: T) {}
    is_send(i.install(r, p, c));
}
