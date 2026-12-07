//! Maven coordinates and library resolution for the current OS/architecture.
//!
//! Covers:
//! - regular libraries (`downloads.artifact`, or `name` + Maven repository `url`);
//! - classic-format natives (LWJGL 2, and LWJGL 3 up to ~1.18): `natives` (OS →
//!   classifier, with `${arch}`), jar in `downloads.classifiers`, `extract.exclude`.
//!   These jars are only extracted, never put on the classpath;
//! - new-format natives (LWJGL 3, ~1.19+): regular libraries with a `natives-*`
//!   classifier in `name` and per-OS `rules`. They stay on the classpath and are also extracted.
//!
//! TODO(meta): LWJGL override table for architectures without official natives
//! (macOS arm64 on old versions, Linux aarch64, Windows on ARM) — §6.3, decision 10.2.

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{MetaError, Result};
use crate::rules::{Arch, RuleContext};
use crate::util::{ensure_trailing_slash, is_safe_relative_path};
use crate::version::{Artifact, Library, VersionJson};

/// Default Mojang repository for libraries without an explicit URL.
pub const MOJANG_LIBRARIES: &str = "https://libraries.minecraft.net/";

/// `group:artifact:version[:classifier][@ext]`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MavenCoord {
    pub group: String,
    pub artifact: String,
    pub version: String,
    pub classifier: Option<String>,
    pub extension: String,
}

impl MavenCoord {
    pub fn parse(name: &str) -> Result<Self> {
        let bad = || MetaError::InvalidLibraryName(name.to_owned());
        let (coords, extension) = match name.split_once('@') {
            Some((c, ext)) => (c, ext.to_owned()),
            None => (name, "jar".to_owned()),
        };
        let parts: Vec<&str> = coords.split(':').collect();
        let (group, artifact, version, classifier) = match parts.as_slice() {
            [g, a, v] => (*g, *a, *v, None),
            [g, a, v, c] => (*g, *a, *v, Some((*c).to_owned())),
            _ => return Err(bad()),
        };
        let ok_part = |s: &str| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && !s.contains(['/', '\\', '\0'])
                && s.chars().all(|c| !c.is_control())
        };
        let group_ok = ok_part(group) && group.split('.').all(|g| !g.is_empty() && g != "..");
        if !group_ok
            || !ok_part(artifact)
            || !ok_part(version)
            || !ok_part(&extension)
            || classifier.as_deref().is_some_and(|c| !ok_part(c))
        {
            return Err(bad());
        }
        Ok(Self {
            group: group.to_owned(),
            artifact: artifact.to_owned(),
            version: version.to_owned(),
            classifier,
            extension,
        })
    }

    pub fn with_classifier(&self, classifier: impl Into<String>) -> Self {
        Self {
            classifier: Some(classifier.into()),
            ..self.clone()
        }
    }

    /// Relative path in the Maven layout, with `/`:
    /// `group/as/dirs/artifact/version/artifact-version[-classifier].ext`.
    pub fn path(&self) -> String {
        let group = self.group.replace('.', "/");
        let classifier = self
            .classifier
            .as_deref()
            .map(|c| format!("-{c}"))
            .unwrap_or_default();
        format!(
            "{group}/{a}/{v}/{a}-{v}{classifier}.{ext}",
            a = self.artifact,
            v = self.version,
            ext = self.extension
        )
    }

    /// Deduplication key: `group:artifact[:classifier]` (no version).
    pub fn dedup_key(&self) -> String {
        match &self.classifier {
            Some(c) => format!("{}:{}:{c}", self.group, self.artifact),
            None => format!("{}:{}", self.group, self.artifact),
        }
    }
}

impl fmt::Display for MavenCoord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.group, self.artifact, self.version)?;
        if let Some(c) = &self.classifier {
            write!(f, ":{c}")?;
        }
        if self.extension != "jar" {
            write!(f, "@{}", self.extension)?;
        }
        Ok(())
    }
}

/// Maven path from `group:artifact:version[:classifier][@ext]`.
pub fn maven_path(name: &str) -> Result<String> {
    Ok(MavenCoord::parse(name)?.path())
}

/// A library ready for download/classpath on the current OS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedLibrary {
    /// Maven coordinate (with classifier, if any).
    pub name: String,
    /// Path relative to `<data>/libraries/`, with `/`.
    pub path: String,
    /// `None` when the metadata does not say where to download from (locally generated artifact).
    pub url: Option<String>,
    pub sha1: Option<String>,
    pub size: Option<u64>,
    /// Contains native libraries to extract into `natives/`.
    pub is_native: bool,
    /// Goes on the classpath (classic LWJGL 2 natives do not).
    pub on_classpath: bool,
    /// Prefixes to skip when extracting (e.g. `META-INF/`).
    pub extract_excludes: Vec<String>,
}

/// Resolves the libraries of an (already merged) version JSON for the given context:
/// applies rules, picks the OS natives, deduplicates by path (first occurrence wins)
/// and validates paths against path traversal.
pub fn resolve_libraries(version: &VersionJson, ctx: &RuleContext) -> Result<Vec<ResolvedLibrary>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for lib in &version.libraries {
        if !lib.is_allowed(ctx) {
            continue;
        }
        for resolved in resolve_library(lib, ctx)? {
            if seen.insert(resolved.path.clone()) {
                out.push(resolved);
            }
        }
    }
    Ok(out)
}

/// Resolves a single `libraries[]` entry (already allowed by its rules). Entries of the
/// [`crate::corrections`] table get their verified URL/SHA-1/size.
pub fn resolve_library(lib: &Library, ctx: &RuleContext) -> Result<Vec<ResolvedLibrary>> {
    let mut out = resolve_library_uncorrected(lib, ctx)?;
    let corrections = crate::corrections::library_corrections();
    for r in &mut out {
        corrections.apply(r);
    }
    Ok(out)
}

