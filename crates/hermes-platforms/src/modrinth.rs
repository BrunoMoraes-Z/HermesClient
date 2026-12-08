//! Modrinth API v2 client (<https://docs.modrinth.com/api/>).
//!
//! The mandatory User-Agent comes from [`HttpClient`] (configured in `hermes-net`).

use std::collections::HashMap;

use async_trait::async_trait;
use hermes_core::LoaderKind;
use hermes_net::{HttpClient, NetError};
use serde::{Deserialize, Serialize};

use crate::hashes::FileHashes;
use crate::model::{
    Dependency, DependencyKind, Platform, ProjectDetails, ProjectType, ProjectVersion, ReleaseChannel, SearchQuery,
    SearchResults, SearchSort, SideSupport, VersionFile, VersionFilter,
};
use crate::urlutil::{build_url, json_array};
use crate::{ContentProvider, PlatformError, Result};

pub const DEFAULT_BASE_URL: &str = "https://api.modrinth.com/v2";
pub const SITE_URL: &str = "https://modrinth.com";
/// Hashes per batch request (the server-side limit is undocumented).
pub const HASH_BATCH: usize = 500;

/// Hash algorithm accepted by the `version_file(s)` endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HashAlgorithm {
    Sha1,
    Sha512,
}

impl HashAlgorithm {
    pub fn as_str(self) -> &'static str {
        match self {
            HashAlgorithm::Sha1 => "sha1",
            HashAlgorithm::Sha512 => "sha512",
        }
    }
}

/// Category (`GET /v2/tag/category`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub name: String,
    pub project_type: String,
    /// UI grouping (`categories`, `features`, `resolutions`, `performance impact`…).
    pub header: String,
}

/// Modrinth loader values (facets/filters) for a [`LoaderKind`].
///
/// Quilt loads Fabric mods, so a Quilt instance accepts both (`docs/03` §6.3).
/// Vanilla does not filter by loader.
pub fn loader_values(loader: LoaderKind) -> Vec<&'static str> {
    match loader {
        LoaderKind::Quilt => vec!["quilt", "fabric"],
        other => other.modrinth_slug().into_iter().collect(),
    }
}

/// Builds search facets: outer arrays are ANDed, inner arrays are ORed.
pub fn search_facets(q: &SearchQuery) -> Vec<Vec<String>> {
    let mut facets = vec![vec![format!("project_type:{}", q.project_type.modrinth_slug())]];
    // Loaders only apply to mods/modpacks (shaders use iris/optifine as their "loader").
    if matches!(q.project_type, ProjectType::Mod | ProjectType::Modpack)
        && let Some(loader) = q.loader
    {
        let values = loader_values(loader);
        if !values.is_empty() {
            facets.push(values.into_iter().map(|l| format!("categories:{l}")).collect());
        }
    }
    if let Some(v) = q.game_version.as_deref().filter(|v| !v.is_empty()) {
        facets.push(vec![format!("versions:{v}")]);
    }
    for c in q.categories.iter().filter(|c| !c.is_empty()) {
        facets.push(vec![format!("categories:{c}")]);
    }
    if q.client_side {
        facets.push(vec!["client_side:required".into(), "client_side:optional".into()]);
    }
    facets
}

pub fn sort_index(sort: SearchSort) -> &'static str {
    match sort {
        SearchSort::Relevance => "relevance",
        SearchSort::Downloads => "downloads",
        SearchSort::Follows => "follows",
        SearchSort::Newest => "newest",
        SearchSort::Updated => "updated",
    }
}

pub fn project_page_url(project_type: &str, slug: &str) -> String {
    let kind = if project_type.is_empty() { "project" } else { project_type };
    format!("{SITE_URL}/{kind}/{slug}")
}

#[derive(Debug, Clone)]
pub struct ModrinthClient {
    http: HttpClient,
    base: String,
}

