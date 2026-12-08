//! Forge ≤ 1.5.2 ("jar-mod era"): the Forge build is a zip merged into the client jar.
//!
//! Artifacts on the official Forge Maven (verified 2026-12 against
//! `https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml`):
//!
//! | Minecraft | Artifact | Notes |
//! |---|---|---|
//! | 1.2.3 – 1.2.5 | `forge-<mc>-<v>-client.zip` | ModLoader bundled from 1.2.5-3.2.4.110 on; earlier builds need ModLoader as a jar mod |
//! | 1.3.2 (first builds) | `forge-<mc>-<v>-client.zip` | e.g. 1.3.2-4.0.0.172 |
//! | 1.3.2 – 1.5.2 | `forge-<mc>-<v>-universal.zip` | FML relauncher: runtime files in `lib/` (see [`super::fml`]) |
//!
//! Every artifact has a published `.sha1` next to it; the download is verified against it.
//! (Some late 1.5.2 builds also have a re-released `-installer.jar` that runs through
//! LaunchWrapper; Hermes uses the universal zip for all of them, the same way as the older
//! builds.)

use std::path::{Path, PathBuf};

use hermes_core::LoaderKind;
use hermes_meta::loaders::forge_like_maven_version;
use hermes_net::{DownloadSpec, Downloader, Hash, HttpClient, NetError};
use tokio_util::sync::CancellationToken;

use super::error::{LegacyError, Result, net_err};

/// Official Forge Maven repository.
pub const FORGE_MAVEN: &str = "https://maven.minecraftforge.net/";

/// Forge ≤ 1.5.2 is a jar mod (no installer). Same rule as
/// [`crate::forge::is_jar_mod_era`].
pub fn is_jar_mod_forge(kind: LoaderKind, game: &str) -> bool {
    kind == LoaderKind::Forge && crate::forge::is_jar_mod_era(game)
}

/// Minecraft versions whose early Forge builds did not bundle ModLoader (1.2.x and older).
pub fn may_need_modloader(game: &str) -> bool {
    let mut parts = game.split('.');
    parts.next() == Some("1") && parts.next().and_then(|m| m.parse::<u32>().ok()).is_some_and(|m| m <= 2)
}

/// One downloadable jar-mod Forge artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JarModForgeArtifact {
    /// `1.5.2-7.8.1.738`.
    pub maven_version: String,
    /// `universal` or `client`.
    pub classifier: &'static str,
    /// Path relative to `<data>/libraries/`.
    pub path: String,
    pub url: String,
}

/// Candidates in preference order (`universal.zip`, then `client.zip`).
pub fn jar_mod_forge_candidates(game: &str, loader: &str, maven_base: &str) -> Result<Vec<JarModForgeArtifact>> {
    let maven_version = forge_like_maven_version(LoaderKind::Forge, game, loader);
    let base = if maven_base.ends_with('/') { maven_base.to_owned() } else { format!("{maven_base}/") };
    let mut out = Vec::new();
    for classifier in ["universal", "client"] {
        let coord = format!("net.minecraftforge:forge:{maven_version}:{classifier}@zip");
        let path = hermes_meta::maven_path(&coord)
            .map_err(|_| LegacyError::ForgeNotFound { game: game.to_owned(), version: loader.to_owned() })?;
        out.push(JarModForgeArtifact {
            maven_version: maven_version.clone(),
            classifier,
            url: format!("{base}{path}"),
            path,
        });
    }
    Ok(out)
}

