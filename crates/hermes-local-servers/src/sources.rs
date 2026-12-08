//! Searching and installing server content from Modrinth and Hangar.
//!
//! - Modrinth API v2 (<https://docs.modrinth.com/api/>): `GET /search` with facets
//!   `project_type:{plugin|mod|datapack}`, `categories:<loader>` (ORed), `versions:<game>`,
//!   `server_side:{required|optional}`; `GET /project/{id}/version?loaders=[..]&game_versions=[..]`.
//!   Files carry SHA-512/SHA-1; downloads are SHA-512 verified.
//! - Hangar API v1 (<https://hangar.papermc.io/api-docs>): `GET /api/v1/projects?q=&platform=PAPER&version=<game>`;
//!   `GET /api/v1/projects/{slug}/versions?platform=PAPER&platformVersion=<game>`; downloads
//!   carry `fileInfo.sha256Hash`. Versions that only link to an external site have no hash and
//!   are refused ([`LocalServerError::Unsupported`]).
//! - CurseForge API v1 (<https://docs.curseforge.com/rest-api/>, `x-api-key` header, key kept in
//!   [`SecretString`] and never logged): `GET /v1/mods/search?gameId=432&classId=<class>` with
//!   class 5 "Bukkit Plugins", 6 "Mods" (+ `modLoaderType`), 6945 "Data Packs";
//!   `GET /v1/mods/{id}/files?gameVersion=`. Files carry SHA-1 (algo 1); files whose author
//!   disabled third-party downloads (`downloadUrl: null`) are reported with
//!   [`ContentVersion::manual_download`] and never downloaded.

use std::path::{Path, PathBuf};

use hermes_core::SecretString;
use hermes_net::{DownloadSpec, Downloader, Hash, HttpClient};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::catalog::{enc, https_url};
use crate::content::ContentFolder;
use crate::error::{LocalServerError, Result};
use crate::kind::ServerKind;

pub const MODRINTH_API: &str = "https://api.modrinth.com/v2";
pub const HANGAR_API: &str = "https://hangar.papermc.io/api/v1";
pub const CURSEFORGE_API: &str = "https://api.curseforge.com";
/// CurseForge game id of Minecraft.
pub const CURSEFORGE_MINECRAFT: u32 = 432;
/// CurseForge class ids (verified with `GET /v1/categories?gameId=432&classesOnly=true`).
pub const CURSEFORGE_CLASS_BUKKIT_PLUGINS: u32 = 5;
pub const CURSEFORGE_CLASS_MODS: u32 = 6;
pub const CURSEFORGE_CLASS_DATA_PACKS: u32 = 6945;

/// What to look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContentType {
    Plugin,
    Mod,
    Datapack,
}

