//! Microsoft/Xbox/Minecraft accounts, offline accounts and skins.
//!
//! Entry point: [`AccountManager`]. Flows (docs/03 §1–2):
//! - browser login (authorization code + PKCE, loopback on `127.0.0.1`):
//!   [`AccountManager::begin_browser_login`] → the app opens [`BrowserLogin::authorize_url`] →
//!   [`AccountManager::login_with_browser`];
//! - login on another device (device code): [`AccountManager::begin_device_login`] →
//!   [`AccountManager::login_with_device`];
//! - before launching: [`AccountManager::ensure_fresh`];
//! - offline accounts: [`AccountManager::add_offline`], [`offline_uuid`];
//! - skins/capes: [`AccountManager::upload_skin`] and friends, [`validate_skin_png`];
//! - skin/cape textures for previews: [`TextureCache`] (download, validation, disk cache).
//!
//! Secrets: the Microsoft refresh token lives only in the [`TokenStore`] and is never exposed by
//! the public API; the Minecraft token only leaves in [`MinecraftSession`] (as `SecretString`).
//! Without `HERMES_MSA_CLIENT_ID`, Microsoft login returns [`AuthError::MicrosoftUnavailable`].
//!
//! User-facing text: errors and login steps implement [`hermes_core::Localize`]; the Fluent
//! resources are in `locales/{en-US,pt-BR}/hermes-auth.ftl` (see [`fluent_resources`]).

mod config;
mod error;
mod l10n;
mod manager;
mod minecraft;
mod oauth;
mod offline;
mod progress;
mod skin;
mod skin_url;
mod textures;
mod token_store;

pub use config::{AuthConfig, CLIENT_ID_ENV, DeviceFlowTiming, Endpoints, MSA_SCOPE, SCOPE_ENV};
pub use error::{AuthError, Result, SkinProblem, TokenStoreError, XboxError, XboxErrorKind};
pub use l10n::{EN_US_FTL, PT_BR_FTL, fluent_resources};
pub use manager::{AccountInfo, AccountManager, AccountStatus, MinecraftSession};
pub use minecraft::{Cape, MinecraftProfile, Skin, SkinVariant, TextureState};
pub use oauth::{BrowserLogin, DeviceLogin, MsaGrant};
pub use offline::{is_valid_offline_name, offline_uuid};
pub use progress::{LoginProgress, LoginStep, NoProgress};
pub use skin::{MAX_SKIN_BYTES, SkinCheck, validate_skin_png};
pub use skin_url::{
    DownloadedSkin, SKIN_URL_TIMEOUT, SkinUrlError, download_skin, parse_skin_url,
    suggested_name as suggested_skin_name,
};
pub use textures::{
    MAX_TEXTURE_BYTES, TEXTURES_ORIGIN, TextureCache, TextureKind, texture_dimensions_ok, texture_hash,
    validate_texture_png,
};
pub use token_store::{MemoryTokenStore, TokenStore};
