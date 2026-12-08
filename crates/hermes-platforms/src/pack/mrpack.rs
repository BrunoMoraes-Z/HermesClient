//! Modrinth `.mrpack` format (public spec: "Modrinth Modpack format").
//!
//! - `modrinth.index.json` (`formatVersion` 1, `game` = `minecraft`);
//! - `files[]`: `path`, `hashes` (sha1/sha512), `env.client`, `downloads[]`, `fileSize`;
//! - `overrides/` then `client-overrides/` (wins on the client); `server-overrides/` is ignored.
//!
//! The spec lists the domains Modrinth accepts in `downloads` (cdn.modrinth.com, github.com,
//! raw.githubusercontent.com, gitlab.com) and says other platforms SHOULD define a whitelist.
//! We use the same list, strictly by default (decision D17).

use std::collections::HashMap;
use std::io::{Read, Seek};

use hermes_core::{LoaderKind, Message};
use serde::Deserialize;
use url::Url;

use super::{PackError, PackFormat, PackLimits, PackPlan, PlannedDownload, SafeArchive, sanitize_rel_path};
use crate::hashes::FileHashes;

pub const INDEX_FILE: &str = "modrinth.index.json";
pub const OVERRIDES: &str = "overrides";
pub const CLIENT_OVERRIDES: &str = "client-overrides";

/// Domains allowed in `files[].downloads` by the `.mrpack` specification.
pub const ALLOWED_DOWNLOAD_DOMAINS: [&str; 4] =
    ["cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "gitlab.com"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MrpackOptions {
    pub allowed_domains: Vec<String>,
    /// Explicit user override: accept other (HTTPS) domains, with a warning.
    pub allow_other_domains: bool,
}

impl Default for MrpackOptions {
    fn default() -> Self {
        Self {
            allowed_domains: ALLOWED_DOWNLOAD_DOMAINS.iter().map(|s| (*s).to_owned()).collect(),
            allow_other_domains: false,
        }
    }
}

/// `true` if the URL is HTTPS, has no credentials/odd port, and its host is exactly in the list.
pub fn is_allowed_download_url(url: &str, allowed: &[String]) -> bool {
    let Ok(u) = Url::parse(url) else { return false };
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() {
        return false;
    }
    if u.port().is_some_and(|p| p != 443) {
        return false;
    }
    let Some(host) = u.host_str() else { return false };
    let host = host.to_ascii_lowercase();
    allowed.iter().any(|d| d.eq_ignore_ascii_case(&host))
}

fn is_https(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.host_str().is_some() && u.username().is_empty())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Index {
    format_version: u32,
    game: String,
    #[serde(default)]
    version_id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    files: Vec<IndexFile>,
    #[serde(default)]
    dependencies: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexFile {
    path: String,
    #[serde(default)]
    hashes: HashMap<String, String>,
    #[serde(default)]
    env: Option<Env>,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default)]
    file_size: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct Env {
    #[serde(default)]
    client: Option<String>,
}

fn valid_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads and validates a whole `.mrpack`, producing the install plan.
pub fn parse_mrpack<R: Read + Seek>(
    reader: R,
    limits: PackLimits,
    opts: &MrpackOptions,
) -> Result<(PackPlan, SafeArchive<R>), PackError> {
    let mut archive = SafeArchive::open(reader, limits)?;
    let plan = plan_from_archive(&mut archive, opts)?;
    Ok((plan, archive))
}

pub(crate) fn plan_from_archive<R: Read + Seek>(
    archive: &mut SafeArchive<R>,
    opts: &MrpackOptions,
) -> Result<PackPlan, PackError> {
    let limits = archive.limits();
    if !archive.contains_file(INDEX_FILE) {
        return Err(PackError::MissingFile { file: INDEX_FILE });
    }
    let bytes = archive.read_entry(INDEX_FILE, limits.max_manifest_bytes)?;
    let index: Index = serde_json::from_slice(&bytes)
        .map_err(|e| PackError::InvalidManifest { file: INDEX_FILE, message: e.to_string() })?;
    let mut plan = plan_from_index(index, limits, opts)?;
    plan.overrides = archive.overrides_from_prefixes(&[OVERRIDES, CLIENT_OVERRIDES]);
    Ok(plan)
}

