//! Minimal, self-contained implementation of the minisign signature format (Ed25519).
//!
//! Written from the public format description (<https://jedisct1.github.io/minisign/>), so keys and
//! signatures interoperate with the `minisign` / `rsign2` command-line tools:
//!
//! - public key: `base64("Ed" || key_id[8] || ed25519_pk[32])`;
//! - signature file: untrusted comment line, `base64(alg[2] || key_id[8] || sig[64])`, trusted comment
//!   line, `base64(global_sig[64])` where `global_sig = sign(sig || trusted_comment)`;
//!   `alg` is `Ed` (signature over the message) or `ED` (signature over `BLAKE2b-512(message)`);
//! - secret key (unencrypted only, `minisign -G -W`): `"Ed" || kdf_alg[2] = 0 || "B2" || salt[32] ||
//!   opslimit[8] || memlimit[8] || key_id[8] || sk[64] || checksum[32]` with
//!   `checksum = BLAKE2b-256("Ed" || key_id || sk)`.
//!
//! Only verification is used by the launcher; signing and key generation exist for the
//! `hermes-release` maintainer tool and for tests.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use blake2::Digest as _;
use blake2::digest::consts::U32;
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};

const ALG_ED: [u8; 2] = *b"Ed";
const ALG_PREHASHED: [u8; 2] = *b"ED";
const CHK_B2: [u8; 2] = *b"B2";
const KDF_NONE: [u8; 2] = [0, 0];
const UNTRUSTED_PREFIX: &str = "untrusted comment:";
const TRUSTED_PREFIX: &str = "trusted comment: ";
const SECRET_KEY_LEN: usize = 2 + 2 + 2 + 32 + 8 + 8 + 8 + 64 + 32;

/// Signature or key problems. Every variant means "do not trust the data".
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignatureError {
    #[error("malformed {0}")]
    Malformed(&'static str),
    #[error("unsupported signature algorithm")]
    UnsupportedAlgorithm,
    #[error("signed with key {actual}, expected key {expected}")]
    KeyIdMismatch { expected: String, actual: String },
    #[error("signature verification failed")]
    Invalid,
    #[error(
        "the secret key is encrypted; generate an unencrypted key (hermes-release keygen or minisign -G -W)"
    )]
    EncryptedSecretKey,
    #[error("the secret key checksum does not match")]
    BadChecksum,
    #[error("could not read OS randomness")]
    Randomness,
}

fn key_id_hex(id: &[u8; 8]) -> String {
    format!("{:016X}", u64::from_le_bytes(*id))
}

/// Meaningful lines of a key/signature file (comment lines kept, blank lines and `\r` dropped).
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|l| !l.is_empty())
}

fn decode(b64: &str, what: &'static str) -> Result<Vec<u8>, SignatureError> {
    B64.decode(b64.trim())
        .map_err(|_| SignatureError::Malformed(what))
}

/// Ed25519 public key with its minisign key id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    key_id: [u8; 8],
    key: VerifyingKey,
}

