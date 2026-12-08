//! Account errors.
//!
//! `Display` strings are technical English (logs, "copy details"). User-facing text comes from
//! [`Localize::message`], which returns Fluent ids (`auth-*`) resolved by the app against
//! `locales/<locale>/hermes-auth.ftl`.
//!
//! No variant carries tokens: response bodies kept here come from error responses (which hold
//! no secrets) and are truncated.

use hermes_core::jobs::{ErrorAction, UserFacingError};
use hermes_core::{Localize, Message};
use hermes_net::NetError;

/// XSTS authorization error (`XErr`), see docs/03 §1.5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XboxErrorKind {
    /// 2148916227
    Banned,
    /// 2148916233
    NoXboxProfile,
    /// 2148916235
    CountryUnavailable,
    /// 2148916236 / 2148916237
    AgeVerificationRequired,
    /// 2148916238
    ChildNotInFamily,
    /// 2148916262
    Transient,
    Unknown,
}

impl XboxErrorKind {
    pub fn from_xerr(xerr: u64) -> Self {
        match xerr {
            2_148_916_227 => Self::Banned,
            2_148_916_233 => Self::NoXboxProfile,
            2_148_916_235 => Self::CountryUnavailable,
            2_148_916_236 | 2_148_916_237 => Self::AgeVerificationRequired,
            2_148_916_238 => Self::ChildNotInFamily,
            2_148_916_262 => Self::Transient,
            _ => Self::Unknown,
        }
    }

    /// Fluent id of the user-facing explanation.
    pub fn message_id(self) -> &'static str {
        match self {
            Self::Banned => "auth-xsts-banned",
            Self::NoXboxProfile => "auth-xsts-no-xbox-account",
            Self::CountryUnavailable => "auth-xsts-country-unavailable",
            Self::AgeVerificationRequired => "auth-xsts-age-verification",
            Self::ChildNotInFamily => "auth-xsts-child-not-in-family",
            Self::Transient => "auth-xsts-transient",
            Self::Unknown => "auth-xsts-unknown",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Banned => "account banned from Xbox services",
            Self::NoXboxProfile => "Microsoft account has no Xbox profile",
            Self::CountryUnavailable => "Xbox Live unavailable in the account's country",
            Self::AgeVerificationRequired => "age verification required",
            Self::ChildNotInFamily => "minor account not in a Microsoft Family group",
            Self::Transient => "temporary Xbox authentication failure",
            Self::Unknown => "Xbox Live refused the login",
        }
    }

    fn default_link(self) -> Option<&'static str> {
        match self {
            Self::Banned => Some("https://support.xbox.com/"),
            Self::NoXboxProfile => Some("https://www.xbox.com/live"),
            Self::AgeVerificationRequired => Some("https://account.xbox.com/"),
            Self::ChildNotInFamily => Some("https://account.microsoft.com/family"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XboxError {
    pub xerr: u64,
    pub kind: XboxErrorKind,
    /// `Redirect` URL returned by XSTS (page to fix the problem), if any.
    pub redirect: Option<String>,
}

impl XboxError {
    pub fn new(xerr: u64, redirect: Option<String>) -> Self {
        Self { xerr, kind: XboxErrorKind::from_xerr(xerr), redirect }
    }

    /// Suggested link for the UI (only `https://` redirects are trusted).
    pub fn link(&self) -> Option<String> {
        self.redirect
            .clone()
            .filter(|r| r.starts_with("https://"))
            .or_else(|| self.kind.default_link().map(str::to_owned))
    }
}

impl std::fmt::Display for XboxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "XSTS: {} (XErr {} / {:#X})", self.kind.description(), self.xerr, self.xerr)
    }
}

/// Reason a skin was rejected (locally or by the server).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkinProblem {
    TooLarge {
        bytes: usize,
        max: usize,
    },
    NotPng,
    Corrupt(String),
    Animated,
    BadDimensions {
        width: u32,
        height: u32,
    },
    BadUrl,
    /// Rejected by the Minecraft services (`errorMessage`, English, may be empty).
    Rejected(String),
}

impl std::fmt::Display for SkinProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { bytes, max } => write!(f, "file is {bytes} bytes, max is {max}"),
            Self::NotPng => f.write_str("not a PNG file"),
            Self::Corrupt(d) => write!(f, "corrupt PNG ({d})"),
            Self::Animated => f.write_str("animated PNG (APNG) is not accepted"),
            Self::BadDimensions { width, height } => write!(f, "must be 64x64 or 64x32, got {width}x{height}"),
            Self::BadUrl => f.write_str("skin URL must be an http(s) URL"),
            Self::Rejected(m) => write!(f, "rejected by server: {m}"),
        }
    }
}

