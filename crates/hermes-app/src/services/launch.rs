//! Launch adapter: the single place that calls the launch pipeline (`hermes-launch`).
//!
//! [`launch`] runs inside a `Launch` job: it resolves the credentials (Microsoft accounts are
//! refreshed, offline play uses the profile name), calls `hermes_launch::prepare` with the job's
//! progress sink and cancellation token, starts the game with `hermes_launch::launch` and hands
//! back a [`LaunchedGame`]: a stream of [`LogLine`]s (game output + sandbox events), the exit
//! code and a kill switch. Play time is tracked by `hermes-launch`.

use std::path::PathBuf;
use std::sync::Arc;

use hermes_auth::AccountManager;
use hermes_core::instance::BedrockTarget;
use hermes_core::jobs::UserFacingError;
use hermes_core::{AccountRef, InstanceConfig, InstanceId, Localize as _, LogLevel, Message};
use hermes_launch::{Credentials, GameEvent, GameRequest, LaunchContext, QuickPlay};
use hermes_net::HttpClient;
use hermes_store::{DataDirs, GlobalConfig};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::errors::{internal_error, user_error};
use super::jobs::JobCtx;
use super::logs::{LogKind, LogLine};

/// `false`: the real pipeline is wired (kept for the Logs tab notice).
pub const SIMULATED: bool = false;

#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    /// Play offline (no token refresh; offline credentials with the account's name).
    pub offline: bool,
    /// Offline play with this player name instead of the default account's (the "Play offline"
    /// dialog). Validated by the caller; only used with `offline`.
    pub offline_name: Option<String>,
    /// Join this server directly (`host[:port]`).
    pub server: Option<String>,
    /// Open this singleplayer world directly (folder under `saves/`; 1.20+, see
    /// `hermes_instance::worlds::supports_quick_play_singleplayer`). Ignored when `server` is set.
    pub world: Option<String>,
    /// Launch even though required manual downloads are still missing ("Launch anyway").
    pub ignore_missing_files: bool,
    /// Run this launch without the AppContainer (Job Object only), keeping the rest of the
    /// instance's policy. Share world: a world opened to LAN in an AppContainer cannot be
    /// reached from this PC. Set from [`super::RunningSessions::unsandboxed_once`].
    pub unsandboxed: bool,
    /// Bedrock instances: play this instead of the saved target (a world or server picked on
    /// the instance page).
    pub bedrock_target: Option<BedrockTarget>,
    /// Bedrock instances: do not ask the Store for a game update first ("Play anyway").
    pub skip_update_check: bool,
    /// Bedrock instances: join this experience instead of the saved target.
    pub bedrock_experience: Option<String>,
}

#[derive(Clone)]
pub struct LaunchRequest {
    pub instance_id: String,
    pub instance_name: String,
    pub dir: PathBuf,
    pub config: Arc<InstanceConfig>,
    pub account: Option<AccountRef>,
    pub options: LaunchOptions,
    pub dirs: DataDirs,
    pub http: HttpClient,
    pub accounts: Option<Arc<AccountManager>>,
    pub global: GlobalConfig,
}

/// A started game, handed to [`super::RunningSessions`].
pub struct LaunchedGame {
    pub pid: Option<u32>,
    /// Log lines (stdout/stderr parsed + sandbox events).
    pub logs: mpsc::UnboundedReceiver<LogLine>,
    /// Exit code when the process ends (`None` = killed/unknown).
    pub exit: oneshot::Receiver<Option<i32>>,
    /// Links and folders the game asked to open (validated by `hermes_launch::broker`; links
    /// still need the user's confirmation, see [`super::game_links`]).
    pub requests: mpsc::UnboundedReceiver<GameRequest>,
    /// Cancelling kills the game.
    pub kill: CancellationToken,
    /// Launch warnings the user should see as a notification (also written to the log).
    pub notices: Vec<Message>,
    /// The game runs in an AppContainer.
    pub isolated: bool,
}

fn kind_of(level: LogLevel) -> LogKind {
    match level {
        LogLevel::Trace | LogLevel::Debug => LogKind::Debug,
        LogLevel::Info => LogKind::Info,
        LogLevel::Warn => LogKind::Warn,
        LogLevel::Error => LogKind::Error,
    }
}

pub(crate) fn clock(t: Option<time::OffsetDateTime>) -> String {
    // Game timestamps are UTC: show them in local time like the launcher's own lines.
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let t = t.unwrap_or_else(time::OffsetDateTime::now_utc).to_offset(offset);
    format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second())
}

/// Converts a `hermes-launch` log entry (multi-line messages become several rows).
fn convert(l: &hermes_launch::LogLine) -> Vec<LogLine> {
    let kind = kind_of(l.level);
    let thread = l.thread.clone().or_else(|| l.logger.clone()).unwrap_or_default();
    let mut out = Vec::new();
    for (i, text) in l.message.lines().enumerate() {
        if i == 0 {
            out.push(LogLine::new(clock(l.time), kind, thread.clone(), text));
        } else {
            out.push(LogLine::new("", kind, "", text));
        }
    }
    if out.is_empty() {
        out.push(LogLine::new(clock(l.time), kind, thread, ""));
    }
    out
}