impl PublicKey {
    /// Parses a public key: the bare base64 line or the whole `.pub` file (comment lines ignored).
    pub fn parse(text: &str) -> Result<Self, SignatureError> {
        let line = lines(text)
            .find(|l| !l.starts_with(UNTRUSTED_PREFIX) && !l.starts_with('#'))
            .ok_or(SignatureError::Malformed("public key"))?;
        let raw = decode(line, "public key")?;
        if raw.len() != 42 {
            return Err(SignatureError::Malformed("public key"));
        }
        if raw[..2] != ALG_ED {
            return Err(SignatureError::UnsupportedAlgorithm);
        }
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&raw[2..10]);
        let mut pk = [0u8; 32];
        pk.copy_from_slice(&raw[10..42]);
        let key =
            VerifyingKey::from_bytes(&pk).map_err(|_| SignatureError::Malformed("public key"))?;
        Ok(Self { key_id, key })
    }

    /// Key id as minisign prints it (16 uppercase hex digits).
    pub fn key_id(&self) -> String {
        key_id_hex(&self.key_id)
    }

    /// Base64 line (the second line of a `.pub` file).
    pub fn to_base64(&self) -> String {
        let mut raw = Vec::with_capacity(42);
        raw.extend_from_slice(&ALG_ED);
        raw.extend_from_slice(&self.key_id);
        raw.extend_from_slice(self.key.as_bytes());
        B64.encode(raw)
    }

    /// Contents of a minisign `.pub` file.
    pub fn to_file_string(&self) -> String {
        format!(
            "untrusted comment: minisign public key {}\n{}\n",
            self.key_id(),
            self.to_base64()
        )
    }

    /// Verifies `sig` over `message`, including the trusted comment (global signature).
    pub fn verify(&self, message: &[u8], sig: &SignatureBox) -> Result<(), SignatureError> {
        if sig.key_id != self.key_id {
            return Err(SignatureError::KeyIdMismatch {
                expected: self.key_id(),
                actual: key_id_hex(&sig.key_id),
            });
        }
        let digest;
        let signed: &[u8] = match sig.alg {
            ALG_PREHASHED => {
                digest = blake2::Blake2b512::digest(message);
                digest.as_slice()
            }
            ALG_ED => message,
            _ => return Err(SignatureError::UnsupportedAlgorithm),
        };
        self.key
            .verify_strict(signed, &sig.signature)
            .map_err(|_| SignatureError::Invalid)?;
        let mut global = sig.signature.to_bytes().to_vec();
        global.extend_from_slice(sig.trusted_comment.as_bytes());
        self.key
            .verify_strict(&global, &sig.global_signature)
            .map_err(|_| SignatureError::Invalid)
    }
}

/// A parsed minisign signature file (`.minisig`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureBox {
    untrusted_comment: String,
    alg: [u8; 2],
    key_id: [u8; 8],
    signature: Signature,
    trusted_comment: String,
    global_signature: Signature,
}

impl SignatureBox {
    pub fn parse(text: &str) -> Result<Self, SignatureError> {
        let mut it = lines(text);
        let untrusted = it.next().ok_or(SignatureError::Malformed("signature"))?;
        let untrusted_comment = untrusted
            .strip_prefix(UNTRUSTED_PREFIX)
            .ok_or(SignatureError::Malformed("signature"))?
            .trim()
            .to_owned();
        let raw = decode(
            it.next().ok_or(SignatureError::Malformed("signature"))?,
            "signature",
        )?;
        if raw.len() != 74 {
            return Err(SignatureError::Malformed("signature"));
        }
        let trusted_line = it.next().ok_or(SignatureError::Malformed("signature"))?;
        let trusted_comment = trusted_line
            .strip_prefix(TRUSTED_PREFIX)
            .ok_or(SignatureError::Malformed("trusted comment"))?
            .to_owned();
        let global = decode(
            it.next().ok_or(SignatureError::Malformed("signature"))?,
            "global signature",
        )?;
        if it.next().is_some() {
            return Err(SignatureError::Malformed("signature"));
        }
        let global_signature = Signature::from_slice(&global)
            .map_err(|_| SignatureError::Malformed("global signature"))?;
        let mut alg = [0u8; 2];
        alg.copy_from_slice(&raw[..2]);
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&raw[2..10]);
        let signature = Signature::from_slice(&raw[10..74])
            .map_err(|_| SignatureError::Malformed("signature"))?;
        Ok(Self {
            untrusted_comment,
            alg,
            key_id,
            signature,
            trusted_comment,
            global_signature,
        })
    }

    /// The trusted comment (covered by the global signature).
    pub fn trusted_comment(&self) -> &str {
        &self.trusted_comment
    }

    /// Contents of a `.minisig` file.
    pub fn to_file_string(&self) -> String {
        let mut raw = Vec::with_capacity(74);
        raw.extend_from_slice(&self.alg);
        raw.extend_from_slice(&self.key_id);
        raw.extend_from_slice(&self.signature.to_bytes());
        format!(
            "{UNTRUSTED_PREFIX} {}\n{}\n{TRUSTED_PREFIX}{}\n{}\n",
            self.untrusted_comment,
            B64.encode(raw),
            self.trusted_comment,
            B64.encode(self.global_signature.to_bytes())
        )
    }
}

