//! Mouse capture for the AppContainer: `WINSTA_WRITEATTRIBUTES` on the interactive window station.
//!
//! `ClipCursor` and `SetCursorPos` require the caller to hold `WINSTA_WRITEATTRIBUTES` on its
//! window station. `WinSta0`'s DACL grants it to the logon SID only, so inside an AppContainer
//! both calls fail with `ERROR_ACCESS_DENIED` (measured: `tests/cursor_clip.rs`; no
//! `JOB_OBJECT_UILIMIT_*` flag is involved). GLFW (LWJGL 3) confines the captured cursor to the
//! window with `ClipCursor` and re-centres it with `SetCursorPos`; LWJGL 2 does the same, so in
//! the sandbox the hidden cursor left the game window and clicks went to other windows.
//!
//! [`allow_cursor`] adds one ACE for the container SID with exactly `WINSTA_WRITEATTRIBUTES`
//! before the process starts: the access is evaluated when the process connects to the window
//! station, so the returned [`CursorGrant`] removes the ACE again when the process ends (held by
//! `ProcessInner`) without affecting the running process. What else that right covers stays
//! closed: `SystemParametersInfo(SPI_SET*)` is blocked by `JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS`,
//! display changes by `JOB_OBJECT_UILIMIT_DISPLAYSETTINGS` (Strict), and the clipboard by its own
//! UI limits. The window station is recreated at every logon, so a grant left behind by a
//! crashed launcher never outlives the session.
//!
//! `SetCursorPos` is additionally refused (no error code) while a window of a higher integrity
//! level has the focus (UIPI); the game only re-centres the cursor while its own window has it.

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

use super::util::{LocalMem, LocalSid, os_err, sid_to_string};
use crate::SandboxError;

/// `WINSTA_WRITEATTRIBUTES` (winuser.h).
pub const WINSTA_WRITEATTRIBUTES: u32 = 0x0010;
const READ_CONTROL: u32 = 0x0002_0000;
const WRITE_DAC: u32 = 0x0004_0000;

fn win32(op: &'static str, e: WIN32_ERROR) -> Result<(), SandboxError> {
    if e == ERROR_SUCCESS { Ok(()) } else { Err(os_err(op, windows::core::Error::from(e.to_hresult()))) }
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

/// The ACE added by [`allow_cursor`]; removed on drop.
#[derive(Debug)]
pub struct CursorGrant {
    sid: String,
}

impl Drop for CursorGrant {
    fn drop(&mut self) {
        let revoked = LocalSid::from_string(&self.sid).and_then(|sid| edit(sid.0, REVOKE_ACCESS, 0));
        if let Err(e) = revoked {
            tracing::warn!(sid = %self.sid, error = %e, "could not remove the cursor grant from the window station");
        }
    }
}

/// Grants `sid` `WINSTA_WRITEATTRIBUTES` on this process' window station (see the module docs),
/// so the sandboxed game can confine (`ClipCursor`) and move (`SetCursorPos`) the mouse cursor.
/// Dropping the grant removes the container's ACEs again, including one left behind by a
/// launcher that crashed (only Hermes adds ACEs for its container SIDs).
pub fn allow_cursor(sid: PSID) -> Result<CursorGrant, SandboxError> {
    let grant = CursorGrant { sid: sid_to_string(sid)? };
    let added = edit(sid, GRANT_ACCESS, WINSTA_WRITEATTRIBUTES)?;
    tracing::debug!(added, "window station lets the AppContainer capture the cursor");
    Ok(grant)
}

/// Grants `access` to `sid` (`GRANT_ACCESS`, skipped when already allowed) or removes every ACE
/// of `sid` (`REVOKE_ACCESS`). Returns whether the DACL was changed.
fn edit(sid: PSID, mode: ACCESS_MODE, access: u32) -> Result<bool, SandboxError> {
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
    if dacl.is_null() || (mode == GRANT_ACCESS && super::acl::dacl_covers(dacl, &[sid], access, false)) {
        return Ok(false);
    }
    let ea = EXPLICIT_ACCESS_W {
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
    };
    let mut new_acl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `dacl` is valid while `_sd` lives; `new_acl` freed by LocalMem.
    let r = unsafe { SetEntriesInAclW(Some(&[ea]), Some(dacl), &mut new_acl) };
    let _new = LocalMem(new_acl.cast());
    win32("SetEntriesInAclW(window station)", r)?;
    // SAFETY: valid handle opened with WRITE_DAC; valid ACL.
    let r = unsafe {
        SetSecurityInfo(HANDLE(ws.0.0), SE_WINDOW_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(new_acl), None)
    };
    win32("SetSecurityInfo(window station)", r)?;
    Ok(true)
}
