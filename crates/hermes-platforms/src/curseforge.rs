//! CurseForge API v1 "for Studios" client (<https://docs.curseforge.com/rest-api/>).
//!
//! - The `x-api-key` header is mandatory; the key comes from `HERMES_CURSEFORGE_API_KEY` (or config).
//!   Without a key the provider is disabled and calls fail with [`PlatformError::Disabled`]
//!   (localized as `platforms-curseforge-key-missing`).
//! - `downloadUrl == null` (distribution blocked by the author) becomes a [`ManualDownload`]; CDN URLs
//!   are never built by hand (forbidden by the terms, `docs/03` §5.2.3).

use std::collections::HashMap;

use async_trait::async_trait;
use hermes_core::{LoaderKind, SecretString};
use hermes_net::{HttpClient, NetError};
use serde::{Deserialize, Serialize};

use crate::hashes::FileHashes;
pub use crate::hashes::{curseforge_fingerprint, curseforge_fingerprint_reader};
use crate::model::{
    Dependency, DependencyKind, ManualDownload, Platform, ProjectDetails, ProjectType, ProjectVersion, ReleaseChannel,
    SearchHit, SearchQuery, SearchResults, SearchSort, SideSupport, VersionFile, VersionFilter, loader_from_str,
};
use crate::urlutil::build_url;
use crate::{ContentProvider, PlatformError, Result};

pub const DEFAULT_BASE_URL: &str = "https://api.curseforge.com";
pub const API_KEY_ENV: &str = "HERMES_CURSEFORGE_API_KEY";
/// Minecraft gameId.
pub const MINECRAFT_GAME_ID: u32 = 432;
/// "Worlds" class (not mapped to a [`ProjectType`]).
pub const CLASS_WORLDS: u32 = 17;
/// Maximum `pageSize` accepted by search/listing.
pub const MAX_PAGE_SIZE: u32 = 50;
/// `index + pageSize` must not exceed this.
pub const MAX_RESULT_WINDOW: u32 = 10_000;
const MAX_FILE_PAGES: u32 = 20;
const BATCH: usize = 500;

/// CurseForge `ModLoaderType` for a [`LoaderKind`]. Vanilla → `None` (no filter).
pub fn mod_loader_type(loader: LoaderKind) -> Option<u32> {
    match loader {
        LoaderKind::Vanilla => None,
        LoaderKind::Forge => Some(1),
        LoaderKind::Fabric => Some(4),
        LoaderKind::Quilt => Some(5),
        LoaderKind::NeoForge => Some(6),
    }
}

pub fn loader_from_mod_loader_type(t: u32) -> Option<LoaderKind> {
    Some(match t {
        1 => LoaderKind::Forge,
        4 => LoaderKind::Fabric,
        5 => LoaderKind::Quilt,
        6 => LoaderKind::NeoForge,
        _ => return None,
    })
}

/// CurseForge `sortField` (1 Featured, 2 Popularity, 3 LastUpdated, 6 TotalDownloads, 11 ReleasedDate, 12 Rating).
pub fn sort_field(sort: SearchSort) -> u32 {
    match sort {
        SearchSort::Relevance => 2,
        SearchSort::Downloads => 6,
        SearchSort::Follows => 12,
        SearchSort::Newest => 11,
        SearchSort::Updated => 3,
    }
}

/// File page for manual download (`{websiteUrl}/download/{fileId}`).
pub fn file_page_url(website_url: Option<&str>, mod_id: u64, file_id: u64) -> String {
    match website_url.filter(|u| u.starts_with("https://")) {
        Some(base) => format!("{}/download/{file_id}", base.trim_end_matches('/')),
        None => format!("https://www.curseforge.com/projects/{mod_id}"),
    }
}

#[derive(Debug, Clone)]
pub struct CurseForgeConfig {
    pub api_key: Option<SecretString>,
    pub base_url: String,
}

impl Default for CurseForgeConfig {
    fn default() -> Self {
        Self { api_key: None, base_url: DEFAULT_BASE_URL.to_owned() }
    }
}

