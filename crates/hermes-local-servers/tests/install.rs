//! Installer: hash verification, TOFU pins, libraries archives (zip-slip), Fabric layout.

use std::io::Write as _;

use hermes_core::NullProgress;
use hermes_local_servers::catalog::{Artifact, InstallPlan, Integrity, ResolvedServer};
use hermes_local_servers::install::{ArtifactPins, Installer};
use hermes_local_servers::{LaunchTarget, LocalServerError, NewServer, ServerJava, ServerKind, ServerRepo};
use hermes_net::{Downloader, HttpClient, HttpClientConfig};
use hermes_store::DataDirs;
use sha2::Digest;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Env {
    server: MockServer,
    dirs: DataDirs,
    repo: ServerRepo,
    installer: Installer,
    _dir: tempfile::TempDir,
}

async fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let dirs = DataDirs::at(dir.path());
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    let installer = Installer::new(dirs.clone(), Downloader::new(http, 4));
    Env { server: MockServer::start().await, repo: ServerRepo::new(&dirs), dirs, installer, _dir: dir }
}

async fn serve(server: &MockServer, p: &str, body: Vec<u8>) {
    Mock::given(method("GET"))
        .and(path(p))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
        .mount(server)
        .await;
}

fn sha256(b: &[u8]) -> String {
    hex::encode(sha2::Sha256::digest(b))
}

fn resolved(kind: ServerKind, plan: InstallPlan) -> ResolvedServer {
    ResolvedServer { kind, game: "1.21.4".into(), build: "1".into(), plan, java_major: 21, java8_only: false }
}

fn new_server(e: &Env, name: &str, kind: ServerKind) -> hermes_local_servers::ServerConfig {
    e.repo
        .create(NewServer {
            name: name.into(),
            kind,
            game_version: "1.21.4".into(),
            build: None,
            port: 25565,
            java: ServerJava::default(),
        })
        .unwrap()
}

#[tokio::test]
async fn sha256_verified_jar_installs_and_tampered_one_is_refused() {
    let e = env().await;
    let body = b"fake paper jar".to_vec();
    serve(&e.server, "/paper.jar", body.clone()).await;
    let mut cfg = new_server(&e, "Paper", ServerKind::Paper);
    let dir = e.repo.dir(&cfg.id);
    let jar = |hash: String| Artifact {
        url: format!("{}/paper.jar", e.server.uri()),
        file_name: "paper-1.21.4-1.jar".into(),
        size: None,
        integrity: Integrity::Sha256(hash),
    };
    let r = resolved(ServerKind::Paper, InstallPlan::Jar { jar: jar(sha256(&body)) });
    let cancel = CancellationToken::new();
    e.installer.install(&mut cfg, &dir, &r, None, &NullProgress, &cancel).await.unwrap();
    assert_eq!(cfg.launch, Some(LaunchTarget::Jar { jar: "paper-1.21.4-1.jar".into() }));
    assert_eq!(cfg.java_major, Some(21));
    assert_eq!(std::fs::read(dir.join("paper-1.21.4-1.jar")).unwrap(), body);
    assert!(!dir.join("eula.txt").exists(), "installing never accepts the EULA");

    let mut cfg2 = new_server(&e, "Tampered", ServerKind::Paper);
    let dir2 = e.repo.dir(&cfg2.id);
    let bad = resolved(ServerKind::Paper, InstallPlan::Jar { jar: jar("0".repeat(64)) });
    assert!(e.installer.install(&mut cfg2, &dir2, &bad, None, &NullProgress, &cancel).await.is_err());
    assert!(!dir2.join("paper-1.21.4-1.jar").exists());
    assert!(cfg2.launch.is_none());
}

