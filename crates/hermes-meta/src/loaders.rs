//! Loader version lists (Fabric, Quilt, Forge, NeoForge) per game version.
//!
//! Pure parsing functions; I/O lives in [`crate::client::MetaClient`].
//!
//! Forge/NeoForge installation (installer with `install_profile.json`, embedded `version.json`
//! and *processors* run inside the sandbox with networking disabled, `docs/03-integrations.md`
//! §4.3–4.4) lives in `hermes-launch` (`hermes_launch::forge`), because it needs Java and the
//! sandbox. It writes the resulting profile to [`installed_profile_path`], which
//! [`crate::MetaClient::loader_profile`] reads back.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hermes_core::LoaderKind;

use serde::{Deserialize, Serialize};

use crate::error::{MetaError, Result};
use crate::util::is_safe_component;

/// A loader version compatible with a game version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoaderVersion {
    /// Loader version as shown to the user (`0.16.10`, `47.3.0`, `21.1.77`).
    pub version: String,
    /// Exact Maven artifact version (Forge: `1.20.1-47.3.0`; others: same as `version`).
    pub maven_version: String,
    /// Stable (Fabric: `stable` field; Quilt/NeoForge: no beta/alpha suffix).
    pub stable: bool,
    /// Forge: marked `recommended` in `promotions_slim.json`.
    pub recommended: bool,
    /// Forge: marked `latest` in `promotions_slim.json`.
    pub latest: bool,
}

impl LoaderVersion {
    fn simple(version: String, stable: bool) -> Self {
        Self {
            maven_version: version.clone(),
            version,
            stable,
            recommended: false,
            latest: false,
        }
    }
}

fn json_err(what: &str) -> impl FnOnce(serde_json::Error) -> MetaError + '_ {
    move |e| MetaError::json(what, e)
}

#[derive(Deserialize)]
struct LoaderEntry {
    loader: LoaderInfo,
}

#[derive(Deserialize)]
struct LoaderInfo {
    version: String,
    #[serde(default)]
    stable: Option<bool>,
}

/// `GET meta.fabricmc.net/v2/versions/loader/{game}` — already newest first.
pub fn parse_fabric_loaders(bytes: &[u8]) -> Result<Vec<LoaderVersion>> {
    let entries: Vec<LoaderEntry> =
        serde_json::from_slice(bytes).map_err(json_err("Fabric loader list"))?;
    Ok(entries
        .into_iter()
        .map(|e| {
            let stable = e
                .loader
                .stable
                .unwrap_or_else(|| !is_prerelease(&e.loader.version));
            LoaderVersion::simple(e.loader.version, stable)
        })
        .collect())
}

/// `GET meta.quiltmc.org/v3/versions/loader/{game}` — the API order is not reliable,
/// so we sort by loader version (semver), newest first.
pub fn parse_quilt_loaders(bytes: &[u8]) -> Result<Vec<LoaderVersion>> {
    let entries: Vec<LoaderEntry> =
        serde_json::from_slice(bytes).map_err(json_err("Quilt loader list"))?;
    let mut out: Vec<LoaderVersion> = entries
        .into_iter()
        .map(|e| {
            let stable = e
                .loader
                .stable
                .unwrap_or_else(|| !is_prerelease(&e.loader.version));
            LoaderVersion::simple(e.loader.version, stable)
        })
        .collect();
    out.sort_by(|a, b| compare_loader_versions(&b.version, &a.version));
    out.dedup_by(|a, b| a.version == b.version);
    Ok(out)
}

#[derive(Deserialize)]
struct Promotions {
    #[serde(default)]
    promos: BTreeMap<String, String>,
}

/// Forge: `maven-metadata.xml` (all versions, `{mc}-{forge}[-branch]`) +
/// `promotions_slim.json` (`{mc}-latest`/`{mc}-recommended`). Keeps Maven order
/// (newest first within each game version).
pub fn parse_forge_versions(
    maven_metadata_xml: &str,
    promotions_json: Option<&[u8]>,
    game: &str,
) -> Result<Vec<LoaderVersion>> {
    let promos = match promotions_json {
        Some(bytes) => {
            serde_json::from_slice::<Promotions>(bytes)
                .map_err(json_err("Forge promotions"))?
                .promos
        }
        None => BTreeMap::new(),
    };
    let recommended = promos.get(&format!("{game}-recommended"));
    let latest = promos.get(&format!("{game}-latest"));
    let prefix = format!("{game}-");
    let out = xml_versions(maven_metadata_xml)
        .into_iter()
        .filter_map(|full| {
            let rest = full.strip_prefix(&prefix)?;
            // Old versions carry a branch suffix: `1.7.10-10.13.4.1614-1.7.10`.
            let forge = rest.split_once('-').map_or(rest, |(v, _)| v).to_owned();
            Some(LoaderVersion {
                stable: true,
                recommended: recommended == Some(&forge),
                latest: latest == Some(&forge),
                version: forge,
                maven_version: full,
            })
        })
        .collect();
    Ok(out)
}

