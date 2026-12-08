//! Update check/download tests against a local fake server (wiremock) with a key pair generated
//! in the test. Never touches the internet.

use std::collections::BTreeMap;

use hermes_core::UpdateChannel;
use hermes_net::{HttpClient, HttpClientConfig, NetError};
use hermes_update::semver::Version;
use hermes_update::{
    Asset, CheckOutcome, Manifest, PackageKind, PlatformAssets, ReleaseEndpoints, SecretKey,
    SignatureError, UpdateError, Updater, UpdaterConfig,
};
use sha2::Digest as _;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const REPO: &str = "owner/repo";
const PLATFORM: &str = "windows-x86_64";
const STABLE: &str = "/owner/repo/releases/latest/download/latest.json";
const STABLE_SIG: &str = "/owner/repo/releases/latest/download/latest.json.minisig";

struct Fixture {
    server: MockServer,
    key: SecretKey,
    staging: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        Self {
            server: MockServer::start().await,
            key: SecretKey::generate().unwrap(),
            staging: tempfile::tempdir().unwrap(),
        }
    }

    fn updater(&self, channel: UpdateChannel, current: &str) -> Updater {
        let http = HttpClient::new(HttpClientConfig::default()).unwrap();
        Updater::new(
            http,
            UpdaterConfig {
                current_version: Version::parse(current).unwrap(),
                channel,
                platform: PLATFORM.into(),
                public_key: self.key.public_key(),
                endpoints: ReleaseEndpoints::with_hosts(
                    &self.server.uri(),
                    &self.server.uri(),
                    REPO,
                ),
                staging_dir: self.staging.path().join("updates"),
            },
        )
    }

    /// Serves `body` at `route` and returns its manifest entry.
    async fn package(&self, route: &str, body: &[u8]) -> Asset {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
            .mount(&self.server)
            .await;
        Asset {
            url: format!("{}{route}", self.server.uri()),
            size: body.len() as u64,
            sha256: hex::encode(sha2::Sha256::digest(body)),
        }
    }

    fn manifest(&self, version: &str, installer: Option<Asset>) -> Manifest {
        let channel = if version.contains('-') {
            UpdateChannel::Prerelease
        } else {
            UpdateChannel::Stable
        };
        let mut platforms = BTreeMap::new();
        platforms.insert(
            PLATFORM.to_owned(),
            PlatformAssets {
                installer,
                portable: None,
            },
        );
        Manifest {
            schema: 1,
            version: version.into(),
            channel,
            pub_date: Some("2026-12-01T00:00:00Z".into()),
            expires: None,
            notes: format!("Release {version}"),
            notes_url: None,
            platforms,
        }
    }

    /// Serves `manifest` (signed by `signer`) at `route` + `.minisig`.
    async fn publish(&self, route: &str, manifest: &Manifest, signer: &SecretKey) {
        let bytes = serde_json::to_vec_pretty(manifest).unwrap();
        let sig = signer.sign(&bytes, "file:latest.json");
        self.serve(route, bytes).await;
        self.serve(
            &format!("{route}.minisig"),
            sig.to_file_string().into_bytes(),
        )
        .await;
    }

    async fn serve(&self, route: &str, body: Vec<u8>) {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&self.server)
            .await;
    }
}

#[tokio::test]
async fn finds_newer_version_downloads_and_stages_verified_package() {
    let f = Fixture::new().await;
    let body = b"fake installer bytes".repeat(100);
    let asset = f.package("/download/setup.exe", &body).await;
    f.publish(STABLE, &f.manifest("0.2.0", Some(asset)), &f.key)
        .await;

    let up = f.updater(UpdateChannel::Stable, "0.1.0");
    let CheckOutcome::Available(info) = up.check().await.unwrap() else {
        panic!("expected an update")
    };
    assert_eq!(info.version, Version::new(0, 2, 0));
    assert_eq!(info.notes, "Release 0.2.0");

    let mut last = (0, 0);
    let staged = up
        .download(
            &info,
            PackageKind::Installer,
            &CancellationToken::new(),
            &mut |d, t| last = (d, t),
        )
        .await
        .unwrap();
    assert_eq!(last, (body.len() as u64, body.len() as u64));
    assert_eq!(std::fs::read(&staged.file).unwrap(), body);
    assert!(
        staged
            .file
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .ends_with("0.2.0-setup.exe")
    );
    staged.verify().unwrap();
    assert_eq!(up.staged(), Some(staged.clone()));

    // Once 0.2.0 is running, the staged files are obsolete and get cleaned up.
    let after = f.updater(UpdateChannel::Stable, "0.2.0");
    assert_eq!(after.staged(), None);
    after.cleanup_staged();
    assert!(!staged.file.exists());
}