impl CurseForgeConfig {
    /// Reads the key from `HERMES_CURSEFORGE_API_KEY` (empty = absent), falling back to the key
    /// baked in at compile time from `HERMES_BUILD_CURSEFORGE_API_KEY` (release builds, see the
    /// `justfile`).
    pub fn from_env() -> Self {
        const BUILD_KEY: Option<&str> = option_env!("HERMES_BUILD_CURSEFORGE_API_KEY");
        let api_key = std::env::var(API_KEY_ENV)
            .ok()
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty())
            .or_else(|| BUILD_KEY.map(|k| k.trim().to_owned()).filter(|k| !k.is_empty()));
        Self { api_key: api_key.map(SecretString::new), ..Self::default() }
    }

    pub fn with_key(key: impl Into<String>) -> Self {
        let key: String = key.into();
        Self { api_key: (!key.trim().is_empty()).then(|| SecretString::new(key.trim())), ..Self::default() }
    }
}

/// CurseForge category (`GET /v1/categories`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfCategory {
    pub id: u32,
    pub name: String,
    pub slug: String,
    pub class_id: Option<u32>,
    pub parent_category_id: Option<u32>,
    pub is_class: bool,
    pub icon_url: Option<String>,
}

/// CurseForge project plus the raw fields needed for modpack plans.
#[derive(Debug, Clone, PartialEq)]
pub struct CfProject {
    pub details: ProjectDetails,
    pub class_id: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct CurseForgeClient {
    http: HttpClient,
    cfg: CurseForgeConfig,
}

impl CurseForgeClient {
    pub fn new(http: HttpClient, cfg: CurseForgeConfig) -> Self {
        Self { http, cfg }
    }

    pub fn is_enabled(&self) -> bool {
        self.cfg.api_key.as_ref().is_some_and(|k| !k.is_empty())
    }

    fn key(&self) -> Result<&SecretString> {
        self.cfg.api_key.as_ref().filter(|k| !k.is_empty()).ok_or_else(|| PlatformError::Disabled {
            platform: Platform::CurseForge,
            reason: format!("no API key configured ({API_KEY_ENV})"),
        })
    }