fn plan_from_index(index: Index, limits: PackLimits, opts: &MrpackOptions) -> Result<PackPlan, PackError> {
    if index.format_version != 1 {
        return Err(PackError::Unsupported(format!("formatVersion {} (supported: 1)", index.format_version)));
    }
    if index.game != "minecraft" {
        return Err(PackError::Unsupported(format!("game {:?}", index.game)));
    }
    if index.files.len() > limits.max_files {
        return Err(PackError::TooManyEntries { limit: limits.max_files });
    }
    let mut warnings = Vec::new();

    let game_version =
        index.dependencies.get("minecraft").filter(|v| !v.trim().is_empty()).cloned().ok_or(
            PackError::InvalidManifest { file: INDEX_FILE, message: "missing \"minecraft\" dependency".into() },
        )?;
    let mut loaders: Vec<(LoaderKind, String)> = Vec::new();
    for (key, ver) in &index.dependencies {
        let kind = match key.as_str() {
            "minecraft" => continue,
            "forge" => LoaderKind::Forge,
            "neoforge" => LoaderKind::NeoForge,
            "fabric-loader" => LoaderKind::Fabric,
            "quilt-loader" => LoaderKind::Quilt,
            other => {
                warnings.push(Message::new("platforms-pack-warn-unknown-dependency").arg("name", other));
                continue;
            }
        };
        loaders.push((kind, ver.clone()));
    }
    // Deterministic order (HashMap is unordered): NeoForge > Forge > Quilt > Fabric.
    let rank = |k: LoaderKind| match k {
        LoaderKind::NeoForge => 0,
        LoaderKind::Forge => 1,
        LoaderKind::Quilt => 2,
        LoaderKind::Fabric => 3,
        LoaderKind::Vanilla => 4,
    };
    loaders.sort_by_key(|(k, _)| rank(*k));
    if loaders.len() > 1 {
        warnings.push(
            Message::new("platforms-pack-warn-multiple-loaders")
                .arg("loader", loaders.first().map(|(k, _)| k.display_name()).unwrap_or_default()),
        );
    }
    let (loader, loader_version) =
        loaders.into_iter().next().map_or((LoaderKind::Vanilla, None), |(k, v)| (k, Some(v)));

    let mut downloads = Vec::with_capacity(index.files.len());
    for f in index.files {
        let dest_rel = sanitize_rel_path(&f.path)?;
        let client = f.env.as_ref().and_then(|e| e.client.as_deref()).unwrap_or("required");
        let (optional, skip) = match client {
            "required" => (false, false),
            "optional" => (true, false),
            "unsupported" => (false, true),
            other => {
                warnings.push(
                    Message::new("platforms-pack-warn-unknown-env").arg("path", dest_rel.as_str()).arg("value", other),
                );
                (false, false)
            }
        };
        if skip {
            continue;
        }
        let sha1 = f.hashes.get("sha1").map(|h| h.to_ascii_lowercase()).filter(|h| valid_hex(h, 40));
        let sha512 = f.hashes.get("sha512").map(|h| h.to_ascii_lowercase()).filter(|h| valid_hex(h, 128));
        if sha1.is_none() && sha512.is_none() {
            return Err(PackError::InvalidManifest {
                file: INDEX_FILE,
                message: format!("{dest_rel}: no valid sha1/sha512 hash"),
            });
        }
        if f.file_size.is_some_and(|s| s > limits.max_entry_uncompressed) {
            return Err(PackError::TooLarge { limit: limits.max_entry_uncompressed });
        }
        let mut urls = Vec::new();
        for url in &f.downloads {
            if is_allowed_download_url(url, &opts.allowed_domains) {
                urls.push(url.clone());
            } else if opts.allow_other_domains && is_https(url) {
                warnings.push(
                    Message::new("platforms-pack-warn-untrusted-domain")
                        .arg("path", dest_rel.as_str())
                        .arg("url", url.as_str()),
                );
                urls.push(url.clone());
            } else if !opts.allow_other_domains {
                return Err(PackError::DisallowedDomain { path: dest_rel, url: url.clone() });
            }
        }
        if urls.is_empty() {
            return Err(PackError::InvalidManifest {
                file: INDEX_FILE,
                message: format!("{dest_rel}: no usable download URL"),
            });
        }
        downloads.push(PlannedDownload {
            urls,
            dest_rel,
            hashes: FileHashes { sha1, sha512, md5: None, murmur2: None },
            size: f.file_size,
            optional,
            enabled_by_default: true,
            source: None,
        });
    }

    Ok(PackPlan {
        format: PackFormat::Modrinth,
        name: index.name,
        version: index.version_id,
        summary: index.summary,
        author: None,
        game_version,
        loader,
        loader_version,
        downloads,
        overrides: Vec::new(),
        manual: Vec::new(),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_allowlist() {
        let allowed = MrpackOptions::default().allowed_domains;
        assert!(is_allowed_download_url("https://cdn.modrinth.com/data/x/versions/y/a.jar", &allowed));
        assert!(is_allowed_download_url("https://github.com/o/r/releases/download/v1/a.jar", &allowed));
        assert!(is_allowed_download_url("https://raw.githubusercontent.com/o/r/main/a.jar", &allowed));
        assert!(is_allowed_download_url("https://gitlab.com/o/r/-/raw/a.jar", &allowed));
        assert!(!is_allowed_download_url("http://cdn.modrinth.com/a.jar", &allowed));
        assert!(!is_allowed_download_url("https://cdn.modrinth.com.evil.io/a.jar", &allowed));
        assert!(!is_allowed_download_url("https://evil.io/cdn.modrinth.com/a.jar", &allowed));
        assert!(!is_allowed_download_url("https://user@cdn.modrinth.com/a.jar", &allowed));
        assert!(!is_allowed_download_url("https://cdn.modrinth.com:8443/a.jar", &allowed));
        assert!(!is_allowed_download_url("file:///etc/passwd", &allowed));
    }
}
