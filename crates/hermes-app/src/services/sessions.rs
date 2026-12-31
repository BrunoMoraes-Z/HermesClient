//! Running games: start (through a `Launch` job), log buffers, stop, and the last session's log
//! after the game exits.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui_kit::{App, Context, Task};
use hermes_core::jobs::JobKind;
use hermes_core::{Message, PlayTime};
use hermes_launch::GameRequest;
use time::OffsetDateTime;
use tokio::sync::oneshot::error::TryRecvError;
use tokio_util::sync::CancellationToken;

use super::game_links::{self, LinkGate};
use super::jobs::JobRequest;
use super::launch::{self, LaunchOptions, LaunchRequest, LaunchedGame};
use super::logs::{LogKind, LogLine};
use super::{AppModels, user_error_from};

/// Lines kept per session (older lines are dropped).
pub const MAX_SESSION_LINES: usize = 50_000;
/// Logs are pulled from the game at this interval.
const PUMP_INTERVAL: Duration = Duration::from_millis(50);

pub struct GameSession {
    pub instance_id: String,
    pub instance_name: String,
    pub started: OffsetDateTime,
    /// `HH:MM` local time (running pill).
    pub started_label: String,
    pub pid: Option<u32>,
    pub logs: Vec<LogLine>,
    /// Bumped when lines are appended (the Logs tab follows the tail).
    pub revision: u64,
    /// Sandbox lines in this session (footer "N violations blocked").
    pub sandbox_events: u32,
    /// `Some(code)` once the game exited.
    pub exit: Option<Option<i32>>,
    /// Port of the world this game opened to LAN (last one announced in its log).
    pub lan_port: Option<u16>,
    /// Runs in an AppContainer: a world it opens to LAN cannot be reached from this PC
    /// (inbound loopback stays blocked), so it cannot be shared.
    pub isolated: bool,
    /// Bedrock: the game is not a child of the launcher. "Stop" only asks it to close, and
    /// quitting Hermes leaves it running.
    pub bedrock: bool,
    kill: Option<CancellationToken>,
    _pump: Option<Task<()>>,
}

impl GameSession {
    pub fn is_running(&self) -> bool {
        self.exit.is_none()
    }

    fn push(&mut self, line: LogLine) {
        if line.kind == LogKind::Sandbox {
            self.sandbox_events += 1;
        }
        if let Some(port) = hermes_tunnel::detect_lan_port(&line.text) {
            self.lan_port = Some(port);
        }
        self.logs.push(line);
        if self.logs.len() > MAX_SESSION_LINES {
            let excess = self.logs.len() - MAX_SESSION_LINES;
            self.logs.drain(..excess);
        }
        self.revision += 1;
    }
}

pub struct RunningSessions {
    pub sessions: Vec<GameSession>,
    /// Last finished session per instance (its log stays viewable).
    pub finished: HashMap<String, GameSession>,
    /// Rate limit of the links/folders each running game asks to open.
    link_gates: HashMap<String, LinkGate>,
    /// Instances whose next launch runs without the sandbox, once (Share world: a world opened
    /// to LAN inside an AppContainer cannot be reached from this PC). The saved policy is kept.
    pub unsandboxed_once: HashSet<String>,
}

fn local_now() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

