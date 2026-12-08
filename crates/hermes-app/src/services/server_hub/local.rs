//! Local servers (`hermes-local-servers`): the servers under `<data>/servers/`, their running
//! processes, console logs, resource samples and installs, as one observable model.
//!
//! Unlike the rest of the Server Hub this model is not tied to the Hub being visible: a running
//! server keeps the process alive when the window closes ([`crate::lifecycle`]) and is listed in
//! the tray. It is created on first use (the Hub home, a palette command, the tray).
//!
//! Mock mode (`--mock`) keeps real server folders in a scratch directory (so the Properties,
//! Worlds and Files tabs have files to show) and simulates the processes.

#![allow(clippy::result_large_err)]

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};
use hermes_core::{InstanceId, Localize as _, LogLevel, Message, Stage};
use hermes_local_servers::process::{self, ServerEvent, ServerManager, ServerState};
use hermes_local_servers::{
    Catalog, ExitReport, NewServer, ResourceSample, RunningServer, ServerConfig, ServerIsolation, ServerJava,
    ServerKind, ServerRepo,
};
use hermes_servers::log_line::{LineKind, LogLine, LogParser};
use serde::{Deserialize, Serialize};

use super::local_logic::{self as logic, ConsoleFact, CrashCause};
use super::logic::Series;
use crate::services::Services;

/// Console entries kept per server.
pub const MAX_LOG: usize = 5000;
/// Resource samples kept for the sparklines.
pub const SAMPLES: usize = 40;
const SAMPLE_EVERY: Duration = Duration::from_secs(2);
const TPS_EVERY: Duration = Duration::from_secs(30);
/// Ignore `tps` replies this long after Hermes asked for one (they are not shown in the console).
const TPS_QUIET: Duration = Duration::from_secs(3);
/// Hermes' own per-server UI preferences (in the server's `.hermes/` folder).
pub const PREFS_FILE: &str = "ui.toml";

// ---------------------------------------------------------------------------
// Preferences kept next to the server

/// What happens to a running server when the Hermes window closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OnClose {
    /// Keep running headless (Quit from the tray stops it).
    #[default]
    KeepRunning,
    /// Stop it gracefully when the window closes.
    Stop,
}

/// Hermes-side settings of a local server (`.hermes/ui.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerPrefs {
    /// Restart after a crash (up to [`logic::MAX_AUTO_RESTARTS`] in 10 min).
    pub auto_restart: bool,
    pub on_close: OnClose,
    /// Port in use at start: pick the next free one without asking.
    pub auto_free_port: bool,
    /// Library key of the icon shown in Hermes (`builtin/grass`, `custom/…`).
    pub icon: Option<String>,
    /// Warn players with `say` before stopping (seconds; 0 = off).
    pub stop_warning_secs: u32,
    /// Created by "Import folder" (shown as "Local server · imported").
    pub imported: bool,
}

impl Default for ServerPrefs {
    fn default() -> Self {
        Self {
            auto_restart: true,
            on_close: OnClose::KeepRunning,
            auto_free_port: false,
            icon: None,
            stop_warning_secs: 0,
            imported: false,
        }
    }
}

impl ServerPrefs {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join(hermes_local_servers::server::HERMES_DIR).join(PREFS_FILE)
    }

    pub fn load(dir: &Path) -> Self {
        hermes_store::read_toml(&Self::path(dir)).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) {
        if let Err(e) = hermes_store::write_toml(&Self::path(dir), self) {
            tracing::warn!("could not save the local server preferences: {e}");
        }
    }
}

// ---------------------------------------------------------------------------
// View models

/// What the UI shows for a server's process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    Stopped,
    /// An install/update job works on the folder.
    Installing,
    /// Preparing Java or spawning.
    Starting,
    Running,
    Stopping,
    /// Exited on its own (see [`Runtime::exit`]).
    Crashed,
    /// The start was refused: a port is taken (see [`Runtime::port_conflict`]).
    PortInUse,
    /// The start was refused: the EULA is not accepted (imported servers).
    NeedsEula,
}

impl RunState {
    /// A process exists (or is being spawned).
    pub fn is_alive(self) -> bool {
        matches!(self, RunState::Starting | RunState::Running | RunState::Stopping)
    }
}

/// A console row of a local server.
#[derive(Debug, Clone)]
pub enum LogEntry {
    Server(LogLine),
    /// A message of Hermes itself (start command, exit, errors).
    Hermes(Message),
    /// A command sent from Hermes.
    Command(String),
}

#[derive(Debug, Clone)]
pub struct LogRow {
    pub seq: u64,
    /// `HH:MM:SS` when it arrived (or the server's own time).
    pub time: String,
    pub entry: LogEntry,
}

/// Port taken at start.
#[derive(Debug, Clone, PartialEq)]
pub struct PortConflict {
    pub port: u16,
    /// Another Hermes server uses it: `(id, name, pid)`.
    pub used_by: Option<(InstanceId, String, Option<u32>)>,
    /// Next free port.
    pub suggested: Option<u16>,
}

/// Live state of one server's process.
pub struct Runtime {
    pub state: RunState,
    pub pid: Option<u32>,
    pub started_at: Option<Instant>,
    /// Startup finished (`Done (…)!`).
    pub ready_at: Option<Instant>,
    pub log: VecDeque<LogRow>,
    pub next_seq: u64,
    pub cpu: Series,
    pub mem: Series,
    pub cpu_peak: f32,
    pub mem_bytes: u64,
    pub tps: Option<f32>,
    pub players: Vec<String>,
    /// Startup progress (`Preparing spawn area: 62%`).
    pub progress: Option<u8>,
    pub exit: Option<ExitReport>,
    pub cause: Option<CrashCause>,
    pub port_conflict: Option<PortConflict>,
    /// Times of the automatic restarts (crash loop guard).
    pub restarts: Vec<Instant>,
    /// The auto-restart gave up.
    pub restart_paused: bool,
    /// Memory in use when it exited.
    pub last_mem_bytes: u64,
    /// Java major it runs with.
    pub java_major: Option<u32>,
    /// Start again once it exits (Restart).
    restart_pending: bool,
    tps_asked: Option<Instant>,
    parser: LogParser,
    server: Option<Arc<RunningServer>>,
    tasks: Vec<Task<()>>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            state: RunState::Stopped,
            pid: None,
            started_at: None,
            ready_at: None,
            log: VecDeque::new(),
            next_seq: 0,
            cpu: Series::new(SAMPLES),
            mem: Series::new(SAMPLES),
            cpu_peak: 0.,
            mem_bytes: 0,
            tps: None,
            players: Vec::new(),
            progress: None,
            exit: None,
            cause: None,
            port_conflict: None,
            restarts: Vec::new(),
            restart_paused: false,
            last_mem_bytes: 0,
            java_major: None,
            restart_pending: false,
            tps_asked: None,
            parser: LogParser::new(),
            server: None,
            tasks: Vec::new(),
        }
    }
}

impl Runtime {
    fn push(&mut self, time: Option<String>, entry: LogEntry) {
        let time = time.unwrap_or_else(crate::ui::server_hub::clock_now);
        self.log.push_back(LogRow { seq: self.next_seq, time, entry });
        self.next_seq += 1;
        while self.log.len() > MAX_LOG {
            self.log.pop_front();
        }
    }

    pub fn hermes(&mut self, msg: Message) {
        self.parser.reset();
        self.push(None, LogEntry::Hermes(msg));
    }

    /// Plain text of the last `n` server lines (crash view).
    pub fn tail_since_start(&self) -> impl Iterator<Item = &LogRow> {
        self.log.iter()
    }

    pub fn uptime(&self) -> Option<Duration> {
        if self.state.is_alive() { self.started_at.map(|t| t.elapsed()) } else { None }
    }
}

/// A server folder of the list.
#[derive(Clone)]
pub struct LocalServerVm {
    pub config: ServerConfig,
    pub dir: PathBuf,
    pub prefs: ServerPrefs,
    /// `eula.txt` says `eula=true`.
    pub eula_accepted: bool,
    /// `max-players` of `server.properties`.
    pub max_players: Option<u32>,
    /// Bumped whenever the server changes through Hermes (tabs reload; icon cache key).
    pub revision: u64,
    /// `server-icon.png`, decoded by GPUI when painted (a fresh image after every change).
    pub icon_image: Option<Arc<gpui_kit::Image>>,
}

