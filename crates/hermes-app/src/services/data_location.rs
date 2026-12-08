//! Where Hermes keeps its data (`hermes_store::location`, docs/01-architecture.md §5.1): the
//! effective location shown in Settings, the first-run migration offer, the read-only fallback
//! notice and the "move data" job.
//!
//! The data folders are fixed for the life of the process (every service holds `DataDirs`), so a
//! move ends with a restart. Moving:
//!
//! 1. is refused while a game runs or another job is active (the dialog is modal meanwhile);
//! 2. releases the sandbox state bound to the old paths: stale virtual drive mappings of the old
//!    root and every instance's ACL ledger (the grants are revoked; the next launch grants the new
//!    paths again);
//! 3. renames each folder (same volume) or copies it, with progress and rollback;
//! 4. writes the `hermes.toml` bootstrap file, then deletes the copied sources;
//! 5. rebases any grant that could not be revoked so a later revocation finds the moved path.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};
use hermes_core::jobs::JobKind;
use hermes_core::{Localize as _, Message};
use hermes_store::DataDirs;
use hermes_store::location::{
    self, Bootstrap, Environment, Fallback, Location, MoveError, MoveProgress, Resolved, Target,
};

use super::{AppModels, JobRequest, Services, ToastKind, user_error_from};

/// `HERMES_MOCK_DATA_MOVE=offer|confirm|blocked|moving|done|failed|notice` opens that dialog state
/// in mock mode (screenshots).
pub const MOCK_ENV: &str = "HERMES_MOCK_DATA_MOVE";

/// Size of the destination check.
#[derive(Debug, Clone, PartialEq)]
pub enum PlanState {
    Measuring,
    Ready { bytes: u64, files: u64 },
    Invalid(Message),
}

/// Shared between the move job (blocking thread) and the dialog.
#[derive(Debug, Default)]
pub struct MoveStatus {
    pub progress: MoveProgress,
    /// `Ok(leftovers)` (old paths that could not be deleted) or the error.
    pub outcome: Option<Result<Vec<PathBuf>, (Message, String)>>,
}

pub enum Dialog {
    /// Confirmation before moving. `first_run`: data of an older version found in the OS folders.
    Confirm {
        first_run: bool,
        target: Target,
        from: DataDirs,
        to: DataDirs,
        plan: PlanState,
    },
    Moving {
        to: DataDirs,
        status: Arc<Mutex<MoveStatus>>,
    },
    Done {
        to: DataDirs,
        leftovers: Vec<PathBuf>,
    },
    Failed {
        message: Message,
        technical: String,
    },
    /// The default location could not be used (one-time notice).
    Notice(Fallback),
}

pub struct DataLocation {
    /// Location of this session.
    pub resolved: Resolved,
    pub mock: bool,
    pub dialog: Option<Dialog>,
    env: Environment,
    poll: Option<Task<()>>,
}

/// GPUI global holding the [`DataLocation`] entity.
pub struct DataLocationModel(pub Entity<DataLocation>);

impl Global for DataLocationModel {}

impl DataLocationModel {
    pub fn get(cx: &App) -> Entity<DataLocation> {
        cx.global::<DataLocationModel>().0.clone()
    }
}

/// Creates the model and opens the first-run dialog when needed. Requires [`Services`].
pub fn init(cx: &mut App) {
    let services = Services::get(cx);
    let mock = services.mock;
    let resolved = if mock { mock_resolved() } else { services.location.clone() };
    let entity = cx.new(|cx| {
        let mut m = DataLocation { resolved, mock, dialog: None, env: Environment::current(), poll: None };
        if mock {
            m.env = mock_env();
            m.open_mock_dialog(cx);
        } else if let Some(offer) = m.resolved.migration.clone() {
            m.dialog = Some(Dialog::Confirm {
                first_run: true,
                target: Target::ExeDir,
                from: offer.from,
                to: offer.to,
                plan: PlanState::Measuring,
            });
            m.measure(cx);
        } else if let Some(fallback) = m.resolved.fallback.clone()
            && !location::fallback_notice_marker(&m.resolved.dirs).exists()
        {
            m.dialog = Some(Dialog::Notice(fallback));
        }
        m
    });
    cx.set_global(DataLocationModel(entity));
}

