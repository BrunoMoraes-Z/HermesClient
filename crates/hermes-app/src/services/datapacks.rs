//! World data packs from the content platforms.
//!
//! Data packs belong to worlds, not instances. Packs downloaded from Discover are kept in the
//! instance's data-pack library (`<instance>/.hermes/datapacks/`, with `index.json` recording
//! where each came from) and copied into the chosen worlds' `datapacks/` folders. The Worlds tab
//! can later add a library pack to any number of worlds without downloading it again.
//!
//! Downloads are hash-verified; zips are checked for entries escaping the pack
//! (`hermes_instance::worlds::check_pack_zip`) and must contain `pack.mcmeta`; nothing is written
//! while the instance is running.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hermes_core::ProgressSink;
use hermes_core::Stage;
use hermes_instance::content::hash_file;
use hermes_instance::worlds::{self, DATAPACKS_DIR, SAVES_DIR};
use hermes_instance::{InstanceError, Trash};
use hermes_net::{DownloadSpec, HttpClient};
use hermes_platforms::{ManualDownload, Platform, PlatformError};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::ui::content_install::{self, InstallError, InstallPlan, InstalledContent};

/// Library folder, relative to the instance directory.
pub const LIBRARY_DIR: &str = ".hermes/datapacks";
const INDEX_FILE: &str = "index.json";

pub fn library_dir(instance_dir: &Path) -> PathBuf {
    instance_dir.join(LIBRARY_DIR)
}

/// A data pack kept in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryPack {
    pub file_name: String,
    pub path: PathBuf,
    pub size: u64,
    /// Project title when it came from a platform.
    pub title: Option<String>,
}

/// Where a library pack came from (`index.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub file_name: String,
    pub title: String,
    pub platform: Platform,
    pub project_id: String,
    pub version_id: String,
    pub sha1: String,
}

fn load_index(instance_dir: &Path) -> Vec<LibraryEntry> {
    std::fs::read(library_dir(instance_dir).join(INDEX_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_index(instance_dir: &Path, entries: &[LibraryEntry]) -> Result<(), InstanceError> {
    let dir = library_dir(instance_dir);
    let path = dir.join(INDEX_FILE);
    let bytes = serde_json::to_vec_pretty(entries)
        .map_err(|e| InstanceError::Io { path: path.clone(), source: std::io::Error::other(e) })?;
    std::fs::create_dir_all(&dir).map_err(|e| InstanceError::Io { path: dir.clone(), source: e })?;
    std::fs::write(&path, bytes).map_err(|e| InstanceError::Io { path, source: e })
}

/// Library packs (zips), sorted by name.
pub fn list_library(instance_dir: &Path) -> Vec<LibraryPack> {
    let index = load_index(instance_dir);
    let Ok(rd) = std::fs::read_dir(library_dir(instance_dir)) else { return Vec::new() };
    let mut out: Vec<LibraryPack> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.to_ascii_lowercase().ends_with(".zip").then(|| LibraryPack {
                title: index.iter().find(|i| i.file_name == name).map(|i| i.title.clone()),
                size: e.metadata().map(|m| m.len()).unwrap_or(0),
                path: e.path(),
                file_name: name,
            })
        })
        .collect();
    out.sort_by_key(|p| p.file_name.to_lowercase());
    out
}

/// A plain file or folder name (no separators, no `..`).
fn plain_name(name: &str) -> Result<&str, InstanceError> {
    let ok = !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':', '\0'])
        && Path::new(name).components().count() == 1;
    if ok { Ok(name) } else { Err(InstanceError::InvalidPath(name.to_owned())) }
}

/// Folder of a world of the instance (must exist).
fn world_dir(game_dir: &Path, folder: &str) -> Result<PathBuf, InstanceError> {
    let dir = game_dir.join(SAVES_DIR).join(plain_name(folder)?);
    if dir.is_dir() { Ok(dir) } else { Err(InstanceError::InvalidPath(folder.to_owned())) }
}

/// Copies library packs into worlds. A world that already has an identical file is left alone.
/// Returns how many copies were made.
pub fn add_to_worlds(
    instance_dir: &Path,
    game_dir: &Path,
    files: &[String],
    world_folders: &[String],
) -> Result<usize, InstanceError> {
    hermes_instance::lock::ensure_not_running(instance_dir)?;
    let lib = library_dir(instance_dir);
    let mut copies = 0;
    for folder in world_folders {
        let world = world_dir(game_dir, folder)?;
        for file in files {
            let src = lib.join(plain_name(file)?);
            let existing = world.join(DATAPACKS_DIR).join(file);
            if existing.is_file()
                && let (Ok(a), Ok(b)) = (hash_file(&existing), hash_file(&src))
                && a.sha1 == b.sha1
            {
                continue;
            }
            worlds::add_datapack(&world, &src)?;
            copies += 1;
        }
    }
    Ok(copies)
}

