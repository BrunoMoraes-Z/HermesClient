//! Drive letter mapping through `DefineDosDeviceW` (same mechanism as `subst`).
//!
//! Without `DDD_*` global flags and without admin rights the definition lives
//! in the caller's logon-session DOS device namespace, which is also the one an
//! AppContainer process created by us resolves `Z:` against (same logon LUID).
//!
//! ## Ownership across processes
//!
//! A DOS device definition belongs to the logon session, not to the process
//! that created it, so two Hermes processes (the app and a test, or two app
//! instances) using the same data root share one mapping. Each process that
//! uses a mapping holds a **lease**: a named event object
//! `Local\HermesClient.vdrive.<logon LUID>.<letter>.<hash of the NT target>`.
//! A kernel object lives exactly as long as some process holds a handle to it,
//! and Windows closes every handle of a process when it exits or crashes, so:
//!
//! - a mapping is removed (last guard of a process, or `cleanup_stale`) only
//!   when no *other* process holds its lease;
//! - a crashed process can never leave a lease behind, and PID reuse is
//!   irrelevant (nothing is keyed by PID).
//!
//! Map/lease/unlease/unmap/cleanup steps are serialized across processes with a
//! named mutex `Local\HermesClient.vdrive-lock.<logon LUID>` (an abandoned
//! mutex, left by a crashed holder, is simply taken over). The game process
//! itself needs no lease: it is in a kill-on-close Job Object owned by the
//! launcher, so it never outlives the launcher's lease.
//!
//! ## Letting the AppContainer resolve the drive ([`allow_query`])
//!
//! `GetVolumeInformationW("Z:\\")` on a drive defined this way only succeeds
//! when the caller may query the DOS device symbolic link (`QueryDosDeviceW`),
//! which the link's default DACL denies to AppContainers: inside the sandbox it
//! failed with `ERROR_DIR_NOT_ROOT` ("The directory is not a subdirectory of the
//! root directory"). Since JDK 21.0.2/22, `java.io.File.createTempFile` calls it
//! for the target folder's root (`WinNTFileSystem.getNameMax`), so every
//! `File.createTempFile` on the drive failed, e.g. JNA's native extraction
//! (SDL, hidapi). Spawning grants the container SID `SYMBOLIC_LINK_QUERY` on the
//! link object; it reveals only the drive's target path.

use std::os::windows::io::OwnedHandle;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE, LUID, NTSTATUS, UNICODE_STRING, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, GetSecurityInfo, NO_MULTIPLE_TRUSTEE, SE_KERNEL_OBJECT, SetEntriesInAclW,
    SetSecurityInfo, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetTokenInformation, NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY,
    TOKEN_STATISTICS, TokenStatistics,
};
use windows::Win32::Storage::FileSystem::{
    DDD_EXACT_MATCH_ON_REMOVE, DDD_NO_BROADCAST_SYSTEM, DDD_RAW_TARGET_PATH, DDD_REMOVE_DEFINITION, DefineDosDeviceW,
    GetLogicalDrives, QueryDosDeviceW,
};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentProcess, OpenEventW, OpenProcessToken, ReleaseMutex,
    SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};
use windows::core::PWSTR;

use super::util::{LocalMem, os_err, owned, pcwstr, raw, wide};
use crate::SandboxError;
use crate::cmdline::fnv1a64;
use crate::vdrive::{CANDIDATE_LETTERS, DriveMapping, nt_target_for};

/// How long to wait for another Hermes process to finish its (millisecond-long)
/// map/unmap critical section.
const LOCK_TIMEOUT: Duration = Duration::from_secs(30);

