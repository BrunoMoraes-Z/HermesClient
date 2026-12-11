//! Modpack icon of an imported pack file (`docs/04-java-and-instances.md` §5.4).
//!
//! The pack archive does not carry its project id, so the file itself identifies it:
//! `.mrpack` → Modrinth `version_file/{sha1}`; CurseForge zip → fingerprint (MurmurHash2) match,
//! falling back to a modpack search by the manifest name (exact title only). The logo is untrusted:
//! it is downloaded with a size cap and re-encoded by [`IconLibrary::save_pack_icon`] (format,
//! dimensions and decode limits checked there) into the "Modpacks" icon library.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hermes_core::instance::{Platform as SourcePlatform, SourceSpec};
use hermes_instance::icons::IconLibrary;
use hermes_net::HttpClient;
use hermes_platforms::curseforge::{CurseForgeClient, CurseForgeConfig};
use hermes_platforms::icons::IconRef;
use hermes_platforms::modrinth::{HashAlgorithm, ModrinthClient};
use hermes_platforms::{FileHashes, Platform, ProjectType, SearchQuery};

use super::ImportKind;

/// Largest logo downloaded (bytes). The library re-encodes it to 256×256.
pub const MAX_PACK_ICON_BYTES: usize = 2 * 1024 * 1024;
/// Upper bound for the whole lookup (hash + API calls), so a slow API never stalls an import.
pub const LOOKUP_TIMEOUT: Duration = Duration::from_secs(20);
/// Upper bound for the logo download.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

/// What the platform knows about the imported pack file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackIdentity {
    pub icon: Option<IconRef>,
    /// Set when the file itself was matched (hash/fingerprint): recorded as the instance source.
    pub source: Option<SourceSpec>,
}

/// Identifies the pack file on its platform. `None` when unknown, offline or disabled.
pub async fn identify(http: HttpClient, path: PathBuf, kind: ImportKind, name: String) -> Option<PackIdentity> {
    let work = async move {
        match kind {
            ImportKind::Modrinth => identify_modrinth(http, path).await,
            ImportKind::CurseForge => identify_curseforge(http, path, &name).await,
            ImportKind::Prism | ImportKind::Ftb => None,
        }
    };
    tokio::time::timeout(LOOKUP_TIMEOUT, work).await.ok().flatten()
}

async fn hashes(path: PathBuf) -> Option<FileHashes> {
    tokio::task::spawn_blocking(move || {
        let f = std::fs::File::open(&path).ok()?;
        FileHashes::compute_reader(std::io::BufReader::new(f)).ok()
    })
    .await
    .ok()
    .flatten()
}

async fn identify_modrinth(http: HttpClient, path: PathBuf) -> Option<PackIdentity> {
    let sha1 = hashes(path).await?.sha1?;
    let client = ModrinthClient::new(http);
    let version = client.version_from_hash(&sha1, HashAlgorithm::Sha1).await.ok()??;
    let project = client.project(&version.project_id).await.ok()?;
    Some(PackIdentity {
        icon: hermes_platforms::icons::project_icon(&project),
        source: Some(SourceSpec {
            platform: SourcePlatform::Modrinth,
            project_id: version.project_id.clone(),
            version_id: Some(version.id.clone()),
        }),
    })
}

async fn identify_curseforge(http: HttpClient, path: PathBuf, name: &str) -> Option<PackIdentity> {
    let client = CurseForgeClient::new(http, CurseForgeConfig::from_env());
    if !client.is_enabled() {
        return None;
    }
    let fingerprint = hashes(path).await.and_then(|h| h.murmur2);
    if let Some(fp) = fingerprint
        && let Ok(mut matches) = client.versions_from_fingerprints(&[fp]).await
        && let Some(version) = matches.remove(&fp)
        && let Ok(mod_id) = version.project_id.parse::<u64>()
        && let Ok(project) = client.project_raw(mod_id).await
    {
        return Some(PackIdentity {
            icon: hermes_platforms::icons::project_icon(&project.details),
            source: Some(SourceSpec {
                platform: SourcePlatform::Curseforge,
                project_id: version.project_id.clone(),
                version_id: Some(version.id.clone()),
            }),
        });
    }
    // Repackaged or private zip: the manifest name, exact (case-insensitive) title only.
    let wanted = name.trim();
    if wanted.is_empty() {
        return None;
    }
    let q = SearchQuery {
        text: wanted.to_owned(),
        project_type: ProjectType::Modpack,
        client_side: false,
        limit: 10,
        ..SearchQuery::default()
    };
    let hits = client.search(&q).await.ok()?.hits;
    let hit = pick_by_title(&hits, wanted, |h| h.title.as_str())?;
    Some(PackIdentity { icon: hermes_platforms::icons::search_hit_icon(hit), source: None })
}

