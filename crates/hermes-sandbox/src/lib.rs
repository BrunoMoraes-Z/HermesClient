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
//!    `SECURITY_CAPABILITIES` according to the network and microphone policy
//!    ([`capabilities_for`]).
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
use hermes_core::sandbox::{NetworkPolicy, Permission, SandboxPolicy, SandboxProfile};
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
pub use crate::windows::{
    capability_sid_string, delete_appcontainer_profile, is_loopback_exempt, remove_legacy_window_station_grants,
    revoke_ledger, set_loopback_exemption,
};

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
    /// Gives the process a stdin pipe (see [`GameProcess::take_stdin`]) instead of `NUL`.
    /// Used by local servers (console commands). Default: `false`.
    pub stdin_pipe: bool,
    /// Lets the process **accept inbound connections** (a server listening on a port): grants
    /// `internetClientServer` and `privateNetworkClientServer`. Only effective with
    /// [`NetworkPolicy::AllowAll`]. Default: `false`. Clients on the same PC can only connect to
    /// a sandboxed listener when the container is loopback-exempt ([`loopback_exempt_for`]; see
    /// `README.md`, "Servers on this PC").
    pub allow_inbound: bool,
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
            stdin_pipe: false,
            allow_inbound: false,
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

/// AppContainer capability granted to the game's token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Capability {
    /// `internetClient` (`S-1-15-3-1`): outbound internet.
    InternetClient,
    /// `internetClientServer` (`S-1-15-3-2`): outbound internet **and inbound connections**
    /// (listening sockets reachable from the internet / public networks).
    InternetClientServer,
    /// `privateNetworkClientServer` (`S-1-15-3-3`): home/corporate network (LAN).
    PrivateNetworkClientServer,
    /// `microphone` device capability (SID derived from the name with
    /// `DeriveCapabilitySidsFromName`): audio capture through the Windows audio service.
    /// Still subject to the Windows microphone privacy settings.
    Microphone,
}

impl Capability {
    /// Capability name as Windows knows it (also reported in [`SpawnReport::capabilities`]).
    pub fn name(self) -> &'static str {
        match self {
            Self::InternetClient => "internetClient",
            Self::InternetClientServer => "internetClientServer",
            Self::PrivateNetworkClientServer => "privateNetworkClientServer",
            Self::Microphone => "microphone",
        }
    }
}

/// Capabilities an isolated (AppContainer/LPAC) launch with `policy` receives. Everything not
/// listed is denied by the AppContainer itself.
///
/// - Network: `internetClient` for [`NetworkPolicy::AllowAll`], plus `privateNetworkClientServer`
///   with [`SpawnOptions::allow_lan`]; with [`SpawnOptions::allow_inbound`] `internetClientServer`
///   and `privateNetworkClientServer`; nothing for `Blocked` (and `ServerList`, which
///   [`Sandbox::spawn`] refuses).
/// - Microphone: only for [`Permission::Allow`]. [`Permission::Ask`] grants nothing (fails
///   closed): a capability is fixed in the token at process creation and there is no broker that
///   could grant it later, so "ask" cannot be honoured for the microphone.
pub fn capabilities_for(policy: &SandboxPolicy, opts: &SpawnOptions) -> Vec<Capability> {
    let mut caps = Vec::new();
    if policy.network == NetworkPolicy::AllowAll {
        caps.push(Capability::InternetClient);
        if opts.allow_inbound {
            caps.push(Capability::InternetClientServer);
        }
        if opts.allow_lan || opts.allow_inbound {
            caps.push(Capability::PrivateNetworkClientServer);
        }
    }
    if policy.microphone == Permission::Allow {
        caps.push(Capability::Microphone);
    }
    caps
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
    /// Granted capability names (e.g. `internetClient`, `microphone`); see [`capabilities_for`].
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
    /// Whether the process can reach servers on this PC (loopback exemption, Windows).
    #[serde(default)]
    pub loopback: LoopbackStatus,
}

