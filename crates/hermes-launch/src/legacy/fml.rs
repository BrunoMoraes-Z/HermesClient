//! FML 1.3–1.5 runtime files (`<gameDir>/lib/`).
//!
//! FML of the jar-mod era (Forge 1.3.2–1.5.2) downloads its libraries at startup from
//! `http://files.minecraftforge.net/fmllibs/<file>` into `<minecraft home>/lib/` and refuses to
//! start unless each file has the SHA-1 baked into `cpw.mods.fml.relauncher.CoreFMLLibraries`.
//! FML 1.5.x also needs `deobfuscation_data_<mc>.zip`, whose SHA-1 is
//! `fmlbuild.deobfuscation.hash` in `fmlversion.properties`. That host is gone, so Hermes
//! pre-places the files before launch from the verified sources of the corrections table
//! (`hermes_meta::library_corrections().fml_library`).
//!
//! What FML needs is read from the patched jar itself (so it also works for Technic
//! `modpack.jar`s and any FML build): the UTF-8 constants of `CoreFMLLibraries.class` give the
//! file names and their SHA-1s. A file is used only when the table entry's SHA-1 is one of the
//! constants of that class (or the deobfuscation hash), i.e. exactly the bytes FML will accept.

use std::path::{Path, PathBuf};

use super::error::{LegacyError, Result, io_err};
use super::jarmod::{open_archive, read_entry_from, sha1_file};

/// Entry holding FML's library list.
pub const CORE_FML_LIBRARIES: &str = "cpw/mods/fml/relauncher/CoreFMLLibraries.class";
/// FML build information (`fmlbuild.*`).
pub const FML_VERSION_PROPERTIES: &str = "fmlversion.properties";
const MAX_CLASS_BYTES: u64 = 1024 * 1024;
const MAX_PROPERTIES_BYTES: u64 = 64 * 1024;

/// A runtime file FML will look for in `<gameDir>/lib/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FmlRequirement {
    pub file: String,
    pub sha1: String,
}

/// UTF-8 constants of a class file (constant pool), in pool order. Only the constant pool is
/// parsed; anything malformed yields what was read so far.
pub fn class_utf8_constants(class: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut r = Reader { data: class, pos: 0 };
    if r.u32() != Some(0xCAFE_BABE) {
        return out;
    }
    let (Some(_minor), Some(_major), Some(count)) = (r.u16(), r.u16(), r.u16()) else {
        return out;
    };
    let mut i = 1u16;
    while i < count {
        let Some(tag) = r.u8() else { break };
        let skip = match tag {
            1 => {
                let Some(len) = r.u16() else { break };
                let Some(bytes) = r.take(usize::from(len)) else { break };
                out.push(String::from_utf8_lossy(bytes).into_owned());
                0
            }
            3 | 4 => 4,
            5 | 6 => {
                i += 1; // 8-byte constants take two slots
                8
            }
            7 | 8 | 16 | 19 | 20 => 2,
            9..=12 | 17 | 18 => 4,
            15 => 3,
            _ => break,
        };
        if r.take(skip).is_none() {
            break;
        }
        i += 1;
    }
    out
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let s = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
}

/// `key=value` lines of a Java properties file (no escapes/continuations; enough for FML's).
pub fn parse_properties(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('!'))
        .filter_map(|l| l.split_once(['=', ':']))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect()
}

fn property<'a>(props: &'a [(String, String)], key: &str) -> Option<&'a str> {
    props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
}

fn looks_like_library(s: &str) -> bool {
    (s.ends_with(".jar") || s.ends_with(".zip")) && !s.starts_with('.') && !s.contains(['/', '\\', ' ', '%'])
}