/// Moves a library pack to the trash.
pub fn remove_from_library(instance_dir: &Path, file_name: &str, trash: &Trash) -> Result<PathBuf, InstanceError> {
    let to = trash.put(&library_dir(instance_dir).join(plain_name(file_name)?))?;
    let mut index = load_index(instance_dir);
    index.retain(|e| e.file_name != file_name);
    save_index(instance_dir, &index)?;
    Ok(to)
}

/// What is already in all the target worlds (by SHA-1), so dependencies present everywhere are
/// not downloaded again.
pub fn installed_in_worlds(game_dir: &Path, world_folders: &[String]) -> InstalledContent {
    let mut common: Option<HashSet<String>> = None;
    for folder in world_folders {
        let Ok(world) = world_dir(game_dir, folder) else { continue };
        let hashes: HashSet<String> = std::fs::read_dir(world.join(DATAPACKS_DIR))
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                    .filter_map(|e| hash_file(&e.path()).ok())
                    .map(|h| h.sha1.to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        common = Some(match common {
            None => hashes,
            Some(c) => c.intersection(&hashes).cloned().collect(),
        });
    }
    InstalledContent { sha1: common.unwrap_or_default(), ..InstalledContent::default() }
}

/// Where a data pack install goes.
#[derive(Debug, Clone)]
pub struct DatapackTarget {
    pub instance_dir: PathBuf,
    pub game_dir: PathBuf,
    pub game_version: String,
    /// World folders (empty: library only).
    pub worlds: Vec<String>,
}

/// What [`install`] did.
#[derive(Debug, Clone, Default)]
pub struct DatapackOutcome {
    /// Library file names of the downloaded packs (the picked one first).
    pub files: Vec<String>,
    /// Copies made into worlds.
    pub copies: usize,
    /// Dependencies whose author blocked third-party downloads (not installed).
    pub manual: Vec<ManualDownload>,
}

/// Resolves a data pack (and its required data-pack dependencies) for the game version.
pub async fn resolve<S: content_install::DependencySource>(
    source: &S,
    project_id: &str,
    target: &DatapackTarget,
) -> Result<InstallPlan, InstallError> {
    let (game_dir, worlds) = (target.game_dir.clone(), target.worlds.clone());
    let installed =
        tokio::task::spawn_blocking(move || installed_in_worlds(&game_dir, &worlds)).await.unwrap_or_default();
    content_install::resolve_plan(
        source,
        project_id,
        &content_install::ResolveSpec::datapack(&target.game_version),
        &installed,
    )
    .await
}

/// Downloads the plan's packs into the library (hash verified), records them in the library
/// index, and copies them into the target worlds.
pub async fn install(
    http: HttpClient,
    max_parallel: usize,
    plan: &InstallPlan,
    target: &DatapackTarget,
    progress: Arc<dyn ProgressSink>,
    cancel: &CancellationToken,
) -> Result<DatapackOutcome, InstallError> {
    hermes_instance::lock::ensure_not_running(&target.instance_dir)?;
    let lib = library_dir(&target.instance_dir);
    let mut specs = Vec::new();
    let mut planned: Vec<(String, LibraryEntry)> = Vec::new();
    let mut manual = Vec::new();
    for (i, v) in plan.versions.iter().enumerate() {
        let file = v.primary_file().ok_or_else(|| InstallError::NoHash(v.name.clone()))?;
        let name = hermes_platforms::pack::sanitize_file_name(&file.filename)
            .map_err(|_| InstallError::BadFileName(file.filename.clone()))?;
        if !name.to_ascii_lowercase().ends_with(".zip") {
            return Err(InstallError::BadFileName(file.filename.clone()));
        }
        let url = match file.download_url() {
            Ok(u) => u.to_owned(),
            Err(PlatformError::ManualDownload(m)) if i > 0 => {
                manual.push(*m);
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let hash = file.hashes.best_download_hash().ok_or_else(|| InstallError::NoHash(v.name.clone()))?;
        specs.push(DownloadSpec { url, dest: lib.join(&name), hash: Some(hash), size: file.size });
        planned.push((
            name.to_string(),
            LibraryEntry {
                file_name: name.to_string(),
                title: plan.title(&v.project_id),
                platform: v.platform,
                project_id: v.project_id.clone(),
                version_id: v.id.clone(),
                sha1: file.hashes.sha1.clone().unwrap_or_default(),
            },
        ));
    }
    progress.stage(Stage::DownloadingContent);
    content_install::download_all(http, max_parallel, specs, progress.clone(), cancel.clone()).await?;

    progress.stage(Stage::VerifyingFiles);
    let target = target.clone();
    let outcome = tokio::task::spawn_blocking(move || -> Result<DatapackOutcome, InstanceError> {
        let mut index = load_index(&target.instance_dir);
        let mut files = Vec::new();
        for (name, entry) in planned {
            let path = library_dir(&target.instance_dir).join(&name);
            if let Err(e) = worlds::check_pack_zip(&path) {
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
            index.retain(|e| e.file_name != name);
            index.push(entry);
            files.push(name);
        }
        save_index(&target.instance_dir, &index)?;
        let copies = add_to_worlds(&target.instance_dir, &target.game_dir, &files, &target.worlds)?;
        Ok(DatapackOutcome { files, copies, manual: Vec::new() })
    })
    .await
    .map_err(|_| InstallError::Unsupported)??;
    Ok(DatapackOutcome { manual, ..outcome })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    pub(crate) fn pack_zip(path: &Path, description: &str) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        z.start_file("pack.mcmeta", zip::write::SimpleFileOptions::default()).unwrap();
        write!(z, r#"{{"pack":{{"pack_format":48,"description":"{description}"}}}}"#).unwrap();
        z.start_file("data/x/function/a.mcfunction", zip::write::SimpleFileOptions::default()).unwrap();
        z.finish().unwrap();
    }

    fn world(game: &Path, name: &str) -> PathBuf {
        let w = game.join(SAVES_DIR).join(name);
        std::fs::create_dir_all(&w).unwrap();
        w
    }

    #[test]
    fn library_packs_go_into_several_worlds() {
        let d = tempfile::tempdir().unwrap();
        let inst = d.path();
        let game = inst.join(".minecraft");
        let (a, b) = (world(&game, "A"), world(&game, "B"));
        std::fs::create_dir_all(library_dir(inst)).unwrap();
        pack_zip(&library_dir(inst).join("terralith.zip"), "Terralith");
        std::fs::write(library_dir(inst).join("notes.txt"), b"x").unwrap();
        let lib = list_library(inst);
        assert_eq!(lib.iter().map(|p| p.file_name.as_str()).collect::<Vec<_>>(), ["terralith.zip"]);

        let files = vec!["terralith.zip".to_owned()];
        let n = add_to_worlds(inst, &game, &files, &["A".into(), "B".into()]).unwrap();
        assert_eq!(n, 2);
        assert!(a.join("datapacks/terralith.zip").is_file() && b.join("datapacks/terralith.zip").is_file());
        // Again: identical files are not duplicated.
        assert_eq!(add_to_worlds(inst, &game, &files, &["A".into()]).unwrap(), 0);
        assert_eq!(worlds::list_datapacks(&a).unwrap().len(), 1);
        // Both worlds have it: a dependency with the same bytes counts as installed.
        let sha = hash_file(&a.join("datapacks/terralith.zip")).unwrap().sha1;
        assert!(installed_in_worlds(&game, &["A".into(), "B".into()]).sha1.contains(&sha));
        world(&game, "C");
        assert!(installed_in_worlds(&game, &["A".into(), "C".into()]).sha1.is_empty(), "only when in all");

        assert!(add_to_worlds(inst, &game, &files, &["../A".into()]).is_err(), "world names are plain");
        assert!(add_to_worlds(inst, &game, &["../x.zip".into()], &["A".into()]).is_err(), "file names too");
        assert!(add_to_worlds(inst, &game, &files, &["Missing".into()]).is_err());

        let trash = Trash::new(d.path().join("trash"));
        remove_from_library(inst, "terralith.zip", &trash).unwrap();
        assert!(list_library(inst).is_empty());
    }

    // ------------------------------------------------------------ fake Modrinth / CurseForge

    use hermes_net::HttpClientConfig;
    use hermes_platforms::FileHashes;
    use hermes_platforms::curseforge::{CurseForgeClient, CurseForgeConfig};
    use hermes_platforms::modrinth::ModrinthClient;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path, query_param, query_param_is_missing};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn zip_bytes(description: &str) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file("pack.mcmeta", zip::write::SimpleFileOptions::default()).unwrap();
            write!(z, r#"{{"pack":{{"pack_format":48,"description":"{description}"}}}}"#).unwrap();
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    fn mr_version(base: &str, id: &str, project: &str, loaders: &[&str], deps: Value) -> Value {
        let data = zip_bytes(project);
        let h = FileHashes::compute(&data);
        let ext = if loaders.contains(&"datapack") { "zip" } else { "jar" };
        json!({
            "id": id, "project_id": project, "version_type": "release", "loaders": loaders,
            "game_versions": ["1.21.1"], "dependencies": deps,
            "files": [{
                "url": format!("{base}/cdn/{project}.{ext}"), "filename": format!("{project}-{id}.{ext}"),
                "primary": true, "size": data.len(), "hashes": { "sha1": h.sha1, "sha512": h.sha512 },
            }],
        })
    }

    async fn serve(server: &MockServer, url_path: &str, body: Vec<u8>) {
        Mock::given(method("GET"))
            .and(path(url_path))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(server)
            .await;
    }

    fn target(inst: &Path, worlds: &[&str]) -> DatapackTarget {
        DatapackTarget {
            instance_dir: inst.to_path_buf(),
            game_dir: inst.join(".minecraft"),
            game_version: "1.21.1".into(),
            worlds: worlds.iter().map(|w| (*w).to_owned()).collect(),
        }
    }

    #[tokio::test]
    async fn modrinth_data_pack_with_dependency_into_two_worlds() {
        let server = MockServer::start().await;
        let base = server.uri();
        // Newest version is the mod build of the same project: only the `datapack` one is used.
        Mock::given(method("GET"))
            .and(path("/v2/project/terra/version"))
            .and(query_param("game_versions", r#"["1.21.1"]"#))
            .and(query_param_is_missing("loaders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                mr_version(&base, "t-mod", "terra", &["fabric"], json!([])),
                mr_version(
                    &base,
                    "t1",
                    "terra",
                    &["datapack"],
                    json!([{ "project_id": "lib", "dependency_type": "required" }])
                ),
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v2/project/lib/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([mr_version(
                &base,
                "l1",
                "lib",
                &["datapack"],
                json!([])
            )])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v2/projects"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    json!([{ "id": "terra", "title": "Terralith" }, { "id": "lib", "title": "Lib Pack" }]),
                ),
            )
            .mount(&server)
            .await;
        serve(&server, "/cdn/terra.zip", zip_bytes("terra")).await;
        serve(&server, "/cdn/lib.zip", zip_bytes("lib")).await;

        let d = tempfile::tempdir().unwrap();
        let game = d.path().join(".minecraft");
        let (a, b) = (world(&game, "A"), world(&game, "B"));
        let t = target(d.path(), &["A", "B"]);
        let client =
            ModrinthClient::with_base_url(HttpClient::new(HttpClientConfig::default()).unwrap(), format!("{base}/v2"));
        let plan = resolve(&client, "terra", &t).await.unwrap();
        assert_eq!(plan.versions.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), ["t1", "l1"]);
        assert_eq!(plan.dependency_titles(), ["Lib Pack"]);
        let progress: Arc<dyn ProgressSink> = Arc::new(hermes_core::NullProgress);
        let out = install(
            HttpClient::new(HttpClientConfig::default()).unwrap(),
            2,
            &plan,
            &t,
            progress,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(out.files, ["terra-t1.zip", "lib-l1.zip"]);
        assert_eq!(out.copies, 4);
        for w in [&a, &b] {
            let names: Vec<String> = worlds::list_datapacks(w).unwrap().into_iter().map(|p| p.file_name).collect();
            assert_eq!(names, ["lib-l1.zip", "terra-t1.zip"]);
        }
        let lib = list_library(d.path());
        assert_eq!(lib.len(), 2);
        assert_eq!(lib.iter().find(|p| p.file_name == "terra-t1.zip").unwrap().title.as_deref(), Some("Terralith"));

        // Both worlds have the dependency now: a second install only fetches the root.
        let again = resolve(&client, "terra", &t).await.unwrap();
        assert_eq!(again.versions.len(), 1);
        assert_eq!(again.already_installed, ["lib"]);
    }

    #[tokio::test]
    async fn tampered_download_is_rejected() {
        let server = MockServer::start().await;
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/v2/project/terra/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([mr_version(
                &base,
                "t1",
                "terra",
                &["datapack"],
                json!([])
            )])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v2/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        serve(&server, "/cdn/terra.zip", zip_bytes("something else")).await;
        let d = tempfile::tempdir().unwrap();
        let game = d.path().join(".minecraft");
        let a = world(&game, "A");
        let t = target(d.path(), &["A"]);
        let client =
            ModrinthClient::with_base_url(HttpClient::new(HttpClientConfig::default()).unwrap(), format!("{base}/v2"));
        let plan = resolve(&client, "terra", &t).await.unwrap();
        let progress: Arc<dyn ProgressSink> = Arc::new(hermes_core::NullProgress);
        let r = install(
            HttpClient::new(HttpClientConfig::default()).unwrap(),
            2,
            &plan,
            &t,
            progress,
            &CancellationToken::new(),
        )
        .await;
        assert!(r.is_err(), "hash mismatch");
        assert!(worlds::list_datapacks(&a).unwrap().is_empty());
    }

    #[tokio::test]
    async fn curseforge_data_pack_resolves_without_loader() {
        let server = MockServer::start().await;
        let base = server.uri();
        let data = zip_bytes("cf");
        let h = FileHashes::compute(&data);
        Mock::given(method("GET"))
            .and(path("/v1/mods/900/files"))
            .and(query_param("gameVersion", "1.21.1"))
            .and(query_param_is_missing("modLoaderType"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{
                    "id": 9001, "modId": 900, "displayName": "Pack", "fileName": "pack-1.zip", "releaseType": 1,
                    "hashes": [{ "value": h.sha1, "algo": 1 }], "fileDate": "2026-01-01T00:00:00Z",
                    "fileLength": data.len(), "downloadUrl": format!("{base}/cdn/900.zip"), "gameVersions": ["1.21.1"],
                    "dependencies": [{ "modId": 901, "relationType": 2 }],
                }],
                "pagination": { "index": 0, "pageSize": 50, "totalCount": 1 },
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    json!({ "data": [{ "id": 900, "name": "CF Pack" }, { "id": 901, "name": "Extra" }] }),
                ),
            )
            .mount(&server)
            .await;
        let d = tempfile::tempdir().unwrap();
        world(&d.path().join(".minecraft"), "A");
        let cf = CurseForgeClient::new(
            HttpClient::new(HttpClientConfig::default()).unwrap(),
            CurseForgeConfig { base_url: base.clone(), ..CurseForgeConfig::with_key("test-key") },
        );
        let plan = resolve(&cf, "900", &target(d.path(), &["A"])).await.unwrap();
        assert_eq!(plan.versions.len(), 1);
        assert_eq!(plan.optional, ["901"]);
        assert_eq!(plan.title("901"), "Extra");
    }

    /// Real CurseForge data pack install into a temporary world. Needs the CurseForge key in the
    /// environment or `.env`. `HERMES_LIVE_CF_DATAPACK` (project id) and `HERMES_LIVE_GAME_VERSION`
    /// pick the pack and version (default: DarkTimer on 26.3).
    #[tokio::test]
    #[ignore = "downloads a data pack from the CurseForge API (needs HERMES_CURSEFORGE_API_KEY)"]
    async fn live_curseforge_data_pack_install() {
        if std::env::var_os("HERMES_CURSEFORGE_API_KEY").is_none() {
            let env = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env")).unwrap_or_default();
            if let Some((_, v)) = crate::parse_env(&env).into_iter().find(|(k, _)| k == "HERMES_CURSEFORGE_API_KEY") {
                // SAFETY: single-threaded setup before any client is built.
                unsafe { std::env::set_var("HERMES_CURSEFORGE_API_KEY", v) };
            }
        }
        let cfg = CurseForgeConfig::from_env();
        assert!(cfg.api_key.is_some(), "no HERMES_CURSEFORGE_API_KEY");
        let http = HttpClient::new(HttpClientConfig::default()).unwrap();
        let cf = CurseForgeClient::new(http.clone(), cfg);
        let project = std::env::var("HERMES_LIVE_CF_DATAPACK").unwrap_or_else(|_| "1446150".into());
        let version = std::env::var("HERMES_LIVE_GAME_VERSION").unwrap_or_else(|_| "26.3".into());
        let d = tempfile::tempdir().unwrap();
        let w = world(&d.path().join(".minecraft"), "New World");
        let mut tgt = target(d.path(), &["New World"]);
        tgt.game_version = version;
        let plan = resolve(&cf, &project, &tgt).await.unwrap();
        assert!(!plan.versions.is_empty());
        let progress: Arc<dyn ProgressSink> = Arc::new(hermes_core::NullProgress);
        let out = install(http, 4, &plan, &tgt, progress, &CancellationToken::new()).await.unwrap();
        assert!(out.copies >= 1, "{out:?}");
        let packs: Vec<_> =
            std::fs::read_dir(w.join(DATAPACKS_DIR)).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(!packs.is_empty());
        eprintln!("installed {:?} into the world: {packs:?}", out.files);
    }
}
