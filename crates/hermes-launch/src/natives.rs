//! Native library extraction into `<instance>/natives` (docs/01 §6.4).
//!
//! The folder is recreated on every launch. Only native library files
//! (`.dll`, `.so`, `.dylib`, `.jnilib`) are written, **flattened** to their file
//! name, so zip-slip is impossible by construction; `extract.exclude` prefixes
//! are honoured. Both formats are handled: classic LWJGL 2 classifier jars and
//! new-format `natives-*` libraries (which also stay on the classpath).
//!
//! Why pre-extract even for LWJGL 3 (which can extract itself): inside the
//! AppContainer every file the game writes gets the Low integrity label, and
//! the `IMAGE_LOAD_NO_LOW_LABEL` mitigation refuses to load such DLLs. Files
//! written here by the launcher (Medium) load fine, and LWJGL skips extraction
//! when an identical file already exists. For the same reason JNA's
//! `jnidispatch` is pre-extracted and exposed through `jna.boot.library.path`.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use hermes_meta::ResolvedLibrary;

use crate::error::{LaunchError, Result, io_err};

const MAX_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
const NATIVE_EXTENSIONS: &[&str] = &["dll", "so", "dylib", "jnilib"];

/// What was extracted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NativesReport {
    pub files: Vec<String>,
    /// `jnidispatch` from the JNA jar was extracted into the root.
    pub jna_dispatch: bool,
}

fn is_native_file(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| NATIVE_EXTENSIONS.iter().any(|n| e.eq_ignore_ascii_case(n)))
}

/// JNA resource folder for the current platform (`com/sun/jna/<this>/`).
fn jna_platform_dir() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "win32-x86-64",
        ("windows", "x86") => "win32-x86",
        ("windows", "aarch64") => "win32-aarch64",
        _ => return None,
    })
}

/// Recreates `natives_root` (and `subdirs`, relative), and extracts every
/// native library of `libs` into the root and each subdir in `targets`
/// (relative paths; empty = root only).
pub fn extract_natives(
    libs: &[ResolvedLibrary],
    libraries_dir: &Path,
    natives_root: &Path,
    targets: &[PathBuf],
    subdirs: &[PathBuf],
) -> Result<NativesReport> {
    if natives_root.exists() {
        std::fs::remove_dir_all(natives_root).map_err(io_err(natives_root))?;
    }
    std::fs::create_dir_all(natives_root).map_err(io_err(natives_root))?;
    let mut dirs: Vec<PathBuf> = vec![natives_root.to_path_buf()];
    for t in targets.iter().chain(subdirs) {
        let d = natives_root.join(t);
        if !d.starts_with(natives_root) {
            continue;
        }
        std::fs::create_dir_all(&d).map_err(io_err(&d))?;
        if targets.contains(t) && !dirs.contains(&d) {
            dirs.push(d);
        }
    }

    let mut report = NativesReport::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut total = 0u64;
    for lib in libs.iter().filter(|l| l.is_native) {
        let jar = libraries_dir.join(&lib.path);
        extract_jar(&jar, &lib.extract_excludes, &dirs, &mut seen, &mut total, &mut report.files, |name| {
            is_native_file(name)
        })?;
    }
    // JNA dispatch library (see module docs).
    if let Some(platform) = jna_platform_dir()
        && let Some(jna) = libs.iter().find(|l| l.name.starts_with("net.java.dev.jna:jna:"))
    {
        let jar = libraries_dir.join(&jna.path);
        let prefix = format!("com/sun/jna/{platform}/");
        let before = report.files.len();
        extract_jar(
            &jar,
            &[],
            std::slice::from_ref(&natives_root.to_path_buf()),
            &mut seen,
            &mut total,
            &mut report.files,
            |name| name.starts_with(&prefix) && is_native_file(name),
        )?;
        report.jna_dispatch = report.files.len() > before;
    }
    Ok(report)
}

