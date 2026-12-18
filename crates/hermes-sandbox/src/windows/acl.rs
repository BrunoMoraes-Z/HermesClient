//! Idempotent, reversible ACE grants to the AppContainer SID (docs §2.1.5).
//! Own implementation on top of `SetEntriesInAclW` + `SetNamedSecurityInfoW`.
//!
//! - Before writing, reads the DACL and checks whether an allow ACE for the SID
//!   (or for `ALL APPLICATION PACKAGES`, outside LPAC) already covers the
//!   requested access — inheritably, for directories. If so, the disk is not
//!   touched (propagation over large trees is slow).
//! - Every applied grant is returned as an [`AclGrant`] for the ledger;
//!   [`revoke`] removes the SID's explicit ACEs (`REVOKE_ACCESS`).

use std::path::Path;

use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW,
    NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS, SDDL_REVISION_1, SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW,
    TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation, CONTAINER_INHERIT_ACE,
    DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation, GetSecurityDescriptorSacl, INHERIT_ONLY_ACE,
    LABEL_SECURITY_INFORMATION, NO_INHERITANCE, OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR, PSID,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT,
};
use windows::Win32::System::SystemServices::{ACCESS_ALLOWED_ACE_TYPE, SYSTEM_MANDATORY_LABEL_ACE_TYPE};
use windows::core::PWSTR;

use super::util::{LocalMem, LocalSid, pcwstr, wide};
use crate::{AclGrant, GrantAccess, SandboxError};

// File-specific access rights (winnt.h).
const FILE_GENERIC_READ: u32 = 0x0012_0089;
const FILE_GENERIC_WRITE: u32 = 0x0012_0116;
const FILE_GENERIC_EXECUTE: u32 = 0x0012_00A0;
const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
const DELETE: u32 = 0x0001_0000;
const FILE_DELETE_CHILD: u32 = 0x0000_0040;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const GENERIC_ALL: u32 = 0x1000_0000;

const SID_ALL_APP_PACKAGES: &str = "S-1-15-2-1";
const SID_ALL_RESTRICTED_APP_PACKAGES: &str = "S-1-15-2-2";
const SID_LOW_LABEL: &str = "S-1-16-4096";

pub fn access_mask(access: GrantAccess) -> u32 {
    match access {
        GrantAccess::ReadOnly => FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
        GrantAccess::ReadWrite => {
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE | FILE_DELETE_CHILD
        }
        // FILE_GENERIC_EXECUTE includes FILE_TRAVERSE (directory traversal).
        GrantAccess::WriteOnly => FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE,
        // Applied without inheritance (see `inherits`).
        GrantAccess::ListOnly => FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
    }
}

/// Whether a grant on a directory propagates to its children.
fn inherits(access: GrantAccess) -> bool {
    access != GrantAccess::ListOnly
}

fn map_generic(mask: u32) -> u32 {
    let mut m = mask & !(GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | GENERIC_ALL);
    if mask & GENERIC_READ != 0 {
        m |= FILE_GENERIC_READ;
    }
    if mask & GENERIC_WRITE != 0 {
        m |= FILE_GENERIC_WRITE;
    }
    if mask & GENERIC_EXECUTE != 0 {
        m |= FILE_GENERIC_EXECUTE;
    }
    if mask & GENERIC_ALL != 0 {
        m |= FILE_ALL_ACCESS;
    }
    m
}

fn acl_err(path: &Path, op: &str, code: u32, message: String) -> SandboxError {
    SandboxError::AclFailed { path: path.to_owned(), code, message: format!("{op}: {message}") }
}

fn w32(path: &Path, op: &str, e: WIN32_ERROR) -> Result<(), SandboxError> {
    if e == ERROR_SUCCESS {
        return Ok(());
    }
    let err = windows::core::Error::from(e.to_hresult());
    Err(acl_err(path, op, e.0, err.message()))
}