/// Authentication id (logon LUID) of this process' token: the DOS device
/// namespace is per logon session, so leases are too. 0 if it cannot be read.
fn logon_luid() -> u64 {
    static LUID_CACHE: OnceLock<u64> = OnceLock::new();
    *LUID_CACHE.get_or_init(|| {
        let mut token = HANDLE::default();
        // SAFETY: pseudo handle of the current process; out pointer.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
            return 0;
        }
        // SAFETY: freshly opened token, owned from here on.
        let token = unsafe { owned(token) };
        let mut stats = TOKEN_STATISTICS::default();
        let mut len = 0u32;
        // SAFETY: the buffer is a TOKEN_STATISTICS of the size passed.
        let r = unsafe {
            GetTokenInformation(
                raw(&token),
                TokenStatistics,
                Some((&mut stats as *mut TOKEN_STATISTICS).cast()),
                std::mem::size_of::<TOKEN_STATISTICS>() as u32,
                &mut len,
            )
        };
        if r.is_err() {
            return 0;
        }
        let LUID { LowPart, HighPart } = stats.AuthenticationId;
        (u64::from(HighPart as u32) << 32) | u64::from(LowPart)
    })
}

/// Name of the lease object of `letter` → `nt_target` (case-insensitive target).
pub(crate) fn lease_name(letter: char, nt_target: &str) -> String {
    let norm = nt_target.trim_end_matches('\\').to_lowercase();
    format!(
        "Local\\HermesClient.vdrive.{:016x}.{}.{:016x}",
        logon_luid(),
        letter.to_ascii_uppercase(),
        fnv1a64(norm.as_bytes())
    )
}

/// This process' claim on a mapping (see the module docs). Dropping it closes
/// the handle; the object disappears when the last holder closes it.
#[derive(Debug)]
pub struct Lease(#[allow(dead_code, reason = "held only for its lifetime")] OwnedHandle);

fn create_lease(name: &str) -> Result<Lease, SandboxError> {
    let w = wide(name)?;
    // Manual-reset, non-signaled; never signaled: only its existence matters.
    // SAFETY: NUL-terminated name; default security (only this user can open it).
    let h = unsafe { CreateEventW(None, true, false, pcwstr(&w)) }.map_err(|e| os_err("CreateEventW", e))?;
    // SAFETY: fresh handle.
    Ok(Lease(unsafe { owned(h) }))
}

fn lease_exists(name: &str) -> bool {
    let Ok(w) = wide(name) else { return false };
    // SAFETY: NUL-terminated name.
    match unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, pcwstr(&w)) } {
        Ok(h) => {
            // SAFETY: fresh handle, closed right away.
            drop(unsafe { owned(h) });
            true
        }
        // Exists but belongs to someone we cannot open (another user): keep it.
        Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
    }
}

/// Takes this process' lease on `m`.
pub fn lease(m: &DriveMapping) -> Result<Lease, SandboxError> {
    create_lease(&lease_name(m.letter, &m.nt_target()))
}

/// Does any process (other than through a lease this process already dropped)
/// hold a lease on `letter` → `nt_target`?
pub fn leased(letter: char, nt_target: &str) -> bool {
    lease_exists(&lease_name(letter, nt_target))
}

/// Cross-process lock of the virtual drive bookkeeping (named mutex).
pub struct Lock(OwnedHandle);

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: the mutex is owned by this thread (acquired in `lock`).
        let _ = unsafe { ReleaseMutex(raw(&self.0)) };
    }
}

fn lock_named(name: &str, timeout: Duration) -> Result<Lock, SandboxError> {
    let w = wide(name)?;
    // SAFETY: NUL-terminated name; not initially owned.
    let h = unsafe { CreateMutexW(None, false, pcwstr(&w)) }.map_err(|e| os_err("CreateMutexW", e))?;
    // SAFETY: fresh handle.
    let h = unsafe { owned(h) };
    let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: valid mutex handle.
    let w = unsafe { WaitForSingleObject(raw(&h), ms) };
    if w == WAIT_OBJECT_0 {
        Ok(Lock(h))
    } else if w == WAIT_ABANDONED {
        // The previous holder died inside the critical section. The protected
        // state is kernel-side (DOS devices + leases), which stays consistent.
        tracing::debug!("virtual drive lock was abandoned by a crashed process; taking it over");
        Ok(Lock(h))
    } else {
        Err(SandboxError::Os {
            op: "WaitForSingleObject(virtual drive lock)",
            code: w.0,
            message: "timed out waiting for another Hermes process".into(),
        })
    }
}

