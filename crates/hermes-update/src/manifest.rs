//! The release manifest (`latest.json`) published next to every release and signed with minisign
//! (`latest.json.minisig`). Format documented in `docs/06-release.md`.

use std::collections::BTreeMap;

use hermes_core::UpdateChannel;
use semver::Version;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::UpdateError;

/// Current manifest schema.
pub const MANIFEST_SCHEMA: u32 = 1;
/// Asset names on the GitHub release.
pub const MANIFEST_FILE: &str = "latest.json";
pub const SIGNATURE_FILE: &str = "latest.json.minisig";
/// Upper bound for a downloadable package (defence against absurd manifests).
pub const MAX_ASSET_SIZE: u64 = 1024 * 1024 * 1024;
const MAX_NOTES_CHARS: usize = 64 * 1024;

/// Platform id used as key in [`Manifest::platforms`]: `<os>-<arch>` (`windows-x86_64`, `linux-aarch64`...).
pub fn current_platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Wire format of `latest.json`. Unknown fields are ignored (forward compatibility).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    /// SemVer without the `v` prefix (`0.2.0`, `0.3.0-beta.1`).
    pub version: String,
    pub channel: UpdateChannel,
    /// RFC 3339 publication time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pub_date: Option<String>,
    /// RFC 3339 time after which clients refuse the manifest (protects against freeze attacks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    /// Release notes (Markdown, shown as plain text).
    #[serde(default)]
    pub notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes_url: Option<String>,
    /// Packages per platform id ([`current_platform`]).
    pub platforms: BTreeMap<String, PlatformAssets>,
}

/// Packages for one platform.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformAssets {
    /// Installer (Windows: NSIS setup `.exe`, supports `/S`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installer: Option<Asset>,
    /// Portable archive (`.zip` with the executable at its root).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portable: Option<Asset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub url: String,
    pub size: u64,
    /// Lowercase hex SHA-256.
    pub sha256: String,
}

/// A manifest that passed every check (signature verified by the caller before parsing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: Version,
    pub channel: UpdateChannel,
    pub notes: String,
    pub notes_url: Option<String>,
    pub pub_date: Option<OffsetDateTime>,
    /// Packages for this platform (`None` when the release has none for it).
    pub assets: Option<PlatformAssets>,
}

impl Manifest {
    pub fn from_slice(bytes: &[u8]) -> Result<Self, UpdateError> {
        serde_json::from_slice(bytes).map_err(|e| UpdateError::InvalidManifest(e.to_string()))
    }

    /// Validates the manifest for `channel` at time `now`, keeping the assets of `platform`.
    pub fn validate(
        self,
        channel: UpdateChannel,
        platform: &str,
        now: OffsetDateTime,
    ) -> Result<UpdateInfo, UpdateError> {
        let bad = |m: &str| UpdateError::InvalidManifest(m.to_owned());
        if self.schema != MANIFEST_SCHEMA {
            return Err(UpdateError::UnsupportedManifest(self.schema));
        }
        let version = Version::parse(&self.version).map_err(|_| bad("version is not SemVer"))?;
        // The manifest's own channel must match its version, and a stable client never takes a pre-release.
        if (self.channel == UpdateChannel::Stable) != version.pre.is_empty() {
            return Err(bad("channel does not match the version"));
        }
        if channel == UpdateChannel::Stable && !version.pre.is_empty() {
            return Err(UpdateError::ChannelMismatch);
        }
        if let Some(exp) = &self.expires {
            let exp =
                OffsetDateTime::parse(exp, &Rfc3339).map_err(|_| bad("expires is not RFC 3339"))?;
            if exp <= now {
                return Err(UpdateError::ManifestExpired);
            }
        }
        let pub_date = match &self.pub_date {
            Some(d) => Some(
                OffsetDateTime::parse(d, &Rfc3339).map_err(|_| bad("pub_date is not RFC 3339"))?,
            ),
            None => None,
        };
        if self.notes.chars().count() > MAX_NOTES_CHARS {
            return Err(bad("notes too long"));
        }
        if let Some(u) = &self.notes_url {
            check_url(u)?;
        }
        let assets = self.platforms.get(platform).cloned();
        if let Some(a) = &assets {
            for asset in [&a.installer, &a.portable].into_iter().flatten() {
                asset.check()?;
            }
        }
        Ok(UpdateInfo {
            version,
            channel: self.channel,
            notes: self.notes,
            notes_url: self.notes_url,
            pub_date,
            assets,
        })
    }
}