async fn published_sha1(http: &HttpClient, url: &str) -> std::result::Result<Option<String>, NetError> {
    match http.get_bytes(&format!("{url}.sha1")).await {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let token = text.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
            Ok((token.len() == 40 && token.bytes().all(|b| b.is_ascii_hexdigit())).then_some(token))
        }
        Err(NetError::Status { status: 404, .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Downloads the Forge zip for `game`/`loader` into `<libraries>/net/minecraftforge/forge/...`
/// (verified against the published `.sha1`) and returns its path.
pub async fn fetch_jar_mod_forge(
    http: &HttpClient,
    downloader: &Downloader,
    libraries: &Path,
    game: &str,
    loader: &str,
    maven_base: &str,
    cancel: &CancellationToken,
) -> Result<PathBuf> {
    for candidate in jar_mod_forge_candidates(game, loader, maven_base)? {
        if cancel.is_cancelled() {
            return Err(LegacyError::Cancelled);
        }
        let dest = libraries.join(&candidate.path);
        let sha1 = published_sha1(http, &candidate.url).await.map_err(net_err)?;
        if sha1.is_none() {
            tracing::warn!(url = %candidate.url, "no published checksum for the Forge jar mod");
            if dest.is_file() {
                return Ok(dest);
            }
        }
        let spec =
            DownloadSpec { url: candidate.url.clone(), dest: dest.clone(), hash: sha1.map(Hash::Sha1), size: None };
        match downloader.download(&spec, cancel).await {
            Ok(()) => {
                tracing::info!(forge = %candidate.maven_version, classifier = candidate.classifier, "Forge jar mod ready");
                return Ok(dest);
            }
            Err(NetError::Status { status: 404, .. }) => continue,
            Err(e) => return Err(net_err(e)),
        }
    }
    Err(LegacyError::ForgeNotFound { game: game.to_owned(), version: loader.to_owned() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_and_era() {
        let c = jar_mod_forge_candidates("1.5.2", "7.8.1.738", FORGE_MAVEN).unwrap();
        assert_eq!(c[0].path, "net/minecraftforge/forge/1.5.2-7.8.1.738/forge-1.5.2-7.8.1.738-universal.zip");
        assert_eq!(
            c[1].url,
            "https://maven.minecraftforge.net/net/minecraftforge/forge/1.5.2-7.8.1.738/forge-1.5.2-7.8.1.738-client.zip"
        );
        let full = jar_mod_forge_candidates("1.2.5", "1.2.5-3.4.9.171", "http://x/m").unwrap();
        assert_eq!(
            full[0].url,
            "http://x/m/net/minecraftforge/forge/1.2.5-3.4.9.171/forge-1.2.5-3.4.9.171-universal.zip"
        );
        assert!(jar_mod_forge_candidates("1.5.2", "../x", FORGE_MAVEN).is_err());
        assert!(is_jar_mod_forge(LoaderKind::Forge, "1.4.7"));
        assert!(!is_jar_mod_forge(LoaderKind::Forge, "1.6.4"));
        assert!(!is_jar_mod_forge(LoaderKind::Fabric, "1.4.7"));
        assert!(may_need_modloader("1.2.5") && !may_need_modloader("1.3.2"));
    }

    #[tokio::test]
    async fn fetch_falls_back_to_client_zip_and_verifies() {
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let dir = "/net/minecraftforge/forge/1.2.5-3.4.9.171";
        Mock::given(path(format!("{dir}/forge-1.2.5-3.4.9.171-universal.zip.sha1")))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(path(format!("{dir}/forge-1.2.5-3.4.9.171-universal.zip")))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(path(format!("{dir}/forge-1.2.5-3.4.9.171-client.zip.sha1")))
            .respond_with(ResponseTemplate::new(200).set_body_string("a9993e364706816aba3e25717850c26c9cd0d89d"))
            .mount(&server)
            .await;
        Mock::given(path(format!("{dir}/forge-1.2.5-3.4.9.171-client.zip")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"abc".to_vec()))
            .mount(&server)
            .await;
        let d = tempfile::tempdir().unwrap();
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        let downloader = Downloader::new(http.clone(), 2);
        let base = format!("{}/", server.uri());
        let p =
            fetch_jar_mod_forge(&http, &downloader, d.path(), "1.2.5", "3.4.9.171", &base, &CancellationToken::new())
                .await
                .unwrap();
        assert!(p.ends_with("forge-1.2.5-3.4.9.171-client.zip"));
        assert_eq!(std::fs::read(&p).unwrap(), b"abc");
        let err = fetch_jar_mod_forge(&http, &downloader, d.path(), "1.2.5", "9.9.9", &base, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, LegacyError::ForgeNotFound { .. }), "{err}");
    }
}
