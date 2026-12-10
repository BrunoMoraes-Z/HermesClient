//! Steps 3–4: spawn the plan in the sandbox and supervise the game session
//! (logs, sandbox events, play time, crash detection, cleanup).

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hermes_core::launch::{Arg, LaunchPlan};
use hermes_core::{Localize, Message, SandboxProfile};
use hermes_instance::PlaytimeTracker;
use hermes_instance::playtime::CHECKPOINT_INTERVAL;
use hermes_sandbox::{
    DriveMapping, GameProcess, ProcessOutput, Sandbox, SandboxEvent, SpawnOptions, SpawnReport, VirtualDrive,
    VirtualDriveGuard, map_any,
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{mpsc, watch};

use crate::broker::{BrokerContext, BrokerRejection, GameRequest, request_target};
use crate::error::{LaunchError, Result, SystemJavaStage, io_err};
use crate::logparse::{LogLine, LogParser, LogStream, Redactor};
use crate::plan::PreparedLaunch;

/// Options for [`launch`] that are not part of the instance settings.
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// An exit with a non-zero code within this window is reported as
    /// [`ExitInfo::early_exit`] (e.g. GPU driver failing in the AppContainer).
    pub startup_window: Duration,
    /// Expose the data root through the virtual drive when sandboxed (Windows),
    /// and a system JDK 24+ home through a second one. Disable only for
    /// diagnostics: without it JDK 24+ and `toRealPath()` fail.
    pub virtual_drive: bool,
    /// `privateNetworkClientServer` ("Open to LAN").
    pub allow_lan: bool,
    /// Process mitigations (see `hermes_sandbox::windows_mitigations_for`; the
    /// Low-label image-load block depends on the profile).
    pub process_mitigations: bool,
    /// Install the writability shim (`crate::shim`) when sandboxed on Windows, so
    /// `Files.isWritable()` tells the truth inside the AppContainer (Fabric/Quilt
    /// remapping). Disable only for diagnostics.
    pub writability_shim: bool,
    /// Install the link broker's Java agent when sandboxed on Windows, so links and
    /// folders the game opens reach the launcher as [`GameEvent::Request`] instead of
    /// failing silently (`crate::broker`).
    pub link_broker: bool,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            startup_window: Duration::from_secs(10),
            virtual_drive: true,
            allow_lan: false,
            process_mitigations: true,
            writability_shim: true,
            link_broker: true,
        }
    }
}

/// How the session ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitInfo {
    pub code: i64,
    /// Ended by [`SessionControl::kill`].
    pub killed: bool,
    /// Non-zero exit (not killed) **and** a new file in `crash-reports/`.
    pub crashed: bool,
    pub crash_report: Option<PathBuf>,
    /// Non-zero exit within [`LaunchOptions::startup_window`].
    pub early_exit: bool,
    /// Description of a well-known NTSTATUS exit code (Windows).
    pub ntstatus_hint: Option<String>,
    pub duration_secs: u64,
    /// Redacted session log written by the launcher.
    pub log_file: PathBuf,
}

impl ExitInfo {
    pub fn success(&self) -> bool {
        self.code == 0
    }
}

impl Localize for ExitInfo {
    fn message(&self) -> Message {
        if self.killed {
            Message::new("launch-exit-killed")
        } else if self.crashed {
            Message::new("launch-exit-crashed").arg("code", self.code)
        } else if self.early_exit {
            Message::new("launch-exit-early").arg("code", self.code)
        } else if self.code != 0 {
            Message::new("launch-exit-error").arg("code", self.code)
        } else {
            Message::new("launch-exit-ok")
        }
    }
}

/// Everything the UI receives from a running game, in order.
#[derive(Debug, Clone)]
pub enum GameEvent {
    Log(LogLine),
    Sandbox(SandboxEvent),
    /// The game asked to open a link or a folder (only with [`LaunchOptions::link_broker`]).
    /// The request is validated but not acted on: links need the user's confirmation.
    Request(std::result::Result<GameRequest, BrokerRejection>),
    /// Last event of a session.
    Exited(ExitInfo),
}

/// Cheap, clonable handle to stop the game.
#[derive(Clone)]
pub struct SessionControl {
    process: Arc<GameProcess>,
    killed: Arc<AtomicBool>,
}

