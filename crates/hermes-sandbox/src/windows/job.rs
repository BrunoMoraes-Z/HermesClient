//! Job Object (docs §2.1.4) + completion port for events.

use std::os::windows::io::OwnedHandle;
use std::sync::Arc;

use hermes_core::sandbox::{Permission, SandboxPolicy, SandboxProfile};
use tokio::sync::mpsc;
use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows::Win32::System::IO::{
    CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED, PostQueuedCompletionStatus,
};
use windows::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_UILIMIT, JOB_OBJECT_UILIMIT_DESKTOP,
    JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS,
    JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
    JOB_OBJECT_UILIMIT_WRITECLIPBOARD, JOBOBJECT_ASSOCIATE_COMPLETION_PORT, JOBOBJECT_BASIC_UI_RESTRICTIONS,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectAssociateCompletionPortInformation, JobObjectBasicUIRestrictions,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::core::PCWSTR;

use super::util::{os_err, owned, raw};
use crate::{SandboxError, SandboxEvent};

// JOB_OBJECT_MSG_* (winnt.h)
const MSG_ACTIVE_PROCESS_LIMIT: u32 = 3;
const MSG_ACTIVE_PROCESS_ZERO: u32 = 4;
const MSG_NEW_PROCESS: u32 = 6;
const MSG_EXIT_PROCESS: u32 = 7;
const MSG_ABNORMAL_EXIT_PROCESS: u32 = 8;
const MSG_PROCESS_MEMORY_LIMIT: u32 = 9;
const MSG_JOB_MEMORY_LIMIT: u32 = 10;

const KEY_JOB: usize = 1;
const KEY_SHUTDOWN: usize = 2;

pub struct JobConfig {
    pub limits: JOB_OBJECT_LIMIT,
    pub active_process_limit: Option<u32>,
    pub memory_limit_bytes: Option<u64>,
    pub ui: JOB_OBJECT_UILIMIT,
}

impl JobConfig {
    pub fn for_policy(policy: &SandboxPolicy) -> Self {
        let mut limits = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        let active_process_limit = (!policy.allow_child_processes).then_some(1);
        if active_process_limit.is_some() {
            limits |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        }
        let memory_limit_bytes = policy.memory_limit_mb.map(|mb| mb.saturating_mul(1024 * 1024));
        if memory_limit_bytes.is_some() {
            limits |= JOB_OBJECT_LIMIT_JOB_MEMORY;
        }
        let ui = match policy.profile {
            SandboxProfile::Off => JOB_OBJECT_UILIMIT(0),
            SandboxProfile::Balanced | SandboxProfile::Strict => {
                let mut ui = JOB_OBJECT_UILIMIT_GLOBALATOMS
                    | JOB_OBJECT_UILIMIT_DESKTOP
                    | JOB_OBJECT_UILIMIT_EXITWINDOWS
                    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS;
                if policy.profile == SandboxProfile::Strict {
                    // Exclusive fullscreen changes the resolution: Strict only (§2.1.4).
                    ui |= JOB_OBJECT_UILIMIT_DISPLAYSETTINGS;
                }
                if policy.profile == SandboxProfile::Strict || policy.clipboard == Permission::Deny {
                    // `HANDLES` also makes `GetClipboardData` fail (`ERROR_INVALID_HANDLE`: the
                    // data handle belongs to the process that copied), so it only comes with the
                    // clipboard limits; measured in `tests/clipboard.rs`. Without it, UIPI still
                    // stops the Low-IL container from messaging or hooking higher-IL windows.
                    ui |= JOB_OBJECT_UILIMIT_HANDLES
                        | JOB_OBJECT_UILIMIT_READCLIPBOARD
                        | JOB_OBJECT_UILIMIT_WRITECLIPBOARD;
                }
                ui
            }
        };
        Self { limits, active_process_limit, memory_limit_bytes, ui }
    }

    pub fn ui_names(&self) -> Vec<String> {
        [
            (JOB_OBJECT_UILIMIT_HANDLES, "handles"),
            (JOB_OBJECT_UILIMIT_GLOBALATOMS, "global-atoms"),
            (JOB_OBJECT_UILIMIT_DESKTOP, "desktop"),
            (JOB_OBJECT_UILIMIT_EXITWINDOWS, "exit-windows"),
            (JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, "system-parameters"),
            (JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, "display-settings"),
            (JOB_OBJECT_UILIMIT_READCLIPBOARD, "read-clipboard"),
            (JOB_OBJECT_UILIMIT_WRITECLIPBOARD, "write-clipboard"),
        ]
        .into_iter()
        .filter(|(f, _)| self.ui.0 & f.0 != 0)
        .map(|(_, n)| n.to_owned())
        .collect()
    }
}

