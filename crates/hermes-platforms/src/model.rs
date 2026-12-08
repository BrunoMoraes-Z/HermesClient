//! Model shared by all content platforms.

use std::fmt;

use hermes_core::LoaderKind;
use hermes_core::jobs::ErrorAction;
use serde::{Deserialize, Serialize};

use crate::hashes::FileHashes;

/// Source platform (shown in the UI for attribution, `docs/03` §7.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Platform {
    Modrinth,
    CurseForge,
    Technic,
    Ftb,
}

impl Platform {
    pub fn display_name(self) -> &'static str {
        match self {
            Platform::Modrinth => "Modrinth",
            Platform::CurseForge => "CurseForge",
            Platform::Technic => "Technic",
            Platform::Ftb => "FTB",
        }
    }

    /// Short, stable identifier (icon keys, local metadata).
    pub fn slug(self) -> &'static str {
        match self {
            Platform::Modrinth => "modrinth",
            Platform::CurseForge => "curseforge",
            Platform::Technic => "technic",
            Platform::Ftb => "ftb",
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProjectType {
    Mod,
    Modpack,
    ResourcePack,
    Shader,
    DataPack,
}

impl ProjectType {
    pub const ALL: [ProjectType; 5] = [Self::Mod, Self::Modpack, Self::ResourcePack, Self::Shader, Self::DataPack];

    /// Modrinth `project_type` value.
    pub fn modrinth_slug(self) -> &'static str {
        match self {
            ProjectType::Mod => "mod",
            ProjectType::Modpack => "modpack",
            ProjectType::ResourcePack => "resourcepack",
            ProjectType::Shader => "shader",
            ProjectType::DataPack => "datapack",
        }
    }

    pub fn from_modrinth(s: &str) -> Option<Self> {
        Some(match s {
            "mod" => ProjectType::Mod,
            "modpack" => ProjectType::Modpack,
            "resourcepack" => ProjectType::ResourcePack,
            "shader" => ProjectType::Shader,
            "datapack" => ProjectType::DataPack,
            _ => return None,
        })
    }

    /// CurseForge `classId` (gameId 432).
    pub fn curseforge_class_id(self) -> u32 {
        match self {
            ProjectType::Mod => 6,
            ProjectType::Modpack => 4471,
            ProjectType::ResourcePack => 12,
            ProjectType::Shader => 6552,
            ProjectType::DataPack => 6945,
        }
    }

    pub fn from_curseforge_class(class_id: u32) -> Option<Self> {
        Some(match class_id {
            6 => ProjectType::Mod,
            4471 => ProjectType::Modpack,
            12 => ProjectType::ResourcePack,
            6552 => ProjectType::Shader,
            6945 => ProjectType::DataPack,
            _ => return None,
        })
    }

    /// Instance folder where the content is installed (modpacks are not installed as a file).
    pub fn install_folder(self) -> Option<&'static str> {
        match self {
            ProjectType::Mod => Some("mods"),
            ProjectType::ResourcePack => Some("resourcepacks"),
            ProjectType::Shader => Some("shaderpacks"),
            ProjectType::DataPack => Some("datapacks"),
            ProjectType::Modpack => None,
        }
    }
}

/// Search ordering. Mapped to `index` (Modrinth) and `sortField` (CurseForge).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchSort {
    #[default]
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}

/// Side (client/server) support of a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SideSupport {
    Required,
    Optional,
    Unsupported,
    #[default]
    Unknown,
}

impl SideSupport {
    pub fn from_modrinth(s: &str) -> Self {
        match s {
            "required" => SideSupport::Required,
            "optional" => SideSupport::Optional,
            "unsupported" => SideSupport::Unsupported,
            _ => SideSupport::Unknown,
        }
    }
}

/// Platform-independent search request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub text: String,
    pub project_type: ProjectType,
    pub game_version: Option<String>,
    pub loader: Option<LoaderKind>,
    /// Modrinth: category names (ANDed). CurseForge: numeric category ids
    /// (up to 10; non-numeric values are ignored).
    pub categories: Vec<String>,
    /// Only projects that work on the client (Modrinth `client_side` required/optional).
    pub client_side: bool,
    pub sort: SearchSort,
    pub offset: u32,
    pub limit: u32,
}

