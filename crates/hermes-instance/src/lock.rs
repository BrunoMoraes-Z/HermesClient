//! Per-instance lock (`<instance>/.lock`).
//!
//! Whoever launches the game (`hermes-launch`) acquires [`InstanceLock`] and holds it until the
//! process exits. Write operations (`servers.dat`, `options.txt`, deletion…) check
//! [`is_running`] and refuse with [`InstanceError::Running`]. Content (mods, packs) stays editable:
//! files the game holds open fail with [`InstanceError::InUse`] instead.
//!
//! Uses the OS advisory lock (`File::try_lock`: `LockFileEx` on Windows, `flock` on Unix), so an
//! "orphan" lock left by a crashed launcher is released by the OS automatically.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::{InstanceError, Result, io_err};

pub const LOCK_FILE: &str = ".lock";

/// Exclusive lock guard. Released on `Drop`.
#[derive(Debug)]
pub struct InstanceLock {
    file: File,
    path: PathBuf,
}

impl InstanceLock {
    /// Tries to acquire the lock; fails with [`InstanceError::Running`] if someone else holds it.
    pub fn acquire(instance_dir: &Path) -> Result<Self> {
        let path = instance_dir.join(LOCK_FILE);
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(io_err(&path))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(InstanceError::Running),
            Err(std::fs::TryLockError::Error(e)) => return Err(io_err(&path)(e)),
        }
        // Informational: holder PID (the real lock is the OS one).
        let _ = file.set_len(0);
        let _ = write!(file, "{}", std::process::id());
        Ok(Self { file, path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// `true` if anyone (this or another process) holds the instance lock.
pub fn is_running(instance_dir: &Path) -> bool {
    let path = instance_dir.join(LOCK_FILE);
    let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
        return false;
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(std::fs::TryLockError::Error(_)) => false,
    }
}

/// [`InstanceError::Running`] if the instance is running.
pub fn ensure_not_running(instance_dir: &Path) -> Result<()> {
    if is_running(instance_dir) { Err(InstanceError::Running) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_blocks_second_holder() {
        let d = tempfile::tempdir().unwrap();
        assert!(!is_running(d.path()));
        let g = InstanceLock::acquire(d.path()).unwrap();
        assert!(is_running(d.path()));
        assert!(matches!(InstanceLock::acquire(d.path()), Err(InstanceError::Running)));
        drop(g);
        assert!(!is_running(d.path()));
        let _g2 = InstanceLock::acquire(d.path()).unwrap();
    }
}
