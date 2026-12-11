//! Downloading a skin PNG from a URL the user pasted ("Import from URL" in the skin library).
//!
//! Everything about the response is untrusted: the body is read with a hard size cap, the whole
//! request has a deadline, and the bytes go through [`validate_skin_png`] before anyone stores them.
//! Failures are typed so the UI can explain what went wrong: the URL itself, the network, the site
//! refusing automated downloads (login walls, captchas, bot protection), or a page instead of an image.

use std::time::Duration;

use futures::StreamExt as _;
use hermes_core::{Localize, Message};
use hermes_net::HttpClient;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::error::{AuthError, SkinProblem};
use crate::skin::{MAX_SKIN_BYTES, SkinCheck, validate_skin_png};

/// Whole-request deadline (connect, redirects and body).
pub const SKIN_URL_TIMEOUT: Duration = Duration::from_secs(20);

/// Body cap while downloading. Larger than [`MAX_SKIN_BYTES`] so an oversized PNG is reported
/// with its real problem ("too large") instead of being cut off; anything past this is not a skin.
const MAX_DOWNLOAD_BYTES: usize = 256 * 1024;

/// A skin downloaded and validated.
#[derive(Debug, Clone)]
pub struct DownloadedSkin {
    pub bytes: Vec<u8>,
    pub check: SkinCheck,
    /// File name suggested by the URL's last path segment (`"skin"` when it has none), without
    /// extension and with unsafe characters replaced.
    pub suggested_name: String,
}

/// Why a skin URL could not be imported.
#[derive(Debug, thiserror::Error)]
pub enum SkinUrlError {
    #[error("not a valid URL")]
    InvalidUrl,
    #[error("only http:// and https:// URLs are supported")]
    UnsupportedScheme,
    #[error("{host} did not answer within {}s", SKIN_URL_TIMEOUT.as_secs())]
    Timeout { host: String },
    #[error("could not reach {host}: {detail}")]
    Unreachable { host: String, detail: String },
    #[error("{host} refused the download (HTTP {status}); it may require a login or a captcha")]
    Blocked { host: String, status: u16 },
    #[error("{host} has no file at this address (HTTP 404)")]
    NotFound { host: String },
    #[error("{host} responded with HTTP {status}")]
    Http { host: String, status: u16 },
    #[error("{host} returned a web page instead of an image")]
    WebPage { host: String },
    #[error("the file is larger than {MAX_DOWNLOAD_BYTES} bytes")]
    TooLarge,
    #[error("invalid skin: {0}")]
    InvalidSkin(SkinProblem),
    #[error("download cancelled")]
    Cancelled,
}

impl Localize for SkinUrlError {
    fn message(&self) -> Message {
        match self {
            Self::InvalidUrl => Message::new("auth-skin-url-invalid"),
            Self::UnsupportedScheme => Message::new("auth-skin-bad-url"),
            Self::Timeout { host } => Message::new("auth-skin-url-timeout")
                .arg("host", host.clone())
                .arg("seconds", SKIN_URL_TIMEOUT.as_secs()),
            Self::Unreachable { host, .. } => Message::new("auth-skin-url-unreachable").arg("host", host.clone()),
            Self::Blocked { host, status } => {
                Message::new("auth-skin-url-blocked").arg("host", host.clone()).arg("status", u32::from(*status))
            }
            Self::NotFound { host } => Message::new("auth-skin-url-not-found").arg("host", host.clone()),
            Self::Http { host, status } => {
                Message::new("auth-skin-url-http").arg("host", host.clone()).arg("status", u32::from(*status))
            }
            Self::WebPage { host } => Message::new("auth-skin-url-web-page").arg("host", host.clone()),
            Self::TooLarge => Message::new("auth-skin-url-too-large").arg("max-kb", (MAX_SKIN_BYTES / 1024) as u64),
            Self::InvalidSkin(p) => AuthError::InvalidSkin(p.clone()).message(),
            Self::Cancelled => Message::new("auth-skin-url-cancelled"),
        }
    }
}

/// Parses what the user pasted: trims it, and assumes `https://` when no scheme is given
/// (`textures.minecraft.net/texture/...`).
pub fn parse_skin_url(raw: &str) -> Result<Url, SkinUrlError> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(char::is_whitespace) {
        return Err(SkinUrlError::InvalidUrl);
    }
    let url = match Url::parse(raw) {
        Ok(u) => u,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            Url::parse(&format!("https://{raw}")).map_err(|_| SkinUrlError::InvalidUrl)?
        }
        Err(_) => return Err(SkinUrlError::InvalidUrl),
    };
    match url.scheme() {
        "http" | "https" => {}
        _ => return Err(SkinUrlError::UnsupportedScheme),
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(SkinUrlError::InvalidUrl);
    }
    Ok(url)
}