/// Takes the cross-process lock (see the module docs).
pub fn lock() -> Result<Lock, SandboxError> {
    lock_named(&format!("Local\\HermesClient.vdrive-lock.{:016x}", logon_luid()), LOCK_TIMEOUT)
}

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

/// `SYMBOLIC_LINK_QUERY` (winnt.h).
const SYMBOLIC_LINK_QUERY: u32 = 0x0001;
const READ_CONTROL: u32 = 0x0002_0000;
const WRITE_DAC: u32 = 0x0004_0000;
const OBJ_CASE_INSENSITIVE: u32 = 0x0000_0040;

/// `OBJECT_ATTRIBUTES` (ntdef.h), declared here to avoid pulling in the WDK bindings for one call.
#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: HANDLE,
    object_name: *const UNICODE_STRING,
    attributes: u32,
    security_descriptor: *const core::ffi::c_void,
    security_quality_of_service: *const core::ffi::c_void,
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtOpenSymbolicLinkObject(
        link: *mut HANDLE,
        desired_access: u32,
        attributes: *const ObjectAttributes,
    ) -> NTSTATUS;
}

/// Opens the DOS device link `\??\X:` of this logon session.
fn open_link(letter: char, access: u32) -> Result<std::os::windows::io::OwnedHandle, SandboxError> {
    let mut name: Vec<u16> = format!(r"\??\{}:", letter.to_ascii_uppercase()).encode_utf16().collect();
    let bytes = u16::try_from(name.len() * 2).map_err(|_| SandboxError::InvalidPlan("device name too long".into()))?;
    let us = UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: PWSTR(name.as_mut_ptr()) };
    let oa = ObjectAttributes {
        length: std::mem::size_of::<ObjectAttributes>() as u32,
        root_directory: HANDLE::default(),
        object_name: &us,
        attributes: OBJ_CASE_INSENSITIVE,
        security_descriptor: std::ptr::null(),
        security_quality_of_service: std::ptr::null(),
    };
    let mut h = HANDLE::default();
    // SAFETY: `oa` and the name it points to outlive the call; out pointer.
    let st = unsafe { NtOpenSymbolicLinkObject(&mut h, access, &oa) };
    if st.is_err() {
        return Err(SandboxError::Os {
            op: "NtOpenSymbolicLinkObject",
            code: st.0 as u32,
            message: format!("{letter}:"),
        });
    }
    // SAFETY: fresh handle.
    Ok(unsafe { owned(h) })
}

fn win32(op: &'static str, e: windows::Win32::Foundation::WIN32_ERROR) -> Result<(), SandboxError> {
    if e == ERROR_SUCCESS { Ok(()) } else { Err(os_err(op, windows::core::Error::from(e.to_hresult()))) }
}