impl RunningSessions {
    pub fn new(mock: bool) -> Self {
        let mut s = Self {
            sessions: Vec::new(),
            finished: HashMap::new(),
            link_gates: HashMap::new(),
            unsandboxed_once: HashSet::new(),
        };
        if mock {
            let mut session = GameSession {
                instance_id: "create-ab".into(),
                instance_name: "Create: Above & Beyond".into(),
                started: local_now(),
                started_label: "12:41".into(),
                pid: Some(18244),
                logs: Vec::new(),
                revision: 0,
                sandbox_events: 0,
                exit: None,
                lan_port: None,
                isolated: false,
                bedrock: false,
                kill: None,
                _pump: None,
            };
            // `HERMES_MOCK_LOGS=long` repeats the mock log (console scrolling, screenshots).
            let repeat = if std::env::var("HERMES_MOCK_LOGS").is_ok_and(|v| v == "long") { 40 } else { 1 };
            for _ in 0..repeat {
                for (time, level, thread, text) in crate::mock::log_lines() {
                    session.push(LogLine::new(time, LogKind::parse(level).unwrap_or(LogKind::Info), thread, text));
                }
            }
            // `HERMES_MOCK_SHARE`: the mock game opened its world to LAN (Share world screenshots).
            if std::env::var_os("HERMES_MOCK_SHARE").is_some() {
                session.lan_port = Some(52814);
            }
            // The Logs tab of the mock Cobblemon instance shows the same log as its last session.
            let mut cobble = GameSession {
                instance_id: "cobblemon".into(),
                instance_name: "Cobblemon Official".into(),
                ..session.clone_view()
            };
            cobble.exit = Some(Some(0));
            s.sessions.push(session);
            s.finished.insert("cobblemon".into(), cobble);
        }
        s
    }

    pub fn get(&self, instance_id: &str) -> Option<&GameSession> {
        self.sessions.iter().find(|s| s.instance_id == instance_id)
    }

    pub fn is_running(&self, instance_id: &str) -> bool {
        self.get(instance_id).is_some()
    }

    /// The running session, else the last finished one (Logs tab).
    pub fn for_logs(&self, instance_id: &str) -> Option<&GameSession> {
        self.get(instance_id).or_else(|| self.finished.get(instance_id))
    }

    /// Starts the instance: a `Launch` job ("Preparing…" with progress), then a running session.
    pub fn play(&mut self, instance_id: &str, mut options: LaunchOptions, cx: &mut Context<Self>) {
        if self.is_running(instance_id) {
            return;
        }
        if self.unsandboxed_once.contains(instance_id) {
            options.unsandboxed = true;
        }
        let models = AppModels::get(cx);
        let Some(inst) = models.instances.read(cx).get(instance_id).cloned() else { return };
        if models.jobs.read(cx).is_locked(instance_id) {
            return;
        }
        let bedrock = inst.bedrock.is_some();
        // Required files the author only lets users download by hand are still missing.
        if !bedrock && !options.ignore_missing_files {
            let missing = models.missing.read(cx).required_count(instance_id);
            if missing > 0 {
                super::missing_files::launch_blocked(&inst.id, &inst.name, missing, options, cx);
                return;
            }
        }
        if bedrock && !options.skip_update_check {
            super::bedrock::check_update_then_play(&inst, options, cx);
            return;
        }
        let (Some(dir), Some(config)) = (inst.dir.clone(), inst.config.clone()) else {
            // Mock instance: go straight to a fake running session.
            self.attach_mock(&inst.id, &inst.name, bedrock, cx);
            return;
        };
        let account = models.accounts.read(cx).default_account().map(|a| a.to_ref());
        let services = super::Services::get(cx);
        let request = LaunchRequest {
            instance_id: inst.id.clone(),
            instance_name: inst.name.clone(),
            dir,
            config,
            account,
            options,
            dirs: services.dirs.clone(),
            http: services.http.clone(),
            accounts: services.accounts.clone(),
            global: cx.global::<crate::settings::AppSettings>().config.clone(),
        };
        if request.options.unsandboxed {
            self.unsandboxed_once.remove(instance_id);
            cx.notify();
        }
        let id = inst.id.clone();
        let name = inst.name.clone();
        let sessions = cx.entity().downgrade();
        models.jobs.update(cx, |jobs, cx| {
            jobs.submit(
                JobRequest::new(JobKind::Launch, Message::new("job-launch").arg("name", name.clone()))
                    .instance(id.clone()),
                move |ctx| launch::launch(request.clone(), ctx),
                move |game: LaunchedGame, cx: &mut App| {
                    let _ = sessions.update(cx, |s, cx| s.attach(&id, &name, bedrock, game, cx));
                },
                cx,
            );
        });
    }

