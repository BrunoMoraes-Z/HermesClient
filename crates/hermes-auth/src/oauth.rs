//! Microsoft OAuth 2.0 (`consumers` tenant): authorization code + PKCE with a loopback
//! redirect, device code, and refresh (docs/03 §1.3).
//!
//! The refresh token never leaves this crate: [`MsaGrant`] is opaque and its `Debug` is masked.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hermes_core::{Locale, SecretString};
use hermes_net::{HttpClient, NetError};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

use crate::config::AuthConfig;
use crate::error::{AuthError, Result};
use crate::l10n;

/// Result of a successful OAuth login/refresh. Opaque outside this crate.
pub struct MsaGrant {
    pub(crate) access_token: SecretString,
    pub(crate) refresh_token: Option<SecretString>,
}

impl std::fmt::Debug for MsaGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MsaGrant")
            .field("access_token", &self.access_token)
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| SecretString::MASK))
            .finish()
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: SecretString,
    #[serde(default)]
    refresh_token: Option<SecretString>,
}

impl From<TokenResponse> for MsaGrant {
    fn from(t: TokenResponse) -> Self {
        Self { access_token: t.access_token, refresh_token: t.refresh_token.filter(|r| !r.is_empty()) }
    }
}

#[derive(Deserialize)]
struct OAuthErrorBody {
    error: String,
    #[serde(default)]
    error_description: Option<String>,
}

/// Structured OAuth error (`{"error": "...", "error_description": "..."}`).
enum OAuthFailure {
    Code { code: String, description: String },
    Other(AuthError),
}

fn classify(e: NetError) -> OAuthFailure {
    if let NetError::Status { body, .. } = &e
        && let Ok(b) = serde_json::from_str::<OAuthErrorBody>(body)
    {
        let mut description = b.error_description.unwrap_or_default();
        if let Some((i, _)) = description.char_indices().nth(300) {
            description.truncate(i);
        }
        return OAuthFailure::Code { code: b.error, description };
    }
    OAuthFailure::Other(AuthError::Net(e))
}

fn oauth_error(e: NetError) -> AuthError {
    match classify(e) {
        OAuthFailure::Code { code, description } => match code.as_str() {
            "invalid_grant" | "interaction_required" => AuthError::ReloginRequired,
            "access_denied" | "authorization_declined" => AuthError::AccessDenied,
            "expired_token" => AuthError::DeviceCodeExpired,
            _ => AuthError::OAuth { code, description },
        },
        OAuthFailure::Other(e) => e,
    }
}

pub(crate) fn random_token(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|_| AuthError::Random)?;
    Ok(URL_SAFE_NO_PAD.encode(&buf))
}

/// `BASE64URL(SHA256(verifier))` (RFC 7636, S256 method).
pub(crate) fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Context shared by the flows.
#[derive(Clone)]
pub(crate) struct OAuthCtx {
    pub http: HttpClient,
    pub cfg: Arc<AuthConfig>,
}

impl OAuthCtx {
    /// Exchanges a refresh token for a new pair (the refresh token **rotates**).
    pub(crate) async fn refresh(&self, refresh_token: &SecretString) -> Result<MsaGrant> {
        let client_id = self.cfg.require_client_id()?;
        let form = [
            ("client_id", client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.expose()),
            ("scope", self.cfg.scope.as_str()),
        ];
        let resp: TokenResponse =
            self.http.post_form(&self.cfg.endpoints.token_url(), &form).await.map_err(oauth_error)?;
        Ok(resp.into())
    }

