//! `LaunchPlan`: contract between `hermes-launch` (producer) and `hermes-sandbox` (executor).
//! See `docs/01-architecture.md` §6.11.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{InstanceId, SecretString};

/// Command-line argument. `Secret` is masked in logs and serialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Arg {
    Plain(String),
    Secret(SecretString),
}

impl Arg {
    pub fn plain(s: impl Into<String>) -> Self {
        Self::Plain(s.into())
    }

    /// Real value (only for building the process).
    pub fn expose(&self) -> &str {
        match self {
            Self::Plain(s) => s,
            Self::Secret(s) => s.expose(),
        }
    }

    /// Value for display/logging.
    pub fn display(&self) -> &str {
        match self {
            Self::Plain(s) => s,
            Self::Secret(_) => SecretString::MASK,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FsGrants {
    /// java/, libraries/, assets/, versions/, natives/, `.minecraft/mods`.
    pub read_only: Vec<PathBuf>,
    /// `<instance>/.minecraft` (except read-only subfolders).
    pub read_write: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct NetworkIntent {
    /// Hosts the game needs (Mojang session, listed servers); used by the `ServerList` policy.
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogFormat {
    Log4jXml,
    PlainText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchPlan {
    pub instance: InstanceId,
    pub java: PathBuf,
    pub jvm_args: Vec<Arg>,
    pub main_class: String,
    pub game_args: Vec<Arg>,
    /// gameDir (`<instance>/.minecraft`).
    pub cwd: PathBuf,
    /// Minimal environment: the process does NOT inherit the launcher environment.
    pub env: BTreeMap<String, String>,
    pub fs: FsGrants,
    pub network: NetworkIntent,
    pub log_format: LogFormat,
}

impl LaunchPlan {
    /// Full command line with secrets masked (for "Export launch command").
    pub fn display_command(&self) -> String {
        let mut parts = vec![self.java.display().to_string()];
        parts.extend(self.jvm_args.iter().map(|a| a.display().to_owned()));
        parts.push(self.main_class.clone());
        parts.extend(self.game_args.iter().map(|a| a.display().to_owned()));
        parts.join(" ")
    }
}
