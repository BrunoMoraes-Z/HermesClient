//! Library corrections for old metadata (data, not code: `data/library-corrections.json`).
//!
//! Old Forge installers and version JSONs (Forge 1.6–1.8, Technic packs) reference libraries
//! that were only published as `.pack.xz`, on hosts that no longer exist, or without any hash.
//! The table maps those Maven coordinates to plain jars on Maven Central (or the official
//! Forge/Mojang repositories) with a SHA-1 and size that were verified by downloading them;
//! the `source` of every entry documents where the bytes come from and what anchors the hash.
//!
//! The table also lists the files FML 1.3–1.5 (Forge jar-mod era) downloads at runtime into
//! `<gameDir>/lib/` from the defunct `files.minecraftforge.net/fmllibs/` ([`FmlLibrary`]).
//!
//! Application rule ([`LibraryCorrections::apply`]): an entry overrides the URL, SHA-1 and size
//! of a resolved library with the same coordinate when the metadata declares no SHA-1 or the
//! same SHA-1. A different declared SHA-1 wins (the metadata asks for other bytes).

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::library::{MavenCoord, ResolvedLibrary};

/// The shipped table (`crates/hermes-meta/data/library-corrections.json`).
const DATA: &str = include_str!("../data/library-corrections.json");

/// One corrected library.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LibraryCorrection {
    /// Maven coordinate as written in the metadata (`group:artifact:version[:classifier]`).
    pub name: String,
    /// Plain jar to download instead of the metadata URL.
    pub url: String,
    pub sha1: String,
    pub size: u64,
    /// Where the bytes come from and how the hash was verified.
    pub source: String,
}

/// A file FML 1.3–1.5 expects in `<gameDir>/lib/<file>`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FmlLibrary {
    /// File name FML looks for (`argo-2.25.jar`, `deobfuscation_data_1.5.2.zip`).
    pub file: String,
    pub url: String,
    pub sha1: String,
    pub size: u64,
    pub source: String,
}

#[derive(Debug, Deserialize)]
struct Document {
    format: u32,
    libraries: Vec<LibraryCorrection>,
    fml_libraries: Vec<FmlLibrary>,
}

/// Parsed table, indexed by normalized coordinate and FML file name.
#[derive(Debug, Default)]
pub struct LibraryCorrections {
    libraries: HashMap<String, LibraryCorrection>,
    fml: HashMap<String, FmlLibrary>,
}

/// Supported `format` of the data file.
pub const CORRECTIONS_FORMAT: u32 = 1;

fn normalized(name: &str) -> Option<String> {
    MavenCoord::parse(name).ok().map(|c| c.to_string())
}