/// Translation id of the location kind.
pub fn kind_id(location: &Location) -> &'static str {
    match location {
        Location::Override(_) => "data-location-kind-override",
        Location::ExeDir(_) => "data-location-kind-exe-dir",
        Location::LegacyPortable(_) => "data-location-kind-legacy-portable",
        Location::Custom(_) => "data-location-kind-custom",
        Location::System => "data-location-kind-system",
    }
}

/// Translation id of the location description.
pub fn desc_id(location: &Location) -> &'static str {
    match location {
        Location::Override(_) => "data-location-desc-override",
        Location::ExeDir(_) => "data-location-desc-exe-dir",
        Location::LegacyPortable(_) => "data-location-desc-legacy-portable",
        Location::Custom(_) => "data-location-desc-custom",
        Location::System => "data-location-desc-system",
    }
}

/// Why a move cannot start now (translation id).
pub fn blocker(cx: &App) -> Option<&'static str> {
    let m = AppModels::get(cx);
    let mock = Services::get(cx).mock;
    if mock {
        return std::env::var(MOCK_ENV).is_ok_and(|v| v == "blocked").then_some("data-move-blocked-game");
    }
    if m.sessions.read(cx).sessions.iter().any(|s| s.is_running()) {
        return Some("data-move-blocked-game");
    }
    if m.jobs.read(cx).active_count() > 0 {
        return Some("data-move-blocked-jobs");
    }
    None
}

impl DataLocation {
    /// Opens the confirmation for moving the data to `target`.
    pub fn open_move(&mut self, target: Target, cx: &mut Context<Self>) {
        if !self.resolved.can_relocate() {
            return;
        }
        let Some(to) = target.dirs(&self.env) else { return };
        let target = match &target {
            // Picking the launcher's own folder is the default location.
            Target::Custom(base) if self.env.exe_dir.as_deref().is_some_and(|e| same_dir(e, base)) => Target::ExeDir,
            _ => target,
        };
        self.dialog = Some(Dialog::Confirm {
            first_run: false,
            target,
            from: self.resolved.dirs.clone(),
            to,
            plan: PlanState::Measuring,
        });
        self.measure(cx);
        cx.notify();
    }

