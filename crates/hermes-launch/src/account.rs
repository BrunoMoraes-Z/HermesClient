//! Player credentials for the game arguments (step 2 of the pipeline).

use hermes_auth::{AccountManager, MinecraftSession, offline_uuid};
use hermes_core::{AccountKind, SecretString};
use uuid::Uuid;

use crate::error::{LaunchError, Result};

/// `${user_type}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserType {
    /// Microsoft account.
    Msa,
    /// Offline account. The game then skips Microsoft services (chat signing, profile keys).
    Legacy,
}

impl UserType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Msa => "msa",
            Self::Legacy => "legacy",
        }
    }
}

/// What the game needs to know about the player. The token is only ever
/// passed as an `Arg::Secret` and redacted from logs.
#[derive(Debug, Clone)]
pub struct Credentials {
    pub name: String,
    pub uuid: Uuid,
    pub access_token: SecretString,
    pub user_type: UserType,
    /// `${auth_xuid}` (empty when unknown: the option is dropped).
    pub xuid: Option<String>,
    /// `${clientid}` (empty when unknown: the option is dropped).
    pub client_id: Option<String>,
}

/// Inert token for offline accounts (never sent anywhere meaningful).
pub const OFFLINE_TOKEN: &str = "0";

impl Credentials {
    /// Offline account: name-derived UUID (`OfflinePlayer:<name>`) and a dummy token.
    pub fn offline(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            uuid: offline_uuid(name),
            access_token: SecretString::new(OFFLINE_TOKEN),
            user_type: UserType::Legacy,
            xuid: None,
            client_id: None,
        }
    }

    pub fn from_session(session: &MinecraftSession) -> Self {
        Self {
            name: session.profile.name.clone(),
            uuid: session.profile.uuid,
            access_token: session.access_token.clone(),
            user_type: UserType::Msa,
            xuid: None,
            client_id: None,
        }
    }

    /// Resolves a registered account: Microsoft accounts are refreshed with
    /// `ensure_fresh`; offline accounts must be usable under the offline policy.
    pub async fn for_account(manager: &AccountManager, id: &str) -> Result<Self> {
        let info = manager.get(id).ok_or(hermes_auth::AuthError::AccountNotFound)?;
        match info.kind {
            AccountKind::Microsoft => Ok(Self::from_session(&manager.ensure_fresh(id).await?)),
            AccountKind::Offline => {
                if !manager.offline_usable(id) {
                    return Err(LaunchError::Auth(hermes_auth::AuthError::OfflineNotAllowed));
                }
                Ok(Self::offline(&info.profile.name))
            }
        }
    }

    pub fn is_offline(&self) -> bool {
        self.user_type == UserType::Legacy
    }

    /// `${auth_uuid}`: UUID without hyphens.
    pub fn uuid_simple(&self) -> String {
        self.uuid.simple().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_credentials() {
        let c = Credentials::offline("Steve");
        assert!(c.is_offline());
        assert_eq!(c.uuid_simple().len(), 32);
        assert_eq!(c.uuid, offline_uuid("Steve"));
        assert_eq!(c.user_type.as_str(), "legacy");
        assert_eq!(format!("{:?}", c.access_token), SecretString::MASK);
    }
}
