//! Secret (token) storage — `docs/01-architecture.md` §8.4.
//!
//! - [`KeyringStore`]: one OS keyring entry per key (Windows Credential Manager, macOS
//!   Keychain, Linux Secret Service with keyutils fallback). Only for small values: the
//!   Credential Manager accepts ~2560 bytes per credential.
//! - [`VaultStore`]: `secrets.vault` file encrypted with XChaCha20-Poly1305; only the 256-bit
//!   master key lives in the keyring (through another [`SecretStore`]). Default for tokens.
//! - [`MemorySecretStore`]: in-memory, for tests.
//!
//! Secret values never appear in error messages or logs.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hermes_core::{Localize, Message, SecretString};
use zeroize::{Zeroize, Zeroizing};

use crate::{DataDirs, StoreError};

/// Default service name in the OS keyring.
pub const KEYRING_SERVICE: &str = "HermesClient";
/// Key (in the keyring) holding the vault master key.
pub const VAULT_MASTER_KEY: &str = "vault-master-key";

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("OS credential store error: {0}")]
    Keyring(String),
    #[error("secret vault is corrupted or was tampered with ({0})")]
    VaultCorrupt(&'static str),
    #[error("secret vault master key not found in the OS credential store")]
    VaultKeyMissing,
    #[error("invalid secret key: {0:?}")]
    InvalidKey(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl Localize for SecretError {
    fn message(&self) -> Message {
        match self {
            SecretError::Keyring(_) => Message::new("store-secret-keyring-unavailable"),
            SecretError::VaultCorrupt(_) | SecretError::VaultKeyMissing => Message::new("store-secret-vault-lost"),
            SecretError::InvalidKey(_) => Message::new("store-secret-internal"),
            SecretError::Store(e) => e.message(),
        }
    }
}

/// Key → secret storage. Implementations are synchronous (the keyring blocks): from async
/// code, call them through `spawn_blocking`.
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<SecretString>, SecretError>;
    fn set(&self, key: &str, value: &SecretString) -> Result<(), SecretError>;
    /// Removes the key. Removing a missing key is not an error.
    fn delete(&self, key: &str) -> Result<(), SecretError>;
}

impl<S: SecretStore + ?Sized> SecretStore for std::sync::Arc<S> {
    fn get(&self, key: &str) -> Result<Option<SecretString>, SecretError> {
        (**self).get(key)
    }
    fn set(&self, key: &str, value: &SecretString) -> Result<(), SecretError> {
        (**self).set(key, value)
    }
    fn delete(&self, key: &str) -> Result<(), SecretError> {
        (**self).delete(key)
    }
}

fn check_key(key: &str) -> Result<(), SecretError> {
    if key.is_empty() || key.len() > 256 || key.chars().any(char::is_control) {
        return Err(SecretError::InvalidKey(key.chars().take(64).collect()));
    }
    Ok(())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // A panic while holding the lock cannot leave the data inconsistent (simple atomic operations).
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// ---------------------------------------------------------------------------
// In-memory

/// In-memory implementation (tests, "don't remember me" mode).
#[derive(Debug, Default)]
pub struct MemorySecretStore {
    map: Mutex<HashMap<String, SecretString>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, key: &str) -> Result<Option<SecretString>, SecretError> {
        check_key(key)?;
        Ok(lock(&self.map).get(key).cloned())
    }
    fn set(&self, key: &str, value: &SecretString) -> Result<(), SecretError> {
        check_key(key)?;
        lock(&self.map).insert(key.to_owned(), value.clone());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), SecretError> {
        check_key(key)?;
        lock(&self.map).remove(key);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// OS keyring

/// One OS keyring entry per key (`service` + `user = key`).
#[derive(Debug, Clone)]
pub struct KeyringStore {
    service: String,
}

impl KeyringStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self { service: service.into() }
    }

    fn entry(&self, key: &str) -> Result<keyring::Entry, SecretError> {
        check_key(key)?;
        keyring::Entry::new(&self.service, key).map_err(keyring_err)
    }
}

impl Default for KeyringStore {
    fn default() -> Self {
        Self::new(KEYRING_SERVICE)
    }
}

fn keyring_err(e: keyring::Error) -> SecretError {
    // `keyring::Error` never contains the secret itself (at most the entry name).
    SecretError::Keyring(e.to_string())
}

impl SecretStore for KeyringStore {
    fn get(&self, key: &str) -> Result<Option<SecretString>, SecretError> {
        match self.entry(key)?.get_password() {
            Ok(v) => Ok(Some(SecretString::new(v))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(keyring_err(e)),
        }
    }
    fn set(&self, key: &str, value: &SecretString) -> Result<(), SecretError> {
        self.entry(key)?.set_password(value.expose()).map_err(keyring_err)
    }
    fn delete(&self, key: &str) -> Result<(), SecretError> {
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(keyring_err(e)),
        }
    }
}

// ---------------------------------------------------------------------------
// Encrypted vault

const MAGIC: &[u8; 4] = b"HMSV";
const FORMAT_VERSION: u8 = 1;
const NONCE_LEN: usize = 24;
const HEADER_LEN: usize = MAGIC.len() + 1;
/// Sanity limit for the vault file.
const MAX_VAULT_BYTES: u64 = 16 * 1024 * 1024;

/// Encrypted on-disk vault: `MAGIC | version | nonce(24) | XChaCha20-Poly1305(JSON {key: value})`.
/// The header is authenticated as associated data (AAD). Every write uses a fresh nonce and is atomic.
///
/// The master key (32 bytes, hex) lives in `key_store` under [`VAULT_MASTER_KEY`].
pub struct VaultStore<K: SecretStore> {
    path: PathBuf,
    key_store: K,
    lock: Mutex<()>,
}

impl<K: SecretStore> std::fmt::Debug for VaultStore<K> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultStore").field("path", &self.path).finish_non_exhaustive()
    }
}

