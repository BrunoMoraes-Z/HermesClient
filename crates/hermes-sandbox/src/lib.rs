//! Runs a [`LaunchPlan`] confined.
//!
//! See `docs/02-sandbox.md` (§2 Windows, §9 phases) and this crate's `README.md`.
//!
//! What [`Sandbox::spawn`] does on Windows:
//!
//! 1. Validates the plan (absolute paths, environment, command line).
//! 2. **Always** creates a Job Object (kill-on-close; no child processes and UI
//!    restrictions outside the `Off` profile; optional memory limit) with a
//!    completion port for events.
//! 3. `Balanced`/`Strict` profiles: creates/derives the AppContainer profile
//!    `HermesClient.<instance-id>`, grants ACLs to the container SID and builds
//!    `SECURITY_CAPABILITIES` according to the network policy.
//! 4. `CreateProcessW` with `STARTUPINFOEXW`: `JOB_LIST`, `HANDLE_LIST` (only
//!    the stdio pipes), `CHILD_PROCESS_POLICY`, `MITIGATION_POLICY` and
//!    `SECURITY_CAPABILITIES`. The environment is **only** `plan.env`.
//!
//! Linux/macOS: only the `Off` profile (plain process, killed on drop);
//! isolated profiles return [`SandboxError::Unsupported`] (phases F5/F6).
//!
//! User-facing text is never built here: [`SandboxEvent`] and [`SandboxError`]
//! implement [`hermes_core::Localize`] (Fluent ids `sandbox-*`, resources in
//! `locales/`).

use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use hermes_core::launch::LaunchPlan;
use hermes_core::sandbox::{NetworkPolicy, SandboxPolicy, SandboxProfile};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::mpsc;

mod cmdline;
mod ledger;
mod messages;
mod vdrive;

#[cfg(windows)]
mod windows;

pub use crate::cmdline::appcontainer_name;
pub use crate::ledger::{AclGrant, AclLedger, GrantAccess};
pub use crate::vdrive::{DriveMapping, VirtualDrive, VirtualDriveGuard, host_any, map_any, mapping_for};
#[cfg(windows)]
pub use crate::windows::{delete_appcontainer_profile, revoke_ledger};

#[cfg(unix)]
mod unix;

#[cfg(unix)]
use crate::unix as imp;
#[cfg(windows)]
use crate::windows as imp;

/// Crate entry point.
pub struct Sandbox;

/// Whether [`NetworkPolicy::ServerList`] can be enforced on this platform. Until the WFP helper
/// (phase F4) exists it cannot, and [`Sandbox::spawn`] refuses it; launchers should fall back to
/// [`NetworkPolicy::Blocked`] (stricter, never looser) and tell the user.
pub const SERVER_LIST_SUPPORTED: bool = false;

impl Sandbox {
    /// Launches `plan` confined according to `policy`.
    ///
    /// Never silently downgrades the isolation level: if the AppContainer cannot
    /// be set up, returns [`SandboxError::AppContainerFailed`]. After spawning,
    /// use [`GameProcess::check_startup`] to detect early death (e.g. an OpenGL
    /// driver that does not work inside an AppContainer).
    ///
    /// Must be called from within a tokio runtime.
    pub fn spawn(plan: &LaunchPlan, policy: &SandboxPolicy, opts: &SpawnOptions) -> Result<GameProcess, SandboxError> {
        cmdline::validate_plan(plan)?;
        if policy.network == NetworkPolicy::ServerList && policy.profile != SandboxProfile::Off {
            // TODO(F4): ServerList needs WFP filters keyed on the package SID
            // (FWPM_CONDITION_ALE_PACKAGE_ID) installed by an elevated helper
            // service (docs/02-sandbox.md §5.3/§9.5). Fail closed instead of
            // silently switching to AllowAll/Blocked.
            return Err(SandboxError::Unsupported(
                "ServerList network policy (requires WFP + elevated helper service; phase F4)".into(),
            ));
        }
        // `display_command` masks `Arg::Secret`.
        tracing::debug!(
            instance = %plan.instance,
            profile = ?policy.profile,
            command = %plan.display_command(),
            "sandbox spawn"
        );
        imp::spawn(plan, policy, opts)
    }
}