#[tokio::test]
async fn tofu_pin_is_recorded_then_enforced() {
    let e = env().await;
    let first = b"launcher v1".to_vec();
    Mock::given(method("GET"))
        .and(path("/launcher.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(first.clone()))
        .up_to_n_times(1)
        .mount(&e.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/launcher.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"launcher EVIL".to_vec()))
        .mount(&e.server)
        .await;
    let art = Artifact {
        url: format!("{}/launcher.jar", e.server.uri()),
        file_name: "launcher.jar".into(),
        size: None,
        integrity: Integrity::Tofu,
    };
    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().unwrap();
    e.installer.fetch(&art, &tmp.path().join("a.jar"), &cancel).await.unwrap();
    let pins = ArtifactPins::load(&e.dirs);
    assert_eq!(pins.pins.get(&art.url), Some(&sha256(&first)));
    let err = e.installer.fetch(&art, &tmp.path().join("b.jar"), &cancel).await.unwrap_err();
    assert!(matches!(err, LocalServerError::PinMismatch { .. }), "{err:?}");
    assert!(!tmp.path().join("b.jar").exists() && !tmp.path().join("b.unverified").exists());
}

#[tokio::test]
async fn md5_is_checked_before_pinning() {
    let e = env().await;
    serve(&e.server, "/purpur.jar", b"purpur".to_vec()).await;
    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().unwrap();
    let mut art = Artifact {
        url: format!("{}/purpur.jar", e.server.uri()),
        file_name: "purpur.jar".into(),
        size: None,
        integrity: Integrity::Md5("0".repeat(32)),
    };
    let err = e.installer.fetch(&art, &tmp.path().join("p.jar"), &cancel).await.unwrap_err();
    assert!(matches!(err, LocalServerError::ChecksumMismatch { .. }));
    assert!(ArtifactPins::load(&e.dirs).pins.is_empty(), "nothing pinned on MD5 failure");
    art.integrity = Integrity::Md5(hex::encode(md5::Md5::digest(b"purpur")));
    e.installer.fetch(&art, &tmp.path().join("p.jar"), &cancel).await.unwrap();
    assert_eq!(ArtifactPins::load(&e.dirs).pins.len(), 1);
}

fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        for (n, c) in entries {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(c).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

#[tokio::test]
async fn libraries_zip_is_extracted_and_zip_slip_refused() {
    let e = env().await;
    let jar = b"crucible".to_vec();
    let good = zip_bytes(&[("libraries/a/b.jar", b"lib")]);
    let evil = zip_bytes(&[("../../escape.txt", b"x")]);
    serve(&e.server, "/c.jar", jar.clone()).await;
    serve(&e.server, "/good.zip", good.clone()).await;
    serve(&e.server, "/evil.zip", evil.clone()).await;
    let art = |p: &str, name: &str, body: &[u8]| Artifact {
        url: format!("{}{p}", e.server.uri()),
        file_name: name.into(),
        size: None,
        integrity: Integrity::Sha256(sha256(body)),
    };
    let cancel = CancellationToken::new();
    let mut cfg = new_server(&e, "Crucible", ServerKind::Crucible);
    let dir = e.repo.dir(&cfg.id);
    let plan = InstallPlan::JarWithLibraries {
        jar: art("/c.jar", "Crucible-1.7.10-5.4.jar", &jar),
        libraries: art("/good.zip", "crucible-libraries.zip", &good),
    };
    e.installer
        .install(&mut cfg, &dir, &resolved(ServerKind::Crucible, plan), None, &NullProgress, &cancel)
        .await
        .unwrap();
    assert_eq!(std::fs::read(dir.join("libraries/a/b.jar")).unwrap(), b"lib");
    assert!(!dir.join("crucible-libraries.zip").exists());

    let mut cfg2 = new_server(&e, "Evil", ServerKind::Crucible);
    let dir2 = e.repo.dir(&cfg2.id);
    let plan = InstallPlan::JarWithLibraries {
        jar: art("/c.jar", "Crucible-1.7.10-5.4.jar", &jar),
        libraries: art("/evil.zip", "crucible-libraries.zip", &evil),
    };
    let err = e
        .installer
        .install(&mut cfg2, &dir2, &resolved(ServerKind::Crucible, plan), None, &NullProgress, &cancel)
        .await;
    assert!(matches!(err, Err(LocalServerError::UnsafeArchive(_))), "{err:?}");
    assert!(!e.repo.root().join("escape.txt").exists() && !dir2.join("../../escape.txt").exists());
}

#[tokio::test]
async fn fabric_layout_points_the_launcher_at_the_vanilla_jar() {
    let e = env().await;
    serve(&e.server, "/launch.jar", b"launcher".to_vec()).await;
    serve(&e.server, "/server.jar", b"vanilla".to_vec()).await;
    let mut cfg = new_server(&e, "Fabric", ServerKind::Fabric);
    let dir = e.repo.dir(&cfg.id);
    let plan = InstallPlan::FabricLauncher {
        launcher: Artifact {
            url: format!("{}/launch.jar", e.server.uri()),
            file_name: "fabric-server-launch.jar".into(),
            size: None,
            integrity: Integrity::Tofu,
        },
        vanilla: Artifact {
            url: format!("{}/server.jar", e.server.uri()),
            file_name: "server.jar".into(),
            size: None,
            integrity: Integrity::Sha1(hex::encode(sha1::Sha1::digest(b"vanilla"))),
        },
    };
    let cancel = CancellationToken::new();
    e.installer
        .install(&mut cfg, &dir, &resolved(ServerKind::Fabric, plan), None, &NullProgress, &cancel)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("fabric-server-launcher.properties")).unwrap(),
        "serverJar=server.jar\n"
    );
    assert_eq!(cfg.launch, Some(LaunchTarget::Jar { jar: "fabric-server-launch.jar".into() }));
}