impl Asset {
    fn check(&self) -> Result<(), UpdateError> {
        check_url(&self.url)?;
        if self.size == 0 || self.size > MAX_ASSET_SIZE {
            return Err(UpdateError::InvalidManifest(
                "asset size out of range".into(),
            ));
        }
        if self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(UpdateError::InvalidManifest(
                "sha256 must be 64 lowercase hex digits".into(),
            ));
        }
        Ok(())
    }
}

/// HTTPS only; plain HTTP is accepted for loopback hosts (local test servers).
pub(crate) fn check_url(raw: &str) -> Result<(), UpdateError> {
    let u = url::Url::parse(raw)
        .map_err(|_| UpdateError::InvalidManifest(format!("invalid URL {raw}")))?;
    let loopback = matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    match u.scheme() {
        "https" => Ok(()),
        "http" if loopback => Ok(()),
        _ => Err(UpdateError::InvalidManifest(format!(
            "URL must use https: {raw}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset() -> Asset {
        Asset {
            url: "https://example.org/a.exe".into(),
            size: 10,
            sha256: "a".repeat(64),
        }
    }

    fn manifest(version: &str, channel: UpdateChannel) -> Manifest {
        let mut platforms = BTreeMap::new();
        platforms.insert(
            "windows-x86_64".into(),
            PlatformAssets {
                installer: Some(asset()),
                portable: None,
            },
        );
        Manifest {
            schema: 1,
            version: version.into(),
            channel,
            pub_date: Some("2026-12-01T00:00:00Z".into()),
            expires: None,
            notes: "notes".into(),
            notes_url: None,
            platforms,
        }
    }

    fn now() -> OffsetDateTime {
        OffsetDateTime::parse("2026-12-07T00:00:00Z", &Rfc3339).unwrap()
    }

    #[test]
    fn valid_manifest_keeps_platform_assets() {
        let info = manifest("0.2.0", UpdateChannel::Stable)
            .validate(UpdateChannel::Stable, "windows-x86_64", now())
            .unwrap();
        assert_eq!(info.version, Version::new(0, 2, 0));
        assert!(info.assets.unwrap().installer.is_some());
        let info = manifest("0.2.0", UpdateChannel::Stable)
            .validate(UpdateChannel::Stable, "linux-x86_64", now())
            .unwrap();
        assert!(info.assets.is_none());
    }

    #[test]
    fn channel_rules() {
        // Pre-release on the stable channel: refused.
        let m = manifest("0.3.0-beta.1", UpdateChannel::Prerelease);
        assert!(matches!(
            m.clone().validate(UpdateChannel::Stable, "x", now()),
            Err(UpdateError::ChannelMismatch)
        ));
        assert!(m.validate(UpdateChannel::Prerelease, "x", now()).is_ok());
        // Inconsistent manifest (stable label on a pre-release version).
        let m = manifest("0.3.0-beta.1", UpdateChannel::Stable);
        assert!(matches!(
            m.validate(UpdateChannel::Prerelease, "x", now()),
            Err(UpdateError::InvalidManifest(_))
        ));
    }

    #[test]
    fn expiry_schema_and_assets_are_checked() {
        let mut m = manifest("0.2.0", UpdateChannel::Stable);
        m.expires = Some("2026-12-06T00:00:00Z".into());
        assert!(matches!(
            m.validate(UpdateChannel::Stable, "x", now()),
            Err(UpdateError::ManifestExpired)
        ));

        let mut m = manifest("0.2.0", UpdateChannel::Stable);
        m.schema = 2;
        assert!(matches!(
            m.validate(UpdateChannel::Stable, "x", now()),
            Err(UpdateError::UnsupportedManifest(2))
        ));

        for bad in [
            Asset {
                url: "http://example.org/a.exe".into(),
                ..asset()
            },
            Asset {
                sha256: "A".repeat(64),
                ..asset()
            },
            Asset { size: 0, ..asset() },
            Asset {
                size: MAX_ASSET_SIZE + 1,
                ..asset()
            },
        ] {
            let mut m = manifest("0.2.0", UpdateChannel::Stable);
            m.platforms.insert(
                "w".into(),
                PlatformAssets {
                    installer: None,
                    portable: Some(bad),
                },
            );
            assert!(m.validate(UpdateChannel::Stable, "w", now()).is_err());
        }
        assert!(check_url("http://127.0.0.1:8080/x").is_ok());
        assert!(check_url("file:///C:/x").is_err());
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let json =
            br#"{"schema":1,"version":"1.0.0","channel":"stable","platforms":{},"future":true}"#;
        let m = Manifest::from_slice(json).unwrap();
        assert_eq!(m.version, "1.0.0");
    }
}