/// Launch options that are not part of the persisted policy.
#[derive(Debug, Clone)]
pub struct SpawnOptions {
    /// Grants `privateNetworkClientServer` (LAN / "Open to LAN"). Only effective
    /// with `NetworkPolicy::AllowAll`. Default: `false` (O-7).
    pub allow_lan: bool,
    /// **Experimental**: LPAC (`ALL_APPLICATION_PACKAGES_OPT_OUT`). Most of
    /// `C:\Windows` becomes unreadable; GPU drivers will probably break.
    pub experimental_lpac: bool,
    /// Applies process mitigations (see [`windows_mitigations`]). Default: `true`.
    pub process_mitigations: bool,
    /// Adds `IMAGE_LOAD_NO_LOW_LABEL` (refuse DLLs the sandboxed process wrote
    /// itself, which carry the Low label) to the mitigations. `None` (default):
    /// the profile decides — on for `Strict`, off for `Balanced`/`Off` (see
    /// [`blocks_low_label_images_by_default`]). Without it the process is still
    /// inside the AppContainer; it only means natives extracted at runtime by
    /// mods (sqlite-jdbc, voice-chat codecs, LWJGL's own extraction) can load.
    /// Ignored when `process_mitigations` is `false`.
    pub block_low_label_images: Option<bool>,
    /// Grants read access to the Java runtime directory (parent of `bin/`).
    /// Default: `true`. If it is already readable by `ALL APPLICATION PACKAGES`
    /// (e.g. `C:\Program Files\Java`) nothing is changed.
    pub grant_java_home: bool,
    /// Applies a **Low** integrity label (`S:(ML;OICI;NW;;;LW)`) to the
    /// `read_write` paths. Default: `false` — measured on Windows 11: an
    /// AppContainer process **can** write into Medium-labeled folders whose DACL
    /// grants its SID, so the label is not needed. Labeling Low would also let
    /// any Low-IL process of the user write there, and would make natives in
    /// those folders unloadable (`IMAGE_LOAD_NO_LOW_LABEL` mitigation).
    pub label_read_write_low: bool,
    /// JSON file where applied ACL grants are recorded (for revocation).
    /// `None`: they are only reported in [`SpawnReport`].
    pub acl_ledger: Option<PathBuf>,
    /// The plan's paths are on this virtual drive (see [`VirtualDrive`]).
    /// ACLs are then applied to the **host** paths (so the ledger stays valid
    /// after the drive is removed), and the container SID also gets
    /// [`GrantAccess::ListOnly`] on the drive root and every folder between it
    /// and each granted path, so `Path.toRealPath()` works.
    pub virtual_drive: Option<DriveMapping>,
    /// Further independent virtual drives the plan uses, e.g. a system JDK
    /// home mapped to its own letter (`Y:\bin\javaw.exe`) so that JDK 24+
    /// can load `java.security` through `toRealPath()`. Treated like
    /// [`SpawnOptions::virtual_drive`]: grants go to host paths, `ListOnly`
    /// on the folders between each drive root and the granted paths.
    pub extra_drives: Vec<DriveMapping>,
}

impl SpawnOptions {
    /// Whether `IMAGE_LOAD_NO_LOW_LABEL` applies to a launch with `profile`.
    pub fn blocks_low_label_images(&self, profile: SandboxProfile) -> bool {
        self.process_mitigations
            && self.block_low_label_images.unwrap_or_else(|| blocks_low_label_images_by_default(profile))
    }

    /// Mitigation bits applied to a launch with `profile` (0 when disabled).
    pub fn mitigations(&self, profile: SandboxProfile) -> u64 {
        if self.process_mitigations { windows_mitigations(self.blocks_low_label_images(profile)) } else { 0 }
    }

