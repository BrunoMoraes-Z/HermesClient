//! Linux/macOS: minimal implementation.
//!
//! Only the `Off` profile is supported (plain process with a clean
//! environment, killed when the `GameProcess` is dropped). `Balanced`/`Strict`
//! return [`SandboxError::Unsupported`]: bwrap + Landlock + seccomp (F5) and
//! SBPL (F6) are not implemented yet (docs §3/§4).
//!
//! TODO(F5): without a cgroup there is no child-process or memory limit here.

use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use hermes_core::launch::LaunchPlan;
use hermes_core::sandbox::{SandboxPolicy, SandboxProfile};
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
    ExitStatus, GameProcess, IsolationLevel, ProcessOutput, SandboxError, SandboxEvent, SpawnOptions, SpawnReport,
    cmdline,
};

pub type OutputInner = std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send + Sync>>;
pub type InputInner = std::pin::Pin<Box<dyn tokio::io::AsyncWrite + Send + Sync>>;

pub struct ProcessInner {
    kill_tx: Mutex<Option<oneshot::Sender<()>>>,
    status: watch::Receiver<Option<ExitStatus>>,
}

impl ProcessInner {
    pub async fn wait(&self) -> Result<ExitStatus, SandboxError> {
        let mut rx = self.status.clone();
        let r = rx.wait_for(Option::is_some).await.map_err(|e| SandboxError::Io(std::io::Error::other(e)))?;
        Ok(r.unwrap_or(ExitStatus { code: -1 }))
    }

    pub async fn wait_timeout(&self, d: Duration) -> Result<Option<ExitStatus>, SandboxError> {
        match tokio::time::timeout(d, self.wait()).await {
            Ok(r) => r.map(Some),
            Err(_) => Ok(None),
        }
    }

    /// No capability tokens outside Windows.
    pub fn token_capabilities(&self) -> Result<Vec<String>, SandboxError> {
        Ok(Vec::new())
    }

    /// Linux: `/proc/<pid>/stat` (utime + stime) and `/proc/<pid>/status` (VmRSS, RssAnon).
    pub fn resource_usage(&self, pid: u32) -> Result<crate::ResourceUsage, SandboxError> {
        if !cfg!(target_os = "linux") {
            return Err(SandboxError::Unsupported("process resource usage on this OS".into()));
        }
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
        // Fields after the `(comm)` part; utime/stime are fields 14/15 (1-based) of the line.
        let rest = stat.rsplit_once(')').map(|(_, r)| r).unwrap_or_default();
        let fields: Vec<&str> = rest.split_whitespace().collect();
        let ticks = |i: usize| fields.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        // CLK_TCK is 100 on every mainstream Linux configuration.
        let cpu = Duration::from_millis((ticks(11) + ticks(12)) * 10);
        let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
        let kb = |key: &str| {
            status
                .lines()
                .find_map(|l| l.strip_prefix(key))
                .and_then(|v| v.split_whitespace().next())
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
                * 1024
        };
        Ok(crate::ResourceUsage { cpu_time: cpu, working_set_bytes: kb("VmRSS:"), private_bytes: kb("RssAnon:") })
    }

    pub fn kill(&self) -> Result<(), SandboxError> {
        if let Ok(mut g) = self.kill_tx.lock()
            && let Some(tx) = g.take()
        {
            let _ = tx.send(());
        }
        Ok(())
    }
}

pub fn spawn(plan: &LaunchPlan, policy: &SandboxPolicy, opts: &SpawnOptions) -> Result<GameProcess, SandboxError> {
    if policy.profile != SandboxProfile::Off {
        return Err(SandboxError::Unsupported(
            "isolation on Linux/macOS (bwrap/Landlock/SBPL) is not implemented yet; use the Off profile".into(),
        ));
    }
    let mut cmd = tokio::process::Command::new(&plan.java);
    cmd.args(cmdline::argv(plan))
        .env_clear()
        .envs(&plan.env)
        .current_dir(&plan.cwd)
        .stdin(if opts.stdin_pipe { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;
    let pid = child.id().unwrap_or(0);
    let stdout = child.stdout.take().map(|s| ProcessOutput { inner: Box::pin(s) });
    let stderr = child.stderr.take().map(|s| ProcessOutput { inner: Box::pin(s) });
    let stdin = child.stdin.take().map(|s| crate::ProcessInput { inner: Box::pin(s) });
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    let _ = ev_tx.send(SandboxEvent::ProcessCreated { pid });
    let (kill_tx, kill_rx) = oneshot::channel::<()>();
    let (st_tx, st_rx) = watch::channel(None);
    tokio::spawn(async move {
        let res = tokio::select! {
            r = child.wait() => r,
            _ = kill_rx => { let _ = child.start_kill(); child.wait().await }
        };
        let code = res.ok().and_then(|s| s.code()).map_or(-1, i64::from);
        let _ = ev_tx.send(SandboxEvent::ProcessExited { pid });
        let _ = ev_tx.send(SandboxEvent::AllProcessesExited);
        let _ = st_tx.send(Some(ExitStatus { code }));
    });
    Ok(GameProcess {
        pid,
        report: SpawnReport {
            isolation: IsolationLevel::JobOnly,
            appcontainer_name: None,
            appcontainer_sid: None,
            capabilities: vec![],
            job_kill_on_close: true,
            job_active_process_limit: None,
            job_memory_limit_bytes: None,
            job_ui_restrictions: vec![],
            child_process_restricted: false,
            mitigations: 0,
            low_label_images_blocked: false,
            acl_grants: vec![],
            virtual_drive: None,
            extra_drives: Vec::new(),
            loopback: crate::LoopbackStatus::NotApplicable,
        },
        stdout,
        stderr,
        stdin,
        events: Some(ev_rx),
        inner: ProcessInner { kill_tx: Mutex::new(Some(kill_tx)), status: st_rx },
    })
}
