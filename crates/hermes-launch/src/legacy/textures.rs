//! The launching player's own skin and cape for the legacy fixes when the game has **no internet
//! access** (sandbox network policy other than "Allow all", e.g. Strict).
//!
//! The legacy agent ([`super::fixes`]) normally answers the game's skin/cape requests by calling
//! `api.mojang.com`, `sessionserver.mojang.com` and `textures.minecraft.net` from inside the game
//! process. An AppContainer without the `internetClient` capability cannot reach any host, and
//! per-host filtering needs WFP and an elevated helper (docs/02-sandbox.md §5.3, phase F4). So the
//! launcher, which runs outside the sandbox and already talks to Mojang, fetches the player's own
//! textures before the launch and writes them to `<instance>/launch/legacy-textures/` (read-only
//! for the game); the agent then serves them from disk (`textures=` option) and makes no request.
//! Other players' skins are not available in that mode (they need the network anyway).
//!
//! Everything received is untrusted: JSON and image sizes are bounded, the profile id is checked,
//! texture URLs must point at `textures.minecraft.net/texture/<hex>`, and images must be PNGs of
//! plausible dimensions (the agent decodes them again with `ImageIO`).
//!
//! Failures are never fatal: the launch goes on and the game shows the default skin. They are
//! only logged, so [`TexturePrefetchError`] has no localized message.

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use hermes_net::{HttpClient, HttpClientConfig, NetError};
use serde::Deserialize;

use crate::account::Credentials;

/// Folder name under `<instance>/launch/`.
pub const DIR_NAME: &str = "legacy-textures";
/// File names read by the agent (`Services.legacySkin`/`cape`).
pub const SKIN_CLASSIC: &str = "skin.png";
pub const SKIN_SLIM: &str = "skin-slim.png";
pub const CAPE: &str = "cape.png";

const MAX_JSON: u64 = 64 * 1024;
const MAX_IMAGE: u64 = 1024 * 1024;
/// Upper bound for the whole prefetch, so a slow API never delays the launch much.
pub const TIMEOUT: Duration = Duration::from_secs(15);
const TEXTURE_HOSTS: [&str; 2] = ["https://textures.minecraft.net/texture/", "http://textures.minecraft.net/texture/"];

/// Where the APIs live (overridable for tests with a local fake server).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureEndpoints {
    /// `GET <base><name>` → `{"id": ...}`.
    pub profile_by_name: String,
    /// `GET <base><id>` → profile with the `textures` property.
    pub session_profile: String,
    /// `GET <base><hash>`: where a validated `textures.minecraft.net/texture/<hash>` is fetched.
    pub textures: String,
}

