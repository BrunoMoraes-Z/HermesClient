//! Bedrock Edition sessions: the launch job behind "Play" and the watcher of the game process.
//!
//! The game is not a child of the launcher: Windows starts it from a `minecraft://` link. Hermes
//! finds its process, counts play time and reports the exit. "Stop" asks the window to close and
//! never kills it; quitting Hermes leaves it running (`crate::lifecycle`).

use std::process::Stdio;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{App, Context, Task};
use hermes_auth::AccountInfo;
use hermes_bedrock::servers::{self, ServerChange};
use hermes_bedrock::{BedrockData, BedrockError, Install, WindowWatch};
use hermes_core::jobs::{JobKind, UserFacingError};
use hermes_core::{AccountKind, Localize as _, Message};
use hermes_instance::{InstanceLock, PlaytimeTracker, playtime};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::errors::{internal_error, user_error};
use super::jobs::{JobCtx, JobRequest};
use super::launch::{LaunchOptions, LaunchRequest, LaunchedGame, clock};
use super::logs::{LogKind, LogLine};
use super::toasts::{ToastAction, ToastKind};
use super::{AppModels, Services};
use crate::model::InstanceVm;

/// How long the game may take to show up (first start after an update is slow).
const START_TIMEOUT: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(500);
/// How long a game that already closed its window may take to leave before "Play" gives up.
const CLOSING_TIMEOUT: Duration = Duration::from_secs(15);
/// The Store usually answers in about a second; past this the game just opens.
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(8);

/// "Play" on a Bedrock instance: asks the Store for a game update first, in a job (so the instance
/// shows as busy). Without an update, or without an answer, the game opens as usual; with one, the
/// player chooses between the Store page and playing anyway.
pub(crate) fn check_update_then_play(inst: &InstanceVm, options: LaunchOptions, cx: &mut App) {
    let id = inst.id.clone();
    let name = inst.name.clone();
    let play = LaunchOptions { skip_update_check: true, ..options };
    // Mock instances have no folder: `HERMES_MOCK_BEDROCK=update` pretends an update is waiting.
    let mock = inst.dir.is_none();
    let pretend = mock && std::env::var("HERMES_MOCK_BEDROCK").is_ok_and(|v| v == "update");
    AppModels::get(cx).jobs.update(cx, |jobs, cx| {
        jobs.submit(
            JobRequest::new(JobKind::Launch, Message::new("job-bedrock-update-check").arg("name", name))
                .instance(id.clone()),
            move |ctx| async move { Ok(if mock { pretend } else { update_available(&ctx.cancel).await }) },
            move |available, cx: &mut App| {
                if available {
                    offer_update(&id, play.clone(), cx);
                } else {
                    let (id, play) = (id.clone(), play.clone());
                    AppModels::get(cx).sessions.update(cx, |s, cx| s.play(&id, play, cx));
                }
            },
            cx,
        );
    });
}

/// Runs the Store CLI. `false` when it is missing, fails or takes too long.
async fn update_available(cancel: &CancellationToken) -> bool {
    let Some(mut command) = check_command() else {
        return false;
    };
    let output = tokio::select! {
        _ = cancel.cancelled() => return false,
        output = tokio::time::timeout(UPDATE_CHECK_TIMEOUT, command.output()) => output,
    };
    match output {
        Ok(Ok(output)) => {
            let text = String::from_utf8_lossy(&output.stdout);
            let status = hermes_bedrock::store::status(&text);
            if status.as_deref() != Some("AlreadyUpToDate") {
                tracing::info!(?status, "Bedrock update check");
            }
            hermes_bedrock::store::has_update(&text)
        }
        Ok(Err(e)) => {
            tracing::debug!(error = %e, "could not run the Store CLI");
            false
        }
        Err(_) => {
            tracing::debug!("the Store took too long to answer about Bedrock updates");
            false
        }
    }
}