impl LocalServerVm {
    /// `server-icon.png` path when present.
    pub fn icon_png(&self) -> Option<PathBuf> {
        let p = self.dir.join(hermes_local_servers::icon::ICON_FILE);
        self.config.has_icon.then_some(p)
    }
}

/// A folder whose `hermes-server.toml` could not be read.
#[derive(Debug, Clone)]
pub struct BrokenServer {
    pub dir: PathBuf,
    pub error: String,
}

// ---------------------------------------------------------------------------
// Install (wizard step 5)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
}

/// Steps of the install screen (frame 43).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallStep {
    Download,
    Java,
    Eula,
    Apply,
    FirstStart,
    Ready,
}

impl InstallStep {
    pub const ALL: [InstallStep; 6] = [
        InstallStep::Download,
        InstallStep::Java,
        InstallStep::Eula,
        InstallStep::Apply,
        InstallStep::FirstStart,
        InstallStep::Ready,
    ];

    fn index(self) -> usize {
        InstallStep::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

/// Progress of a server being created.
#[derive(Debug, Clone)]
pub struct InstallVm {
    pub steps: [StepState; 6],
    pub started: [Option<Instant>; 6],
    pub elapsed: [Option<Duration>; 6],
    pub detail: [Option<Message>; 6],
    /// Download progress of step 1 (0..1).
    pub fraction: Option<f32>,
    pub error: Option<Message>,
    pub technical: Option<String>,
    pub job: Option<hermes_core::jobs::JobId>,
    pub finished: bool,
}

impl Default for InstallVm {
    fn default() -> Self {
        Self {
            steps: [StepState::Pending; 6],
            started: [None; 6],
            elapsed: [None; 6],
            detail: Default::default(),
            fraction: None,
            error: None,
            technical: None,
            job: None,
            finished: false,
        }
    }
}

impl InstallVm {
    pub fn set(&mut self, step: InstallStep, state: StepState) {
        let i = step.index();
        if state == StepState::Running && self.steps[i] != StepState::Running {
            self.started[i] = Some(Instant::now());
        }
        if matches!(state, StepState::Done | StepState::Failed | StepState::Skipped) {
            self.elapsed[i] = self.started[i].map(|t| t.elapsed());
        }
        self.steps[i] = state;
    }

    /// Files are still being downloaded or installed (the server cannot start yet).
    pub fn installing(&self) -> bool {
        !self.finished && self.error.is_none() && self.steps[InstallStep::FirstStart.index()] == StepState::Pending
    }

    pub fn done_count(&self) -> usize {
        self.steps.iter().filter(|s| matches!(s, StepState::Done | StepState::Skipped)).count()
    }
}

/// What the wizard collected.
#[derive(Debug, Clone)]
pub struct CreateRequest {
    pub name: String,
    pub kind: ServerKind,
    pub game: String,
    pub build: Option<String>,
    pub port: u16,
    pub java: ServerJava,
    pub max_players: u32,
    /// `difficulty` value (`peaceful`, `easy`, `normal`, `hard`).
    pub difficulty: String,
    /// `gamemode` value (`survival`, `creative`, `adventure`).
    pub gamemode: String,
    pub whitelist: bool,
    pub start_after: bool,
    /// The user ticked "I read and accept the EULA" (only when the version needs it).
    pub eula_accepted: bool,
    /// Icon library key + whether to write `server-icon.png`.
    pub icon: Option<String>,
    pub icon_png: Option<Vec<u8>>,
}

// ---------------------------------------------------------------------------
// Errors

/// A failure of a local server action, ready for a toast or a banner.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalError {
    pub message: Message,
    pub technical: String,
}

impl From<&hermes_local_servers::LocalServerError> for LocalError {
    fn from(e: &hermes_local_servers::LocalServerError) -> Self {
        Self { message: e.message(), technical: e.to_string() }
    }
}

impl LocalError {
    pub fn internal(e: impl std::fmt::Display) -> Self {
        Self { message: Message::new("error-internal"), technical: e.to_string() }
    }
}

pub fn toast_error(e: &LocalError, cx: &mut App) {
    let err =
        crate::services::user_error_from(Message::new("error-title-generic"), e.message.clone(), e.technical.clone());
    crate::services::AppModels::get(cx).toasts.update(cx, |t, cx| {
        t.error(&err, cx);
    });
}

// ---------------------------------------------------------------------------
// Model

pub struct LocalServers {
    pub mock: bool,
    pub loaded: bool,
    pub servers: Vec<LocalServerVm>,
    pub broken: Vec<BrokenServer>,
    pub load_error: Option<String>,
    pub runtime: HashMap<InstanceId, Runtime>,
    pub installs: HashMap<InstanceId, InstallVm>,
    repo: ServerRepo,
    pub manager: ServerManager,
    catalog: Option<Catalog>,
    tasks: HashMap<String, Task<()>>,
    revision: u64,
}

struct LocalGlobal(Entity<LocalServers>);

impl Global for LocalGlobal {}

impl LocalServers {
    pub fn get(cx: &mut App) -> Entity<LocalServers> {
        if let Some(g) = cx.try_global::<LocalGlobal>() {
            return g.0.clone();
        }
        let s = Services::get(cx);
        let mock = s.mock;
        let repo = if mock {
            let root = std::env::temp_dir().join("hermes-mock-local-servers");
            ServerRepo::with_root(root.join("servers"), hermes_instance::Trash::new(root.join("trash")))
        } else {
            ServerRepo::new(&s.dirs)
        };
        let catalog = (!mock)
            .then(|| Catalog::new(hermes_net::HttpCache::new(s.http.clone(), s.dirs.http_cache()), (*s.meta).clone()));
        let entity = cx.new(|_| LocalServers {
            mock,
            loaded: false,
            servers: Vec::new(),
            broken: Vec::new(),
            load_error: None,
            runtime: HashMap::new(),
            installs: HashMap::new(),
            repo,
            manager: ServerManager::new(),
            catalog,
            tasks: HashMap::new(),
            revision: 0,
        });
        cx.set_global(LocalGlobal(entity.clone()));
        // Running servers keep the process alive and show in the tray.
        cx.observe(&entity, |_, cx| {
            if cx.try_global::<crate::tray::Tray>().is_some() {
                crate::tray::sync(cx);
            }
            crate::lifecycle::on_servers_changed(cx);
        })
        .detach();
        entity
    }

    pub fn existing(cx: &App) -> Option<Entity<LocalServers>> {
        cx.try_global::<LocalGlobal>().map(|g| g.0.clone())
    }

    pub fn repo(&self) -> ServerRepo {
        self.repo.clone()
    }

    pub fn catalog(&self) -> Option<Catalog> {
        self.catalog.clone()
    }

    pub fn dir(&self, id: &InstanceId) -> PathBuf {
        self.server(id).map(|s| s.dir.clone()).unwrap_or_else(|| self.repo.dir(id))
    }

    /// Root of the `servers/` folder (wizard "Folder" field).
    pub fn servers_root(&self) -> PathBuf {
        self.repo.root().to_path_buf()
    }

    pub fn server(&self, id: &InstanceId) -> Option<&LocalServerVm> {
        self.servers.iter().find(|s| s.config.id == *id)
    }

    pub fn find(&self, id: &str) -> Option<&LocalServerVm> {
        self.servers.iter().find(|s| s.config.id.as_str() == id)
    }

    pub fn state(&self, id: &InstanceId) -> RunState {
        // Downloading/installing (the first start, once it begins, shows as Starting).
        if self.installs.get(id).is_some_and(InstallVm::installing) {
            return RunState::Installing;
        }
        self.runtime.get(id).map(|r| r.state).unwrap_or(RunState::Stopped)
    }

    pub fn runtime(&self, id: &InstanceId) -> Option<&Runtime> {
        self.runtime.get(id)
    }

    /// Servers whose process is alive: `(id, name)`.
    pub fn running(&self) -> Vec<(InstanceId, String)> {
        self.servers
            .iter()
            .filter(|s| self.state(&s.config.id).is_alive())
            .map(|s| (s.config.id.clone(), s.config.name.clone()))
            .collect()
    }

    /// Real (non-mock) server processes alive: they keep Hermes running without a window.
    pub fn keeps_process_alive(&self) -> bool {
        !self.mock && self.manager.running_count() > 0
    }

