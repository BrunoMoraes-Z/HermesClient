//! Drive letter mapping through `DefineDosDeviceW` (same mechanism as `subst`).
//!
//! Without `DDD_*` global flags and without admin rights the definition lives
//! in the caller's logon-session DOS device namespace, which is also the one an
//! AppContainer process created by us resolves `Z:` against (same logon LUID).

use std::path::Path;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Storage::FileSystem::{
    DDD_EXACT_MATCH_ON_REMOVE, DDD_NO_BROADCAST_SYSTEM, DDD_RAW_TARGET_PATH, DDD_REMOVE_DEFINITION, DefineDosDeviceW,
    GetLogicalDrives, QueryDosDeviceW,
};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW};

use super::util::{os_err, pcwstr, wide};
use crate::SandboxError;
use crate::vdrive::{CANDIDATE_LETTERS, DriveMapping, nt_target_for};

/// Current target of `X:` (first entry of the multi-string), if defined.
pub fn query(letter: char) -> Option<String> {
    let name = wide(format!("{letter}:")).ok()?;
    let mut buf = vec![0u16; 4096];
    // SAFETY: NUL-terminated name; the buffer length is passed by the wrapper.
    let n = unsafe { QueryDosDeviceW(pcwstr(&name), Some(&mut buf)) } as usize;
    if n == 0 {
        return None;
    }
    let first = buf[..n.min(buf.len())].split(|c| *c == 0).next().unwrap_or(&[]);
    Some(String::from_utf16_lossy(first))
}

/// A persistent (possibly disconnected) network drive is remembered in `HKCU\Network\<letter>`.
fn is_persistent_network_drive(letter: char) -> bool {
    let Ok(sub) = wide(format!("Network\\{letter}")) else { return false };
    let mut key = HKEY::default();
    // SAFETY: valid predefined key, NUL-terminated subkey, out pointer.
    let r = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, pcwstr(&sub), Some(0), KEY_READ, &mut key) };
    if r == ERROR_SUCCESS {
        // SAFETY: key opened above.
        unsafe {
            let _ = RegCloseKey(key);
        }
        true
    } else {
        false
    }
}

fn letter_in_use(letter: char, logical: u32) -> bool {
    let bit = (letter as u32).wrapping_sub('A' as u32);
    bit < 26 && logical & (1 << bit) != 0 || query(letter).is_some() || is_persistent_network_drive(letter)
}

fn define(letter: char, host_root: &Path) -> Result<(), SandboxError> {
    let name = wide(format!("{letter}:"))?;
    let target = wide(host_root)?;
    // SAFETY: NUL-terminated strings.
    unsafe { DefineDosDeviceW(DDD_NO_BROADCAST_SYSTEM, pcwstr(&name), pcwstr(&target)) }
        .map_err(|e| os_err("DefineDosDeviceW", e))
}

fn remove(letter: char, nt_target: &str) -> Result<(), SandboxError> {
    let name = wide(format!("{letter}:"))?;
    let target = wide(nt_target)?;
    // SAFETY: NUL-terminated strings; removes only the exact definition we created.
    unsafe {
        DefineDosDeviceW(
            DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE | DDD_RAW_TARGET_PATH | DDD_NO_BROADCAST_SYSTEM,
            pcwstr(&name),
            pcwstr(&target),
        )
    }
    .map_err(|e| os_err("DefineDosDeviceW(remove)", e))
}

fn same_target(a: &str, b: &str) -> bool {
    a.trim_end_matches('\\').to_lowercase() == b.trim_end_matches('\\').to_lowercase()
}

/// Maps `host` (already canonical) to a drive letter. Reuses an existing
/// mapping to the same folder (stale one from a previous run). `reserved`:
/// letters of the other roots this process maps (never touched).
pub fn map(host: &Path, reserved: &[char]) -> Result<Option<DriveMapping>, SandboxError> {
    let target = nt_target_for(&host.to_string_lossy());
    for &l in CANDIDATE_LETTERS.iter().filter(|l| !reserved.contains(l)) {
        if query(l).is_some_and(|t| same_target(&t, &target)) {
            tracing::debug!(letter = %l, "reusing existing virtual drive mapping");
            return Ok(Some(DriveMapping::new(l, host)));
        }
    }
    // SAFETY: no arguments.
    let logical = unsafe { GetLogicalDrives() };
    for &l in CANDIDATE_LETTERS.iter().filter(|l| !reserved.contains(l)) {
        if letter_in_use(l, logical) {
            continue;
        }
        if let Err(e) = define(l, host) {
            tracing::debug!(letter = %l, error = %e, "could not define drive letter; trying the next one");
            continue;
        }
        // Another process may have raced us for the same letter: verify.
        match query(l) {
            Some(t) if same_target(&t, &target) => return Ok(Some(DriveMapping::new(l, host))),
            _ => {
                let _ = remove(l, &target);
            }
        }
    }
    Err(SandboxError::Unsupported("no free drive letter for the virtual drive".into()))
}

pub fn unmap(m: &DriveMapping) -> Result<(), SandboxError> {
    remove(m.letter, &m.nt_target())
}

/// Removes every mapping (any letter) whose target is `host`.
pub fn remove_all_for(host: &Path) -> Result<Vec<char>, SandboxError> {
    let target = nt_target_for(&host.to_string_lossy());
    let mut removed = Vec::new();
    for l in 'D'..='Z' {
        // A letter can stack several definitions; pop ours until it is gone.
        for _ in 0..8 {
            match query(l) {
                Some(t) if same_target(&t, &target) => {
                    remove(l, &t)?;
                    if !removed.contains(&l) {
                        removed.push(l);
                    }
                }
                _ => break,
            }
        }
    }
    Ok(removed)
}
