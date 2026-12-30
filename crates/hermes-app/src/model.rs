//! View models: what the screens render. Built by the services layer ([`crate::services`]) from
//! the domain crates, or by [`crate::mock`] in mock mode.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use hermes_core::instance::BedrockSpec;
use hermes_core::{InstanceConfig, LoaderKind, SandboxProfile};
use hermes_theme::Rgba;

/// Instance art: a Lucide glyph over a two-color gradient (art is exempt from theme tokens), or an
/// image from the icon library.
#[derive(Debug, Clone)]
pub struct InstanceArt {
    pub glyph: IconName,
    pub from: Rgba,
    pub to: Rgba,
    /// Icon image (PNG from the icon library) drawn instead of the glyph when present.
    pub image: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InstanceStatus {
    Idle,
    Running,
    UpdateAvailable {
        version: String,
    },
    /// 0.0..=1.0
    Installing {
        progress: f32,
    },
    Alerts {
        count: u32,
    },
}

#[derive(Debug, Clone)]
pub struct Group {
    /// Group id (`""` = the implicit "Ungrouped" section).
    pub id: String,
    pub name: String,
    pub collapsed: bool,
}

#[derive(Debug, Clone)]
pub struct InstanceVm {
    pub id: String,
    pub name: String,
    /// Group id (`""` = ungrouped).
    pub group: String,
    pub loader: LoaderKind,
    /// Bedrock instance (`loader`, `java` and `sandbox` do not apply). `mc_version` is then the
    /// installed game version, empty when the game is not installed.
    pub bedrock: Option<BedrockSpec>,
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
    /// Instance folder (`None` in mock mode).
    pub dir: Option<PathBuf>,
    /// The full `instance.toml` (`None` in mock mode).
    pub config: Option<Arc<InstanceConfig>>,
    /// Newer schema than supported: never written.
    pub read_only: bool,
    /// Unix timestamp of the last session start (sorting).
    pub last_played_ts: Option<i64>,
}

impl InstanceVm {
    /// The secondary line of cards and rows: `Fabric  •  1.21.1`, `Bedrock  •  26.71`.
    pub fn version_label(&self) -> String {
        match &self.bedrock {
            Some(_) if self.mc_version.is_empty() => "Bedrock".to_owned(),
            Some(_) => format!("Bedrock  •  {}", self.mc_version),
            None => format!("{}  •  {}", self.loader.display_name(), self.mc_version),
        }
    }

    pub fn play_hours(&self) -> u64 {
        self.play_secs.unwrap_or(0) / 3600
    }

    /// `<instance>/.minecraft`.
    pub fn game_dir(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(".minecraft"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentSource {
    Modrinth,
    CurseForge,
    Local,
}

/// Where the content list can get a row's real icon (`crate::services::content_icons`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ContentIconSource {
    /// Modrinth project id (`icon_url`).
    Modrinth(String),
    /// CurseForge mod id (`logo.thumbnailUrl`).
    CurseForge(u64),
    /// Only the file's own icon (jar metadata icon, `pack.png`).
    File,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ContentStatus {
    /// Hash matched a platform file.
    Verified,
    UpdateAvailable,
    /// Unknown origin (local file not found on any platform).
    Unverified,
    /// Not hashed/checked yet.
    Pending,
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
    /// Real icon source; the glyph above is the placeholder/fallback.
    pub icon: ContentIconSource,
    /// Folder kind (mods, resource packs, shader packs), for the file's own icon.
    pub kind: hermes_instance::content::ContentKind,
    /// Mod loaders the file declares (from its metadata; empty = unknown or not a mod).
    pub formats: Vec<hermes_instance::content::ModFormat>,
    /// Current path on disk (`None` in mock mode).
    pub path: Option<PathBuf>,
    /// File name without `.disabled`.
    pub file_name: String,
    pub sha1: Option<String>,
    pub sha512: Option<String>,
    pub size: u64,
    /// Newest compatible version found by the update check.
    pub update: Option<ModUpdate>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModUpdate {
    pub version_number: String,
    pub version_id: String,
    pub file_name: String,
    pub url: String,
    pub sha1: Option<String>,
    pub sha512: Option<String>,
    pub size: u64,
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
#[derive(Debug, Clone, Default)]
pub struct LibrarySummary {
    /// Disk usage of all instances (GB). `None` until measured.
    pub disk_gb: Option<f64>,
}