impl Default for TextureEndpoints {
    fn default() -> Self {
        Self {
            profile_by_name: "https://api.mojang.com/users/profiles/minecraft/".into(),
            session_profile: "https://sessionserver.mojang.com/session/minecraft/profile/".into(),
            textures: "https://textures.minecraft.net/texture/".into(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TexturePrefetchError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error("invalid answer from the profile services: {0}")]
    Invalid(&'static str),
    #[error("I/O error at {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("timed out")]
    Timeout,
}

/// What was written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrefetchedTextures {
    pub skin: Option<PathBuf>,
    pub slim: bool,
    pub cape: Option<PathBuf>,
}

impl PrefetchedTextures {
    pub fn is_empty(&self) -> bool {
        self.skin.is_none() && self.cape.is_none()
    }
}

/// Should the launcher fetch the textures for the agent? Only when the game itself cannot reach
/// the Mojang services (any policy but "Allow all").
pub fn needed(policy: &hermes_core::SandboxPolicy) -> bool {
    policy.network != hermes_core::sandbox::NetworkPolicy::AllowAll
}

#[derive(Deserialize)]
struct ProfileId {
    id: String,
}

#[derive(Deserialize)]
struct SessionProfile {
    #[serde(default)]
    properties: Vec<Property>,
}

#[derive(Deserialize)]
struct Property {
    name: String,
    value: String,
}

#[derive(Deserialize)]
struct TexturesProperty {
    #[serde(default)]
    textures: TextureSet,
}

#[derive(Deserialize, Default)]
struct TextureSet {
    #[serde(rename = "SKIN")]
    skin: Option<Texture>,
    #[serde(rename = "CAPE")]
    cape: Option<Texture>,
}

#[derive(Deserialize)]
struct Texture {
    url: String,
    #[serde(default)]
    metadata: Option<TextureMetadata>,
}

#[derive(Deserialize)]
struct TextureMetadata {
    #[serde(default)]
    model: Option<String>,
}

/// Fetches `credentials`' skin and cape into `dest` (emptied first, so a previous player's files
/// never remain). Offline accounts get the textures of the real player with that name, as the
/// agent does when it has network access.
pub async fn prefetch(
    http: &HttpClient,
    endpoints: &TextureEndpoints,
    credentials: &Credentials,
    dest: &Path,
) -> Result<PrefetchedTextures, TexturePrefetchError> {
    clear(dest)?;
    let small = bounded_client(http, MAX_JSON)?;
    let images = bounded_client(http, MAX_IMAGE)?;
    let name = &credentials.name;
    if !valid_name(name) {
        return Err(TexturePrefetchError::Invalid("player name"));
    }
    let id = if credentials.is_offline() {
        match small.get_json::<ProfileId>(&format!("{}{name}", endpoints.profile_by_name)).await {
            Ok(p) => normalize_id(&p.id).ok_or(TexturePrefetchError::Invalid("profile id"))?,
            // No such player (404, or 204 with an empty body on some API versions).
            Err(NetError::Status { status: 404 | 204, .. } | NetError::Decode { .. }) => {
                return Ok(PrefetchedTextures::default());
            }
            Err(e) => return Err(e.into()),
        }
    } else {
        credentials.uuid.simple().to_string()
    };
    let profile: SessionProfile = small.get_json(&format!("{}{id}", endpoints.session_profile)).await?;
    let Some(prop) = profile.properties.iter().find(|p| p.name == "textures") else {
        return Ok(PrefetchedTextures::default());
    };
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(prop.value.as_bytes())
        .map_err(|_| TexturePrefetchError::Invalid("textures property"))?;
    let set = serde_json::from_slice::<TexturesProperty>(&decoded)
        .map_err(|_| TexturePrefetchError::Invalid("textures property"))?
        .textures;

    let mut out = PrefetchedTextures::default();
    if let Some(skin) = set.skin
        && let Some(hash) = texture_hash(&skin.url)
    {
        let png = images.get_bytes(&format!("{}{hash}", endpoints.textures)).await?;
        if png_size(&png).is_some_and(|(w, h)| w == 64 && (h == 64 || h == 32)) {
            out.slim = skin.metadata.and_then(|m| m.model).is_some_and(|m| m == "slim");
            let path = dest.join(if out.slim { SKIN_SLIM } else { SKIN_CLASSIC });
            write(&path, &png)?;
            out.skin = Some(path);
        } else {
            tracing::warn!("ignoring a skin that is not a 64x64/64x32 PNG");
        }
    }
    if let Some(cape) = set.cape
        && let Some(hash) = texture_hash(&cape.url)
    {
        let png = images.get_bytes(&format!("{}{hash}", endpoints.textures)).await?;
        if png_size(&png).is_some_and(|(w, h)| (1..=1024).contains(&w) && (1..=1024).contains(&h)) {
            let path = dest.join(CAPE);
            write(&path, &png)?;
            out.cape = Some(path);
        } else {
            tracing::warn!("ignoring a cape that is not a plausible PNG");
        }
    }
    Ok(out)
}

/// [`prefetch`] bounded by [`TIMEOUT`].
pub async fn prefetch_with_timeout(
    http: &HttpClient,
    endpoints: &TextureEndpoints,
    credentials: &Credentials,
    dest: &Path,
) -> Result<PrefetchedTextures, TexturePrefetchError> {
    match tokio::time::timeout(TIMEOUT, prefetch(http, endpoints, credentials, dest)).await {
        Ok(r) => r,
        Err(_) => {
            let _ = clear(dest);
            Err(TexturePrefetchError::Timeout)
        }
    }
}

fn bounded_client(http: &HttpClient, limit: u64) -> Result<HttpClient, TexturePrefetchError> {
    let cfg = HttpClientConfig { max_body_bytes: limit, ..http.config().clone() };
    Ok(HttpClient::new(cfg)?)
}

/// Removes the previous launch's files and recreates the folder.
pub fn clear(dest: &Path) -> Result<(), TexturePrefetchError> {
    let io = |source| TexturePrefetchError::Io { path: dest.to_path_buf(), source };
    match std::fs::remove_dir_all(dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io(e)),
    }
    std::fs::create_dir_all(dest).map_err(io)
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), TexturePrefetchError> {
    std::fs::write(path, bytes).map_err(|source| TexturePrefetchError::Io { path: path.to_path_buf(), source })
}

/// Names the agent accepts (`Names.isValidName`): 1–16 of `[A-Za-z0-9_]`.
fn valid_name(name: &str) -> bool {
    (1..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// 32 hex digits (dashes allowed in the input), lower-case, no dashes.
fn normalize_id(id: &str) -> Option<String> {
    let s: String = id.chars().filter(|c| *c != '-').collect::<String>().to_ascii_lowercase();
    (s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())).then_some(s)
}

/// The `<hash>` of `http(s)://textures.minecraft.net/texture/<hash>` (1–128 hex digits).
fn texture_hash(url: &str) -> Option<&str> {
    let hash = TEXTURE_HOSTS.iter().find_map(|p| url.strip_prefix(*p))?;
    ((1..=128).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hash)
}

/// Width and height from a PNG's IHDR chunk (`None` if it is not a PNG).
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((w, h))
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    /// Minimal valid PNG (RGBA, stored deflate blocks) of `w`×`h`.
    pub(crate) fn png(w: u32, h: u32) -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut c = 0xFFFF_FFFFu32;
            for &b in data {
                c ^= u32::from(b);
                for _ in 0..8 {
                    c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                }
            }
            !c
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let mut body = kind.to_vec();
            body.extend_from_slice(data);
            out.extend_from_slice(&body);
            out.extend_from_slice(&crc32(&body).to_be_bytes());
        }
        let mut raw = Vec::new();
        for y in 0..h {
            raw.push(0); // filter: none
            for x in 0..w {
                raw.extend_from_slice(&[(x * 4) as u8, (y * 4) as u8, 0x80, 0xFF]);
            }
        }
        let mut z = vec![0x78, 0x01];
        let chunks: Vec<&[u8]> = raw.chunks(65_535).collect();
        for (i, c) in chunks.iter().enumerate() {
            z.push(u8::from(i + 1 == chunks.len()));
            z.extend_from_slice(&(c.len() as u16).to_le_bytes());
            z.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
            z.extend_from_slice(c);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &x in &raw {
            a = (a + u32::from(x)) % 65_521;
            b = (b + a) % 65_521;
        }
        z.extend_from_slice(&((b << 16) | a).to_be_bytes());
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    fn textures_value(skin_url: &str, slim: bool, cape_url: Option<&str>) -> String {
        let meta = if slim { r#","metadata":{"model":"slim"}"# } else { "" };
        let cape = cape_url.map(|u| format!(r#","CAPE":{{"url":"{u}"}}"#)).unwrap_or_default();
        let json = format!(r#"{{"profileName":"x","textures":{{"SKIN":{{"url":"{skin_url}"{meta}}}{cape}}}}}"#);
        base64::engine::general_purpose::STANDARD.encode(json)
    }

    async fn server(id: &str, value: &str) -> (MockServer, TextureEndpoints) {
        let s = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/profiles/minecraft/Notch"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(r#"{{"id":"{id}","name":"Notch"}}"#)))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/users/profiles/minecraft/Nobody"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/session/minecraft/profile/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"id":"{id}","name":"Notch","properties":[{{"name":"textures","value":"{value}"}}]}}"#
            )))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/texture/abc123"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(png(64, 64)))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/texture/cafe"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(png(64, 32)))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/texture/bad"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"not a png".to_vec()))
            .mount(&s)
            .await;
        let e = TextureEndpoints {
            profile_by_name: format!("{}/users/profiles/minecraft/", s.uri()),
            session_profile: format!("{}/session/minecraft/profile/", s.uri()),
            textures: format!("{}/texture/", s.uri()),
        };
        (s, e)
    }

    fn http() -> HttpClient {
        HttpClient::new(HttpClientConfig::default()).unwrap()
    }

    const ID: &str = "069a79f444e94726a5befca90e38aaf5";

    #[tokio::test]
    async fn offline_name_lookup_fetches_slim_skin_and_cape() {
        let value = textures_value(
            "http://textures.minecraft.net/texture/abc123",
            true,
            Some("https://textures.minecraft.net/texture/cafe"),
        );
        let (_s, e) = server(ID, &value).await;
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join(DIR_NAME);
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join(SKIN_CLASSIC), b"previous player").unwrap();
        let got = prefetch(&http(), &e, &Credentials::offline("Notch"), &dest).await.unwrap();
        assert!(got.slim);
        assert_eq!(got.skin.as_deref(), Some(dest.join(SKIN_SLIM).as_path()));
        assert_eq!(got.cape.as_deref(), Some(dest.join(CAPE).as_path()));
        assert_eq!(std::fs::read(dest.join(SKIN_SLIM)).unwrap(), png(64, 64));
        assert!(!dest.join(SKIN_CLASSIC).exists(), "files of a previous launch are removed");
    }

    #[tokio::test]
    async fn online_account_uses_its_profile_id() {
        let value = textures_value("https://textures.minecraft.net/texture/abc123", false, None);
        let (_s, e) = server(ID, &value).await;
        let mut c = Credentials::offline("SomeoneElse");
        c.user_type = crate::account::UserType::Msa;
        c.uuid = uuid::Uuid::parse_str(ID).unwrap();
        let d = tempfile::tempdir().unwrap();
        let got = prefetch(&http(), &e, &c, d.path()).await.unwrap();
        assert!(!got.slim);
        assert_eq!(got.skin.as_deref(), Some(d.path().join(SKIN_CLASSIC).as_path()));
        assert_eq!(got.cape, None);
    }

    #[tokio::test]
    async fn unknown_player_and_untrusted_answers_write_nothing() {
        let d = tempfile::tempdir().unwrap();
        // Unknown name.
        let (_s, e) = server(ID, &textures_value("https://textures.minecraft.net/texture/abc123", false, None)).await;
        assert!(prefetch(&http(), &e, &Credentials::offline("Nobody"), d.path()).await.unwrap().is_empty());
        // Texture URL on another host: refused, never fetched.
        let (_s, e) = server(ID, &textures_value("https://evil.example/texture/abc123", false, None)).await;
        assert!(prefetch(&http(), &e, &Credentials::offline("Notch"), d.path()).await.unwrap().is_empty());
        // Not a PNG.
        let (_s, e) = server(ID, &textures_value("https://textures.minecraft.net/texture/bad", false, None)).await;
        assert!(prefetch(&http(), &e, &Credentials::offline("Notch"), d.path()).await.unwrap().is_empty());
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
        // Invalid name: no request at all.
        assert!(prefetch(&http(), &e, &Credentials::offline("bad name"), d.path()).await.is_err());
    }

    /// A Java on `JAVA_HOME` or `PATH`, if any (the agent test is skipped without one).
    fn java() -> Option<PathBuf> {
        let exe = if cfg!(windows) { "java.exe" } else { "java" };
        let candidates = std::env::var_os("JAVA_HOME")
            .map(|h| PathBuf::from(h).join("bin").join(exe))
            .into_iter()
            .chain([PathBuf::from(exe)]);
        candidates
            .into_iter()
            .find(|j| std::process::Command::new(j).arg("-version").output().is_ok_and(|o| o.status.success()))
    }

    /// The real agent serves the launcher-provided files without any network request (the
    /// player's name matches; the folder path contains a comma).
    #[test]
    fn agent_serves_local_textures() {
        let Some(java) = java() else {
            eprintln!("no Java found; skipping");
            return;
        };
        let d = tempfile::tempdir().unwrap();
        let jar = d.path().join("agent.jar");
        std::fs::write(&jar, super::super::fixes::AGENT_JAR).unwrap();
        let empty = d.path().join("empty.zip");
        zip::ZipWriter::new(std::fs::File::create(&empty).unwrap()).finish().unwrap();
        let tex = d.path().join("te,x");
        std::fs::create_dir_all(&tex).unwrap();
        std::fs::write(tex.join(SKIN_SLIM), png(64, 64)).unwrap();
        std::fs::write(tex.join(CAPE), png(64, 32)).unwrap();
        let out = std::process::Command::new(java)
            .arg("-Djava.awt.headless=true")
            .arg(format!("-Dhermes.legacyfix.options=player=Notch,log=0,textures={}", tex.display()))
            .arg("-cp")
            .arg(&jar)
            .arg("dev.hermesclient.legacyfix.SelfTest")
            .arg(&empty)
            .arg("notch")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stdout.contains("skin notch: status 200, image 64x32"), "{stdout}{stderr}");
        assert!(stdout.contains("cape notch: status 200, image 64x32"), "{stdout}");
    }

    #[test]
    fn validation_helpers() {
        assert_eq!(texture_hash("https://textures.minecraft.net/texture/0aF9"), Some("0aF9"));
        assert_eq!(texture_hash("http://textures.minecraft.net/texture/0aF9"), Some("0aF9"));
        assert_eq!(texture_hash("https://textures.minecraft.net/texture/../x"), None);
        assert_eq!(texture_hash("https://textures.minecraft.net.evil/texture/ab"), None);
        assert_eq!(texture_hash("https://textures.minecraft.net/texture/"), None);
        assert_eq!(normalize_id("069A79F4-44E9-4726-A5BE-FCA90E38AAF5").as_deref(), Some(ID));
        assert_eq!(normalize_id("../../etc"), None);
        assert_eq!(png_size(&png(64, 32)), Some((64, 32)));
        assert_eq!(png_size(b"GIF89a....................."), None);
        assert!(valid_name("Steve_1") && !valid_name("") && !valid_name("a,b") && !valid_name("x".repeat(17).as_str()));
        use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
        let mut p = SandboxPolicy::for_profile(SandboxProfile::Strict);
        assert!(needed(&p));
        p.network = NetworkPolicy::Blocked;
        assert!(needed(&p));
        assert!(!needed(&SandboxPolicy::for_profile(SandboxProfile::Balanced)));
    }
}