/// Error from the [`crate::TokenStore`] trait.
#[derive(Debug, thiserror::Error)]
#[error("token store: {0}")]
pub struct TokenStoreError(pub String);

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("Microsoft login is unavailable in this build (no client ID configured)")]
    MicrosoftUnavailable,
    #[error("login cancelled")]
    Cancelled,
    #[error("system random number generator failed")]
    Random,
    #[error("timed out waiting for the browser login")]
    LoginTimeout,
    #[error("could not start the local login server: {0}")]
    Loopback(#[source] std::io::Error),
    #[error("OAuth error {code}: {description}")]
    OAuth { code: String, description: String },
    #[error("the user denied access on the Microsoft page")]
    AccessDenied,
    #[error("device code expired")]
    DeviceCodeExpired,
    #[error("Microsoft session expired or was revoked; a new login is required")]
    ReloginRequired,
    #[error("{0}")]
    Xbox(XboxError),
    #[error("login_with_xbox returned HTTP 403: this client ID is not approved for the Minecraft API")]
    AppNotApproved,
    #[error("rate limited by the Minecraft services (HTTP 429)")]
    RateLimited,
    #[error("this Microsoft account does not own Minecraft: Java Edition")]
    NoGame,
    #[error("the account owns the game but has no Java profile yet")]
    NoProfile,
    #[error("invalid offline player name")]
    InvalidOfflineName,
    #[error("offline accounts require a Microsoft account that owns Minecraft")]
    OfflineNotAllowed,
    #[error("account not found")]
    AccountNotFound,
    #[error("operation requires a Microsoft account")]
    NotMicrosoft,
    #[error("invalid skin: {0}")]
    InvalidSkin(SkinProblem),
    #[error("profile does not own this cape")]
    CapeNotOwned,
    #[error("invalid skin/cape texture: {0}")]
    InvalidTexture(String),
    #[error("unexpected service response: {0}")]
    InvalidResponse(String),
    #[error(transparent)]
    Net(#[from] NetError),
    #[error("failed to save accounts: {0}")]
    Store(#[from] hermes_store::StoreError),
    #[error(transparent)]
    TokenStore(#[from] TokenStoreError),
}

impl AuthError {
    /// The right action is to log in with this account again.
    pub fn requires_relogin(&self) -> bool {
        matches!(self, Self::ReloginRequired)
    }

    /// Transient errors worth a "try again".
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Net(e) => e.is_transient(),
            Self::RateLimited | Self::LoginTimeout => true,
            Self::Xbox(x) => x.kind == XboxErrorKind::Transient,
            _ => false,
        }
    }

    fn title_id(&self) -> &'static str {
        match self {
            Self::Xbox(_) => "auth-title-xbox",
            Self::Net(_) => "auth-title-network",
            Self::ReloginRequired => "auth-title-session-expired",
            Self::MicrosoftUnavailable => "auth-title-microsoft-unavailable",
            Self::NoProfile => "auth-title-no-profile",
            Self::NoGame => "auth-title-no-game",
            Self::InvalidSkin(_) => "auth-title-skin",
            _ => "auth-title-generic",
        }
    }

    /// Error ready for the UI (localized by the app).
    pub fn user_facing(&self) -> UserFacingError {
        let mut actions = Vec::new();
        match self {
            Self::Xbox(x) => {
                if let Some(link) = x.link() {
                    actions.push(ErrorAction::OpenUrl(link));
                }
            }
            Self::NoProfile => {
                actions.push(ErrorAction::OpenUrl("https://www.minecraft.net/msaprofile/mygames/editprofile".into()));
            }
            Self::NoGame => {
                actions.push(ErrorAction::OpenUrl(
                    "https://www.minecraft.net/store/minecraft-java-bedrock-edition-pc".into(),
                ));
            }
            _ => {}
        }
        if self.is_transient() {
            actions.insert(0, ErrorAction::Retry);
        }
        let technical = match self {
            Self::Net(NetError::Status { url, status, .. }) => format!("HTTP {status} at {url}"),
            other => other.to_string(),
        };
        UserFacingError { title: Message::new(self.title_id()), message: self.message(), actions, technical }
    }
}

