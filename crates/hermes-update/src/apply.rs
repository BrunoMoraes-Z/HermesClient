//! Applying a staged update: hand over to the silent installer, or swap the portable executable
//! (with rollback). The caller exits right after a successful [`apply`].

use std::io::Read as _;
use std::path::{Path, PathBuf};

use semver::Version;

use crate::{MAX_ASSET_SIZE, PackageKind, Result, StagedUpdate, UpdateError};

/// File next to the executable that marks a portable copy: updates swap the executable in place.
/// (Data lives next to the executable for every install kind, `hermes_store::location`; the
/// marker only matters to `hermes-store` for the legacy portable layout.)
pub const PORTABLE_MARKER: &str = "portable.txt";
/// File the Windows installer puts next to the executable.
pub const INSTALLER_MARKER: &str = "uninstall.exe";
/// Suffix of the previous executable kept until the new version starts (`hermes.exe.old`).
pub const OLD_EXE_SUFFIX: &str = ".old";
const NEW_EXE_SUFFIX: &str = ".new";

/// How the running copy was installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallKind {
    /// Installed by the Windows installer (updated by running the new installer silently).
    Installer { exe: PathBuf },
    /// Portable copy (`portable.txt` next to the executable): the executable is swapped in place.
    Portable { exe: PathBuf },
    /// Development build or unknown layout: updates are checked but not applied.
    Unmanaged,
}

impl InstallKind {
    /// Package flavour this installation can apply.
    pub fn package_kind(&self) -> Option<PackageKind> {
        match self {
            InstallKind::Installer { .. } => Some(PackageKind::Installer),
            InstallKind::Portable { .. } => Some(PackageKind::Portable),
            InstallKind::Unmanaged => None,
        }
    }
}

/// Detects the installation type of the executable at `exe`.
pub fn detect_install_kind(exe: &Path) -> InstallKind {
    let Some(dir) = exe.parent() else {
        return InstallKind::Unmanaged;
    };
    if dir.join(PORTABLE_MARKER).is_file() {
        InstallKind::Portable { exe: exe.to_owned() }
    } else if dir.join(INSTALLER_MARKER).is_file() {
        InstallKind::Installer { exe: exe.to_owned() }
    } else {
        InstallKind::Unmanaged
    }
}

fn with_suffix(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    exe.with_file_name(name)
}

/// Applies `staged` to the running installation. On success a new process (installer or new
/// executable) has been started and the caller must exit promptly. Blocking.
pub fn apply(staged: &StagedUpdate, install: &InstallKind, current: &Version) -> Result<()> {
    let offered = staged.version().ok_or(UpdateError::Integrity)?;
    if offered <= *current {
        return Err(UpdateError::Downgrade { current: current.to_string(), offered: offered.to_string() });
    }
    staged.verify()?;
    match (install, staged.kind) {
        (InstallKind::Unmanaged, _) => Err(UpdateError::NotManaged),
        (InstallKind::Installer { .. }, PackageKind::Installer) => run_installer(&staged.file),
        (InstallKind::Portable { exe }, PackageKind::Portable) => {
            apply_portable(&staged.file, exe, |exe| spawn_detached(exe, &[]))
        }
        _ => Err(UpdateError::NoPackage),
    }
}

/// Starts the installer silently; it waits for this process to exit, replaces the files (keeping
/// the previous executable until the copy succeeds) and relaunches the launcher.
#[cfg(windows)]
fn run_installer(installer: &Path) -> Result<()> {
    spawn_detached(installer, &["/S", "/RELAUNCH"])
}

#[cfg(not(windows))]
fn run_installer(_installer: &Path) -> Result<()> {
    Err(UpdateError::Unsupported)
}

fn spawn_detached(program: &Path, args: &[&str]) -> Result<()> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    if let Some(dir) = program.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    cmd.spawn().map(drop).map_err(|e| UpdateError::io(program, e))
}

