//! AppContainer loopback exemption ("servers on this PC").
//!
//! An AppContainer process cannot reach any address of its own machine (`127.0.0.1`, `::1`,
//! the PC's LAN addresses, Hyper-V/WSL/Docker virtual adapters) unless its container SID is in
//! the firewall's loopback exemption list, the list `CheckNetIsolation LoopbackExempt` edits.
//! `NetworkIsolationSetAppContainerConfig` **replaces** the whole list, so every change is a
//! read-modify-write that keeps the other entries (other apps' exemptions) untouched.
//!
//! Measured on Windows 11 26200 from a Medium-IL (non-elevated) process: adding and removing
//! the exemption of the user's own AppContainer profile works without elevation
//! (`tests/server_io.rs`).

use windows::Win32::NetworkManagement::WindowsFirewall::{
    NetworkIsolationGetAppContainerConfig, NetworkIsolationSetAppContainerConfig,
};
use windows::Win32::Security::Isolation::DeriveAppContainerSidFromAppContainerName;
use windows::Win32::Security::{EqualSid, SID_AND_ATTRIBUTES};
use windows::Win32::System::Memory::{GetProcessHeap, HeapFree};

use super::util::{FreeSidGuard, os_err, pcwstr, wide};
use crate::SandboxError;

/// The exemption list as returned by `NetworkIsolationGetAppContainerConfig`; every SID and the
/// array itself live on the process heap (the documented `FreeAppContainerConfig` sample frees
/// them with `HeapFree(GetProcessHeap())`).
struct ExemptList {
    ptr: *mut SID_AND_ATTRIBUTES,
    len: u32,
}

impl ExemptList {
    fn read() -> Result<Self, SandboxError> {
        let mut len = 0u32;
        let mut ptr: *mut SID_AND_ATTRIBUTES = std::ptr::null_mut();
        // SAFETY: out-pointers are local; the API allocates the array (freed in Drop).
        let rc = unsafe { NetworkIsolationGetAppContainerConfig(&mut len, &mut ptr) };
        let list = Self { ptr, len };
        if rc != 0 {
            return Err(win32("NetworkIsolationGetAppContainerConfig", rc));
        }
        Ok(list)
    }

    fn entries(&self) -> &[SID_AND_ATTRIBUTES] {
        if self.ptr.is_null() {
            return &[];
        }
        // SAFETY: on success the API returned `len` valid entries.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len as usize) }
    }

    fn contains(&self, sid: &FreeSidGuard) -> bool {
        // SAFETY: both SIDs are valid for the duration of the call.
        self.entries().iter().any(|e| !e.Sid.is_invalid() && unsafe { EqualSid(e.Sid, sid.0) }.is_ok())
    }
}

impl Drop for ExemptList {
    fn drop(&mut self) {
        if self.ptr.is_null() {
            return;
        }
        // SAFETY: memory allocated by NetworkIsolationGetAppContainerConfig on the process heap.
        unsafe {
            let Ok(heap) = GetProcessHeap() else { return };
            for e in self.entries() {
                if !e.Sid.is_invalid() {
                    let _ = HeapFree(heap, Default::default(), Some(e.Sid.0));
                }
            }
            let _ = HeapFree(heap, Default::default(), Some(self.ptr.cast()));
        }
    }
}

fn win32(op: &'static str, rc: u32) -> SandboxError {
    let message = windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(rc)).message();
    SandboxError::Os { op, code: rc, message }
}

/// SID of the container `name`. Pure derivation: works whether or not the profile exists.
fn container_sid(name: &str) -> Result<FreeSidGuard, SandboxError> {
    let wname = wide(name)?;
    // SAFETY: NUL-terminated name; the SID is freed by the guard.
    unsafe { DeriveAppContainerSidFromAppContainerName(pcwstr(&wname)) }
        .map(FreeSidGuard)
        .map_err(|e| os_err("DeriveAppContainerSidFromAppContainerName", e))
}

/// Whether the container `name` is loopback-exempt.
pub fn is_exempt(name: &str) -> Result<bool, SandboxError> {
    let sid = container_sid(name)?;
    Ok(ExemptList::read()?.contains(&sid))
}

/// Adds (`exempt`) or removes the container `name` from the loopback exemption list, keeping
/// every other entry. Returns whether the list changed (no write when it already matches).
pub fn set_exempt(name: &str, exempt: bool) -> Result<bool, SandboxError> {
    let sid = container_sid(name)?;
    let list = ExemptList::read()?;
    if list.contains(&sid) == exempt {
        return Ok(false);
    }
    // The entries borrow SIDs owned by `list` and `sid`, both alive until the call returns.
    let mut entries: Vec<SID_AND_ATTRIBUTES> = list
        .entries()
        .iter()
        // SAFETY: valid SIDs (see `contains`).
        .filter(|e| !e.Sid.is_invalid() && unsafe { EqualSid(e.Sid, sid.0) }.is_err())
        .map(|e| SID_AND_ATTRIBUTES { Sid: e.Sid, Attributes: 0 })
        .collect();
    if exempt {
        entries.push(SID_AND_ATTRIBUTES { Sid: sid.0, Attributes: 0 });
    }
    // SAFETY: every SID in `entries` is valid (see above).
    let rc = unsafe { NetworkIsolationSetAppContainerConfig(&entries) };
    if rc != 0 {
        return Err(win32("NetworkIsolationSetAppContainerConfig", rc));
    }
    Ok(true)
}