/// File name (without extension) suggested by the URL's last path segment.
pub fn suggested_name(url: &Url) -> String {
    let last = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or_default();
    let decoded = percent_decode(last);
    let stem = decoded.rsplit_once('.').map_or(decoded.as_str(), |(s, _)| s);
    let clean: String =
        stem.chars().map(|c| if c.is_alphanumeric() || "-_ ".contains(c) { c } else { '_' }).take(48).collect();
    let clean = clean.trim().trim_matches('_').to_owned();
    if clean.is_empty() { "skin".to_owned() } else { clean }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

fn host_of(url: &Url) -> String {
    url.host_str().unwrap_or_default().to_owned()
}

/// Downloads and validates a skin from `raw` (as typed by the user).
pub async fn download_skin(
    http: &HttpClient,
    raw: &str,
    cancel: &CancellationToken,
) -> Result<DownloadedSkin, SkinUrlError> {
    download_skin_within(http, raw, cancel, SKIN_URL_TIMEOUT).await
}

async fn download_skin_within(
    http: &HttpClient,
    raw: &str,
    cancel: &CancellationToken,
    deadline: Duration,
) -> Result<DownloadedSkin, SkinUrlError> {
    let url = parse_skin_url(raw)?;
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(SkinUrlError::Cancelled),
        r = tokio::time::timeout(deadline, fetch(http, &url)) => match r {
            Ok(r) => r,
            Err(_) => Err(SkinUrlError::Timeout { host: host_of(&url) }),
        },
    }
}