impl ContentType {
    fn modrinth(self) -> &'static str {
        match self {
            Self::Plugin => "plugin",
            Self::Mod => "mod",
            Self::Datapack => "datapack",
        }
    }

    /// Install folder (`None` for data packs: they go to worlds).
    pub fn folder(self) -> Option<ContentFolder> {
        match self {
            Self::Plugin => Some(ContentFolder::Plugins),
            Self::Mod => Some(ContentFolder::Mods),
            Self::Datapack => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Modrinth,
    Hangar,
    CurseForge,
}

/// Modrinth `loaders` for `kind` and `ty` (empty: not applicable).
pub fn loaders_for(kind: ServerKind, ty: ContentType) -> Vec<&'static str> {
    match ty {
        ContentType::Plugin => kind.modrinth_plugin_loaders().to_vec(),
        ContentType::Mod => kind.modrinth_mod_loaders().to_vec(),
        ContentType::Datapack => vec!["datapack"],
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentHit {
    pub source: Source,
    /// Modrinth project id / Hangar slug (`owner/slug` not needed: slugs are unique).
    pub id: String,
    pub slug: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub icon_url: Option<String>,
    pub downloads: u64,
    pub page_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentVersion {
    pub source: Source,
    pub project_id: String,
    pub version_id: String,
    pub name: String,
    pub version_number: String,
    pub stable: bool,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub file_name: String,
    pub url: String,
    pub size: Option<u64>,
    /// Hex SHA-512 (Modrinth) or SHA-256 (Hangar).
    pub sha512: Option<String>,
    pub sha256: Option<String>,
    pub sha1: Option<String>,
    /// Required dependencies (project ids / names).
    pub required: Vec<String>,
    /// CurseForge: the author disabled third-party downloads; the user must download it in
    /// the browser (`url` is the file page).
    #[serde(default)]
    pub manual_download: bool,
    /// Every declared dependency (required, optional, incompatible, embedded, external).
    #[serde(default)]
    pub dependencies: Vec<ContentDependency>,
    /// Project title and slug when known (dependency walk: matching jars copied in by hand).
    #[serde(default)]
    pub project_title: Option<String>,
    #[serde(default)]
    pub project_slug: Option<String>,
}

/// How a version relates to another project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DependencyType {
    Required,
    Optional,
    Incompatible,
    /// Bundled in the file, or a tool: nothing to download.
    Embedded,
}

/// A dependency declared by a [`ContentVersion`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentDependency {
    pub kind: DependencyType,
    /// Modrinth project id, Hangar project id (numeric) or name, CurseForge mod id.
    pub project_id: Option<String>,
    /// Modrinth: a pinned version.
    #[serde(default)]
    pub version_id: Option<String>,
    /// Hangar: the plugin name.
    #[serde(default)]
    pub name: Option<String>,
    /// Hangar: the dependency is hosted on this external page (no Hangar project).
    #[serde(default)]
    pub external_url: Option<String>,
}

impl ContentVersion {
    /// Hash used to verify the download.
    pub fn hash(&self) -> Option<Hash> {
        self.sha512
            .clone()
            .map(Hash::Sha512)
            .or_else(|| self.sha256.clone().map(Hash::Sha256))
            .or_else(|| self.sha1.clone().map(Hash::Sha1))
    }
}

/// Modrinth + Hangar client for server content (cheap to clone).
#[derive(Debug, Clone)]
pub struct ContentSources {
    http: HttpClient,
    modrinth: String,
    hangar: String,
    curseforge: Option<(String, SecretString)>,
}

#[derive(Deserialize)]
struct MrSearch {
    hits: Vec<MrHit>,
}

#[derive(Deserialize)]
struct MrHit {
    project_id: String,
    slug: String,
    title: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    description: String,
    icon_url: Option<String>,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    project_type: String,
}

#[derive(Deserialize)]
struct MrVersion {
    id: String,
    project_id: String,
    name: String,
    version_number: String,
    #[serde(default)]
    version_type: String,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    #[serde(default)]
    files: Vec<MrFile>,
    #[serde(default)]
    dependencies: Vec<MrDep>,
}

#[derive(Deserialize)]
struct MrFile {
    url: String,
    filename: String,
    #[serde(default)]
    primary: bool,
    size: Option<u64>,
    hashes: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct MrDep {
    project_id: Option<String>,
    #[serde(default)]
    version_id: Option<String>,
    dependency_type: String,
}

#[derive(Deserialize)]
struct MrProject {
    id: String,
    slug: String,
    title: String,
    #[serde(default)]
    project_type: String,
    #[serde(default)]
    loaders: Vec<String>,
}

#[derive(Deserialize)]
struct HangarPage<T> {
    result: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HangarProject {
    id: u64,
    name: String,
    namespace: HangarNamespace,
    #[serde(default)]
    description: String,
    #[serde(default)]
    stats: HangarStats,
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct HangarNamespace {
    owner: String,
    slug: String,
}

#[derive(Deserialize, Default)]
struct HangarStats {
    #[serde(default)]
    downloads: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HangarVersion {
    id: u64,
    name: String,
    #[serde(default)]
    channel: Option<HangarChannel>,
    #[serde(default)]
    downloads: std::collections::BTreeMap<String, HangarDownload>,
    #[serde(default)]
    platform_dependencies: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(default)]
    plugin_dependencies: std::collections::BTreeMap<String, Vec<HangarPluginDep>>,
}

#[derive(Deserialize)]
struct HangarChannel {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HangarDownload {
    file_info: Option<HangarFile>,
    external_url: Option<String>,
    download_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HangarFile {
    name: String,
    size_bytes: Option<u64>,
    sha256_hash: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HangarPluginDep {
    name: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    project_id: Option<u64>,
    #[serde(default)]
    external_url: Option<String>,
}

#[derive(Deserialize)]
struct CfPage<T> {
    data: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfMod {
    id: u64,
    name: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    download_count: f64,
    logo: Option<CfLogo>,
    links: Option<CfLinks>,
    #[serde(default)]
    authors: Vec<CfAuthor>,
}

#[derive(Deserialize)]
struct CfLogo {
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfLinks {
    website_url: Option<String>,
}

#[derive(Deserialize)]
struct CfAuthor {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfFile {
    id: u64,
    display_name: String,
    file_name: String,
    #[serde(default)]
    file_date: String,
    #[serde(default)]
    release_type: u32,
    #[serde(default)]
    hashes: Vec<CfHash>,
    download_url: Option<String>,
    file_length: Option<u64>,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    dependencies: Vec<CfDep>,
}

#[derive(Deserialize)]
struct CfHash {
    value: String,
    algo: u32,
}

#[derive(Deserialize)]
struct CfOne<T> {
    data: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfDep {
    mod_id: u64,
    relation_type: u32,
}

/// Id, slug and title of a project on a platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInfo {
    pub id: String,
    pub slug: String,
    pub title: String,
    /// Modrinth `project_type` (`mod`, `plugin`…); empty when unknown.
    pub project_type: String,
    /// Modrinth loaders of the project (empty when unknown).
    pub loaders: Vec<String>,
}

fn mr_version(v: MrVersion) -> Option<ContentVersion> {
    let f = v.files.iter().find(|f| f.primary).or_else(|| v.files.first())?;
    let sha512 = f.hashes.get("sha512").filter(|h| hex_ok(h, 128)).map(|h| h.to_ascii_lowercase());
    let sha1 = f.hashes.get("sha1").filter(|h| hex_ok(h, 40)).map(|h| h.to_ascii_lowercase());
    let dependencies = v
        .dependencies
        .iter()
        .filter(|d| d.project_id.is_some() || d.version_id.is_some())
        .map(|d| ContentDependency {
            kind: match d.dependency_type.as_str() {
                "required" => DependencyType::Required,
                "optional" => DependencyType::Optional,
                "incompatible" => DependencyType::Incompatible,
                _ => DependencyType::Embedded,
            },
            project_id: d.project_id.clone(),
            version_id: d.version_id.clone(),
            name: None,
            external_url: None,
        })
        .collect();
    Some(ContentVersion {
        source: Source::Modrinth,
        stable: v.version_type == "release",
        file_name: f.filename.clone(),
        url: f.url.clone(),
        size: f.size,
        sha512,
        sha256: None,
        sha1,
        required: v
            .dependencies
            .iter()
            .filter(|d| d.dependency_type == "required")
            .filter_map(|d| d.project_id.clone())
            .collect(),
        manual_download: false,
        dependencies,
        project_title: None,
        project_slug: None,
        project_id: v.project_id,
        version_id: v.id,
        name: v.name,
        version_number: v.version_number,
        game_versions: v.game_versions,
        loaders: v.loaders,
    })
}

/// Hangar `pluginDependencies` of one platform: Hangar projects (by id, else by name) or
/// external pages.
fn hangar_deps(deps: &[HangarPluginDep]) -> Vec<ContentDependency> {
    deps.iter()
        .filter(|d| !d.name.trim().is_empty())
        .map(|d| {
            let external = d.external_url.clone().filter(|u| !u.trim().is_empty());
            ContentDependency {
                kind: if d.required { DependencyType::Required } else { DependencyType::Optional },
                project_id: match (d.project_id, &external) {
                    (Some(id), _) => Some(id.to_string()),
                    (None, Some(_)) => None,
                    (None, None) => Some(d.name.clone()),
                },
                version_id: None,
                name: Some(d.name.clone()),
                external_url: if d.project_id.is_none() { external } else { None },
            }
        })
        .collect()
}

fn json_array(v: &[&str]) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

fn hex_ok(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl ContentSources {
    pub fn new(http: HttpClient) -> Self {
        Self { http, modrinth: MODRINTH_API.into(), hangar: HANGAR_API.into(), curseforge: None }
    }

    /// Enables CurseForge (`base` = [`CURSEFORGE_API`] in production).
    pub fn with_curseforge(mut self, base: impl Into<String>, api_key: SecretString) -> Self {
        self.curseforge = Some((base.into(), api_key));
        self
    }

    pub fn has_curseforge(&self) -> bool {
        self.curseforge.is_some()
    }

    /// Custom bases (tests, mirrors).
    pub fn with_bases(http: HttpClient, modrinth: impl Into<String>, hangar: impl Into<String>) -> Self {
        Self { http, modrinth: modrinth.into(), hangar: hangar.into(), curseforge: None }
    }

    /// Modrinth search for content that fits `kind` and `game`.
    pub async fn search_modrinth(
        &self,
        text: &str,
        ty: ContentType,
        kind: ServerKind,
        game: &str,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<ContentHit>> {
        let loaders = loaders_for(kind, ty);
        if loaders.is_empty() {
            return Ok(Vec::new());
        }
        let mut facets: Vec<Vec<String>> = vec![vec![format!("project_type:{}", ty.modrinth())]];
        facets.push(loaders.iter().map(|l| format!("categories:{l}")).collect());
        if !game.is_empty() {
            facets.push(vec![format!("versions:{game}")]);
        }
        if ty != ContentType::Datapack {
            facets.push(vec!["server_side:required".into(), "server_side:optional".into()]);
        }
        let facets = serde_json::to_string(&facets).unwrap_or_else(|_| "[]".into());
        let mut url = url::Url::parse(&format!("{}/search", self.modrinth.trim_end_matches('/')))
            .map_err(|e| LocalServerError::invalid("Modrinth URL", e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("query", text)
            .append_pair("facets", &facets)
            .append_pair("offset", &offset.to_string())
            .append_pair("limit", &limit.clamp(1, 100).to_string());
        let r: MrSearch = self.http.get_json(url.as_str()).await?;
        Ok(r.hits
            .into_iter()
            .map(|h| ContentHit {
                source: Source::Modrinth,
                page_url: format!(
                    "https://modrinth.com/{}/{}",
                    if h.project_type.is_empty() { "project" } else { &h.project_type },
                    h.slug
                ),
                id: h.project_id,
                slug: h.slug,
                title: h.title,
                author: h.author,
                description: h.description,
                icon_url: h.icon_url,
                downloads: h.downloads,
            })
            .collect())
    }

    /// Versions of a Modrinth project compatible with `kind`/`game`, newest first.
    pub async fn modrinth_versions(
        &self,
        project: &str,
        ty: ContentType,
        kind: ServerKind,
        game: &str,
    ) -> Result<Vec<ContentVersion>> {
        let loaders = loaders_for(kind, ty);
        let mut url =
            url::Url::parse(&format!("{}/project/{}/version", self.modrinth.trim_end_matches('/'), enc(project)))
                .map_err(|e| LocalServerError::invalid("Modrinth URL", e.to_string()))?;
        if !loaders.is_empty() {
            url.query_pairs_mut().append_pair("loaders", &json_array(&loaders));
        }
        if !game.is_empty() {
            url.query_pairs_mut().append_pair("game_versions", &json_array(&[game]));
        }
        let vs: Vec<MrVersion> = self.http.get_json(url.as_str()).await?;
        Ok(vs.into_iter().filter_map(mr_version).collect())
    }

    /// One Modrinth version by id (pinned dependencies).
    pub async fn modrinth_version(&self, version_id: &str) -> Result<Option<ContentVersion>> {
        let url = format!("{}/version/{}", self.modrinth.trim_end_matches('/'), enc(version_id));
        let v: MrVersion = self.http.get_json(&url).await?;
        Ok(mr_version(v))
    }

    /// Modrinth project (id, slug, title, type, loaders) by id or slug.
    pub async fn modrinth_project(&self, id_or_slug: &str) -> Result<ProjectInfo> {
        let url = format!("{}/project/{}", self.modrinth.trim_end_matches('/'), enc(id_or_slug));
        let p: MrProject = self.http.get_json(&url).await?;
        Ok(ProjectInfo { id: p.id, slug: p.slug, title: p.title, project_type: p.project_type, loaders: p.loaders })
    }

    /// Modrinth titles by project id (one request).
    pub async fn modrinth_titles(&self, ids: &[String]) -> Result<Vec<(String, String)>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut url = url::Url::parse(&format!("{}/projects", self.modrinth.trim_end_matches('/')))
            .map_err(|e| LocalServerError::invalid("Modrinth URL", e.to_string()))?;
        url.query_pairs_mut().append_pair("ids", &serde_json::to_string(ids).unwrap_or_else(|_| "[]".into()));
        let ps: Vec<MrProject> = self.http.get_json(url.as_str()).await?;
        Ok(ps.into_iter().map(|p| (p.id, p.title)).collect())
    }

    /// Hangar project by slug or numeric id.
    pub async fn hangar_project(&self, slug_or_id: &str) -> Result<ProjectInfo> {
        let url = format!("{}/projects/{}", self.hangar.trim_end_matches('/'), enc(slug_or_id));
        let p: HangarProject = self.http.get_json(&url).await?;
        Ok(ProjectInfo {
            id: p.id.to_string(),
            slug: p.namespace.slug,
            title: p.name,
            project_type: "plugin".into(),
            loaders: Vec::new(),
        })
    }

    /// CurseForge project (id, slug, name).
    pub async fn curseforge_project(&self, project_id: &str) -> Result<ProjectInfo> {
        let (base, _) = self.cf()?;
        if !project_id.bytes().all(|b| b.is_ascii_digit()) || project_id.is_empty() {
            return Err(LocalServerError::invalid("CurseForge project id", project_id));
        }
        let m: CfOne<CfMod> = self.cf_get(&format!("{base}/v1/mods/{project_id}")).await?;
        Ok(ProjectInfo {
            id: m.data.id.to_string(),
            slug: m.data.slug,
            title: m.data.name,
            project_type: String::new(),
            loaders: Vec::new(),
        })
    }

    /// CurseForge titles by mod id (one request).
    pub async fn curseforge_titles(&self, ids: &[String]) -> Result<Vec<(String, String)>> {
        let (base, key) = self.cf()?;
        let numeric: Vec<u64> = ids.iter().filter_map(|i| i.parse().ok()).collect();
        if numeric.is_empty() {
            return Ok(Vec::new());
        }
        let body = serde_json::json!({ "modIds": numeric });
        let page: CfPage<CfMod> = self
            .http
            .post_json(
                &format!("{base}/v1/mods"),
                &body,
                &[("x-api-key", key.expose()), ("accept", "application/json")],
            )
            .await?;
        Ok(page.data.into_iter().map(|m| (m.id.to_string(), m.name)).collect())
    }

    /// Hangar search (Paper/Purpur servers only).
    pub async fn search_hangar(
        &self,
        text: &str,
        kind: ServerKind,
        game: &str,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<ContentHit>> {
        let Some(platform) = kind.hangar_platform() else { return Ok(Vec::new()) };
        let mut url = url::Url::parse(&format!("{}/projects", self.hangar.trim_end_matches('/')))
            .map_err(|e| LocalServerError::invalid("Hangar URL", e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("q", text)
            .append_pair("platform", platform)
            .append_pair("offset", &offset.to_string())
            .append_pair("limit", &limit.clamp(1, 25).to_string());
        if !game.is_empty() {
            url.query_pairs_mut().append_pair("version", game);
        }
        let page: HangarPage<HangarProject> = self.http.get_json(url.as_str()).await?;
        Ok(page
            .result
            .into_iter()
            .map(|p| ContentHit {
                source: Source::Hangar,
                page_url: format!("https://hangar.papermc.io/{}/{}", p.namespace.owner, p.namespace.slug),
                id: p.id.to_string(),
                slug: p.namespace.slug,
                title: p.name,
                author: p.namespace.owner,
                description: p.description,
                icon_url: p.avatar_url,
                downloads: p.stats.downloads,
            })
            .collect())
    }

    /// Hangar versions of `slug` for `kind`/`game` with a hash-verifiable download, newest first.
    /// Versions hosted on external sites are skipped (no hash).
    pub async fn hangar_versions(&self, slug: &str, kind: ServerKind, game: &str) -> Result<Vec<ContentVersion>> {
        let Some(platform) = kind.hangar_platform() else { return Ok(Vec::new()) };
        let mut url =
            url::Url::parse(&format!("{}/projects/{}/versions", self.hangar.trim_end_matches('/'), enc(slug)))
                .map_err(|e| LocalServerError::invalid("Hangar URL", e.to_string()))?;
        url.query_pairs_mut().append_pair("platform", platform).append_pair("limit", "25");
        if !game.is_empty() {
            url.query_pairs_mut().append_pair("platformVersion", game);
        }
        let page: HangarPage<HangarVersion> = self.http.get_json(url.as_str()).await?;
        Ok(page
            .result
            .into_iter()
            .filter_map(|v| {
                let d = v.downloads.get(platform)?;
                if d.external_url.is_some() && d.download_url.is_none() {
                    return None;
                }
                let f = d.file_info.as_ref()?;
                let sha = f.sha256_hash.as_deref().filter(|h| hex_ok(h, 64))?.to_ascii_lowercase();
                Some(ContentVersion {
                    source: Source::Hangar,
                    project_id: slug.to_owned(),
                    version_id: v.id.to_string(),
                    name: v.name.clone(),
                    version_number: v.name,
                    stable: v.channel.as_ref().is_none_or(|c| c.name.eq_ignore_ascii_case("release")),
                    game_versions: v.platform_dependencies.get(platform).cloned().unwrap_or_default(),
                    loaders: vec![platform.to_ascii_lowercase()],
                    file_name: f.name.clone(),
                    url: d.download_url.clone()?,
                    size: f.size_bytes,
                    sha512: None,
                    sha256: Some(sha),
                    sha1: None,
                    manual_download: false,
                    required: v
                        .plugin_dependencies
                        .get(platform)
                        .map(|deps| deps.iter().filter(|d| d.required).map(|d| d.name.clone()).collect())
                        .unwrap_or_default(),
                    dependencies: v.plugin_dependencies.get(platform).map(|d| hangar_deps(d)).unwrap_or_default(),
                    project_title: None,
                    project_slug: Some(slug.to_owned()),
                })
            })
            .collect())
    }

    fn cf(&self) -> Result<(&str, &SecretString)> {
        self.curseforge
            .as_ref()
            .map(|(b, k)| (b.trim_end_matches('/'), k))
            .ok_or_else(|| LocalServerError::Unsupported("CurseForge (no API key configured)".into()))
    }

    async fn cf_get<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T> {
        let (_, key) = self.cf()?;
        Ok(self.http.get_json_with_headers(url, &[("x-api-key", key.expose()), ("accept", "application/json")]).await?)
    }

    fn cf_class(ty: ContentType) -> u32 {
        match ty {
            ContentType::Plugin => CURSEFORGE_CLASS_BUKKIT_PLUGINS,
            ContentType::Mod => CURSEFORGE_CLASS_MODS,
            ContentType::Datapack => CURSEFORGE_CLASS_DATA_PACKS,
        }
    }

    /// CurseForge `modLoaderType` for mods (1 Forge, 4 Fabric, 6 NeoForge).
    fn cf_loader(kind: ServerKind, ty: ContentType) -> Option<u32> {
        if ty != ContentType::Mod {
            return None;
        }
        match kind.mod_loader()? {
            hermes_core::LoaderKind::Forge => Some(1),
            hermes_core::LoaderKind::Fabric => Some(4),
            hermes_core::LoaderKind::NeoForge => Some(6),
            _ => None,
        }
    }

    /// CurseForge search (Bukkit plugins for plugin-capable servers, mods, data packs).
    pub async fn search_curseforge(
        &self,
        text: &str,
        ty: ContentType,
        kind: ServerKind,
        game: &str,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<ContentHit>> {
        if loaders_for(kind, ty).is_empty() {
            return Ok(Vec::new());
        }
        let (base, _) = self.cf()?;
        let mut url = url::Url::parse(&format!("{base}/v1/mods/search"))
            .map_err(|e| LocalServerError::invalid("CurseForge URL", e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("gameId", &CURSEFORGE_MINECRAFT.to_string())
            .append_pair("classId", &Self::cf_class(ty).to_string())
            .append_pair("searchFilter", text)
            .append_pair("sortField", "2")
            .append_pair("sortOrder", "desc")
            .append_pair("index", &offset.to_string())
            .append_pair("pageSize", &limit.clamp(1, 50).to_string());
        if !game.is_empty() {
            url.query_pairs_mut().append_pair("gameVersion", game);
        }
        if let Some(l) = Self::cf_loader(kind, ty) {
            url.query_pairs_mut().append_pair("modLoaderType", &l.to_string());
        }
        let page: CfPage<CfMod> = self.cf_get(url.as_str()).await?;
        Ok(page
            .data
            .into_iter()
            .map(|m| ContentHit {
                source: Source::CurseForge,
                id: m.id.to_string(),
                page_url: m.links.and_then(|l| l.website_url).unwrap_or_default(),
                slug: m.slug,
                title: m.name,
                author: m.authors.first().map(|a| a.name.clone()).unwrap_or_default(),
                description: m.summary,
                icon_url: m.logo.map(|l| l.url),
                downloads: m.download_count.max(0.0) as u64,
            })
            .collect())
    }

    /// CurseForge files of a project for `game`, newest first.
    pub async fn curseforge_versions(
        &self,
        project_id: &str,
        ty: ContentType,
        kind: ServerKind,
        game: &str,
    ) -> Result<Vec<ContentVersion>> {
        let (base, _) = self.cf()?;
        if !project_id.bytes().all(|b| b.is_ascii_digit()) || project_id.is_empty() {
            return Err(LocalServerError::invalid("CurseForge project id", project_id));
        }
        let mut url = url::Url::parse(&format!("{base}/v1/mods/{project_id}/files"))
            .map_err(|e| LocalServerError::invalid("CurseForge URL", e.to_string()))?;
        url.query_pairs_mut().append_pair("pageSize", "50");
        if !game.is_empty() {
            url.query_pairs_mut().append_pair("gameVersion", game);
        }
        if let Some(l) = Self::cf_loader(kind, ty) {
            url.query_pairs_mut().append_pair("modLoaderType", &l.to_string());
        }
        let page: CfPage<CfFile> = self.cf_get(url.as_str()).await?;
        let mut files: Vec<CfFile> = page.data;
        files.sort_by(|a, b| b.file_date.cmp(&a.file_date));
        Ok(files
            .into_iter()
            .map(|f| {
                let sha1 =
                    f.hashes.iter().find(|h| h.algo == 1 && hex_ok(&h.value, 40)).map(|h| h.value.to_ascii_lowercase());
                let manual = f.download_url.is_none();
                ContentVersion {
                    source: Source::CurseForge,
                    project_id: project_id.to_owned(),
                    version_id: f.id.to_string(),
                    name: f.display_name,
                    version_number: f.file_name.clone(),
                    stable: f.release_type == 1,
                    game_versions: f.game_versions,
                    loaders: Vec::new(),
                    url: f.download_url.unwrap_or_else(|| {
                        format!("https://www.curseforge.com/api/v1/mods/{project_id}/files/{}/download", f.id)
                    }),
                    file_name: f.file_name,
                    size: f.file_length,
                    sha512: None,
                    sha256: None,
                    sha1,
                    required: f
                        .dependencies
                        .iter()
                        .filter(|d| d.relation_type == 3)
                        .map(|d| d.mod_id.to_string())
                        .collect(),
                    manual_download: manual,
                    dependencies: f
                        .dependencies
                        .iter()
                        .map(|d| ContentDependency {
                            // 3 required, 2 optional, 5 incompatible; 1 embedded, 4 tool, 6 include.
                            kind: match d.relation_type {
                                3 => DependencyType::Required,
                                2 => DependencyType::Optional,
                                5 => DependencyType::Incompatible,
                                _ => DependencyType::Embedded,
                            },
                            project_id: Some(d.mod_id.to_string()),
                            version_id: None,
                            name: None,
                            external_url: None,
                        })
                        .collect(),
                    project_title: None,
                    project_slug: None,
                }
            })
            .collect())
    }

    /// Best version: newest stable, else newest.
    pub fn pick(versions: &[ContentVersion]) -> Option<&ContentVersion> {
        versions.iter().find(|v| v.stable).or_else(|| versions.first())
    }

    /// Downloads `version` (hash verified) into `<server>/<plugins|mods>/`, or into `dir` for
    /// data packs (then use [`crate::worlds::install_datapack_zip`]). Returns the file path.
    pub async fn download(
        &self,
        downloader: &Downloader,
        version: &ContentVersion,
        dest_dir: &Path,
        cancel: &CancellationToken,
    ) -> Result<PathBuf> {
        if version.manual_download {
            return Err(LocalServerError::Unsupported("third-party download disabled by the author".into()));
        }
        let hash =
            version.hash().ok_or_else(|| LocalServerError::Unsupported("download without a published hash".into()))?;
        let name = sanitize_file_name(&version.file_name)?;
        let dest = dest_dir.join(&name);
        let spec =
            DownloadSpec { url: https_url(&version.url)?, dest: dest.clone(), hash: Some(hash), size: version.size };
        downloader.download(&spec, cancel).await.map_err(|e| match e {
            hermes_net::NetError::Cancelled => LocalServerError::Cancelled,
            other => other.into(),
        })?;
        Ok(dest)
    }
}

/// A downloaded file name that is safe to write (no separators, no traversal, no controls).
pub fn sanitize_file_name(name: &str) -> Result<String> {
    let n = name.trim();
    let ok = !n.is_empty()
        && n.len() <= 200
        && !n.starts_with('.')
        && !n.contains(['/', '\\', ':', '\0', '*', '?', '"', '<', '>', '|'])
        && !n.chars().any(char::is_control);
    ok.then(|| n.to_owned()).ok_or_else(|| LocalServerError::invalid("file name", name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loaders_per_kind() {
        assert_eq!(loaders_for(ServerKind::Paper, ContentType::Plugin), vec!["paper", "spigot", "bukkit"]);
        assert_eq!(loaders_for(ServerKind::Fabric, ContentType::Mod), vec!["fabric"]);
        assert!(loaders_for(ServerKind::Paper, ContentType::Mod).is_empty());
        assert_eq!(loaders_for(ServerKind::Mohist, ContentType::Mod), vec!["forge"]);
        assert_eq!(loaders_for(ServerKind::Vanilla, ContentType::Datapack), vec!["datapack"]);
    }

    #[test]
    fn file_names() {
        assert!(sanitize_file_name("LuckPerms-Bukkit-5.4.jar").is_ok());
        assert!(sanitize_file_name("../x.jar").is_err());
        assert!(sanitize_file_name("a/b.jar").is_err());
        assert!(sanitize_file_name(".hidden").is_err());
    }
}
