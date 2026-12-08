//! Account module configuration.
//!
//! The Entra ID application `client_id` is **never** embedded in the code: it comes from
//! build/runtime configuration (`HERMES_MSA_CLIENT_ID`). Without it Microsoft login is
//! unavailable and only offline accounts (if the policy allows) work.

use std::time::Duration;

use crate::AuthError;

/// Environment variable holding the Entra ID application client ID (approved by Mojang).
pub const CLIENT_ID_ENV: &str = "HERMES_MSA_CLIENT_ID";

/// Default OAuth scopes requested from Microsoft (apps registered for the `consumers` tenant).
pub const MSA_SCOPE: &str = "XboxLive.signin offline_access";

/// Environment variable that overrides the OAuth scopes. Some app registrations require the
/// `XboxLive.SignIn XboxLive.offline_access` form instead of the default.
pub const SCOPE_ENV: &str = "HERMES_MSA_SCOPE";

/// Service base URLs. Configurable so tests can point at a fake server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    /// OAuth base of the `consumers` tenant (no trailing slash).
    /// Default: `https://login.microsoftonline.com/consumers/oauth2/v2.0`.
    pub oauth_base: String,
    /// `https://user.auth.xboxlive.com/user/authenticate`.
    pub xbl_authenticate: String,
    /// `https://xsts.auth.xboxlive.com/xsts/authorize`.
    pub xsts_authorize: String,
    /// Base of `api.minecraftservices.com` (no trailing slash).
    pub minecraft_services: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            oauth_base: "https://login.microsoftonline.com/consumers/oauth2/v2.0".into(),
            xbl_authenticate: "https://user.auth.xboxlive.com/user/authenticate".into(),
            xsts_authorize: "https://xsts.auth.xboxlive.com/xsts/authorize".into(),
            minecraft_services: "https://api.minecraftservices.com".into(),
        }
    }
}

impl Endpoints {
    /// Every service under a single base (fake server in tests).
    pub fn local(base: &str) -> Self {
        let base = base.trim_end_matches('/');
        Self {
            oauth_base: format!("{base}/consumers/oauth2/v2.0"),
            xbl_authenticate: format!("{base}/user/authenticate"),
            xsts_authorize: format!("{base}/xsts/authorize"),
            minecraft_services: base.to_owned(),
        }
    }

    pub(crate) fn authorize_url(&self) -> String {
        format!("{}/authorize", self.oauth_base)
    }
    pub(crate) fn token_url(&self) -> String {
        format!("{}/token", self.oauth_base)
    }
    pub(crate) fn device_code_url(&self) -> String {
        format!("{}/devicecode", self.oauth_base)
    }
    pub(crate) fn mc(&self, path: &str) -> String {
        format!("{}{path}", self.minecraft_services)
    }
}

/// Device code flow timing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceFlowTiming {
    /// Minimum interval between polls, even if the server suggests less.
    pub min_interval: Duration,
    /// Added to the interval when the server answers `slow_down` (RFC 8628: 5 s).
    pub slow_down_step: Duration,
}

impl Default for DeviceFlowTiming {
    fn default() -> Self {
        Self { min_interval: Duration::from_secs(1), slow_down_step: Duration::from_secs(5) }
    }
}

#[derive(Debug, Clone)]
pub struct AuthConfig {
    /// Entra ID app client ID. `None` = Microsoft login unavailable in this build.
    pub client_id: Option<String>,
    /// OAuth scopes (space separated). Default: [`MSA_SCOPE`].
    pub scope: String,
    pub endpoints: Endpoints,
    /// Business rule (docs/03 §1.9, option B): offline accounts can only be added/used while
    /// at least one Microsoft account owning the game exists. Default: on.
    pub offline_requires_owned_microsoft: bool,
    /// `ensure_fresh` renews the Minecraft token when it expires in less than this.
    pub refresh_margin: Duration,
    /// Maximum time waiting for the browser to hit the loopback server.
    pub loopback_timeout: Duration,
    pub device: DeviceFlowTiming,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            client_id: None,
            scope: MSA_SCOPE.to_owned(),
            endpoints: Endpoints::default(),
            offline_requires_owned_microsoft: true,
            refresh_margin: Duration::from_secs(5 * 60),
            loopback_timeout: Duration::from_secs(5 * 60),
            device: DeviceFlowTiming::default(),
        }
    }
}

impl AuthConfig {
    /// Default configuration with the client ID read from `HERMES_MSA_CLIENT_ID` (if set and non-empty).
    pub fn from_env() -> Self {
        let scope = std::env::var(SCOPE_ENV)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| BUILD_SCOPE.map(str::to_owned))
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| MSA_SCOPE.to_owned());
        Self { client_id: client_id_from_env(), scope, ..Self::default() }
    }

    pub fn with_client_id(mut self, client_id: impl Into<String>) -> Self {
        let id = client_id.into();
        self.client_id = normalize_client_id(&id);
        self
    }

    /// `true` if this build can log in with Microsoft.
    pub fn microsoft_available(&self) -> bool {
        self.client_id.is_some()
    }

    pub(crate) fn require_client_id(&self) -> Result<&str, AuthError> {
        self.client_id.as_deref().ok_or(AuthError::MicrosoftUnavailable)
    }
}

/// Client ID baked in at compile time from `HERMES_BUILD_MSA_CLIENT_ID` (release builds, see the
/// `justfile`). The runtime variable [`CLIENT_ID_ENV`] always wins over it.
const BUILD_CLIENT_ID: Option<&str> = option_env!("HERMES_BUILD_MSA_CLIENT_ID");
/// Scope baked in at compile time from `HERMES_BUILD_MSA_SCOPE`; [`SCOPE_ENV`] wins over it.
const BUILD_SCOPE: Option<&str> = option_env!("HERMES_BUILD_MSA_SCOPE");

fn client_id_from_env() -> Option<String> {
    std::env::var(CLIENT_ID_ENV)
        .ok()
        .and_then(|v| normalize_client_id(&v))
        .or_else(|| BUILD_CLIENT_ID.and_then(normalize_client_id))
}

fn normalize_client_id(raw: &str) -> Option<String> {
    let v = raw.trim();
    // Client IDs are GUIDs/simple identifiers; reject anything that would break the URL.
    let ok = !v.is_empty() && v.len() <= 64 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    ok.then(|| v.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_id_is_validated() {
        assert!(AuthConfig::default().with_client_id("  ").client_id.is_none());
        assert!(AuthConfig::default().with_client_id("a&b=c").client_id.is_none());
        let cfg = AuthConfig::default().with_client_id("11111111-2222-3333-4444-555555555555");
        assert!(cfg.microsoft_available());
    }

    #[test]
    fn missing_client_id_is_reported() {
        let err = AuthConfig::default().require_client_id().unwrap_err();
        assert!(matches!(err, AuthError::MicrosoftUnavailable));
    }
}