impl std::fmt::Debug for SessionControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionControl").field("pid", &self.process.pid()).finish()
    }
}

impl SessionControl {
    /// Terminates the game (the whole Job).
    pub fn kill(&self) -> Result<()> {
        self.killed.store(true, Ordering::SeqCst);
        self.process.kill().map_err(LaunchError::from)
    }

    pub fn pid(&self) -> u32 {
        self.process.pid()
    }
}

/// A running game. Dropping it does **not** stop the game; use [`GameSession::kill`].
#[derive(Debug)]
pub struct GameSession {
    control: SessionControl,
    report: SpawnReport,
    events: Option<mpsc::UnboundedReceiver<GameEvent>>,
    exit: watch::Receiver<Option<ExitInfo>>,
    command: String,
    log_file: PathBuf,
}

impl GameSession {
    pub fn pid(&self) -> u32 {
        self.control.pid()
    }

    /// What the sandbox applied (isolation level, ACLs, virtual drive...).
    pub fn report(&self) -> &SpawnReport {
        &self.report
    }

    /// Command line with secrets masked.
    pub fn display_command(&self) -> &str {
        &self.command
    }

    pub fn log_file(&self) -> &Path {
        &self.log_file
    }

    /// Ordered stream of [`GameEvent`]s, ending with [`GameEvent::Exited`]. Can be taken once.
    pub fn take_events(&mut self) -> Option<mpsc::UnboundedReceiver<GameEvent>> {
        self.events.take()
    }

    pub fn control(&self) -> SessionControl {
        self.control.clone()
    }

    pub fn kill(&self) -> Result<()> {
        self.control.kill()
    }

    /// Result once the session ended (`None` while running).
    pub fn exit_info(&self) -> Option<ExitInfo> {
        self.exit.borrow().clone()
    }

    /// Waits for the end of the session (cleanup included).
    pub async fn wait(&mut self) -> ExitInfo {
        let found = match self.exit.wait_for(Option::is_some).await {
            Ok(v) => v.clone(),
            Err(_) => None,
        };
        found.unwrap_or_else(|| lost(self.log_file.clone()))
    }
}

/// The supervisor disappeared without reporting (runtime shut down).
fn lost(log_file: PathBuf) -> ExitInfo {
    ExitInfo {
        code: -1,
        killed: false,
        crashed: false,
        crash_report: None,
        early_exit: false,
        ntstatus_hint: None,
        duration_secs: 0,
        log_file,
    }
}

fn crash_reports(game_dir: &Path) -> HashSet<PathBuf> {
    std::fs::read_dir(game_dir.join("crash-reports"))
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

fn format_line(l: &LogLine) -> String {
    let time = l
        .time
        .and_then(|t| t.format(&time::format_description::well_known::Rfc3339).ok())
        .unwrap_or_else(|| "-".into());
    let thread = l.thread.as_deref().unwrap_or("-");
    let logger = l.logger.as_deref().map(|g| format!(" ({g})")).unwrap_or_default();
    format!("[{time}] [{thread}/{:?}]{logger} {}\n", l.level, l.message)
}

type SharedLog = Arc<Mutex<Option<std::fs::File>>>;

fn pump(
    out: ProcessOutput,
    stream: LogStream,
    redactor: Redactor,
    tx: mpsc::UnboundedSender<GameEvent>,
    log: SharedLog,
    broker: Option<Arc<BrokerContext>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut parser = LogParser::new(stream, redactor);
        let mut reader = BufReader::new(out);
        let mut buf = Vec::with_capacity(4096);
        let write_log = |text: &str| {
            if let Ok(mut g) = log.lock()
                && let Some(f) = g.as_mut()
            {
                let _ = f.write_all(text.as_bytes());
            }
        };
        let emit = |lines: Vec<LogLine>| {
            for l in lines {
                write_log(&format_line(&l));
                let _ = tx.send(GameEvent::Log(l));
            }
        };
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf);
                    let line = line.trim_end_matches(['\n', '\r']);
                    if let Some(broker) = &broker
                        && let Some(target) = request_target(line)
                    {
                        let request = broker.resolve(target);
                        match &request {
                            Ok(r) => tracing::info!(request = ?r, "the game asked to open something"),
                            Err(e) => tracing::warn!(error = %e, "refused a request from the game"),
                        }
                        write_log(&format!("# link broker: {target}\n"));
                        let _ = tx.send(GameEvent::Request(request));
                        continue;
                    }
                    emit(parser.push_line(line));
                }
            }
        }
        emit(parser.finish());
    })
}