impl Localize for AuthError {
    fn message(&self) -> Message {
        match self {
            Self::MicrosoftUnavailable => Message::new("auth-microsoft-unavailable"),
            Self::Cancelled => Message::new("auth-cancelled"),
            Self::Random => Message::new("auth-random-failed"),
            Self::LoginTimeout => Message::new("auth-login-timeout"),
            Self::Loopback(_) => Message::new("auth-loopback-failed"),
            Self::OAuth { code, .. } => Message::new("auth-oauth-error").arg("code", code.as_str()),
            Self::AccessDenied => Message::new("auth-access-denied"),
            Self::DeviceCodeExpired => Message::new("auth-device-code-expired"),
            Self::ReloginRequired => Message::new("auth-relogin-required"),
            Self::Xbox(x) => Message::new(x.kind.message_id()).arg("xerr", x.xerr),
            Self::AppNotApproved => Message::new("auth-app-not-approved"),
            Self::RateLimited => Message::new("auth-rate-limited"),
            Self::NoGame => Message::new("auth-no-game"),
            Self::NoProfile => Message::new("auth-no-profile"),
            Self::InvalidOfflineName => Message::new("auth-invalid-offline-name"),
            Self::OfflineNotAllowed => Message::new("auth-offline-not-allowed"),
            Self::AccountNotFound => Message::new("auth-account-not-found"),
            Self::NotMicrosoft => Message::new("auth-not-microsoft"),
            Self::InvalidSkin(p) => match p {
                SkinProblem::TooLarge { bytes, max } => Message::new("auth-skin-too-large")
                    .arg("size-kb", bytes.div_ceil(1024) as u64)
                    .arg("max-kb", (max / 1024) as u64),
                SkinProblem::NotPng => Message::new("auth-skin-not-png"),
                SkinProblem::Corrupt(_) => Message::new("auth-skin-corrupt"),
                SkinProblem::Animated => Message::new("auth-skin-animated"),
                SkinProblem::BadDimensions { width, height } => {
                    Message::new("auth-skin-bad-dimensions").arg("width", *width).arg("height", *height)
                }
                SkinProblem::BadUrl => Message::new("auth-skin-bad-url"),
                SkinProblem::Rejected(_) => Message::new("auth-skin-rejected"),
            },
            Self::CapeNotOwned => Message::new("auth-cape-not-owned"),
            Self::InvalidTexture(_) => Message::new("auth-invalid-texture"),
            Self::InvalidResponse(_) => Message::new("auth-invalid-response"),
            Self::Net(_) => Message::new("auth-network"),
            Self::Store(_) => Message::new("auth-store-failed"),
            Self::TokenStore(_) => Message::new("auth-token-store-failed"),
        }
    }
}

pub type Result<T, E = AuthError> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xerr_mapping() {
        assert_eq!(XboxErrorKind::from_xerr(2148916233), XboxErrorKind::NoXboxProfile);
        assert_eq!(XboxErrorKind::from_xerr(2148916235), XboxErrorKind::CountryUnavailable);
        assert_eq!(XboxErrorKind::from_xerr(2148916236), XboxErrorKind::AgeVerificationRequired);
        assert_eq!(XboxErrorKind::from_xerr(2148916237), XboxErrorKind::AgeVerificationRequired);
        assert_eq!(XboxErrorKind::from_xerr(2148916238), XboxErrorKind::ChildNotInFamily);
        assert_eq!(XboxErrorKind::from_xerr(1), XboxErrorKind::Unknown);
        let e = XboxError::new(2148916233, None);
        assert!(e.to_string().contains("0x8015DC09"));
        assert_eq!(e.link().as_deref(), Some("https://www.xbox.com/live"));
        let e = XboxError::new(2148916238, Some("javascript:alert(1)".into()));
        assert_eq!(e.link().as_deref(), Some("https://account.microsoft.com/family"));
    }

    #[test]
    fn user_facing_has_actions_and_ids() {
        let ufe = AuthError::Xbox(XboxError::new(2148916238, None)).user_facing();
        assert_eq!(ufe.message.id, "auth-xsts-child-not-in-family");
        assert_eq!(ufe.title.id, "auth-title-xbox");
        assert!(matches!(ufe.actions.first(), Some(ErrorAction::OpenUrl(_))));
        let ufe = AuthError::RateLimited.user_facing();
        assert_eq!(ufe.actions.first(), Some(&ErrorAction::Retry));
        assert_eq!(AuthError::MicrosoftUnavailable.message().id, "auth-microsoft-unavailable");
    }
}
