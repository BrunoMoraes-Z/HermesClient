use async_trait::async_trait;

use crate::Result;
use crate::hashes::FileHashes;
use crate::model::{Platform, ProjectDetails, ProjectVersion, SearchQuery, SearchResults, VersionFilter};

/// Common operations of a content platform (Modrinth, CurseForge).
///
/// Object-safe: the UI keeps a `Vec<Arc<dyn ContentProvider>>`.
#[async_trait]
pub trait ContentProvider: Send + Sync {
    fn platform(&self) -> Platform;

    /// `false` when the provider is disabled (e.g. CurseForge without a key). Calls then fail
    /// with [`crate::PlatformError::Disabled`].
    fn is_enabled(&self) -> bool {
        true
    }

    async fn search(&self, query: &SearchQuery) -> Result<SearchResults>;

    /// Project by id (or slug, on Modrinth).
    async fn project(&self, id: &str) -> Result<ProjectDetails>;

    /// Versions/files of a project filtered by loader and game version (newest first).
    async fn versions(&self, project_id: &str, filter: &VersionFilter) -> Result<Vec<ProjectVersion>>;

    /// Identifies a local file by its published version (provenance).
    /// Modrinth uses sha512/sha1; CurseForge uses the murmur2 fingerprint.
    /// `Ok(None)` when the platform does not know the file.
    async fn version_by_hash(&self, hashes: &FileHashes) -> Result<Option<ProjectVersion>>;
}
