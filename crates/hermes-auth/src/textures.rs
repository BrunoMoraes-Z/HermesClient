//! Skin and cape textures from `textures.minecraft.net` (docs/03 §2.3): download through
//! `hermes-net`, validation of the untrusted PNG, permanent on-disk cache.
//!
//! Texture URLs are content-addressed (`/texture/<hash>`), so a cached file never needs
//! revalidation. Only the hash is taken from the URL; requests always go to the configured origin,
//! so a profile cannot make the launcher fetch arbitrary hosts.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use hermes_net::HttpClient;
use hermes_store::DataDirs;
use image::{ImageFormat, ImageReader, Limits};

use crate::error::{AuthError, Result};

/// Official texture server.
pub const TEXTURES_ORIGIN: &str = "https://textures.minecraft.net";
/// Host accepted in texture URLs.
const TEXTURES_HOST: &str = "textures.minecraft.net";
/// Largest texture file accepted (real skins and capes are a few KB).
pub const MAX_TEXTURE_BYTES: usize = 256 * 1024;
/// Largest cape side (HD capes are multiples of 64×32).
const MAX_CAPE_WIDTH: u32 = 512;

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// What a texture is used for (decides the accepted dimensions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureKind {
    /// 64×64, or legacy 64×32.
    Skin,
    /// 64×32 and multiples up to 512×256, or the old 22×17 layout.
    Cape,
}

fn invalid(reason: impl Into<String>) -> AuthError {
    AuthError::InvalidTexture(reason.into())
}

/// The content hash of a `http(s)://textures.minecraft.net/texture/<hash>` URL (lowercase hex).
pub fn texture_hash(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str() != Some(TEXTURES_HOST) || url.query().is_some() {
        return None;
    }
    let hash = url.path().strip_prefix("/texture/")?;
    let ok = (16..=128).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| hash.to_ascii_lowercase())
}

/// Whether `width`×`height` is a valid size for `kind`.
pub fn texture_dimensions_ok(kind: TextureKind, width: u32, height: u32) -> bool {
    match kind {
        TextureKind::Skin => matches!((width, height), (64, 64) | (64, 32)),
        TextureKind::Cape => {
            (width, height) == (22, 17)
                || (width.is_multiple_of(64) && height * 2 == width && (64..=MAX_CAPE_WIDTH).contains(&width))
        }
    }
}