    fn measure(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Confirm { from, to, .. }) = &self.dialog else { return };
        if self.mock {
            self.set_plan(PlanState::Ready { bytes: 18_734_211_072, files: 48_213 });
            return;
        }
        let (from, to) = (from.clone(), to.clone());
        let task = crate::rt::spawn_blocking(cx, move || location::plan_move(&from, &to, &|| false));
        cx.spawn(async move |this, cx| {
            let plan = match task.await {
                Ok(Ok(p)) => PlanState::Ready { bytes: p.total_bytes, files: p.total_files },
                Ok(Err(e)) => PlanState::Invalid(e.message()),
                Err(e) => PlanState::Invalid(Message::new("error-internal").arg("detail", e.to_string())),
            };
            let _ = this.update(cx, |m, cx| {
                m.set_plan(plan);
                cx.notify();
            });
        })
        .detach();
    }

    fn set_plan(&mut self, state: PlanState) {
        if let Some(Dialog::Confirm { plan, .. }) = &mut self.dialog {
            *plan = state;
        }
    }

    /// First run: keep the OS folders (remembered in `hermes.toml`).
    pub fn keep_current(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
        if self.mock {
            return;
        }
        let Some(exe_dir) = self.env.exe_dir.clone() else { return };
        if let Err(e) = Bootstrap::system().save(&exe_dir) {
            tracing::warn!("could not save the data location: {e}");
            let path = exe_dir.join(location::BOOTSTRAP_FILE).display().to_string();
            let toasts = AppModels::get(cx).toasts;
            toasts.update(cx, |t, cx| {
                t.push(ToastKind::Error, Message::new("data-move-keep-failed").arg("path", path), None, cx);
            });
        }
    }

    /// Closes the dialog (not while moving or after a move: Hermes must restart).
    pub fn close(&mut self, cx: &mut Context<Self>) {
        match &self.dialog {
            Some(Dialog::Moving { .. } | Dialog::Done { .. }) => {}
            Some(Dialog::Notice(_)) => self.dismiss_notice(cx),
            _ => {
                self.dialog = None;
                cx.notify();
            }
        }
    }

    /// Hides the fallback notice for good.
    pub fn dismiss_notice(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
        if self.mock {
            return;
        }
        let marker = location::fallback_notice_marker(&self.resolved.dirs);
        let text = match &self.resolved.fallback {
            Some(Fallback::ExeDirNotWritable(p) | Fallback::CustomUnavailable(p)) => p.display().to_string(),
            None => String::new(),
        };
        if let Err(e) = hermes_store::write_atomic(&marker, text.as_bytes()) {
            tracing::warn!("could not save the notice marker: {e}");
        }
    }

    /// Starts the move confirmed in the dialog (as a job).
    pub fn start_move(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Confirm { target, from, to, plan: PlanState::Ready { .. }, .. }) = &self.dialog else {
            return;
        };
        if blocker(cx).is_some() {
            return;
        }
        let (from, to) = (from.clone(), to.clone());
        let bootstrap = self.resolved.bootstrap_for(target);
        let status = Arc::new(Mutex::new(MoveStatus::default()));
        self.dialog = Some(Dialog::Moving { to: to.clone(), status: status.clone() });
        self.poll_status(status.clone(), cx);
        cx.notify();
        if self.mock {
            return;
        }
        let Some(exe_dir) = self.env.exe_dir.clone() else { return };
        let request = JobRequest::new(JobKind::Refresh, Message::new("data-move-job"));
        let jobs = AppModels::get(cx).jobs;
        jobs.update(cx, |jobs, cx| {
            jobs.submit(
                request,
                move |ctx| {
                    let (from, to, bootstrap, exe_dir, status) =
                        (from.clone(), to.clone(), bootstrap.clone(), exe_dir.clone(), status.clone());
                    async move {
                        let token = ctx.cancel.clone();
                        let progress_ctx = ctx.clone();
                        let shared = status.clone();
                        // The blocking work records its own outcome: a cancelled job drops this
                        // future, but the move still finishes its rollback and reports it.
                        let joined = tokio::task::spawn_blocking(move || {
                            let outcome =
                                run_move(&from, &to, &bootstrap, &exe_dir, &|| token.is_cancelled(), &mut |p| {
                                    progress_ctx.fraction(p.fraction());
                                    if let Ok(mut s) = shared.lock() {
                                        s.progress = p;
                                    }
                                });
                            let report = outcome.as_ref().cloned().map_err(|e| (e.message(), e.to_string()));
                            if let Ok(mut s) = shared.lock() {
                                s.outcome = Some(report);
                            }
                            outcome
                        })
                        .await;
                        match joined {
                            Ok(Ok(_)) => Ok(()),
                            Ok(Err(e)) => {
                                Err(user_error_from(Message::new("data-move-failed-title"), e.message(), e.to_string()))
                            }
                            Err(e) => {
                                let msg = Message::new("error-internal");
                                if let Ok(mut s) = status.lock() {
                                    s.outcome = Some(Err((msg.clone(), e.to_string())));
                                }
                                Err(user_error_from(Message::new("data-move-failed-title"), msg, e.to_string()))
                            }
                        }
                    }
                },
                |_: (), _| {},
                cx,
            );
        });
    }

    /// Refreshes the dialog while moving; switches to Done/Failed when the job reports.
    fn poll_status(&mut self, status: Arc<Mutex<MoveStatus>>, cx: &mut Context<Self>) {
        let mock = self.mock;
        let mock_stop = std::env::var(MOCK_ENV).is_ok_and(|v| v == "moving");
        self.poll = Some(cx.spawn(async move |this, cx| {
            let mut tick = 0u64;
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                tick += 1;
                if mock && let Ok(mut s) = status.lock() {
                    // Simulated progress (screenshots): stops at 42 % with `moving`.
                    let total = 18_734_211_072u64;
                    let frac = if mock_stop { 0.42 } else { (tick as f64 / 30.).min(1.) };
                    s.progress = MoveProgress {
                        bytes_done: (total as f64 * frac) as u64,
                        bytes_total: total,
                        files_done: (48_213. * frac) as u64,
                        files_total: 48_213,
                    };
                    if frac >= 1. {
                        s.outcome = Some(Ok(Vec::new()));
                    }
                }
                let outcome = status.lock().ok().and_then(|mut s| s.outcome.take());
                let done = this.update(cx, |m, cx| {
                    if let Some(outcome) = outcome {
                        let to = match &m.dialog {
                            Some(Dialog::Moving { to, .. }) => to.clone(),
                            _ => m.resolved.dirs.clone(),
                        };
                        m.dialog = Some(match outcome {
                            Ok(leftovers) => Dialog::Done { to, leftovers },
                            Err((message, technical)) => Dialog::Failed { message, technical },
                        });
                        cx.notify();
                        return true;
                    }
                    cx.notify();
                    false
                });
                if done.unwrap_or(true) {
                    break;
                }
            }
        }));
    }

    /// Starts a new Hermes process and quits this one (after a move).
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if self.mock {
            self.dialog = None;
            cx.notify();
            return;
        }
        match std::env::current_exe() {
            Ok(exe) => {
                let mut cmd = std::process::Command::new(&exe);
                cmd.args(std::env::args_os().skip(1));
                if let Some(dir) = exe.parent() {
                    cmd.current_dir(dir);
                }
                if let Err(e) = cmd.spawn() {
                    tracing::error!("could not restart Hermes: {e}");
                }
            }
            Err(e) => tracing::error!("could not find the executable to restart: {e}"),
        }
        cx.quit();
    }

    fn open_mock_dialog(&mut self, cx: &mut Context<Self>) {
        let Ok(state) = std::env::var(MOCK_ENV) else { return };
        let to = self.resolved.dirs.clone();
        let from = mock_system();
        match state.as_str() {
            "offer" | "confirm" | "blocked" => {
                let first_run = state != "confirm";
                let (target, from, to) = if first_run {
                    (Target::ExeDir, from, to)
                } else {
                    let base = PathBuf::from(r"D:\Jogos\Hermes Client");
                    (Target::Custom(base.clone()), to, DataDirs::beside(base))
                };
                self.dialog = Some(Dialog::Confirm { first_run, target, from, to, plan: PlanState::Measuring });
                self.measure(cx);
            }
            "moving" => {
                let status = Arc::new(Mutex::new(MoveStatus::default()));
                self.dialog = Some(Dialog::Moving { to, status: status.clone() });
                self.poll_status(status, cx);
            }
            "done" => self.dialog = Some(Dialog::Done { to, leftovers: Vec::new() }),
            "failed" => {
                let err = MoveError::DestinationNotEmpty(PathBuf::from(r"D:\Jogos\Hermes Client\data"));
                self.dialog = Some(Dialog::Failed { message: err.message(), technical: err.to_string() });
            }
            "notice" | "fallback" => {
                // Installed under Program Files: the system folders are in use.
                let exe = PathBuf::from(r"C:\Program Files\Hermes Client");
                let fallback = Fallback::ExeDirNotWritable(exe.clone());
                self.resolved = Resolved {
                    dirs: from,
                    location: Location::System,
                    exe_dir: Some(exe.clone()),
                    fallback: Some(fallback.clone()),
                    migration: None,
                    bootstrap_error: None,
                    exe_dir_writable: false,
                };
                self.env.exe_dir = Some(exe);
                if state == "notice" {
                    self.dialog = Some(Dialog::Notice(fallback));
                }
            }
            _ => {}
        }
    }
}

