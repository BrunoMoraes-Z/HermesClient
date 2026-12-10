//! Writability shim for sandboxed games (`java-shim/`, our own Java code).
//!
//! Inside the AppContainer the JDK's `checkAccess(WRITE)` (so `Files.isWritable()`)
//! answers `false` for folders and files the game can write: its `AccessCheck` ignores
//! the integrity label and the Low-IL token fails the default Medium no-write-up rule.
//! `jdk.zipfs` then opens new jars read-only and Fabric/Quilt fail to remap the game
//! jar. The shim is a default `FileSystemProvider` that delegates everything to the
//! platform provider and, only when the platform denies `WRITE`, tests a real open
//! (existing file, no truncation) or create+delete (directory).
//!
//! Installed with `-Xbootclasspath/a:<jar>` and
//! `-Djava.nio.file.spi.DefaultFileSystemProvider=<class>` (the system property is read
//! by `java.nio.file.FileSystems` since Java 7; validated on Java 8, 17, 21 and 25). The
//! boot class path keeps it off the game's class path (Fabric/Forge class loaders never
//! see it). The jar is committed next to its source and rebuilt reproducibly by
//! `java-shim/build.ps1`; its SHA-256 is pinned here and checked for both the embedded
//! bytes and the copy on disk before every launch.
//!
//! The same jar carries the link broker's Java agent (`hermesclient.broker`, see
//! [`crate::broker`]), installed with [`broker_jvm_args`].

use std::path::{Path, PathBuf};

use hermes_sandbox::DriveMapping;
use hermes_store::DataDirs;
use sha2::{Digest, Sha256};

use crate::error::{LaunchError, Result, io_err};

/// The jar built by `java-shim/build.ps1` (JDK 17 javac, `--release 8`).
pub const SHIM_JAR: &[u8] = include_bytes!("../java-shim/hermes-nio-shim.jar");
/// SHA-256 of [`SHIM_JAR`] (printed by `build.ps1`).
pub const SHIM_SHA256: &str = "fade0ee4f24c9879c6482f7a4abade39d2d42379cb0fbc34582c9ab873a330b5";
/// Provider class passed to `java.nio.file.spi.DefaultFileSystemProvider`.
pub const SHIM_PROVIDER_CLASS: &str = "hermesclient.nio.WritableAccessProvider";
/// The link broker's agent class (`Premain-Class` of the jar's manifest).
pub const BROKER_AGENT_CLASS: &str = "hermesclient.broker.Agent";
/// System property listing the virtual drives (`Z=C:\data|Y=C:\jdk`); the shim keeps
/// `toRealPath()` results on them (`java-shim/src/hermesclient/nio/DriveMap.java`).
pub const SHIM_DRIVES_PROPERTY: &str = "hermesclient.nio.drives";

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Where the jar lives: under `libraries/` (already read-only for the game), in a
/// folder named after its hash so different launcher versions never collide.
pub fn shim_jar_path(dirs: &DataDirs) -> PathBuf {
    dirs.libraries().join("hermesclient").join("hermes-nio-shim").join(&SHIM_SHA256[..16]).join("hermes-nio-shim.jar")
}

/// Writes the jar if it is missing or does not match [`SHIM_SHA256`], and verifies it.
pub fn ensure_shim_jar(dirs: &DataDirs) -> Result<PathBuf> {
    let invalid = |path: &Path, what: &str| LaunchError::Io {
        path: path.to_path_buf(),
        source: std::io::Error::new(std::io::ErrorKind::InvalidData, format!("writability shim: {what}")),
    };
    let path = shim_jar_path(dirs);
    if sha256_hex(SHIM_JAR) != SHIM_SHA256 {
        // Build invariant (checked by a unit test); never launch with unknown bytes.
        return Err(invalid(&path, "embedded jar does not match its pinned SHA-256"));
    }
    let on_disk = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io_err(&path)(e)),
    };
    if on_disk.as_deref().is_some_and(|b| sha256_hex(b) == SHIM_SHA256) {
        return Ok(path);
    }
    if on_disk.is_some() {
        tracing::warn!(path = %path.display(), "writability shim jar on disk does not match its hash; rewriting");
    }
    hermes_store::write_atomic(&path, SHIM_JAR)?;
    let written = std::fs::read(&path).map_err(io_err(&path))?;
    if sha256_hex(&written) != SHIM_SHA256 {
        return Err(invalid(&path, "jar on disk does not match its pinned SHA-256 after writing"));
    }
    Ok(path)
}