/// Servers on this PC (`localhost`, the PC's LAN addresses, Docker/WSL host addresses) as
/// applied at launch; see [`loopback_exempt_for`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum LoopbackStatus {
    /// No AppContainer (`Off` profile, or not Windows): nothing restricts loopback.
    #[default]
    NotApplicable,
    /// The container is loopback-exempt.
    Exempt,
    /// The policy does not allow it: the container is not exempt.
    Blocked,
    /// The policy allows it but the exemption could not be installed (Win32 error `code`, e.g.
    /// `5` = access denied for accounts that may not change the firewall's exemption list).
    /// The game runs without it.
    Failed { code: u32 },
}

/// Whether an isolated launch with `policy` exempts the instance's AppContainer from loopback
/// isolation: [`SandboxPolicy::loopback`] is [`Permission::Allow`] and the network is
/// [`NetworkPolicy::AllowAll`] (Strict's server list and "Blocked" never get it). Without the
/// exemption an AppContainer cannot connect to any address of its own PC, in either direction.
pub fn loopback_exempt_for(policy: &SandboxPolicy) -> bool {
    policy.profile != SandboxProfile::Off
        && policy.network == NetworkPolicy::AllowAll
        && policy.loopback == Permission::Allow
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

/// Process stdin (only with [`SpawnOptions::stdin_pipe`]), writable asynchronously.
/// Dropping it closes the pipe (the process reads EOF).
pub struct ProcessInput {
    inner: imp::InputInner,
}

impl tokio::io::AsyncWrite for ProcessInput {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// CPU and memory counters of the main process (see [`GameProcess::resource_usage`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceUsage {
    /// User + kernel CPU time consumed so far (sum over all cores).
    pub cpu_time: Duration,
    /// Working set (resident memory), bytes.
    pub working_set_bytes: u64,
    /// Private committed memory, bytes.
    pub private_bytes: u64,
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
    stdin: Option<ProcessInput>,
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

    /// stdin pipe; `None` unless spawned with [`SpawnOptions::stdin_pipe`] (or already taken).
    pub fn take_stdin(&mut self) -> Option<ProcessInput> {
        self.stdin.take()
    }

    /// CPU time and memory of the main process right now. Sample it periodically and
    /// divide the CPU time delta by the wall time (and core count) for a percentage.
    /// Windows: `GetProcessTimes` + `GetProcessMemoryInfo`; Linux: `/proc/<pid>`;
    /// elsewhere [`SandboxError::Unsupported`].
    pub fn resource_usage(&self) -> Result<ResourceUsage, SandboxError> {
        self.inner.resource_usage(self.pid)
    }

    /// Stream of [`SandboxEvent`]s. Can be taken only once.
    pub fn take_events(&mut self) -> Option<mpsc::UnboundedReceiver<SandboxEvent>> {
        self.events.take()
    }

    /// Waits for the main process to exit.
    pub async fn wait(&self) -> Result<ExitStatus, SandboxError> {
        self.inner.wait().await
    }

    /// Capability SIDs actually present in the process token (Windows `TokenCapabilities`;
    /// empty elsewhere and for the `Off` profile). Diagnostics: compare with
    /// [`SpawnReport::capabilities`] and [`capability_sid_string`] (Windows).
    pub fn token_capabilities(&self) -> Result<Vec<String>, SandboxError> {
        self.inner.token_capabilities()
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

#[cfg(test)]
mod tests {
    use hermes_core::instance::{PermissionOverrides, SandboxSettings};
    use hermes_core::sandbox::{NetworkPolicy, Permission, SandboxPolicy, SandboxProfile};

    use super::{Capability, SpawnOptions, capabilities_for, loopback_exempt_for};

    fn caps(settings: &SandboxSettings, lan: bool) -> Vec<Capability> {
        capabilities_for(&settings.resolve(), &SpawnOptions { allow_lan: lan, ..SpawnOptions::default() })
    }

    #[test]
    fn profile_defaults_grant_no_microphone() {
        let balanced = SandboxSettings { profile: SandboxProfile::Balanced, ..Default::default() };
        assert_eq!(caps(&balanced, false), vec![Capability::InternetClient]);
        assert_eq!(caps(&balanced, true), vec![Capability::InternetClient, Capability::PrivateNetworkClientServer]);
        let mut strict = SandboxPolicy::for_profile(SandboxProfile::Strict);
        strict.network = NetworkPolicy::Blocked;
        assert!(capabilities_for(&strict, &SpawnOptions::default()).is_empty());
    }

    #[test]
    fn microphone_override_adds_the_capability_only_when_allowed() {
        for profile in [SandboxProfile::Balanced, SandboxProfile::Strict] {
            let mut s = SandboxSettings { profile, ..Default::default() };
            s.overrides.network = Some(NetworkPolicy::Blocked);
            s.overrides.microphone = Some(Permission::Allow);
            assert_eq!(caps(&s, false), vec![Capability::Microphone], "{profile:?}");
            s.overrides.microphone = Some(Permission::Deny);
            assert!(caps(&s, false).is_empty(), "{profile:?}");
            // "Ask" cannot be brokered for a token capability: fail closed.
            s.overrides.microphone = Some(Permission::Ask);
            assert!(caps(&s, false).is_empty(), "{profile:?}");
        }
    }

    #[test]
    fn network_override_on_strict_grants_internet() {
        let s = SandboxSettings {
            profile: SandboxProfile::Strict,
            overrides: PermissionOverrides {
                network: Some(NetworkPolicy::AllowAll),
                microphone: Some(Permission::Allow),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(caps(&s, false), vec![Capability::InternetClient, Capability::Microphone]);
        assert!(!s.resolve().allow_child_processes);
    }

    #[test]
    fn capability_names_match_windows() {
        assert_eq!(Capability::InternetClient.name(), "internetClient");
        assert_eq!(Capability::PrivateNetworkClientServer.name(), "privateNetworkClientServer");
        assert_eq!(Capability::Microphone.name(), "microphone");
        assert_eq!(Capability::InternetClientServer.name(), "internetClientServer");
    }

    #[test]
    fn inbound_adds_server_capabilities_only_with_network() {
        let opts = SpawnOptions { allow_inbound: true, ..SpawnOptions::default() };
        let allow = SandboxPolicy::for_profile(SandboxProfile::Balanced);
        assert_eq!(
            capabilities_for(&allow, &opts),
            vec![Capability::InternetClient, Capability::InternetClientServer, Capability::PrivateNetworkClientServer]
        );
        let mut blocked = allow.clone();
        blocked.network = NetworkPolicy::Blocked;
        assert!(capabilities_for(&blocked, &opts).is_empty());
        let both = SpawnOptions { allow_lan: true, ..opts };
        assert_eq!(capabilities_for(&allow, &both).len(), 3, "no duplicate LAN capability");
    }

    #[test]
    fn loopback_exemption_needs_allow_and_open_network() {
        let balanced = SandboxPolicy::for_profile(SandboxProfile::Balanced);
        assert!(loopback_exempt_for(&balanced));
        assert!(!loopback_exempt_for(&SandboxPolicy::for_profile(SandboxProfile::Strict)));
        // No container, nothing to exempt.
        assert!(!loopback_exempt_for(&SandboxPolicy::for_profile(SandboxProfile::Off)));
        for (network, loopback) in [
            (NetworkPolicy::Blocked, Permission::Allow),
            (NetworkPolicy::ServerList, Permission::Allow),
            (NetworkPolicy::AllowAll, Permission::Ask),
            (NetworkPolicy::AllowAll, Permission::Deny),
        ] {
            let p = SandboxPolicy { network: network.clone(), loopback, ..balanced.clone() };
            assert!(!loopback_exempt_for(&p), "{network:?} {loopback:?}");
        }
        let mut strict = SandboxSettings { profile: SandboxProfile::Strict, ..Default::default() };
        strict.overrides.network = Some(NetworkPolicy::AllowAll);
        assert!(!loopback_exempt_for(&strict.resolve()), "Strict stays strict unless loopback is overridden too");
        strict.overrides.loopback = Some(Permission::Allow);
        assert!(loopback_exempt_for(&strict.resolve()));
    }
}