/// The Store CLI check, ready to run; `None` where Bedrock cannot run.
fn check_command() -> Option<tokio::process::Command> {
    let cli = hermes_bedrock::store::cli_path().filter(|_| hermes_bedrock::is_supported())?;
    let mut command = tokio::process::Command::new(cli);
    command.args(hermes_bedrock::store::CHECK_ARGS).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    // No console window flashing over the launcher.
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    Some(command)
}

/// Toast with "Update in the Store" and "Play anyway". The window is brought up first: "Play" may
/// have come from the tray.
fn offer_update(instance_id: &str, play: LaunchOptions, cx: &mut App) {
    crate::lifecycle::show_main_window(cx);
    let id = instance_id.to_owned();
    let update = ToastAction {
        label: Message::new("bedrock-update-open-store"),
        run: Rc::new(|cx: &mut App| cx.open_url(&hermes_bedrock::link::store_page())),
    };
    let anyway = ToastAction {
        label: Message::new("bedrock-update-play-anyway"),
        run: Rc::new(move |cx: &mut App| {
            let (id, play) = (id.clone(), play.clone());
            AppModels::get(cx).sessions.update(cx, |s, cx| s.play(&id, play, cx));
        }),
    };
    AppModels::get(cx).toasts.update(cx, |t, cx| {
        let message = Message::new("bedrock-update-available");
        t.push_actions(ToastKind::Warning, message, vec![update, anyway], cx);
    });
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(crate) async fn launch(req: LaunchRequest, ctx: JobCtx) -> Result<LaunchedGame, UserFacingError> {
    let Some(spec) = req.config.bedrock.as_ref() else {
        return Err(internal_error("not a Bedrock instance"));
    };
    let target = req.options.bedrock_target.clone().unwrap_or_else(|| spec.target.clone());
    let lock = InstanceLock::acquire(&req.dir).map_err(|e| user_error(&e))?;
    let experience = req.options.bedrock_experience.as_deref().and_then(hermes_bedrock::link::experience_uri);
    let uri = experience.unwrap_or_else(|| hermes_bedrock::link::play_uri(&target));
    tokio::task::spawn_blocking(move || {
        if !hermes_bedrock::is_supported() {
            return Err(BedrockError::Unsupported);
        }
        if hermes_bedrock::detect().is_none() {
            return Err(BedrockError::NotInstalled);
        }
        // A game whose window just closed may still be leaving: give it a moment.
        let deadline = Instant::now() + CLOSING_TIMEOUT;
        while hermes_bedrock::find_game().is_some_and(|p| !hermes_bedrock::has_window(p)) && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        // A link sent to a running game is not a new session: it could not be told apart.
        if hermes_bedrock::find_game().is_some() {
            return Err(BedrockError::AlreadyRunning);
        }
        hermes_bedrock::open_uri(&uri)
    })
    .await
    .map_err(internal_error)?
    .map_err(|e| user_error(&e))?;

    let pid = tokio::select! {
        _ = ctx.cancel.cancelled() => return Err(internal_error("launch cancelled")),
        pid = wait_for_game(START_TIMEOUT) => pid,
    };
    let Some(pid) = pid else {
        return Err(user_error(&BedrockError::NotStarted));
    };

    let tracker = PlaytimeTracker::start(&req.dir);
    let (logs_tx, logs_rx) = mpsc::unbounded_channel();
    let started = Message::new("bedrock-log-started");
    let _ = logs_tx.send(LogLine::localized(clock(None), LogKind::Info, "hermes", started));
    let (exit_tx, exit_rx) = oneshot::channel();
    let (_, requests_rx) = mpsc::unbounded_channel();
    let kill = CancellationToken::new();
    let close = kill.clone();
    tokio::spawn(async move {
        let _lock = lock;
        let _logs = logs_tx;
        let mut ticker = tokio::time::interval(playtime::CHECKPOINT_INTERVAL);
        ticker.tick().await;
        let mut asked_to_close = false;
        let mut window = WindowWatch::default();
        let mut poll = tokio::time::interval(POLL);
        // A plain thread: the runtime would wait for a blocking task on shutdown, and quitting
        // Hermes must not wait for Bedrock to close.
        let (waited, mut exit) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = waited.send(hermes_bedrock::wait_exit(pid));
        });
        // Over when the process ends or its window is gone, whichever comes first.
        let code = loop {
            tokio::select! {
                code = &mut exit => {
                    tracing::info!(pid, "Bedrock process exited");
                    break code.ok().flatten();
                }
                _ = poll.tick() => {
                    let visible = tokio::task::spawn_blocking(move || hermes_bedrock::has_window(pid));
                    if window.closed(visible.await.unwrap_or(true), Instant::now()) {
                        tracing::info!(pid, "Bedrock window closed");
                        break None;
                    }
                }
                _ = close.cancelled(), if !asked_to_close => {
                    asked_to_close = true;
                    hermes_bedrock::request_close(pid);
                }
                _ = ticker.tick() => {
                    if let Err(e) = tracker.checkpoint() {
                        tracing::warn!(error = %e, "failed to write play time checkpoint");
                    }
                }
            }
        };
        if let Err(e) = tracker.finish(code) {
            tracing::warn!(error = %e, "failed to write play time");
        }
        let _ = exit_tx.send(code);
    });
    Ok(LaunchedGame {
        pid: Some(pid),
        logs: logs_rx,
        exit: exit_rx,
        requests: requests_rx,
        kill,
        notices: Vec::new(),
        isolated: false,
    })
}