/// Maps a system Java home to its own drive letter. Returns the guard and the
/// translation for the home **as the plan spells it** (the guard's mapping uses
/// the canonical folder, which differs when the home is reached through a
/// junction or symbolic link).
fn acquire_java_drive(home: &Path, major: u32) -> Result<(VirtualDriveGuard, DriveMapping)> {
    let fail = |detail: String| LaunchError::SystemJavaSandbox {
        path: home.to_path_buf(),
        major,
        stage: SystemJavaStage::Drive,
        detail,
    };
    let guard = VirtualDrive::acquire(home).map_err(|e| fail(e.to_string()))?;
    let letter = guard.letter().ok_or_else(|| fail("no drive letters on this platform".into()))?;
    tracing::info!(letter = %letter, home = %home.display(), major, "system Java home mapped to its own virtual drive");
    Ok((guard, DriveMapping::new(letter, home)))
}

/// Output kept from the preflight (security properties are a few KiB).
const PREFLIGHT_OUTPUT_LIMIT: u64 = 256 * 1024;
const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(30);

/// The game's plan reduced to `java -XshowSettings:security:properties -version`
/// (console `java.exe`, same drives, environment, working folder and grants).
/// Loading the security properties reads `conf/security/java.security`
/// through `toRealPath()`, which is what breaks JDK 24+ in the AppContainer.
pub(crate) fn preflight_plan(plan: &LaunchPlan) -> LaunchPlan {
    let mut pre = plan.clone();
    pre.java = hermes_java::probe_binary_for(&plan.java);
    pre.jvm_args = plan
        .jvm_args
        .iter()
        .filter(|a| a.expose().starts_with("-Djava.io.tmpdir=") || a.expose().starts_with("-Duser.home="))
        .cloned()
        .collect();
    pre.jvm_args.push(Arg::plain("-XshowSettings:security:properties"));
    pre.main_class = "-version".into();
    pre.game_args.clear();
    pre.env.retain(|k, _| !k.eq_ignore_ascii_case("CLASSPATH"));
    pre
}

/// Runs [`preflight_plan`] in the sandbox; a failure becomes
/// [`LaunchError::SystemJavaSandbox`] (the UI offers to import the Java).
async fn preflight_system_java(
    plan: &LaunchPlan,
    policy: &hermes_core::SandboxPolicy,
    opts: &SpawnOptions,
    home: &Path,
    major: u32,
) -> Result<()> {
    use tokio::io::AsyncReadExt;
    let fail =
        |stage, detail: String| LaunchError::SystemJavaSandbox { path: home.to_path_buf(), major, stage, detail };
    let (pre, policy, opts) = (preflight_plan(plan), policy.clone(), opts.clone());
    let mut process = tokio::task::spawn_blocking(move || Sandbox::spawn(&pre, &policy, &opts))
        .await
        .map_err(|e| fail(SystemJavaStage::Spawn, e.to_string()))?
        .map_err(|e| fail(SystemJavaStage::Spawn, e.to_string()))?;
    let read = |o: Option<ProcessOutput>| async move {
        let mut buf = Vec::new();
        if let Some(o) = o {
            let _ = o.take(PREFLIGHT_OUTPUT_LIMIT).read_to_end(&mut buf).await;
        }
        String::from_utf8_lossy(&buf).into_owned()
    };
    let (out, err) = (process.take_stdout(), process.take_stderr());
    let work = async { tokio::join!(read(out), read(err), process.wait()) };
    let (stdout, stderr, status) = match tokio::time::timeout(PREFLIGHT_TIMEOUT, work).await {
        Ok(r) => r,
        Err(_) => {
            let _ = process.kill();
            return Err(fail(SystemJavaStage::Startup, "preflight timed out".into()));
        }
    };
    let code = status.map(|s| s.code).unwrap_or(-1);
    if code == 0 {
        tracing::info!(home = %home.display(), major, "system Java preflight passed in the sandbox");
        return Ok(());
    }
    let text = format!("{stderr}\n{stdout}");
    let detail = text
        .lines()
        .find(|l| l.contains("Error") || l.contains("Exception"))
        .or_else(|| text.lines().find(|l| !l.trim().is_empty()))
        .unwrap_or("no output")
        .chars()
        .take(300)
        .collect::<String>();
    tracing::warn!(home = %home.display(), major, code, detail = %detail, "system Java preflight failed in the sandbox");
    Err(fail(SystemJavaStage::Startup, format!("exit code {code}: {detail}")))
}

