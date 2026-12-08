//! Live checks of the CurseForge client against the real API. Gated: `#[ignore]` **and** a key
//! in `HERMES_CURSEFORGE_API_KEY` (environment, else the repository `.env`). The key is never
//! printed. Run explicitly:
//!
//! ```text
//! cargo test -p hermes-platforms --test curseforge_live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Fixed ids (overridable where noted) were chosen from the live catalogue on 2026-12-07:
//! JEI (238222), Mekanism Generators (268566, requires Mekanism 268560), Entity Culling
//! (448233, third-party distribution disabled) and Fabulously Optimized 6.5.0 for 1.21.1
//! (396246 / file 8217274, a light Fabric pack).

use std::io::Cursor;
use std::path::PathBuf;

use hermes_core::LoaderKind;
use hermes_net::{HttpClient, HttpClientConfig};
use hermes_platforms::curseforge::{self, CurseForgeClient, CurseForgeConfig, curseforge_fingerprint};
use hermes_platforms::pack::{OpenedPack, PackFormat, PackLimits, open_pack, resolve_curseforge_pack};
use hermes_platforms::{
    DependencyKind, FileHashes, Platform, PlatformError, ProjectType, SearchQuery, SearchSort, VersionFilter,
};

const JEI: u64 = 238_222;
const MEKANISM: u64 = 268_560;
const MEKANISM_GENERATORS: u64 = 268_566;
const ENTITY_CULLING: u64 = 448_233;
const FABULOUSLY_OPTIMIZED: u64 = 396_246;
const FO_1_21_1_FILE: u64 = 8_217_274;

/// The key from the environment or the repository `.env` (`None` = skip).
fn api_key() -> Option<String> {
    if let Ok(k) = std::env::var(curseforge::API_KEY_ENV)
        && !k.trim().is_empty()
    {
        return Some(k.trim().to_owned());
    }
    let env = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.env");
    let text = std::fs::read_to_string(env).ok()?;
    text.lines()
        .filter_map(|l| l.trim().strip_prefix(curseforge::API_KEY_ENV)?.trim_start().strip_prefix('='))
        .map(|v| v.trim().trim_matches('"').to_owned())
        .find(|v| !v.is_empty())
}

fn client() -> Option<CurseForgeClient> {
    let Some(key) = api_key() else {
        eprintln!("no {} configured; skipping", curseforge::API_KEY_ENV);
        return None;
    };
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    Some(CurseForgeClient::new(http, CurseForgeConfig::with_key(key)))
}

fn http() -> HttpClient {
    HttpClient::new(HttpClientConfig::default()).unwrap()
}

#[tokio::test]
#[ignore = "live CurseForge API (needs HERMES_CURSEFORGE_API_KEY)"]
async fn live_search_modpacks_and_mods() {
    let Some(cf) = client() else { return };
    let packs = cf
        .search(&SearchQuery {
            project_type: ProjectType::Modpack,
            limit: 10,
            sort: SearchSort::Downloads,
            ..Default::default()
        })
        .await
        .unwrap();
    eprintln!("modpacks: {} of {}", packs.hits.len(), packs.total);
    assert!(!packs.hits.is_empty() && packs.total > 100);
    for h in &packs.hits {
        assert_eq!(h.platform, Platform::CurseForge);
        assert_eq!(h.project_type, Some(ProjectType::Modpack), "{}", h.title);
        assert!(h.id.parse::<u64>().is_ok());
        assert!(h.page_url.starts_with("https://"));
    }

    let q = SearchQuery {
        text: "jei".into(),
        project_type: ProjectType::Mod,
        game_version: Some("1.20.1".into()),
        loader: Some(LoaderKind::Forge),
        limit: 10,
        ..Default::default()
    };
    let mods = cf.search(&q).await.unwrap();
    eprintln!("mods for 'jei' (Forge 1.20.1): {:?}", mods.hits.iter().map(|h| &h.title).collect::<Vec<_>>());
    assert!(mods.hits.iter().any(|h| h.id == JEI.to_string()), "JEI not found");
    assert!(mods.hits.iter().all(|h| h.project_type == Some(ProjectType::Mod)));

    // Second page: offsets advance and pagination is reported.
    let page2 = cf.search(&SearchQuery { offset: 10, ..q.clone() }).await.unwrap();
    assert_eq!(page2.offset, 10);

    let cats = cf.categories(Some(ProjectType::Mod.curseforge_class_id())).await.unwrap();
    assert!(cats.len() > 10, "mod categories: {}", cats.len());
}

