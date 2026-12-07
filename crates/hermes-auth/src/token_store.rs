//! Secret storage used by the account module.
//!
//! The app bridges this to the OS keyring (`hermes-store`); this crate only defines the
//! contract plus an in-memory implementation for tests.

use std::collections::HashMap;
use std::sync::Mutex;

use hermes_core::SecretString;

use crate::error::TokenStoreError;

/// Key → secret vault. Implementations must be safe for concurrent use.
pub trait TokenStore: Send + Sync + 'static {
    fn get(&self, key: &str) -> Result<Option<SecretString>, TokenStoreError>;
    fn set(&self, key: &str, value: &SecretString) -> Result<(), TokenStoreError>;
    /// Removes the key. Removing a missing key is not an error.
    fn delete(&self, key: &str) -> Result<(), TokenStoreError>;
}

/// In-memory implementation (tests).
#[derive(Debug, Default)]
pub struct MemoryTokenStore {
    map: Mutex<HashMap<String, SecretString>>,
}

impl MemoryTokenStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stored keys (tests/diagnostics; never the values).
    pub fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.lock().keys().cloned().collect();
        keys.sort();
        keys
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, SecretString>> {
        // Poisoning only happens if another thread panicked while holding the lock; every
        // operation is a single map call, so the map is still consistent.
        self.map.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl TokenStore for MemoryTokenStore {
    fn get(&self, key: &str) -> Result<Option<SecretString>, TokenStoreError> {
        Ok(self.lock().get(key).cloned())
    }

    fn set(&self, key: &str, value: &SecretString) -> Result<(), TokenStoreError> {
        self.lock().insert(key.to_owned(), value.clone());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), TokenStoreError> {
        self.lock().remove(key);
        Ok(())
    }
}

pub(crate) fn refresh_key(account_id: &str) -> String {
    format!("hermes:{account_id}:msa_refresh")
}

pub(crate) fn mc_token_key(account_id: &str) -> String {
    format!("hermes:{account_id}:mc_token")
}