pub struct Job {
    pub job: OwnedHandle,
    pub port: Arc<OwnedHandle>,
}

pub fn create(cfg: &JobConfig) -> Result<Job, SandboxError> {
    // SAFETY: anonymous job; NULL lpJobAttributes ⇒ non-inheritable handle.
    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(|e| os_err("CreateJobObjectW", e))?;
    // SAFETY: freshly created handle with no other owner.
    let job = unsafe { owned(job) };

    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = cfg.limits;
    if let Some(n) = cfg.active_process_limit {
        info.BasicLimitInformation.ActiveProcessLimit = n;
    }
    if let Some(bytes) = cfg.memory_limit_bytes {
        info.JobMemoryLimit = usize::try_from(bytes).unwrap_or(usize::MAX);
    }
    // SAFETY: struct has the right size for the class.
    unsafe {
        SetInformationJobObject(
            raw(&job),
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    }
    .map_err(|e| os_err("SetInformationJobObject(ExtendedLimit)", e))?;

    if cfg.ui.0 != 0 {
        let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictionsClass: cfg.ui };
        // SAFETY: same as above.
        unsafe {
            SetInformationJobObject(
                raw(&job),
                JobObjectBasicUIRestrictions,
                (&ui as *const JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            )
        }
        .map_err(|e| os_err("SetInformationJobObject(UIRestrictions)", e))?;
    }

    // SAFETY: creates a new port (no associated file).
    let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, None, 0, 1) }
        .map_err(|e| os_err("CreateIoCompletionPort", e))?;
    // SAFETY: freshly created handle.
    let port = unsafe { owned(port) };
    let assoc = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
        CompletionKey: KEY_JOB as *mut core::ffi::c_void,
        CompletionPort: raw(&port),
    };
    // SAFETY: same as above.
    unsafe {
        SetInformationJobObject(
            raw(&job),
            JobObjectAssociateCompletionPortInformation,
            (&assoc as *const JOBOBJECT_ASSOCIATE_COMPLETION_PORT).cast(),
            std::mem::size_of::<JOBOBJECT_ASSOCIATE_COMPLETION_PORT>() as u32,
        )
    }
    .map_err(|e| os_err("SetInformationJobObject(CompletionPort)", e))?;

    Ok(Job { job, port: Arc::new(port) })
}

/// Thread translating completion port messages into [`SandboxEvent`]s.
/// Ends on `ACTIVE_PROCESS_ZERO` or when [`stop_events`] is called.
pub fn spawn_event_thread(port: Arc<OwnedHandle>, tx: mpsc::UnboundedSender<SandboxEvent>) -> Result<(), SandboxError> {
    std::thread::Builder::new()
        .name("hermes-sandbox-job".into())
        .spawn(move || {
            loop {
                let mut msg = 0u32;
                let mut key = 0usize;
                let mut ov: *mut OVERLAPPED = std::ptr::null_mut();
                // SAFETY: port is valid while the Arc lives.
                let r = unsafe { GetQueuedCompletionStatus(raw(&port), &mut msg, &mut key, &mut ov, u32::MAX) };
                if r.is_err() || key == KEY_SHUTDOWN {
                    break;
                }
                if key != KEY_JOB {
                    continue;
                }
                // For Job messages, lpOverlapped carries the PID.
                let pid = ov as usize as u32;
                let ev = match msg {
                    MSG_NEW_PROCESS => SandboxEvent::ProcessCreated { pid },
                    MSG_ACTIVE_PROCESS_LIMIT => SandboxEvent::ChildProcessBlocked,
                    MSG_EXIT_PROCESS => SandboxEvent::ProcessExited { pid },
                    MSG_ABNORMAL_EXIT_PROCESS => SandboxEvent::AbnormalExit { pid },
                    MSG_JOB_MEMORY_LIMIT | MSG_PROCESS_MEMORY_LIMIT => SandboxEvent::MemoryLimitExceeded { pid },
                    MSG_ACTIVE_PROCESS_ZERO => SandboxEvent::AllProcessesExited,
                    other => SandboxEvent::Other { message: other, pid },
                };
                if matches!(ev, SandboxEvent::ChildProcessBlocked) {
                    tracing::warn!("sandbox: child process blocked by the Job Object");
                }
                let done = matches!(ev, SandboxEvent::AllProcessesExited);
                let _ = tx.send(ev);
                if done {
                    break;
                }
            }
        })
        .map(|_| ())
        .map_err(SandboxError::Io)
}

pub fn stop_events(port: &OwnedHandle) {
    // SAFETY: valid port; packet without OVERLAPPED.
    let _ = unsafe { PostQueuedCompletionStatus(raw(port), 0, KEY_SHUTDOWN, None) };
}