    /// Prepares the browser login: binds the loopback server and builds the authorize URL.
    pub(crate) async fn begin_browser(&self, locale: Locale) -> Result<BrowserLogin> {
        let client_id = self.cfg.require_client_id()?.to_owned();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(AuthError::Loopback)?;
        let port = listener.local_addr().map_err(AuthError::Loopback)?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}");
        let verifier = random_token(48)?; // 64 characters
        let state = random_token(24)?;
        let challenge = pkce_challenge(&verifier);
        let url = url::Url::parse_with_params(
            &self.cfg.endpoints.authorize_url(),
            &[
                ("client_id", client_id.as_str()),
                ("response_type", "code"),
                ("redirect_uri", redirect_uri.as_str()),
                ("scope", self.cfg.scope.as_str()),
                ("code_challenge", challenge.as_str()),
                ("code_challenge_method", "S256"),
                ("state", state.as_str()),
                ("prompt", "select_account"),
            ],
        )
        .map_err(|e| AuthError::InvalidResponse(format!("invalid authorize URL: {e}")))?;
        Ok(BrowserLogin {
            url: url.into(),
            redirect_uri,
            verifier: SecretString::new(verifier),
            state,
            listener,
            locale,
            ctx: self.clone(),
        })
    }

    pub(crate) async fn begin_device(&self) -> Result<DeviceLogin> {
        let client_id = self.cfg.require_client_id()?;
        #[derive(Deserialize)]
        struct DeviceCodeResponse {
            device_code: SecretString,
            user_code: String,
            verification_uri: String,
            expires_in: u64,
            #[serde(default)]
            interval: Option<u64>,
            #[serde(default)]
            message: Option<String>,
        }
        let resp: DeviceCodeResponse = self
            .http
            .post_form(
                &self.cfg.endpoints.device_code_url(),
                &[("client_id", client_id), ("scope", self.cfg.scope.as_str())],
            )
            .await
            .map_err(oauth_error)?;
        if !resp.verification_uri.starts_with("https://") && !resp.verification_uri.starts_with("http://") {
            return Err(AuthError::InvalidResponse("invalid verification_uri".into()));
        }
        Ok(DeviceLogin {
            user_code: resp.user_code,
            verification_uri: resp.verification_uri,
            message: resp.message,
            expires_in: Duration::from_secs(resp.expires_in.min(3600)),
            interval: Duration::from_secs(resp.interval.unwrap_or(5).min(60)),
            device_code: resp.device_code,
            ctx: self.clone(),
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Authorization code + PKCE with loopback
// ---------------------------------------------------------------------------------------------

/// System-browser login. The app opens [`BrowserLogin::authorize_url`] and then awaits
/// [`BrowserLogin::wait`] (usually through `AccountManager::login_with_browser`).
pub struct BrowserLogin {
    url: String,
    redirect_uri: String,
    verifier: SecretString,
    state: String,
    listener: TcpListener,
    locale: Locale,
    ctx: OAuthCtx,
}

impl std::fmt::Debug for BrowserLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserLogin").field("redirect_uri", &self.redirect_uri).finish_non_exhaustive()
    }
}

impl BrowserLogin {
    /// URL to open in the system browser.
    pub fn authorize_url(&self) -> &str {
        &self.url
    }

    /// `http://127.0.0.1:<port>` used as redirect URI.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Waits for the browser redirect (up to `loopback_timeout`), validates `state` and
    /// exchanges the code.
    pub async fn wait(self, cancel: CancellationToken) -> Result<MsaGrant> {
        let timeout = self.ctx.cfg.loopback_timeout;
        let code = tokio::select! {
            _ = cancel.cancelled() => return Err(AuthError::Cancelled),
            _ = tokio::time::sleep(timeout) => return Err(AuthError::LoginTimeout),
            r = accept_callback(&self.listener, &self.state, self.locale) => r?,
        };
        drop(self.listener);
        let client_id = self.ctx.cfg.require_client_id()?;
        let form = [
            ("client_id", client_id),
            ("grant_type", "authorization_code"),
            ("code", code.expose()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("code_verifier", self.verifier.expose()),
            ("scope", self.ctx.cfg.scope.as_str()),
        ];
        let token_url = self.ctx.cfg.endpoints.token_url();
        let exchange = self.ctx.http.post_form::<TokenResponse>(&token_url, &form);
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(AuthError::Cancelled),
            r = exchange => r.map_err(oauth_error)?,
        };
        Ok(resp.into())
    }
}

const MAX_REQUEST_BYTES: usize = 8 * 1024;

enum Callback {
    Code(SecretString),
    Failed(AuthError),
    /// Not the expected redirect (favicon, wrong `state`...): ignored.
    Ignore,
}

async fn accept_callback(listener: &TcpListener, expected_state: &str, locale: Locale) -> Result<SecretString> {
    let t = |id| l10n::text(locale, id);
    loop {
        let (mut stream, _) = listener.accept().await.map_err(AuthError::Loopback)?;
        let outcome = match tokio::time::timeout(Duration::from_secs(10), read_request(&mut stream)).await {
            Ok(Ok(target)) => parse_callback(&target, expected_state),
            _ => {
                let _ =
                    respond(&mut stream, "400 Bad Request", &page(locale, false, t("auth-loopback-bad-request"))).await;
                continue;
            }
        };
        match outcome {
            Callback::Code(code) => {
                let _ = respond(&mut stream, "200 OK", &page(locale, true, t("auth-loopback-success-body"))).await;
                return Ok(code);
            }
            Callback::Failed(err) => {
                let _ = respond(&mut stream, "200 OK", &page(locale, false, t("auth-loopback-failure-body"))).await;
                return Err(err);
            }
            Callback::Ignore => {
                let _ = respond(&mut stream, "404 Not Found", &page(locale, false, t("auth-loopback-not-found"))).await;
            }
        }
    }
}

/// Reads the request line and returns its target (`/path?query`). Only `GET` is accepted.
async fn read_request(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > MAX_REQUEST_BYTES {
            return Err(std::io::Error::other("request too large"));
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let line = text.lines().next().unwrap_or_default();
    let mut parts = line.split(' ');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("GET"), Some(target), Some(v)) if target.starts_with('/') && v.starts_with("HTTP/1.") => {
            Ok(target.to_owned())
        }
        _ => Err(std::io::Error::other("unsupported request")),
    }
}