async fn fetch(http: &HttpClient, url: &Url) -> Result<DownloadedSkin, SkinUrlError> {
    let host = host_of(url);
    http.throttle(url.as_str()).await;
    let resp = http
        .raw()
        .get(url.clone())
        .header(reqwest::header::ACCEPT, "image/png,image/*;q=0.8")
        .send()
        .await
        .map_err(|e| request_error(&host, &e))?;
    let status = resp.status().as_u16();
    // Where the redirects ended (a login wall is usually a redirect to another host).
    let final_host = host_of(resp.url());
    let headers = resp.headers().clone();
    let is_html = headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("text/html"));
    let challenged = headers.contains_key("cf-mitigated") || headers.contains_key("cf-chl-bypass");
    if !resp.status().is_success() {
        return Err(match status {
            404 | 410 => SkinUrlError::NotFound { host: final_host },
            401 | 403 | 429 => SkinUrlError::Blocked { host: final_host, status },
            503 if challenged || is_html => SkinUrlError::Blocked { host: final_host, status },
            _ => SkinUrlError::Http { host: final_host, status },
        });
    }
    if challenged {
        return Err(SkinUrlError::Blocked { host: final_host, status });
    }
    if resp.content_length().is_some_and(|l| l > MAX_DOWNLOAD_BYTES as u64) {
        return Err(SkinUrlError::TooLarge);
    }
    let mut body = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| request_error(&host, &e))?;
        if body.len() + chunk.len() > MAX_DOWNLOAD_BYTES {
            return Err(SkinUrlError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    if is_html || looks_like_markup(&body) {
        return Err(SkinUrlError::WebPage { host: final_host });
    }
    let check = validate_skin_png(&body).map_err(|e| match e {
        AuthError::InvalidSkin(p) => SkinUrlError::InvalidSkin(p),
        _ => SkinUrlError::InvalidSkin(SkinProblem::NotPng),
    })?;
    Ok(DownloadedSkin { bytes: body, check, suggested_name: suggested_name(url) })
}

fn request_error(host: &str, e: &reqwest::Error) -> SkinUrlError {
    if e.is_timeout() {
        SkinUrlError::Timeout { host: host.to_owned() }
    } else {
        SkinUrlError::Unreachable { host: host.to_owned(), detail: e.to_string() }
    }
}

/// HTML/XML served without a `text/html` content type (some CDNs and captcha pages).
fn looks_like_markup(body: &[u8]) -> bool {
    let start = body.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(body.len());
    let head = &body[start..body.len().min(start + 64)];
    let lower = head.to_ascii_lowercase();
    lower.starts_with(b"<!doctype")
        || lower.starts_with(b"<html")
        || lower.starts_with(b"<?xml")
        || lower.starts_with(b"<head")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_urls_and_assumes_https() {
        assert_eq!(parse_skin_url("  https://a.b/c.png ").unwrap().as_str(), "https://a.b/c.png");
        assert_eq!(parse_skin_url("textures.minecraft.net/texture/abc").unwrap().scheme(), "https");
        assert!(matches!(parse_skin_url(""), Err(SkinUrlError::InvalidUrl)));
        assert!(matches!(parse_skin_url("not a url"), Err(SkinUrlError::InvalidUrl)));
        assert!(matches!(parse_skin_url("ftp://a.b/c.png"), Err(SkinUrlError::UnsupportedScheme)));
        assert!(matches!(parse_skin_url("file:///C:/skin.png"), Err(SkinUrlError::UnsupportedScheme)));
    }

    #[test]
    fn suggests_a_safe_name() {
        let n = |s: &str| suggested_name(&Url::parse(s).unwrap());
        assert_eq!(n("https://x.y/skins/My%20Skin.png"), "My Skin");
        assert_eq!(n("https://x.y/texture/abc123"), "abc123");
        assert_eq!(n("https://x.y/"), "skin");
        assert_eq!(n("https://x.y/..%2F..%2Fevil.png"), "evil");
    }

    fn skin_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([10, 20, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    async fn get(server: &wiremock::MockServer, path: &str) -> Result<DownloadedSkin, SkinUrlError> {
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        let url = format!("{}{path}", server.uri());
        download_skin_within(&http, &url, &CancellationToken::new(), Duration::from_secs(2)).await
    }

    #[tokio::test]
    async fn downloads_and_validates_a_skin() {
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let png = skin_png();
        Mock::given(path("/skins/Hero.png"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(png.clone(), "image/png"))
            .mount(&server)
            .await;
        Mock::given(path("/blocked"))
            .respond_with(ResponseTemplate::new(403).set_body_raw("<html>captcha</html>", "text/html"))
            .mount(&server)
            .await;
        Mock::given(path("/challenge"))
            .respond_with(ResponseTemplate::new(503).insert_header("cf-mitigated", "challenge"))
            .mount(&server)
            .await;
        Mock::given(path("/page"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("<!doctype html><p>hi</p>", "text/html"))
            .mount(&server)
            .await;
        Mock::given(path("/sneaky"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("  <html>x</html>", "application/octet-stream"))
            .mount(&server)
            .await;
        Mock::given(path("/huge"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(vec![0u8; 300 * 1024], "image/png"))
            .mount(&server)
            .await;
        Mock::given(path("/notskin"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(b"GIF89a....".to_vec(), "image/gif"))
            .mount(&server)
            .await;
        Mock::given(path("/slow"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)).set_body_raw(png, "image/png"))
            .mount(&server)
            .await;

        let ok = get(&server, "/skins/Hero.png").await.unwrap();
        assert_eq!(ok.suggested_name, "Hero");
        assert_eq!((ok.check.width, ok.check.height), (64, 64));
        assert!(matches!(get(&server, "/missing").await, Err(SkinUrlError::NotFound { .. })));
        assert!(matches!(get(&server, "/blocked").await, Err(SkinUrlError::Blocked { status: 403, .. })));
        assert!(matches!(get(&server, "/challenge").await, Err(SkinUrlError::Blocked { status: 503, .. })));
        assert!(matches!(get(&server, "/page").await, Err(SkinUrlError::WebPage { .. })));
        assert!(matches!(get(&server, "/sneaky").await, Err(SkinUrlError::WebPage { .. })));
        assert!(matches!(get(&server, "/huge").await, Err(SkinUrlError::TooLarge)));
        assert!(matches!(get(&server, "/notskin").await, Err(SkinUrlError::InvalidSkin(_))));
        assert!(matches!(get(&server, "/slow").await, Err(SkinUrlError::Timeout { .. })));
    }

    #[tokio::test]
    async fn unreachable_host_and_cancel() {
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        // Port 9 on localhost: nothing listens there.
        let r =
            download_skin_within(&http, "http://127.0.0.1:9/s.png", &CancellationToken::new(), Duration::from_secs(5))
                .await;
        assert!(matches!(r, Err(SkinUrlError::Unreachable { .. } | SkinUrlError::Timeout { .. })), "{r:?}");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let r = download_skin_within(&http, "http://127.0.0.1:9/s.png", &cancel, Duration::from_secs(5)).await;
        assert!(matches!(r, Err(SkinUrlError::Cancelled)));
    }

    #[test]
    fn detects_markup() {
        assert!(looks_like_markup(b"\n  <!DOCTYPE html><html>"));
        assert!(looks_like_markup(b"<html lang=en>"));
        assert!(!looks_like_markup(b"\x89PNG\r\n\x1a\n"));
    }
}
