use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccountKind {
    Microsoft,
    Offline,
}

/// Public player profile (stored in `accounts.json`; never contains tokens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerProfile {
    pub uuid: Uuid,
    pub name: String,
}

/// Reference to a registered account. Tokens live in the OS keyring (`hermes-store`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRef {
    /// Stable local account id (not the player UUID).
    pub id: String,
    pub kind: AccountKind,
    pub profile: PlayerProfile,
}