impl VaultStore<KeyringStore> {
    /// Default vault: `<data>/secrets.vault` with the master key in the OS keyring.
    pub fn open_default(dirs: &DataDirs) -> Self {
        Self::new(dirs.secrets_vault(), KeyringStore::default())
    }
}

impl<K: SecretStore> VaultStore<K> {
    pub fn new(path: impl Into<PathBuf>, key_store: K) -> Self {
        Self { path: path.into(), key_store, lock: Mutex::new(()) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Deletes the vault and its master key (e.g. key lost → start over). All secrets are lost.
    pub fn reset(&self) -> Result<(), SecretError> {
        let _g = lock(&self.lock);
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(StoreError::Io { path: self.path.clone(), source: e }.into()),
        }
        self.key_store.delete(VAULT_MASTER_KEY)
    }

    /// Lists the stored keys (not the values).
    pub fn keys(&self) -> Result<Vec<String>, SecretError> {
        let _g = lock(&self.lock);
        let Some(key) = self.master_key(false)? else { return Ok(Vec::new()) };
        Ok(self.load(&key)?.into_keys().collect())
    }

    /// Reads the master key; with `create`, generates one when there is neither vault nor key.
    fn master_key(&self, create: bool) -> Result<Option<Zeroizing<[u8; 32]>>, SecretError> {
        let vault_exists = self.path.exists();
        match self.key_store.get(VAULT_MASTER_KEY)? {
            Some(hex_key) => {
                let mut key = Zeroizing::new([0u8; 32]);
                hex::decode_to_slice(hex_key.expose(), key.as_mut_slice())
                    .map_err(|_| SecretError::VaultCorrupt("invalid master key"))?;
                Ok(Some(key))
            }
            None if vault_exists => Err(SecretError::VaultKeyMissing),
            None if create => {
                let generated = XChaCha20Poly1305::generate_key(&mut OsRng);
                let mut key = Zeroizing::new([0u8; 32]);
                key.copy_from_slice(&generated);
                let mut hex_key = hex::encode(key.as_slice());
                self.key_store.set(VAULT_MASTER_KEY, &SecretString::new(hex_key.as_str()))?;
                hex_key.zeroize();
                Ok(Some(key))
            }
            None => Ok(None),
        }
    }

    fn load(&self, key: &[u8; 32]) -> Result<HashMap<String, SecretString>, SecretError> {
        let bytes = match std::fs::metadata(&self.path) {
            Ok(m) if m.len() > MAX_VAULT_BYTES => return Err(SecretError::VaultCorrupt("file too large")),
            Ok(_) => std::fs::read(&self.path).map_err(|e| StoreError::Io { path: self.path.clone(), source: e })?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
            Err(e) => return Err(StoreError::Io { path: self.path.clone(), source: e }.into()),
        };
        if bytes.len() < HEADER_LEN + NONCE_LEN || &bytes[..4] != MAGIC {
            return Err(SecretError::VaultCorrupt("invalid header"));
        }
        if bytes[4] != FORMAT_VERSION {
            return Err(SecretError::VaultCorrupt("unknown format version"));
        }
        let (header, rest) = bytes.split_at(HEADER_LEN);
        let (nonce, ciphertext) = rest.split_at(NONCE_LEN);
        let cipher = XChaCha20Poly1305::new(key.into());
        let plain = Zeroizing::new(
            cipher
                .decrypt(XNonce::from_slice(nonce), Payload { msg: ciphertext, aad: header })
                .map_err(|_| SecretError::VaultCorrupt("authentication failed"))?,
        );
        serde_json::from_slice(&plain).map_err(|_| SecretError::VaultCorrupt("invalid contents"))
    }

    fn save(&self, key: &[u8; 32], map: &HashMap<String, SecretString>) -> Result<(), SecretError> {
        let exposed: BTreeMap<&str, &str> = map.iter().map(|(k, v)| (k.as_str(), v.expose())).collect();
        let plain = Zeroizing::new(
            serde_json::to_vec(&exposed).map_err(|e| StoreError::Json { path: self.path.clone(), source: e })?,
        );
        let mut header = Vec::with_capacity(HEADER_LEN);
        header.extend_from_slice(MAGIC);
        header.push(FORMAT_VERSION);
        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let cipher = XChaCha20Poly1305::new(key.into());
        let ciphertext = cipher
            .encrypt(&nonce, Payload { msg: plain.as_slice(), aad: &header })
            .map_err(|_| SecretError::VaultCorrupt("encryption failed"))?;
        let mut out = header;
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        crate::write_atomic(&self.path, &out)?;
        Ok(())
    }
}

impl<K: SecretStore> SecretStore for VaultStore<K> {
    fn get(&self, key: &str) -> Result<Option<SecretString>, SecretError> {
        check_key(key)?;
        let _g = lock(&self.lock);
        let Some(mk) = self.master_key(false)? else { return Ok(None) };
        Ok(self.load(&mk)?.remove(key))
    }