fn extract_jar(
    jar: &Path,
    excludes: &[String],
    dirs: &[PathBuf],
    seen: &mut HashSet<String>,
    total: &mut u64,
    files: &mut Vec<String>,
    wanted: impl Fn(&str) -> bool,
) -> Result<()> {
    let bad = |detail: String| LaunchError::Natives { path: jar.to_path_buf(), detail };
    let file = std::fs::File::open(jar).map_err(io_err(jar))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| bad(e.to_string()))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| bad(e.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().replace('\\', "/");
        if excludes.iter().any(|x| name.starts_with(x.as_str())) || !wanted(&name) {
            continue;
        }
        // Flatten: only the final component is used (no traversal possible).
        let Some(file_name) = name.rsplit('/').next().filter(|n| !n.is_empty() && *n != "." && *n != "..") else {
            continue;
        };
        if !seen.insert(file_name.to_ascii_lowercase()) {
            continue;
        }
        if entry.size() > MAX_ENTRY_BYTES {
            return Err(bad(format!("{name} is too large")));
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        (&mut entry).take(MAX_ENTRY_BYTES + 1).read_to_end(&mut bytes).map_err(io_err(jar))?;
        if bytes.len() as u64 > MAX_ENTRY_BYTES {
            return Err(bad(format!("{name} is too large")));
        }
        *total += bytes.len() as u64;
        if *total > MAX_TOTAL_BYTES {
            return Err(bad("natives exceed the size limit".into()));
        }
        for d in dirs {
            let dest = d.join(file_name);
            std::fs::write(&dest, &bytes).map_err(io_err(&dest))?;
        }
        files.push(file_name.to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn jar(path: &Path, entries: &[(&str, &[u8])]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let f = std::fs::File::create(path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        for (n, b) in entries {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap();
    }

    fn lib(name: &str, path: &str, on_classpath: bool, excludes: &[&str]) -> ResolvedLibrary {
        ResolvedLibrary {
            name: name.into(),
            path: path.into(),
            url: None,
            sha1: None,
            size: None,
            is_native: !name.starts_with("net.java.dev.jna:jna:"),
            on_classpath,
            extract_excludes: excludes.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn extracts_flattened_natives_only_and_honours_excludes() {
        let d = tempfile::tempdir().unwrap();
        let libs_dir = d.path().join("libraries");
        jar(
            &libs_dir.join("lwjgl-platform.jar"),
            &[("lwjgl64.dll", b"a"), ("META-INF/evil.dll", b"x"), ("README.txt", b"r"), ("../../escape.dll", b"e")],
        );
        jar(
            &libs_dir.join("glfw.jar"),
            &[("windows/x64/org/lwjgl/glfw/glfw.dll", b"g"), ("org/lwjgl/glfw/GLFW.class", b"c")],
        );
        let libs = vec![
            lib("org.lwjgl.lwjgl:lwjgl-platform:2.9.4:natives-windows", "lwjgl-platform.jar", false, &["META-INF/"]),
            lib("org.lwjgl:lwjgl-glfw:3.3.3:natives-windows", "glfw.jar", true, &[]),
        ];
        let natives = d.path().join("inst").join("natives");
        std::fs::create_dir_all(&natives).unwrap();
        std::fs::write(natives.join("stale.dll"), b"old").unwrap();
        let r =
            extract_natives(&libs, &libs_dir, &natives, &[PathBuf::from("lwjgl")], &[PathBuf::from("jna")]).unwrap();
        assert!(!natives.join("stale.dll").exists(), "folder is recreated");
        assert_eq!(std::fs::read(natives.join("lwjgl64.dll")).unwrap(), b"a");
        assert_eq!(std::fs::read(natives.join("glfw.dll")).unwrap(), b"g");
        assert_eq!(std::fs::read(natives.join("lwjgl").join("glfw.dll")).unwrap(), b"g");
        assert!(natives.join("jna").is_dir());
        assert!(!natives.join("evil.dll").exists());
        assert!(!natives.join("README.txt").exists());
        // `../../escape.dll` is flattened to `escape.dll` inside the folder.
        assert!(natives.join("escape.dll").exists());
        assert!(!d.path().join("escape.dll").exists());
        assert_eq!(r.files.len(), 3);
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn extracts_jna_dispatch() {
        let d = tempfile::tempdir().unwrap();
        let libs_dir = d.path().join("libraries");
        jar(
            &libs_dir.join("jna.jar"),
            &[("com/sun/jna/win32-x86-64/jnidispatch.dll", b"j"), ("com/sun/jna/linux-x86-64/libjnidispatch.so", b"l")],
        );
        let natives = d.path().join("natives");
        let r =
            extract_natives(&[lib("net.java.dev.jna:jna:5.14.0", "jna.jar", true, &[])], &libs_dir, &natives, &[], &[])
                .unwrap();
        assert!(r.jna_dispatch);
        assert!(natives.join("jnidispatch.dll").exists());
        assert!(!natives.join("libjnidispatch.so").exists());
    }
}
