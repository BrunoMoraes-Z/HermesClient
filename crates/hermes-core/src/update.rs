//! Launcher self-update contracts shared by `hermes-update`, `hermes-store` (persisted preference)
//! and `hermes-app` (Settings → About). See `docs/06-release.md`.

use serde::{Deserialize, Serialize};

/// Release channel the launcher follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateChannel {
    /// Only stable releases (`vX.Y.Z`).
    #[default]
    Stable,
    /// Stable releases and pre-releases (`vX.Y.Z-beta.N`).
    Prerelease,
}

impl UpdateChannel {
    /// Stable identifier (`stable`, `prerelease`), also used in the release manifest.
    pub fn as_str(self) -> &'static str {
        match self {
            UpdateChannel::Stable => "stable",
            UpdateChannel::Prerelease => "prerelease",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_uses_kebab_case_ids() {
        assert_eq!(serde_json::to_string(&UpdateChannel::Prerelease).unwrap(), "\"prerelease\"");
        let c: UpdateChannel = serde_json::from_str("\"stable\"").unwrap();
        assert_eq!(c, UpdateChannel::Stable);
        assert_eq!(UpdateChannel::Prerelease.as_str(), "prerelease");
    }
}