/// Extracts the contents of `<version>…</version>` from a `maven-metadata.xml`.
/// Minimal parser (the file is simple and uses no CDATA/entities in version numbers).
pub fn xml_versions(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<version>") {
        rest = &rest[start + "<version>".len()..];
        let Some(end) = rest.find("</version>") else {
            break;
        };
        let v = rest[..end].trim();
        if !v.is_empty() && !v.contains('<') {
            out.push(v.to_owned());
        }
        rest = &rest[end..];
    }
    out
}

#[derive(Deserialize)]
struct NeoForgeVersions {
    versions: Vec<String>,
}

/// NeoForge version prefix for a game version (NeoForge's own convention,
/// `docs/03-integrations.md` §4.4):
/// - `1.20.4` → `20.4.`, `1.21` → `21.0.`;
/// - year-based scheme (`26.1`, `26.1.1`) → `26.1.0.`, `26.1.1.`.
///
/// `None` for versions without NeoForge under the `neoforge` artifact (e.g. `1.20.1`, which
/// uses the `net.neoforged:forge` artifact, or any id outside these shapes).
pub fn neoforge_prefix(game: &str) -> Option<String> {
    let parts: Vec<&str> = game.split('.').collect();
    if !parts
        .iter()
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    match parts.as_slice() {
        ["1", "20"] | ["1", "20", "1"] => None,
        ["1", minor] => Some(format!("{minor}.0.")),
        ["1", minor, patch] => Some(format!("{minor}.{patch}.")),
        [year, drop] if year.len() == 2 => Some(format!("{year}.{drop}.0.")),
        [year, drop, hotfix] if year.len() == 2 => Some(format!("{year}.{drop}.{hotfix}.")),
        _ => None,
    }
}

/// `GET maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge` filtered for
/// `game`. The API lists oldest first; we return newest first.
pub fn parse_neoforge_versions(bytes: &[u8], game: &str) -> Result<Vec<LoaderVersion>> {
    let Some(prefix) = neoforge_prefix(game) else {
        return Ok(Vec::new());
    };
    let list: NeoForgeVersions =
        serde_json::from_slice(bytes).map_err(json_err("NeoForge versions"))?;
    Ok(list
        .versions
        .into_iter()
        .rev()
        .filter(|v| v.starts_with(&prefix))
        .map(|v| {
            let stable = !is_prerelease(&v);
            LoaderVersion::simple(v, stable)
        })
        .collect())
}

/// NeoForge for 1.20.1: artifact `net.neoforged:forge`, versions `1.20.1-47.1.x`.
pub fn parse_neoforge_legacy_versions(bytes: &[u8], game: &str) -> Result<Vec<LoaderVersion>> {
    let list: NeoForgeVersions =
        serde_json::from_slice(bytes).map_err(json_err("NeoForge versions (forge artifact)"))?;
    let prefix = format!("{game}-");
    Ok(list
        .versions
        .into_iter()
        .rev()
        .filter_map(|full| {
            let v = full.strip_prefix(&prefix)?.to_owned();
            let stable = !is_prerelease(&v);
            Some(LoaderVersion {
                version: v,
                maven_version: full,
                stable,
                recommended: false,
                latest: false,
            })
        })
        .collect())
}

/// Exact Maven version of a Forge-like installer artifact.
///
/// Accepts either the short loader version (`47.3.0`) or the full Maven version
/// (`1.20.1-47.3.0`, `1.7.10-10.13.4.1614-1.7.10`) and returns the full one:
/// - Forge, and NeoForge for 1.20.1 (`net.neoforged:forge`): `{game}-{loader}` unless `loader`
///   already starts with `{game}-`;
/// - NeoForge (`net.neoforged:neoforge`): unchanged (`21.1.77`, `26.1.0.10-beta`).
///
/// Old Forge versions with a branch suffix (`-1.7.10`) cannot be derived from the short form;
/// pass [`LoaderVersion::maven_version`] for those.
pub fn forge_like_maven_version(kind: LoaderKind, game: &str, loader: &str) -> String {
    let prefixed = matches!(kind, LoaderKind::Forge)
        || (kind == LoaderKind::NeoForge && neoforge_prefix(game).is_none());
    if prefixed && !loader.starts_with(&format!("{game}-")) {
        format!("{game}-{loader}")
    } else {
        loader.to_owned()
    }
}

