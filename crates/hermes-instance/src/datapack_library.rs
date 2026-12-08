//! Data-pack library: zips kept in a folder (`<instance or server>/.hermes/datapacks/`) with an
//! `index.json` recording where each came from, copied into any number of worlds.
//!
//! UI-free and independent of where worlds live: instances pass `<game dir>/saves/<world>`,
//! local servers pass `<server>/<world>`. Per-world operations (list, enable/disable in
//! `level.dat`, add, remove) are in [`crate::worlds`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::content::hash_file;
use crate::error::{InstanceError, Result, io_err};
use crate::fsutil::Trash;
use crate::worlds::{self, DATAPACKS_DIR};

pub const INDEX_FILE: &str = "index.json";

/// The per-PC library shared by instances and local servers: `<data>/datapacks/`.
pub fn shared_library_dir(dirs: &hermes_store::DataDirs) -> PathBuf {
    dirs.root.join("datapacks")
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

/// Where a library pack came from (`index.json`). `platform` is the platform slug
/// (`modrinth`, `curse-forge`), the same JSON the instance data-pack service writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub file_name: String,
    pub title: String,
    pub platform: String,
    pub project_id: String,
    pub version_id: String,
    pub sha1: String,
}

/// Index entries (empty when missing or unreadable).
pub fn load_index(library: &Path) -> Vec<LibraryEntry> {
    std::fs::read(library.join(INDEX_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_index(library: &Path, entries: &[LibraryEntry]) -> Result<()> {
    let path = library.join(INDEX_FILE);
    let bytes = serde_json::to_vec_pretty(entries)
        .map_err(|e| InstanceError::Io { path: path.clone(), source: std::io::Error::other(e) })?;
    std::fs::create_dir_all(library).map_err(io_err(library))?;
    hermes_store::write_atomic(&path, &bytes)?;
    Ok(())
}

/// Library packs (zips), sorted by name.
pub fn list_library(library: &Path) -> Vec<LibraryPack> {
    let index = load_index(library);
    let Ok(rd) = std::fs::read_dir(library) else { return Vec::new() };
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
pub fn plain_name(name: &str) -> Result<&str> {
    let ok = !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':', '\0'])
        && Path::new(name).components().count() == 1;
    if ok { Ok(name) } else { Err(InstanceError::InvalidPath(name.to_owned())) }
}

/// Copies library packs into worlds (existing world folders). A world that already has an
/// identical file is left alone. Returns how many copies were made. The caller makes sure the
/// game/server is not running.
pub fn add_to_worlds(library: &Path, files: &[String], worlds: &[PathBuf]) -> Result<usize> {
    let mut copies = 0;
    for world in worlds {
        if !world.is_dir() {
            return Err(InstanceError::InvalidPath(world.display().to_string()));
        }
        for file in files {
            let src = library.join(plain_name(file)?);
            let existing = world.join(DATAPACKS_DIR).join(file);
            if existing.is_file()
                && let (Ok(a), Ok(b)) = (hash_file(&existing), hash_file(&src))
                && a.sha1 == b.sha1
            {
                continue;
            }
            worlds::add_datapack(world, &src)?;
            copies += 1;
        }
    }
    Ok(copies)
}

/// Copies a local data pack zip into the library (zip-slip checked, `pack.mcmeta` required) and
/// records `entry` (or drops a stale entry of the same name). Returns the library file name
/// (`name (2).zip` when the name is taken by a different file).
pub fn import_to_library(library: &Path, source: &Path, entry: Option<LibraryEntry>) -> Result<String> {
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| InstanceError::InvalidPath(source.display().to_string()))?;
    plain_name(&name)?;
    if !name.to_ascii_lowercase().ends_with(".zip") || !source.is_file() {
        return Err(InstanceError::InvalidPath(format!("{} is not a data pack zip", source.display())));
    }
    worlds::check_pack_zip(source)?;
    if !zip_has_mcmeta(source) {
        return Err(InstanceError::InvalidPath(format!("{} has no pack.mcmeta", source.display())));
    }
    std::fs::create_dir_all(library).map_err(io_err(library))?;
    let src_sha1 = hash_file(source)?.sha1;
    let stem = name[..name.len() - 4].to_owned();
    let mut dest_name = name.clone();
    let mut n = 2;
    loop {
        let dest = library.join(&dest_name);
        if !dest.exists() {
            std::fs::copy(source, &dest).map_err(io_err(&dest))?;
            break;
        }
        if hash_file(&dest).is_ok_and(|h| h.sha1 == src_sha1) {
            break;
        }
        dest_name = format!("{stem} ({n}).zip");
        n += 1;
    }
    let mut index = load_index(library);
    index.retain(|e| e.file_name != dest_name);
    if let Some(mut e) = entry {
        e.file_name = dest_name.clone();
        index.push(e);
    }
    save_index(library, &index)?;
    Ok(dest_name)
}

fn zip_has_mcmeta(path: &Path) -> bool {
    std::fs::File::open(path)
        .ok()
        .and_then(|f| zip::ZipArchive::new(std::io::BufReader::new(f)).ok())
        .is_some_and(|mut z| z.by_name("pack.mcmeta").is_ok())
}

/// Moves a library pack to the trash and drops its index entry.
pub fn remove_from_library(library: &Path, file_name: &str, trash: &Trash) -> Result<PathBuf> {
    let to = trash.put(&library.join(plain_name(file_name)?))?;
    let mut index = load_index(library);
    index.retain(|e| e.file_name != file_name);
    save_index(library, &index)?;
    Ok(to)
}

/// SHA-1s of the data pack files present in **every** world (to skip dependencies already
/// installed everywhere).
pub fn common_hashes(worlds: &[PathBuf]) -> HashSet<String> {
    let mut common: Option<HashSet<String>> = None;
    for world in worlds {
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
    common.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    fn pack_zip(path: &Path, description: &str) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        z.start_file("pack.mcmeta", zip::write::SimpleFileOptions::default()).unwrap();
        write!(z, r#"{{"pack":{{"pack_format":48,"description":"{description}"}}}}"#).unwrap();
        z.finish().unwrap();
    }

    #[test]
    fn import_list_add_remove() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        let src = tmp.path().join("cool.zip");
        pack_zip(&src, "Cool");
        let entry = LibraryEntry {
            file_name: String::new(),
            title: "Cool Pack".into(),
            platform: "modrinth".into(),
            project_id: "p".into(),
            version_id: "v".into(),
            sha1: String::new(),
        };
        assert_eq!(import_to_library(&lib, &src, Some(entry)).unwrap(), "cool.zip");
        // Same content again: reused; different content with the same name: renamed.
        assert_eq!(import_to_library(&lib, &src, None).unwrap(), "cool.zip");
        let other = tmp.path().join("other").join("cool.zip");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        pack_zip(&other, "Different");
        assert_eq!(import_to_library(&lib, &other, None).unwrap(), "cool (2).zip");
        let listed = list_library(&lib);
        assert_eq!(listed.len(), 2);

        let w1 = tmp.path().join("world");
        let w2 = tmp.path().join("world_two");
        std::fs::create_dir_all(&w1).unwrap();
        std::fs::create_dir_all(&w2).unwrap();
        let worlds = vec![w1.clone(), w2.clone()];
        assert_eq!(add_to_worlds(&lib, &["cool.zip".into()], &worlds).unwrap(), 2);
        assert_eq!(add_to_worlds(&lib, &["cool.zip".into()], &worlds).unwrap(), 0, "identical copies skipped");
        assert_eq!(common_hashes(&worlds).len(), 1);
        assert!(add_to_worlds(&lib, &["../x.zip".into()], &worlds).is_err());

        let trash = Trash::new(tmp.path().join("trash"));
        remove_from_library(&lib, "cool.zip", &trash).unwrap();
        assert_eq!(list_library(&lib).len(), 1);
        assert!(load_index(&lib).is_empty());
    }

    #[test]
    fn rejects_non_packs() {
        let tmp = tempfile::tempdir().unwrap();
        let bad = tmp.path().join("bad.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&bad).unwrap());
        z.start_file("../evil.txt", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"x").unwrap();
        z.finish().unwrap();
        assert!(import_to_library(&tmp.path().join("lib"), &bad, None).is_err());
        let no_meta = tmp.path().join("nometa.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&no_meta).unwrap());
        z.start_file("data/x.json", zip::write::SimpleFileOptions::default()).unwrap();
        z.finish().unwrap();
        assert!(import_to_library(&tmp.path().join("lib"), &no_meta, None).is_err());
    }
}
