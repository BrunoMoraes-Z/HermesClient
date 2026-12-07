//! `version_manifest_v2.json` (piston-meta).
//!
//! Ordering: **always** by position in the manifest (Mojang lists newest first) and, as a
//! fallback, by `releaseTime`. Never by the shape of the id — ids from incompatible
//! schemes coexist (`26.3`, `26.4-rc-2`, `1.21.1`, `25w14a`, `b1.7.3`, `rd-132211`).

use std::cmp::Ordering;
use std::collections::HashMap;

use hermes_core::Message;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VersionType {
    #[default]
    Release,
    Snapshot,
    OldBeta,
    OldAlpha,
    /// Any other value (third-party profiles, future types).
    #[serde(other)]
    Other,
}

impl VersionType {
    /// Localizable label for the UI (`meta-version-type-*` in `hermes-meta.ftl`).
    pub fn label(self) -> Message {
        Message::new(match self {
            Self::Release => "meta-version-type-release",
            Self::Snapshot => "meta-version-type-snapshot",
            Self::OldBeta => "meta-version-type-old-beta",
            Self::OldAlpha => "meta-version-type-old-alpha",
            Self::Other => "meta-version-type-other",
        })
    }

    /// Value used for `${version_type}`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Snapshot => "snapshot",
            Self::OldBeta => "old_beta",
            Self::OldAlpha => "old_alpha",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Latest {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestVersion {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: VersionType,
    pub url: String,
    #[serde(default)]
    pub time: String,
    #[serde(default)]
    pub release_time: String,
    /// SHA-1 of the version JSON.
    pub sha1: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compliance_level: Option<u32>,
}

impl ManifestVersion {
    pub fn release_time_parsed(&self) -> Option<OffsetDateTime> {
        parse_time(&self.release_time)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionManifest {
    pub latest: Latest,
    /// In manifest order: newest first.
    pub versions: Vec<ManifestVersion>,
}

impl VersionManifest {
    pub fn get(&self, id: &str) -> Option<&ManifestVersion> {
        self.versions.iter().find(|v| v.id == id)
    }

    /// Position in the manifest (0 = newest).
    pub fn position(&self, id: &str) -> Option<usize> {
        self.versions.iter().position(|v| v.id == id)
    }

    pub fn latest_release(&self) -> Option<&ManifestVersion> {
        self.get(&self.latest.release)
    }

    pub fn latest_snapshot(&self) -> Option<&ManifestVersion> {
        self.get(&self.latest.snapshot)
    }

    /// Versions of the given types, in manifest order.
    pub fn filter<'a>(
        &'a self,
        types: &'a [VersionType],
    ) -> impl Iterator<Item = &'a ManifestVersion> + 'a {
        self.versions
            .iter()
            .filter(move |v| types.contains(&v.kind))
    }

    /// Compares two versions by recency: `Greater` if `a` is newer than `b`.
    /// Uses manifest position; `None` if either is missing from the manifest.
    pub fn compare(&self, a: &str, b: &str) -> Option<Ordering> {
        let pa = self.position(a)?;
        let pb = self.position(b)?;
        Some(pb.cmp(&pa))
    }

    /// Is `a` strictly newer than `b`?
    pub fn is_newer(&self, a: &str, b: &str) -> Option<bool> {
        self.compare(a, b).map(|o| o == Ordering::Greater)
    }

    /// Sorts ids newest first by manifest order. Ids missing from the manifest go last,
    /// keeping their relative order.
    pub fn sort_newest_first<S: AsRef<str>>(&self, ids: &mut [S]) {
        let index: HashMap<&str, usize> = self
            .versions
            .iter()
            .enumerate()
            .map(|(i, v)| (v.id.as_str(), i))
            .collect();
        ids.sort_by_key(|id| index.get(id.as_ref()).copied().unwrap_or(usize::MAX));
    }

    /// Sorts the manifest's own entries by `releaseTime` (newest first), keeping the
    /// original order on ties or unparsable dates. Useful after merging sources.
    pub fn sort_by_release_time(&mut self) {
        self.versions.sort_by(|a, b| {
            compare_release_time(&b.release_time, &a.release_time).unwrap_or(Ordering::Equal)
        });
    }
}

/// Parses RFC 3339 dates and also the `+0000` variant (no `:` in the offset) used by Fabric.
pub fn parse_time(s: &str) -> Option<OffsetDateTime> {
    if let Ok(t) = OffsetDateTime::parse(s, &Rfc3339) {
        return Some(t);
    }
    // `2026-12-06T23:51:26+0000` → `2026-12-06T23:51:26+00:00`
    let bytes = s.as_bytes();
    if bytes.len() > 5 {
        let (head, off) = s.split_at(s.len() - 5);
        let ob = off.as_bytes();
        if (ob[0] == b'+' || ob[0] == b'-') && ob[1..].iter().all(u8::is_ascii_digit) {
            let fixed = format!("{head}{}:{}", &off[..3], &off[3..]);
            return OffsetDateTime::parse(&fixed, &Rfc3339).ok();
        }
    }
    None
}

/// Compares two `releaseTime` values (`Greater` if `a` is later).
pub fn compare_release_time(a: &str, b: &str) -> Option<Ordering> {
    Some(parse_time(a)?.cmp(&parse_time(b)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_fabric_offset() {
        assert!(parse_time("2026-12-06T23:51:26+0000").is_some());
        assert!(parse_time("2024-08-08T12:24:45+00:00").is_some());
        assert!(parse_time("garbage").is_none());
    }
}