    /// Every drive mapping the plan uses (`virtual_drive` first).
    pub fn drives(&self) -> Vec<DriveMapping> {
        self.virtual_drive.iter().chain(&self.extra_drives).cloned().collect()
    }
}

impl Default for SpawnOptions {
    fn default() -> Self {
        Self {
            allow_lan: false,
            experimental_lpac: false,
            process_mitigations: true,
            block_low_label_images: None,
            grant_java_home: true,
            label_read_write_low: false,
            acl_ledger: None,
            virtual_drive: None,
            extra_drives: Vec::new(),
        }
    }
}

/// Mitigations applied through `PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY` when
/// `SpawnOptions::process_mitigations` is `true` (bits from `winbase.h`):
/// force-relocate images, heap-terminate, bottom-up + high-entropy ASLR,
/// extension-point disable, no remote images, strict handle checks explicitly
/// **off** (they crashed LWJGL 2 games, see `cmdline.rs`), plus
/// `IMAGE_LOAD_NO_LOW_LABEL` when `block_low_label_images`.
///
/// Tested with `java -version` and a Java program (JDK 8/21/25) inside the
/// AppContainer — see `README.md`. We do **not** use ACG (JIT), CIG
/// (third-party DLLs), win32k lockdown (window) or font-disable (unvalidated).
pub fn windows_mitigations(block_low_label_images: bool) -> u64 {
    cmdline::mitigations(block_low_label_images)
}

/// Profile default for [`SpawnOptions::block_low_label_images`]: only `Strict`
/// refuses Low-labelled images.
pub fn blocks_low_label_images_by_default(profile: SandboxProfile) -> bool {
    profile == SandboxProfile::Strict
}

/// Isolation level actually applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IsolationLevel {
    /// N0: Job Object only (`Off` profile).
    JobOnly,
    /// N2: AppContainer.
    AppContainer,
    /// N3: LPAC (experimental).
    Lpac,
}

/// What was applied at launch (sandbox report / diagnostics).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnReport {
    pub isolation: IsolationLevel,
    pub appcontainer_name: Option<String>,
    pub appcontainer_sid: Option<String>,
    /// Granted capability names (e.g. `internetClient`).
    pub capabilities: Vec<String>,
    pub job_kill_on_close: bool,
    pub job_active_process_limit: Option<u32>,
    pub job_memory_limit_bytes: Option<u64>,
    pub job_ui_restrictions: Vec<String>,
    pub child_process_restricted: bool,
    pub mitigations: u64,
    /// `IMAGE_LOAD_NO_LOW_LABEL` was applied (DLLs written by the game cannot load).
    #[serde(default)]
    pub low_label_images_blocked: bool,
    /// ACL grants **applied by this launch** (pre-existing ones are not listed;
    /// see the ledger).
    pub acl_grants: Vec<AclGrant>,
    /// Virtual drive the plan runs from, if any.
    #[serde(default)]
    pub virtual_drive: Option<DriveMapping>,
    /// Other virtual drives (e.g. a system JDK home), see [`SpawnOptions::extra_drives`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_drives: Vec<DriveMapping>,
}

/// Job Object (completion port) and process lifecycle events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SandboxEvent {
    /// A process joined the Job (the game itself produces one of these).
    ProcessCreated { pid: u32 },
    /// Attempt to exceed `ActiveProcessLimit` (child process blocked).
    ChildProcessBlocked,
    /// A process in the Job exited.
    ProcessExited { pid: u32 },
    /// Abnormal termination (unhandled exception etc.).
    AbnormalExit { pid: u32 },
    /// Job memory limit reached (`JOB_OBJECT_MSG_JOB_MEMORY_LIMIT`).
    MemoryLimitExceeded { pid: u32 },
    /// No processes left in the Job.
    AllProcessesExited,
    /// Unknown Job message (diagnostics).
    Other { message: u32, pid: u32 },
}

/// Exit code of the main process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitStatus {
    pub code: i64,
}