    fn set(&self, key: &str, value: &SecretString) -> Result<(), SecretError> {
        check_key(key)?;
        let _g = lock(&self.lock);
        let mk = self.master_key(true)?.ok_or(SecretError::VaultKeyMissing)?;
        let mut map = self.load(&mk)?;
        map.insert(key.to_owned(), value.clone());
        self.save(&mk, &map)
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        check_key(key)?;
        let _g = lock(&self.lock);
        let Some(mk) = self.master_key(false)? else { return Ok(()) };
        let mut map = self.load(&mk)?;
        if map.remove(key).is_some() {
            self.save(&mk, &map)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn s(v: &str) -> SecretString {
        SecretString::new(v)
    }

    #[test]
    fn memory_roundtrip() {
        let m = MemorySecretStore::new();
        assert!(m.get("a").unwrap().is_none());
        m.set("a", &s("x")).unwrap();
        assert_eq!(m.get("a").unwrap().unwrap().expose(), "x");
        m.delete("a").unwrap();
        m.delete("a").unwrap();
        assert!(m.get("a").unwrap().is_none());
        assert!(matches!(m.get(""), Err(SecretError::InvalidKey(_))));
    }

    #[test]
    fn vault_roundtrip_large_values() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(MemorySecretStore::new());
        let v = VaultStore::new(dir.path().join("secrets.vault"), keys.clone());
        assert!(v.get("acc").unwrap().is_none());
        let big = "t".repeat(10_000); // larger than the Credential Manager limit
        v.set("acc:refresh", &s(&big)).unwrap();
        v.set("acc:access", &s("short")).unwrap();
        assert_eq!(v.get("acc:refresh").unwrap().unwrap().expose(), big);

        // Only the master key (64 hex chars) goes to the keyring.
        assert_eq!(keys.get(VAULT_MASTER_KEY).unwrap().unwrap().expose().len(), 64);
        // The file does not contain the secret in clear text.
        let raw = std::fs::read(v.path()).unwrap();
        assert!(!raw.windows(5).any(|w| w == b"short"));

        // Reopen with the same key.
        let v2 = VaultStore::new(dir.path().join("secrets.vault"), keys.clone());
        let mut ks = v2.keys().unwrap();
        ks.sort();
        assert_eq!(ks, vec!["acc:access", "acc:refresh"]);
        v2.delete("acc:access").unwrap();
        assert!(v2.get("acc:access").unwrap().is_none());
        assert_eq!(v2.get("acc:refresh").unwrap().unwrap().expose(), big);
    }

    #[test]
    fn vault_detects_tampering_and_missing_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.vault");
        let keys = Arc::new(MemorySecretStore::new());
        let v = VaultStore::new(&path, keys.clone());
        v.set("k", &s("value")).unwrap();

        let mut raw = std::fs::read(&path).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        std::fs::write(&path, &raw).unwrap();
        assert!(matches!(v.get("k"), Err(SecretError::VaultCorrupt(_))));

        keys.delete(VAULT_MASTER_KEY).unwrap();
        assert!(matches!(v.get("k"), Err(SecretError::VaultKeyMissing)));
        assert!(matches!(v.set("k", &s("x")), Err(SecretError::VaultKeyMissing)));
        assert_eq!(SecretError::VaultKeyMissing.message().id, "store-secret-vault-lost");

        v.reset().unwrap();
        assert!(v.get("k").unwrap().is_none());
        v.set("k", &s("new")).unwrap();
        assert_eq!(v.get("k").unwrap().unwrap().expose(), "new");
    }
}