    /// Ports used by two or more servers.
    pub fn port_conflicts(&self) -> Vec<u16> {
        let ports: Vec<u16> = self.servers.iter().map(|s| s.config.port).collect();
        logic::conflicting_ports(&ports)
    }

    fn bump(&mut self, id: &InstanceId) {
        self.revision += 1;
        let rev = self.revision;
        if let Some(s) = self.servers.iter_mut().find(|s| s.config.id == *id) {
            s.revision = rev;
        }
    }

    // -----------------------------------------------------------------------
    // Loading

    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        if self.mock {
            super::local_mock::populate(self, cx);
        }
        self.reload(cx);
    }

    /// Re-reads every server folder.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let repo = self.repo.clone();
        let task = crate::rt::spawn_blocking(cx, move || list_servers(&repo));
        self.tasks.insert(
            "reload".into(),
            cx.spawn(async move |this, cx| {
                let Ok(result) = task.await else { return };
                let _ = this.update(cx, |m, cx| {
                    match result {
                        Ok((servers, broken)) => {
                            m.revision += 1;
                            let rev = m.revision;
                            // Servers being created right now may not be on disk yet: keep them.
                            let creating: Vec<LocalServerVm> = m
                                .servers
                                .iter()
                                .filter(|s| m.installs.contains_key(&s.config.id))
                                .filter(|s| !servers.iter().any(|n| n.config.id == s.config.id))
                                .cloned()
                                .collect();
                            m.servers = servers
                                .into_iter()
                                .chain(creating)
                                .map(|mut s| {
                                    s.revision = rev;
                                    s
                                })
                                .collect();
                            m.servers.sort_by_key(|s| s.config.name.to_lowercase());
                            m.broken = broken;
                            m.load_error = None;
                        }
                        Err(e) => m.load_error = Some(e),
                    }
                    cx.notify();
                });
            }),
        );
    }

    /// Re-reads one server (after a tab changed its files).
    pub fn reload_one(&mut self, id: &InstanceId, cx: &mut Context<Self>) {
        let repo = self.repo.clone();
        let id2 = id.clone();
        let task = crate::rt::spawn_blocking(cx, move || read_server(&repo, &id2));
        let id = id.clone();
        cx.spawn(async move |this, cx| {
            let Ok(r) = task.await else { return };
            let _ = this.update(cx, |m, cx| {
                if let Some(vm) = r {
                    match m.servers.iter_mut().find(|s| s.config.id == id) {
                        Some(s) => *s = vm,
                        None => m.servers.push(vm),
                    }
                    m.servers.sort_by_key(|s| s.config.name.to_lowercase());
                }
                m.bump(&id);
                cx.notify();
            });
        })
        .detach();
    }

    /// Saves a changed config (`hermes-server.toml`).
    pub fn update_config(
        &mut self,
        id: &InstanceId,
        f: impl FnOnce(&mut ServerConfig),
        cx: &mut Context<Self>,
    ) -> Result<(), LocalError> {
        let Some(vm) = self.servers.iter_mut().find(|s| s.config.id == *id) else {
            return Err(LocalError::internal("unknown server"));
        };
        f(&mut vm.config);
        let cfg = vm.config.clone();
        self.repo.save(&cfg).map_err(|e| LocalError::from(&e))?;
        self.bump(id);
        cx.notify();
        Ok(())
    }

    pub fn update_prefs(&mut self, id: &InstanceId, f: impl FnOnce(&mut ServerPrefs), cx: &mut Context<Self>) {
        let Some(vm) = self.servers.iter_mut().find(|s| s.config.id == *id) else { return };
        f(&mut vm.prefs);
        vm.prefs.save(&vm.dir);
        self.bump(id);
        cx.notify();
    }

    pub fn rename(&mut self, id: &InstanceId, name: &str, cx: &mut Context<Self>) -> Result<(), LocalError> {
        let cfg = self.repo.rename(id, name).map_err(|e| LocalError::from(&e))?;
        if let Some(vm) = self.servers.iter_mut().find(|s| s.config.id == *id) {
            vm.config = cfg;
        }
        self.servers.sort_by_key(|s| s.config.name.to_lowercase());
        self.bump(id);
        cx.notify();
        Ok(())
    }

    /// Sets the Hermes icon (`key`) and, with `png`, writes `server-icon.png` (64×64); `png =
    /// None` with `write = true` removes `server-icon.png`.
    pub fn set_icon(
        &mut self,
        id: &InstanceId,
        key: Option<String>,
        png: Option<Vec<u8>>,
        write: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), LocalError> {
        let dir = self.dir(id);
        if write {
            match &png {
                Some(bytes) => hermes_local_servers::icon::set_icon(&dir, bytes).map_err(|e| LocalError::from(&e))?,
                None => hermes_local_servers::icon::remove_icon(&dir).map_err(|e| LocalError::from(&e))?,
            }
        }
        let image = load_icon(&dir);
        let has_icon = image.is_some();
        if let Some(vm) = self.servers.iter_mut().find(|s| s.config.id == *id) {
            vm.icon_image = image;
        }
        self.update_prefs(id, |p| p.icon = key, cx);
        self.update_config(id, |c| c.has_icon = has_icon, cx)?;
        Ok(())
    }

    pub fn accept_eula(&mut self, id: &InstanceId, cx: &mut Context<Self>) -> Result<(), LocalError> {
        let cfg = self.repo.accept_eula(id).map_err(|e| LocalError::from(&e))?;
        if let Some(vm) = self.servers.iter_mut().find(|s| s.config.id == *id) {
            vm.config = cfg;
            vm.eula_accepted = true;
        }
        if let Some(rt) = self.runtime.get_mut(id)
            && rt.state == RunState::NeedsEula
        {
            rt.state = RunState::Stopped;
        }
        self.bump(id);
        cx.notify();
        Ok(())
    }

    /// Moves the server folder to the trash.
    pub fn delete(&mut self, id: &InstanceId, cx: &mut Context<Self>) -> Result<(), LocalError> {
        if self.state(id).is_alive() {
            return Err(LocalError::from(&hermes_local_servers::LocalServerError::Running));
        }
        self.repo.delete(id, false).map_err(|e| LocalError::from(&e))?;
        self.servers.retain(|s| s.config.id != *id);
        self.runtime.remove(id);
        self.installs.remove(id);
        self.revision += 1;
        cx.notify();
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Console

    pub fn send_command(&mut self, id: &InstanceId, command: &str, cx: &mut Context<Self>) {
        let command = command.trim().trim_start_matches('/').to_owned();
        if command.is_empty() {
            return;
        }
        let mock = self.mock;
        let Some(rt) = self.runtime.get_mut(id) else { return };
        rt.push(None, LogEntry::Command(command.clone()));
        if mock {
            for line in super::mock::rcon_reply(&command).lines() {
                let raw = format!("[{} INFO]: {line}", crate::ui::server_hub::clock_now());
                if let Some(l) = rt.parser.push(&raw) {
                    rt.push(l.time.clone(), LogEntry::Server(l));
                }
            }
            cx.notify();
            return;
        }
        let Some(server) = rt.server.clone().filter(|_| rt.state.is_alive()) else {
            rt.hermes(Message::new("local-console-not-running"));
            cx.notify();
            return;
        };
        let task = crate::rt::spawn(cx, async move { server.send_command(&command).await });
        let id = id.clone();
        cx.spawn(async move |this, cx| {
            if let Ok(Err(e)) = task.await {
                let _ = this.update(cx, |m, cx| {
                    if let Some(rt) = m.runtime.get_mut(&id) {
                        rt.hermes(e.message());
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub fn clear_log(&mut self, id: &InstanceId, cx: &mut Context<Self>) {
        if let Some(rt) = self.runtime.get_mut(id) {
            rt.log.clear();
            cx.notify();
        }
    }

    // -----------------------------------------------------------------------
    // Power

    /// Starts a server: port check (frame 59), EULA check (frame 60), Java, spawn.
    pub fn start(&mut self, id: &InstanceId, cx: &mut Context<Self>) {
        let state = self.state(id);
        if state.is_alive() || state == RunState::Installing {
            return;
        }
        let Some(vm) = self.server(id).cloned() else { return };
        let rt = self.runtime.entry(id.clone()).or_default();
        rt.exit = None;
        rt.cause = None;
        rt.port_conflict = None;
        rt.players.clear();
        rt.tps = None;
        rt.progress = None;
        rt.cpu.clear();
        rt.mem.clear();
        rt.cpu_peak = 0.;
        if self.mock {
            super::local_mock::start(self, id, cx);
            return;
        }
        rt.state = RunState::Starting;
        rt.started_at = Some(Instant::now());
        rt.ready_at = None;
        rt.restart_paused = false;
        let taken: Vec<(InstanceId, String, u16, Option<u32>)> = self
            .servers
            .iter()
            .filter(|s| s.config.id != *id && self.state(&s.config.id).is_alive())
            .map(|s| {
                let pid = self.runtime.get(&s.config.id).and_then(|r| r.pid);
                (s.config.id.clone(), s.config.name.clone(), s.config.port, pid)
            })
            .collect();
        let services = Services::get(cx);
        let (dirs, http) = (services.dirs.clone(), services.http.clone());
        let catalog = self.catalog.clone();
        let repo = self.repo.clone();
        let manager = self.manager.clone();
        let id2 = id.clone();
        cx.notify();
        let task = crate::rt::spawn(cx, async move {
            prepare_start(&repo, &manager, &dirs, &http, catalog.as_ref(), &id2, &vm, &taken).await
        });
        let id = id.clone();
        self.tasks.insert(
            format!("start-{id}"),
            cx.spawn(async move |this, cx| {
                let result = task.await.unwrap_or_else(|e| Err(StartFail::Error(LocalError::internal(e))));
                let _ = this.update(cx, |m, cx| m.on_started(&id, result, cx));
            }),
        );
    }

    fn on_started(&mut self, id: &InstanceId, result: Result<Started, StartFail>, cx: &mut Context<Self>) {
        let auto_port = self.server(id).is_some_and(|s| s.prefs.auto_free_port);
        let rt = self.runtime.entry(id.clone()).or_default();
        match result {
            Ok(started) => {
                rt.state = RunState::Starting;
                rt.pid = Some(started.server.pid());
                rt.java_major = Some(started.java_major);
                rt.hermes(Message::new("local-log-starting").arg("command", started.summary));
                if started.isolation == ServerIsolation::AppContainer {
                    rt.hermes(Message::new("local-log-appcontainer"));
                }
                rt.server = Some(started.server.clone());
                let events = started.server.take_events();
                self.pump(id, started.server, events, cx);
                if let Some(vm) = self.servers.iter_mut().find(|s| s.config.id == *id) {
                    vm.config.last_started_at = Some(time::OffsetDateTime::now_utc());
                }
            }
            Err(StartFail::PortInUse(conflict)) => {
                if auto_port && let Some(p) = conflict.suggested {
                    rt.state = RunState::Stopped;
                    self.change_port_and_start(id, p, cx);
                    return;
                }
                rt.hermes(Message::new("local-log-port-in-use").arg("port", conflict.port.to_string()));
                rt.state = RunState::PortInUse;
                rt.port_conflict = Some(conflict);
            }
            Err(StartFail::Eula) => {
                rt.hermes(Message::new("local-log-eula"));
                rt.state = RunState::NeedsEula;
            }
            Err(StartFail::Error(e)) => {
                rt.hermes(e.message.clone());
                rt.state = RunState::Stopped;
                tracing::warn!("could not start the local server: {}", e.technical);
                toast_error(&e, cx);
            }
        }
        cx.notify();
    }

    /// Forwards the process events to the runtime (batched) and samples CPU/RAM.
    fn pump(
        &mut self,
        id: &InstanceId,
        server: Arc<RunningServer>,
        events: Option<tokio::sync::mpsc::UnboundedReceiver<ServerEvent>>,
        cx: &mut Context<Self>,
    ) {
        let mut tasks = Vec::new();
        if let Some(mut rx) = events {
            let id = id.clone();
            tasks.push(cx.spawn(async move |this, cx| {
                while let Some(first) = rx.recv().await {
                    let mut batch = vec![first];
                    while batch.len() < 256
                        && let Ok(ev) = rx.try_recv()
                    {
                        batch.push(ev);
                    }
                    let Ok(()) = this.update(cx, |m, cx| {
                        for ev in batch {
                            m.on_event(&id, ev, cx);
                        }
                        cx.notify();
                    }) else {
                        return;
                    };
                }
            }));
        }
        let id2 = id.clone();
        let sampled = server.clone();
        tasks.push(cx.spawn(async move |this, cx| {
            let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f32;
            loop {
                cx.background_executor().timer(SAMPLE_EVERY).await;
                if sampled.state() == ServerState::Stopped {
                    return;
                }
                let sample: Option<ResourceSample> = sampled.sample().ok();
                let Ok(()) = this.update(cx, |m, cx| m.on_sample(&id2, sample, threads, cx)) else { return };
            }
        }));
        if let Some(rt) = self.runtime.get_mut(id) {
            rt.tasks = tasks;
        }
    }

    fn on_sample(&mut self, id: &InstanceId, sample: Option<ResourceSample>, threads: f32, cx: &mut Context<Self>) {
        let kind = self.server(id).map(|s| s.config.kind);
        let Some(rt) = self.runtime.get_mut(id) else { return };
        if let Some(s) = sample {
            let per_core = s.cpu_percent * threads;
            rt.cpu.push(per_core);
            rt.cpu_peak = rt.cpu_peak.max(per_core);
            rt.mem_bytes = s.working_set_bytes;
            rt.mem.push(s.working_set_bytes as f32);
        }
        // Quiet `tps` poll (Paper/Purpur): the reply is not shown in the console.
        if rt.state == RunState::Running
            && kind.is_some_and(logic::has_tps_command)
            && rt.tps_asked.is_none_or(|t| t.elapsed() >= TPS_EVERY)
            && let Some(server) = rt.server.clone()
        {
            rt.tps_asked = Some(Instant::now());
            crate::rt::spawn(cx, async move {
                let _ = server.send_command("tps").await;
            })
            .detach();
        }
        cx.notify();
    }

    fn on_event(&mut self, id: &InstanceId, ev: ServerEvent, cx: &mut Context<Self>) {
        let Some(rt) = self.runtime.get_mut(id) else { return };
        match ev {
            ServerEvent::Log(line) => {
                let plain = line.plain();
                if let Some(fact) = logic::console_fact(&plain) {
                    match &fact {
                        ConsoleFact::Tps(v) => {
                            rt.tps = Some(*v);
                            if rt.tps_asked.is_some_and(|t| t.elapsed() < TPS_QUIET) {
                                return;
                            }
                        }
                        ConsoleFact::Progress(p) => rt.progress = Some(*p),
                        _ => logic::apply_players(&mut rt.players, &fact),
                    }
                }
                rt.push(line.time.clone(), LogEntry::Server(line));
            }
            ServerEvent::State(s) => {
                rt.state = match s {
                    ServerState::Starting => RunState::Starting,
                    ServerState::Running => RunState::Running,
                    ServerState::Stopping => RunState::Stopping,
                    ServerState::Stopped => rt.state,
                };
            }
            ServerEvent::Ready { elapsed } => {
                rt.ready_at = Some(Instant::now());
                rt.progress = None;
                rt.state = RunState::Running;
                rt.hermes(Message::new("local-log-ready").arg("seconds", format!("{:.1}", elapsed.as_secs_f32())));
                self.on_ready(id, cx);
            }
            ServerEvent::PortBindFailed => {
                rt.cause = Some(CrashCause::PortInUse);
            }
            ServerEvent::Sandbox(e) => {
                tracing::info!("local server sandbox event: {e:?}");
            }
            ServerEvent::Exited(report) => self.on_exit(id, report, cx),
        }
    }

    fn on_ready(&mut self, id: &InstanceId, cx: &mut Context<Self>) {
        if let Some(inst) = self.installs.get_mut(id)
            && !inst.finished
        {
            inst.set(InstallStep::FirstStart, StepState::Done);
            inst.set(InstallStep::Ready, StepState::Done);
            inst.finished = true;
        }
        let _ = cx;
    }

    fn on_exit(&mut self, id: &InstanceId, report: ExitReport, cx: &mut Context<Self>) {
        let (auto_restart, port) = self.server(id).map(|s| (s.prefs.auto_restart, s.config.port)).unwrap_or((false, 0));
        let Some(rt) = self.runtime.get_mut(id) else { return };
        rt.server = None;
        rt.tasks.clear();
        rt.pid = None;
        rt.last_mem_bytes = rt.mem_bytes;
        rt.progress = None;
        let cause = logic::crash_cause(&report.log_tail).or(rt.cause.clone());
        let secs = report.uptime.as_secs();
        rt.hermes(Message::new("local-log-exited").arg("code", report.code).arg("seconds", secs as i64));
        let restart = std::mem::take(&mut rt.restart_pending);
        if report.crashed {
            if cause == Some(CrashCause::PortInUse) {
                rt.state = RunState::PortInUse;
                rt.port_conflict = Some(PortConflict { port, used_by: None, suggested: None });
            } else if cause == Some(CrashCause::Eula) {
                rt.state = RunState::NeedsEula;
            } else {
                rt.state = RunState::Crashed;
            }
            rt.cause = cause;
            rt.exit = Some(report);
            // Crash loop guard: at most MAX_AUTO_RESTARTS in RESTART_WINDOW, then pause.
            let mut again = false;
            if auto_restart && rt.state == RunState::Crashed {
                let now = Instant::now();
                if logic::may_auto_restart(&rt.restarts, now) {
                    rt.restarts.push(now);
                    let n = rt.restarts.len();
                    rt.hermes(Message::new("local-log-auto-restart").arg("attempt", n as i64));
                    again = true;
                } else {
                    rt.restart_paused = true;
                    rt.hermes(Message::new("local-log-auto-restart-paused"));
                }
            }
            if let Some(inst) = self.installs.get_mut(id)
                && !inst.finished
            {
                inst.set(InstallStep::FirstStart, StepState::Failed);
                inst.error = Some(Message::new("local-install-first-start-failed"));
            }
            if again {
                self.start(id, cx);
            }
        } else {
            rt.state = RunState::Stopped;
            rt.exit = Some(report);
            if restart {
                self.start(id, cx);
            }
        }
        self.manager.forget_stopped();
        cx.notify();
    }

    /// Graceful stop (`stop`, then kill after the timeout), with the optional `say` countdown.
    pub fn stop(&mut self, id: &InstanceId, cx: &mut Context<Self>) {
        let timeout = self.server(id).map(|s| s.config.stop_timeout_secs).unwrap_or(60);
        let warn = self.server(id).map(|s| s.prefs.stop_warning_secs).unwrap_or(0);
        let mock = self.mock;
        let Some(rt) = self.runtime.get_mut(id) else { return };
        if !rt.state.is_alive() {
            return;
        }
        if mock {
            super::local_mock::stop(self, id, cx);
            return;
        }
        rt.state = RunState::Stopping;
        rt.hermes(Message::new("local-log-stopping"));
        let Some(server) = rt.server.clone() else { return };
        let players = !rt.players.is_empty();
        crate::rt::spawn(cx, async move {
            if warn > 0 && players {
                let _ = server.send_command(&format!("say Server stopping in {warn} s")).await;
                tokio::time::sleep(Duration::from_secs(u64::from(warn))).await;
            }
            server.stop(Duration::from_secs(u64::from(timeout))).await
        })
        .detach();
        cx.notify();
    }

    pub fn restart(&mut self, id: &InstanceId, cx: &mut Context<Self>) {
        let state = self.state(id);
        if !state.is_alive() {
            self.start(id, cx);
            return;
        }
        if let Some(rt) = self.runtime.get_mut(id) {
            rt.restart_pending = true;
        }
        if self.mock {
            super::local_mock::stop(self, id, cx);
            self.start(id, cx);
            return;
        }
        self.stop(id, cx);
    }

    pub fn kill(&mut self, id: &InstanceId, cx: &mut Context<Self>) {
        if self.mock {
            super::local_mock::stop(self, id, cx);
            return;
        }
        let Some(rt) = self.runtime.get_mut(id) else { return };
        if let Some(s) = rt.server.clone() {
            rt.hermes(Message::new("local-log-killed"));
            s.kill();
        }
        cx.notify();
    }

    /// Stops every running server (Quit).
    pub fn stop_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<InstanceId> = self.running().into_iter().map(|(id, _)| id).collect();
        for id in ids {
            self.stop(&id, cx);
        }
    }

    /// Window closed: stops the servers set to "Stop when Hermes closes".
    pub fn on_window_closed(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<InstanceId> = self
            .servers
            .iter()
            .filter(|s| s.prefs.on_close == OnClose::Stop && self.state(&s.config.id).is_alive())
            .map(|s| s.config.id.clone())
            .collect();
        for id in ids {
            self.stop(&id, cx);
        }
    }

    /// Port in use (frame 59): writes `server-port` and starts.
    pub fn change_port_and_start(&mut self, id: &InstanceId, port: u16, cx: &mut Context<Self>) {
        if let Err(e) = self.set_port(id, port, cx) {
            toast_error(&e, cx);
            return;
        }
        if let Some(rt) = self.runtime.get_mut(id) {
            rt.port_conflict = None;
            rt.state = RunState::Stopped;
        }
        self.start(id, cx);
    }

    pub fn set_port(&mut self, id: &InstanceId, port: u16, cx: &mut Context<Self>) -> Result<(), LocalError> {
        let mut props = self.repo.properties(id).map_err(|e| LocalError::from(&e))?;
        props.set("server-port", &port.to_string());
        self.repo.save_properties(id, &props).map_err(|e| LocalError::from(&e))?;
        if let Some(vm) = self.servers.iter_mut().find(|s| s.config.id == *id) {
            vm.config.port = port;
        }
        self.bump(id);
        cx.notify();
        Ok(())
    }

    /// Leaves the port/EULA/crash state (the banner's "Not now").
    pub fn dismiss_issue(&mut self, id: &InstanceId, cx: &mut Context<Self>) {
        if let Some(rt) = self.runtime.get_mut(id)
            && matches!(rt.state, RunState::PortInUse | RunState::NeedsEula | RunState::Crashed)
        {
            rt.state = RunState::Stopped;
            rt.port_conflict = None;
            cx.notify();
        }
    }

    /// Disables a plugin jar (`plugins/<name>*.jar`) and starts (crash screen, frame 58).
    pub fn start_without_plugin(&mut self, id: &InstanceId, plugin: &str, cx: &mut Context<Self>) {
        let dir = self.dir(id);
        if !self.mock {
            use hermes_local_servers::content::{self, ContentFolder};
            let jars = content::list(&dir, ContentFolder::Plugins).unwrap_or_default();
            let wanted = plugin.to_lowercase();
            let hit = jars.iter().find(|j| {
                j.enabled
                    && (j.plugin.as_ref().is_some_and(|p| p.name.to_lowercase() == wanted)
                        || j.file_name.to_lowercase().starts_with(&wanted))
            });
            if let Some(j) = hit
                && let Err(e) = content::set_enabled(&dir, ContentFolder::Plugins, &j.file_name, false, false)
            {
                toast_error(&LocalError::from(&e), cx);
                return;
            }
        }
        if let Some(rt) = self.runtime.get_mut(id) {
            rt.hermes(Message::new("local-log-plugin-disabled").arg("name", plugin.to_owned()));
            rt.state = RunState::Stopped;
            rt.restarts.clear();
        }
        self.start(id, cx);
    }

    // -----------------------------------------------------------------------
    // Create / import

    /// The wizard's "Create server": creates the folder now (so it shows in the Hub) and runs
    /// the download/install as a job; the first start follows when asked.
    pub fn create(&mut self, req: CreateRequest, cx: &mut Context<Self>) -> Result<InstanceId, LocalError> {
        if self.mock {
            return Ok(super::local_mock::create(self, req, cx));
        }
        let mut cfg = self
            .repo
            .create(NewServer {
                name: req.name.clone(),
                kind: req.kind,
                game_version: req.game.clone(),
                build: req.build.clone(),
                port: req.port,
                java: req.java.clone(),
            })
            .map_err(|e| LocalError::from(&e))?;
        let id = cfg.id.clone();
        let dir = self.repo.dir(&id);
        let prefs = ServerPrefs { icon: req.icon.clone(), ..ServerPrefs::default() };
        prefs.save(&dir);
        // Properties and icon right away: nothing here needs the download.
        let mut props = self.repo.properties(&id).map_err(|e| LocalError::from(&e))?;
        props.set("max-players", &req.max_players.to_string());
        props.set("difficulty", &req.difficulty);
        props.set("gamemode", &req.gamemode);
        props.set("white-list", if req.whitelist { "true" } else { "false" });
        props.set("enforce-whitelist", if req.whitelist { "true" } else { "false" });
        self.repo.save_properties(&id, &props).map_err(|e| LocalError::from(&e))?;
        if let Some(png) = &req.icon_png {
            match hermes_local_servers::icon::set_icon(&dir, png) {
                Ok(()) => cfg.has_icon = true,
                Err(e) => tracing::warn!("could not write server-icon.png: {e}"),
            }
            let _ = self.repo.save(&cfg);
        }
        self.servers.push(LocalServerVm {
            config: cfg.clone(),
            dir: dir.clone(),
            prefs,
            eula_accepted: false,
            max_players: Some(req.max_players),
            revision: self.revision,
            icon_image: load_icon(&dir),
        });
        self.servers.sort_by_key(|s| s.config.name.to_lowercase());
        let mut vm = InstallVm::default();
        vm.set(InstallStep::Download, StepState::Running);
        self.installs.insert(id.clone(), vm);
        self.run_install(id.clone(), req, cx);
        cx.notify();
        Ok(id)
    }

    fn run_install(&mut self, id: InstanceId, req: CreateRequest, cx: &mut Context<Self>) {
        let Some(catalog) = self.catalog.clone() else { return };
        let services = Services::get(cx);
        let (dirs, http, downloader) = (services.dirs.clone(), services.http.clone(), (*services.downloader).clone());
        let repo = self.repo.clone();
        let model = cx.entity().downgrade();
        let title = Message::new("local-job-install").arg("name", req.name.clone());
        let request = crate::services::JobRequest::new(hermes_core::jobs::JobKind::InstallInstance, title)
            .instance(format!("server:{id}"));
        let id_job = id.clone();
        let req_job = req.clone();
        // Steps are reported to the model through a channel (the job runs on tokio).
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<StepUpdate>();
        let job = crate::services::AppModels::get(cx).jobs.update(cx, |jobs, cx| {
            jobs.submit(
                request,
                move |ctx| {
                    let (catalog, dirs, http, downloader, repo) =
                        (catalog.clone(), dirs.clone(), http.clone(), downloader.clone(), repo.clone());
                    let (id, req, tx) = (id_job.clone(), req_job.clone(), tx.clone());
                    async move {
                        install_job(ctx, catalog, dirs, http, downloader, repo, id, req, tx).await.map_err(|e| {
                            crate::services::user_error_from(
                                Message::new("error-title-generic"),
                                e.message,
                                e.technical,
                            )
                        })
                    }
                },
                |_: (), _| {},
                cx,
            )
        });
        if let Some(vm) = self.installs.get_mut(&id) {
            vm.job = Some(job);
        }
        let start_after = req.start_after;
        self.tasks.insert(
            format!("install-{id}"),
            cx.spawn(async move |_, cx| {
                use futures::StreamExt as _;
                while let Some(up) = rx.next().await {
                    let Ok(()) = model.update(cx, |m, cx| m.on_install_update(&id, up, start_after, cx)) else {
                        return;
                    };
                }
            }),
        );
    }

    fn on_install_update(&mut self, id: &InstanceId, up: StepUpdate, start_after: bool, cx: &mut Context<Self>) {
        let Some(vm) = self.installs.get_mut(id) else { return };
        match up {
            StepUpdate::Step(step, state, detail) => {
                vm.set(step, state);
                if detail.is_some() {
                    vm.detail[step.index()] = detail;
                }
            }
            StepUpdate::Fraction(f) => vm.fraction = Some(f),
            StepUpdate::Failed(e) => {
                for (i, s) in vm.steps.iter_mut().enumerate() {
                    if *s == StepState::Running {
                        *s = StepState::Failed;
                        vm.elapsed[i] = vm.started[i].map(|t| t.elapsed());
                    }
                }
                vm.error = Some(e.message);
                vm.technical = Some(e.technical);
            }
            StepUpdate::Installed(cfg) => {
                let eula = cfg.eula_accepted_at.is_some();
                if let Some(s) = self.servers.iter_mut().find(|s| s.config.id == *id) {
                    s.config = *cfg;
                    s.eula_accepted = eula;
                }
                self.bump(id);
                if let Some(vm) = self.installs.get_mut(id) {
                    if start_after {
                        vm.set(InstallStep::FirstStart, StepState::Running);
                    } else {
                        vm.set(InstallStep::FirstStart, StepState::Skipped);
                        vm.set(InstallStep::Ready, StepState::Done);
                        vm.finished = true;
                    }
                }
                if start_after {
                    self.start(id, cx);
                }
            }
        }
        cx.notify();
    }

    /// Cancels a running install (the folder stays; it can be deleted or reinstalled).
    pub fn cancel_install(&mut self, id: &InstanceId, cx: &mut Context<Self>) {
        if let Some(job) = self.installs.get(id).and_then(|i| i.job) {
            crate::services::AppModels::get(cx).jobs.update(cx, |j, cx| j.cancel(job, cx));
        }
        if let Some(vm) = self.installs.get_mut(id) {
            vm.error = Some(Message::new("local-install-cancelled"));
        }
        cx.notify();
    }

    /// "Import folder": registers an existing server folder (copied under `<data>/servers/`).
    /// The type and version are detected from the jars; the EULA is never accepted here.
    pub fn import_folder(&mut self, source: PathBuf, cx: &mut Context<Self>) -> Task<Result<InstanceId, LocalError>> {
        if self.mock {
            return Task::ready(Err(LocalError {
                message: Message::new("toast-mock-action"),
                technical: String::new(),
            }));
        }
        let repo = self.repo.clone();
        let taken: Vec<u16> = self.servers.iter().map(|s| s.config.port).collect();
        let task = crate::rt::spawn_blocking(cx, move || import_folder(&repo, &source, &taken));
        cx.spawn(async move |this, cx| {
            let id = task.await.map_err(LocalError::internal)??;
            let _ = this.update(cx, |m, cx| m.reload(cx));
            Ok(id)
        })
    }
}

// ---------------------------------------------------------------------------
// Background work

fn read_server(repo: &ServerRepo, id: &InstanceId) -> Option<LocalServerVm> {
    let config = repo.load(id).ok()?;
    Some(vm_of(repo.dir(id), config))
}

pub(super) fn vm_of(dir: PathBuf, config: ServerConfig) -> LocalServerVm {
    let eula_accepted = hermes_local_servers::eula::eula_accepted(&dir).unwrap_or(false);
    let props = hermes_local_servers::Properties::load(&dir.join("server.properties")).ok();
    let max_players = props.as_ref().and_then(|p| p.get("max-players")).and_then(|v| v.trim().parse().ok());
    let prefs = ServerPrefs::load(&dir);
    let mut config = config;
    let icon_image = load_icon(&dir);
    config.has_icon = icon_image.is_some();
    LocalServerVm { config, dir, prefs, eula_accepted, max_players, revision: 0, icon_image }
}

/// `server-icon.png` as an image (untrusted file: size-capped, PNG signature checked).
pub fn load_icon(dir: &Path) -> Option<Arc<gpui_kit::Image>> {
    let path = dir.join(hermes_local_servers::icon::ICON_FILE);
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    bytes
        .starts_with(&[0x89, b'P', b'N', b'G'])
        .then(|| Arc::new(gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, bytes)))
}

type Listed = (Vec<LocalServerVm>, Vec<BrokenServer>);

fn list_servers(repo: &ServerRepo) -> Result<Listed, String> {
    let listed = repo.list().map_err(|e| e.to_string())?;
    let mut ok = Vec::new();
    let mut broken = Vec::new();
    for s in listed {
        match s.config {
            Ok(cfg) => ok.push(vm_of(s.dir, cfg)),
            Err(error) => broken.push(BrokenServer { dir: s.dir, error }),
        }
    }
    Ok((ok, broken))
}

struct Started {
    server: Arc<RunningServer>,
    summary: String,
    java_major: u32,
    isolation: ServerIsolation,
}

enum StartFail {
    PortInUse(PortConflict),
    Eula,
    Error(LocalError),
}

/// `java -Xms1G -Xmx4G -jar paper-1.21.4-232.jar nogui` (paths shortened, `-D` flags left out).
pub fn command_summary(args: &[String]) -> String {
    let mut out = vec!["java".to_owned()];
    for a in args {
        if a.starts_with("-D") {
            continue;
        }
        let shown = if let Some(p) = a.strip_prefix('@') {
            format!("@{}", Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        } else if Path::new(a).is_absolute() {
            Path::new(a).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            a.clone()
        };
        out.push(shown);
    }
    out.join(" ")
}

#[allow(clippy::too_many_arguments)]
async fn prepare_start(
    repo: &ServerRepo,
    manager: &ServerManager,
    dirs: &hermes_store::DataDirs,
    http: &hermes_net::HttpClient,
    catalog: Option<&Catalog>,
    id: &InstanceId,
    vm: &LocalServerVm,
    others: &[(InstanceId, String, u16, Option<u32>)],
) -> Result<Started, StartFail> {
    let err = |e: hermes_local_servers::LocalServerError| StartFail::Error(LocalError::from(&e));
    let cfg = repo.load(id).map_err(err)?;
    let dir = repo.dir(id);
    // Port first (frame 59): the start command checks it too, but here we can name the user.
    let props = repo.properties(id).map_err(err)?;
    if let Some(port) = process::first_busy_port(&props) {
        let used_by = others.iter().find(|o| o.2 == port).map(|o| (o.0.clone(), o.1.clone(), o.3));
        let taken: Vec<u16> = others.iter().map(|o| o.2).collect();
        let ip = props.get("server-ip").map(str::to_owned);
        let suggested = logic::next_free_port(port + 1, &taken, |p| process::port_in_use(ip.as_deref(), p));
        return Err(StartFail::PortInUse(PortConflict { port, used_by, suggested }));
    }
    let release_time = match catalog {
        Some(c) => c.release_time(&cfg.game_version).await,
        None => None,
    };
    let eula_required = hermes_local_servers::eula::eula_required(&cfg.game_version, release_time.as_deref());
    if eula_required && !hermes_local_servers::eula::eula_accepted(&dir).unwrap_or(false) {
        return Err(StartFail::Eula);
    }
    let major = match (cfg.java_major, catalog) {
        (Some(m), _) => m,
        (None, Some(c)) => c.vanilla_java_major(&cfg.game_version).await.unwrap_or(21),
        (None, None) => 21,
    };
    let java8_only = cfg.kind.mod_loader().is_some_and(|l| hermes_java::requires_java8_only(l, &cfg.game_version));
    let cancel = tokio_util::sync::CancellationToken::new();
    let runtime = hermes_local_servers::java::select_runtime(
        dirs,
        http,
        &cfg.java,
        major,
        java8_only,
        &hermes_core::NullProgress,
        &cancel,
    )
    .await
    .map_err(err)?;
    let req = process::start_command(&cfg, &dir, &runtime, &dirs.root, eula_required).map_err(|e| match e {
        hermes_local_servers::LocalServerError::EulaNotAccepted => StartFail::Eula,
        hermes_local_servers::LocalServerError::PortInUse { port } => {
            StartFail::PortInUse(PortConflict { port, used_by: None, suggested: None })
        }
        e => err(e),
    })?;
    let summary = command_summary(&req.args);
    let isolation = req.isolation;
    let server = manager.start(id, req, &dir).map_err(err)?;
    let mut cfg = cfg;
    cfg.last_started_at = Some(time::OffsetDateTime::now_utc());
    let _ = repo.save(&cfg);
    let _ = vm;
    Ok(Started { server, summary, java_major: runtime.major, isolation })
}

enum StepUpdate {
    Step(InstallStep, StepState, Option<Message>),
    Fraction(f32),
    Failed(LocalError),
    Installed(Box<ServerConfig>),
}

type StepTx = futures::channel::mpsc::UnboundedSender<StepUpdate>;

/// Forwards the installer's progress to the job and to the install screen.
struct InstallSink {
    job: Arc<dyn hermes_core::ProgressSink>,
    tx: StepTx,
}

impl hermes_core::ProgressSink for InstallSink {
    fn stage(&self, stage: Stage) {
        self.job.stage(stage);
    }

    fn bytes(&self, done: u64, total: Option<u64>) {
        self.job.bytes(done, total);
        if let Some(t) = total.filter(|t| *t > 0) {
            let _ = self.tx.unbounded_send(StepUpdate::Fraction((done as f64 / t as f64).clamp(0., 1.) as f32));
        }
    }

    fn items(&self, done: u32, total: u32) {
        self.job.items(done, total);
    }

    fn log(&self, level: LogLevel, msg: &str) {
        self.job.log(level, msg);
    }
}

#[allow(clippy::too_many_arguments)]
async fn install_job(
    ctx: crate::services::JobCtx,
    catalog: Catalog,
    dirs: hermes_store::DataDirs,
    http: hermes_net::HttpClient,
    downloader: hermes_net::Downloader,
    repo: ServerRepo,
    id: InstanceId,
    req: CreateRequest,
    tx: StepTx,
) -> Result<(), LocalError> {
    let send = |u: StepUpdate| {
        let _ = tx.unbounded_send(u);
    };
    let r = async {
        let err = |e: hermes_local_servers::LocalServerError| LocalError::from(&e);
        ctx.stage(Stage::ResolvingVersion);
        let resolved = catalog.resolve(req.kind, &req.game, req.build.as_deref()).await.map_err(err)?;
        let mut cfg = repo.load(&id).map_err(err)?;
        let dir = repo.dir(&id);
        // Java first: Forge installers run with it.
        send(StepUpdate::Step(InstallStep::Java, StepState::Running, None));
        let sink = InstallSink { job: ctx.sink(), tx: tx.clone() };
        let runtime = hermes_local_servers::java::select_runtime(
            &dirs,
            &http,
            &cfg.java,
            resolved.java_major,
            resolved.java8_only,
            &sink,
            &ctx.cancel,
        )
        .await
        .map_err(err)?;
        send(StepUpdate::Step(
            InstallStep::Java,
            StepState::Done,
            Some(Message::new("local-install-java-done").arg("major", i64::from(runtime.major))),
        ));
        let installer = hermes_local_servers::install::Installer::new(dirs.clone(), downloader);
        installer.install(&mut cfg, &dir, &resolved, Some(&runtime), &sink, &ctx.cancel).await.map_err(err)?;
        repo.save(&cfg).map_err(err)?;
        send(StepUpdate::Step(
            InstallStep::Download,
            StepState::Done,
            Some(Message::new("local-install-download-done").arg("build", resolved.build.clone())),
        ));
        // EULA: only when the user ticked the box in the wizard.
        let release = catalog.release_time(&req.game).await;
        if hermes_local_servers::eula::eula_required(&req.game, release.as_deref()) {
            if req.eula_accepted {
                cfg = repo.accept_eula(&id).map_err(err)?;
                send(StepUpdate::Step(InstallStep::Eula, StepState::Done, None));
            } else {
                send(StepUpdate::Step(InstallStep::Eula, StepState::Skipped, None));
            }
        } else {
            send(StepUpdate::Step(InstallStep::Eula, StepState::Skipped, None));
        }
        send(StepUpdate::Step(InstallStep::Apply, StepState::Done, None));
        Ok::<_, LocalError>(cfg)
    }
    .await;
    match r {
        Ok(cfg) => {
            send(StepUpdate::Installed(Box::new(cfg)));
            Ok(())
        }
        Err(e) => {
            send(StepUpdate::Failed(e.clone()));
            Err(e)
        }
    }
}

/// Copies an existing server folder under the repository and writes `hermes-server.toml`.
fn import_folder(repo: &ServerRepo, source: &Path, taken: &[u16]) -> Result<InstanceId, LocalError> {
    let err = |e: hermes_local_servers::LocalServerError| LocalError::from(&e);
    if !source.is_dir() {
        return Err(LocalError::internal("not a folder"));
    }
    let detected = detect_server(source);
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Server".into());
    let props = hermes_local_servers::Properties::load(&source.join("server.properties")).unwrap_or_default();
    let port = props
        .get("server-port")
        .and_then(|p| p.trim().parse().ok())
        .unwrap_or_else(|| logic::next_free_port(logic::DEFAULT_PORT, taken, |_| false).unwrap_or(logic::DEFAULT_PORT));
    let mut cfg = repo
        .create(NewServer {
            name: unique_name(repo, &name),
            kind: detected.kind,
            game_version: detected.game.clone(),
            build: None,
            port,
            java: ServerJava::default(),
        })
        .map_err(err)?;
    let dir = repo.dir(&cfg.id);
    copy_tree(source, &dir).map_err(|e| LocalError::internal(format!("copy: {e}")))?;
    // The imported `eula.txt` is kept as it is: Hermes never changes it on its own.
    cfg.launch = detected.launch;
    cfg.java_major = detected.java_major;
    cfg.port = port;
    repo.save(&cfg).map_err(err)?;
    let prefs = ServerPrefs { imported: true, ..ServerPrefs::default() };
    prefs.save(&dir);
    Ok(cfg.id)
}

fn unique_name(repo: &ServerRepo, base: &str) -> String {
    let existing: Vec<String> = repo
        .list()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| s.config.ok().map(|c| c.name.to_lowercase()))
        .collect();
    let base: String = base.chars().filter(|c| !c.is_control()).take(48).collect();
    let base = if base.trim().is_empty() { "Server".to_owned() } else { base };
    if !existing.contains(&base.to_lowercase()) {
        return base;
    }
    (2..1000).map(|n| format!("{base} ({n})")).find(|n| !existing.contains(&n.to_lowercase())).unwrap_or(base)
}

/// What an imported folder contains.
#[derive(Debug, Clone, PartialEq)]
pub struct Detected {
    pub kind: ServerKind,
    pub game: String,
    pub launch: Option<hermes_local_servers::LaunchTarget>,
    pub java_major: Option<u32>,
}

/// Guesses the server type and version of a folder from its jar names and launcher files.
pub fn detect_server(dir: &Path) -> Detected {
    use hermes_local_servers::LaunchTarget;
    let files: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    let jars: Vec<&String> = files.iter().filter(|f| f.to_lowercase().ends_with(".jar")).collect();
    let lower = |s: &str| s.to_lowercase();
    let version_in = |name: &str| -> Option<String> {
        name.trim_end_matches(".jar")
            .split(['-', '_'])
            .find(|p| p.starts_with("1.") || p.chars().next().is_some_and(|c| c.is_ascii_digit()) && p.contains('.'))
            .map(str::to_owned)
    };
    // Forge/NeoForge 1.17+: libraries/net/minecraftforge|neoforged/.../win_args.txt.
    for (loader, kind) in
        [("net/neoforged/neoforge", ServerKind::NeoForge), ("net/minecraftforge/forge", ServerKind::Forge)]
    {
        let base = dir.join("libraries").join(loader);
        if let Ok(rd) = std::fs::read_dir(&base)
            && let Some(ver) = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).next()
        {
            let game = if kind == ServerKind::Forge {
                ver.split('-').next().unwrap_or_default().to_owned()
            } else {
                hermes_local_servers::catalog::neoforge_game(&ver).unwrap_or_default()
            };
            let rel = format!("libraries/{loader}/{ver}");
            let launch = Some(LaunchTarget::ArgsFile {
                windows: format!("{rel}/win_args.txt"),
                unix: format!("{rel}/unix_args.txt"),
            });
            return Detected { kind, game, launch, java_major: None };
        }
    }
    let find = |pred: &dyn Fn(&str) -> bool| jars.iter().find(|j| pred(&lower(j))).map(|s| (*s).clone());
    let table: [(&str, ServerKind); 7] = [
        ("purpur", ServerKind::Purpur),
        ("folia", ServerKind::Folia),
        ("paper", ServerKind::Paper),
        ("fabric-server", ServerKind::Fabric),
        ("mohist", ServerKind::Mohist),
        ("arclight", ServerKind::ArclightForge),
        ("forge", ServerKind::Forge),
    ];
    for (needle, kind) in table {
        if let Some(jar) = find(&|j: &str| j.contains(needle)) {
            let game = version_in(&jar).unwrap_or_default();
            return Detected { kind, game, launch: Some(LaunchTarget::Jar { jar }), java_major: None };
        }
    }
    let jar = find(&|j: &str| j.starts_with("server") || j.starts_with("minecraft_server"))
        .or_else(|| jars.first().map(|s| (*s).clone()));
    let game = jar.as_deref().and_then(version_in).unwrap_or_default();
    Detected { kind: ServerKind::Vanilla, game, launch: jar.map(|jar| LaunchTarget::Jar { jar }), java_major: None }
}

/// Recursive copy (symlinks skipped).
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let ft = e.file_type()?;
        let dest = to.join(e.file_name());
        if ft.is_dir() {
            copy_tree(&e.path(), &dest)?;
        } else if ft.is_file() {
            // The repository already wrote its own config and properties.
            if e.file_name() == hermes_local_servers::server::CONFIG_FILE {
                continue;
            }
            std::fs::copy(e.path(), &dest)?;
        }
    }
    Ok(())
}

/// Plain lines of a server's log for the clipboard (crash report).
pub fn report_text(rt: &Runtime, name: &str) -> String {
    let mut out = format!("{name}\n");
    if let Some(e) = &rt.exit {
        out.push_str(&format!("exit code {} after {} s\n", e.code, e.uptime.as_secs()));
        for l in &e.log_tail {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// Whether a line is a server line (not Hermes', not a command).
pub fn is_server_line(row: &LogRow) -> bool {
    matches!(&row.entry, LogEntry::Server(l) if l.kind != LineKind::Echo)
}

/// For the console: does this row match the text filter (lowercase)?
pub fn row_plain(row: &LogRow, cx: &App) -> String {
    match &row.entry {
        LogEntry::Server(l) => l.plain(),
        LogEntry::Hermes(m) => cx.global::<crate::i18n::I18n>().message(m),
        LogEntry::Command(c) => c.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_summary_shortens_paths() {
        let args: Vec<String> = [
            "-Xms1G",
            "-Xmx4G",
            "-Dfile.encoding=UTF-8",
            if cfg!(windows) { "C:\\data\\servers\\a\\paper-1.21.4-232.jar" } else { "/data/servers/a/paper.jar" },
            "nogui",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let mut with_jar = args.clone();
        with_jar.insert(3, "-jar".into());
        let s = command_summary(&with_jar);
        assert!(s.starts_with("java -Xms1G -Xmx4G -jar paper"), "{s}");
        assert!(s.ends_with("nogui"));
        assert!(!s.contains("file.encoding"));
    }

    #[test]
    fn detects_folders() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("paper-1.21.4-232.jar"), b"x").unwrap();
        let d = detect_server(tmp.path());
        assert_eq!(d.kind, ServerKind::Paper);
        assert_eq!(d.game, "1.21.4");
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("libraries/net/minecraftforge/forge/1.20.1-47.3.0")).unwrap();
        let d = detect_server(tmp.path());
        assert_eq!(d.kind, ServerKind::Forge);
        assert_eq!(d.game, "1.20.1");
        assert!(matches!(d.launch, Some(hermes_local_servers::LaunchTarget::ArgsFile { .. })));
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("server.jar"), b"x").unwrap();
        assert_eq!(detect_server(tmp.path()).kind, ServerKind::Vanilla);
    }

    #[test]
    fn prefs_roundtrip_and_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let p = ServerPrefs::load(tmp.path());
        assert!(p.auto_restart, "auto-restart is on by default");
        assert_eq!(p.on_close, OnClose::KeepRunning, "servers keep running when the window closes");
        let p = ServerPrefs { on_close: OnClose::Stop, icon: Some("builtin/grass".into()), ..p };
        p.save(tmp.path());
        assert_eq!(ServerPrefs::load(tmp.path()), p);
    }

    #[test]
    fn install_steps_count() {
        let mut vm = InstallVm::default();
        vm.set(InstallStep::Download, StepState::Running);
        vm.set(InstallStep::Download, StepState::Done);
        vm.set(InstallStep::Eula, StepState::Skipped);
        assert_eq!(vm.done_count(), 2);
        assert!(vm.elapsed[0].is_some());
        assert!(vm.installing(), "still downloading");
        vm.set(InstallStep::FirstStart, StepState::Running);
        assert!(!vm.installing(), "the first start may begin");
    }

    #[test]
    fn run_states() {
        assert!(RunState::Running.is_alive() && RunState::Stopping.is_alive());
        assert!(!RunState::Crashed.is_alive() && !RunState::PortInUse.is_alive());
    }
}
