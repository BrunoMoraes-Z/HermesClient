//! Transport policy (TLS only, plain text only to localhost when allowed) and the rustls
//! configuration of the console websocket.

use std::sync::{Arc, OnceLock};

use url::Url;

use super::PanelError;
use crate::scope::is_loopback_host;

/// Checks the scheme of `url` (`https`/`wss`, or `http`/`ws` to loopback when allowed).
pub(crate) fn check_transport(url: &Url, allow_insecure_localhost: bool) -> Result<(), PanelError> {
    let host = url.host_str().ok_or(PanelError::InvalidUrl("missing host"))?;
    match url.scheme() {
        "https" | "wss" => Ok(()),
        "http" | "ws" if allow_insecure_localhost && is_loopback_host(host) => Ok(()),
        "http" | "ws" => Err(PanelError::InsecureTransport { host: host.to_owned() }),
        _ => Err(PanelError::InvalidUrl("unsupported scheme")),
    }
}

/// Parses a URL handed out by the panel (signed URL, websocket) and applies the policy.
pub(crate) fn parse_remote_url(raw: &str, allow_insecure_localhost: bool) -> Result<Url, PanelError> {
    let url = Url::parse(raw).map_err(|_| PanelError::Decode("invalid URL in response".into()))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(PanelError::Decode("URL with credentials in response".into()));
    }
    check_transport(&url, allow_insecure_localhost)?;
    Ok(url)
}

/// Rustls client configuration (ring provider + Mozilla roots, like `reqwest`'s `rustls-tls`).
pub(crate) fn tls_config() -> Result<Arc<rustls::ClientConfig>, PanelError> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    if let Some(c) = CONFIG.get() {
        return Ok(c.clone());
    }
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // The workspace builds rustls with `ring` only (as `reqwest`'s `rustls-tls` does); the
    // post-quantum `aws-lc-rs` provider would need a C/CMake toolchain.
    #[allow(deprecated)]
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| PanelError::Websocket(format!("TLS setup failed: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(CONFIG.get_or_init(|| Arc::new(cfg)).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_policy() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert!(check_transport(&u("https://panel.example.com"), false).is_ok());
        assert!(check_transport(&u("wss://node.example.com:8080/api/servers/x/ws"), false).is_ok());
        assert!(matches!(
            check_transport(&u("http://panel.example.com"), true),
            Err(PanelError::InsecureTransport { .. })
        ));
        assert!(matches!(
            check_transport(&u("http://127.0.0.1:8080"), false),
            Err(PanelError::InsecureTransport { .. })
        ));
        assert!(check_transport(&u("http://127.0.0.1:8080"), true).is_ok());
        assert!(check_transport(&u("ws://localhost:8080"), true).is_ok());
        assert!(matches!(check_transport(&u("ftp://localhost"), true), Err(PanelError::InvalidUrl(_))));
        assert!(parse_remote_url("https://user:pw@node.example.com/x", false).is_err());
    }
}
