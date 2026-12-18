//! Windows implementation: Job Object + AppContainer + CreateProcessW with
//! `STARTUPINFOEXW` (docs §2.5).

pub mod acl;
pub mod appcontainer;
mod job;
pub(crate) mod loopback;
mod util;
pub(crate) mod vdrive;
mod winsta;

use std::os::windows::io::OwnedHandle;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hermes_core::launch::LaunchPlan;
use hermes_core::sandbox::{MountMode, SandboxPolicy, SandboxProfile};
use tokio::sync::mpsc;
use windows::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::{
    GetTokenInformation, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES, TOKEN_GROUPS, TOKEN_QUERY,
    TokenCapabilities,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::JobObjects::TerminateJobObject;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::SystemServices::SE_GROUP_ENABLED;
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DETACHED_PROCESS, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, GetProcessTimes, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken, PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
    PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::PWSTR;

use self::util::{LocalSid, os_err, owned, pcwstr, raw, sid_to_string, wide};
use crate::{
    AclLedger, AppContainerStage, ExitStatus, GameProcess, GrantAccess, IsolationLevel, ProcessOutput, SandboxError,
    SpawnOptions, SpawnReport, cmdline,
};

pub use self::appcontainer::{capability_sid_string, delete_appcontainer_profile};

const PROCESS_CREATION_CHILD_PROCESS_RESTRICTED: u32 = 0x01;
const PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT: u32 = 0x01;

pub type OutputInner = tokio::fs::File;
pub type InputInner = tokio::fs::File;

pub struct ProcessInner {
    process: Arc<OwnedHandle>,
    job: OwnedHandle,
    port: Arc<OwnedHandle>,
    /// This game's share of the window-station cursor ACE (the last share dropped removes it).
    _cursor_grant: Option<winsta::CursorGrant>,
}

impl Drop for ProcessInner {
    fn drop(&mut self) {
        // The job handle field is closed right after ⇒ KILL_ON_JOB_CLOSE.
        job::stop_events(&self.port);
    }
}

impl ProcessInner {
    pub async fn wait(&self) -> Result<ExitStatus, SandboxError> {
        match self.wait_timeout_inner(None).await? {
            Some(s) => Ok(s),
            None => Err(SandboxError::Os {
                op: "WaitForSingleObject",
                code: 0,
                message: "infinite wait returned timeout".into(),
            }),
        }
    }

    pub async fn wait_timeout(&self, d: Duration) -> Result<Option<ExitStatus>, SandboxError> {
        self.wait_timeout_inner(Some(d)).await
    }

    async fn wait_timeout_inner(&self, d: Option<Duration>) -> Result<Option<ExitStatus>, SandboxError> {
        let process = Arc::clone(&self.process);
        let ms = d.map_or(INFINITE, |d| u32::try_from(d.as_millis()).unwrap_or(INFINITE - 1));
        tokio::task::spawn_blocking(move || {
            // SAFETY: process handle is valid while the Arc lives.
            let w = unsafe { WaitForSingleObject(raw(&process), ms) };
            if w == WAIT_TIMEOUT {
                return Ok(None);
            }
            if w != WAIT_OBJECT_0 {
                return Err(os_err("WaitForSingleObject", windows::core::Error::from_thread()));
            }
            let mut code = 0u32;
            // SAFETY: same as above.
            unsafe { GetExitCodeProcess(raw(&process), &mut code) }.map_err(|e| os_err("GetExitCodeProcess", e))?;
            Ok(Some(ExitStatus { code: i64::from(code) }))
        })
        .await
        .map_err(|e| SandboxError::Io(std::io::Error::other(e)))?
    }

    /// Capability SIDs (`S-1-15-3-...`) in the process token (`TokenCapabilities`).
    pub fn token_capabilities(&self) -> Result<Vec<String>, SandboxError> {
        let mut token = HANDLE::default();
        // SAFETY: valid process handle; `token` receives a handle closed below.
        unsafe { OpenProcessToken(raw(&self.process), TOKEN_QUERY, &mut token) }
            .map_err(|e| os_err("OpenProcessToken", e))?;
        // SAFETY: freshly opened handle, owned from here on.
        let token = unsafe { owned(token) };
        let mut len = 0u32;
        // SAFETY: size query; the expected ERROR_INSUFFICIENT_BUFFER is ignored.
        let _ = unsafe { GetTokenInformation(raw(&token), TokenCapabilities, None, 0, &mut len) };
        if len == 0 {
            return Ok(Vec::new());
        }
        // u64 storage keeps TOKEN_GROUPS aligned.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: `buf` holds at least `len` bytes.
        unsafe { GetTokenInformation(raw(&token), TokenCapabilities, Some(buf.as_mut_ptr().cast()), len, &mut len) }
            .map_err(|e| os_err("GetTokenInformation(TokenCapabilities)", e))?;
        // SAFETY: the API filled `buf` with a TOKEN_GROUPS whose array follows the header.
        let groups = unsafe { &*(buf.as_ptr().cast::<TOKEN_GROUPS>()) };
        // SAFETY: `GroupCount` entries are valid inside `buf`.
        let entries = unsafe { std::slice::from_raw_parts(groups.Groups.as_ptr(), groups.GroupCount as usize) };
        entries.iter().map(|g| sid_to_string(g.Sid)).collect()
    }

    pub fn resource_usage(&self, _pid: u32) -> Result<crate::ResourceUsage, SandboxError> {
        let (mut c, mut e, mut k, mut u) =
            (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: valid process handle; out-pointers are local.
        unsafe { GetProcessTimes(raw(&self.process), &mut c, &mut e, &mut k, &mut u) }
            .map_err(|e| os_err("GetProcessTimes", e))?;
        let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        let cpu_100ns = ticks(k).saturating_add(ticks(u));
        let mut mem = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        // SAFETY: `mem` is a PROCESS_MEMORY_COUNTERS_EX of `size` bytes (the API accepts the EX layout).
        unsafe { GetProcessMemoryInfo(raw(&self.process), (&mut mem as *mut PROCESS_MEMORY_COUNTERS_EX).cast(), size) }
            .map_err(|e| os_err("GetProcessMemoryInfo", e))?;
        Ok(crate::ResourceUsage {
            cpu_time: Duration::from_nanos(cpu_100ns.saturating_mul(100)),
            working_set_bytes: mem.WorkingSetSize as u64,
            private_bytes: mem.PrivateUsage as u64,
        })
    }

    pub fn kill(&self) -> Result<(), SandboxError> {
        // SAFETY: valid job handle.
        unsafe { TerminateJobObject(raw(&self.job), 1) }.map_err(|e| os_err("TerminateJobObject", e))
    }
}

/// Revokes every grant recorded in the ledger (instance deletion or "repair
/// permissions") and empties the file. Failed revocations stay in the ledger.
pub fn revoke_ledger(path: &Path) -> Result<(), SandboxError> {
    let mut ledger = AclLedger::load(path)?;
    let mut failed = Vec::new();
    for g in ledger.grants.drain(..) {
        if let Err(e) = acl::revoke(&g) {
            tracing::warn!(path = %g.path.display(), error = %e, "failed to revoke ACL");
            failed.push(g);
        }
    }
    ledger.grants = failed;
    ledger.save(path)?;
    match ledger.grants.first() {
        None => Ok(()),
        Some(g) => Err(SandboxError::AclFailed {
            path: g.path.clone(),
            code: 0,
            message: format!("{} grants could not be revoked", ledger.grants.len()),
        }),
    }
}

/// Makes the loopback exemption of `container` match the policy before the process starts.
///
/// Adding is best effort: without it the game still runs, only servers on this PC are
/// unreachable ([`crate::LoopbackStatus::Failed`]). Removing fails closed: an exemption the
/// policy no longer allows but that cannot be removed aborts the launch. If the list cannot even
/// be read, a stale exemption cannot be confirmed (and none was installed by this launch).
fn sync_loopback(container: &str, want: bool) -> Result<crate::LoopbackStatus, SandboxError> {
    use crate::LoopbackStatus;
    if want {
        return Ok(match loopback::set_exempt(container, true) {
            Ok(changed) => {
                tracing::debug!(container, changed, "loopback exemption on");
                LoopbackStatus::Exempt
            }
            Err(e) => {
                tracing::warn!(container, error = %e, "could not exempt the AppContainer from loopback isolation");
                let code = match e {
                    SandboxError::Os { code, .. } => code,
                    _ => 0,
                };
                LoopbackStatus::Failed { code }
            }
        });
    }
    match loopback::is_exempt(container) {
        Ok(true) => {
            loopback::set_exempt(container, false)?;
            tracing::debug!(container, "loopback exemption removed");
        }
        Ok(false) => {}
        Err(e) => tracing::warn!(container, error = %e, "could not read the loopback exemption list"),
    }
    Ok(LoopbackStatus::Blocked)
}

/// Adds or removes the loopback exemption of `instance`'s AppContainer (e.g. removing it when the
/// instance is deleted). [`crate::Sandbox::spawn`] already keeps it in sync with the policy at
/// every launch ([`crate::loopback_exempt_for`]). Returns whether the firewall's exemption list
/// changed; other entries are preserved. Works whether or not the profile exists.
pub fn set_loopback_exemption(instance: &hermes_core::InstanceId, exempt: bool) -> Result<bool, SandboxError> {
    loopback::set_exempt(&crate::appcontainer_name(instance), exempt)
}

/// Removes the window-station ACEs that Hermes 1.1.0 granted to the AppContainers of
/// `instances` for mouse capture and could leave behind (a crashed launcher, or a game still
/// running across an update). While such an ACE exists, Chromium-based apps (Edge, VS Code...)
/// close right after they start; see `winsta`. Call it at startup with every known instance.
/// Running games are not affected. Returns whether anything was removed.
pub fn remove_legacy_window_station_grants(instances: &[hermes_core::InstanceId]) -> Result<bool, SandboxError> {
    let sids = instances
        .iter()
        .map(|i| appcontainer::derive_sid(&crate::appcontainer_name(i)))
        .collect::<Result<Vec<_>, _>>()?;
    let raw: Vec<_> = sids.iter().map(|s| s.0).collect();
    winsta::remove_container_grants(&raw)
}

/// Whether `instance`'s AppContainer is loopback-exempt (can reach servers on this PC).
pub fn is_loopback_exempt(instance: &hermes_core::InstanceId) -> Result<bool, SandboxError> {
    loopback::is_exempt(&crate::appcontainer_name(instance))
}

fn java_home(java: &Path) -> Option<PathBuf> {
    let bin = java.parent()?;
    if bin.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin")) {
        bin.parent().map(Path::to_path_buf)
    } else {
        Some(bin.to_path_buf())
    }
}

/// (path, access) pairs the container SID must receive.
fn wanted_grants(plan: &LaunchPlan, policy: &SandboxPolicy, opts: &SpawnOptions) -> Vec<(PathBuf, GrantAccess)> {
    let mut v: Vec<(PathBuf, GrantAccess)> = Vec::new();
    v.extend(plan.fs.read_write.iter().map(|p| (p.clone(), GrantAccess::ReadWrite)));
    v.extend(plan.fs.read_only.iter().map(|p| (p.clone(), GrantAccess::ReadOnly)));
    for m in &policy.extra_mounts {
        // TODO(F1+): project `game_path` into the gameDir (junction created by the
        // launcher). For now only the host path is granted.
        let access = match m.mode {
            MountMode::ReadOnly => GrantAccess::ReadOnly,
            MountMode::WriteOnly => GrantAccess::WriteOnly,
            MountMode::ReadWrite => GrantAccess::ReadWrite,
        };
        v.push((m.host_path.clone(), access));
    }
    if opts.grant_java_home
        && let Some(home) = java_home(&plan.java)
    {
        v.push((home, GrantAccess::ReadOnly));
    }
    let covered = v.iter().any(|(p, _)| plan.cwd.starts_with(p));
    if !covered {
        v.push((plan.cwd.clone(), GrantAccess::ReadOnly));
    }
    let drives = opts.drives();
    if drives.is_empty() { v } else { to_host_grants(&drives, v) }
}

/// Translates drive paths back to host paths and adds `ListOnly` grants on
/// every folder from the drive root down to each granted path (exclusive), so
/// `FindFirstFile` on each component (what `toRealPath()` does) succeeds.
fn to_host_grants(drives: &[crate::DriveMapping], wanted: Vec<(PathBuf, GrantAccess)>) -> Vec<(PathBuf, GrantAccess)> {
    let mut out: Vec<(PathBuf, GrantAccess)> = Vec::new();
    let mut lists: Vec<PathBuf> = Vec::new();
    for (p, access) in wanted {
        let host = crate::host_any(drives, &p).unwrap_or(p);
        let ancestors = crate::mapping_for(drives, &host).map(|m| m.listable_ancestors(&host)).unwrap_or_default();
        for a in ancestors {
            if !lists.iter().any(|l| l.as_os_str().eq_ignore_ascii_case(a.as_os_str())) {
                lists.push(a);
            }
        }
        out.push((host, access));
    }
    // Ancestors first (cheap, non-inherited), skipping folders that already get a full grant.
    let mut v: Vec<(PathBuf, GrantAccess)> = lists
        .into_iter()
        .filter(|l| !out.iter().any(|(p, _)| p.as_os_str().eq_ignore_ascii_case(l.as_os_str())))
        .map(|l| (l, GrantAccess::ListOnly))
        .collect();
    v.extend(out);
    v
}

struct AttrList {
    buf: Vec<u8>,
}

impl AttrList {
    fn new(count: u32) -> Result<Self, SandboxError> {
        let mut size = 0usize;
        // SAFETY: first call only queries the size (expected ERROR_INSUFFICIENT_BUFFER).
        let _ = unsafe { InitializeProcThreadAttributeList(None, count, None, &mut size) };
        let mut buf = vec![0u8; size];
        // SAFETY: buffer of the requested size.
        unsafe {
            InitializeProcThreadAttributeList(
                Some(LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr().cast())),
                count,
                None,
                &mut size,
            )
        }
        .map_err(|e| os_err("InitializeProcThreadAttributeList", e))?;
        Ok(Self { buf })
    }

    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.buf.as_mut_ptr().cast())
    }

    /// # Safety
    /// `value` must stay valid until `CreateProcessW` returns.
    unsafe fn set(&mut self, attr: u32, value: *const core::ffi::c_void, size: usize) -> Result<(), SandboxError> {
        let p = self.ptr();
        // SAFETY: guaranteed by the caller.
        unsafe { UpdateProcThreadAttribute(p, 0, attr as usize, Some(value), size, None, None) }
            .map_err(|e| os_err("UpdateProcThreadAttribute", e))
    }
}