/// Prepares and launches an instance. Runs on tokio inside a `Launch` job.
pub async fn launch(req: LaunchRequest, ctx: JobCtx) -> Result<LaunchedGame, UserFacingError> {
    let Some(instance) = InstanceId::parse(&req.instance_id) else {
        return Err(internal_error(format!("invalid instance id {:?}", req.instance_id)));
    };
    // Bedrock: no Java pipeline, no Hermes account, no sandbox.
    if req.config.bedrock.is_some() {
        return super::bedrock::launch(req, ctx).await;
    }
    // Credentials.
    let credentials = match (&req.account, &req.accounts) {
        _ if req.options.offline && req.options.offline_name.is_some() => {
            let name = req.options.offline_name.as_deref().unwrap_or_default();
            if !hermes_auth::is_valid_offline_name(name) {
                return Err(user_error(&hermes_auth::AuthError::InvalidOfflineName));
            }
            // Same policy as offline accounts (docs/03 §1.9).
            if req.accounts.as_ref().is_some_and(|m| !m.offline_allowed()) {
                return Err(user_error(&hermes_auth::AuthError::OfflineNotAllowed));
            }
            Credentials::offline(name)
        }
        (Some(acc), _) if req.options.offline => Credentials::offline(&acc.profile.name),
        (Some(acc), Some(manager)) => Credentials::for_account(manager, &acc.id).await.map_err(|e| user_error(&e))?,
        _ => {
            return Err(super::errors::user_error_from(
                Message::new("error-title-generic"),
                Message::new("launch-no-account"),
                "no default account",
            ));
        }
    };
    let launch_ctx =
        LaunchContext::new(req.dirs.clone(), req.http.clone()).with_global_config(&req.global).with_forge_installer();
    let mut request = hermes_launch::LaunchRequest::new(instance, credentials);
    if let Some(server) = &req.options.server {
        request.quick_play = Some(QuickPlay::Multiplayer(server.clone()));
    } else if let Some(world) = &req.options.world {
        request.quick_play = Some(QuickPlay::Singleplayer(world.clone()));
    }
    if req.options.unsandboxed {
        let mut policy = req.config.sandbox.resolve();
        policy.profile = hermes_core::SandboxProfile::Off;
        policy.network = hermes_core::sandbox::NetworkPolicy::AllowAll;
        request.policy = Some(policy);
    }
    let sink = ctx.sink();
    let cancel = ctx.cancel.clone();
    let (mut session, warnings) = tokio::spawn(async move {
        let prepared = hermes_launch::prepare(&launch_ctx, request, sink, &cancel).await?;
        let warnings: Vec<(Message, bool)> = prepared.warnings.iter().map(|w| (w.message(), w.is_notable())).collect();
        hermes_launch::launch(prepared, hermes_launch::LaunchOptions::default()).await.map(|s| (s, warnings))
    })
    .await
    .map_err(internal_error)?
    .map_err(|e| user_error(&e))?;
    let pid = session.pid();
    let (loopback, container) = (session.report().loopback, session.report().appcontainer_name.clone());
    let isolated = session.report().isolation != hermes_sandbox::IsolationLevel::JobOnly;
    let mut events = session.take_events().ok_or_else(|| internal_error("game events already taken"))?;
    let (tx, rx) = mpsc::unbounded_channel();
    let mut notices = Vec::new();
    if req.options.unsandboxed {
        let _ =
            tx.send(LogLine::localized(clock(None), LogKind::Warn, "hermes", Message::new("launch-unsandboxed-share")));
    }
    for (message, notable) in warnings {
        let _ = tx.send(LogLine::localized(clock(None), LogKind::Warn, "hermes", message.clone()));
        if notable {
            notices.push(message);
        }
    }
    if let hermes_sandbox::LoopbackStatus::Failed { code } = loopback {
        // The game runs, but servers on this PC (localhost, LAN IP, Docker) are unreachable.
        let message = Message::new("launch-loopback-failed")
            .arg("code", u64::from(code))
            .arg("container", container.unwrap_or_default());
        let _ = tx.send(LogLine::localized(clock(None), LogKind::Warn, "hermes", message.clone()));
        notices.push(message);
    }
    let (exit_tx, exit_rx) = oneshot::channel();
    let (requests_tx, requests_rx) = mpsc::unbounded_channel();
    let kill = CancellationToken::new();
    let k = kill.clone();
    let control = session.control();
    tokio::spawn(async move {
        let mut exit_tx = Some(exit_tx);
        let mut killed = false;
        loop {
            tokio::select! {
                _ = k.cancelled(), if !killed => {
                    killed = true;
                    if let Err(e) = control.kill() {
                        tracing::warn!("could not stop the game: {e}");
                    }
                }
                ev = events.recv() => match ev {
                    Some(GameEvent::Log(line)) => {
                        for l in convert(&line) {
                            let _ = tx.send(l);
                        }
                    }
                    Some(GameEvent::Sandbox(ev)) => {
                        let _ = tx.send(LogLine::localized(clock(None), LogKind::Sandbox, "sandbox", ev.message()));
                    }
                    Some(GameEvent::Request(Ok(request))) => {
                        let _ = requests_tx.send(request);
                    }
                    Some(GameEvent::Request(Err(rejected))) => {
                        let _ = tx.send(LogLine::localized(clock(None), LogKind::Sandbox, "sandbox", rejected.message()));
                    }
                    Some(GameEvent::Exited(info)) => {
                        let kind = if info.success() { LogKind::Info } else { LogKind::Error };
                        let _ = tx.send(LogLine::localized(clock(None), kind, "hermes", info.message()));
                        if let Some(t) = exit_tx.take() {
                            let _ = t.send(i32::try_from(info.code).ok());
                        }
                    }
                    None => break,
                }
            }
        }
        if let Some(t) = exit_tx.take() {
            let _ = t.send(None);
        }
        // Keep the session alive until the event stream ends.
        drop(session);
    });
    Ok(LaunchedGame { pid: Some(pid), logs: rx, exit: exit_rx, requests: requests_rx, kill, notices, isolated })
}