impl ExitStatus {
    pub fn success(&self) -> bool {
        self.code == 0
    }

    /// Short technical description for well-known NTSTATUS codes (Windows).
    pub fn ntstatus_hint(&self) -> Option<&'static str> {
        cmdline::ntstatus_hint(self.code as u32)
    }
}

/// Stage at which the AppContainer failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppContainerStage {
    Profile,
    Capabilities,
    CreateProcess,
    /// The process was created but died within [`GameProcess::check_startup`]'s window.
    EarlyExit,
}

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("invalid launch plan: {0}")]
    InvalidPlan(String),
    #[error("not supported on this platform/phase: {0}")]
    Unsupported(String),
    #[error("command line too long ({len} characters; Windows limit: 32767)")]
    CommandLineTooLong { len: usize },
    #[error("{op} failed: {message} (code 0x{code:08X})")]
    Os { op: &'static str, code: u32, message: String },
    #[error("failed to adjust ACL of {path}: {message} (code 0x{code:08X})", path = path.display())]
    AclFailed { path: PathBuf, code: u32, message: String },
    #[error("AppContainer failed at stage {stage:?} (profile {profile}): {detail}")]
    AppContainerFailed {
        stage: AppContainerStage,
        profile: String,
        /// HRESULT/Win32/NTSTATUS, when available.
        code: Option<u32>,
        detail: String,
    },
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
}

/// Game output (stdout/stderr), readable asynchronously.
pub struct ProcessOutput {
    inner: imp::OutputInner,
}

impl AsyncRead for ProcessOutput {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

/// Running game process.
///
/// **Dropping it kills the game** (the only Job handle is closed →
/// `KILL_ON_JOB_CLOSE`). Keep the `GameProcess` alive while the instance runs.
pub struct GameProcess {
    pid: u32,
    report: SpawnReport,
    stdout: Option<ProcessOutput>,
    stderr: Option<ProcessOutput>,
    events: Option<mpsc::UnboundedReceiver<SandboxEvent>>,
    inner: imp::ProcessInner,
}

impl GameProcess {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn report(&self) -> &SpawnReport {
        &self.report
    }

    pub fn take_stdout(&mut self) -> Option<ProcessOutput> {
        self.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ProcessOutput> {
        self.stderr.take()
    }

    /// Stream of [`SandboxEvent`]s. Can be taken only once.
    pub fn take_events(&mut self) -> Option<mpsc::UnboundedReceiver<SandboxEvent>> {
        self.events.take()
    }

    /// Waits for the main process to exit.
    pub async fn wait(&self) -> Result<ExitStatus, SandboxError> {
        self.inner.wait().await
    }

    /// Terminates the game and every process in the Job.
    pub fn kill(&self) -> Result<(), SandboxError> {
        self.inner.kill()
    }

    /// Waits up to `window`; if the process exits with a non-zero code within
    /// it while isolated, returns [`SandboxError::AppContainerFailed`] with
    /// `stage = EarlyExit`, so the UI can **explicitly** offer the lower level
    /// (docs §2.5 rule 3). Returns `Ok(None)` if still running, `Ok(Some(status))`
    /// if it exited normally.
    pub async fn check_startup(&self, window: Duration) -> Result<Option<ExitStatus>, SandboxError> {
        let Some(status) = self.inner.wait_timeout(window).await? else {
            return Ok(None);
        };
        let isolated = matches!(self.report.isolation, IsolationLevel::AppContainer | IsolationLevel::Lpac);
        if isolated && !status.success() {
            let hint = status.ntstatus_hint().map(|h| format!(" ({h})")).unwrap_or_default();
            return Err(SandboxError::AppContainerFailed {
                stage: AppContainerStage::EarlyExit,
                profile: self.report.appcontainer_name.clone().unwrap_or_default(),
                code: Some(status.code as u32),
                detail: format!("process exited with code {}{hint} within {:?}; see stderr", status.code, window),
            });
        }
        Ok(Some(status))
    }
}