/// Portable update: extracts the new executable next to the running one, swaps them and starts
/// it through `relaunch`. Any failure restores the previous executable.
pub(crate) fn apply_portable(zip: &Path, exe: &Path, relaunch: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let name =
        exe.file_name().and_then(|n| n.to_str()).ok_or_else(|| UpdateError::BadPackage("executable name".into()))?;
    let new = with_suffix(exe, NEW_EXE_SUFFIX);
    extract_file(zip, name, &new)?;
    if let Err(e) = swap_executable(exe, &new) {
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    if let Err(e) = relaunch(exe) {
        rollback(exe);
        return Err(e);
    }
    Ok(())
}

/// Replaces `exe` with `new_exe` (same directory). The previous executable is kept as
/// `<exe>.old` until [`finish_previous_update`]; on failure `exe` is restored. Windows allows
/// renaming a running executable, which is what makes this work without a helper process.
pub fn swap_executable(exe: &Path, new_exe: &Path) -> Result<()> {
    let old = with_suffix(exe, OLD_EXE_SUFFIX);
    match std::fs::remove_file(&old) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(UpdateError::io(&old, e)),
    }
    std::fs::rename(exe, &old).map_err(|e| UpdateError::io(exe, e))?;
    if let Err(e) = std::fs::rename(new_exe, exe) {
        if let Err(re) = std::fs::rename(&old, exe) {
            tracing::error!("rollback failed: could not restore {}: {re}", exe.display());
        }
        return Err(UpdateError::io(exe, e));
    }
    Ok(())
}

/// Puts `<exe>.old` back in place of `exe`.
fn rollback(exe: &Path) {
    let old = with_suffix(exe, OLD_EXE_SUFFIX);
    let failed = with_suffix(exe, ".failed");
    let _ = std::fs::rename(exe, &failed);
    match std::fs::rename(&old, exe) {
        Ok(()) => {
            let _ = std::fs::remove_file(&failed);
        }
        Err(e) => {
            // Keep whatever we have runnable.
            let _ = std::fs::rename(&failed, exe);
            tracing::error!("rollback failed: could not restore {}: {e}", exe.display());
        }
    }
}

/// Removes leftovers of a previous update (`<exe>.old`, `<exe>.new`). Call it from a background
/// thread at startup: it retries for a few seconds while the previous process exits.
/// Returns `true` when an old executable was removed.
pub fn finish_previous_update(exe: &Path) -> bool {
    let _ = std::fs::remove_file(with_suffix(exe, NEW_EXE_SUFFIX));
    let old = with_suffix(exe, OLD_EXE_SUFFIX);
    if !old.exists() {
        return false;
    }
    for _ in 0..40 {
        match std::fs::remove_file(&old) {
            Ok(()) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(250)),
        }
    }
    tracing::warn!("could not remove {}", old.display());
    false
}