/// JVM arguments that install the shim from `jar` (as the game sees it, e.g. `Z:\...`) and tell
/// it which host folders the virtual `drives` expose.
///
/// The JDK returns a *host* path from `toRealPath()` when a component is a reparse point (a
/// junction, a cloud placeholder), and the application class loader resolves every class path
/// entry that way at startup; resolving that host path again needs list rights on the user
/// profile, which the AppContainer lacks (Fabric: `AccessDeniedException` in
/// `LibClassifier`). The shim translates such paths back to the drive.
pub fn shim_jvm_args(jar: &Path, drives: &[DriveMapping]) -> Vec<String> {
    let mut args = vec![
        format!("-Xbootclasspath/a:{}", jar.display()),
        format!("-Djava.nio.file.spi.DefaultFileSystemProvider={SHIM_PROVIDER_CLASS}"),
    ];
    let spec: Vec<String> = drives.iter().map(|d| format!("{}={}", d.letter, d.host_root.display())).collect();
    if !spec.is_empty() {
        args.push(format!("-D{SHIM_DRIVES_PROPERTY}={}", spec.join("|")));
    }
    args
}

/// JVM arguments that install the link broker's agent from `jar` (as the game sees it). The
/// agent's hooks are called from JDK classes, so the jar must be on the boot class path:
/// `with_boot_path` adds it when [`shim_jvm_args`] did not.
pub fn broker_jvm_args(jar: &Path, with_boot_path: bool) -> Vec<String> {
    let mut args = Vec::new();
    if with_boot_path {
        args.push(format!("-Xbootclasspath/a:{}", jar.display()));
    }
    args.push(format!("-javaagent:{}", jar.display()));
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_jar_matches_pinned_hash() {
        assert_eq!(sha256_hex(SHIM_JAR), SHIM_SHA256, "rebuild with java-shim/build.ps1 and update SHIM_SHA256");
        // A zip with our provider class.
        assert_eq!(&SHIM_JAR[..4], b"PK\x03\x04");
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(SHIM_JAR)).unwrap();
        for class in [SHIM_PROVIDER_CLASS, BROKER_AGENT_CLASS, "hermesclient.broker.Hook"] {
            assert!(zip.by_name(&format!("{}.class", class.replace('.', "/"))).is_ok(), "{class}");
        }
        // The agent's manifest.
        let mut manifest = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("META-INF/MANIFEST.MF").unwrap(), &mut manifest).unwrap();
        assert!(manifest.contains(&format!("Premain-Class: {BROKER_AGENT_CLASS}")), "{manifest}");
        assert!(manifest.contains("Can-Retransform-Classes: true"), "{manifest}");
    }

    #[test]
    fn broker_args_load_the_agent_from_the_boot_class_path() {
        let jar = Path::new(r"Z:\libraries\shim.jar");
        assert_eq!(broker_jvm_args(jar, false), [r"-javaagent:Z:\libraries\shim.jar"]);
        assert_eq!(
            broker_jvm_args(jar, true),
            [r"-Xbootclasspath/a:Z:\libraries\shim.jar", r"-javaagent:Z:\libraries\shim.jar"]
        );
    }

    #[test]
    fn jar_is_written_verified_and_repaired() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = DataDirs::at(tmp.path().to_path_buf());
        let path = ensure_shim_jar(&dirs).unwrap();
        assert!(path.starts_with(dirs.libraries()));
        assert_eq!(std::fs::read(&path).unwrap(), SHIM_JAR);
        // Tampered copy → rewritten.
        std::fs::write(&path, b"not the shim").unwrap();
        assert_eq!(ensure_shim_jar(&dirs).unwrap(), path);
        assert_eq!(std::fs::read(&path).unwrap(), SHIM_JAR);
    }

    #[test]
    fn jvm_args_install_the_provider() {
        let jar = Path::new(r"Z:\libraries\hermesclient\hermes-nio-shim.jar");
        let args = shim_jvm_args(jar, &[]);
        assert_eq!(
            args,
            [
                r"-Xbootclasspath/a:Z:\libraries\hermesclient\hermes-nio-shim.jar",
                "-Djava.nio.file.spi.DefaultFileSystemProvider=hermesclient.nio.WritableAccessProvider",
            ]
        );
        let drives = [
            DriveMapping::new('Z', r"C:\Users\Me\Desktop\Hermes\data"),
            DriveMapping::new('Y', r"C:\Program Files\Java\jdk-25\"),
        ];
        let args = shim_jvm_args(jar, &drives);
        assert_eq!(
            args[2],
            r"-Dhermesclient.nio.drives=Z=C:\Users\Me\Desktop\Hermes\data|Y=C:\Program Files\Java\jdk-25"
        );
    }
}
