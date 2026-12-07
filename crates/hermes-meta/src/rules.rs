//! Library and argument rules (`rules: [{ action, os?, features? }]`).
//!
//! Semantics (`docs/01-architecture.md` §6.3): no rules → allowed. With rules, start
//! disallowed and walk them in order; every matching rule sets the result to its `action`;
//! the last match wins.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleAction {
    Allow,
    Disallow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OsRule {
    /// `windows`, `osx`, `linux`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Regex over the OS version (e.g. `^10\.5\.\d$`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// E.g. `x86` (32-bit JVM).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub action: RuleAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<OsRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<BTreeMap<String, bool>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OsName {
    Windows,
    Osx,
    Linux,
    Other,
}

impl OsName {
    pub fn current() -> Self {
        match std::env::consts::OS {
            "windows" => Self::Windows,
            "macos" => Self::Osx,
            "linux" => Self::Linux,
            _ => Self::Other,
        }
    }

    /// Name used in version JSONs (`os.name` and `natives` keys).
    pub fn as_meta_str(self) -> Option<&'static str> {
        match self {
            Self::Windows => Some("windows"),
            Self::Osx => Some("osx"),
            Self::Linux => Some("linux"),
            Self::Other => None,
        }
    }

    fn matches(self, name: &str) -> bool {
        match self {
            Self::Windows => name == "windows",
            Self::Osx => name == "osx" || name == "macos",
            Self::Linux => name == "linux",
            Self::Other => false,
        }
    }
}

/// Architecture of the JVM that will run the game (usually the OS architecture).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Arch {
    X86,
    X86_64,
    Arm,
    Aarch64,
    Other,
}

impl Arch {
    pub fn current() -> Self {
        match std::env::consts::ARCH {
            "x86" => Self::X86,
            "x86_64" => Self::X86_64,
            "arm" => Self::Arm,
            "aarch64" => Self::Aarch64,
            _ => Self::Other,
        }
    }

    /// Value of `${arch}` in native classifiers (`natives-windows-${arch}`).
    pub fn bits(self) -> &'static str {
        match self {
            Self::X86 | Self::Arm => "32",
            _ => "64",
        }
    }

    /// Equivalent names accepted in `os.arch` (JVM `os.arch` values and aliases).
    fn aliases(self) -> &'static [&'static str] {
        match self {
            Self::X86 => &["x86", "i386", "i486", "i586", "i686"],
            Self::X86_64 => &["x86_64", "amd64", "x64"],
            Self::Arm => &["arm", "arm32"],
            Self::Aarch64 => &["aarch64", "arm64", "aarch_64"],
            Self::Other => &[],
        }
    }

    fn matches(self, arch: &str) -> bool {
        self.aliases().iter().any(|a| a.eq_ignore_ascii_case(arch))
    }

    /// Architecture named by an LWJGL 3 classifier suffix (`natives-windows-arm64`).
    /// `None` when the classifier has no architecture suffix.
    pub(crate) fn from_classifier_suffix(classifier: &str) -> Option<Self> {
        let last = classifier.rsplit('-').next()?;
        match last {
            "x86" => Some(Self::X86),
            "x86_64" | "x64" | "amd64" => Some(Self::X86_64),
            "arm64" | "aarch64" | "aarch_64" => Some(Self::Aarch64),
            "arm32" => Some(Self::Arm),
            _ => None,
        }
    }
}

/// Known argument features (seen in 1.20+ and 26.x).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Features {
    pub is_demo_user: bool,
    pub has_custom_resolution: bool,
    pub has_quick_plays_support: bool,
    pub is_quick_play_singleplayer: bool,
    pub is_quick_play_multiplayer: bool,
    pub is_quick_play_realms: bool,
    /// Additional/future features. Missing ones count as `false`.
    pub extra: BTreeMap<String, bool>,
}

impl Features {
    pub fn get(&self, name: &str) -> bool {
        match name {
            "is_demo_user" => self.is_demo_user,
            "has_custom_resolution" => self.has_custom_resolution,
            "has_quick_plays_support" => self.has_quick_plays_support,
            "is_quick_play_singleplayer" => self.is_quick_play_singleplayer,
            "is_quick_play_multiplayer" => self.is_quick_play_multiplayer,
            "is_quick_play_realms" => self.is_quick_play_realms,
            other => self.extra.get(other).copied().unwrap_or(false),
        }
    }
}

