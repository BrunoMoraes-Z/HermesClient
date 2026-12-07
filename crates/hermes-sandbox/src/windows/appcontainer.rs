//! Per-instance AppContainer profile and capabilities.

use windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
use windows::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};

use super::util::{FreeSidGuard, LocalSid, pcwstr, wide};
use crate::{AppContainerStage, SandboxError};

/// Known capabilities (well-known SIDs, `S-1-15-3-N`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    InternetClient,
    PrivateNetworkClientServer,
}

impl Capability {
    pub fn name(self) -> &'static str {
        match self {
            Self::InternetClient => "internetClient",
            Self::PrivateNetworkClientServer => "privateNetworkClientServer",
        }
    }

    fn sid(self) -> &'static str {
        match self {
            Self::InternetClient => "S-1-15-3-1",
            Self::PrivateNetworkClientServer => "S-1-15-3-3",
        }
    }

    pub fn to_local_sid(self) -> Result<LocalSid, SandboxError> {
        LocalSid::from_string(self.sid())
    }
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
            unsafe { DeriveAppContainerSidFromAppContainerName(pcwstr(&wname)) }
                .map(FreeSidGuard)
                .map_err(|e| fail(e.code().0 as u32, format!("DeriveAppContainerSidFromAppContainerName: {}", e.message())))
        }
        Err(e) => Err(fail(e.code().0 as u32, format!("CreateAppContainerProfile: {}", e.message()))),
    }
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
