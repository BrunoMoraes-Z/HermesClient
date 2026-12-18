//! Mouse capture for the AppContainer: `WINSTA_WRITEATTRIBUTES` on the interactive window station.
//!
//! `ClipCursor` and `SetCursorPos` require the caller to hold `WINSTA_WRITEATTRIBUTES` on its
//! window station. `WinSta0`'s DACL grants it to the logon SID only, so inside an AppContainer
//! both calls fail with `ERROR_ACCESS_DENIED` (measured: `tests/cursor_clip.rs`; no
//! `JOB_OBJECT_UILIMIT_*` flag is involved). GLFW (LWJGL 3) confines the captured cursor to the
//! window with `ClipCursor` and re-centres it with `SetCursorPos`; LWJGL 2 does the same, so in
//! the sandbox the hidden cursor left the game window and clicks went to other windows.
//!
//! **The ACE names a capability, never the container.** Any ACE for an AppContainer SID
//! (`S-1-15-2-*`) on `WinSta0` breaks every Chromium-based app started while it is there (Edge,
//! VS Code and other Electron apps): their GPU process dies at start-up (`0xE0000008`) until the
//! browser gives up ("GPU process isn't usable") and exits with `0x80000003`. Measured on
//! Windows 11 26200 with Edge: the same happens with a made-up container SID, at the front or the
//! end of the DACL, with or without `NO_PROPAGATE_INHERIT`; an ACE for a capability SID
//! (`S-1-15-3-*`) or a user SID changes nothing. Version 1.1.0 granted the container SID, so
//! while a game ran other apps closed right after opening.
//!
//! An AppContainer access check is satisfied by an ACE for the package SID *or* for any enabled
//! capability SID of the token. So [`allow_cursor`] grants exactly `WINSTA_WRITEATTRIBUTES` to the
//! Hermes-only capability [`CURSOR_CAPABILITY`] (its SID derived from the name), and `spawn`
//! puts that capability in the game's token. The access is evaluated when the process connects
//! to the window station, so the ACE is only needed while a game starts; every running game holds
//! a [`CursorGrant`] and the last one dropped removes the ACE. What else that right covers stays
//! closed: `SystemParametersInfo(SPI_SET*)` is blocked by `JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS`,
//! display changes by `JOB_OBJECT_UILIMIT_DISPLAYSETTINGS` (Strict), and the clipboard by its own
//! UI limits. The window station is recreated at every logon, so a grant left behind by a
//! crashed launcher never outlives the session (and the capability ACE is harmless meanwhile).
//!
//! [`remove_container_grants`] removes ACEs that 1.1.0 left for container SIDs (a crashed
//! launcher, or a game still running across an update).
//!
//! `SetCursorPos` is additionally refused (no error code) while a window of a higher integrity
//! level has the focus (UIPI); the game only re-centres the cursor while its own window has it.