impl ModrinthClient {
    pub fn new(http: HttpClient) -> Self {
        Self::with_base_url(http, DEFAULT_BASE_URL)
    }

    /// Configurable base URL (staging, fake server in tests).
    pub fn with_base_url(http: HttpClient, base: impl Into<String>) -> Self {
        Self { http, base: base.into() }
    }

    fn url(&self, segments: &[&str], query: &[(&str, String)]) -> Result<String> {
        build_url(&self.base, segments, query)
    }

    pub async fn search(&self, q: &SearchQuery) -> Result<SearchResults> {
        let facets = serde_json::to_string(&search_facets(q)).unwrap_or_else(|_| "[]".into());
        let mut query = vec![
            ("facets", facets),
            ("index", sort_index(q.sort).to_owned()),
            ("offset", q.offset.to_string()),
            ("limit", q.limit.clamp(1, 100).to_string()),
        ];
        if !q.text.is_empty() {
            query.insert(0, ("query", q.text.clone()));
        }
        let url = self.url(&["search"], &query)?;
        let resp: wire::SearchResponse = self.http.get_json(&url).await?;
        Ok(SearchResults {
            hits: resp.hits.into_iter().map(wire::SearchHit::into_model).collect(),
            offset: resp.offset,
            limit: resp.limit,
            total: resp.total_hits,
        })
    }

    pub async fn project(&self, id_or_slug: &str) -> Result<ProjectDetails> {
        let url = self.url(&["project", id_or_slug], &[])?;
        let p: wire::Project = self.http.get_json(&url).await.map_err(|e| not_found(e, id_or_slug))?;
        Ok(p.into_model())
    }

