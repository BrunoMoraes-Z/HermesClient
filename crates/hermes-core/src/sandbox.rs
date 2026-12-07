//! Per-instance sandbox policy (see `docs/02-sandbox.md`).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxProfile {
    Strict,
    #[default]
    Balanced,
    /// No isolation: requires explicit confirmation in the UI.
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NetworkPolicy {
    /// All network access allowed.
    AllowAll,
    /// Only Mojang/Microsoft services + listed servers (on Windows requires the helper service).
    ServerList,
    /// No network (offline mode).
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraMount {
    pub host_path: PathBuf,
    /// Path relative to the gameDir.
    pub game_path: PathBuf,
    pub mode: MountMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MountMode {
    ReadOnly,
    WriteOnly,
    ReadWrite,
}

/// Effective resolved policy (profile + individual overrides).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxPolicy {
    pub profile: SandboxProfile,
    pub network: NetworkPolicy,
    pub microphone: Permission,
    pub server_resource_packs: Permission,
    pub clipboard: Permission,
    pub open_links: Permission,
    /// Always `false` except for the `Off` profile.
    pub allow_child_processes: bool,
    pub extra_mounts: Vec<ExtraMount>,
    /// Job Object memory limit (MiB). `None` = Xmx + a margin computed by the launcher.
    pub memory_limit_mb: Option<u64>,
}

impl SandboxPolicy {
    pub fn for_profile(profile: SandboxProfile) -> Self {
        match profile {
            SandboxProfile::Strict => Self {
                profile,
                network: NetworkPolicy::ServerList,
                microphone: Permission::Deny,
                server_resource_packs: Permission::Deny,
                clipboard: Permission::Deny,
                open_links: Permission::Deny,
                allow_child_processes: false,
                extra_mounts: vec![],
                memory_limit_mb: None,
            },
            SandboxProfile::Balanced => Self {
                profile,
                network: NetworkPolicy::AllowAll,
                microphone: Permission::Deny,
                server_resource_packs: Permission::Ask,
                clipboard: Permission::Ask,
                open_links: Permission::Ask,
                allow_child_processes: false,
                extra_mounts: vec![],
                memory_limit_mb: None,
            },
            SandboxProfile::Off => Self {
                profile,
                network: NetworkPolicy::AllowAll,
                microphone: Permission::Allow,
                server_resource_packs: Permission::Allow,
                clipboard: Permission::Allow,
                open_links: Permission::Allow,
                allow_child_processes: true,
                extra_mounts: vec![],
                memory_limit_mb: None,
            },
        }
    }
}