/// Spawns the prepared game in the sandbox and supervises it. The instance
/// lock and (when sandboxed) the virtual drive are held until the game exits.
pub async fn launch(mut prepared: PreparedLaunch, opts: LaunchOptions) -> Result<GameSession> {
    let isolated = prepared.policy.profile != SandboxProfile::Off;
    let drives_wanted = isolated && cfg!(windows);
    let java = prepared.java.clone();
    let needs_java_drive = drives_wanted && java.needs_home_drive(&prepared.dirs.root);
    if needs_java_drive && !opts.virtual_drive {
        return Err(LaunchError::JavaOutsideDataRoot { path: java.home.clone(), major: java.major });
    }
    let drive =
        if drives_wanted && opts.virtual_drive { Some(VirtualDrive::acquire(&prepared.dirs.root)?) } else { None };
    let java_drive = if needs_java_drive { Some(acquire_java_drive(&java.home, java.major)?) } else { None };
    let mut mappings: Vec<DriveMapping> = drive.iter().filter_map(|g| g.mapping().cloned()).collect();
    if let Some((_, alias)) = &java_drive {
        mappings.push(alias.clone());
    }
    let mut built = prepared.build_plan(&|p: &Path| map_any(&mappings, p))?;
    // Paths the plan does not map itself (instance JVM arguments, environment) must not reach
    // the game as host paths either.
    let rewritten = built.map_embedded_paths(&mappings);
    if rewritten > 0 {
        tracing::info!(rewritten, "host paths in the launch plan rewritten to the virtual drive");
    }
    // The guards' canonical folders (what the JDK's final paths are spelled with) and the
    // plan's spelling of a system Java home.
    let mut host_drives: Vec<DriveMapping> =
        drive.iter().chain(java_drive.iter().map(|(g, _)| g)).filter_map(|g| g.mapping().cloned()).collect();
    host_drives.extend(mappings.iter().filter(|m| !host_drives.contains(m)).cloned().collect::<Vec<_>>());
    let mut broker = None;
    if drives_wanted && (opts.writability_shim || opts.link_broker) {
        let jar = map_any(&mappings, &crate::shim::ensure_shim_jar(&prepared.dirs)?);
        let mut args = Vec::new();
        if opts.writability_shim {
            args.extend(crate::shim::shim_jvm_args(&jar, &host_drives));
        }
        if opts.link_broker {
            // `-javaagent` after the shim's `-Xbootclasspath/a` (or with its own).
            args.extend(crate::shim::broker_jvm_args(&jar, !opts.writability_shim));
            broker = Some(Arc::new(BrokerContext::new(host_drives, prepared.layout.dir.clone())));
        }
        built.plan.jvm_args.splice(0..0, args.into_iter().map(Arg::Plain));
    }
    if let Some((path, contents)) = &built.argfile {
        hermes_store::write_atomic(path, contents.as_bytes())?;
    }
    let layout = prepared.layout.clone();
    std::fs::create_dir_all(&layout.logs).map_err(io_err(&layout.logs))?;
    let stamp = time::OffsetDateTime::now_utc()
        .format(time::macros::format_description!("[year][month][day]-[hour][minute][second]"))
        .unwrap_or_else(|_| "session".into());
    let log_file = layout.logs.join(format!("launch-{stamp}.log"));
    let command = built.plan.display_command();
    let file = std::fs::File::create(&log_file).map_err(io_err(&log_file))?;
    let log: SharedLog = Arc::new(Mutex::new(Some(file)));
    if let Ok(mut g) = log.lock()
        && let Some(f) = g.as_mut()
    {
        let _ = writeln!(f, "# Hermes Client {} — {}", crate::plan::LAUNCHER_VERSION, prepared.instance.id);
        let _ = writeln!(f, "# {command}");
    }
    let crash_before = crash_reports(&layout.game_dir);

    let spawn_opts = SpawnOptions {
        allow_lan: opts.allow_lan,
        process_mitigations: opts.process_mitigations,
        acl_ledger: Some(layout.acl_ledger()),
        virtual_drive: drive.as_ref().and_then(|g| g.mapping().cloned()),
        extra_drives: java_drive.iter().filter_map(|(g, _)| g.mapping().cloned()).collect(),
        ..SpawnOptions::default()
    };
    if java_drive.is_some() {
        preflight_system_java(&built.plan, &prepared.policy, &spawn_opts, &java.home, java.major).await?;
    }
    let (plan, policy) = (built.plan, prepared.policy.clone());
    tracing::info!(instance = %plan.instance, command = %command, "launching");
    let mut process = tokio::task::spawn_blocking(move || Sandbox::spawn(&plan, &policy, &spawn_opts))
        .await
        .map_err(|e| LaunchError::Io { path: layout.dir.clone(), source: std::io::Error::other(e) })??;
    let report = process.report().clone();
    let stdout = process.take_stdout();
    let stderr = process.take_stderr();
    let sandbox_events = process.take_events();
    let process = Arc::new(process);
    let control = SessionControl { process: Arc::clone(&process), killed: Arc::new(AtomicBool::new(false)) };

    let (tx, rx) = mpsc::unbounded_channel();
    let (exit_tx, exit_rx) = watch::channel(None);
    let redactor = Redactor::new([prepared.credentials.access_token.clone()]);
    let mut pumps = Vec::new();
    if let Some(o) = stdout {
        pumps.push(pump(o, LogStream::Stdout, redactor.clone(), tx.clone(), log.clone(), broker.clone()));
    }
    if let Some(e) = stderr {
        pumps.push(pump(e, LogStream::Stderr, redactor, tx.clone(), log.clone(), broker));
    }
    if let Some(mut ev) = sandbox_events {
        let tx = tx.clone();
        tokio::spawn(async move {
            while let Some(e) = ev.recv().await {
                if tx.send(GameEvent::Sandbox(e)).is_err() {
                    break;
                }
            }
        });
    }

    let lock = prepared.lock.take();
    let killed = Arc::clone(&control.killed);
    let log_path = log_file.clone();
    let startup = opts.startup_window;
    tokio::spawn(async move {
        let tracker = PlaytimeTracker::start(&layout.dir);
        let mut ticker =
            tokio::time::interval_at(tokio::time::Instant::now() + CHECKPOINT_INTERVAL, CHECKPOINT_INTERVAL);
        let status = loop {
            tokio::select! {
                s = process.wait() => break s,
                _ = ticker.tick() => {
                    if let Err(e) = tracker.checkpoint() {
                        tracing::warn!(error = %e, "play time checkpoint failed");
                    }
                }
            }
        };
        // Let the readers drain the pipes (they close when the Job is empty).
        for p in pumps {
            let _ = tokio::time::timeout(Duration::from_secs(5), p).await;
        }
        let (code, hint) = match &status {
            Ok(s) => (s.code, s.ntstatus_hint().map(str::to_owned)),
            Err(e) => {
                tracing::warn!(error = %e, "failed to wait for the game");
                (-1, None)
            }
        };
        let was_killed = killed.load(Ordering::SeqCst);
        let elapsed = tracker.elapsed();
        let crash_report = if code != 0 && !was_killed {
            let mut new: Vec<PathBuf> = crash_reports(&layout.game_dir).difference(&crash_before).cloned().collect();
            new.sort();
            new.pop()
        } else {
            None
        };
        if let Err(e) = tracker.finish(Some(code as i32)) {
            tracing::warn!(error = %e, "failed to record play time");
        }
        let info = ExitInfo {
            code,
            killed: was_killed,
            crashed: crash_report.is_some(),
            crash_report,
            early_exit: code != 0 && !was_killed && elapsed < startup,
            ntstatus_hint: hint,
            duration_secs: elapsed.as_secs(),
            log_file: log_path,
        };
        if let Ok(mut g) = log.lock() {
            if let Some(f) = g.as_mut() {
                let _ = writeln!(f, "# exit code {} (killed: {}, crashed: {})", info.code, info.killed, info.crashed);
            }
            *g = None;
        }
        tracing::info!(code = info.code, killed = info.killed, crashed = info.crashed, "game session ended");
        // Release in order: process (Job) → virtual drives → instance lock.
        drop(process);
        drop(java_drive);
        drop(drive);
        drop(lock);
        let _ = tx.send(GameEvent::Exited(info.clone()));
        let _ = exit_tx.send(Some(info));
    });

    Ok(GameSession { control, report, events: Some(rx), exit: exit_rx, command, log_file })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hermes_core::InstanceId;
    use hermes_core::launch::{FsGrants, LogFormat, NetworkIntent};

    use super::*;

    #[test]
    fn java_home_and_data_root_translate_independently() {
        let data = DriveMapping::new('Z', r"C:\Users\Me\AppData\Local\HermesClient");
        // The plan spells the home as discovered; the guard may hold the canonical folder.
        let java = DriveMapping::new('Y', r"C:\Program Files\Java\jdk-25");
        let m = [data, java];
        let map = |s: &str| map_any(&m, Path::new(s)).to_string_lossy().into_owned();
        assert_eq!(map(r"C:\Program Files\Java\jdk-25\bin\javaw.exe"), r"Y:\bin\javaw.exe");
        assert_eq!(map(r"C:\Users\Me\AppData\Local\HermesClient\instances\a\.minecraft"), r"Z:\instances\a\.minecraft");
        assert_eq!(map(r"C:\Program Files\Java\jdk-21\bin\javaw.exe"), r"C:\Program Files\Java\jdk-21\bin\javaw.exe");
    }

    #[test]
    fn system_java_failure_offers_the_import() {
        let home = PathBuf::from("C:/Program Files/Java/jdk-25");
        let e = LaunchError::SystemJavaSandbox {
            path: home.clone(),
            major: 25,
            stage: SystemJavaStage::Startup,
            detail: "x".into(),
        };
        assert_eq!(e.message().id, "launch-error-system-java-sandbox");
        let action = e.suggested_action().unwrap();
        assert_eq!(action, crate::LaunchAction::ImportJava { home, major: 25 });
        assert_eq!(action.message().id, "launch-action-import-java");
        assert!(LaunchError::Cancelled.suggested_action().is_none());
    }

    #[test]
    fn preflight_keeps_the_sandbox_context_but_not_the_game() {
        let mut env = BTreeMap::new();
        env.insert("LOCALAPPDATA".into(), r"Z:\instances\a\home\AppData\Local".into());
        env.insert("CLASSPATH".into(), r"Z:\libraries\a.jar".into());
        let plan = LaunchPlan {
            instance: InstanceId::parse("a-1").unwrap(),
            java: PathBuf::from(r"Y:\bin\javaw.exe"),
            jvm_args: vec![
                Arg::plain("-Xmx4G"),
                Arg::plain(r"-Djava.io.tmpdir=Z:\instances\a\tmp"),
                Arg::plain(r"-Duser.home=Z:\instances\a\home"),
                Arg::plain(r"@Z:\instances\a\launch\classpath.args"),
            ],
            main_class: "net.minecraft.client.main.Main".into(),
            game_args: vec![Arg::plain("--accessToken"), Arg::Secret(hermes_core::SecretString::new("tok"))],
            cwd: PathBuf::from(r"Z:\instances\a\.minecraft"),
            env,
            fs: FsGrants {
                read_only: vec![PathBuf::from(r"Z:\libraries")],
                read_write: vec![PathBuf::from(r"Z:\instances\a")],
            },
            network: NetworkIntent::default(),
            log_format: LogFormat::Log4jXml,
        };
        let pre = preflight_plan(&plan);
        // `java.exe` when it exists next to `javaw.exe` (not here: `Y:` is not mapped).
        assert_eq!(pre.java.parent(), plan.java.parent());
        let args: Vec<&str> = pre.jvm_args.iter().map(|a| a.expose()).collect();
        assert_eq!(
            args,
            [
                r"-Djava.io.tmpdir=Z:\instances\a\tmp",
                r"-Duser.home=Z:\instances\a\home",
                "-XshowSettings:security:properties"
            ]
        );
        assert_eq!(pre.main_class, "-version");
        assert!(pre.game_args.is_empty(), "no access token in the preflight");
        assert!(!pre.env.contains_key("CLASSPATH"));
        assert!(pre.env.contains_key("LOCALAPPDATA"));
        assert_eq!((pre.cwd, pre.fs), (plan.cwd, plan.fs));
    }
}
