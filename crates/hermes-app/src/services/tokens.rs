//! `hermes-auth` [`TokenStore`] backed by the `hermes-store` encrypted vault.

use hermes_auth::{TokenStore, TokenStoreError};
use hermes_core::SecretString;
use hermes_store::{DataDirs, KeyringStore, SecretStore, VaultStore};

/// Tokens live in `<data>/secrets.vault`; its master key is in the OS keyring.
pub struct VaultTokenStore {
    vault: VaultStore<KeyringStore>,
}

impl VaultTokenStore {
    /// Opens the default vault. With a custom data root (`HERMES_DATA_DIR`), the master key goes to a
    /// separate keyring service so development/test roots never touch the real vault's key.
    pub fn open(dirs: &DataDirs, custom_root: bool) -> Self {
        let vault = if custom_root {
            let tag = short_hash(&dirs.root.to_string_lossy());
            VaultStore::new(dirs.secrets_vault(), KeyringStore::new(format!("HermesClient-dev-{tag}")))
        } else {
            VaultStore::open_default(dirs)
        };
        Self { vault }
    }
}

fn short_hash(s: &str) -> String {
    // FNV-1a: stable, no extra dependency; only used to namespace a keyring service name.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn map_err(e: hermes_store::SecretError) -> TokenStoreError {
    TokenStoreError(e.to_string())
}

impl TokenStore for VaultTokenStore {
    fn get(&self, key: &str) -> Result<Option<SecretString>, TokenStoreError> {
        self.vault.get(key).map_err(map_err)
    }

    fn set(&self, key: &str, value: &SecretString) -> Result<(), TokenStoreError> {
        self.vault.set(key, value).map_err(map_err)
    }

    fn delete(&self, key: &str) -> Result<(), TokenStoreError> {
        self.vault.delete(key).map_err(map_err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable() {
        assert_eq!(short_hash("abc"), short_hash("abc"));
        assert_ne!(short_hash("abc"), short_hash("abd"));
    }
}