/// Files FML in `jar` (a patched client jar) will require in `lib/`. Empty when the jar has no
/// FML relauncher (Forge 1.2.5, vanilla). Fails when FML needs a file without a verified source.
pub fn fml_requirements(jar: &Path) -> Result<Vec<FmlRequirement>> {
    let mut archive = open_archive(jar)?;
    let Some(class) = read_entry_from(&mut archive, jar, CORE_FML_LIBRARIES, MAX_CLASS_BYTES)? else {
        return Ok(Vec::new());
    };
    let constants = class_utf8_constants(&class);
    let props = read_entry_from(&mut archive, jar, FML_VERSION_PROPERTIES, MAX_PROPERTIES_BYTES)?
        .map(|b| parse_properties(&String::from_utf8_lossy(&b)))
        .unwrap_or_default();
    let table = hermes_meta::library_corrections();
    let mut out: Vec<FmlRequirement> = Vec::new();
    for name in constants.iter().filter(|s| looks_like_library(s)) {
        let entry = table
            .fml_library(name)
            .filter(|e| constants.iter().any(|c| c.eq_ignore_ascii_case(&e.sha1)))
            .ok_or_else(|| LegacyError::FmlLibraryUnavailable { file: name.clone() })?;
        if !out.iter().any(|r| r.file == entry.file) {
            out.push(FmlRequirement { file: entry.file.clone(), sha1: entry.sha1.clone() });
        }
    }
    if let Some(hash) = property(&props, "fmlbuild.deobfuscation.hash") {
        let mc = property(&props, "fmlbuild.mcversion")
            .or_else(|| property(&props, "fmlbuild.mcclientversion"))
            .ok_or_else(|| LegacyError::InvalidArchive {
                path: jar.to_owned(),
                detail: "fmlversion.properties without mcversion".into(),
            })?;
        let file = format!("deobfuscation_data_{mc}.zip");
        let entry = table
            .fml_library(&file)
            .filter(|e| e.sha1.eq_ignore_ascii_case(hash))
            .ok_or_else(|| LegacyError::FmlLibraryUnavailable { file: file.clone() })?;
        out.push(FmlRequirement { file: entry.file.clone(), sha1: entry.sha1.clone() });
    }
    Ok(out)
}

/// Download cache of FML files: `<data>/meta/fmllibs/<file>`.
pub fn cache_dir(meta_dir: &Path) -> PathBuf {
    meta_dir.join("fmllibs")
}

