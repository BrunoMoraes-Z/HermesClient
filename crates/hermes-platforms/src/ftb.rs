//! Feed The Beast (FTB) — **experimental** client: listing, pack details, version manifests and
//! the install plan ([`ftb_plan`] / [`resolve_ftb_pack`]).
//!
//! Policy (decision D11, `docs/03-integrations.md` §5.4): downloads were enabled by the maintainers
//! without a written authorization from FTB (December 2026). The API at `api.feed-the-beast.com`
//! is not officially documented; fields follow observed responses, implemented from the observed
//! behavior only (no launcher code).
//!
//! A version manifest lists `targets` (game version and mod loader) and `files`. A file has a
//! direct `url`, or only a `curseforge {project, file}` reference that is resolved through the
//! CurseForge API (falling into the manual "blocked files" flow when the author disallows
//! third-party downloads). Server-only files are skipped.

use std::collections::HashMap;

use hermes_core::{LoaderKind, Message};
use hermes_net::{HttpClient, NetError};
use serde::Deserialize;

use crate::curseforge::{CfProject, CurseForgeClient, file_page_url};
use crate::hashes::FileHashes;
use crate::model::{ManualDownload, Platform, ProjectVersion};
use crate::pack::{PackError, PackFormat, PackPlan, PlannedDownload, PlannedSource, sanitize_rel_path};
use crate::urlutil::build_url;
use crate::{PlatformError, Result};