use std::sync::Mutex;

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, WIN32_ERROR};
use windows::Win32::Security::Authorization::{
    ACCESS_MODE, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetSecurityInfo, NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS,
    SE_WINDOW_OBJECT, SetEntriesInAclW, SetSecurityInfo, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows::Win32::Security::{ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID};
use windows::Win32::System::StationsAndDesktops::{
    CloseWindowStation, GetProcessWindowStation, GetUserObjectInformationW, HWINSTA, OpenWindowStationW, UOI_NAME,
};
use windows::core::{PCWSTR, PWSTR};

use super::util::{LocalMem, LocalSid, os_err};
use crate::SandboxError;

/// `WINSTA_WRITEATTRIBUTES` (winuser.h).
pub const WINSTA_WRITEATTRIBUTES: u32 = 0x0010;
const READ_CONTROL: u32 = 0x0002_0000;
const WRITE_DAC: u32 = 0x0004_0000;

/// Custom capability (SID derived with `DeriveCapabilitySidsFromName`) that only Hermes game
/// tokens carry; the window station grants it `WINSTA_WRITEATTRIBUTES` while a game runs.
pub const CURSOR_CAPABILITY: &str = "hermesClientCursorCapture";

/// Number of live [`CursorGrant`]s of this process. The ACE is shared by every game, so it is
/// removed only when the last one is dropped; the lock also serialises the DACL edits.
static HOLDERS: Mutex<usize> = Mutex::new(0);

fn win32(op: &'static str, e: WIN32_ERROR) -> Result<(), SandboxError> {
    if e == ERROR_SUCCESS { Ok(()) } else { Err(os_err(op, windows::core::Error::from(e.to_hresult()))) }
}

/// SID of [`CURSOR_CAPABILITY`].
pub fn cursor_capability_sid() -> Result<LocalSid, SandboxError> {
    super::appcontainer::derive_capability_sid(CURSOR_CAPABILITY)
}

/// Window station handle opened by name (closed on drop).
struct Station(HWINSTA);

impl Drop for Station {
    fn drop(&mut self) {
        // SAFETY: handle opened by `OpenWindowStationW`, closed once.
        let _ = unsafe { CloseWindowStation(self.0) };
    }
}

/// Name of this process' window station (`WinSta0` on an interactive desktop).
fn station_name() -> Result<Vec<u16>, SandboxError> {
    // SAFETY: the returned handle is owned by the system and must not be closed.
    let ws = unsafe { GetProcessWindowStation() }.map_err(|e| os_err("GetProcessWindowStation", e))?;
    let mut buf = [0u16; 256];
    let mut needed = 0u32;
    // SAFETY: `buf` is writable for its byte length; the name is NUL-terminated.
    unsafe {
        GetUserObjectInformationW(
            HANDLE(ws.0),
            UOI_NAME,
            Some(buf.as_mut_ptr().cast()),
            std::mem::size_of_val(&buf) as u32,
            Some(&mut needed),
        )
    }
    .map_err(|e| os_err("GetUserObjectInformationW(UOI_NAME)", e))?;
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let mut name = buf[..len].to_vec();
    name.push(0);
    Ok(name)
}

/// One game's share of the capability ACE added by [`allow_cursor`]; the last one dropped
/// removes the ACE.
#[derive(Debug)]
pub struct CursorGrant {
    _private: (),
}

impl Drop for CursorGrant {
    fn drop(&mut self) {
        let mut holders = HOLDERS.lock().unwrap_or_else(|e| e.into_inner());
        *holders = holders.saturating_sub(1);
        if *holders > 0 {
            return;
        }
        let revoked = cursor_capability_sid().and_then(|sid| edit(&[sid.0], REVOKE_ACCESS, 0));
        if let Err(e) = revoked {
            tracing::warn!(error = %e, "could not remove the cursor grant from the window station");
        }
    }
}

/// Grants the [`CURSOR_CAPABILITY`] capability `WINSTA_WRITEATTRIBUTES` on this process' window
/// station (see the module docs), so a sandboxed game whose token carries the capability can
/// confine (`ClipCursor`) and move (`SetCursorPos`) the mouse cursor. Keep the grant until the
/// game process ends.
pub fn allow_cursor() -> Result<CursorGrant, SandboxError> {
    let mut holders = HOLDERS.lock().unwrap_or_else(|e| e.into_inner());
    let sid = cursor_capability_sid()?;
    let added = edit(&[sid.0], GRANT_ACCESS, WINSTA_WRITEATTRIBUTES)?;
    *holders += 1;
    tracing::debug!(added, "window station lets the cursor capability capture the cursor");
    Ok(CursorGrant { _private: () })
}

/// Removes every ACE of the AppContainer SIDs `sids` from the window station (see the module
/// docs: such an ACE breaks Chromium-based apps). Returns whether the DACL was changed.
pub fn remove_container_grants(sids: &[PSID]) -> Result<bool, SandboxError> {
    let _lock = HOLDERS.lock().unwrap_or_else(|e| e.into_inner());
    edit(sids, REVOKE_ACCESS, 0)
}

/// Grants `access` to each of `sids` (`GRANT_ACCESS`, skipped when already allowed) or removes
/// every ACE of `sids` (`REVOKE_ACCESS`, skipped when none has one). Returns whether the DACL was
/// changed.
fn edit(sids: &[PSID], mode: ACCESS_MODE, access: u32) -> Result<bool, SandboxError> {
    if sids.is_empty() {
        return Ok(false);
    }
    let name = station_name()?;
    // SAFETY: NUL-terminated name; the handle is closed by `Station`.
    let ws = unsafe { OpenWindowStationW(PCWSTR(name.as_ptr()), false, READ_CONTROL | WRITE_DAC) }
        .map_err(|e| os_err("OpenWindowStationW", e))?;
    let ws = Station(ws);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: valid handle; `sd` freed by LocalMem, `dacl` points into it.
    let r = unsafe {
        GetSecurityInfo(
            HANDLE(ws.0.0),
            SE_WINDOW_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut dacl),
            None,
            Some(&mut sd),
        )
    };
    let _sd = LocalMem(sd.0);
    win32("GetSecurityInfo(window station)", r)?;
    if dacl.is_null() {
        return Ok(false);
    }
    let pending: Vec<PSID> = sids
        .iter()
        .copied()
        .filter(|&sid| {
            if mode == GRANT_ACCESS {
                !super::acl::dacl_covers(dacl, &[sid], access, false)
            } else {
                super::acl::dacl_names(dacl, sid)
            }
        })
        .collect();
    if pending.is_empty() {
        return Ok(false);
    }
    let entries: Vec<EXPLICIT_ACCESS_W> = pending
        .iter()
        .map(|sid| EXPLICIT_ACCESS_W {
            grfAccessPermissions: access,
            grfAccessMode: mode,
            grfInheritance: NO_INHERITANCE,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: PWSTR(sid.0.cast()),
            },
        })
        .collect();
    let mut new_acl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `dacl` is valid while `_sd` lives; the SIDs outlive the call; `new_acl` freed by LocalMem.
    let r = unsafe { SetEntriesInAclW(Some(&entries), Some(dacl), &mut new_acl) };
    let _new = LocalMem(new_acl.cast());
    win32("SetEntriesInAclW(window station)", r)?;
    // SAFETY: valid handle opened with WRITE_DAC; valid ACL.
    let r = unsafe {
        SetSecurityInfo(HANDLE(ws.0.0), SE_WINDOW_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(new_acl), None)
    };
    win32("SetSecurityInfo(window station)", r)?;
    Ok(true)
}