async fn wait_for_game(timeout: Duration) -> Option<u32> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(pid) = tokio::task::spawn_blocking(hermes_bedrock::find_game).await.ok().flatten() {
            return Some(pid);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// What Hermes knows about Bedrock on this PC: the install, the game's worlds and servers and
/// which Hermes accounts own it. Read by the instance page and the new-instance dialog.
pub struct BedrockInfo {
    mock: bool,
    /// `false` until the first look finished.
    pub loaded: bool,
    pub install: Option<Install>,
    pub data: BedrockData,
    ownership_asked: bool,
    /// A change to the server list is being written.
    editing: bool,
    load_task: Option<Task<()>>,
    watch_task: Option<Task<()>>,
}

/// Which Hermes accounts own the edition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ownership {
    /// Player names.
    Owned(Vec<String>),
    /// At least one account was checked and none has a license.
    NotFound,
    /// No answer (no Microsoft account, offline, or the services did not say). Never blocks.
    Unknown,
}

pub fn ownership_of(accounts: &[AccountInfo]) -> Ownership {
    let owned: Vec<String> =
        accounts.iter().filter(|a| a.owns_bedrock == Some(true)).map(|a| a.profile.name.clone()).collect();
    if !owned.is_empty() {
        Ownership::Owned(owned)
    } else if accounts.iter().any(|a| a.owns_bedrock == Some(false)) {
        Ownership::NotFound
    } else {
        Ownership::Unknown
    }
}

impl BedrockInfo {
    pub fn new(mock: bool) -> Self {
        let mut s = Self {
            mock,
            loaded: false,
            install: None,
            data: BedrockData::default(),
            ownership_asked: false,
            editing: false,
            load_task: None,
            watch_task: None,
        };
        if mock {
            let missing = std::env::var("HERMES_MOCK_BEDROCK").is_ok_and(|v| v == "missing");
            (s.install, s.data) = crate::mock::bedrock_environment(missing);
            s.loaded = true;
        }
        s
    }