/// Grants `sid` `SYMBOLIC_LINK_QUERY` on the DOS device link of `letter` (see the module docs),
/// so the AppContainer can resolve the drive (`GetVolumeInformationW`). Idempotent; returns
/// whether the DACL was changed. The grant disappears with the mapping.
pub fn allow_query(letter: char, sid: PSID) -> Result<bool, SandboxError> {
    let link = open_link(letter, READ_CONTROL | WRITE_DAC)?;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: valid handle; `sd` freed by LocalMem, `dacl` points into it.
    let r = unsafe {
        GetSecurityInfo(
            raw(&link),
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut dacl),
            None,
            Some(&mut sd),
        )
    };
    let _sd = LocalMem(sd.0);
    win32("GetSecurityInfo(DOS device link)", r)?;
    if dacl.is_null() || super::acl::dacl_covers(dacl, &[sid], SYMBOLIC_LINK_QUERY, false) {
        return Ok(false);
    }
    let ea = EXPLICIT_ACCESS_W {
        grfAccessPermissions: SYMBOLIC_LINK_QUERY,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: PWSTR(sid.0.cast()),
        },
    };
    let mut new_acl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `dacl` is valid while `_sd` lives; `new_acl` freed by LocalMem.
    let r = unsafe { SetEntriesInAclW(Some(&[ea]), Some(dacl), &mut new_acl) };
    let _new = LocalMem(new_acl.cast());
    win32("SetEntriesInAclW(DOS device link)", r)?;
    // SAFETY: valid handle opened with WRITE_DAC; valid ACL.
    let r = unsafe {
        SetSecurityInfo(raw(&link), SE_KERNEL_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(new_acl), None)
    };
    win32("SetSecurityInfo(DOS device link)", r)?;
    Ok(true)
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
    // An adopted mapping may spell the same folder differently (8.3 short names, a junction):
    // remove the definition exactly as it is registered.
    let registered = query(letter).filter(|t| same_target(t, nt_target));
    let name = wide(format!("{letter}:"))?;
    let target = wide(registered.as_deref().unwrap_or(nt_target))?;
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

