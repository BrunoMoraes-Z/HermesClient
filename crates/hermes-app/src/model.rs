//! View models: what the screens render. Today they are filled by [`crate::mock`]; the domain
//! integration (hermes-instance, hermes-launch, hermes-platforms...) will build the same types.

use gpui_kit::assets::IconName;
use hermes_core::{LoaderKind, SandboxProfile};
use hermes_theme::Rgba;

/// Instance art: a Lucide glyph over a two-color gradient (art is exempt from theme tokens).
#[derive(Debug, Clone)]
pub struct InstanceArt {
    pub glyph: IconName,
    pub from: Rgba,
    pub to: Rgba,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InstanceStatus {
    Idle,
    Running,
    UpdateAvailable { version: String },
    /// 0.0..=1.0
    Installing { progress: f32 },
    Alerts { count: u32 },
}

#[derive(Debug, Clone)]
pub struct Group {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct InstanceVm {
    pub id: String,
    pub name: String,
    pub group: String,
    pub loader: LoaderKind,
    pub loader_version: String,
    pub mc_version: String,
    pub java: u32,
    pub art: InstanceArt,
    pub status: InstanceStatus,
    /// Total play time (seconds). `None` while never launched/installing.
    pub play_secs: Option<u64>,
    /// Days since the last session (0 = today). `None` = never played.
    pub last_played_days: Option<u32>,
    pub last_session_secs: u64,
    pub sessions: u32,
    pub sandbox: SandboxProfile,
    /// Scanner result: `false` shows the red shield.
    pub sandbox_ok: bool,
}

impl InstanceVm {
    pub fn play_hours(&self) -> u64 {
        self.play_secs.unwrap_or(0) / 3600
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentSource {
    Modrinth,
    CurseForge,
    Local,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ContentStatus {
    Verified,
    UpdateAvailable,
    Unverified,
}

#[derive(Debug, Clone)]
pub struct ModVm {
    pub name: String,
    pub author: Option<String>,
    pub version: Option<String>,
    pub source: ContentSource,
    pub status: ContentStatus,
    pub enabled: bool,
    pub glyph: IconName,
    pub color: Rgba,
}

/// A game session in progress (pill in the top bar).
#[derive(Debug, Clone)]
pub struct RunningSession {
    pub instance_id: String,
    pub instance_name: String,
    pub started_at: String,
}

#[derive(Debug, Clone)]
pub struct TaskVm {
    pub title: String,
    pub detail: String,
    /// `None` = finished.
    pub progress: Option<f32>,
}

/// Library summary shown under the page title.
#[derive(Debug, Clone)]
pub struct LibrarySummary {
    pub disk_gb: f64,
}