    fn url(&self, segments: &[&str], query: &[(&str, String)]) -> Result<String> {
        build_url(&self.cfg.base_url, segments, query)
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T> {
        let key = self.key()?;
        Ok(self.http.get_json_with_headers(url, &[("x-api-key", key.expose()), ("accept", "application/json")]).await?)
    }

    async fn post<B: Serialize + ?Sized, T: serde::de::DeserializeOwned>(&self, url: &str, body: &B) -> Result<T> {
        let key = self.key()?;
        Ok(self.http.post_json(url, body, &[("x-api-key", key.expose()), ("accept", "application/json")]).await?)
    }

    /// Search parameters (`GET /v1/mods/search`) with the built-in `classId` of the type.
    pub fn search_params(q: &SearchQuery) -> Vec<(&'static str, String)> {
        Self::search_params_with_class(q, q.project_type.curseforge_class_id())
    }

    /// Search parameters with an explicit `classId` (see [`CurseForgeClient::class_id`]).
    pub fn search_params_with_class(q: &SearchQuery, class_id: u32) -> Vec<(&'static str, String)> {
        let page_size = q.limit.clamp(1, MAX_PAGE_SIZE);
        let index = q.offset.min(MAX_RESULT_WINDOW.saturating_sub(page_size));
        let mut p = vec![("gameId", MINECRAFT_GAME_ID.to_string()), ("classId", class_id.to_string())];
        if !q.text.is_empty() {
            p.push(("searchFilter", q.text.clone()));
        }
        let game_version = q.game_version.as_deref().filter(|v| !v.is_empty());
        if let Some(v) = game_version {
            p.push(("gameVersion", v.to_owned()));
            // The API requires `gameVersion` whenever `modLoaderType` is set.
            if matches!(q.project_type, ProjectType::Mod | ProjectType::Modpack)
                && let Some(t) = q.loader.and_then(mod_loader_type)
            {
                p.push(("modLoaderType", t.to_string()));
            }
        }
        let cats: Vec<u32> = q.categories.iter().filter_map(|c| c.parse().ok()).take(10).collect();
        if !cats.is_empty() {
            p.push(("categoryIds", serde_json::to_string(&cats).unwrap_or_else(|_| "[]".into())));
        }
        p.push(("sortField", sort_field(q.sort).to_string()));
        p.push(("sortOrder", "desc".into()));
        p.push(("index", index.to_string()));
        p.push(("pageSize", page_size.to_string()));
        p
    }

    pub async fn search(&self, q: &SearchQuery) -> Result<SearchResults> {
        let class_id = self.class_id(q.project_type).await;
        let url = self.url(&["v1", "mods", "search"], &Self::search_params_with_class(q, class_id))?;
        let resp: wire::Paged<wire::Mod> = self.get(&url).await?;
        let (offset, limit, total) = resp.pagination.map(|p| (p.index, p.page_size, p.total_count)).unwrap_or_default();
        Ok(SearchResults { hits: resp.data.into_iter().map(wire::Mod::into_hit).collect(), offset, limit, total })
    }

    pub async fn project_raw(&self, mod_id: u64) -> Result<CfProject> {
        let url = self.url(&["v1", "mods", &mod_id.to_string()], &[])?;
        let resp: wire::Data<wire::Mod> = self.get(&url).await.map_err(|e| not_found(e, mod_id))?;
        Ok(resp.data.into_project())
    }

    /// Several projects (`POST /v1/mods`).
    pub async fn projects(&self, mod_ids: &[u64]) -> Result<Vec<CfProject>> {
        let url = self.url(&["v1", "mods"], &[])?;
        let mut out = Vec::new();
        for chunk in mod_ids.chunks(BATCH) {
            let resp: wire::Data<Vec<wire::Mod>> = self.post(&url, &serde_json::json!({ "modIds": chunk })).await?;
            out.extend(resp.data.into_iter().map(wire::Mod::into_project));
        }
        Ok(out)
    }

    /// Files of a project (`GET /v1/mods/{modId}/files`), with bounded pagination.
    pub async fn files(&self, mod_id: u64, filter: &VersionFilter) -> Result<Vec<ProjectVersion>> {
        let mut files = Vec::new();
        let mut index = 0u32;
        for _ in 0..MAX_FILE_PAGES {
            let mut q = vec![("index", index.to_string()), ("pageSize", MAX_PAGE_SIZE.to_string())];
            if let Some(v) = filter.game_version.as_deref().filter(|v| !v.is_empty()) {
                q.push(("gameVersion", v.to_owned()));
            }
            if let Some(t) = filter.loader.and_then(mod_loader_type) {
                q.push(("modLoaderType", t.to_string()));
            }
            let url = self.url(&["v1", "mods", &mod_id.to_string(), "files"], &q)?;
            let resp: wire::Paged<wire::File> = self.get(&url).await.map_err(|e| not_found(e, mod_id))?;
            let got = resp.data.len() as u32;
            files.extend(resp.data);
            let total = resp.pagination.map(|p| p.total_count).unwrap_or(0);
            index += got;
            if got == 0 || u64::from(index) >= total || index + MAX_PAGE_SIZE > MAX_RESULT_WINDOW {
                break;
            }
        }
        files.sort_by(|a, b| b.file_date.cmp(&a.file_date));
        let mut out: Vec<ProjectVersion> = files.into_iter().map(wire::File::into_version).collect();
        self.fill_manual(&mut out).await?;
        Ok(out)
    }

    /// Files by id (`POST /v1/mods/files`), without filling manual-download data.
    pub async fn files_by_id_raw(&self, file_ids: &[u64]) -> Result<Vec<ProjectVersion>> {
        let url = self.url(&["v1", "mods", "files"], &[])?;
        let mut out = Vec::new();
        for chunk in file_ids.chunks(BATCH) {
            let resp: wire::Data<Vec<wire::File>> = self.post(&url, &serde_json::json!({ "fileIds": chunk })).await?;
            out.extend(resp.data.into_iter().map(wire::File::into_version));
        }
        Ok(out)
    }

    /// Files by id, with [`ManualDownload`] filled for blocked ones.
    pub async fn files_by_id(&self, file_ids: &[u64]) -> Result<Vec<ProjectVersion>> {
        let mut out = self.files_by_id_raw(file_ids).await?;
        self.fill_manual(&mut out).await?;
        Ok(out)
    }

    /// `POST /v1/fingerprints/432`: `fingerprint → file` map for exact matches.
    pub async fn versions_from_fingerprints(&self, fingerprints: &[u32]) -> Result<HashMap<u32, ProjectVersion>> {
        let url = self.url(&["v1", "fingerprints", &MINECRAFT_GAME_ID.to_string()], &[])?;
        let mut versions = Vec::new();
        for chunk in fingerprints.chunks(BATCH) {
            let resp: wire::Data<wire::FingerprintMatches> =
                self.post(&url, &serde_json::json!({ "fingerprints": chunk })).await?;
            versions.extend(resp.data.exact_matches.into_iter().map(|m| m.file.into_version()));
        }
        self.fill_manual(&mut versions).await?;
        Ok(versions
            .into_iter()
            .filter_map(|v| v.files.first().and_then(|f| f.hashes.murmur2).map(|fp| (fp, v)))
            .collect())
    }

    /// `GET /v1/mods/{modId}/files/{fileId}/download-url`. `None` when distribution is blocked.
    pub async fn download_url(&self, mod_id: u64, file_id: u64) -> Result<Option<String>> {
        let url = self.url(&["v1", "mods", &mod_id.to_string(), "files", &file_id.to_string(), "download-url"], &[])?;
        match self.get::<wire::Data<Option<String>>>(&url).await {
            Ok(d) => Ok(d.data.filter(|u| !u.is_empty())),
            Err(PlatformError::Net(NetError::Status { status: 403 | 404, .. })) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The classes of Minecraft (`GET /v1/categories?gameId=432&classesOnly=true`).
    pub async fn classes(&self) -> Result<Vec<CfCategory>> {
        let q = [("gameId", MINECRAFT_GAME_ID.to_string()), ("classesOnly", "true".to_owned())];
        let url = self.url(&["v1", "categories"], &q)?;
        let resp: wire::Data<Vec<wire::Category>> = self.get(&url).await?;
        Ok(resp.data.into_iter().map(wire::Category::into_model).collect())
    }

    /// `classId` of a project type. Data packs are looked up by slug/name in [`Self::classes`]
    /// (cached per base URL for the process) because the class is newer than the others; the
    /// built-in id is the fallback when the lookup fails. Other types use the built-in ids.
    pub async fn class_id(&self, t: ProjectType) -> u32 {
        if t != ProjectType::DataPack {
            return t.curseforge_class_id();
        }
        static CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<String, u32>>> = std::sync::OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        if let Some(id) = cache.lock().ok().and_then(|c| c.get(&self.cfg.base_url).copied()) {
            return id;
        }
        match self.classes().await {
            Ok(classes) => {
                let found = classes
                    .iter()
                    .find(|c| c.slug.eq_ignore_ascii_case("data-packs") || c.name.eq_ignore_ascii_case("data packs"));
                match found {
                    Some(c) => {
                        if let Ok(mut m) = cache.lock() {
                            m.insert(self.cfg.base_url.clone(), c.id);
                        }
                        c.id
                    }
                    None => t.curseforge_class_id(),
                }
            }
            // Offline or the endpoint changed: the built-in id still works for searches.
            Err(_) => t.curseforge_class_id(),
        }
    }

    /// `GET /v1/mods/{modId}/files/{fileId}/changelog`: the file's changelog (HTML, untrusted:
    /// sanitize before showing). `None` when the file has none.
    pub async fn file_changelog(&self, mod_id: u64, file_id: u64) -> Result<Option<String>> {
        let url = self.url(&["v1", "mods", &mod_id.to_string(), "files", &file_id.to_string(), "changelog"], &[])?;
        match self.get::<wire::Data<Option<String>>>(&url).await {
            Ok(d) => Ok(d.data.filter(|s| !s.trim().is_empty())),
            Err(PlatformError::Net(NetError::Status { status: 404, .. })) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `GET /v1/categories?gameId=432[&classId=…]`.
    pub async fn categories(&self, class_id: Option<u32>) -> Result<Vec<CfCategory>> {
        let mut q = vec![("gameId", MINECRAFT_GAME_ID.to_string())];
        if let Some(c) = class_id {
            q.push(("classId", c.to_string()));
        }
        let url = self.url(&["v1", "categories"], &q)?;
        let resp: wire::Data<Vec<wire::Category>> = self.get(&url).await?;
        Ok(resp.data.into_iter().map(wire::Category::into_model).collect())
    }

    /// Fills `manual` for files without `downloadUrl` (fetches projects in batch for the page URL).
    async fn fill_manual(&self, versions: &mut [ProjectVersion]) -> Result<()> {
        let mut ids: Vec<u64> = versions
            .iter()
            .filter(|v| v.files.iter().any(|f| f.url.is_none()))
            .filter_map(|v| v.project_id.parse().ok())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let projects = if ids.is_empty() { Vec::new() } else { self.projects(&ids).await? };
        let by_id: HashMap<String, &CfProject> = projects.iter().map(|p| (p.details.id.clone(), p)).collect();
        for v in versions.iter_mut() {
            let website = by_id.get(&v.project_id).map(|p| p.details.page_url.as_str());
            apply_manual(v, website);
        }
        Ok(())
    }
}

/// Marks files without a URL as [`ManualDownload`], using the project page.
pub fn apply_manual(v: &mut ProjectVersion, website_url: Option<&str>) {
    let mod_id: u64 = v.project_id.parse().unwrap_or(0);
    let file_id: u64 = v.id.parse().unwrap_or(0);
    for f in v.files.iter_mut().filter(|f| f.url.is_none()) {
        f.manual = Some(ManualDownload {
            platform: Platform::CurseForge,
            page_url: file_page_url(website_url, mod_id, file_id),
            file_name: f.filename.clone(),
            project_id: v.project_id.clone(),
            file_id: v.id.clone(),
            size: f.size,
            hashes: f.hashes.clone(),
            dest_rel: None,
        });
    }
}

fn not_found(e: PlatformError, id: u64) -> PlatformError {
    match e {
        PlatformError::Net(NetError::Status { status: 404, .. }) => {
            PlatformError::NotFound { platform: Platform::CurseForge, what: id.to_string() }
        }
        other => other,
    }
}

fn parse_id(id: &str) -> Result<u64> {
    id.trim().parse().map_err(|_| PlatformError::InvalidInput(format!("CurseForge ids are numeric: {id:?}")))
}

#[async_trait]
impl ContentProvider for CurseForgeClient {
    fn platform(&self) -> Platform {
        Platform::CurseForge
    }

    fn is_enabled(&self) -> bool {
        CurseForgeClient::is_enabled(self)
    }

    async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
        CurseForgeClient::search(self, query).await
    }

    async fn project(&self, id: &str) -> Result<ProjectDetails> {
        Ok(self.project_raw(parse_id(id)?).await?.details)
    }

    async fn versions(&self, project_id: &str, filter: &VersionFilter) -> Result<Vec<ProjectVersion>> {
        self.files(parse_id(project_id)?, filter).await
    }

    async fn version_by_hash(&self, hashes: &FileHashes) -> Result<Option<ProjectVersion>> {
        let fp = hashes.murmur2.ok_or_else(|| {
            PlatformError::InvalidInput("CurseForge needs the murmur2 fingerprint of the file".into())
        })?;
        Ok(self.versions_from_fingerprints(&[fp]).await?.remove(&fp))
    }
}

pub(crate) mod wire {
    use super::*;

    #[derive(Debug, Deserialize)]
    pub struct Data<T> {
        pub data: T,
    }

    #[derive(Debug, Deserialize, Default, Clone, Copy)]
    #[serde(rename_all = "camelCase")]
    pub struct Pagination {
        #[serde(default)]
        pub index: u32,
        #[serde(default)]
        pub page_size: u32,
        #[serde(default)]
        pub total_count: u64,
    }

    #[derive(Debug, Deserialize)]
    pub struct Paged<T> {
        pub data: Vec<T>,
        #[serde(default)]
        pub pagination: Option<Pagination>,
    }

    #[derive(Debug, Deserialize, Default)]
    #[serde(rename_all = "camelCase")]
    pub struct Links {
        #[serde(default)]
        pub website_url: Option<String>,
        #[serde(default)]
        pub wiki_url: Option<String>,
        #[serde(default)]
        pub issues_url: Option<String>,
        #[serde(default)]
        pub source_url: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    pub struct Author {
        pub name: String,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Asset {
        #[serde(default)]
        pub thumbnail_url: Option<String>,
        #[serde(default)]
        pub url: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct CategoryRef {
        #[serde(default)]
        pub name: String,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct FileIndex {
        #[serde(default)]
        pub game_version: String,
        #[serde(default)]
        pub mod_loader: Option<u32>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Mod {
        pub id: u64,
        #[serde(default)]
        pub name: String,
        #[serde(default)]
        pub slug: String,
        #[serde(default)]
        pub links: Links,
        #[serde(default)]
        pub summary: String,
        #[serde(default)]
        pub download_count: f64,
        #[serde(default)]
        pub thumbs_up_count: f64,
        #[serde(default)]
        pub class_id: Option<u32>,
        #[serde(default)]
        pub authors: Vec<Author>,
        #[serde(default)]
        pub logo: Option<Asset>,
        #[serde(default)]
        pub screenshots: Vec<Asset>,
        #[serde(default)]
        pub categories: Vec<CategoryRef>,
        #[serde(default)]
        pub latest_files_indexes: Vec<FileIndex>,
        #[serde(default)]
        pub date_modified: Option<String>,
        #[serde(default)]
        pub allow_mod_distribution: Option<bool>,
    }

    impl Mod {
        fn page_url(&self) -> String {
            self.links
                .website_url
                .clone()
                .filter(|u| u.starts_with("https://"))
                .unwrap_or_else(|| format!("https://www.curseforge.com/projects/{}", self.id))
        }

        fn icon(&self) -> Option<String> {
            self.logo
                .as_ref()
                .and_then(|l| l.thumbnail_url.clone().filter(|u| !u.is_empty()).or_else(|| l.url.clone()))
                .filter(|u| !u.is_empty())
        }

        fn game_versions(&self) -> Vec<String> {
            let mut v: Vec<String> = Vec::new();
            for i in &self.latest_files_indexes {
                if !i.game_version.is_empty() && !v.contains(&i.game_version) {
                    v.push(i.game_version.clone());
                }
            }
            v
        }

        pub fn into_hit(self) -> SearchHit {
            SearchHit {
                platform: Platform::CurseForge,
                page_url: self.page_url(),
                icon_url: self.icon(),
                game_versions: self.game_versions(),
                project_type: self.class_id.and_then(ProjectType::from_curseforge_class),
                id: self.id.to_string(),
                slug: self.slug,
                title: self.name,
                author: self.authors.into_iter().next().map(|a| a.name).unwrap_or_default(),
                description: self.summary,
                downloads: self.download_count.max(0.0) as u64,
                follows: self.thumbs_up_count.max(0.0) as u64,
                categories: self.categories.into_iter().map(|c| c.name).collect(),
                date_modified: self.date_modified,
            }
        }

        pub fn into_project(self) -> CfProject {
            let mut loaders: Vec<String> = Vec::new();
            for i in &self.latest_files_indexes {
                if let Some(l) = i.mod_loader.and_then(loader_from_mod_loader_type) {
                    let s = l.modrinth_slug().unwrap_or_default().to_owned();
                    if !s.is_empty() && !loaders.contains(&s) {
                        loaders.push(s);
                    }
                }
            }
            let class_id = self.class_id;
            let details = ProjectDetails {
                platform: Platform::CurseForge,
                page_url: self.page_url(),
                icon_url: self.icon(),
                game_versions: self.game_versions(),
                project_type: class_id.and_then(ProjectType::from_curseforge_class),
                id: self.id.to_string(),
                slug: self.slug,
                title: self.name,
                description: self.summary,
                // The HTML body comes from `/v1/mods/{id}/description` (not fetched here).
                body: None,
                authors: self.authors.into_iter().map(|a| a.name).collect(),
                gallery: self.screenshots.into_iter().filter_map(|s| s.url).collect(),
                categories: self.categories.into_iter().map(|c| c.name).collect(),
                loaders,
                downloads: self.download_count.max(0.0) as u64,
                follows: self.thumbs_up_count.max(0.0) as u64,
                license: None,
                client_side: SideSupport::Unknown,
                server_side: SideSupport::Unknown,
                source_url: self.links.source_url,
                issues_url: self.links.issues_url,
                wiki_url: self.links.wiki_url,
                allow_distribution: self.allow_mod_distribution,
                date_updated: self.date_modified,
            };
            CfProject { details, class_id }
        }
    }

    #[derive(Debug, Deserialize)]
    pub struct FileHash {
        pub value: String,
        pub algo: u32,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct FileDependency {
        pub mod_id: u64,
        pub relation_type: u32,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct File {
        pub id: u64,
        pub mod_id: u64,
        #[serde(default)]
        pub display_name: String,
        #[serde(default)]
        pub file_name: String,
        #[serde(default)]
        pub release_type: u32,
        #[serde(default)]
        pub hashes: Vec<FileHash>,
        #[serde(default)]
        pub file_date: String,
        #[serde(default)]
        pub file_length: Option<u64>,
        #[serde(default)]
        pub download_url: Option<String>,
        #[serde(default)]
        pub game_versions: Vec<String>,
        #[serde(default)]
        pub dependencies: Vec<FileDependency>,
        #[serde(default)]
        pub file_fingerprint: Option<u32>,
    }

    impl File {
        pub fn into_version(self) -> ProjectVersion {
            let mut loaders = Vec::new();
            let mut game_versions = Vec::new();
            for gv in self.game_versions {
                if let Some(l) = loader_from_str(&gv) {
                    loaders.push(l.modrinth_slug().unwrap_or("vanilla").to_owned());
                } else if gv.starts_with(|c: char| c.is_ascii_digit()) {
                    game_versions.push(gv);
                }
            }
            let mut hashes = FileHashes { murmur2: self.file_fingerprint, ..FileHashes::default() };
            for h in self.hashes {
                match h.algo {
                    1 => hashes.sha1 = Some(h.value.to_ascii_lowercase()),
                    2 => hashes.md5 = Some(h.value.to_ascii_lowercase()),
                    _ => {}
                }
            }
            let url = self.download_url.filter(|u| u.starts_with("https://") || u.starts_with("http://"));
            ProjectVersion {
                platform: Platform::CurseForge,
                id: self.id.to_string(),
                project_id: self.mod_id.to_string(),
                version_number: self.display_name.clone(),
                name: self.display_name,
                channel: match self.release_type {
                    2 => ReleaseChannel::Beta,
                    3 => ReleaseChannel::Alpha,
                    _ => ReleaseChannel::Release,
                },
                game_versions,
                loaders,
                date: self.file_date,
                files: vec![VersionFile {
                    url,
                    filename: self.file_name,
                    size: self.file_length,
                    hashes,
                    primary: true,
                    manual: None,
                }],
                dependencies: self
                    .dependencies
                    .into_iter()
                    .filter_map(|d| {
                        let kind = match d.relation_type {
                            1 => DependencyKind::Embedded,
                            2 => DependencyKind::Optional,
                            3 => DependencyKind::Required,
                            4 => DependencyKind::Tool,
                            5 => DependencyKind::Incompatible,
                            6 => DependencyKind::Include,
                            _ => return None,
                        };
                        Some(Dependency {
                            project_id: Some(d.mod_id.to_string()),
                            version_id: None,
                            file_name: None,
                            kind,
                        })
                    })
                    .collect(),
                changelog: None,
            }
        }
    }

    #[derive(Debug, Deserialize)]
    pub struct ExactMatch {
        pub file: File,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct FingerprintMatches {
        #[serde(default)]
        pub exact_matches: Vec<ExactMatch>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Category {
        pub id: u32,
        #[serde(default)]
        pub name: String,
        #[serde(default)]
        pub slug: String,
        #[serde(default)]
        pub class_id: Option<u32>,
        #[serde(default)]
        pub parent_category_id: Option<u32>,
        #[serde(default)]
        pub is_class: Option<bool>,
        #[serde(default)]
        pub icon_url: Option<String>,
    }

    impl Category {
        pub fn into_model(self) -> CfCategory {
            CfCategory {
                id: self.id,
                name: self.name,
                slug: self.slug,
                class_id: self.class_id,
                parent_category_id: self.parent_category_id,
                is_class: self.is_class.unwrap_or(false),
                icon_url: self.icon_url,
            }
        }
    }
}
