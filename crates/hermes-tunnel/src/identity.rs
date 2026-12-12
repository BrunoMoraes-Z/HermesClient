//! Persisted secrets: the node's iroh secret key (its peer ID) and, when the host keeps the
//! same code between sessions, the invite secret. Both live in a [`SecretStore`] (the app's
//! encrypted vault), never in plain files.
//!
//! The store is synchronous (it may block on the OS keyring): call these from a blocking
//! context.

use hermes_core::SecretString;
use hermes_store::SecretStore;
use iroh::SecretKey;

use crate::error::TunnelError;
use crate::ticket::InviteSecret;

/// Store key of the node secret key (hex).
pub const IDENTITY_SECRET_KEY: &str = "share-world-identity";
/// Store key of the persisted invite secret (hex).
pub const INVITE_SECRET_KEY: &str = "share-world-invite";

/// Loads the node secret key, creating and storing a new one on first use.
pub fn load_or_create_identity(store: &dyn SecretStore) -> Result<SecretKey, TunnelError> {
    if let Some(stored) = store.get(IDENTITY_SECRET_KEY)? {
        let bytes = data_encoding::HEXLOWER_PERMISSIVE
            .decode(stored.expose().trim().as_bytes())
            .map_err(|_| TunnelError::CorruptIdentity)?;
        let bytes: [u8; 32] = bytes.try_into().map_err(|_| TunnelError::CorruptIdentity)?;
        return Ok(SecretKey::from_bytes(&bytes));
    }
    let key = SecretKey::generate();
    store.set(IDENTITY_SECRET_KEY, &SecretString::new(data_encoding::HEXLOWER.encode(&key.to_bytes())))?;
    Ok(key)
}

/// The persisted invite secret, if any (an unreadable value counts as none).
pub fn load_invite_secret(store: &dyn SecretStore) -> Result<Option<InviteSecret>, TunnelError> {
    Ok(store.get(INVITE_SECRET_KEY)?.and_then(|s| InviteSecret::from_hex(s.expose())))
}

/// Persists (`Some`) or forgets (`None`) the invite secret.
pub fn save_invite_secret(store: &dyn SecretStore, secret: Option<&InviteSecret>) -> Result<(), TunnelError> {
    match secret {
        Some(s) => store.set(INVITE_SECRET_KEY, &SecretString::new(s.to_hex()))?,
        None => store.delete(INVITE_SECRET_KEY)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use hermes_store::MemorySecretStore;

    use super::*;

    #[test]
    fn identity_is_created_once() {
        let store = MemorySecretStore::new();
        let a = load_or_create_identity(&store).unwrap();
        let b = load_or_create_identity(&store).unwrap();
        assert_eq!(a.public(), b.public());
    }

    #[test]
    fn corrupt_identity_is_reported() {
        let store = MemorySecretStore::new();
        store.set(IDENTITY_SECRET_KEY, &SecretString::new("zz")).unwrap();
        assert!(matches!(load_or_create_identity(&store), Err(TunnelError::CorruptIdentity)));
    }

    #[test]
    fn invite_secret_roundtrip() {
        let store = MemorySecretStore::new();
        assert!(load_invite_secret(&store).unwrap().is_none());
        let s = InviteSecret::generate();
        save_invite_secret(&store, Some(&s)).unwrap();
        assert_eq!(load_invite_secret(&store).unwrap(), Some(s));
        save_invite_secret(&store, None).unwrap();
        assert!(load_invite_secret(&store).unwrap().is_none());
    }
}