#[tokio::test]
async fn same_or_older_version_is_never_offered() {
    let f = Fixture::new().await;
    let asset = f.package("/download/setup.exe", b"x").await;
    f.publish(STABLE, &f.manifest("0.2.0", Some(asset)), &f.key)
        .await;

    let same = f.updater(UpdateChannel::Stable, "0.2.0");
    assert_eq!(
        same.check().await.unwrap(),
        CheckOutcome::UpToDate {
            latest: Version::new(0, 2, 0)
        }
    );

    let newer = f.updater(UpdateChannel::Stable, "0.3.0");
    assert!(matches!(
        newer.check().await.unwrap(),
        CheckOutcome::UpToDate { .. }
    ));
    // Even when asked explicitly, a downgrade is refused before any download.
    let info = newer.fetch_manifest().await.unwrap();
    let err = newer
        .download(
            &info,
            PackageKind::Installer,
            &CancellationToken::new(),
            &mut |_, _| {},
        )
        .await
        .unwrap_err();
    assert!(matches!(err, UpdateError::Downgrade { .. }), "{err:?}");
}

#[tokio::test]
async fn tampered_manifest_is_rejected() {
    let f = Fixture::new().await;
    let m = f.manifest("0.2.0", None);
    let bytes = serde_json::to_vec_pretty(&m).unwrap();
    let sig = f.key.sign(&bytes, "file:latest.json");
    let tampered = String::from_utf8(bytes)
        .unwrap()
        .replace("0.2.0", "9.9.9")
        .into_bytes();
    f.serve(STABLE, tampered).await;
    f.serve(STABLE_SIG, sig.to_file_string().into_bytes()).await;

    let err = f
        .updater(UpdateChannel::Stable, "0.1.0")
        .check()
        .await
        .unwrap_err();
    assert!(
        matches!(err, UpdateError::Signature(SignatureError::Invalid)),
        "{err:?}"
    );
}

#[tokio::test]
async fn manifest_signed_by_another_key_is_rejected() {
    let f = Fixture::new().await;
    let attacker = SecretKey::generate().unwrap();
    f.publish(STABLE, &f.manifest("0.2.0", None), &attacker)
        .await;
    let err = f
        .updater(UpdateChannel::Stable, "0.1.0")
        .check()
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            UpdateError::Signature(SignatureError::KeyIdMismatch { .. })
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn unsigned_manifest_is_rejected() {
    let f = Fixture::new().await;
    f.serve(
        STABLE,
        serde_json::to_vec(&f.manifest("0.2.0", None)).unwrap(),
    )
    .await;
    let err = f
        .updater(UpdateChannel::Stable, "0.1.0")
        .check()
        .await
        .unwrap_err();
    assert!(
        matches!(err, UpdateError::Net(NetError::Status { status: 404, .. })),
        "{err:?}"
    );

    // A garbage signature file is not accepted either.
    f.serve(STABLE_SIG, b"untrusted comment: nope\n".to_vec())
        .await;
    let err = f
        .updater(UpdateChannel::Stable, "0.1.0")
        .check()
        .await
        .unwrap_err();
    assert!(
        matches!(err, UpdateError::Signature(SignatureError::Malformed(_))),
        "{err:?}"
    );
}

#[tokio::test]
async fn package_with_wrong_hash_is_discarded() {
    let f = Fixture::new().await;
    let mut asset = f.package("/download/setup.exe", b"real bytes").await;
    asset.sha256 = hex::encode(sha2::Sha256::digest(b"other bytes"));
    f.publish(STABLE, &f.manifest("0.2.0", Some(asset)), &f.key)
        .await;

    let up = f.updater(UpdateChannel::Stable, "0.1.0");
    let CheckOutcome::Available(info) = up.check().await.unwrap() else {
        panic!()
    };
    let err = up
        .download(
            &info,
            PackageKind::Installer,
            &CancellationToken::new(),
            &mut |_, _| {},
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, UpdateError::Net(NetError::HashMismatch { .. })),
        "{err:?}"
    );
    assert_eq!(up.staged(), None);
    // No portable package in this release.
    let err = up
        .download(
            &info,
            PackageKind::Portable,
            &CancellationToken::new(),
            &mut |_, _| {},
        )
        .await
        .unwrap_err();
    assert!(matches!(err, UpdateError::NoPackage), "{err:?}");
}