fn is_sha1(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl LibraryCorrections {
    /// Parses and validates a table (format, coordinates, hashes, https URLs, file names).
    pub fn parse(json: &str) -> Result<Self, String> {
        let doc: Document = serde_json::from_str(json).map_err(|e| e.to_string())?;
        if doc.format != CORRECTIONS_FORMAT {
            return Err(format!("unsupported format {}", doc.format));
        }
        let mut out = Self::default();
        for mut l in doc.libraries {
            let key = normalized(&l.name).ok_or_else(|| format!("invalid coordinate {}", l.name))?;
            if !is_sha1(&l.sha1) || !l.url.starts_with("https://") {
                return Err(format!("invalid entry {}", l.name));
            }
            l.sha1.make_ascii_lowercase();
            if out.libraries.insert(key, l.clone()).is_some() {
                return Err(format!("duplicate entry {}", l.name));
            }
        }
        for mut f in doc.fml_libraries {
            let safe = !f.file.is_empty()
                && !f.file.contains(['/', '\\', ':', '\0'])
                && f.file != "."
                && f.file != "..";
            if !safe || !is_sha1(&f.sha1) || !f.url.starts_with("https://") {
                return Err(format!("invalid FML entry {}", f.file));
            }
            f.sha1.make_ascii_lowercase();
            if out.fml.insert(f.file.clone(), f.clone()).is_some() {
                return Err(format!("duplicate FML entry {}", f.file));
            }
        }
        Ok(out)
    }

    /// Correction for a Maven coordinate (classifier and extension included).
    pub fn find(&self, name: &str) -> Option<&LibraryCorrection> {
        self.libraries.get(&normalized(name)?)
    }

    /// FML runtime file by name (`asm-all-4.0.jar`).
    pub fn fml_library(&self, file: &str) -> Option<&FmlLibrary> {
        self.fml.get(file)
    }

    pub fn libraries(&self) -> impl Iterator<Item = &LibraryCorrection> {
        self.libraries.values()
    }

    pub fn fml_libraries(&self) -> impl Iterator<Item = &FmlLibrary> {
        self.fml.values()
    }

    /// Applies the matching correction (see the module docs). Returns `true` if changed.
    pub fn apply(&self, lib: &mut ResolvedLibrary) -> bool {
        let Some(c) = self.find(&lib.name) else {
            return false;
        };
        if let Some(declared) = lib.sha1.as_deref().filter(|s| !s.trim().is_empty())
            && !declared.eq_ignore_ascii_case(&c.sha1)
        {
            tracing::debug!(lib = %lib.name, declared, corrected = %c.sha1, "metadata hash differs; correction not applied");
            return false;
        }
        lib.url = Some(c.url.clone());
        lib.sha1 = Some(c.sha1.clone());
        lib.size = Some(c.size);
        true
    }
}

/// The shipped table, parsed once. An invalid table (a build-time bug caught by the tests)
/// degrades to an empty one.
pub fn library_corrections() -> &'static LibraryCorrections {
    static TABLE: OnceLock<LibraryCorrections> = OnceLock::new();
    TABLE.get_or_init(|| {
        LibraryCorrections::parse(DATA).unwrap_or_else(|e| {
            tracing::error!(error = %e, "invalid library corrections table");
            LibraryCorrections::default()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolved(name: &str, sha1: Option<&str>) -> ResolvedLibrary {
        ResolvedLibrary {
            name: name.into(),
            path: MavenCoord::parse(name).unwrap().path(),
            url: Some("http://files.minecraftforge.net/maven/x.jar".into()),
            sha1: sha1.map(str::to_owned),
            size: None,
            is_native: false,
            on_classpath: true,
            extract_excludes: Vec::new(),
        }
    }

    #[test]
    fn shipped_table_is_valid() {
        let t = LibraryCorrections::parse(DATA).expect("valid table");
        assert!(t.libraries().count() >= 20);
        assert!(t.fml_libraries().count() >= 12);
        for l in t.libraries() {
            assert!(l.size > 0 && !l.source.is_empty(), "{}", l.name);
        }
        for f in t.fml_libraries() {
            assert!(f.size > 0 && !f.source.is_empty(), "{}", f.file);
        }
        assert_eq!(library_corrections().libraries().count(), t.libraries().count());
    }

    #[test]
    fn apply_overrides_hashless_and_same_hash_only() {
        let t = library_corrections();
        let mut l = resolved("org.scala-lang:scala-library:2.11.1", None);
        assert!(t.apply(&mut l));
        assert!(l.url.as_deref().unwrap().starts_with("https://repo1.maven.org/"));
        assert_eq!(l.sha1.as_deref(), Some("0e11da23da3eabab9f4777b9220e60d44c1aab6a"));
        assert_eq!(l.size, Some(5_538_130));

        let mut same = resolved("org.scala-lang:scala-library:2.11.1", Some("0E11DA23DA3EABAB9F4777B9220E60D44C1AAB6A"));
        assert!(t.apply(&mut same));

        let mut other = resolved("org.scala-lang:scala-library:2.11.1", Some("0000000000000000000000000000000000000000"));
        assert!(!t.apply(&mut other));
        assert_eq!(other.url.as_deref(), Some("http://files.minecraftforge.net/maven/x.jar"));

        let mut unknown = resolved("com.example:nothing:1.0", None);
        assert!(!t.apply(&mut unknown));
    }

    #[test]
    fn fml_files_and_rejections() {
        let t = library_corrections();
        let deobf = t.fml_library("deobfuscation_data_1.5.2.zip").unwrap();
        assert_eq!(deobf.sha1, "446e55cd986582c70fcf12cb27bc00114c5adfd9");
        assert!(t.fml_library("asm-all-4.0.jar").is_some());
        assert!(t.fml_library("../evil.jar").is_none());

        let bad = r#"{"format":1,"libraries":[],"fml_libraries":[{"file":"../x.jar","url":"https://a","sha1":"0000000000000000000000000000000000000000","size":1,"source":"s"}]}"#;
        assert!(LibraryCorrections::parse(bad).is_err());
        let http = r#"{"format":1,"libraries":[{"name":"a:b:1","url":"http://a","sha1":"0000000000000000000000000000000000000000","size":1,"source":"s"}],"fml_libraries":[]}"#;
        assert!(LibraryCorrections::parse(http).is_err());
        assert!(LibraryCorrections::parse(r#"{"format":2,"libraries":[],"fml_libraries":[]}"#).is_err());
    }
}