/// Validates an untrusted texture PNG: size, signature, dimensions for `kind`, and a full decode
/// under memory limits. Returns the dimensions.
pub fn validate_texture_png(bytes: &[u8], kind: TextureKind) -> Result<(u32, u32)> {
    if bytes.len() > MAX_TEXTURE_BYTES {
        return Err(invalid(format!("{} bytes, max {MAX_TEXTURE_BYTES}", bytes.len())));
    }
    if bytes.len() < 8 || &bytes[..8] != PNG_SIGNATURE {
        return Err(invalid("not a PNG file"));
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let (width, height) = reader.into_dimensions().map_err(|e| invalid(format!("corrupt PNG ({e})")))?;
    if !texture_dimensions_ok(kind, width, height) {
        return Err(invalid(format!("unexpected size {width}x{height} for {kind:?}")));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_CAPE_WIDTH);
    limits.max_image_height = Some(MAX_CAPE_WIDTH);
    limits.max_alloc = Some(4 * 1024 * 1024);
    reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    reader.limits(limits);
    reader.decode().map_err(|e| invalid(format!("corrupt PNG ({e})")))?;
    Ok((width, height))
}

/// Downloads and caches skin/cape textures (`<cache>/textures/<hash>.png`).
#[derive(Debug, Clone)]
pub struct TextureCache {
    http: HttpClient,
    dir: PathBuf,
    origin: String,
}

impl TextureCache {
    pub fn new(http: HttpClient, dir: impl Into<PathBuf>) -> Self {
        Self { http, dir: dir.into(), origin: TEXTURES_ORIGIN.to_owned() }
    }

    /// Cache under `<cache>/textures`.
    pub fn for_dirs(http: HttpClient, dirs: &DataDirs) -> Self {
        Self::new(http, dirs.cache.join("textures"))
    }

    /// Fetches from another origin instead of [`TEXTURES_ORIGIN`] (tests with a fake server).
    pub fn with_origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = origin.into().trim_end_matches('/').to_owned();
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path_for(&self, hash: &str) -> PathBuf {
        self.dir.join(format!("{hash}.png"))
    }

    /// The PNG of a texture URL from a Minecraft profile: from the cache when present and valid,
    /// otherwise downloaded, validated and cached.
    pub async fn fetch(&self, url: &str, kind: TextureKind) -> Result<Vec<u8>> {
        let hash = texture_hash(url).ok_or_else(|| invalid("not a textures.minecraft.net URL"))?;
        let path = self.path_for(&hash);
        if let Ok(bytes) = tokio::fs::read(&path).await {
            if validate_texture_png(&bytes, kind).is_ok() {
                return Ok(bytes);
            }
            tracing::debug!(path = %path.display(), "discarding invalid cached texture");
        }
        let bytes = self.http.get_bytes(&format!("{}/texture/{hash}", self.origin)).await?;
        validate_texture_png(&bytes, kind)?;
        let to_write = bytes.clone();
        let written = tokio::task::spawn_blocking(move || hermes_store::write_atomic(&path, &to_write)).await;
        if !matches!(written, Ok(Ok(()))) {
            tracing::warn!(hash, "could not cache a texture");
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, Rgba, RgbaImage};

    pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
        let img = RgbaImage::from_pixel(width, height, Rgba([10, 20, 30, 255]));
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(img.as_raw(), width, height, image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    const HASH: &str = "1a4af718455d4aab528e7a61f86fa25e6a369d1768dcb13f7df319a713eb810b";

    #[test]
    fn hash_only_from_the_texture_server() {
        assert_eq!(texture_hash(&format!("http://textures.minecraft.net/texture/{HASH}")).as_deref(), Some(HASH));
        assert_eq!(
            texture_hash(&format!("https://textures.minecraft.net/texture/{}", HASH.to_uppercase())).as_deref(),
            Some(HASH)
        );
        assert!(texture_hash(&format!("https://evil.example/texture/{HASH}")).is_none());
        assert!(texture_hash(&format!("https://textures.minecraft.net.evil.example/texture/{HASH}")).is_none());
        assert!(texture_hash("https://textures.minecraft.net/texture/../../etc/passwd").is_none());
        assert!(texture_hash("https://textures.minecraft.net/texture/abc").is_none());
        assert!(texture_hash(&format!("file:///texture/{HASH}")).is_none());
        assert!(texture_hash(&format!("https://textures.minecraft.net/texture/{HASH}?x=1")).is_none());
    }

    #[test]
    fn validates_skin_and_cape_sizes() {
        assert_eq!(validate_texture_png(&png(64, 64), TextureKind::Skin).unwrap(), (64, 64));
        assert_eq!(validate_texture_png(&png(64, 32), TextureKind::Skin).unwrap(), (64, 32));
        assert!(validate_texture_png(&png(128, 128), TextureKind::Skin).is_err());
        assert_eq!(validate_texture_png(&png(64, 32), TextureKind::Cape).unwrap(), (64, 32));
        assert_eq!(validate_texture_png(&png(128, 64), TextureKind::Cape).unwrap(), (128, 64));
        assert_eq!(validate_texture_png(&png(22, 17), TextureKind::Cape).unwrap(), (22, 17));
        assert!(validate_texture_png(&png(64, 64), TextureKind::Cape).is_err());
        assert!(validate_texture_png(&png(1024, 512), TextureKind::Cape).is_err());
        assert!(validate_texture_png(b"GIF89a", TextureKind::Cape).is_err());
        let mut truncated = png(64, 32);
        truncated.truncate(truncated.len() - 20);
        assert!(validate_texture_png(&truncated, TextureKind::Cape).is_err());
        assert!(validate_texture_png(&vec![0; MAX_TEXTURE_BYTES + 1], TextureKind::Skin).is_err());
    }

    #[tokio::test]
    async fn downloads_validates_and_caches() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/texture/{HASH}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(png(64, 32)))
            .expect(1)
            .mount(&server)
            .await;
        let bad = "ab".repeat(32);
        Mock::given(method("GET"))
            .and(path(format!("/texture/{bad}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(png(64, 64)))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        let cache = TextureCache::new(http, tmp.path().join("textures")).with_origin(server.uri());
        let url = format!("http://textures.minecraft.net/texture/{HASH}");

        let first = cache.fetch(&url, TextureKind::Cape).await.unwrap();
        assert_eq!(first, png(64, 32));
        assert!(tmp.path().join("textures").join(format!("{HASH}.png")).is_file());
        // Second call is served from disk (the mock expects exactly one request).
        assert_eq!(cache.fetch(&url, TextureKind::Cape).await.unwrap(), first);

        // A 64×64 image is not a cape: rejected and not cached.
        let bad_url = format!("https://textures.minecraft.net/texture/{bad}");
        assert!(matches!(cache.fetch(&bad_url, TextureKind::Cape).await, Err(AuthError::InvalidTexture(_))));
        assert!(!tmp.path().join("textures").join(format!("{bad}.png")).exists());
        // Foreign hosts are never contacted.
        assert!(matches!(
            cache.fetch(&format!("https://example.com/texture/{HASH}"), TextureKind::Cape).await,
            Err(AuthError::InvalidTexture(_))
        ));
    }

    #[tokio::test]
    async fn corrupt_cache_entry_is_replaced() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(png(64, 64)))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(format!("{HASH}.png")), b"garbage").unwrap();
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        let cache = TextureCache::new(http, tmp.path()).with_origin(server.uri());
        let url = format!("https://textures.minecraft.net/texture/{HASH}");
        assert_eq!(cache.fetch(&url, TextureKind::Skin).await.unwrap(), png(64, 64));
        assert_eq!(std::fs::read(tmp.path().join(format!("{HASH}.png"))).unwrap(), png(64, 64));
    }
}