    fn attach_mock(&mut self, id: &str, name: &str, bedrock: bool, cx: &mut Context<Self>) {
        let started = local_now();
        self.sessions.push(GameSession {
            instance_id: id.into(),
            instance_name: name.into(),
            started_label: format!("{:02}:{:02}", started.hour(), started.minute()),
            started,
            pid: None,
            logs: Vec::new(),
            revision: 0,
            sandbox_events: 0,
            exit: None,
            lan_port: None,
            isolated: false,
            bedrock,
            kill: None,
            _pump: None,
        });
        cx.notify();
    }

    fn attach(&mut self, id: &str, name: &str, bedrock: bool, game: LaunchedGame, cx: &mut Context<Self>) {
        let started = local_now();
        let LaunchedGame { pid, mut logs, mut exit, mut requests, kill, notices, isolated } = game;
        self.link_gates.insert(id.to_owned(), LinkGate::default());
        if !notices.is_empty() {
            let toasts = super::AppModels::get(cx).toasts;
            toasts.update(cx, |t, cx| {
                for n in notices {
                    t.push(super::ToastKind::Warning, n, None, cx);
                }
            });
        }
        let instance = id.to_owned();
        let pump = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PUMP_INTERVAL).await;
                let mut batch = Vec::new();
                while let Ok(line) = logs.try_recv() {
                    batch.push(line);
                    if batch.len() >= 5000 {
                        break;
                    }
                }
                let mut asked = Vec::new();
                while let Ok(r) = requests.try_recv() {
                    asked.push(r);
                }
                let ended = match exit.try_recv() {
                    Ok(code) => Some(code),
                    Err(TryRecvError::Closed) => Some(None),
                    Err(TryRecvError::Empty) => None,
                };
                let instance = instance.clone();
                let alive = this
                    .update(cx, |s, cx| {
                        if let Some(sess) = s.sessions.iter_mut().find(|x| x.instance_id == instance) {
                            let changed = !batch.is_empty();
                            for l in batch {
                                sess.push(l);
                            }
                            if changed {
                                cx.notify();
                            }
                        }
                        for r in asked {
                            s.on_game_request(&instance, r, cx);
                        }
                        if let Some(code) = ended {
                            s.on_exit(&instance, code, cx);
                            false
                        } else {
                            true
                        }
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        });
        self.sessions.push(GameSession {
            instance_id: id.into(),
            instance_name: name.into(),
            started_label: format!("{:02}:{:02}", started.hour(), started.minute()),
            started,
            pid,
            logs: Vec::new(),
            revision: 0,
            sandbox_events: 0,
            exit: None,
            lan_port: None,
            isolated,
            bedrock,
            kill: Some(kill),
            _pump: Some(pump),
        });
        cx.notify();
    }

    /// A link or folder the game asked to open (already validated by `hermes-launch`).
    fn on_game_request(&mut self, instance_id: &str, request: GameRequest, cx: &mut Context<Self>) {
        let Some(name) = self.sessions.iter().find(|s| s.instance_id == instance_id).map(|s| s.instance_name.clone())
        else {
            return;
        };
        let ask = matches!(request, GameRequest::OpenUrl { .. });
        let admitted = self.link_gates.entry(instance_id.to_owned()).or_default().admit(Instant::now(), ask);
        if !admitted {
            let m = Message::new("game-link-ignored").arg("target", game_links::target_label(&request));
            self.push_sandbox(instance_id, m, cx);
            return;
        }
        match request {
            GameRequest::ShowPath(path) => {
                game_links::show_path(&path, cx);
                let m = Message::new("game-link-folder-opened").arg("path", path.to_string_lossy().into_owned());
                self.push_sandbox(instance_id, m, cx);
            }
            GameRequest::OpenUrl { url, host } => {
                let (title, text) = game_links::prompt(cx.global::<crate::i18n::I18n>(), &name, &host, &url);
                let answer = game_links::confirm(title, text);
                let instance = instance_id.to_owned();
                cx.spawn(async move |this, cx| {
                    let yes = answer.await.unwrap_or(false);
                    let _ = this.update(cx, |s, cx| {
                        if let Some(gate) = s.link_gates.get_mut(&instance) {
                            gate.answered();
                        }
                        if yes {
                            cx.open_url(&url);
                        }
                        let id = if yes { "game-link-opened" } else { "game-link-declined" };
                        s.push_sandbox(&instance, Message::new(id).arg("url", url.clone()), cx);
                    });
                })
                .detach();
            }
        }
    }

    /// Adds a launcher line to a running session's log.
    fn push_sandbox(&mut self, instance_id: &str, message: Message, cx: &mut Context<Self>) {
        if let Some(sess) = self.sessions.iter_mut().find(|s| s.instance_id == instance_id) {
            sess.push(LogLine::localized(launch::clock(None), LogKind::Sandbox, "sandbox", message));
            cx.notify();
        }
    }

    fn on_exit(&mut self, instance_id: &str, code: Option<i32>, cx: &mut Context<Self>) {
        self.link_gates.remove(instance_id);
        if let Some(pos) = self.sessions.iter().position(|s| s.instance_id == instance_id) {
            let mut s = self.sessions.remove(pos);
            s.exit = Some(code);
            s.kill = None;
            s._pump = None;
            self.finished.insert(instance_id.to_owned(), s);
        }
        // Keybinds edited while the game ran are applied now (`options.txt` is free again).
        let inst =
            AppModels::get(cx).instances.read(cx).get(instance_id).map(|i| (i.dir.clone(), i.mc_version.clone()));
        if let Some((Some(dir), version)) = inst {
            let game = dir.join(hermes_instance::repo::GAME_DIR);
            crate::rt::spawn_blocking(cx, move || {
                if let Err(e) = hermes_instance::PendingOptions::apply_if_ready(&dir, &game, &version) {
                    tracing::warn!("could not apply pending options: {e}");
                }
            })
            .detach();
        }
        // Worlds were played (new ones created) and servers added in game: refresh the play menus.
        super::quick_join::invalidate(instance_id, cx);
        // Worlds and servers may have changed in the game.
        AppModels::get(cx).bedrock.update(cx, |b, cx| b.refresh(cx));
        // Play time changed on disk.
        AppModels::get(cx).instances.update(cx, |l, cx| l.refresh(cx));
        cx.notify();
    }

    /// Stops the game (kills the process through the launcher).
    pub fn stop(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        let Some(s) = self.sessions.iter().find(|s| s.instance_id == instance_id) else { return };
        match &s.kill {
            Some(k) => k.cancel(),
            None => {
                // Mock session: no process.
                self.on_exit(instance_id, None, cx);
            }
        }
        cx.notify();
    }
}

impl GameSession {
    /// A copy of the visible data (no process handles), for history views.
    pub fn clone_view(&self) -> GameSession {
        GameSession {
            instance_id: self.instance_id.clone(),
            instance_name: self.instance_name.clone(),
            started: self.started,
            started_label: self.started_label.clone(),
            pid: self.pid,
            logs: self.logs.clone(),
            revision: self.revision,
            sandbox_events: self.sandbox_events,
            exit: self.exit,
            lan_port: self.lan_port,
            isolated: self.isolated,
            bedrock: self.bedrock,
            kill: None,
            _pump: None,
        }
    }
}

/// Error shown when a launch is refused before starting (e.g. already running).
pub fn already_running() -> hermes_core::jobs::UserFacingError {
    user_error_from(Message::new("error-title-generic"), Message::new("instance-error-running"), "already running")
}

/// Play time snapshot helper for the header while a session runs (adds the live elapsed time).
pub fn live_play_secs(base: &PlayTime, session: Option<&GameSession>) -> u64 {
    let live = session
        .filter(|s| s.is_running())
        .map(|s| (OffsetDateTime::now_utc() - s.started).whole_seconds().max(0) as u64)
        .unwrap_or(0);
    base.total_secs + live
}