/// Whether two DOS device targets (`\??\C:\...`) name the same folder. Compared as text first;
/// otherwise both are canonicalized, because a mapping made by another tool (or another
/// process) may spell the folder with 8.3 short names (`C:\Users\RUNNER~1\...`).
fn same_target(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim_end_matches('\\').to_lowercase();
    if norm(a) == norm(b) {
        return true;
    }
    let canon = |s: &str| {
        let path = s.strip_prefix(r"\??\").unwrap_or(s);
        std::fs::canonicalize(path).ok().map(|p| p.to_string_lossy().trim_end_matches('\\').to_lowercase())
    };
    match (canon(a), canon(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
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

/// Removes every mapping (any letter) whose target is `host` and that no live
/// process holds a lease on. Call with [`lock`] held.
pub fn remove_all_for(host: &Path) -> Result<Vec<char>, SandboxError> {
    let target = nt_target_for(&host.to_string_lossy());
    let mut removed = Vec::new();
    for l in 'D'..='Z' {
        if query(l).is_some_and(|t| same_target(&t, &target)) && leased(l, &target) {
            tracing::debug!(letter = %l, "virtual drive is in use by another Hermes process; kept");
            continue;
        }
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

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsRawHandle;
    use std::process::{Child, Command, Stdio};

    use windows::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};

    use super::*;

    fn unique(tag: &str) -> String {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        format!(r"\??\C:\hermes-lease-test\{tag}-{}-{nanos}", std::process::id())
    }

    /// A process that just waits (stdin piped, never written).
    fn waiting_child() -> Child {
        Command::new("cmd.exe")
            .args(["/d", "/q", "/c", "pause"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    /// Hands a copy of `lease`'s handle to `child` (as if it had taken the lease itself).
    fn give_to(lease: &Lease, child: &Child) {
        let mut out = HANDLE::default();
        // SAFETY: valid handles; the duplicate lives in (and dies with) the child.
        unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                raw(&lease.0),
                HANDLE(child.as_raw_handle()),
                &mut out,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
        }
        .unwrap();
    }

    #[test]
    fn lease_names_are_per_letter_and_case_insensitive_target() {
        let a = lease_name('z', r"\??\C:\Data\Hermes\");
        assert_eq!(a, lease_name('Z', r"\??\c:\data\hermes"));
        assert_ne!(a, lease_name('Y', r"\??\C:\Data\Hermes"));
        assert_ne!(a, lease_name('Z', r"\??\C:\Data\Other"));
        assert!(a.starts_with(r"Local\HermesClient.vdrive."));
    }

    #[test]
    fn owner_alive_keeps_the_lease_and_owner_gone_releases_it() {
        let target = unique("alive");
        assert!(!leased('Q', &target));
        let lease = create_lease(&lease_name('Q', &target)).unwrap();
        assert!(leased('Q', &target), "owner alive → in use");
        assert!(!leased('P', &target), "other letter");
        drop(lease);
        assert!(!leased('Q', &target), "owner gone → free");
    }

    #[test]
    fn lease_dies_with_a_crashed_owner_process_and_is_not_inherited_by_pid_reuse() {
        let target = unique("crash");
        let lease = create_lease(&lease_name('R', &target)).unwrap();
        let mut child = waiting_child();
        give_to(&lease, &child);
        drop(lease);
        assert!(leased('R', &target), "the child process still owns it");
        // Crash: terminated without any cleanup of its own.
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!leased('R', &target), "a dead owner leaves nothing behind");
        // Ownership is a kernel handle, not a PID: new processes (whatever PID they
        // get, including a reused one) own nothing.
        let mut others: Vec<Child> = (0..3).map(|_| waiting_child()).collect();
        assert!(!leased('R', &target));
        for c in &mut others {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    #[test]
    fn lock_is_exclusive_and_taken_over_when_abandoned() {
        let name = format!(r"Local\HermesClient.vdrive-lock-test.{}", unique("lock").replace(['\\', ':', '?'], "_"));
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let n = name.clone();
        let t = std::thread::spawn(move || {
            let l = lock_named(&n, Duration::from_secs(5)).unwrap();
            held_tx.send(()).unwrap();
            go_rx.recv().unwrap();
            // The owning thread ends without releasing: the mutex is abandoned.
            std::mem::forget(l);
        });
        held_rx.recv().unwrap();
        assert!(lock_named(&name, Duration::from_millis(50)).is_err(), "held by another thread");
        go_tx.send(()).unwrap();
        t.join().unwrap();
        let l = lock_named(&name, Duration::from_secs(5)).expect("abandoned lock is taken over");
        drop(l);
        drop(lock_named(&name, Duration::from_secs(5)).unwrap());
    }

    /// Removes a test definition even when an assertion fails.
    struct Defined(char, String);

    impl Drop for Defined {
        fn drop(&mut self) {
            while query(self.0).is_some_and(|t| same_target(&t, &self.1)) {
                if remove(self.0, &self.1).is_err() {
                    break;
                }
            }
        }
    }

    #[test]
    fn cleanup_keeps_a_drive_used_by_a_live_process_and_removes_it_after_it_dies() {
        let dir = tempfile::tempdir().unwrap();
        let host = std::path::PathBuf::from(crate::vdrive::normalize_host_root(
            &std::fs::canonicalize(dir.path()).unwrap().to_string_lossy(),
        ));
        let target = nt_target_for(&host.to_string_lossy());
        // SAFETY: no arguments.
        let logical = unsafe { GetLogicalDrives() };
        let letter = ('M'..='W').rev().find(|&l| !letter_in_use(l, logical)).expect("free letter");
        define(letter, &host).unwrap();
        let _cleanup = Defined(letter, target.clone());
        assert!(query(letter).is_some_and(|t| same_target(&t, &target)));

        // Another (live) process uses it.
        let lease = lease(&DriveMapping::new(letter, &host)).unwrap();
        let mut child = waiting_child();
        give_to(&lease, &child);
        drop(lease);
        let removed = {
            let _l = lock().unwrap();
            remove_all_for(&host).unwrap()
        };
        assert!(removed.is_empty(), "owner alive → kept");
        assert!(query(letter).is_some_and(|t| same_target(&t, &target)));

        // It crashes: the mapping is now stale and is removed.
        child.kill().unwrap();
        child.wait().unwrap();
        let removed = {
            let _l = lock().unwrap();
            remove_all_for(&host).unwrap()
        };
        assert_eq!(removed, vec![letter], "owner dead → removed");
        assert!(query(letter).is_none_or(|t| !same_target(&t, &target)));
    }
}
