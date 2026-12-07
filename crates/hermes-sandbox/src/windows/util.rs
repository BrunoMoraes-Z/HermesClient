//! Win32 helpers: wide strings, error conversion and memory owners.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSidToSidW};
use windows::Win32::Security::{FreeSid, PSID};
use windows::core::{PCWSTR, PWSTR};

use crate::SandboxError;

/// NUL-terminated string for PCWSTR. Rejects interior NULs.
pub fn wide(s: impl AsRef<OsStr>) -> Result<Vec<u16>, SandboxError> {
    let mut v: Vec<u16> = s.as_ref().encode_wide().collect();
    if v.contains(&0) {
        return Err(SandboxError::InvalidPlan("string contains NUL".into()));
    }
    v.push(0);
    Ok(v)
}

pub fn pcwstr(v: &[u16]) -> PCWSTR {
    PCWSTR(v.as_ptr())
}

pub fn os_err(op: &'static str, e: windows::core::Error) -> SandboxError {
    SandboxError::Os { op, code: e.code().0 as u32, message: e.message() }
}


/// Wraps a freshly created, not-yet-owned HANDLE in an `OwnedHandle`.
///
/// # Safety
/// `h` must be a valid handle with no other owner.
pub unsafe fn owned(h: HANDLE) -> OwnedHandle {
    // SAFETY: guaranteed by the caller.
    unsafe { OwnedHandle::from_raw_handle(h.0) }
}

pub fn raw(h: &OwnedHandle) -> HANDLE {
    use std::os::windows::io::AsRawHandle;
    HANDLE(h.as_raw_handle())
}

/// SID allocated with `LocalAlloc` (e.g. `ConvertStringSidToSidW`).
pub struct LocalSid(pub PSID);

impl LocalSid {
    pub fn from_string(sddl: &str) -> Result<Self, SandboxError> {
        let w = wide(sddl)?;
        let mut sid = PSID::default();
        // SAFETY: `w` is NUL-terminated; `sid` receives LocalAlloc memory freed on Drop.
        unsafe { ConvertStringSidToSidW(pcwstr(&w), &mut sid) }.map_err(|e| os_err("ConvertStringSidToSidW", e))?;
        Ok(Self(sid))
    }
}

impl Drop for LocalSid {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: memory allocated with LocalAlloc by the API.
            unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
        }
    }
}

/// SID allocated by `CreateAppContainerProfile`/`DeriveAppContainerSidFromAppContainerName`
/// (freed with `FreeSid`, as documented).
pub struct FreeSidGuard(pub PSID);

impl Drop for FreeSidGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: SID returned by the AppContainer APIs.
            unsafe { FreeSid(self.0) };
        }
    }
}

/// Generic LocalAlloc memory (security descriptors, ACLs).
pub struct LocalMem(pub *mut core::ffi::c_void);

impl Drop for LocalMem {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: pointer returned by an API documented to be freed with LocalFree.
            unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }
}

pub fn sid_to_string(sid: PSID) -> Result<String, SandboxError> {
    let mut out = PWSTR::null();
    // SAFETY: `sid` is valid; `out` receives LocalAlloc memory freed below.
    unsafe { ConvertSidToStringSidW(sid, &mut out) }.map_err(|e| os_err("ConvertSidToStringSidW", e))?;
    let _guard = LocalMem(out.0.cast());
    // SAFETY: NUL-terminated string returned by the API.
    unsafe { out.to_string() }.map_err(|e| SandboxError::InvalidPlan(format!("non-UTF-16 SID: {e}")))
}