#[tokio::test]
async fn expired_manifest_is_rejected() {
    let f = Fixture::new().await;
    let mut m = f.manifest("0.2.0", None);
    m.expires = Some("2020-01-01T00:00:00Z".into());
    f.publish(STABLE, &m, &f.key).await;
    let err = f
        .updater(UpdateChannel::Stable, "0.1.0")
        .check()
        .await
        .unwrap_err();
    assert!(matches!(err, UpdateError::ManifestExpired), "{err:?}");
}

#[tokio::test]
async fn prerelease_channel_picks_the_newest_release_and_stable_refuses_it() {
    let f = Fixture::new().await;
    let base = f.server.uri();
    f.publish("/dl/v0.2.0/latest.json", &f.manifest("0.2.0", None), &f.key)
        .await;
    f.publish(
        "/dl/v0.3.0-beta.2/latest.json",
        &f.manifest("0.3.0-beta.2", None),
        &f.key,
    )
    .await;
    let release = |tag: &str, draft: bool| {
        serde_json::json!({
            "tag_name": tag,
            "draft": draft,
            "prerelease": tag.contains('-'),
            "assets": [
                {"name": "latest.json", "browser_download_url": format!("{base}/dl/{tag}/latest.json")},
                {"name": "latest.json.minisig", "browser_download_url": format!("{base}/dl/{tag}/latest.json.minisig")},
            ],
        })
    };
    let list = serde_json::json!([
        release("v9.0.0", true), // drafts are ignored (and not served)
        release("v0.2.0", false),
        release("v0.3.0-beta.2", false),
        {"tag_name": "nightly", "assets": []},
    ]);
    f.serve(
        "/repos/owner/repo/releases",
        serde_json::to_vec(&list).unwrap(),
    )
    .await;

    let pre = f.updater(UpdateChannel::Prerelease, "0.2.0");
    let CheckOutcome::Available(info) = pre.check().await.unwrap() else {
        panic!("expected the beta")
    };
    assert_eq!(info.version, Version::parse("0.3.0-beta.2").unwrap());
    assert_eq!(info.channel, UpdateChannel::Prerelease);

    // A stable client served a pre-release manifest refuses it.
    f.publish(STABLE, &f.manifest("0.3.0-beta.2", None), &f.key)
        .await;
    let err = f
        .updater(UpdateChannel::Stable, "0.2.0")
        .check()
        .await
        .unwrap_err();
    assert!(matches!(err, UpdateError::ChannelMismatch), "{err:?}");
}

#[tokio::test]
async fn prerelease_channel_without_releases_reports_it() {
    let f = Fixture::new().await;
    f.serve("/repos/owner/repo/releases", b"[]".to_vec()).await;
    let err = f
        .updater(UpdateChannel::Prerelease, "0.1.0")
        .check()
        .await
        .unwrap_err();
    assert!(matches!(err, UpdateError::NoRelease), "{err:?}");
}