fn parse_callback(target: &str, expected_state: &str) -> Callback {
    let Ok(url) = url::Url::parse(&format!("http://127.0.0.1{target}")) else {
        return Callback::Ignore;
    };
    if url.path() != "/" {
        return Callback::Ignore;
    }
    let (mut code, mut state, mut error, mut description) = (None, None, None, None);
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            "error_description" => description = Some(v.into_owned()),
            _ => {}
        }
    }
    // Without the right `state` the request may come from any page open in the browser
    // (CSRF): ignore it without aborting the login in progress.
    if state.as_deref() != Some(expected_state) {
        return Callback::Ignore;
    }
    if let Some(error) = error {
        return Callback::Failed(match error.as_str() {
            "access_denied" => AuthError::AccessDenied,
            _ => AuthError::OAuth { code: error, description: description.unwrap_or_default() },
        });
    }
    match code {
        Some(c) if !c.is_empty() && c.len() <= 4096 => Callback::Code(SecretString::new(c)),
        _ => Callback::Ignore,
    }
}

async fn respond(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Minimal HTML page for the loopback response, text from the crate's Fluent resources.
fn page(locale: Locale, ok: bool, body: &str) -> String {
    let (heading_id, color) =
        if ok { ("auth-loopback-success-heading", "#3fb950") } else { ("auth-loopback-failure-heading", "#f85149") };
    let title = escape(l10n::text(locale, "auth-loopback-page-title"));
    let heading = escape(l10n::text(locale, heading_id));
    let body = escape(body);
    format!(
        "<!DOCTYPE html><html lang=\"{lang}\"><head><meta charset=\"utf-8\"><title>{title} — {heading}</title>\
         <style>body{{font-family:system-ui,sans-serif;background:#0d1117;color:#e6edf3;display:flex;\
         align-items:center;justify-content:center;height:100vh;margin:0}}main{{text-align:center;max-width:32rem}}\
         h1{{color:{color}}}</style></head><body><main><h1>{heading}</h1><p>{body}</p></main></body></html>",
        lang = locale.tag()
    )
}

// ---------------------------------------------------------------------------------------------
// Device code
// ---------------------------------------------------------------------------------------------

/// "Sign in on another device": the UI shows `user_code` and `verification_uri`.
pub struct DeviceLogin {
    pub user_code: String,
    pub verification_uri: String,
    /// Ready-made message from Microsoft (language chosen by Microsoft).
    pub message: Option<String>,
    pub expires_in: Duration,
    pub interval: Duration,
    device_code: SecretString,
    ctx: OAuthCtx,
}

impl std::fmt::Debug for DeviceLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceLogin")
            .field("user_code", &self.user_code)
            .field("verification_uri", &self.verification_uri)
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish_non_exhaustive()
    }
}