/// Ed25519 signing key with its minisign key id. Never log it.
pub struct SecretKey {
    key_id: [u8; 8],
    key: SigningKey,
}

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretKey")
            .field("key_id", &key_id_hex(&self.key_id))
            .finish_non_exhaustive()
    }
}

impl SecretKey {
    /// New random key (OS randomness).
    pub fn generate() -> Result<Self, SignatureError> {
        let mut seed = [0u8; 32];
        let mut key_id = [0u8; 8];
        getrandom::fill(&mut seed).map_err(|_| SignatureError::Randomness)?;
        getrandom::fill(&mut key_id).map_err(|_| SignatureError::Randomness)?;
        Ok(Self::from_seed(key_id, seed))
    }

    pub fn from_seed(key_id: [u8; 8], seed: [u8; 32]) -> Self {
        Self {
            key_id,
            key: SigningKey::from_bytes(&seed),
        }
    }

    pub fn public_key(&self) -> PublicKey {
        PublicKey {
            key_id: self.key_id,
            key: self.key.verifying_key(),
        }
    }

    /// Parses an unencrypted minisign secret key file (or its base64 line).
    pub fn parse(text: &str) -> Result<Self, SignatureError> {
        let line = lines(text)
            .find(|l| !l.starts_with(UNTRUSTED_PREFIX) && !l.starts_with('#'))
            .ok_or(SignatureError::Malformed("secret key"))?;
        let raw = decode(line, "secret key")?;
        if raw.len() != SECRET_KEY_LEN {
            return Err(SignatureError::Malformed("secret key"));
        }
        if raw[..2] != ALG_ED || raw[4..6] != CHK_B2 {
            return Err(SignatureError::UnsupportedAlgorithm);
        }
        if raw[2..4] != KDF_NONE {
            return Err(SignatureError::EncryptedSecretKey);
        }
        let keynum = &raw[54..];
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&keynum[..8]);
        let sk = &keynum[8..72];
        if checksum(&key_id, sk).as_slice() != &keynum[72..104] {
            return Err(SignatureError::BadChecksum);
        }
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&sk[..32]);
        let key = Self::from_seed(key_id, seed);
        if key.key.verifying_key().as_bytes() != &sk[32..64] {
            return Err(SignatureError::BadChecksum);
        }
        Ok(key)
    }

    /// Contents of an unencrypted minisign secret key file (keep it secret).
    pub fn to_file_string(&self) -> String {
        let mut sk = Vec::with_capacity(64);
        sk.extend_from_slice(&self.key.to_bytes());
        sk.extend_from_slice(self.key.verifying_key().as_bytes());
        let mut raw = Vec::with_capacity(SECRET_KEY_LEN);
        raw.extend_from_slice(&ALG_ED);
        raw.extend_from_slice(&KDF_NONE);
        raw.extend_from_slice(&CHK_B2);
        raw.extend_from_slice(&[0u8; 32 + 8 + 8]);
        raw.extend_from_slice(&self.key_id);
        raw.extend_from_slice(&sk);
        raw.extend_from_slice(&checksum(&self.key_id, &sk));
        format!(
            "{UNTRUSTED_PREFIX} minisign secret key (unencrypted)\n{}\n",
            B64.encode(raw)
        )
    }

    /// Signs `message` (prehashed `ED` algorithm, the minisign default).
    pub fn sign(&self, message: &[u8], trusted_comment: &str) -> SignatureBox {
        let digest = blake2::Blake2b512::digest(message);
        let signature = self.key.sign(&digest);
        // A trusted comment is a single line.
        let trusted_comment = trusted_comment.replace(['\r', '\n'], " ");
        let mut global = signature.to_bytes().to_vec();
        global.extend_from_slice(trusted_comment.as_bytes());
        let global_signature = self.key.sign(&global);
        SignatureBox {
            untrusted_comment: format!(
                "signature from hermes-release secret key {}",
                key_id_hex(&self.key_id)
            ),
            alg: ALG_PREHASHED,
            key_id: self.key_id,
            signature,
            trusted_comment,
            global_signature,
        }
    }
}