/// The move itself (blocking): plan, release the sandbox state, move, persist, clean up.
pub fn run_move(
    from: &DataDirs,
    to: &DataDirs,
    bootstrap: &Bootstrap,
    exe_dir: &Path,
    cancel: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(MoveProgress),
) -> Result<Vec<PathBuf>, MoveError> {
    let plan = location::plan_move(from, to, cancel)?;
    release_sandbox(&from.root);
    let tx = location::execute_move(&plan, cancel, progress)?;
    if let Err(e) = bootstrap.save(exe_dir) {
        if let Err(re) = tx.rollback() {
            tracing::error!("could not roll back the data move: {re}");
        }
        return Err(MoveError::Io {
            path: exe_dir.join(location::BOOTSTRAP_FILE),
            source: std::io::Error::other(e.to_string()),
        });
    }
    let leftovers = tx.commit();
    rebase_ledgers(&from.root, &to.root);
    Ok(leftovers)
}

/// ACL ledgers of every instance under `root`.
fn ledgers(root: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(root.join("instances")) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| hermes_launch::InstanceLayout::new(&e.path()).acl_ledger())
        .filter(|p| p.is_file())
        .collect()
}

/// Removes virtual drive mappings of `root` and revokes the ACL grants of every instance: they
/// name the old paths. The next launch grants the new paths again (idempotent).
fn release_sandbox(root: &Path) {
    #[cfg(windows)]
    {
        match hermes_sandbox::VirtualDrive::cleanup_stale(root) {
            Ok(letters) if !letters.is_empty() => {
                tracing::info!(?letters, "removed virtual drives of the old data root")
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("could not clean up the virtual drives of {}: {e}", root.display()),
        }
        for ledger in ledgers(root) {
            if let Err(e) = hermes_sandbox::revoke_ledger(&ledger) {
                tracing::warn!("could not revoke the ACL grants of {}: {e}", ledger.display());
            }
        }
    }
    #[cfg(not(windows))]
    let _ = root;
}

/// Grants that could not be revoked stay in the ledgers: point them at the moved paths (a rename
/// keeps the ACEs on the moved files), so revoking later still finds them.
pub fn rebase_ledgers(old_root: &Path, new_root: &Path) {
    for path in ledgers(new_root) {
        let Ok(mut ledger) = hermes_sandbox::AclLedger::load(&path) else { continue };
        let mut changed = false;
        for g in &mut ledger.grants {
            if let Ok(rel) = g.path.strip_prefix(old_root) {
                g.path = new_root.join(rel);
                changed = true;
            }
        }
        if changed && let Err(e) = ledger.save(&path) {
            tracing::warn!("could not update {}: {e}", path.display());
        }
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn mock_exe_dir() -> PathBuf {
    PathBuf::from(r"C:\Users\Steve\AppData\Local\Programs\Hermes Client")
}

fn mock_system() -> DataDirs {
    DataDirs {
        root: PathBuf::from(r"C:\Users\Steve\AppData\Local\HermesClient\data"),
        config: PathBuf::from(r"C:\Users\Steve\AppData\Roaming\HermesClient\config"),
        cache: PathBuf::from(r"C:\Users\Steve\AppData\Local\HermesClient\cache"),
    }
}

fn mock_env() -> Environment {
    Environment { override_root: None, exe_dir: Some(mock_exe_dir()), system: Some(mock_system()) }
}

/// Fictional location shown in mock mode (screenshots never show the developer's paths).
fn mock_resolved() -> Resolved {
    let exe = mock_exe_dir();
    Resolved {
        dirs: DataDirs::beside(&exe),
        location: Location::ExeDir(exe.clone()),
        exe_dir: Some(exe),
        fallback: None,
        migration: None,
        bootstrap_error: None,
        exe_dir_writable: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermes_sandbox::{AclGrant, AclLedger, GrantAccess};

    fn write(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn run_move_moves_persists_and_rebases_ledgers() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("Hermes Client");
        std::fs::create_dir_all(&exe).unwrap();
        let from = DataDirs::beside(t.path().join("Old Ção"));
        let to = DataDirs::beside(&exe);
        let inst = from.instances().join("my-pack");
        write(&inst.join("instance.toml"), "name = 'x'");
        write(&from.config_file(), "");
        // A grant that "could not be revoked" (the path does not exist, so revocation fails and it
        // stays in the ledger on Windows; elsewhere nothing is revoked).
        let ledger_path = hermes_launch::InstanceLayout::new(&inst).acl_ledger();
        let mut ledger = AclLedger::default();
        ledger.merge(&[AclGrant {
            path: inst.join("missing dir"),
            sid: "S-1-15-2-1".into(),
            access: GrantAccess::ReadWrite,
            low_label: false,
        }]);
        ledger.save(&ledger_path).unwrap();

        let mut last = MoveProgress::default();
        let leftovers = run_move(&from, &to, &Bootstrap::exe_dir(), &exe, &|| false, &mut |p| last = p).unwrap();
        assert!(leftovers.is_empty());
        assert_eq!(last.fraction(), 1.0);
        assert!(to.instances().join("my-pack").join("instance.toml").is_file());
        assert!(!from.root.exists());
        assert_eq!(Bootstrap::load(&exe).unwrap(), Some(Bootstrap::exe_dir()));
        let moved =
            AclLedger::load(&hermes_launch::InstanceLayout::new(&to.instances().join("my-pack")).acl_ledger()).unwrap();
        for g in &moved.grants {
            assert!(g.path.starts_with(&to.root), "{} was not rebased", g.path.display());
        }
    }

    #[test]
    fn rebase_points_leftover_grants_at_the_new_root() {
        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join("old root"), t.path().join("nova raiz ç"));
        let ledger_path = hermes_launch::InstanceLayout::new(&new.join("instances").join("x")).acl_ledger();
        let grant = |path: PathBuf| AclGrant {
            path,
            sid: "S-1-15-2-9".into(),
            access: GrantAccess::ListOnly,
            low_label: false,
        };
        let mut ledger = AclLedger::default();
        ledger.merge(&[grant(old.join("instances").join("x")), grant(PathBuf::from(r"C:\Java\jdk-21"))]);
        ledger.save(&ledger_path).unwrap();
        rebase_ledgers(&old, &new);
        let paths: Vec<PathBuf> = AclLedger::load(&ledger_path).unwrap().grants.into_iter().map(|g| g.path).collect();
        assert_eq!(paths, vec![new.join("instances").join("x"), PathBuf::from(r"C:\Java\jdk-21")]);
    }

    #[test]
    fn failed_plan_changes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("exe");
        std::fs::create_dir_all(&exe).unwrap();
        let from = DataDirs::beside(t.path().join("old"));
        write(&from.config_file(), "");
        let to = DataDirs::beside(&exe);
        write(&to.config.join("other.toml"), "");
        let err = run_move(&from, &to, &Bootstrap::exe_dir(), &exe, &|| false, &mut |_| {}).unwrap_err();
        assert!(matches!(err, MoveError::DestinationNotEmpty(_)));
        assert!(from.config_file().is_file());
        assert!(!exe.join(location::BOOTSTRAP_FILE).exists());
    }

    #[test]
    fn location_texts_exist() {
        let ids = crate::i18n::I18n::ids(hermes_core::Locale::EnUs);
        let p = PathBuf::from("x");
        for l in [
            Location::Override(p.clone()),
            Location::ExeDir(p.clone()),
            Location::LegacyPortable(p.clone()),
            Location::Custom(p),
            Location::System,
        ] {
            assert!(ids.contains(kind_id(&l)) && ids.contains(desc_id(&l)));
        }
    }
}