/// Current DACL (pointer into the descriptor, freed when the `LocalMem` drops).
fn read_dacl(path: &Path, wpath: &[u16]) -> Result<(LocalMem, *mut ACL), SandboxError> {
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: NUL-terminated path; `sd` freed by LocalMem.
    let r = unsafe {
        GetNamedSecurityInfoW(
            pcwstr(wpath),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut dacl),
            None,
            &mut sd,
        )
    };
    let guard = LocalMem(sd.0);
    w32(path, "GetNamedSecurityInfoW", r)?;
    Ok((guard, dacl))
}

/// Iterates the ACEs of an ACL: (type, flags, mask, SID).
fn for_each_ace(acl: *const ACL, mut f: impl FnMut(u8, u8, u32, PSID) -> bool) -> bool {
    if acl.is_null() {
        return false;
    }
    let mut info = ACL_SIZE_INFORMATION::default();
    // SAFETY: `acl` is a valid ACL obtained from the system.
    if unsafe {
        GetAclInformation(
            acl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    }
    .is_err()
    {
        return false;
    }
    for i in 0..info.AceCount {
        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: index < AceCount.
        if unsafe { GetAce(acl, i, &mut ace) }.is_err() || ace.is_null() {
            continue;
        }
        // SAFETY: every ACE starts with ACE_HEADER.
        let header = unsafe { &*(ace as *const ACE_HEADER) };
        let ty = u32::from(header.AceType);
        if ty == ACCESS_ALLOWED_ACE_TYPE || ty == SYSTEM_MANDATORY_LABEL_ACE_TYPE {
            // SAFETY: ACCESS_ALLOWED_ACE and SYSTEM_MANDATORY_LABEL_ACE share the same
            // layout (header, mask, SidStart).
            let a = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
            let sid = PSID((&a.SidStart as *const u32).cast_mut().cast());
            if f(header.AceType, header.AceFlags, a.Mask, sid) {
                return true;
            }
        }
    }
    false
}

fn sid_eq(a: PSID, b: PSID) -> bool {
    // SAFETY: both SIDs are valid.
    unsafe { EqualSid(a, b) }.is_ok()
}

/// Does the DACL grant `wanted` to one of `sids`, on the object itself and
/// (for directories) inheritably to children?
pub(crate) fn dacl_covers(dacl: *const ACL, sids: &[PSID], wanted: u32, is_dir: bool) -> bool {
    let matches = |sid: PSID| sids.iter().any(|s| sid_eq(*s, sid));
    let effective = for_each_ace(dacl, |ty, flags, mask, sid| {
        u32::from(ty) == ACCESS_ALLOWED_ACE_TYPE
            && u32::from(flags) & INHERIT_ONLY_ACE.0 == 0
            && map_generic(mask) & wanted == wanted
            && matches(sid)
    });
    if !effective || !is_dir {
        return effective;
    }
    let inherit = OBJECT_INHERIT_ACE.0 | CONTAINER_INHERIT_ACE.0;
    for_each_ace(dacl, |ty, flags, mask, sid| {
        u32::from(ty) == ACCESS_ALLOWED_ACE_TYPE
            && u32::from(flags) & inherit == inherit
            && map_generic(mask) & wanted == wanted
            && matches(sid)
    })
}

/// Does the DACL hold an allow ACE for `sid`?
pub(crate) fn dacl_names(dacl: *const ACL, sid: PSID) -> bool {
    for_each_ace(dacl, |_, _, _, ace_sid| sid_eq(ace_sid, sid))
}

/// Options for [`ensure`].
pub struct EnsureOpts {
    /// Accept `ALL APPLICATION PACKAGES` ACEs as sufficient (non-LPAC).
    pub accept_all_app_packages: bool,
    /// Apply a Low label (write grants only).
    pub low_label: bool,
}

/// Ensures `sid` has `access` on `path`. Returns `Some` if anything was
/// changed on disk.
pub fn ensure(
    path: &Path,
    sid: PSID,
    sid_str: &str,
    access: GrantAccess,
    opts: &EnsureOpts,
) -> Result<Option<AclGrant>, SandboxError> {
    let meta = std::fs::metadata(path)
        .map_err(|e| acl_err(path, "metadata", e.raw_os_error().unwrap_or(0) as u32, e.to_string()))?;
    let is_dir = meta.is_dir();
    let wpath = wide(path)?;
    let wanted = access_mask(access);

    let all_pkgs = LocalSid::from_string(SID_ALL_APP_PACKAGES)?;
    let all_restricted = LocalSid::from_string(SID_ALL_RESTRICTED_APP_PACKAGES)?;
    let (_sd, dacl) = read_dacl(path, &wpath)?;
    // NULL DACL = full access for everyone (AppContainer included).
    let already = dacl.is_null() || {
        let mut sids = vec![sid];
        if opts.accept_all_app_packages {
            sids.push(all_pkgs.0);
        } else {
            sids.push(all_restricted.0);
        }
        dacl_covers(dacl, &sids, wanted, is_dir && inherits(access))
    };

    let mut changed = false;
    if !already {
        let ea = EXPLICIT_ACCESS_W {
            grfAccessPermissions: wanted,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: if is_dir && inherits(access) {
                SUB_CONTAINERS_AND_OBJECTS_INHERIT
            } else {
                NO_INHERITANCE
            },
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
        let _new_guard = LocalMem(new_acl.cast());
        w32(path, "SetEntriesInAclW", r)?;
        // SAFETY: NUL-terminated path; valid `new_acl`.
        let r = unsafe {
            SetNamedSecurityInfoW(
                pcwstr(&wpath),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(new_acl),
                None,
            )
        };
        w32(path, "SetNamedSecurityInfoW(DACL)", r)?;
        changed = true;
    }

    let mut labeled = false;
    let writable = matches!(access, GrantAccess::ReadWrite | GrantAccess::WriteOnly);
    if opts.low_label && writable && !has_low_label(path, &wpath, is_dir)? {
        set_label(path, &wpath, if is_dir { "S:(ML;OICI;NW;;;LW)" } else { "S:(ML;;NW;;;LW)" })?;
        labeled = true;
    }

    Ok((changed || labeled).then(|| AclGrant {
        path: path.to_owned(),
        sid: sid_str.to_owned(),
        access,
        low_label: labeled,
    }))
}

fn has_low_label(path: &Path, wpath: &[u16], is_dir: bool) -> Result<bool, SandboxError> {
    let mut sacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: LABEL_SECURITY_INFORMATION only needs READ_CONTROL.
    let r = unsafe {
        GetNamedSecurityInfoW(
            pcwstr(wpath),
            SE_FILE_OBJECT,
            LABEL_SECURITY_INFORMATION,
            None,
            None,
            None,
            Some(&mut sacl),
            &mut sd,
        )
    };
    let _guard = LocalMem(sd.0);
    w32(path, "GetNamedSecurityInfoW(LABEL)", r)?;
    let low = LocalSid::from_string(SID_LOW_LABEL)?;
    let inherit = OBJECT_INHERIT_ACE.0 | CONTAINER_INHERIT_ACE.0;
    Ok(for_each_ace(sacl, |ty, flags, _mask, sid| {
        u32::from(ty) == SYSTEM_MANDATORY_LABEL_ACE_TYPE
            && sid_eq(sid, low.0)
            && (!is_dir || u32::from(flags) & inherit == inherit)
    }))
}

fn set_label(path: &Path, wpath: &[u16], sddl: &str) -> Result<(), SandboxError> {
    let wsddl = wide(sddl)?;
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: constant SDDL; `sd` freed by LocalMem.
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(pcwstr(&wsddl), SDDL_REVISION_1, &mut sd, None) }
        .map_err(|e| {
            acl_err(path, "ConvertStringSecurityDescriptorToSecurityDescriptorW", e.code().0 as u32, e.message())
        })?;
    let _guard = LocalMem(sd.0);
    let mut present = windows::core::BOOL(0);
    let mut defaulted = windows::core::BOOL(0);
    let mut sacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: valid `sd`.
    unsafe { GetSecurityDescriptorSacl(sd, &mut present, &mut sacl, &mut defaulted) }
        .map_err(|e| acl_err(path, "GetSecurityDescriptorSacl", e.code().0 as u32, e.message()))?;
    // SAFETY: NUL-terminated path; `sacl` points into `sd`.
    let r = unsafe {
        SetNamedSecurityInfoW(pcwstr(wpath), SE_FILE_OBJECT, LABEL_SECURITY_INFORMATION, None, None, None, Some(sacl))
    };
    w32(path, "SetNamedSecurityInfoW(LABEL)", r)
}

/// Undoes a grant: removes the SID's explicit ACEs and, if Hermes applied the
/// Low label, removes the label (back to implicit Medium). A missing path is
/// not an error.
pub fn revoke(grant: &AclGrant) -> Result<(), SandboxError> {
    let path = grant.path.as_path();
    if !path.exists() {
        return Ok(());
    }
    let wpath = wide(path)?;
    let sid = LocalSid::from_string(&grant.sid)?;
    let (_sd, dacl) = read_dacl(path, &wpath)?;
    let ea = EXPLICIT_ACCESS_W {
        grfAccessPermissions: 0,
        grfAccessMode: REVOKE_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: PWSTR(sid.0.0.cast()),
        },
    };
    let mut new_acl: *mut ACL = std::ptr::null_mut();
    // SAFETY: see `ensure`.
    let r = unsafe { SetEntriesInAclW(Some(&[ea]), Some(dacl), &mut new_acl) };
    let _new_guard = LocalMem(new_acl.cast());
    w32(path, "SetEntriesInAclW(REVOKE)", r)?;
    // SAFETY: see `ensure`.
    let r = unsafe {
        SetNamedSecurityInfoW(
            pcwstr(&wpath),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(new_acl),
            None,
        )
    };
    w32(path, "SetNamedSecurityInfoW(DACL)", r)?;
    if grant.low_label {
        // An empty SACL with LABEL_SECURITY_INFORMATION removes the explicit label.
        set_label(path, &wpath, "S:")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_mapping_covers_read_execute() {
        let m = map_generic(GENERIC_READ | GENERIC_EXECUTE);
        assert_eq!(m & access_mask(GrantAccess::ReadOnly), access_mask(GrantAccess::ReadOnly));
        assert_ne!(m & FILE_GENERIC_WRITE, FILE_GENERIC_WRITE);
    }

    #[test]
    fn grant_is_idempotent_and_revocable() {
        let dir = tempfile::tempdir().unwrap();
        // Arbitrary AppContainer SID (it does not need to exist for an ACL).
        let sid_str = "S-1-15-2-1111111111-2222222222-3333333333-444444444-555555555-666666666-777777777";
        let sid = LocalSid::from_string(sid_str).unwrap();
        let opts = EnsureOpts { accept_all_app_packages: true, low_label: true };
        let g = ensure(dir.path(), sid.0, sid_str, GrantAccess::ReadWrite, &opts).unwrap();
        let g = g.expect("first grant changes the disk");
        assert!(g.low_label);
        // Second time: nothing changes.
        assert!(ensure(dir.path(), sid.0, sid_str, GrantAccess::ReadWrite, &opts).unwrap().is_none());
        revoke(&g).unwrap();
        // After revoking, a grant is needed again.
        assert!(ensure(dir.path(), sid.0, sid_str, GrantAccess::ReadWrite, &opts).unwrap().is_some());
    }

    #[test]
    fn list_only_is_not_inherited() {
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("child");
        std::fs::create_dir(&child).unwrap();
        let sid_str = "S-1-15-2-1111111111-2222222222-3333333333-444444444-555555555-666666666-777777778";
        let sid = LocalSid::from_string(sid_str).unwrap();
        let opts = EnsureOpts { accept_all_app_packages: false, low_label: true };
        let g = ensure(dir.path(), sid.0, sid_str, GrantAccess::ListOnly, &opts).unwrap().expect("changed");
        assert!(!g.low_label, "list-only never labels");
        assert!(ensure(dir.path(), sid.0, sid_str, GrantAccess::ListOnly, &opts).unwrap().is_none());
        // The child did not inherit anything.
        assert!(ensure(&child, sid.0, sid_str, GrantAccess::ListOnly, &opts).unwrap().is_some());
        revoke(&g).unwrap();
    }
}
