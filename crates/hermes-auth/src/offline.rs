//! Offline accounts (docs/03 §1.9).

use md5::{Digest, Md5};
use uuid::Uuid;

/// `^[A-Za-z0-9_]{3,16}$` — the rule for real account names.
pub fn is_valid_offline_name(name: &str) -> bool {
    (3..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Offline UUID compatible with Java:
/// `UUID.nameUUIDFromBytes(("OfflinePlayer:" + name).getBytes(UTF_8))`.
///
/// It is the MD5 of the bytes **without a namespace**, with the version (3) and variant (IETF)
/// bits set — unlike `Uuid::new_v3`, which prepends a namespace.
pub fn offline_uuid(name: &str) -> Uuid {
    let mut hasher = Md5::new();
    hasher.update(b"OfflinePlayer:");
    hasher.update(name.as_bytes());
    let mut bytes: [u8; 16] = hasher.finalize().into();
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_java_name_uuid_from_bytes() {
        // Values produced by `java.util.UUID.nameUUIDFromBytes` (OpenJDK 25).
        let vectors = [
            ("Notch", "b50ad385-829d-3141-a216-7e7d7539ba7f"),
            ("jeb_", "a762f560-4fce-3236-812a-b80efff0b62b"),
            ("Steve", "5627dd98-e6be-3c21-b8a8-e92344183641"),
            ("Alex_123", "5c995877-5604-38b5-a324-955d363b6c5d"),
            ("abc", "3d5cec06-bd15-31fa-982f-5dac8c06f1c7"),
        ];
        for (name, expected) in vectors {
            let u = offline_uuid(name);
            assert_eq!(u.to_string(), expected, "{name}");
            assert_eq!(u.get_version_num(), 3);
        }
        assert_ne!(offline_uuid("notch"), offline_uuid("Notch"));
        assert_ne!(offline_uuid("Notch"), Uuid::new_v3(&Uuid::NAMESPACE_OID, b"OfflinePlayer:Notch"));
    }

    #[test]
    fn name_validation() {
        for ok in ["abc", "Player_123", "ABCDEFGHIJKLMNOP"] {
            assert!(is_valid_offline_name(ok), "{ok}");
        }
        for bad in ["ab", "ABCDEFGHIJKLMNOPQ", "name with space", "Jo\u{e3}o", "a-b-c", ""] {
            assert!(!is_valid_offline_name(bad), "{bad}");
        }
    }
}