#[tokio::test]
#[ignore = "live CurseForge API (needs HERMES_CURSEFORGE_API_KEY)"]
async fn live_project_files_and_dependencies() {
    let Some(cf) = client() else { return };
    let jei = cf.project_raw(JEI).await.unwrap();
    assert_eq!(jei.details.project_type, Some(ProjectType::Mod));
    assert_eq!(jei.details.allow_distribution, Some(true));

    let filter = VersionFilter { game_version: Some("1.20.1".into()), loader: Some(LoaderKind::Forge) };
    let files = cf.files(JEI, &filter).await.unwrap();
    eprintln!("JEI Forge 1.20.1 files: {}", files.len());
    assert!(!files.is_empty());
    for f in &files {
        assert!(f.game_versions.iter().any(|v| v == "1.20.1"), "{}: {:?}", f.name, f.game_versions);
        assert!(f.loaders.iter().any(|l| l == "forge"), "{}: {:?}", f.name, f.loaders);
        let file = f.primary_file().unwrap();
        assert!(file.url.as_deref().is_some_and(|u| u.starts_with("https://")), "{}", f.name);
        assert!(file.hashes.sha1.is_some() && file.hashes.murmur2.is_some());
    }
    // Newest first.
    assert!(files.windows(2).all(|w| w[0].date >= w[1].date));

    // Dependencies: Mekanism Generators requires Mekanism.
    let gens = cf.files(MEKANISM_GENERATORS, &VersionFilter::default()).await.unwrap();
    let newest = gens.first().unwrap();
    eprintln!("{} deps: {:?}", newest.name, newest.dependencies);
    assert!(
        newest
            .dependencies
            .iter()
            .any(|d| d.kind == DependencyKind::Required && d.project_id.as_deref() == Some(&MEKANISM.to_string()))
    );

    // Files by id round-trip.
    let ids: Vec<u64> = files.iter().take(3).map(|f| f.id.parse().unwrap()).collect();
    let by_id = cf.files_by_id(&ids).await.unwrap();
    assert_eq!(by_id.len(), ids.len());
}

#[tokio::test]
#[ignore = "live CurseForge API (needs HERMES_CURSEFORGE_API_KEY)"]
async fn live_fingerprint_matches() {
    let Some(cf) = client() else { return };
    // A small JEI jar (< 3 MB).
    let files = cf
        .files(JEI, &VersionFilter { game_version: Some("1.20.1".into()), loader: Some(LoaderKind::Forge) })
        .await
        .unwrap();
    let v = files.iter().find(|v| v.primary_file().and_then(|f| f.size).is_some_and(|s| s < 3_000_000)).unwrap();
    let file = v.primary_file().unwrap();
    let bytes = http().get_bytes(file.url.as_deref().unwrap()).await.unwrap();
    let local = FileHashes::compute_reader(Cursor::new(&bytes)).unwrap();
    assert_eq!(local.sha1, file.hashes.sha1, "sha1 of {}", file.filename);
    assert_eq!(Some(curseforge_fingerprint(&bytes)), file.hashes.murmur2, "fingerprint of {}", file.filename);
    assert_eq!(local.murmur2, file.hashes.murmur2);

    let fp = local.murmur2.unwrap();
    let found = cf.versions_from_fingerprints(&[fp, 1]).await.unwrap();
    eprintln!("fingerprint {fp} -> {:?}", found.get(&fp).map(|v| (&v.project_id, &v.id)));
    let m = found.get(&fp).expect("exact match");
    assert_eq!((m.project_id.as_str(), m.id.as_str()), (JEI.to_string().as_str(), v.id.as_str()));
    assert!(!found.contains_key(&1));

    // The ContentProvider path (murmur2 required).
    use hermes_platforms::ContentProvider as _;
    let by_hash = cf.version_by_hash(&local).await.unwrap().unwrap();
    assert_eq!(by_hash.id, v.id);
}

