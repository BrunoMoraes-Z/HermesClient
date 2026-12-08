//! Running a local server: start (with pre-flight checks), console input, parsed console
//! output, graceful stop (`stop`, wait, then kill), restart, crash detection and CPU/RAM
//! sampling.
//!
//! [`RunningServer::spawn`] is the low-level entry (any [`SpawnRequest`]; tests use a fake
//! server process). [`start_command`] builds the request for a [`ServerConfig`]:
//! `java -Xms.. -Xmx.. -Dfile.encoding=UTF-8 .. [extra flags] (-jar <jar> | @<args file>) nogui [args]`.
//! [`ServerManager`] keeps one [`RunningServer`] per server id.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use hermes_core::{InstanceId, Localize, LogLevel, Message};
use hermes_sandbox::{ProcessInput, SandboxEvent};
use hermes_servers::log_line::{LogLine, LogParser};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch};

use crate::error::{LocalServerError, Result};
use crate::java::ServerRuntime;
use crate::properties::Properties;
use crate::server::{LaunchTarget, ServerConfig, ServerIsolation};
use crate::spawn::{SpawnRequest, Spawned, scratch_dirs, server_identity, spawn};

/// Console lines kept for the crash report tail.
pub const LOG_TAIL_LINES: usize = 200;
/// Longest console line accepted (longer lines are truncated).
pub const MAX_LINE_BYTES: usize = 64 * 1024;

/// Lifecycle of a running server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerState {
    /// Process started, world not loaded yet.
    Starting,
    /// `Done (…)! For help, type "help"` seen.
    Running,
    /// `stop` sent (or kill requested).
    Stopping,
    /// Process exited.
    Stopped,
}

/// How the process ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitReport {
    pub code: i64,
    /// Hermes asked it to stop (`stop` command or kill).
    pub requested: bool,
    /// It had to be killed (stop timeout or explicit kill).
    pub killed: bool,
    /// Exited on its own with a non-zero code, or before finishing startup.
    pub crashed: bool,
    /// Reached [`ServerState::Running`].
    pub was_ready: bool,
    /// Last console lines (plain text).
    pub log_tail: Vec<String>,
    /// A `crash-reports/*.txt` written during this run.
    pub crash_report: Option<PathBuf>,
    pub uptime: Duration,
}

impl Localize for ExitReport {
    fn message(&self) -> Message {
        let id = if self.crashed {
            "localserver-exit-crashed"
        } else if self.killed {
            "localserver-exit-killed"
        } else {
            "localserver-exit-stopped"
        };
        Message::new(id).arg("code", self.code)
    }
}

/// Something the UI shows.
#[derive(Debug, Clone)]
pub enum ServerEvent {
    /// A parsed console line (stdout and stderr).
    Log(LogLine),
    State(ServerState),
    /// Startup finished; `elapsed` since the process started.
    Ready {
        elapsed: Duration,
    },
    /// The port could not be bound (vanilla prints `**** FAILED TO BIND TO PORT!`).
    PortBindFailed,
    Sandbox(SandboxEvent),
    Exited(ExitReport),
}

/// CPU/RAM sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResourceSample {
    /// Share of the whole machine since the previous sample (0–100; 100 = every core busy).
    pub cpu_percent: f32,
    pub working_set_bytes: u64,
    pub private_bytes: u64,
}

struct Shared {
    tail: Mutex<VecDeque<String>>,
    requested: Mutex<bool>,
    killed: Mutex<bool>,
    last_cpu: Mutex<Option<(Instant, Duration)>>,
}

/// A started server. Dropping it kills the process (Job Object).
pub struct RunningServer {
    spawned: Arc<Spawned>,
    stdin: tokio::sync::Mutex<Option<ProcessInput>>,
    state: watch::Receiver<ServerState>,
    state_tx: Arc<watch::Sender<ServerState>>,
    events: Mutex<Option<mpsc::UnboundedReceiver<ServerEvent>>>,
    exit: watch::Receiver<Option<ExitReport>>,
    shared: Arc<Shared>,
    pid: u32,
}

fn emit(tx: &mpsc::UnboundedSender<ServerEvent>, e: ServerEvent) {
    let _ = tx.send(e);
}