/// The first item whose title equals `wanted` (trimmed, case-insensitive).
pub fn pick_by_title<'a, T>(items: &'a [T], wanted: &str, title: impl Fn(&T) -> &str) -> Option<&'a T> {
    let wanted = wanted.trim().to_lowercase();
    items.iter().find(|i| title(i).trim().to_lowercase() == wanted)
}

/// Downloads the logo (size capped) and stores it in the "Modpacks" icon library. Returns its key.
pub async fn fetch(http: &HttpClient, icons: Arc<IconLibrary>, icon: &IconRef) -> Option<String> {
    if !icon.url.starts_with("https://") {
        return None;
    }
    let bytes = match tokio::time::timeout(FETCH_TIMEOUT, http.get_bytes(&icon.url)).await {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => {
            tracing::debug!("modpack icon download failed: {e}");
            return None;
        }
        Err(_) => return None,
    };
    let (platform, id) = library_parts(icon)?;
    tokio::task::spawn_blocking(move || save(&icons, &platform, &id, &bytes)).await.ok().flatten()
}

/// Validates and stores an icon image (see [`IconLibrary::save_pack_icon`]).
pub fn save(icons: &IconLibrary, platform: &str, id: &str, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > MAX_PACK_ICON_BYTES {
        tracing::debug!(len = bytes.len(), "modpack icon rejected: size");
        return None;
    }
    match icons.save_pack_icon(platform, id, bytes) {
        Ok(key) => Some(key),
        Err(e) => {
            tracing::debug!("modpack icon rejected: {e}");
            None
        }
    }
}

/// `(platform slug, sanitized project id)` of the library key `packs/<platform>-<id>`.
fn library_parts(icon: &IconRef) -> Option<(String, String)> {
    let key = icon.library_key();
    let rest = key.strip_prefix("packs/")?;
    let slug = icon.platform.slug();
    let id = rest.strip_prefix(slug)?.strip_prefix('-')?;
    (!id.is_empty()).then(|| (slug.to_owned(), id.to_owned()))
}

/// The icon of a Discover result (already known when installing from Discover).
pub fn from_discover(platform: Platform, project_id: &str, url: Option<&str>) -> Option<IconRef> {
    let url = url.filter(|u| u.starts_with("https://"))?;
    Some(IconRef { platform, project_id: project_id.to_owned(), url: url.to_owned() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 30, 255]));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn library_key_parts_are_sanitized() {
        let i = IconRef { platform: Platform::CurseForge, project_id: "925200".into(), url: "https://x".into() };
        assert_eq!(library_parts(&i), Some(("curseforge".into(), "925200".into())));
        let i = IconRef { platform: Platform::Modrinth, project_id: "../a b".into(), url: "https://x".into() };
        assert_eq!(library_parts(&i), Some(("modrinth".into(), "___a_b".into())));
    }

    #[test]
    fn saves_valid_icons_and_rejects_bad_input() {
        let d = tempfile::tempdir().unwrap();
        let icons = IconLibrary::new(d.path());
        let key = save(&icons, "curseforge", "925200", &png(64, 32)).expect("saved");
        assert_eq!(key, "packs/curseforge-925200");
        assert!(icons.exists(&key));
        let listed = icons.list(hermes_instance::icons::IconSource::Packs).unwrap();
        assert_eq!(listed.len(), 1, "shows up in the Modpacks tab");
        assert_eq!(save(&icons, "curseforge", "1", b"<html>not an image</html>"), None);
        assert_eq!(save(&icons, "curseforge", "2", &[]), None);
        assert_eq!(save(&icons, "curseforge", "3", &vec![0u8; MAX_PACK_ICON_BYTES + 1]), None);
    }

    #[test]
    fn name_fallback_needs_an_exact_title() {
        let titles = ["All the Mods 10 - Sky", "All the Mods 10", "ATM10"];
        assert_eq!(pick_by_title(&titles, " all the mods 10 ", |t| t), Some(&"All the Mods 10"));
        assert_eq!(pick_by_title(&titles, "All the Mods", |t| t), None);
    }

    #[test]
    fn discover_icons_need_https() {
        assert!(from_discover(Platform::Modrinth, "x", Some("http://cdn/x.png")).is_none());
        assert!(from_discover(Platform::Modrinth, "x", None).is_none());
        assert_eq!(
            from_discover(Platform::Modrinth, "x", Some("https://cdn/x.png")).map(|i| i.library_key()),
            Some("packs/modrinth-x".into())
        );
    }

    #[tokio::test]
    async fn prism_exports_are_not_looked_up() {
        let http = HttpClient::new(hermes_net::HttpClientConfig::default()).unwrap();
        assert!(identify(http, PathBuf::from("missing.zip"), ImportKind::Prism, "x".into()).await.is_none());
    }
}