/// Copies verified cached files into `<game_dir>/lib/` (skipping files already correct).
pub fn place(requirements: &[FmlRequirement], cache: &Path, game_dir: &Path) -> Result<Vec<PathBuf>> {
    let lib = game_dir.join("lib");
    std::fs::create_dir_all(&lib).map_err(io_err(&lib))?;
    let mut placed = Vec::new();
    for r in requirements {
        let dest = lib.join(&r.file);
        if dest.is_file() && sha1_file(&dest)?.eq_ignore_ascii_case(&r.sha1) {
            placed.push(dest);
            continue;
        }
        let src = cache.join(&r.file);
        let actual = sha1_file(&src)?;
        if !actual.eq_ignore_ascii_case(&r.sha1) {
            return Err(LegacyError::JarModHashMismatch { path: src, expected: r.sha1.clone(), actual });
        }
        std::fs::copy(&src, &dest).map_err(io_err(&dest))?;
        placed.push(dest);
    }
    Ok(placed)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::legacy::jarmod::tests::write_zip;

    /// Minimal class file whose constant pool holds `strings` (plus a long and a class ref).
    pub(crate) fn fake_class(strings: &[&str]) -> Vec<u8> {
        let mut pool: Vec<u8> = Vec::new();
        let mut count: u16 = 1;
        pool.extend([5u8, 0, 0, 0, 0, 0, 0, 0, 1]); // long: two slots
        count += 2;
        for s in strings {
            pool.push(1);
            pool.extend((s.len() as u16).to_be_bytes());
            pool.extend(s.as_bytes());
            count += 1;
        }
        pool.extend([7u8, 0, 3]); // class ref
        count += 1;
        let mut out = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 50];
        out.extend(count.to_be_bytes());
        out.extend(pool);
        out.extend([0u8; 10]);
        out
    }

    #[test]
    fn constant_pool_strings() {
        let c = fake_class(&["argo-2.25.jar", "bb672829fde76cb163004752b86b0484bd0a7f4b"]);
        assert_eq!(class_utf8_constants(&c), ["argo-2.25.jar", "bb672829fde76cb163004752b86b0484bd0a7f4b"]);
        assert!(class_utf8_constants(b"nope").is_empty());
        assert!(class_utf8_constants(&c[..12]).is_empty());
    }

    #[test]
    fn requirements_for_fml_1_4_and_1_5() {
        let d = tempfile::tempdir().unwrap();
        // FML 1.4.7 (no deobfuscation data).
        let jar14 = d.path().join("147.jar");
        let class14 = fake_class(&[
            "http://files.minecraftforge.net/fmllibs/%s",
            "argo-2.25.jar",
            "asm-all-4.0.jar",
            "bb672829fde76cb163004752b86b0484bd0a7f4b",
            "98308890597acb64047f7e896638e0d98753ae82",
        ]);
        write_zip(&jar14, &[(CORE_FML_LIBRARIES, &class14), ("a.class", b"a")]);
        let r = fml_requirements(&jar14).unwrap();
        assert_eq!(r.iter().map(|r| r.file.as_str()).collect::<Vec<_>>(), ["argo-2.25.jar", "asm-all-4.0.jar"]);

        // FML 1.5.2 with deobfuscation data.
        let jar15 = d.path().join("152.jar");
        let class15 = fake_class(&[
            "scala-library.jar",
            "458d046151ad179c85429ed7420ffb1eaf6ddf85",
            "deobfuscation_data_",
            ".zip",
        ]);
        let props = b"fmlbuild.mcversion=1.5.2\nfmlbuild.deobfuscation.hash=446e55cd986582c70fcf12cb27bc00114c5adfd9\n";
        write_zip(&jar15, &[(CORE_FML_LIBRARIES, &class15), (FML_VERSION_PROPERTIES, props)]);
        let r = fml_requirements(&jar15).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[1].file, "deobfuscation_data_1.5.2.zip");

        // A hash the table does not have → refused.
        let bad = d.path().join("bad.jar");
        let class_bad = fake_class(&["argo-2.25.jar", "0000000000000000000000000000000000000000"]);
        write_zip(&bad, &[(CORE_FML_LIBRARIES, &class_bad)]);
        assert!(matches!(fml_requirements(&bad), Err(LegacyError::FmlLibraryUnavailable { .. })));

        // No FML relauncher: nothing to do.
        let plain = d.path().join("plain.jar");
        write_zip(&plain, &[("a.class", b"a")]);
        assert!(fml_requirements(&plain).unwrap().is_empty());
    }

    #[test]
    fn place_copies_verified_files_only() {
        let d = tempfile::tempdir().unwrap();
        let cache = d.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("x.jar"), b"abc").unwrap();
        let game = d.path().join("game");
        let ok = [FmlRequirement { file: "x.jar".into(), sha1: "a9993e364706816aba3e25717850c26c9cd0d89d".into() }];
        let placed = place(&ok, &cache, &game).unwrap();
        assert_eq!(std::fs::read(&placed[0]).unwrap(), b"abc");
        let bad = [FmlRequirement { file: "x.jar".into(), sha1: "0000000000000000000000000000000000000000".into() }];
        std::fs::remove_file(&placed[0]).unwrap();
        assert!(place(&bad, &cache, &game).is_err());
    }

    #[test]
    fn properties_parser() {
        let p = parse_properties("#c\nfmlbuild.mcversion=1.5.2\n a : b \n\n");
        assert_eq!(property(&p, "fmlbuild.mcversion"), Some("1.5.2"));
        assert_eq!(property(&p, "a"), Some("b"));
    }
}