impl RunningServer {
    /// Spawns `req` (with a stdin pipe) and starts the output/exit monitors. `server_dir` is
    /// searched for crash reports.
    pub fn spawn(mut req: SpawnRequest, server_dir: &Path) -> Result<Self> {
        req.stdin = true;
        let started = Instant::now();
        let started_wall = SystemTime::now();
        let mut spawned = spawn(&req)?;
        let stdout = spawned.process.take_stdout();
        let stderr = spawned.process.take_stderr();
        let stdin = spawned.process.take_stdin();
        let sandbox_events = spawned.process.take_events();
        let pid = spawned.process.pid();
        let spawned = Arc::new(spawned);
        let (tx, rx) = mpsc::unbounded_channel();
        let (state_tx, state_rx) = watch::channel(ServerState::Starting);
        let state_tx = Arc::new(state_tx);
        let (exit_tx, exit_rx) = watch::channel(None);
        let shared = Arc::new(Shared {
            tail: Mutex::new(VecDeque::new()),
            requested: Mutex::new(false),
            killed: Mutex::new(false),
            last_cpu: Mutex::new(None),
        });
        emit(&tx, ServerEvent::State(ServerState::Starting));

        // Console readers (stdout + stderr share one parser so continuations attach correctly).
        let parser = Arc::new(Mutex::new(LogParser::new()));
        let ready_seen = Arc::new(Mutex::new(false));
        let mut readers = Vec::new();
        for out in [stdout, stderr].into_iter().flatten() {
            let (tx, parser, shared, state_tx, ready_seen) =
                (tx.clone(), parser.clone(), shared.clone(), state_tx.clone(), ready_seen.clone());
            readers.push(tokio::spawn(async move {
                let mut reader = BufReader::new(out);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match read_line_capped(&mut reader, &mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let raw = String::from_utf8_lossy(&buf);
                    let raw = raw.trim_end_matches(['\r', '\n']);
                    let line = parser.lock().ok().and_then(|mut p| p.push(raw));
                    let Some(line) = line else { continue };
                    let plain = line.plain();
                    if let Ok(mut t) = shared.tail.lock() {
                        if t.len() >= LOG_TAIL_LINES {
                            t.pop_front();
                        }
                        t.push_back(plain.clone());
                    }
                    let done = is_done_line(&plain);
                    let bind_failed = plain.contains("FAILED TO BIND TO PORT");
                    emit(&tx, ServerEvent::Log(line));
                    if done && ready_seen.lock().map(|mut r| !std::mem::replace(&mut *r, true)).unwrap_or(false) {
                        if *state_tx.borrow() == ServerState::Starting {
                            let _ = state_tx.send(ServerState::Running);
                            emit(&tx, ServerEvent::State(ServerState::Running));
                        }
                        emit(&tx, ServerEvent::Ready { elapsed: started.elapsed() });
                    }
                    if bind_failed {
                        emit(&tx, ServerEvent::PortBindFailed);
                    }
                }
            }));
        }
        if let Some(mut ev) = sandbox_events {
            let tx = tx.clone();
            tokio::spawn(async move {
                while let Some(e) = ev.recv().await {
                    emit(&tx, ServerEvent::Sandbox(e));
                }
            });
        }
        // Exit monitor.
        {
            let (spawned, shared, state_tx) = (spawned.clone(), shared.clone(), state_tx.clone());
            let dir = server_dir.to_path_buf();
            let ready_seen = ready_seen.clone();
            tokio::spawn(async move {
                let code = spawned.process.wait().await.map(|s| s.code).unwrap_or(-1);
                for r in readers {
                    let _ = tokio::time::timeout(Duration::from_secs(5), r).await;
                }
                let requested = shared.requested.lock().map(|g| *g).unwrap_or(false);
                let killed = shared.killed.lock().map(|g| *g).unwrap_or(false);
                let was_ready = ready_seen.lock().map(|g| *g).unwrap_or(false);
                let report = ExitReport {
                    code,
                    requested,
                    killed,
                    crashed: !requested && (code != 0 || !was_ready),
                    was_ready,
                    log_tail: shared.tail.lock().map(|t| t.iter().cloned().collect()).unwrap_or_default(),
                    crash_report: newest_crash_report(&dir, started_wall),
                    uptime: started.elapsed(),
                };
                let _ = state_tx.send(ServerState::Stopped);
                emit(&tx, ServerEvent::State(ServerState::Stopped));
                emit(&tx, ServerEvent::Exited(report.clone()));
                let _ = exit_tx.send(Some(report));
            });
        }
        Ok(Self {
            spawned,
            stdin: tokio::sync::Mutex::new(stdin),
            state: state_rx,
            state_tx,
            events: Mutex::new(Some(rx)),
            exit: exit_rx,
            shared,
            pid,
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn state(&self) -> ServerState {
        *self.state.borrow()
    }

    /// Watch the state (the UI can `changed().await` on it).
    pub fn watch_state(&self) -> watch::Receiver<ServerState> {
        self.state.clone()
    }

    /// The event stream. Can be taken once.
    pub fn take_events(&self) -> Option<mpsc::UnboundedReceiver<ServerEvent>> {
        self.events.lock().ok().and_then(|mut e| e.take())
    }

    /// Sandbox report (isolation, capabilities) of the process.
    pub fn report(&self) -> &hermes_sandbox::SpawnReport {
        self.spawned.process.report()
    }

    /// Sends one console command (a single line; a leading `/` is removed).
    pub async fn send_command(&self, command: &str) -> Result<()> {
        let cmd = command.trim();
        let cmd = cmd.strip_prefix('/').unwrap_or(cmd);
        if cmd.is_empty() || cmd.contains(['\n', '\r', '\0']) || cmd.len() > 32 * 1024 {
            return Err(LocalServerError::invalid("command", "must be a single non-empty line"));
        }
        if self.state() == ServerState::Stopped {
            return Err(LocalServerError::NotRunning);
        }
        let mut guard = self.stdin.lock().await;
        let stdin = guard.as_mut().ok_or(LocalServerError::NotRunning)?;
        let line = format!("{cmd}\n");
        let io = |e| LocalServerError::Io { path: PathBuf::from("<server stdin>"), source: e };
        stdin.write_all(line.as_bytes()).await.map_err(io)?;
        stdin.flush().await.map_err(io)?;
        Ok(())
    }

    /// Graceful stop: sends `stop` (`end` for very old servers is not needed: every version
    /// since Classic accepts `stop`), waits up to `timeout`, then kills the process tree.
    pub async fn stop(&self, timeout: Duration) -> ExitReport {
        if let Ok(mut r) = self.shared.requested.lock() {
            *r = true;
        }
        if self.state() != ServerState::Stopped {
            let _ = self.state_tx.send(ServerState::Stopping);
            if self.send_command("stop").await.is_err() {
                tracing::debug!("could not send `stop`; killing");
            }
        }
        match tokio::time::timeout(timeout, self.wait()).await {
            Ok(r) => r,
            Err(_) => {
                tracing::warn!(pid = self.pid, "server did not stop in time; killing it");
                self.kill();
                self.wait().await
            }
        }
    }

    /// Kills the process (and anything in its Job) immediately.
    pub fn kill(&self) {
        if let Ok(mut r) = self.shared.requested.lock() {
            *r = true;
        }
        if let Ok(mut k) = self.shared.killed.lock() {
            *k = true;
        }
        let _ = self.state_tx.send(ServerState::Stopping);
        if let Err(e) = self.spawned.process.kill() {
            tracing::warn!(error = %e, "kill failed");
        }
    }

    /// Waits for the process to exit.
    pub async fn wait(&self) -> ExitReport {
        let mut rx = self.exit.clone();
        loop {
            if let Some(r) = rx.borrow().clone() {
                return r;
            }
            if rx.changed().await.is_err() {
                return rx.borrow().clone().unwrap_or(ExitReport {
                    code: -1,
                    requested: false,
                    killed: false,
                    crashed: true,
                    was_ready: false,
                    log_tail: Vec::new(),
                    crash_report: None,
                    uptime: Duration::ZERO,
                });
            }
        }
    }

    /// The exit report once the process ended.
    pub fn exit_report(&self) -> Option<ExitReport> {
        self.exit.borrow().clone()
    }

    /// CPU/RAM since the previous call (the first call reports CPU since start).
    pub fn sample(&self) -> Result<ResourceSample> {
        let usage = self.spawned.process.resource_usage()?;
        let now = Instant::now();
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f32;
        let mut last = self.shared.last_cpu.lock().map_err(|_| LocalServerError::NotRunning)?;
        let cpu_percent = match *last {
            Some((t, cpu)) => {
                let wall = now.duration_since(t).as_secs_f32();
                if wall > 0.0 {
                    (usage.cpu_time.saturating_sub(cpu).as_secs_f32() / wall / cores * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                }
            }
            None => 0.0,
        };
        *last = Some((now, usage.cpu_time));
        Ok(ResourceSample {
            cpu_percent,
            working_set_bytes: usage.working_set_bytes,
            private_bytes: usage.private_bytes,
        })
    }
}

async fn read_line_capped<R: tokio::io::AsyncBufRead + Unpin>(r: &mut R, out: &mut Vec<u8>) -> std::io::Result<usize> {
    let mut total = 0;
    loop {
        let buf = r.fill_buf().await?;
        if buf.is_empty() {
            return Ok(total);
        }
        let (take, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (buf.len(), false),
        };
        let room = MAX_LINE_BYTES.saturating_sub(out.len());
        out.extend_from_slice(&buf[..take.min(room)]);
        r.consume(take);
        total += take;
        if done {
            return Ok(total);
        }
    }
}

/// `Done (3.123s)! For help, type "help"` (vanilla 1.7+, Paper, Forge, Fabric) or the older
/// `Done (3,123s)! For help, type "help" or "?"`.
pub fn is_done_line(plain: &str) -> bool {
    plain.contains("Done (") && plain.contains("For help, type")
}

fn newest_crash_report(dir: &Path, since: SystemTime) -> Option<PathBuf> {
    let rd = std::fs::read_dir(dir.join("crash-reports")).ok()?;
    rd.flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?.modified().ok()?;
            (m >= since).then(|| (m, e.path()))
        })
        .max_by_key(|(m, _)| *m)
        .map(|(_, p)| p)
}

/// Ports the server will bind: `server-port` and, when enabled, `query.port` / `rcon.port`.
pub fn ports_to_bind(props: &Properties) -> Vec<u16> {
    let port = |k: &str, d: u16| props.get(k).and_then(|v| v.trim().parse::<u16>().ok()).unwrap_or(d);
    let on = |k: &str| props.get(k).is_some_and(|v| v.trim() == "true");
    let mut v = vec![port("server-port", 25565)];
    if on("enable-query") {
        v.push(port("query.port", 25565));
    }
    if on("enable-rcon") {
        v.push(port("rcon.port", 25575));
    }
    v.dedup();
    v
}

/// Whether `port` cannot be bound right now on `ip` (empty = all interfaces), TCP.
pub fn port_in_use(ip: Option<&str>, port: u16) -> bool {
    let addr: std::net::IpAddr =
        ip.filter(|s| !s.trim().is_empty()).and_then(|s| s.trim().parse().ok()).unwrap_or([0, 0, 0, 0].into());
    std::net::TcpListener::bind((addr, port)).is_err()
}

/// First port of the server that is already taken.
pub fn first_busy_port(props: &Properties) -> Option<u16> {
    let ip = props.get("server-ip");
    ports_to_bind(props).into_iter().find(|p| port_in_use(ip, *p))
}

/// Builds the start command of an installed server (pre-flight checks included: installed,
/// EULA when `eula_required`, ports free).
pub fn start_command(
    cfg: &ServerConfig,
    server_dir: &Path,
    runtime: &ServerRuntime,
    data_root: &Path,
    eula_required: bool,
) -> Result<SpawnRequest> {
    let launch = cfg.launch.as_ref().ok_or(LocalServerError::NotInstalled)?;
    if eula_required && !crate::eula::eula_accepted(server_dir)? {
        return Err(LocalServerError::EulaNotAccepted);
    }
    let props = Properties::load(&server_dir.join("server.properties"))?;
    if let Some(port) = first_busy_port(&props) {
        return Err(LocalServerError::PortInUse { port });
    }
    let (home, tmp) = scratch_dirs(server_dir)?;
    let mut args = hermes_java::memory_flags(cfg.java.min_memory_mb, cfg.java.max_memory_mb, runtime.major, None);
    args.extend([
        "-Dfile.encoding=UTF-8".to_owned(),
        "-Dstdout.encoding=UTF-8".to_owned(),
        "-Dstderr.encoding=UTF-8".to_owned(),
        format!("-Djava.io.tmpdir={}", tmp.display()),
        format!("-Duser.home={}", home.display()),
    ]);
    let sanitized = hermes_java::sanitize_jvm_args(&cfg.java.extra_args, server_dir);
    for r in &sanitized.removed {
        tracing::warn!(arg = %r.arg, "removed unsafe JVM argument");
    }
    args.extend(sanitized.kept);
    match launch {
        LaunchTarget::Jar { jar } => {
            let jar = crate::catalog::safe_file_name(jar)?;
            args.push("-jar".into());
            args.push(server_dir.join(jar).display().to_string());
        }
        LaunchTarget::ArgsFile { windows, unix } => {
            let rel = if cfg!(windows) { windows } else { unix };
            let rel =
                crate::install::safe_entry_path(rel).ok_or_else(|| LocalServerError::invalid("args file", rel))?;
            args.push(format!("@{}", server_dir.join(rel).display()));
        }
    }
    args.push("nogui".into());
    args.extend(cfg.java.server_args.iter().filter(|a| !a.contains(['\n', '\0'])).cloned());
    let max = u64::from(cfg.java.max_memory_mb.max(256));
    Ok(SpawnRequest {
        identity: server_identity(&cfg.id),
        program: runtime.java.clone(),
        args,
        cwd: server_dir.to_path_buf(),
        read_write: vec![server_dir.to_path_buf()],
        read_only: Vec::new(),
        env: BTreeMap::new(),
        isolation: cfg.isolation,
        network: true,
        inbound: cfg.isolation == ServerIsolation::AppContainer,
        stdin: true,
        // Heap + metaspace/threads/direct buffers.
        memory_limit_mb: Some(max + max / 2 + 512),
        data_root: data_root.to_path_buf(),
        java_major: Some(runtime.major),
    })
}

/// One [`RunningServer`] per server id (what the UI holds).
#[derive(Default, Clone)]
pub struct ServerManager {
    running: Arc<Mutex<HashMap<InstanceId, Arc<RunningServer>>>>,
}

impl ServerManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// The running (or just exited, not yet collected) server.
    pub fn get(&self, id: &InstanceId) -> Option<Arc<RunningServer>> {
        self.running.lock().ok()?.get(id).cloned()
    }

    pub fn is_running(&self, id: &InstanceId) -> bool {
        self.get(id).is_some_and(|s| s.state() != ServerState::Stopped)
    }

    /// Starts `req` for `id`. Refuses when it already runs.
    pub fn start(&self, id: &InstanceId, req: SpawnRequest, server_dir: &Path) -> Result<Arc<RunningServer>> {
        let mut map = self.running.lock().map_err(|_| LocalServerError::Running)?;
        if map.get(id).is_some_and(|s| s.state() != ServerState::Stopped) {
            return Err(LocalServerError::Running);
        }
        let server = Arc::new(RunningServer::spawn(req, server_dir)?);
        map.insert(id.clone(), server.clone());
        Ok(server)
    }

    /// Graceful stop (see [`RunningServer::stop`]).
    pub async fn stop(&self, id: &InstanceId, timeout: Duration) -> Result<ExitReport> {
        let s = self.get(id).ok_or(LocalServerError::NotRunning)?;
        let r = s.stop(timeout).await;
        Ok(r)
    }

    /// Stops (gracefully) and starts again with a freshly built request.
    pub async fn restart(
        &self,
        id: &InstanceId,
        timeout: Duration,
        req: SpawnRequest,
        server_dir: &Path,
    ) -> Result<Arc<RunningServer>> {
        if let Some(s) = self.get(id)
            && s.state() != ServerState::Stopped
        {
            s.stop(timeout).await;
        }
        self.start(id, req, server_dir)
    }

    /// Ids of servers whose process is alive (starting, running or stopping). Servers keep
    /// running when the window closes: the app counts these like running games
    /// (`hermes-app/src/lifecycle.rs` `needs_process`) and stops them on "Quit".
    pub fn running_ids(&self) -> Vec<InstanceId> {
        self.running
            .lock()
            .map(|m| m.iter().filter(|(_, s)| s.state() != ServerState::Stopped).map(|(id, _)| id.clone()).collect())
            .unwrap_or_default()
    }

    pub fn running_count(&self) -> usize {
        self.running_ids().len()
    }

    /// Drops entries of servers that exited (their reports stay available until then).
    pub fn forget_stopped(&self) {
        if let Ok(mut m) = self.running.lock() {
            m.retain(|_, s| s.state() != ServerState::Stopped);
        }
    }

    /// Stops every running server (application exit).
    pub async fn stop_all(&self, timeout: Duration) {
        let all: Vec<Arc<RunningServer>> =
            self.running.lock().map(|m| m.values().cloned().collect()).unwrap_or_default();
        futures::future::join_all(all.iter().map(|s| s.stop(timeout))).await;
    }
}

/// Log level of a line, for filtering (re-exported for convenience).
pub fn line_level(line: &LogLine) -> LogLevel {
    line.level
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn done_line_detection() {
        assert!(is_done_line("Done (3.123s)! For help, type \"help\""));
        assert!(is_done_line("Done (12,5s)! For help, type \"help\" or \"?\""));
        assert!(!is_done_line("Preparing spawn area: 50%"));
    }

    #[test]
    fn ports() {
        let p = Properties::parse("server-port=25570\nenable-rcon=true\nrcon.port=25575\nenable-query=false\n");
        assert_eq!(ports_to_bind(&p), vec![25570, 25575]);
        let l = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(port_in_use(None, port));
        let p = Properties::parse(&format!("server-port={port}\n"));
        assert_eq!(first_busy_port(&p), Some(port));
        drop(l);
        assert!(!port_in_use(None, port));
    }
}
