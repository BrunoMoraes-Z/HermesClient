//! CurseForge modpack zip: `manifest.json` (`manifestType: minecraftModpack`) + overrides.
//!
//! The manifest only has `projectID`/`fileID`; URLs come from the API (`POST /v1/mods/files` and
//! `POST /v1/mods`). [`CurseForgePack::plan`] is pure (testable offline);
//! [`resolve_curseforge_pack`] performs the calls and builds the plan.

use std::collections::HashMap;
use std::io::{Read, Seek};

use hermes_core::{LoaderKind, Message};
use serde::{Deserialize, Serialize};

use super::{
    OverrideEntry, PackError, PackFormat, PackLimits, PackPlan, PlannedDownload, PlannedSource, SafeArchive,
    sanitize_file_name, sanitize_rel_path,
};
use crate::curseforge::{CLASS_WORLDS, CfProject, CurseForgeClient, apply_manual};
use crate::model::{Platform, ProjectType, ProjectVersion};

pub const MANIFEST_FILE: &str = "manifest.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeManifest {
    pub minecraft: ManifestMinecraft,
    #[serde(default)]
    pub manifest_type: String,
    #[serde(default)]
    pub manifest_version: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub files: Vec<ManifestFile>,
    #[serde(default)]
    pub overrides: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestMinecraft {
    pub version: String,
    #[serde(default)]
    pub mod_loaders: Vec<ManifestLoader>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestLoader {
    pub id: String,
    #[serde(default)]
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFile {
    #[serde(rename = "projectID")]
    pub project_id: u64,
    #[serde(rename = "fileID")]
    pub file_id: u64,
    #[serde(default = "default_true")]
    pub required: bool,
}

fn default_true() -> bool {
    true
}

/// Parses `modLoaders[].id` (`forge-47.2.0`, `neoforge-20.4.237`, `fabric-0.15.11`, `quilt-0.26.0`).
pub fn parse_loader_id(id: &str) -> Option<(LoaderKind, String)> {
    let (name, ver) = id.split_once('-')?;
    let kind = match name.to_ascii_lowercase().as_str() {
        "forge" => LoaderKind::Forge,
        "neoforge" => LoaderKind::NeoForge,
        "fabric" => LoaderKind::Fabric,
        "quilt" => LoaderKind::Quilt,
        _ => return None,
    };
    (!ver.is_empty()).then(|| (kind, ver.to_owned()))
}

/// CurseForge pack read from the zip, without file URLs yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurseForgePack {
    pub manifest: CurseForgeManifest,
    pub overrides: Vec<OverrideEntry>,
}

pub fn parse_curseforge_pack<R: Read + Seek>(
    reader: R,
    limits: PackLimits,
) -> Result<(CurseForgePack, SafeArchive<R>), PackError> {
    let mut archive = SafeArchive::open(reader, limits)?;
    let pack = pack_from_archive(&mut archive)?;
    Ok((pack, archive))
}

pub(crate) fn pack_from_archive<R: Read + Seek>(archive: &mut SafeArchive<R>) -> Result<CurseForgePack, PackError> {
    let limits = archive.limits();
    if !archive.contains_file(MANIFEST_FILE) {
        return Err(PackError::MissingFile { file: MANIFEST_FILE });
    }
    let bytes = archive.read_entry(MANIFEST_FILE, limits.max_manifest_bytes)?;
    let manifest: CurseForgeManifest = serde_json::from_slice(&bytes)
        .map_err(|e| PackError::InvalidManifest { file: MANIFEST_FILE, message: e.to_string() })?;
    if manifest.manifest_type != "minecraftModpack" {
        return Err(PackError::Unsupported(format!("manifestType {:?}", manifest.manifest_type)));
    }
    if manifest.minecraft.version.trim().is_empty() {
        return Err(PackError::InvalidManifest { file: MANIFEST_FILE, message: "empty minecraft.version".into() });
    }
    if manifest.files.len() > limits.max_files {
        return Err(PackError::TooManyEntries { limit: limits.max_files });
    }
    let overrides_dir = sanitize_rel_path(manifest.overrides.as_deref().unwrap_or("overrides"))?;
    let overrides = archive.overrides_from_prefixes(&[&overrides_dir]);
    Ok(CurseForgePack { manifest, overrides })
}

impl CurseForgePack {
    pub fn file_ids(&self) -> Vec<u64> {
        self.manifest.files.iter().map(|f| f.file_id).collect()
    }

    /// Builds the plan from files (`POST /v1/mods/files`) and projects (`POST /v1/mods`).
    pub fn plan(&self, files: &[ProjectVersion], projects: &[CfProject]) -> Result<PackPlan, PackError> {
        let m = &self.manifest;
        let mut warnings = Vec::new();
        let loader = m.minecraft.mod_loaders.iter().find(|l| l.primary).or_else(|| m.minecraft.mod_loaders.first());
        let (loader, loader_version) = match loader {
            None => (LoaderKind::Vanilla, None),
            Some(l) => match parse_loader_id(&l.id) {
                Some((k, v)) => (k, Some(v)),
                None => return Err(PackError::Unsupported(format!("mod loader {:?}", l.id))),
            },
        };

        let files_by_id: HashMap<&str, &ProjectVersion> = files.iter().map(|f| (f.id.as_str(), f)).collect();
        let projects_by_id: HashMap<&str, &CfProject> = projects.iter().map(|p| (p.details.id.as_str(), p)).collect();
        let mut downloads = Vec::new();
        let mut manual = Vec::new();
        for mf in &m.files {
            let fid = mf.file_id.to_string();
            let pid = mf.project_id.to_string();
            let Some(version) = files_by_id.get(fid.as_str()) else {
                warnings.push(
                    Message::new("platforms-pack-warn-file-not-found")
                        .arg("project", pid.as_str())
                        .arg("file", fid.as_str()),
                );
                continue;
            };
            if version.project_id != pid {
                warnings.push(
                    Message::new("platforms-pack-warn-file-project-mismatch")
                        .arg("project", pid.as_str())
                        .arg("file", fid.as_str()),
                );
                continue;
            }
            let project = projects_by_id.get(pid.as_str());
            let class_id = project.and_then(|p| p.class_id);
            if class_id == Some(CLASS_WORLDS) {
                warnings.push(Message::new("platforms-pack-warn-world-skipped").arg("name", version.name.as_str()));
                continue;
            }
            let folder = class_id
                .and_then(ProjectType::from_curseforge_class)
                .and_then(ProjectType::install_folder)
                .unwrap_or("mods");
            let mut version = (*version).clone();
            let website = project.map(|p| p.details.page_url.as_str());
            if project.and_then(|p| p.details.allow_distribution) == Some(false) {
                for f in &mut version.files {
                    f.url = None;
                }
            }
            apply_manual(&mut version, website);
            let Some(file) = version.primary_file() else { continue };
            let file_name = sanitize_file_name(&file.filename)?;
            let dest_rel = format!("{folder}/{file_name}");
            match &file.url {
                Some(url) => downloads.push(PlannedDownload {
                    urls: vec![url.clone()],
                    dest_rel,
                    hashes: file.hashes.clone(),
                    size: file.size,
                    optional: !mf.required,
                    enabled_by_default: mf.required,
                    source: Some(PlannedSource { platform: Platform::CurseForge, project_id: pid, file_id: fid }),
                }),
                None => {
                    if let Some(mut md) = file.manual.clone() {
                        md.dest_rel = Some(dest_rel);
                        manual.push(md);
                    }
                }
            }
        }
        if !manual.is_empty() {
            warnings.push(Message::new("platforms-pack-warn-manual-downloads").arg("count", manual.len() as u64));
        }
        Ok(PackPlan {
            format: PackFormat::CurseForge,
            name: m.name.clone(),
            version: m.version.clone(),
            summary: None,
            author: m.author.clone(),
            game_version: m.minecraft.version.clone(),
            loader,
            loader_version,
            downloads,
            overrides: self.overrides.clone(),
            manual,
            warnings,
        })
    }
}

/// Resolves the manifest's files through the CurseForge API and builds the plan.
pub async fn resolve_curseforge_pack(client: &CurseForgeClient, pack: &CurseForgePack) -> crate::Result<PackPlan> {
    let files = client.files_by_id_raw(&pack.file_ids()).await?;
    let mut mod_ids: Vec<u64> = pack.manifest.files.iter().map(|f| f.project_id).collect();
    mod_ids.sort_unstable();
    mod_ids.dedup();
    let projects = client.projects(&mod_ids).await?;
    Ok(pack.plan(&files, &projects)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_ids() {
        assert_eq!(parse_loader_id("forge-47.2.0"), Some((LoaderKind::Forge, "47.2.0".into())));
        assert_eq!(parse_loader_id("neoforge-20.4.237"), Some((LoaderKind::NeoForge, "20.4.237".into())));
        assert_eq!(parse_loader_id("fabric-0.15.11"), Some((LoaderKind::Fabric, "0.15.11".into())));
        assert_eq!(parse_loader_id("quilt-0.26.0"), Some((LoaderKind::Quilt, "0.26.0".into())));
        assert_eq!(parse_loader_id("liteloader-1"), None);
        assert_eq!(parse_loader_id("forge"), None);
    }
}