fn checksum(key_id: &[u8; 8], sk: &[u8]) -> [u8; 32] {
    let mut h = blake2::Blake2b::<U32>::new();
    h.update(ALG_ED);
    h.update(key_id);
    h.update(sk);
    h.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SecretKey {
        SecretKey::generate().unwrap()
    }

    #[test]
    fn sign_and_verify_roundtrip_through_text() {
        let sk = key();
        let pk = PublicKey::parse(&sk.public_key().to_file_string()).unwrap();
        let sig = sk.sign(b"hello", "version:1.2.3");
        let parsed = SignatureBox::parse(&sig.to_file_string()).unwrap();
        assert_eq!(parsed, sig);
        pk.verify(b"hello", &parsed).unwrap();
        assert_eq!(parsed.trusted_comment(), "version:1.2.3");
    }

    #[test]
    fn rejects_tampered_message_comment_and_wrong_key() {
        let sk = key();
        let pk = sk.public_key();
        let sig = sk.sign(b"hello", "ok");
        assert_eq!(pk.verify(b"hellO", &sig), Err(SignatureError::Invalid));

        let text = sig
            .to_file_string()
            .replace("trusted comment: ok", "trusted comment: evil");
        let tampered = SignatureBox::parse(&text).unwrap();
        assert_eq!(pk.verify(b"hello", &tampered), Err(SignatureError::Invalid));

        let other = key();
        assert!(matches!(
            other.public_key().verify(b"hello", &sig),
            Err(SignatureError::KeyIdMismatch { .. })
        ));
        // Same key id, different key: still rejected.
        let impostor = SecretKey::from_seed(sk.key_id, [7u8; 32]);
        let forged = impostor.sign(b"hello", "ok");
        assert_eq!(pk.verify(b"hello", &forged), Err(SignatureError::Invalid));
    }

    #[test]
    fn secret_key_file_roundtrip_and_checksum() {
        let sk = key();
        let text = sk.to_file_string();
        let back = SecretKey::parse(&text).unwrap();
        assert_eq!(back.public_key(), sk.public_key());

        let line = text.lines().nth(1).unwrap();
        let mut raw = B64.decode(line).unwrap();
        raw[100] ^= 1;
        assert_eq!(
            SecretKey::parse(&B64.encode(&raw)).unwrap_err(),
            SignatureError::BadChecksum
        );
        raw[100] ^= 1;
        raw[2..4].copy_from_slice(b"Sc");
        assert_eq!(
            SecretKey::parse(&B64.encode(&raw)).unwrap_err(),
            SignatureError::EncryptedSecretKey
        );
    }

    #[test]
    fn verifies_legacy_non_prehashed_signatures() {
        // `Ed` signatures sign the raw message (minisign -l / older versions).
        let sk = key();
        let signature = sk.key.sign(b"legacy");
        let mut global = signature.to_bytes().to_vec();
        global.extend_from_slice(b"c");
        let sig = SignatureBox {
            untrusted_comment: "x".into(),
            alg: ALG_ED,
            key_id: sk.key_id,
            signature,
            trusted_comment: "c".into(),
            global_signature: sk.key.sign(&global),
        };
        sk.public_key().verify(b"legacy", &sig).unwrap();
    }

    #[test]
    fn rejects_garbage() {
        assert!(PublicKey::parse("").is_err());
        assert!(PublicKey::parse("untrusted comment: x\nnot base64!").is_err());
        assert!(
            SignatureBox::parse("untrusted comment: x\nAAAA\ntrusted comment: y\nAAAA").is_err()
        );
        assert!(SignatureBox::parse("garbage").is_err());
    }
}