/// Extracts the root entry `name` of `zip` to `dest`. Every other entry is ignored, so path
/// traversal (`../`) or absolute entry names can never write outside `dest`.
fn extract_file(zip: &Path, name: &str, dest: &Path) -> Result<()> {
    let bad = |m: &str| UpdateError::BadPackage(m.to_owned());
    let file = std::fs::File::open(zip).map_err(|e| UpdateError::io(zip, e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| UpdateError::BadPackage(e.to_string()))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| UpdateError::BadPackage(e.to_string()))?;
        let is_target = entry.is_file() && entry.enclosed_name().is_some_and(|p| p == Path::new(name));
        if !is_target {
            continue;
        }
        if entry.size() == 0 || entry.size() > MAX_ASSET_SIZE {
            return Err(bad("executable size out of range"));
        }
        let expected = entry.size();
        let mut out = std::fs::File::create(dest).map_err(|e| UpdateError::io(dest, e))?;
        let copied =
            std::io::copy(&mut (&mut entry).take(expected + 1), &mut out).map_err(|e| UpdateError::io(dest, e))?;
        out.sync_all().map_err(|e| UpdateError::io(dest, e))?;
        drop(out);
        if copied != expected {
            let _ = std::fs::remove_file(dest);
            return Err(bad("executable size mismatch"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| UpdateError::io(dest, e))?;
        }
        return Ok(());
    }
    Err(bad("the package does not contain the executable"))
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let f = std::fs::File::create(path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            z.start_file(*name, opts).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        std::fs::create_dir_all(&app).unwrap();
        let exe = app.join("hermes.exe");
        std::fs::write(&exe, b"old binary").unwrap();
        let zip = dir.path().join("pkg.zip");
        write_zip(
            &zip,
            &[
                ("../evil.exe", b"evil"),
                ("sub/hermes.exe", b"nested"),
                ("hermes.exe", b"new binary"),
                ("portable.txt", b""),
            ],
        );
        (dir, exe, zip)
    }

    #[test]
    fn detects_install_kind_from_markers() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("hermes.exe");
        assert_eq!(detect_install_kind(&exe), InstallKind::Unmanaged);
        std::fs::write(dir.path().join(INSTALLER_MARKER), b"").unwrap();
        assert_eq!(detect_install_kind(&exe), InstallKind::Installer { exe: exe.clone() });
        std::fs::write(dir.path().join(PORTABLE_MARKER), b"").unwrap();
        assert_eq!(detect_install_kind(&exe), InstallKind::Portable { exe: exe.clone() });
    }

    #[test]
    fn portable_swap_keeps_old_until_finished_and_ignores_zip_slip() {
        let (dir, exe, zip) = setup();
        let mut launched = None;
        apply_portable(&zip, &exe, |p| {
            launched = Some(p.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(launched.as_deref(), Some(exe.as_path()));
        assert_eq!(std::fs::read(&exe).unwrap(), b"new binary");
        assert_eq!(std::fs::read(with_suffix(&exe, OLD_EXE_SUFFIX)).unwrap(), b"old binary");
        assert!(!dir.path().join("evil.exe").exists());
        assert!(finish_previous_update(&exe));
        assert!(!with_suffix(&exe, OLD_EXE_SUFFIX).exists());
        assert!(!finish_previous_update(&exe));
    }

    #[test]
    fn portable_update_never_touches_the_data_folders() {
        let (dir, exe, zip) = setup();
        let app = exe.parent().unwrap();
        for d in ["data", "config", "cache"] {
            std::fs::create_dir_all(app.join(d).join("sub")).unwrap();
            std::fs::write(app.join(d).join("sub").join("file.txt"), d).unwrap();
        }
        std::fs::write(app.join("hermes.toml"), "location = \"exe-dir\"\n").unwrap();
        apply_portable(&zip, &exe, |_| Ok(())).unwrap();
        finish_previous_update(&exe);
        for d in ["data", "config", "cache"] {
            assert_eq!(std::fs::read_to_string(app.join(d).join("sub").join("file.txt")).unwrap(), d);
        }
        assert!(app.join("hermes.toml").is_file());
        drop(dir);
    }

    #[test]
    fn relaunch_failure_rolls_back() {
        let (_dir, exe, zip) = setup();
        let err = apply_portable(&zip, &exe, |p| Err(UpdateError::io(p, std::io::Error::other("boom")))).unwrap_err();
        assert!(matches!(err, UpdateError::Io { .. }));
        assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");
        assert!(!with_suffix(&exe, OLD_EXE_SUFFIX).exists());
    }

    #[test]
    fn package_without_executable_changes_nothing() {
        let (dir, exe, _) = setup();
        let zip = dir.path().join("empty.zip");
        write_zip(&zip, &[("readme.txt", b"hi")]);
        assert!(matches!(apply_portable(&zip, &exe, |_| Ok(())), Err(UpdateError::BadPackage(_))));
        assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");
    }

    #[test]
    fn apply_refuses_downgrade_tampering_and_unmanaged() {
        let (dir, exe, zip) = setup();
        let bytes = std::fs::read(&zip).unwrap();
        let sha = {
            use sha2::Digest as _;
            hex::encode(sha2::Sha256::digest(&bytes))
        };
        let staged = StagedUpdate {
            version: "1.0.0".into(),
            kind: PackageKind::Portable,
            file: zip.clone(),
            size: bytes.len() as u64,
            sha256: sha,
            notes: String::new(),
            notes_url: None,
        };
        let install = InstallKind::Portable { exe: exe.clone() };
        assert!(matches!(apply(&staged, &install, &Version::new(1, 0, 0)), Err(UpdateError::Downgrade { .. })));
        assert!(matches!(
            apply(&staged, &InstallKind::Unmanaged, &Version::new(0, 1, 0)),
            Err(UpdateError::NotManaged)
        ));
        let installer = InstallKind::Installer { exe: exe.clone() };
        assert!(matches!(apply(&staged, &installer, &Version::new(0, 1, 0)), Err(UpdateError::NoPackage)));
        std::fs::write(&zip, b"tampered").unwrap();
        assert!(matches!(apply(&staged, &install, &Version::new(0, 1, 0)), Err(UpdateError::Integrity)));
        assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");
        drop(dir);
    }
}