fn resolve_library_uncorrected(lib: &Library, ctx: &RuleContext) -> Result<Vec<ResolvedLibrary>> {
    let coord = MavenCoord::parse(&lib.name)?;
    let excludes = lib
        .extract
        .as_ref()
        .map(|e| e.exclude.clone())
        .unwrap_or_default();
    let mut out = Vec::new();

    if let Some(natives) = &lib.natives {
        // Classic format: the main artifact exists only if declared explicitly.
        if let Some(artifact) = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
            out.push(from_artifact(&coord, artifact, false, true, Vec::new())?);
        }
        let Some(os_key) = ctx.os.as_meta_str() else {
            return Ok(out);
        };
        let Some(classifier) = natives.get(os_key) else {
            return Ok(out);
        };
        let classifier = classifier.replace("${arch}", ctx.arch.bits());
        let native_coord = coord.with_classifier(&classifier);
        let declared = lib
            .downloads
            .as_ref()
            .and_then(|d| d.classifiers.as_ref())
            .and_then(|c| c.get(&classifier));
        let resolved = match declared {
            Some(artifact) => from_artifact(&native_coord, artifact, true, false, excludes)?,
            None if lib.downloads.is_some() => {
                // `downloads` present but without this classifier: no native for this OS/arch.
                tracing::debug!(lib = %lib.name, classifier, "native classifier missing; skipped");
                return Ok(out);
            }
            None => from_maven(&native_coord, lib, true, false, excludes)?,
        };
        out.push(resolved);
        return Ok(out);
    }

    // New format / regular libraries.
    let is_native = coord
        .classifier
        .as_deref()
        .is_some_and(|c| c.starts_with("natives-"));
    if is_native
        && let Some(arch) = coord
            .classifier
            .as_deref()
            .and_then(Arch::from_classifier_suffix)
        && arch != ctx.arch
    {
        // E.g. `natives-windows-x86` on Windows x86_64: Mojang's rules only filter by OS.
        return Ok(out);
    }
    let resolved = match lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
        Some(artifact) => from_artifact(&coord, artifact, is_native, true, excludes)?,
        None => from_maven(&coord, lib, is_native, true, excludes)?,
    };
    out.push(resolved);
    Ok(out)
}

fn checked_path(path: String) -> Result<String> {
    if is_safe_relative_path(&path) {
        Ok(path)
    } else {
        Err(MetaError::UnsafePath(path))
    }
}

fn non_empty(s: &str) -> Option<String> {
    (!s.trim().is_empty()).then(|| s.to_owned())
}

fn from_artifact(
    coord: &MavenCoord,
    artifact: &Artifact,
    is_native: bool,
    on_classpath: bool,
    extract_excludes: Vec<String>,
) -> Result<ResolvedLibrary> {
    let path = match artifact.path.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => p.to_owned(),
        None => coord.path(),
    };
    Ok(ResolvedLibrary {
        name: coord.to_string(),
        path: checked_path(path)?,
        url: non_empty(&artifact.url),
        sha1: artifact.sha1.clone(),
        size: artifact.size,
        is_native,
        on_classpath,
        extract_excludes,
    })
}

fn from_maven(
    coord: &MavenCoord,
    lib: &Library,
    is_native: bool,
    on_classpath: bool,
    extract_excludes: Vec<String>,
) -> Result<ResolvedLibrary> {
    let path = checked_path(coord.path())?;
    let base = lib
        .url
        .as_deref()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or(MOJANG_LIBRARIES);
    let url = format!("{}{path}", ensure_trailing_slash(base));
    // The library-level hash does not apply to the native jar derived from `natives`.
    let main = !(is_native && lib.natives.is_some());
    Ok(ResolvedLibrary {
        name: coord.to_string(),
        path,
        url: Some(url),
        sha1: if main { lib.sha1.clone() } else { None },
        size: if main { lib.size } else { None },
        is_native,
        on_classpath,
        extract_excludes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maven_paths() {
        assert_eq!(
            maven_path("org.ow2.asm:asm:9.7.1").unwrap(),
            "org/ow2/asm/asm/9.7.1/asm-9.7.1.jar"
        );
        assert_eq!(
            maven_path("org.lwjgl:lwjgl-glfw:3.3.3:natives-windows").unwrap(),
            "org/lwjgl/lwjgl-glfw/3.3.3/lwjgl-glfw-3.3.3-natives-windows.jar"
        );
        assert_eq!(
            maven_path("de.oceanlabs.mcp:mcp_config:1.20.1@zip").unwrap(),
            "de/oceanlabs/mcp/mcp_config/1.20.1/mcp_config-1.20.1.zip"
        );
        assert_eq!(
            maven_path("net.minecraftforge:forge:1.20.1-47.3.0:client@jar").unwrap(),
            "net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-client.jar"
        );
    }

    #[test]
    fn rejects_bad_names() {
        assert!(MavenCoord::parse("a:b").is_err());
        assert!(MavenCoord::parse("a:../b:1").is_err());
        assert!(MavenCoord::parse("a..b:c:1").is_err());
        assert!(MavenCoord::parse("a:b:1:c:d").is_err());
        assert!(MavenCoord::parse("a:b:..").is_err());
    }

    #[test]
    fn display_roundtrip() {
        for n in [
            "a.b:c:1",
            "a.b:c:1:natives-linux",
            "a.b:c:1@zip",
            "a.b:c:1:x@zip",
        ] {
            assert_eq!(MavenCoord::parse(n).unwrap().to_string(), n);
        }
    }
}
