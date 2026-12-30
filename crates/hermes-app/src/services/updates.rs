//! Launcher self-update state (Settings → About), backed by `hermes-update`.
//!
//! The [`Updates`] entity lives in the [`UpdatesModel`] global. At startup [`init`] cleans up after
//! a previous update (old executable, installed packages), restores a staged update ("Restart to
//! update") and, when enabled, checks for a new version in the background (then once an hour).
//! Mock mode never touches the network.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};
use hermes_core::{Localize as _, Message, UpdateChannel};
use hermes_update::semver::Version;
use hermes_update::{
    CheckOutcome, InstallKind, PublicKey, ReleaseEndpoints, StagedUpdate, UpdateError, UpdateInfo, Updater,
    UpdaterConfig,
};
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;

use crate::services::{AppModels, Services};
use crate::settings::AppSettings;

/// Version of the running launcher.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(8);
const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
const PROGRESS_TICK: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate { latest: String },
    Available(UpdateInfo),
    Downloading { info: UpdateInfo, done: u64, total: u64 },
    Ready(StagedUpdate),
    Applying,
    Failed(Message),
}

pub struct Updates {
    pub status: UpdateStatus,
    /// How this copy was installed (decides which package is downloaded, or none).
    pub install: InstallKind,
    pub last_checked: Option<OffsetDateTime>,
    key: Option<PublicKey>,
    mock: bool,
    /// Startup cleanup + periodic automatic checks (lives as long as the model).
    background: Option<Task<()>>,
    work: Option<Task<()>>,
    ticker: Option<Task<()>>,
    cancel: Option<CancellationToken>,
}

/// GPUI global holding the [`Updates`] entity.
pub struct UpdatesModel(pub Entity<Updates>);

impl Global for UpdatesModel {}

/// Creates the model and starts the startup work. Requires [`Services`] and [`AppSettings`].
pub fn init(cx: &mut App) {
    let entity = cx.new(Updates::new);
    cx.set_global(UpdatesModel(entity.clone()));
    entity.update(cx, |u, cx| u.startup(cx));
}

/// The [`Updates`] entity.
pub fn model(cx: &App) -> Entity<Updates> {
    cx.global::<UpdatesModel>().0.clone()
}

fn current_version() -> Version {
    // CARGO_PKG_VERSION is always valid SemVer; the fallback only keeps this panic-free.
    Version::parse(CURRENT_VERSION).unwrap_or_else(|_| Version::new(0, 0, 0))
}

fn failed(e: &UpdateError) -> UpdateStatus {
    tracing::warn!("update: {e}");
    UpdateStatus::Failed(e.message())
}

impl Updates {
    fn new(cx: &mut Context<Self>) -> Self {
        let mock = Services::get(cx).mock;
        let install =
            std::env::current_exe().map(|e| hermes_update::detect_install_kind(&e)).unwrap_or(InstallKind::Unmanaged);
        let key = hermes_update::embedded_public_key();
        if key.is_none() && !mock {
            tracing::info!("update: no signing key embedded in this build; self-update disabled");
        }
        Self {
            status: UpdateStatus::Idle,
            install,
            last_checked: None,
            key,
            mock,
            background: None,
            work: None,
            ticker: None,
            cancel: None,
        }
    }

    /// `false` when this build cannot verify updates (no embedded key) — checks are disabled.
    pub fn enabled(&self) -> bool {
        self.key.is_some() || self.mock
    }

    pub fn channel(cx: &App) -> UpdateChannel {
        cx.global::<AppSettings>().config.updates.channel
    }

    fn updater(&self, cx: &App) -> Option<Updater> {
        let key = self.key.clone()?;
        let s = Services::get(cx);
        Some(Updater::new(
            s.http.clone(),
            UpdaterConfig {
                current_version: current_version(),
                channel: Self::channel(cx),
                platform: hermes_update::current_platform(),
                public_key: key,
                endpoints: ReleaseEndpoints::default(),
                staging_dir: s.dirs.root.join("updates"),
            },
        ))
    }