impl Default for SearchQuery {
    fn default() -> Self {
        Self {
            text: String::new(),
            project_type: ProjectType::Mod,
            game_version: None,
            loader: None,
            categories: Vec::new(),
            client_side: true,
            sort: SearchSort::Relevance,
            offset: 0,
            limit: 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub platform: Platform,
    pub id: String,
    pub slug: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub project_type: Option<ProjectType>,
    pub icon_url: Option<String>,
    pub downloads: u64,
    pub follows: u64,
    pub categories: Vec<String>,
    pub game_versions: Vec<String>,
    /// RFC 3339, when available.
    pub date_modified: Option<String>,
    /// Project page on the platform website ("View on site").
    pub page_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    pub offset: u32,
    pub limit: u32,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectDetails {
    pub platform: Platform,
    pub id: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    /// Long body: markdown (Modrinth) or HTML (CurseForge). Sanitize before rendering.
    pub body: Option<String>,
    pub project_type: Option<ProjectType>,
    pub authors: Vec<String>,
    pub icon_url: Option<String>,
    pub gallery: Vec<String>,
    pub categories: Vec<String>,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub downloads: u64,
    pub follows: u64,
    pub license: Option<String>,
    pub client_side: SideSupport,
    pub server_side: SideSupport,
    pub page_url: String,
    pub source_url: Option<String>,
    pub issues_url: Option<String>,
    pub wiki_url: Option<String>,
    /// CurseForge `allowModDistribution`; `None` when not applicable/unknown.
    pub allow_distribution: Option<bool>,
    pub date_updated: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReleaseChannel {
    #[default]
    Release,
    Beta,
    Alpha,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DependencyKind {
    Required,
    Optional,
    Incompatible,
    /// Already bundled in the file (jar-in-jar): do not download.
    Embedded,
    /// CurseForge `Tool`.
    Tool,
    /// CurseForge `Include`.
    Include,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependency {
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    pub file_name: Option<String>,
    pub kind: DependencyKind,
}

/// File whose author forbids third-party distribution (CurseForge `downloadUrl == null`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualDownload {
    pub platform: Platform,
    /// File page where the user downloads it in the browser.
    pub page_url: String,
    pub file_name: String,
    pub project_id: String,
    pub file_id: String,
    pub size: Option<u64>,
    /// Hashes used to match the file once it shows up in the Downloads folder.
    pub hashes: FileHashes,
    /// Destination relative to the instance (filled in modpack plans).
    pub dest_rel: Option<String>,
}

impl ManualDownload {
    pub fn to_error_action(&self) -> ErrorAction {
        ErrorAction::ManualDownload { url: self.page_url.clone(), file_name: self.file_name.clone() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionFile {
    /// `None` when distribution is blocked (see [`VersionFile::manual`]).
    pub url: Option<String>,
    pub filename: String,
    pub size: Option<u64>,
    pub hashes: FileHashes,
    pub primary: bool,
    /// Present when `url` is `None`: data for the manual download flow.
    pub manual: Option<ManualDownload>,
}

impl VersionFile {
    /// Download URL, or [`crate::PlatformError::ManualDownload`].
    pub fn download_url(&self) -> crate::Result<&str> {
        match (&self.url, &self.manual) {
            (Some(url), _) => Ok(url),
            (None, Some(m)) => Err(crate::PlatformError::ManualDownload(Box::new(m.clone()))),
            (None, None) => {
                Err(crate::PlatformError::InvalidInput(format!("file {} has no download URL", self.filename)))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectVersion {
    pub platform: Platform,
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub version_number: String,
    pub channel: ReleaseChannel,
    pub game_versions: Vec<String>,
    /// Loaders as reported by the platform (`fabric`, `neoforge`, `datapack`, `iris`…), lowercase.
    pub loaders: Vec<String>,
    /// Publication date (RFC 3339).
    pub date: String,
    pub files: Vec<VersionFile>,
    pub dependencies: Vec<Dependency>,
    pub changelog: Option<String>,
}

impl ProjectVersion {
    /// Primary file (or the first one).
    pub fn primary_file(&self) -> Option<&VersionFile> {
        self.files.iter().find(|f| f.primary).or_else(|| self.files.first())
    }

    /// Known loaders as [`LoaderKind`].
    pub fn loader_kinds(&self) -> Vec<LoaderKind> {
        self.loaders.iter().filter_map(|l| loader_from_str(l)).collect()
    }
}

/// Filter for a project's versions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionFilter {
    pub game_version: Option<String>,
    pub loader: Option<LoaderKind>,
}

/// Parses a loader name as used by Modrinth/CurseForge/manifests.
pub fn loader_from_str(s: &str) -> Option<LoaderKind> {
    Some(match s.to_ascii_lowercase().as_str() {
        "fabric" | "fabric-loader" => LoaderKind::Fabric,
        "quilt" | "quilt-loader" => LoaderKind::Quilt,
        "forge" => LoaderKind::Forge,
        "neoforge" | "neo-forge" => LoaderKind::NeoForge,
        "vanilla" | "minecraft" => LoaderKind::Vanilla,
        _ => return None,
    })
}

/// The shared dependency walk (`hermes_core::deps`) over platform versions: Modrinth
/// `required`/`optional`/`incompatible`/`embedded`, CurseForge relation types 3/2/5/1 (Tool and
/// Include need no download).
impl hermes_core::deps::DepVersion for ProjectVersion {
    fn project_id(&self) -> &str {
        &self.project_id
    }

    fn dependency_refs(&self) -> Vec<(hermes_core::deps::DepKind, hermes_core::deps::DepRef)> {
        use hermes_core::deps::{DepKind, DepRef};
        self.dependencies
            .iter()
            .map(|d| {
                let kind = match d.kind {
                    DependencyKind::Required => DepKind::Required,
                    DependencyKind::Optional => DepKind::Optional,
                    DependencyKind::Incompatible => DepKind::Incompatible,
                    DependencyKind::Embedded | DependencyKind::Tool | DependencyKind::Include => DepKind::Embedded,
                };
                (kind, DepRef { project: d.project_id.clone(), version: d.version_id.clone() })
            })
            .collect()
    }
}