impl Drop for AttrList {
    fn drop(&mut self) {
        let p = self.ptr();
        // SAFETY: list initialized in `new`.
        unsafe { DeleteProcThreadAttributeList(p) };
    }
}

fn inheritable_pipe() -> Result<(OwnedHandle, OwnedHandle), SandboxError> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: true.into(),
    };
    let mut r = HANDLE::default();
    let mut w = HANDLE::default();
    // SAFETY: valid pointers.
    unsafe { CreatePipe(&mut r, &mut w, Some(&sa), 0) }.map_err(|e| os_err("CreatePipe", e))?;
    // SAFETY: freshly created handles.
    let (r, w) = unsafe { (owned(r), owned(w)) };
    // The read end stays in the launcher only.
    // SAFETY: valid handle.
    unsafe { SetHandleInformation(raw(&r), HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)) }
        .map_err(|e| os_err("SetHandleInformation", e))?;
    Ok((r, w))
}

/// Pipe whose **read** end is inherited (child stdin); the write end stays in the launcher.
fn inheritable_input_pipe() -> Result<(OwnedHandle, OwnedHandle), SandboxError> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: true.into(),
    };
    let mut r = HANDLE::default();
    let mut w = HANDLE::default();
    // SAFETY: valid pointers.
    unsafe { CreatePipe(&mut r, &mut w, Some(&sa), 0) }.map_err(|e| os_err("CreatePipe", e))?;
    // SAFETY: freshly created handles.
    let (r, w) = unsafe { (owned(r), owned(w)) };
    // SAFETY: valid handle.
    unsafe { SetHandleInformation(raw(&w), HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)) }
        .map_err(|e| os_err("SetHandleInformation", e))?;
    Ok((r, w))
}

