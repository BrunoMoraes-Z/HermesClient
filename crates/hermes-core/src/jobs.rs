use serde::{Deserialize, Serialize};

use crate::i18n::Message;
use crate::{InstanceId, Stage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct JobId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobKind {
    InstallInstance,
    ImportPack,
    UpdateContent,
    InstallJava,
    Launch,
    Scan,
    Refresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResourceClass {
    Network,
    Disk,
    Cpu,
    Launch,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// 0.0..=1.0 when known.
    pub fraction: Option<f32>,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub items_done: u32,
    pub items_total: u32,
}

/// Error ready to be shown to the user (localized by the UI), with suggested actions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserFacingError {
    pub title: Message,
    pub message: Message,
    pub actions: Vec<ErrorAction>,
    /// Technical detail (English, no secrets) for "copy details".
    pub technical: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorAction {
    Retry,
    OpenLogs,
    OpenFolder,
    OpenUrl(String),
    ManualDownload { url: String, file_name: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum JobState {
    Queued,
    Running { stage: Stage, progress: Progress },
    Retrying { attempt: u32, last_error: String },
    Paused,
    Succeeded,
    Failed { error: UserFacingError, retryable: bool },
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobSpec {
    pub kind: JobKind,
    pub title: String,
    pub instance: Option<InstanceId>,
    pub class: ResourceClass,
}