/// Environment rules are evaluated against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleContext {
    pub os: OsName,
    /// OS version (the JVM's `os.version`, e.g. `10.0`, `14.2.1`). `None` → rules with
    /// `os.version` never match.
    pub os_version: Option<String>,
    pub arch: Arch,
    pub features: Features,
}

impl RuleContext {
    pub fn new(os: OsName, arch: Arch) -> Self {
        Self {
            os,
            os_version: None,
            arch,
            features: Features::default(),
        }
    }

    /// OS and architecture of the current process, no features and no OS version.
    pub fn current() -> Self {
        Self::new(OsName::current(), Arch::current())
    }

    pub fn with_features(mut self, features: Features) -> Self {
        self.features = features;
        self
    }

    pub fn with_os_version(mut self, version: impl Into<String>) -> Self {
        self.os_version = Some(version.into());
        self
    }
}

impl Rule {
    /// Whether the rule matches the context (regardless of its `action`).
    pub fn matches(&self, ctx: &RuleContext) -> bool {
        if let Some(os) = &self.os {
            if let Some(name) = &os.name
                && !ctx.os.matches(name)
            {
                return false;
            }
            if let Some(arch) = &os.arch
                && !ctx.arch.matches(arch)
            {
                return false;
            }
            if let Some(pattern) = &os.version {
                let Some(actual) = &ctx.os_version else {
                    return false;
                };
                match regex::Regex::new(pattern) {
                    Ok(re) if re.is_match(actual) => {}
                    Ok(_) => return false,
                    Err(e) => {
                        tracing::warn!(pattern, error = %e, "invalid os.version regex; rule ignored");
                        return false;
                    }
                }
            }
        }
        if let Some(features) = &self.features
            && features
                .iter()
                .any(|(name, wanted)| ctx.features.get(name) != *wanted)
        {
            return false;
        }
        true
    }
}

/// Evaluates a rule list. Empty list → allowed.
pub fn rules_allow(rules: &[Rule], ctx: &RuleContext) -> bool {
    if rules.is_empty() {
        return true;
    }
    let mut allowed = false;
    for rule in rules {
        if rule.matches(ctx) {
            allowed = rule.action == RuleAction::Allow;
        }
    }
    allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(json: &str) -> Vec<Rule> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn empty_allows() {
        assert!(rules_allow(
            &[],
            &RuleContext::new(OsName::Linux, Arch::X86_64)
        ));
    }

    #[test]
    fn allow_then_disallow_osx() {
        let r = rules(r#"[{"action":"allow"},{"action":"disallow","os":{"name":"osx"}}]"#);
        assert!(rules_allow(
            &r,
            &RuleContext::new(OsName::Windows, Arch::X86_64)
        ));
        assert!(rules_allow(
            &r,
            &RuleContext::new(OsName::Linux, Arch::X86_64)
        ));
        assert!(!rules_allow(
            &r,
            &RuleContext::new(OsName::Osx, Arch::Aarch64)
        ));
    }

    #[test]
    fn os_version_regex() {
        let r = rules(r#"[{"action":"allow","os":{"name":"osx","version":"^10\\.5\\.\\d$"}}]"#);
        let mac = RuleContext::new(OsName::Osx, Arch::X86_64);
        assert!(!rules_allow(&r, &mac));
        assert!(rules_allow(&r, &mac.clone().with_os_version("10.5.8")));
        assert!(!rules_allow(&r, &mac.with_os_version("14.2")));
    }

    #[test]
    fn arch_x86() {
        let r = rules(r#"[{"action":"allow","os":{"arch":"x86"}}]"#);
        assert!(rules_allow(
            &r,
            &RuleContext::new(OsName::Windows, Arch::X86)
        ));
        assert!(!rules_allow(
            &r,
            &RuleContext::new(OsName::Windows, Arch::X86_64)
        ));
    }

    #[test]
    fn features() {
        let r = rules(r#"[{"action":"allow","features":{"has_custom_resolution":true}}]"#);
        let ctx = RuleContext::new(OsName::Linux, Arch::X86_64);
        assert!(!rules_allow(&r, &ctx));
        let ctx = ctx.with_features(Features {
            has_custom_resolution: true,
            ..Default::default()
        });
        assert!(rules_allow(&r, &ctx));
        let unknown = rules(r#"[{"action":"allow","features":{"future_thing":true}}]"#);
        assert!(!rules_allow(&unknown, &ctx));
    }
}