pub const DEFAULT_BASE_URL: &str = "https://api.feed-the-beast.com/v1/modpacks/public";
/// Marker for the UI: features backed by this module must be labelled experimental.
pub const EXPERIMENTAL: bool = true;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbArt {
    pub url: String,
    /// `square`, `logo`, `splash`, …
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbAuthor {
    pub name: String,
    #[serde(default)]
    pub website: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbTag {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbTarget {
    /// `minecraft`, `neoforge`, `forge`, `fabric`, `java`, …
    pub name: String,
    pub version: String,
    /// `game`, `modloader`, `runtime`.
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbVersion {
    pub id: i64,
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub updated: Option<i64>,
    #[serde(default)]
    pub targets: Vec<FtbTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbModpack {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub synopsis: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub art: Vec<FtbArt>,
    #[serde(default)]
    pub authors: Vec<FtbAuthor>,
    #[serde(default)]
    pub tags: Vec<FtbTag>,
    #[serde(default)]
    pub versions: Vec<FtbVersion>,
    #[serde(default)]
    pub installs: u64,
    #[serde(default)]
    pub plays: u64,
}

impl FtbModpack {
    /// Square art for the icon picker (falls back to `logo`).
    pub fn icon_url(&self) -> Option<&str> {
        ["square", "logo"]
            .into_iter()
            .find_map(|k| self.art.iter().find(|a| a.kind == k && a.url.starts_with("https://")))
            .map(|a| a.url.as_str())
    }

    /// Public page of the pack on the FTB website (where users install it with the FTB App).
    pub fn website_url(&self) -> String {
        website_url(self.id, self.slug.as_deref())
    }
}

/// `https://www.feed-the-beast.com/modpacks/<id>-<slug>` (the site resolves the id alone too).
pub fn website_url(id: i64, slug: Option<&str>) -> String {
    let slug: String =
        slug.unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(120).collect();
    if slug.is_empty() {
        format!("https://www.feed-the-beast.com/modpacks/{id}")
    } else {
        format!("https://www.feed-the-beast.com/modpacks/{id}-{slug}")
    }
}

#[cfg(test)]
mod website_tests {
    #[test]
    fn website_urls() {
        assert_eq!(
            super::website_url(126, Some("ftb-presents-direwolf20-121")),
            "https://www.feed-the-beast.com/modpacks/126-ftb-presents-direwolf20-121"
        );
        assert_eq!(super::website_url(5, Some("../x?y")), "https://www.feed-the-beast.com/modpacks/5-xy");
        assert_eq!(super::website_url(5, None), "https://www.feed-the-beast.com/modpacks/5");
    }
}

/// CurseForge reference of a manifest file (`curseforge: {project, file}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct FtbCurseRef {
    pub project: u64,
    pub file: u64,
}

/// A file of a version manifest.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbFile {
    #[serde(default)]
    pub id: i64,
    /// Folder relative to the game directory (`./mods/`, `config/`).
    #[serde(default)]
    pub path: String,
    pub name: String,
    /// Empty or missing when the file only lives on CurseForge.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub clientonly: bool,
    #[serde(default)]
    pub serveronly: bool,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub curseforge: Option<FtbCurseRef>,
}

/// `GET /modpack/{pack}/{version}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FtbVersionManifest {
    pub id: i64,
    #[serde(default)]
    pub parent: i64,
    pub name: String,
    #[serde(default)]
    pub targets: Vec<FtbTarget>,
    #[serde(default)]
    pub files: Vec<FtbFile>,
}

/// Most files accepted in one manifest (real packs have a few hundred to a few thousand).
pub const MAX_MANIFEST_FILES: usize = 20_000;

/// Hosts that serve FTB's own files. FTB is reported to reject parallel requests: downloads from
/// these hosts run one at a time.
pub fn is_ftb_host(url: &str) -> bool {
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_ascii_lowercase)).unwrap_or_default();
    ["feed-the-beast.com", "modpacks.ch", "creeper.host", "creeperhost.net"]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

fn loader_of(name: &str) -> Option<LoaderKind> {
    match name.to_ascii_lowercase().as_str() {
        "forge" => Some(LoaderKind::Forge),
        "neoforge" => Some(LoaderKind::NeoForge),
        "fabric" => Some(LoaderKind::Fabric),
        "quilt" => Some(LoaderKind::Quilt),
        _ => None,
    }
}

fn nonempty(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Builds the install plan of a version. `cf_files`/`cf_projects` are the CurseForge files and
/// projects of the manifest's CurseForge-only entries (empty without a CurseForge API key: those
/// entries then become manual downloads, matched by the manifest's SHA-1).
pub fn ftb_plan(
    pack: &FtbModpack,
    manifest: &FtbVersionManifest,
    cf_files: &[ProjectVersion],
    cf_projects: &[CfProject],
) -> std::result::Result<PackPlan, PackError> {
    let invalid = |message: String| PackError::InvalidManifest { file: "FTB version manifest", message };
    if manifest.files.len() > MAX_MANIFEST_FILES {
        return Err(invalid(format!("{} files", manifest.files.len())));
    }
    let game_version = manifest
        .targets
        .iter()
        .find(|t| t.kind == "game" && t.name.eq_ignore_ascii_case("minecraft"))
        .map(|t| t.version.trim().to_owned())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| invalid("no Minecraft target".into()))?;
    let mut warnings = Vec::new();
    let (mut loader, mut loader_version) = (LoaderKind::Vanilla, None);
    for t in manifest.targets.iter().filter(|t| t.kind == "modloader") {
        match loader_of(&t.name) {
            Some(k) if loader == LoaderKind::Vanilla => (loader, loader_version) = (k, Some(t.version.clone())),
            Some(_) => {}
            None => return Err(PackError::Unsupported(format!("mod loader {:?}", t.name))),
        }
    }
    let files_by_id: HashMap<&str, &ProjectVersion> = cf_files.iter().map(|f| (f.id.as_str(), f)).collect();
    let projects_by_id: HashMap<&str, &CfProject> = cf_projects.iter().map(|p| (p.details.id.as_str(), p)).collect();
    let mut downloads = Vec::new();
    let mut manual = Vec::new();
    for f in manifest.files.iter().filter(|f| !f.serveronly) {
        let folder = f.path.trim().trim_start_matches("./").trim_matches('/');
        let dest_rel =
            sanitize_rel_path(&if folder.is_empty() { f.name.clone() } else { format!("{folder}/{}", f.name) })?;
        if dest_rel.starts_with("jarmods/") {
            warnings.push(Message::new("platforms-pack-warn-ftb-jarmod").arg("name", f.name.as_str()));
            continue;
        }
        let sha1 = nonempty(&f.sha1).map(|h| h.to_ascii_lowercase());
        let mut hashes = FileHashes { sha1: sha1.clone(), ..FileHashes::default() };
        let source = f.curseforge.map(|c| PlannedSource {
            platform: Platform::CurseForge,
            project_id: c.project.to_string(),
            file_id: c.file.to_string(),
        });
        if let Some(url) = nonempty(&f.url) {
            if !url.starts_with("https://") {
                return Err(PackError::DisallowedDomain { path: dest_rel, url: url.to_owned() });
            }
            downloads.push(PlannedDownload {
                urls: vec![url.to_owned()],
                dest_rel,
                hashes,
                size: f.size,
                optional: false,
                enabled_by_default: true,
                source,
            });
            continue;
        }
        let Some(cf) = f.curseforge else {
            return Err(invalid(format!("{} has no download URL", f.name)));
        };
        let (pid, fid) = (cf.project.to_string(), cf.file.to_string());
        let cf_file = files_by_id.get(fid.as_str()).filter(|v| v.project_id == pid);
        let project = projects_by_id.get(pid.as_str());
        let primary = cf_file.and_then(|v| v.primary_file());
        if let Some(p) = primary {
            // CurseForge hashes complete the manifest's SHA-1 (the manifest's one wins).
            hashes = FileHashes { sha1: sha1.clone().or_else(|| p.hashes.sha1.clone()), ..p.hashes.clone() };
        }
        let distributable = project.and_then(|p| p.details.allow_distribution) != Some(false);
        match primary.and_then(|p| p.url.clone()).filter(|_| distributable) {
            Some(url) => downloads.push(PlannedDownload {
                urls: vec![url],
                dest_rel,
                hashes,
                size: f.size.or(primary.and_then(|p| p.size)),
                optional: false,
                enabled_by_default: true,
                source,
            }),
            None => manual.push(ManualDownload {
                platform: Platform::CurseForge,
                page_url: file_page_url(project.map(|p| p.details.page_url.as_str()), cf.project, cf.file),
                file_name: f.name.clone(),
                project_id: pid,
                file_id: fid,
                size: f.size,
                hashes,
                dest_rel: Some(dest_rel),
            }),
        }
    }
    if !manual.is_empty() {
        warnings.push(Message::new("platforms-pack-warn-manual-downloads").arg("count", manual.len() as u64));
    }
    Ok(PackPlan {
        format: PackFormat::Ftb,
        name: pack.name.clone(),
        version: Some(manifest.name.clone()),
        summary: pack.synopsis.clone(),
        author: pack.authors.first().map(|a| a.name.clone()),
        game_version,
        loader,
        loader_version,
        downloads,
        overrides: Vec::new(),
        manual,
        warnings,
    })
}

/// Fetches a version manifest and builds its plan, resolving CurseForge-only files through
/// `curseforge` when it is enabled (an API key is configured).
pub async fn resolve_ftb_pack(
    ftb: &FtbClient,
    curseforge: Option<&CurseForgeClient>,
    pack: &FtbModpack,
    version_id: i64,
) -> Result<PackPlan> {
    let manifest = ftb.version(pack.id, version_id).await?;
    let refs: Vec<FtbCurseRef> = manifest
        .files
        .iter()
        .filter(|f| !f.serveronly && nonempty(&f.url).is_none())
        .filter_map(|f| f.curseforge)
        .collect();
    let (mut files, mut projects) = (Vec::new(), Vec::new());
    if let Some(cf) = curseforge.filter(|c| c.is_enabled())
        && !refs.is_empty()
    {
        let ids: Vec<u64> = refs.iter().map(|r| r.file).collect();
        files = cf.files_by_id_raw(&ids).await?;
        let mut mods: Vec<u64> = refs.iter().map(|r| r.project).collect();
        mods.sort_unstable();
        mods.dedup();
        projects = cf.projects(&mods).await?;
    }
    Ok(ftb_plan(pack, &manifest, &files, &projects)?)
}

#[derive(Debug, Deserialize)]
struct Status {
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PackList {
    #[serde(default)]
    packs: Vec<i64>,
}

#[derive(Debug, Clone)]
pub struct FtbClient {
    http: HttpClient,
    base: String,
}

impl FtbClient {
    pub fn new(http: HttpClient) -> Self {
        Self::with_base_url(http, DEFAULT_BASE_URL)
    }

    pub fn with_base_url(http: HttpClient, base: impl Into<String>) -> Self {
        Self { http, base: base.into() }
    }

    async fn get_checked<T: serde::de::DeserializeOwned>(&self, url: &str, what: &str) -> Result<T> {
        let value: serde_json::Value = match self.http.get_json(url).await {
            Ok(v) => v,
            Err(NetError::Status { status: 404, .. }) => {
                return Err(PlatformError::NotFound { platform: Platform::Ftb, what: what.to_owned() });
            }
            Err(e) => return Err(e.into()),
        };
        let status: Status = serde_json::from_value(value.clone())
            .map_err(|e| PlatformError::InvalidResponse { platform: Platform::Ftb, message: e.to_string() })?;
        if status.status != "success" {
            return Err(PlatformError::InvalidResponse {
                platform: Platform::Ftb,
                message: status.message.unwrap_or_else(|| format!("status {:?}", status.status)),
            });
        }
        serde_json::from_value(value)
            .map_err(|e| PlatformError::InvalidResponse { platform: Platform::Ftb, message: e.to_string() })
    }

    /// Ids of all public packs.
    pub async fn list_all(&self) -> Result<Vec<i64>> {
        let url = build_url(&self.base, &["modpack", "all"], &[])?;
        Ok(self.get_checked::<PackList>(&url, "all").await?.packs)
    }

    /// Ids of packs matching `term`.
    pub async fn search(&self, term: &str, limit: u32) -> Result<Vec<i64>> {
        let url = build_url(
            &self.base,
            &["modpack", "search", &limit.clamp(1, 100).to_string()],
            &[("term", term.to_owned())],
        )?;
        Ok(self.get_checked::<PackList>(&url, term).await?.packs)
    }

    /// Ids of the most installed packs.
    pub async fn popular(&self, limit: u32) -> Result<Vec<i64>> {
        let url = build_url(&self.base, &["modpack", "popular", "installs", &limit.clamp(1, 100).to_string()], &[])?;
        Ok(self.get_checked::<PackList>(&url, "popular").await?.packs)
    }

    /// Pack details and version list.
    pub async fn modpack(&self, id: i64) -> Result<FtbModpack> {
        let id = id.to_string();
        let url = build_url(&self.base, &["modpack", &id], &[])?;
        self.get_checked(&url, &id).await
    }

    /// Version manifest (targets and files) of a pack version.
    pub async fn version(&self, pack_id: i64, version_id: i64) -> Result<FtbVersionManifest> {
        let (pack, version) = (pack_id.to_string(), version_id.to_string());
        let url = build_url(&self.base, &["modpack", &pack, &version], &[])?;
        self.get_checked(&url, &format!("{pack}/{version}")).await
    }
}

#[cfg(test)]
mod plan_tests {
    use super::*;

    fn pack() -> FtbModpack {
        serde_json::from_value(serde_json::json!({
            "id": 126, "name": "FTB Test", "synopsis": "s", "authors": [{"name": "FTB Team"}], "versions": []
        }))
        .unwrap()
    }

    fn manifest(files: serde_json::Value) -> FtbVersionManifest {
        serde_json::from_value(serde_json::json!({
            "id": 900, "parent": 126, "name": "1.2.0",
            "targets": [
                {"name": "minecraft", "version": "1.21.1", "type": "game"},
                {"name": "neoforge", "version": "21.1.77", "type": "modloader"},
                {"name": "java", "version": "21", "type": "runtime"}
            ],
            "files": files
        }))
        .unwrap()
    }

    #[test]
    fn plans_direct_curseforge_and_server_files() {
        let m = manifest(serde_json::json!([
            {"id": 1, "path": "./mods/", "name": "a.jar", "url": "https://dist.modpacks.ch/a.jar", "sha1": "AA", "size": 3},
            {"id": 2, "path": "./config/", "name": "b.toml", "url": "https://dist.modpacks.ch/b.toml", "sha1": "bb"},
            {"id": 3, "path": "./mods/", "name": "server.jar", "url": "https://x.com/s.jar", "serveronly": true},
            {"id": 4, "path": "./mods/", "name": "cf.jar", "url": "", "sha1": "cc", "size": 9, "curseforge": {"project": 10, "file": 20}}
        ]));
        let p = ftb_plan(&pack(), &m, &[], &[]).unwrap();
        assert_eq!(p.format, PackFormat::Ftb);
        assert_eq!(
            (p.game_version.as_str(), p.loader, p.loader_version.as_deref()),
            ("1.21.1", LoaderKind::NeoForge, Some("21.1.77"))
        );
        let dests: Vec<_> = p.downloads.iter().map(|d| d.dest_rel.as_str()).collect();
        assert_eq!(dests, ["mods/a.jar", "config/b.toml"]);
        assert_eq!(p.downloads[0].hashes.sha1.as_deref(), Some("aa"));
        // No CurseForge API: the CurseForge-only file is a manual download matched by SHA-1.
        assert_eq!(p.manual.len(), 1);
        assert_eq!(p.manual[0].dest_rel.as_deref(), Some("mods/cf.jar"));
        assert_eq!(p.manual[0].page_url, "https://www.curseforge.com/projects/10");
        assert_eq!(p.manual[0].hashes.sha1.as_deref(), Some("cc"));
    }

    #[test]
    fn rejects_unsafe_and_incomplete_manifests() {
        let evil = manifest(serde_json::json!([{"path": "../../", "name": "x.jar", "url": "https://a.b/x"}]));
        assert!(ftb_plan(&pack(), &evil, &[], &[]).is_err());
        let http = manifest(serde_json::json!([{"path": "mods", "name": "x.jar", "url": "http://a.b/x"}]));
        assert!(matches!(ftb_plan(&pack(), &http, &[], &[]), Err(PackError::DisallowedDomain { .. })));
        let orphan = manifest(serde_json::json!([{"path": "mods", "name": "x.jar"}]));
        assert!(ftb_plan(&pack(), &orphan, &[], &[]).is_err());
        let mut no_game = manifest(serde_json::json!([]));
        no_game.targets.retain(|t| t.kind != "game");
        assert!(ftb_plan(&pack(), &no_game, &[], &[]).is_err());
    }

    #[test]
    fn ftb_hosts() {
        assert!(is_ftb_host("https://dist.modpacks.ch/a.jar"));
        assert!(is_ftb_host("https://api.feed-the-beast.com/x"));
        assert!(!is_ftb_host("https://edge.forgecdn.net/files/a.jar"));
        assert!(!is_ftb_host("https://evilmodpacks.ch/a.jar"));
    }
}