impl DeviceLogin {
    /// Polls the token endpoint every `interval` until the user finishes, declines, or the
    /// code expires.
    pub async fn wait(self, cancel: CancellationToken) -> Result<MsaGrant> {
        let client_id = self.ctx.cfg.require_client_id()?.to_owned();
        let timing = self.ctx.cfg.device.clone();
        let deadline = tokio::time::Instant::now() + self.expires_in;
        let mut interval = self.interval.max(timing.min_interval);
        let url = self.ctx.cfg.endpoints.token_url();
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Err(AuthError::Cancelled),
                _ = tokio::time::sleep(interval) => {}
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(AuthError::DeviceCodeExpired);
            }
            let form = [
                ("client_id", client_id.as_str()),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", self.device_code.expose()),
            ];
            let poll = self.ctx.http.post_form::<TokenResponse>(&url, &form);
            let result = tokio::select! {
                _ = cancel.cancelled() => return Err(AuthError::Cancelled),
                r = poll => r,
            };
            match result {
                Ok(resp) => return Ok(resp.into()),
                Err(e) => match classify(e) {
                    OAuthFailure::Code { code, description } => match code.as_str() {
                        "authorization_pending" => {}
                        "slow_down" => interval += timing.slow_down_step,
                        "expired_token" | "code_expired" => return Err(AuthError::DeviceCodeExpired),
                        "authorization_declined" | "access_denied" => return Err(AuthError::AccessDenied),
                        _ => return Err(AuthError::OAuth { code, description }),
                    },
                    OAuthFailure::Other(AuthError::Net(n)) if n.is_transient() => {
                        tracing::debug!("transient failure while polling device code; retrying");
                    }
                    OAuthFailure::Other(e) => return Err(e),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_rfc7636_vector() {
        // RFC 7636, appendix B.
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn callback_parsing() {
        assert!(matches!(parse_callback("/?code=abc&state=s1", "s1"), Callback::Code(c) if c.expose() == "abc"));
        assert!(matches!(parse_callback("/?code=abc&state=bad", "s1"), Callback::Ignore));
        assert!(matches!(parse_callback("/favicon.ico", "s1"), Callback::Ignore));
        assert!(matches!(
            parse_callback("/?error=access_denied&state=s1", "s1"),
            Callback::Failed(AuthError::AccessDenied)
        ));
    }

    #[test]
    fn loopback_page_is_localized() {
        let pt = page(Locale::PtBr, true, l10n::text(Locale::PtBr, "auth-loopback-success-body"));
        assert!(pt.contains("lang=\"pt-BR\"") && pt.contains("Login concluído"));
        let en = page(Locale::EnUs, true, l10n::text(Locale::EnUs, "auth-loopback-success-body"));
        assert!(en.contains("lang=\"en-US\"") && en.contains("Login complete"));
    }

    #[test]
    fn grant_debug_is_masked() {
        let g = MsaGrant { access_token: SecretString::new("AT"), refresh_token: Some(SecretString::new("RT-secret")) };
        let s = format!("{g:?}");
        assert!(!s.contains("RT-secret") && !s.contains("AT\""));
    }
}