    /// Several projects at once (`GET /v2/projects?ids=[…]`).
    pub async fn projects(&self, ids: &[String]) -> Result<Vec<ProjectDetails>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let url = self.url(&["projects"], &[("ids", json_array(ids))])?;
        let ps: Vec<wire::Project> = self.http.get_json(&url).await?;
        Ok(ps.into_iter().map(wire::Project::into_model).collect())
    }

    pub async fn versions(&self, project: &str, filter: &VersionFilter) -> Result<Vec<ProjectVersion>> {
        let mut query = Vec::new();
        if let Some(loader) = filter.loader {
            let values = loader_values(loader);
            if !values.is_empty() {
                query.push(("loaders", json_array(&values)));
            }
        }
        if let Some(v) = filter.game_version.as_deref().filter(|v| !v.is_empty()) {
            query.push(("game_versions", json_array(&[v])));
        }
        let url = self.url(&["project", project, "version"], &query)?;
        let vs: Vec<wire::Version> = self.http.get_json(&url).await.map_err(|e| not_found(e, project))?;
        Ok(vs.into_iter().map(wire::Version::into_model).collect())
    }

    pub async fn version(&self, version_id: &str) -> Result<ProjectVersion> {
        let url = self.url(&["version", version_id], &[])?;
        let v: wire::Version = self.http.get_json(&url).await.map_err(|e| not_found(e, version_id))?;
        Ok(v.into_model())
    }

    /// `GET /v2/version_file/{hash}`: version owning an identical file. `None` if unknown.
    pub async fn version_from_hash(&self, hash: &str, algorithm: HashAlgorithm) -> Result<Option<ProjectVersion>> {
        let url = self.url(&["version_file", hash], &[("algorithm", algorithm.as_str().to_owned())])?;
        match self.http.get_json::<wire::Version>(&url).await {
            Ok(v) => Ok(Some(v.into_model())),
            Err(NetError::Status { status: 404, .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// `POST /v2/version_files`: `hash → version` map (in batches of [`HASH_BATCH`]).
    pub async fn versions_from_hashes(
        &self,
        hashes: &[String],
        algorithm: HashAlgorithm,
    ) -> Result<HashMap<String, ProjectVersion>> {
        let url = self.url(&["version_files"], &[])?;
        let mut out = HashMap::new();
        for chunk in hashes.chunks(HASH_BATCH) {
            let body =
                wire::HashesBody { hashes: chunk, algorithm: algorithm.as_str(), loaders: None, game_versions: None };
            let map: HashMap<String, wire::Version> = self.http.post_json(&url, &body, &[]).await?;
            out.extend(map.into_iter().map(|(h, v)| (h.to_ascii_lowercase(), v.into_model())));
        }
        Ok(out)
    }

    /// `POST /v2/version_files/update`: batch update check → `hash → newest version` map,
    /// compatible with the given loaders and game versions.
    pub async fn latest_versions_from_hashes(
        &self,
        hashes: &[String],
        algorithm: HashAlgorithm,
        loaders: &[LoaderKind],
        game_versions: &[String],
    ) -> Result<HashMap<String, ProjectVersion>> {
        let url = self.url(&["version_files", "update"], &[])?;
        let mut loader_names: Vec<&str> = Vec::new();
        for l in loaders {
            for v in loader_values(*l) {
                if !loader_names.contains(&v) {
                    loader_names.push(v);
                }
            }
        }
        let mut out = HashMap::new();
        for chunk in hashes.chunks(HASH_BATCH) {
            let body = wire::HashesBody {
                hashes: chunk,
                algorithm: algorithm.as_str(),
                loaders: (!loader_names.is_empty()).then_some(&loader_names[..]),
                game_versions: (!game_versions.is_empty()).then_some(game_versions),
            };
            let map: HashMap<String, wire::Version> = self.http.post_json(&url, &body, &[]).await?;
            out.extend(map.into_iter().map(|(h, v)| (h.to_ascii_lowercase(), v.into_model())));
        }
        Ok(out)
    }

    /// `GET /v2/tag/category` (the caller caches it for 24 h).
    pub async fn categories(&self) -> Result<Vec<Category>> {
        let url = self.url(&["tag", "category"], &[])?;
        let cats: Vec<wire::Category> = self.http.get_json(&url).await?;
        Ok(cats
            .into_iter()
            .map(|c| Category { name: c.name, project_type: c.project_type, header: c.header })
            .collect())
    }
}

fn not_found(e: NetError, what: &str) -> PlatformError {
    match e {
        NetError::Status { status: 404, .. } => {
            PlatformError::NotFound { platform: Platform::Modrinth, what: what.to_owned() }
        }
        other => other.into(),
    }
}

#[async_trait]
impl ContentProvider for ModrinthClient {
    fn platform(&self) -> Platform {
        Platform::Modrinth
    }

    async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
        ModrinthClient::search(self, query).await
    }

    async fn project(&self, id: &str) -> Result<ProjectDetails> {
        ModrinthClient::project(self, id).await
    }

    async fn versions(&self, project_id: &str, filter: &VersionFilter) -> Result<Vec<ProjectVersion>> {
        ModrinthClient::versions(self, project_id, filter).await
    }

    async fn version_by_hash(&self, hashes: &FileHashes) -> Result<Option<ProjectVersion>> {
        if let Some(h) = &hashes.sha512 {
            self.version_from_hash(h, HashAlgorithm::Sha512).await
        } else if let Some(h) = &hashes.sha1 {
            self.version_from_hash(h, HashAlgorithm::Sha1).await
        } else {
            Err(PlatformError::InvalidInput("Modrinth needs sha512 or sha1 to identify a file".into()))
        }
    }
}

/// API JSON shapes (only the fields we use; the rest is ignored).
pub(crate) mod wire {
    use super::*;

    #[derive(Debug, Deserialize)]
    pub struct SearchResponse {
        #[serde(default)]
        pub hits: Vec<SearchHit>,
        #[serde(default)]
        pub offset: u32,
        #[serde(default)]
        pub limit: u32,
        #[serde(default)]
        pub total_hits: u64,
    }

    #[derive(Debug, Deserialize)]
    pub struct SearchHit {
        pub project_id: String,
        #[serde(default)]
        pub project_type: String,
        #[serde(default)]
        pub slug: Option<String>,
        #[serde(default)]
        pub author: String,
        #[serde(default)]
        pub title: String,
        #[serde(default)]
        pub description: String,
        #[serde(default)]
        pub categories: Vec<String>,
        #[serde(default)]
        pub versions: Vec<String>,
        #[serde(default)]
        pub downloads: u64,
        #[serde(default)]
        pub follows: u64,
        #[serde(default)]
        pub icon_url: Option<String>,
        #[serde(default)]
        pub date_modified: Option<String>,
    }

    impl SearchHit {
        pub fn into_model(self) -> crate::model::SearchHit {
            let slug = self.slug.unwrap_or_else(|| self.project_id.clone());
            crate::model::SearchHit {
                platform: Platform::Modrinth,
                page_url: project_page_url(&self.project_type, &slug),
                project_type: ProjectType::from_modrinth(&self.project_type),
                id: self.project_id,
                slug,
                title: self.title,
                author: self.author,
                description: self.description,
                icon_url: self.icon_url.filter(|u| !u.is_empty()),
                downloads: self.downloads,
                follows: self.follows,
                categories: self.categories,
                game_versions: self.versions,
                date_modified: self.date_modified,
            }
        }
    }

    #[derive(Debug, Deserialize)]
    pub struct License {
        #[serde(default)]
        pub id: String,
        #[serde(default)]
        pub name: String,
    }

    #[derive(Debug, Deserialize)]
    pub struct GalleryImage {
        pub url: String,
        #[serde(default)]
        pub featured: bool,
    }

    #[derive(Debug, Deserialize)]
    pub struct Project {
        pub id: String,
        #[serde(default)]
        pub slug: Option<String>,
        #[serde(default)]
        pub project_type: String,
        #[serde(default)]
        pub title: String,
        #[serde(default)]
        pub description: String,
        #[serde(default)]
        pub body: Option<String>,
        #[serde(default)]
        pub categories: Vec<String>,
        #[serde(default)]
        pub additional_categories: Vec<String>,
        #[serde(default)]
        pub client_side: String,
        #[serde(default)]
        pub server_side: String,
        #[serde(default)]
        pub issues_url: Option<String>,
        #[serde(default)]
        pub source_url: Option<String>,
        #[serde(default)]
        pub wiki_url: Option<String>,
        #[serde(default)]
        pub icon_url: Option<String>,
        #[serde(default)]
        pub downloads: u64,
        #[serde(default)]
        pub followers: u64,
        #[serde(default)]
        pub license: Option<License>,
        #[serde(default)]
        pub game_versions: Vec<String>,
        #[serde(default)]
        pub loaders: Vec<String>,
        #[serde(default)]
        pub gallery: Vec<GalleryImage>,
        #[serde(default)]
        pub updated: Option<String>,
    }

    impl Project {
        pub fn into_model(self) -> ProjectDetails {
            let slug = self.slug.unwrap_or_else(|| self.id.clone());
            let mut gallery = self.gallery;
            gallery.sort_by_key(|g| !g.featured);
            let mut categories = self.categories;
            categories.extend(self.additional_categories);
            ProjectDetails {
                platform: Platform::Modrinth,
                page_url: project_page_url(&self.project_type, &slug),
                project_type: ProjectType::from_modrinth(&self.project_type),
                id: self.id,
                slug,
                title: self.title,
                description: self.description,
                body: self.body,
                // Modrinth only exposes the team id; names need `/team/{id}/members`.
                authors: Vec::new(),
                icon_url: self.icon_url.filter(|u| !u.is_empty()),
                gallery: gallery.into_iter().map(|g| g.url).collect(),
                categories,
                game_versions: self.game_versions,
                loaders: self.loaders,
                downloads: self.downloads,
                follows: self.followers,
                license: self.license.map(|l| if l.name.is_empty() { l.id } else { l.name }),
                client_side: SideSupport::from_modrinth(&self.client_side),
                server_side: SideSupport::from_modrinth(&self.server_side),
                source_url: self.source_url,
                issues_url: self.issues_url,
                wiki_url: self.wiki_url,
                allow_distribution: None,
                date_updated: self.updated,
            }
        }
    }

    #[derive(Debug, Deserialize)]
    pub struct Hashes {
        #[serde(default)]
        pub sha1: Option<String>,
        #[serde(default)]
        pub sha512: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    pub struct File {
        pub hashes: Hashes,
        pub url: String,
        pub filename: String,
        #[serde(default)]
        pub primary: bool,
        #[serde(default)]
        pub size: Option<u64>,
    }

    #[derive(Debug, Deserialize)]
    pub struct Dep {
        #[serde(default)]
        pub version_id: Option<String>,
        #[serde(default)]
        pub project_id: Option<String>,
        #[serde(default)]
        pub file_name: Option<String>,
        pub dependency_type: String,
    }

    #[derive(Debug, Deserialize)]
    pub struct Version {
        pub id: String,
        pub project_id: String,
        #[serde(default)]
        pub name: String,
        #[serde(default)]
        pub version_number: String,
        #[serde(default)]
        pub changelog: Option<String>,
        #[serde(default)]
        pub dependencies: Vec<Dep>,
        #[serde(default)]
        pub game_versions: Vec<String>,
        #[serde(default)]
        pub version_type: String,
        #[serde(default)]
        pub loaders: Vec<String>,
        #[serde(default)]
        pub date_published: String,
        #[serde(default)]
        pub files: Vec<File>,
    }

    impl Version {
        pub fn into_model(self) -> ProjectVersion {
            ProjectVersion {
                platform: Platform::Modrinth,
                id: self.id,
                project_id: self.project_id,
                name: self.name,
                version_number: self.version_number,
                channel: match self.version_type.as_str() {
                    "beta" => ReleaseChannel::Beta,
                    "alpha" => ReleaseChannel::Alpha,
                    _ => ReleaseChannel::Release,
                },
                game_versions: self.game_versions,
                loaders: self.loaders.into_iter().map(|l| l.to_ascii_lowercase()).collect(),
                date: self.date_published,
                files: self
                    .files
                    .into_iter()
                    .map(|f| VersionFile {
                        url: Some(f.url),
                        filename: f.filename,
                        size: f.size,
                        hashes: FileHashes {
                            sha1: f.hashes.sha1.map(|h| h.to_ascii_lowercase()),
                            sha512: f.hashes.sha512.map(|h| h.to_ascii_lowercase()),
                            md5: None,
                            murmur2: None,
                        },
                        primary: f.primary,
                        manual: None,
                    })
                    .collect(),
                dependencies: self
                    .dependencies
                    .into_iter()
                    .filter_map(|d| {
                        let kind = match d.dependency_type.as_str() {
                            "required" => DependencyKind::Required,
                            "optional" => DependencyKind::Optional,
                            "incompatible" => DependencyKind::Incompatible,
                            "embedded" => DependencyKind::Embedded,
                            _ => return None,
                        };
                        Some(Dependency {
                            project_id: d.project_id,
                            version_id: d.version_id,
                            file_name: d.file_name,
                            kind,
                        })
                    })
                    .collect(),
                changelog: self.changelog,
            }
        }
    }

    #[derive(Debug, Serialize)]
    pub struct HashesBody<'a> {
        pub hashes: &'a [String],
        pub algorithm: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub loaders: Option<&'a [&'a str]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub game_versions: Option<&'a [String]>,
    }

    #[derive(Debug, Deserialize)]
    pub struct Category {
        pub name: String,
        #[serde(default)]
        pub project_type: String,
        #[serde(default)]
        pub header: String,
    }
}