    /// Adds, changes, removes or moves a saved server in the game's own list. Refused while the game is
    /// open (it would overwrite the file); the previous list is kept in Hermes' data folder.
    pub fn edit_servers(&mut self, change: ServerChange, cx: &mut Context<Self>) {
        if self.mock {
            let servers = &mut self.data.servers;
            match change {
                ServerChange::Add(server) => servers.push(server),
                ServerChange::Replace { at, server } if at < servers.len() => servers[at] = server,
                ServerChange::Remove { at } if at < servers.len() => {
                    servers.remove(at);
                }
                ServerChange::Move { from, to } if from < servers.len() && to < servers.len() => {
                    let server = servers.remove(from);
                    servers.insert(to, server);
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        let Some(root) = self.data.root.clone() else { return };
        if self.editing {
            return;
        }
        self.editing = true;
        let shown = self.data.servers.clone();
        let backup = Services::get(cx).dirs.root.join("bedrock").join("external_servers.bak");
        let task = crate::rt::spawn_blocking(cx, move || {
            if hermes_bedrock::find_game().is_some() {
                return Err(BedrockError::ServerListInUse);
            }
            let now = time::OffsetDateTime::now_utc().unix_timestamp().try_into().unwrap_or_default();
            servers::edit(&root, &shown, &change, &backup, now)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.editing = false;
                match result {
                    Ok(Ok(servers)) => s.data.servers = servers,
                    Ok(Err(e)) => {
                        tracing::warn!("server list not changed: {e}");
                        let message = e.message();
                        AppModels::get(cx).toasts.update(cx, |t, cx| {
                            t.push(ToastKind::Warning, message, None, cx);
                        });
                        // The game may have changed the list: show what is there now.
                        s.refresh(cx);
                    }
                    Err(e) => tracing::warn!("server list task failed: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Waiting for the Store to finish installing (after "Open in Microsoft Store").
    pub fn waiting_for_install(&self) -> bool {
        self.watch_task.is_some()
    }

    /// Looks again at the install, the worlds and the servers.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.mock || self.load_task.is_some() {
            return;
        }
        let task = crate::rt::spawn_blocking(cx, || (hermes_bedrock::detect(), hermes_bedrock::data::read()));
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.load_task = None;
                if let Ok((install, data)) = result {
                    s.install = install;
                    s.data = data;
                }
                s.loaded = true;
                cx.notify();
            });
        }));
    }

    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if !self.loaded {
            self.refresh(cx);
        }
        self.check_ownership(cx);
    }

    /// Polls until the game shows up.
    pub fn watch_install(&mut self, cx: &mut Context<Self>) {
        if self.mock {
            return;
        }
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            // Stops by itself if the player gives up on installing.
            for _ in 0..INSTALL_POLLS {
                cx.background_executor().timer(INSTALL_POLL).await;
                let task = this.update(cx, |_, cx| crate::rt::spawn_blocking(cx, hermes_bedrock::detect));
                let Ok(task) = task else { return };
                if task.await.ok().flatten().is_some() {
                    let _ = this.update(cx, |s, cx| {
                        s.watch_task = None;
                        s.refresh(cx);
                        AppModels::get(cx).instances.update(cx, |l, cx| l.refresh(cx));
                    });
                    return;
                }
            }
            let _ = this.update(cx, |s, cx| {
                s.watch_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn stop_watching(&mut self) {
        self.watch_task = None;
    }

    /// Asks once per run about accounts that have no answer yet (added before Hermes knew about
    /// Bedrock). Failures stay "unknown".
    fn check_ownership(&mut self, cx: &mut Context<Self>) {
        if self.mock || self.ownership_asked {
            return;
        }
        let Some(manager) = Services::get(cx).accounts.clone() else { return };
        let pending: Vec<String> = manager
            .account_infos()
            .into_iter()
            .filter(|a| a.kind == AccountKind::Microsoft && a.owns_bedrock.is_none())
            .map(|a| a.id)
            .collect();
        self.ownership_asked = true;
        if pending.is_empty() {
            return;
        }
        let task = crate::rt::spawn(cx, async move {
            for id in pending {
                if let Err(e) = manager.check_bedrock(&id).await {
                    tracing::debug!(account = %id, error = %e, "could not check Bedrock ownership");
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let _ = task.await;
            let _ = this.update(cx, |_, cx| {
                AppModels::get(cx).accounts.update(cx, |a, cx| a.refresh(cx));
                cx.notify();
            });
        })
        .detach();
    }
}

const INSTALL_POLL: Duration = Duration::from_secs(3);
/// Thirty minutes of polling.
const INSTALL_POLLS: u32 = 600;