#[tokio::test]
#[ignore = "live CurseForge API (needs HERMES_CURSEFORGE_API_KEY)"]
async fn live_distribution_disabled_is_manual() {
    let Some(cf) = client() else { return };
    let id = std::env::var("HERMES_LIVE_CF_BLOCKED").ok().and_then(|v| v.parse().ok()).unwrap_or(ENTITY_CULLING);
    let p = cf.project_raw(id).await.unwrap();
    eprintln!("{} allowModDistribution={:?}", p.details.title, p.details.allow_distribution);
    assert_eq!(p.details.allow_distribution, Some(false));
    let files = cf
        .files(id, &VersionFilter { game_version: Some("1.20.1".into()), loader: Some(LoaderKind::Fabric) })
        .await
        .unwrap();
    let v = files.first().expect("a Fabric 1.20.1 file");
    let f = v.primary_file().unwrap();
    assert!(f.url.is_none());
    let manual = f.manual.as_ref().expect("manual download data");
    eprintln!("manual: {} -> {}", manual.file_name, manual.page_url);
    assert_eq!(manual.platform, Platform::CurseForge);
    assert!(
        manual.page_url.starts_with("https://www.curseforge.com/")
            && manual.page_url.ends_with(&format!("/download/{}", v.id))
    );
    assert!(manual.hashes.sha1.is_some() && manual.hashes.murmur2.is_some());
    assert!(matches!(f.download_url(), Err(PlatformError::ManualDownload(_))));
    assert_eq!(cf.download_url(id, v.id.parse().unwrap()).await.unwrap(), None);
    // The fingerprint lookup also flags it as manual.
    let fp = manual.hashes.murmur2.unwrap();
    let by_fp = cf.versions_from_fingerprints(&[fp]).await.unwrap();
    assert!(by_fp.get(&fp).is_some_and(|v| v.files[0].manual.is_some()));
}

#[tokio::test]
#[ignore = "live CurseForge API (needs HERMES_CURSEFORGE_API_KEY)"]
async fn live_download_and_resolve_modpack() {
    let Some(cf) = client() else { return };
    let project: u64 =
        std::env::var("HERMES_LIVE_CF_PACK").ok().and_then(|v| v.parse().ok()).unwrap_or(FABULOUSLY_OPTIMIZED);
    let file_id: u64 =
        std::env::var("HERMES_LIVE_CF_PACK_FILE").ok().and_then(|v| v.parse().ok()).unwrap_or(FO_1_21_1_FILE);
    let versions = cf.files_by_id(&[file_id]).await.unwrap();
    let v = versions.first().unwrap();
    assert_eq!(v.project_id, project.to_string());
    let file = v.primary_file().unwrap();
    eprintln!("pack file {} ({:?} bytes)", file.filename, file.size);
    let bytes = http().get_bytes(file.download_url().unwrap()).await.unwrap();
    assert_eq!(FileHashes::compute(&bytes).sha1, file.hashes.sha1);

    let OpenedPack::CurseForge { pack, .. } =
        open_pack(Cursor::new(bytes), PackLimits::default(), &Default::default()).unwrap()
    else {
        panic!("not a CurseForge pack")
    };
    let plan = resolve_curseforge_pack(&cf, &pack).await.unwrap();
    eprintln!(
        "plan: {} {:?} mc {} {:?} {:?}: {} downloads ({} bytes), {} overrides, {} manual, warnings {:?}",
        plan.name,
        plan.version,
        plan.game_version,
        plan.loader,
        plan.loader_version,
        plan.downloads.len(),
        plan.download_bytes(),
        plan.overrides.len(),
        plan.manual.len(),
        plan.warnings.iter().map(|w| &w.id).collect::<Vec<_>>()
    );
    assert_eq!(plan.format, PackFormat::CurseForge);
    assert_eq!(plan.loader, LoaderKind::Fabric);
    assert!(!plan.downloads.is_empty());
    assert_eq!(plan.downloads.len() + plan.manual.len(), pack.manifest.files.len());
    for d in &plan.downloads {
        assert!(d.urls[0].starts_with("https://"), "{}", d.dest_rel);
        assert!(d.hashes.sha1.is_some(), "{}", d.dest_rel);
        assert!(
            ["mods/", "resourcepacks/", "shaderpacks/"].iter().any(|p| d.dest_rel.starts_with(p)),
            "{}",
            d.dest_rel
        );
    }
}