/// Where an installed Forge/NeoForge profile (a version JSON with `inheritsFrom`) is cached:
/// `<meta_dir>/{forge,neoforge}/installed/<game>/<maven version>.json`.
///
/// `meta_dir` is `DataDirs::meta()`. `loader` may be the short or the full Maven version (see
/// [`forge_like_maven_version`]). Fails with [`MetaError::UnsafePath`] for ids that are not
/// safe path components and with [`MetaError::Unsupported`] for other loader kinds.
pub fn installed_profile_path(
    meta_dir: &Path,
    kind: LoaderKind,
    game: &str,
    loader: &str,
) -> Result<PathBuf> {
    let source = match kind {
        LoaderKind::Forge => "forge",
        LoaderKind::NeoForge => "neoforge",
        other => {
            return Err(MetaError::Unsupported(format!(
                "{other} has no installed profile"
            )));
        }
    };
    let maven = forge_like_maven_version(kind, game, loader);
    for c in [game, maven.as_str()] {
        if !is_safe_component(c) {
            return Err(MetaError::UnsafePath(c.to_owned()));
        }
    }
    Ok(meta_dir
        .join(source)
        .join("installed")
        .join(game)
        .join(format!("{maven}.json")))
}

fn is_prerelease(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    l.contains("beta")
        || l.contains("alpha")
        || l.contains("-rc")
        || l.contains("pre")
        || l.contains("snapshot")
}

/// Compares **loader** versions semver-style (`0.20.0-beta.9` < `0.20.0` < `0.24.0`).
/// Never use this for game version ids (those follow manifest order).
pub fn compare_loader_versions(a: &str, b: &str) -> Ordering {
    let strip_build = |s: &str| s.split_once('+').map_or(s, |(v, _)| v).to_owned();
    let (a, b) = (strip_build(a), strip_build(b));
    let split = |s: &str| -> (String, Option<String>) {
        match s.split_once('-') {
            Some((r, p)) => (r.to_owned(), Some(p.to_owned())),
            None => (s.to_owned(), None),
        }
    };
    let (ra, pa) = split(&a);
    let (rb, pb) = split(&b);
    match compare_dotted(&ra, &rb) {
        Ordering::Equal => {}
        o => return o,
    }
    match (pa, pb) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => compare_dotted(&x, &y),
    }
}

fn compare_dotted(a: &str, b: &str) -> Ordering {
    let mut ia = a.split('.');
    let mut ib = b.split('.');
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let o = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(nx), Ok(ny)) => nx.cmp(&ny),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neoforge_prefixes() {
        assert_eq!(neoforge_prefix("1.20.4").as_deref(), Some("20.4."));
        assert_eq!(neoforge_prefix("1.21").as_deref(), Some("21.0."));
        assert_eq!(neoforge_prefix("1.21.1").as_deref(), Some("21.1."));
        assert_eq!(neoforge_prefix("26.1").as_deref(), Some("26.1.0."));
        assert_eq!(neoforge_prefix("26.1.1").as_deref(), Some("26.1.1."));
        assert_eq!(neoforge_prefix("1.20.1"), None);
        assert_eq!(neoforge_prefix("26.4-rc-2"), None);
        assert_eq!(neoforge_prefix("b1.7.3"), None);
    }

    #[test]
    fn forge_like_versions() {
        use LoaderKind::{Forge, NeoForge};
        assert_eq!(
            forge_like_maven_version(Forge, "1.20.1", "47.3.0"),
            "1.20.1-47.3.0"
        );
        assert_eq!(
            forge_like_maven_version(Forge, "1.20.1", "1.20.1-47.3.0"),
            "1.20.1-47.3.0"
        );
        assert_eq!(
            forge_like_maven_version(Forge, "1.7.10", "1.7.10-10.13.4.1614-1.7.10"),
            "1.7.10-10.13.4.1614-1.7.10"
        );
        assert_eq!(
            forge_like_maven_version(NeoForge, "1.20.1", "47.1.106"),
            "1.20.1-47.1.106"
        );
        assert_eq!(
            forge_like_maven_version(NeoForge, "1.21.1", "21.1.77"),
            "21.1.77"
        );
        assert_eq!(
            forge_like_maven_version(NeoForge, "26.1", "26.1.0.10-beta"),
            "26.1.0.10-beta"
        );
        let p = installed_profile_path(Path::new("m"), Forge, "1.20.1", "47.3.0").unwrap();
        assert_eq!(p, Path::new("m/forge/installed/1.20.1/1.20.1-47.3.0.json"));
        assert!(installed_profile_path(Path::new("m"), Forge, "..", "1").is_err());
        assert!(installed_profile_path(Path::new("m"), NeoForge, "1.21.1", "../x").is_err());
        assert!(installed_profile_path(Path::new("m"), LoaderKind::Fabric, "1.21.1", "1").is_err());
    }

    #[test]
    fn loader_semver() {
        assert_eq!(
            compare_loader_versions("0.20.0-beta.9", "0.20.0"),
            Ordering::Less
        );
        assert_eq!(
            compare_loader_versions("0.24.0", "0.20.2-beta.1"),
            Ordering::Greater
        );
        assert_eq!(
            compare_loader_versions("0.20.0-beta.10", "0.20.0-beta.9"),
            Ordering::Greater
        );
        assert_eq!(
            compare_loader_versions("0.16.10", "0.16.9"),
            Ordering::Greater
        );
    }
}
