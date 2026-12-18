//! Per-instance AppContainer profile and capabilities.

use windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
use windows::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows::Win32::Security::{DeriveCapabilitySidsFromName, PSID};

use super::util::{FreeSidGuard, LocalMem, LocalSid, os_err, pcwstr, wide};
use crate::{AppContainerStage, Capability, SandboxError};

/// SID of a capability for `SECURITY_CAPABILITIES`.
///
/// Network capabilities have well-known SIDs (`S-1-15-3-N`). The `microphone` device capability
/// has none: its SID is derived from the name (`DeriveCapabilitySidsFromName`, Windows 10+), the
/// same SID a packaged app declaring `<DeviceCapability Name="microphone"/>` gets in its token.
pub fn capability_sid(c: Capability) -> Result<LocalSid, SandboxError> {
    match c {
        Capability::InternetClient => LocalSid::from_string("S-1-15-3-1"),
        Capability::InternetClientServer => LocalSid::from_string("S-1-15-3-2"),
        Capability::PrivateNetworkClientServer => LocalSid::from_string("S-1-15-3-3"),
        Capability::Microphone => derive_capability_sid(c.name()),
    }
}

/// String form (`S-1-15-3-...`) of a capability SID, for diagnostics and token checks.
pub fn capability_sid_string(c: Capability) -> Result<String, SandboxError> {
    let sid = capability_sid(c)?;
    super::util::sid_to_string(sid.0)
}

/// Derives the capability SID (not the group SID) for `name`.
pub(crate) fn derive_capability_sid(name: &str) -> Result<LocalSid, SandboxError> {
    let wname = wide(name)?;
    let mut groups: *mut PSID = std::ptr::null_mut();
    let mut group_count = 0u32;
    let mut sids: *mut PSID = std::ptr::null_mut();
    let mut sid_count = 0u32;
    // SAFETY: NUL-terminated name; the API allocates both arrays and every SID with LocalAlloc,
    // all freed below (the first capability SID is handed to `LocalSid`, which frees it).
    unsafe { DeriveCapabilitySidsFromName(pcwstr(&wname), &mut groups, &mut group_count, &mut sids, &mut sid_count) }
        .map_err(|e| os_err("DeriveCapabilitySidsFromName", e))?;
    // SAFETY: on success the API returned `group_count`/`sid_count` valid entries.
    let group_list: &[PSID] =
        if groups.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(groups, group_count as usize) } };
    // SAFETY: as above.
    let sid_list: &[PSID] =
        if sids.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(sids, sid_count as usize) } };
    let first = sid_list.first().copied();
    for s in group_list.iter().chain(sid_list.iter().skip(1)) {
        drop(LocalSid(*s));
    }
    drop(LocalMem(groups.cast()));
    drop(LocalMem(sids.cast()));
    first.map(LocalSid).ok_or_else(|| SandboxError::AppContainerFailed {
        stage: AppContainerStage::Capabilities,
        profile: String::new(),
        code: None,
        detail: format!("DeriveCapabilitySidsFromName({name}) returned no capability SID"),
    })
}

/// Creates the profile (or derives the SID if it already exists). Idempotent.
pub fn create_or_derive(name: &str) -> Result<FreeSidGuard, SandboxError> {
    let fail = |code: u32, detail: String| SandboxError::AppContainerFailed {
        stage: AppContainerStage::Profile,
        profile: name.to_owned(),
        code: Some(code),
        detail,
    };
    let wname = wide(name)?;
    let display = wide(format!("Hermes Client: {name}"))?;
    let desc = wide("Hermes Client isolated instance")?;
    // SAFETY: NUL-terminated strings; no capabilities on the profile (they go into the token).
    match unsafe { CreateAppContainerProfile(pcwstr(&wname), pcwstr(&display), pcwstr(&desc), None) } {
        Ok(sid) => Ok(FreeSidGuard(sid)),
        Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => {
            // SAFETY: NUL-terminated name.
            unsafe { DeriveAppContainerSidFromAppContainerName(pcwstr(&wname)) }.map(FreeSidGuard).map_err(|e| {
                fail(e.code().0 as u32, format!("DeriveAppContainerSidFromAppContainerName: {}", e.message()))
            })
        }
        Err(e) => Err(fail(e.code().0 as u32, format!("CreateAppContainerProfile: {}", e.message()))),
    }
}

/// SID of the AppContainer `name`, whether or not its profile exists.
pub(crate) fn derive_sid(name: &str) -> Result<FreeSidGuard, SandboxError> {
    let wname = wide(name)?;
    // SAFETY: NUL-terminated name; the SID is freed by `FreeSidGuard`.
    unsafe { DeriveAppContainerSidFromAppContainerName(pcwstr(&wname)) }
        .map(FreeSidGuard)
        .map_err(|e| os_err("DeriveAppContainerSidFromAppContainerName", e))
}

/// Deletes an instance's AppContainer profile (when the instance is deleted).
/// ACEs granted to the SID should be revoked first with
/// [`crate::revoke_ledger`]. A missing profile is not an error.
pub fn delete_appcontainer_profile(instance: &hermes_core::InstanceId) -> Result<(), SandboxError> {
    let name = crate::appcontainer_name(instance);
    let wname = wide(&name)?;
    // SAFETY: NUL-terminated name.
    match unsafe { DeleteAppContainerProfile(pcwstr(&wname)) } {
        Ok(()) => Ok(()),
        Err(e) if e.code() == windows::Win32::Foundation::ERROR_NOT_FOUND.to_hresult() => Ok(()),
        Err(e) => Err(SandboxError::AppContainerFailed {
            stage: AppContainerStage::Profile,
            profile: name,
            code: Some(e.code().0 as u32),
            detail: format!("DeleteAppContainerProfile: {}", e.message()),
        }),
    }
}