    fn startup(&mut self, cx: &mut Context<Self>) {
        if self.mock {
            // Screenshots: `HERMES_MOCK_UPDATE=<version>` shows that version as available, with the
            // notes in the file named by `HERMES_MOCK_UPDATE_NOTES`.
            if let Some(version) = std::env::var("HERMES_MOCK_UPDATE").ok().and_then(|v| Version::parse(&v).ok()) {
                self.status = UpdateStatus::Available(UpdateInfo {
                    version,
                    channel: Self::channel(cx),
                    notes: std::env::var_os("HERMES_MOCK_UPDATE_NOTES")
                        .and_then(|p| std::fs::read_to_string(p).ok())
                        .unwrap_or_default(),
                    notes_url: None,
                    pub_date: None,
                    assets: None,
                });
            }
            return;
        }
        let updater = self.updater(cx);
        let exe = std::env::current_exe().ok();
        let cleanup = crate::rt::spawn_blocking(cx, move || {
            if let Some(exe) = exe
                && hermes_update::finish_previous_update(&exe)
            {
                tracing::info!("update: removed the previous executable");
            }
            let up = updater?;
            up.cleanup_staged();
            up.staged()
        });
        self.background = Some(cx.spawn(async move |this, cx| {
            let staged = cleanup.await.ok().flatten();
            let _ = this.update(cx, |u, cx| {
                if let Some(s) = staged
                    && u.status == UpdateStatus::Idle
                {
                    u.status = UpdateStatus::Ready(s);
                    cx.notify();
                }
            });
            cx.background_executor().timer(FIRST_CHECK_DELAY).await;
            // Runs for the app's lifetime; the preference is read on every tick, so toggling it
            // takes effect at the next tick.
            loop {
                let alive = this
                    .update(cx, |u, cx| {
                        let auto = cx.global::<AppSettings>().config.updates.auto_check;
                        if auto
                            && u.key.is_some()
                            && matches!(
                                u.status,
                                UpdateStatus::Idle | UpdateStatus::UpToDate { .. } | UpdateStatus::Failed(_)
                            )
                        {
                            u.check(cx);
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
                cx.background_executor().timer(CHECK_INTERVAL).await;
            }
        }));
    }

    /// Checks the configured channel for a newer version.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, UpdateStatus::Checking | UpdateStatus::Downloading { .. } | UpdateStatus::Applying) {
            return;
        }
        if self.mock {
            self.last_checked = Some(OffsetDateTime::now_utc());
            self.status = UpdateStatus::UpToDate { latest: CURRENT_VERSION.to_owned() };
            cx.notify();
            return;
        }
        let Some(updater) = self.updater(cx) else {
            self.status = failed(&UpdateError::NoPublicKey);
            cx.notify();
            return;
        };
        self.status = UpdateStatus::Checking;
        cx.notify();
        let task = crate::rt::spawn(cx, async move { updater.check().await });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |u, cx| {
                u.last_checked = Some(OffsetDateTime::now_utc());
                u.status = match result {
                    Ok(Ok(CheckOutcome::Available(info))) => UpdateStatus::Available(info),
                    Ok(Ok(CheckOutcome::UpToDate { latest })) => UpdateStatus::UpToDate { latest: latest.to_string() },
                    Ok(Err(e)) => failed(&e),
                    Err(e) => {
                        tracing::warn!("update check task failed: {e}");
                        UpdateStatus::Failed(Message::new("update-check-failed"))
                    }
                };
                u.work = None;
                cx.notify();
            });
        }));
    }

    /// `true` when the available update can be downloaded and applied automatically.
    pub fn can_download(&self) -> bool {
        self.install.package_kind().is_some()
    }

    /// Downloads and stages the available update.
    pub fn download(&mut self, cx: &mut Context<Self>) {
        let UpdateStatus::Available(info) = &self.status else { return };
        let info = info.clone();
        let (Some(updater), Some(kind)) = (self.updater(cx), self.install.package_kind()) else {
            self.status = failed(&UpdateError::NotManaged);
            cx.notify();
            return;
        };
        let cancel = CancellationToken::new();
        self.cancel = Some(cancel.clone());
        let done = Arc::new(AtomicU64::new(0));
        let total = Arc::new(AtomicU64::new(0));
        self.status = UpdateStatus::Downloading { info: info.clone(), done: 0, total: 0 };
        cx.notify();
        let (d, t) = (done.clone(), total.clone());
        let info2 = info.clone();
        let task = crate::rt::spawn(cx, async move {
            updater
                .download(&info2, kind, &cancel, &mut |now, all| {
                    d.store(now, Ordering::Relaxed);
                    t.store(all, Ordering::Relaxed);
                })
                .await
        });
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PROGRESS_TICK).await;
                let keep = this
                    .update(cx, |u, cx| match &mut u.status {
                        UpdateStatus::Downloading { done: dn, total: tt, .. } => {
                            *dn = done.load(Ordering::Relaxed);
                            *tt = total.load(Ordering::Relaxed);
                            cx.notify();
                            true
                        }
                        _ => false,
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |u, cx| {
                u.status = match result {
                    Ok(Ok(staged)) => UpdateStatus::Ready(staged),
                    Ok(Err(UpdateError::Cancelled)) => UpdateStatus::Available(info),
                    Ok(Err(e)) => failed(&e),
                    Err(e) => {
                        tracing::warn!("update download task failed: {e}");
                        UpdateStatus::Failed(Message::new("update-check-failed"))
                    }
                };
                u.cancel = None;
                u.ticker = None;
                u.work = None;
                cx.notify();
            });
        }));
    }

    pub fn cancel_download(&mut self, _cx: &mut Context<Self>) {
        if let Some(c) = self.cancel.take() {
            c.cancel();
        }
    }

    /// Whether a game is running (updates are never applied while one is).
    pub fn game_running(cx: &App) -> bool {
        AppModels::get(cx).sessions.read(cx).sessions.iter().any(|s| s.is_running())
    }

    /// Applies the staged update and quits; the installer or the new executable relaunches Hermes.
    pub fn restart_to_update(&mut self, cx: &mut Context<Self>) {
        let UpdateStatus::Ready(staged) = &self.status else { return };
        if Self::game_running(cx) {
            return;
        }
        let staged = staged.clone();
        let install = self.install.clone();
        self.status = UpdateStatus::Applying;
        cx.notify();
        let task = crate::rt::spawn_blocking(cx, move || {
            hermes_update::apply(&staged, &install, &current_version()).map(|()| staged)
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let quit = this
                .update(cx, |u, cx| {
                    u.work = None;
                    match result {
                        Ok(Ok(_)) => true,
                        Ok(Err(e)) => {
                            u.status = failed(&e);
                            cx.notify();
                            false
                        }
                        Err(e) => {
                            tracing::warn!("update apply task failed: {e}");
                            u.status = UpdateStatus::Failed(Message::new("update-check-failed"));
                            cx.notify();
                            false
                        }
                    }
                })
                .unwrap_or(false);
            if quit {
                tracing::info!("update: handed over to the new version; quitting");
                cx.update(|cx| cx.quit());
            }
        }));
    }

    /// Persists the automatic-check preference.
    pub fn set_auto_check(on: bool, cx: &mut App) {
        AppModels::get(cx).settings.update(cx, |s, cx| s.edit(cx, |c| c.updates.auto_check = on));
    }

    /// Persists the channel; a previous check result no longer applies.
    pub fn set_channel(&mut self, channel: UpdateChannel, cx: &mut Context<Self>) {
        if Self::channel(cx) == channel {
            return;
        }
        AppModels::get(cx).settings.update(cx, |s, cx| s.edit(cx, |c| c.updates.channel = channel));
        if matches!(self.status, UpdateStatus::UpToDate { .. } | UpdateStatus::Available(_) | UpdateStatus::Failed(_)) {
            self.status = UpdateStatus::Idle;
        }
        cx.notify();
    }
}