fn inheritable_nul() -> Result<OwnedHandle, SandboxError> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: true.into(),
    };
    let name = wide("NUL")?;
    // SAFETY: NUL-terminated name.
    let h = unsafe {
        CreateFileW(
            pcwstr(&name),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            Some(&sa),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(|e| os_err("CreateFileW(NUL)", e))?;
    // SAFETY: freshly created handle.
    Ok(unsafe { owned(h) })
}

pub fn spawn(plan: &LaunchPlan, policy: &SandboxPolicy, opts: &SpawnOptions) -> Result<GameProcess, SandboxError> {
    let isolation = match (policy.profile, opts.experimental_lpac) {
        (SandboxProfile::Off, _) => IsolationLevel::JobOnly,
        (_, true) => IsolationLevel::Lpac,
        (_, false) => IsolationLevel::AppContainer,
    };
    let isolated = isolation != IsolationLevel::JobOnly;
    if isolated && !plan.env.keys().any(|k| k.eq_ignore_ascii_case("LOCALAPPDATA")) {
        // Measured on Windows 11 26200: CreateProcessW with SECURITY_CAPABILITIES
        // fails with ERROR_ENVVAR_NOT_FOUND without it. Windows then rewrites
        // LOCALAPPDATA/TEMP/TMP to `<LOCALAPPDATA>\Packages\<name>\AC[\Temp]`.
        return Err(SandboxError::InvalidPlan(
            "AppContainer launches require LOCALAPPDATA in plan.env (point it inside the instance)".into(),
        ));
    }

    // Command line and environment first (cheap errors before touching the OS).
    let java = plan.java.to_string_lossy();
    let mut cmd: Vec<u16> = cmdline::windows_command_line(&java, cmdline::argv(plan))?.encode_utf16().collect();
    cmd.push(0);
    let env_block = cmdline::windows_env_block(&plan.env);
    let app = wide(&plan.java)?;
    let cwd = wide(&plan.cwd)?;

    // 1. Job Object (always).
    let job_cfg = job::JobConfig::for_policy(policy);
    let job = job::create(&job_cfg)?;

    // 2. AppContainer + ACLs + capabilities.
    let mut report = SpawnReport {
        isolation,
        appcontainer_name: None,
        appcontainer_sid: None,
        capabilities: vec![],
        job_kill_on_close: true,
        job_active_process_limit: job_cfg.active_process_limit,
        job_memory_limit_bytes: job_cfg.memory_limit_bytes,
        job_ui_restrictions: job_cfg.ui_names(),
        child_process_restricted: !policy.allow_child_processes,
        mitigations: opts.mitigations(policy.profile),
        low_label_images_blocked: opts.blocks_low_label_images(policy.profile),
        acl_grants: vec![],
        virtual_drive: opts.virtual_drive.clone(),
        extra_drives: opts.extra_drives.clone(),
        loopback: crate::LoopbackStatus::NotApplicable,
    };

    let container_name = crate::appcontainer_name(&plan.instance);
    let container_sid = if isolated { Some(appcontainer::create_or_derive(&container_name)?) } else { None };
    let mut cap_sids: Vec<LocalSid> = Vec::new();
    let mut caps: Vec<SID_AND_ATTRIBUTES> = Vec::new();
    let mut sec_caps = SECURITY_CAPABILITIES::default();
    let mut cursor_grant = None;
    if let Some(sid) = &container_sid {
        let sid_str = sid_to_string(sid.0)?;
        report.appcontainer_name = Some(container_name.clone());
        report.appcontainer_sid = Some(sid_str.clone());

        let ensure_opts = acl::EnsureOpts {
            accept_all_app_packages: isolation == IsolationLevel::AppContainer,
            low_label: opts.label_read_write_low,
        };
        for (path, access) in wanted_grants(plan, policy, opts) {
            if let Some(g) = acl::ensure(&path, sid.0, &sid_str, access, &ensure_opts)? {
                report.acl_grants.push(g);
            }
        }
        if let Some(ledger_path) = &opts.acl_ledger
            && !report.acl_grants.is_empty()
        {
            let mut ledger = AclLedger::load(ledger_path)?;
            ledger.merge(&report.acl_grants);
            ledger.save(ledger_path)?;
        }
        // Let the container resolve its drives (`GetVolumeInformationW`, hence JDK 21.0.2+'s
        // `File.createTempFile`); see `vdrive::allow_query`. Not fatal: only temp-file
        // creation through `java.io.File` depends on it.
        for d in opts.drives() {
            match vdrive::allow_query(d.letter, sid.0) {
                Ok(changed) => tracing::debug!(letter = %d.letter, changed, "drive link queryable by the AppContainer"),
                Err(e) => {
                    tracing::warn!(letter = %d.letter, error = %e, "could not let the AppContainer query the drive link")
                }
            }
        }

        // Mouse capture (`ClipCursor`/`SetCursorPos`) needs `WINSTA_WRITEATTRIBUTES`, granted
        // to a capability the token carries, never to the container SID; see `winsta`. Not
        // fatal: only cursor confinement depends on it.
        match winsta::remove_container_grants(&[sid.0]) {
            Ok(true) => tracing::info!("removed a legacy window-station ACE of the AppContainer"),
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "could not remove a legacy window-station ACE of the AppContainer"),
        }
        match winsta::allow_cursor().and_then(|g| Ok((g, winsta::cursor_capability_sid()?))) {
            Ok((grant, cap)) => {
                cursor_grant = Some(grant);
                report.capabilities.push(winsta::CURSOR_CAPABILITY.to_owned());
                cap_sids.push(cap);
            }
            Err(e) => tracing::warn!(error = %e, "could not let the AppContainer capture the cursor"),
        }

        report.loopback = sync_loopback(&container_name, crate::loopback_exempt_for(policy))?;

        let wanted_caps = crate::capabilities_for(policy, opts);
        for c in wanted_caps {
            let s = appcontainer::capability_sid(c).map_err(|e| SandboxError::AppContainerFailed {
                stage: AppContainerStage::Capabilities,
                profile: container_name.clone(),
                code: None,
                detail: e.to_string(),
            })?;
            report.capabilities.push(c.name().to_owned());
            cap_sids.push(s);
        }
        caps = cap_sids.iter().map(|s| SID_AND_ATTRIBUTES { Sid: s.0, Attributes: SE_GROUP_ENABLED as u32 }).collect();
        sec_caps = SECURITY_CAPABILITIES {
            AppContainerSid: sid.0,
            Capabilities: if caps.is_empty() { std::ptr::null_mut() } else { caps.as_mut_ptr() },
            CapabilityCount: caps.len() as u32,
            Reserved: 0,
        };
    }

    // 3. stdio: only these handles are inherited (HANDLE_LIST).
    let (out_r, out_w) = inheritable_pipe()?;
    let (err_r, err_w) = inheritable_pipe()?;
    // stdin: NUL, or a pipe when the caller wants to write commands (local servers).
    let (stdin_child, stdin_parent) = if opts.stdin_pipe {
        let (r, w) = inheritable_input_pipe()?;
        (r, Some(w))
    } else {
        (inheritable_nul()?, None)
    };
    let nul = stdin_child;
    let inherit = [raw(&nul), raw(&out_w), raw(&err_w)];
    let job_list = [raw(&job.job)];
    let child_policy: u32 = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;
    let lpac_policy: u32 = PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT;
    let mitigations: u64 = opts.mitigations(policy.profile);

    let restrict_children = !policy.allow_child_processes;
    let count = 2
        + u32::from(restrict_children)
        + u32::from(opts.process_mitigations)
        + u32::from(isolated)
        + u32::from(isolation == IsolationLevel::Lpac);
    let mut attrs = AttrList::new(count)?;
    // SAFETY: every value below outlives CreateProcessW.
    unsafe {
        attrs.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, inherit.as_ptr().cast(), std::mem::size_of_val(&inherit))?;
        attrs.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, job_list.as_ptr().cast(), std::mem::size_of_val(&job_list))?;
        if restrict_children {
            attrs.set(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, (&child_policy as *const u32).cast(), 4)?;
        }
        if opts.process_mitigations {
            attrs.set(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, (&mitigations as *const u64).cast(), 8)?;
        }
        if isolated {
            attrs.set(
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                (&sec_caps as *const SECURITY_CAPABILITIES).cast(),
                std::mem::size_of::<SECURITY_CAPABILITIES>(),
            )?;
        }
        if isolation == IsolationLevel::Lpac {
            attrs.set(PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY, (&lpac_policy as *const u32).cast(), 4)?;
        }
    }

    let mut si = STARTUPINFOEXW::default();
    si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = raw(&nul);
    si.StartupInfo.hStdOutput = raw(&out_w);
    si.StartupInfo.hStdError = raw(&err_w);
    si.lpAttributeList = attrs.ptr();
    let mut pi = PROCESS_INFORMATION::default();

    // 4. CreateProcessW.
    // SAFETY: NUL-terminated buffers; `cmd` is mutable as the API requires;
    // double-NUL UTF-16 environment block; valid attributes.
    let created = unsafe {
        CreateProcessW(
            pcwstr(&app),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            true,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS,
            Some(env_block.as_ptr().cast()),
            pcwstr(&cwd),
            &si.StartupInfo,
            &mut pi,
        )
    };
    drop(attrs);
    // The write ends now belong to the child only.
    drop((out_w, err_w, nul));
    if let Err(e) = created {
        return Err(if isolated {
            SandboxError::AppContainerFailed {
                stage: AppContainerStage::CreateProcess,
                profile: container_name,
                code: Some(e.code().0 as u32),
                detail: format!("CreateProcessW: {}", e.message()),
            }
        } else {
            os_err("CreateProcessW", e)
        });
    }
    // SAFETY: handles returned by CreateProcessW.
    unsafe {
        let _ = CloseHandle(pi.hThread);
    }
    // SAFETY: same; sole owner.
    let process = Arc::new(unsafe { owned(pi.hProcess) });
    drop(caps);
    drop(cap_sids);
    drop(container_sid);

    // 5. Events and async output.
    let (tx, rx) = mpsc::unbounded_channel();
    job::spawn_event_thread(Arc::clone(&job.port), tx)?;
    let stdout = tokio::fs::File::from_std(std::fs::File::from(out_r));
    let stderr = tokio::fs::File::from_std(std::fs::File::from(err_r));
    let stdin = stdin_parent.map(|w| crate::ProcessInput { inner: tokio::fs::File::from_std(std::fs::File::from(w)) });

    tracing::info!(pid = pi.dwProcessId, isolation = ?report.isolation, "game started in sandbox");
    Ok(GameProcess {
        pid: pi.dwProcessId,
        report,
        stdout: Some(ProcessOutput { inner: stdout }),
        stderr: Some(ProcessOutput { inner: stderr }),
        stdin,
        events: Some(rx),
        inner: ProcessInner { process, job: job.job, port: job.port, _cursor_grant: cursor_grant },
    })
}
