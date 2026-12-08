//! Observable "missing files" state: the pending manual downloads of every instance
//! ([`super::manual`]), the Downloads watcher that resolves them while anything is pending, and
//! the actions of the Content tab banner (locate, check again, dismiss), drag and drop, and the
//! launch guard.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_kit::{App, Context, Entity, Global, Subscription, Task, WeakEntity};
use hermes_core::Message;
use hermes_core::jobs::{ErrorAction, JobId, JobState};

use super::jobs::JobManager;
use super::launch::LaunchOptions;
use super::manual::{self, DownloadsWatcher, DropOutcome, ManualError, PendingFile};
use super::toasts::{ToastAction, ToastKind};
use super::{AppModels, InstanceList};
use crate::app::{HermesApp, InstanceTab, Route};

/// Weak handle to the root view, so models and toasts can navigate (set by `HermesApp::new`).
pub struct ShellHandle(pub WeakEntity<HermesApp>);

impl Global for ShellHandle {}

/// Runs `f` on the root view, if it exists.
pub fn with_shell(cx: &mut App, f: impl FnOnce(&mut HermesApp, &mut Context<HermesApp>)) {
    if let Some(shell) = cx.try_global::<ShellHandle>().map(|h| h.0.clone()) {
        let _ = shell.update(cx, f);
    }
}

/// Opens the instance's Content tab (where the "Missing files" section lives).
pub fn show_instance_content(instance_id: &str, cx: &mut App) {
    let route = Route::Instance { id: instance_id.to_owned(), tab: InstanceTab::Content };
    with_shell(cx, move |app, cx| {
        app.content_kind = crate::app::ContentKind::Mods;
        app.navigate(route, cx);
    });
}

/// Toast action that opens a URL in the browser (`https` only).
pub fn open_url_action(label: &str, url: String) -> Option<ToastAction> {
    url.starts_with("https://")
        .then(|| ToastAction { label: Message::new(label), run: Rc::new(move |cx: &mut App| cx.open_url(&url)) })
}

/// Toast action "Show" → the instance's missing files.
pub fn show_action(instance_id: &str) -> ToastAction {
    let id = instance_id.to_owned();
    ToastAction {
        label: Message::new("missing-action-show"),
        run: Rc::new(move |cx: &mut App| show_instance_content(&id, cx)),
    }
}

/// A finished job: id, instance, and the failure message + actions.
type FinishedJob = (JobId, Option<String>, Option<(Message, Vec<ErrorAction>)>);

/// One placement done by the watcher, "Check Downloads again" or "Locate file…".
struct Placement {
    instance_id: String,
    file: PendingFile,
    result: Result<PathBuf, ManualError>,
}

pub struct MissingFiles {
    mock: bool,
    by_instance: HashMap<String, Vec<PendingFile>>,
    /// Bumped whenever a file was placed into an instance (the Content tab reloads).
    pub placed_revision: u64,
    checking: HashSet<String>,
    folders: Vec<PathBuf>,
    watcher: Arc<Mutex<DownloadsWatcher>>,
    poller: Option<Task<()>>,
    /// `(id, dir)` of the instances last loaded (reload only when it changes).
    known: Vec<(String, PathBuf)>,
    seen_jobs: HashSet<JobId>,
    load_tasks: Vec<Task<()>>,
    instances: Entity<InstanceList>,
    _subs: Vec<Subscription>,
}

impl MissingFiles {
    pub fn new(mock: bool, instances: Entity<InstanceList>, jobs: Entity<JobManager>, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            cx.observe(&instances, |this: &mut Self, _, cx| this.reload_all(false, cx)),
            cx.observe(&jobs, |this: &mut Self, jobs, cx| this.on_jobs(&jobs, cx)),
        ];
        Self {
            mock,
            by_instance: if mock { crate::mock::pending_manual() } else { HashMap::new() },
            placed_revision: 0,
            checking: HashSet::new(),
            folders: if mock { Vec::new() } else { manual::downloads_dirs() },
            watcher: Arc::new(Mutex::new(DownloadsWatcher::new())),
            poller: None,
            known: Vec::new(),
            seen_jobs: HashSet::new(),
            load_tasks: Vec::new(),
            instances,
            _subs: subs,
        }
    }

    pub fn pending(&self, instance_id: &str) -> &[PendingFile] {
        self.by_instance.get(instance_id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Pending files that block launching the instance.
    pub fn required_count(&self, instance_id: &str) -> usize {
        self.pending(instance_id).iter().filter(|f| f.required).count()
    }

    pub fn is_checking(&self, instance_id: &str) -> bool {
        self.checking.contains(instance_id)
    }

    /// `true` while the Downloads folder is being watched.
    pub fn is_watching(&self) -> bool {
        self.poller.is_some() || (self.mock && self.by_instance.values().any(|v| !v.is_empty()))
    }

    /// Downloads folder shown in the banner.
    pub fn downloads_folder(&self) -> Option<PathBuf> {
        self.folders.first().cloned()
    }

    fn dir_of(&self, instance_id: &str, cx: &App) -> Option<PathBuf> {
        self.instances.read(cx).get(instance_id).and_then(|i| i.dir.clone())
    }

    fn instance_name(&self, instance_id: &str, cx: &App) -> String {
        self.instances.read(cx).get(instance_id).map(|i| i.name.clone()).unwrap_or_else(|| instance_id.to_owned())
    }

    /// Reloads every instance's pending list (only when the instance set changed, unless `force`).
    pub fn reload_all(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.mock {
            return;
        }
        let list: Vec<(String, PathBuf)> =
            self.instances.read(cx).instances.iter().filter_map(|i| i.dir.clone().map(|d| (i.id.clone(), d))).collect();
        if !force && list == self.known {
            return;
        }
        self.known = list.clone();
        let task = crate::rt::spawn_blocking(cx, move || {
            list.into_iter()
                .map(|(id, dir)| {
                    let files = manual::prune_present(&dir, manual::load_pending(&dir));
                    (id, files)
                })
                .filter(|(_, f)| !f.is_empty())
                .collect::<HashMap<_, _>>()
        });
        self.load_tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(map) = task.await {
                let _ = this.update(cx, |m, cx| {
                    m.by_instance = map;
                    m.ensure_poller(cx);
                    cx.notify();
                });
            }
        }));
        self.load_tasks.retain(|t| !t.is_ready());
    }

    /// Reloads one instance's pending list from disk.
    pub fn reload(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        let Some(dir) = (!self.mock).then(|| self.dir_of(instance_id, cx)).flatten() else { return };
        let id = instance_id.to_owned();
        let task = crate::rt::spawn_blocking(cx, move || manual::prune_present(&dir, manual::load_pending(&dir)));
        self.load_tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(files) = task.await {
                let _ = this.update(cx, |m, cx| {
                    m.set_pending(&id, files);
                    m.ensure_poller(cx);
                    cx.notify();
                });
            }
        }));
        self.load_tasks.retain(|t| !t.is_ready());
    }

    fn set_pending(&mut self, instance_id: &str, files: Vec<PendingFile>) {
        if files.is_empty() {
            self.by_instance.remove(instance_id);
        } else {
            self.by_instance.insert(instance_id.to_owned(), files);
        }
    }

    /// Finished jobs may have recorded pending files (content installs, modpack imports); a failure
    /// that asks for a manual download also gets a toast with its buttons.
    fn on_jobs(&mut self, jobs: &Entity<JobManager>, cx: &mut Context<Self>) {
        let finished: Vec<FinishedJob> = jobs
            .read(cx)
            .jobs()
            .filter(|j| !j.is_active() && !self.seen_jobs.contains(&j.id))
            .map(|j| {
                let failure = match &j.state {
                    JobState::Failed { error, .. } => Some((error.message.clone(), error.actions.clone())),
                    _ => None,
                };
                (j.id, j.request.instance.clone(), failure)
            })
            .collect();
        for (id, instance, failure) in finished {
            self.seen_jobs.insert(id);
            if let Some(i) = &instance {
                self.reload(i, cx);
            }
            let Some((message, actions)) = failure else { continue };
            let Some(url) = actions.iter().find_map(|a| match a {
                ErrorAction::ManualDownload { url, .. } => Some(url.clone()),
                _ => None,
            }) else {
                continue;
            };
            let mut buttons: Vec<ToastAction> =
                open_url_action("error-action-download-manually", url).into_iter().collect();
            if let Some(i) = &instance {
                buttons.push(show_action(i));
            }
            AppModels::get(cx).toasts.update(cx, |t, cx| {
                t.push_actions(ToastKind::Warning, message, buttons, cx);
            });
        }
    }

    /// Starts the Downloads poller while anything is pending (never in mock mode).
    fn ensure_poller(&mut self, cx: &mut Context<Self>) {
        if self.mock || self.poller.is_some() || self.folders.is_empty() || self.by_instance.values().all(Vec::is_empty)
        {
            return;
        }
        tracing::debug!(folders = ?self.folders, "watching Downloads for manual downloads");
        self.poller = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(manual::POLL_INTERVAL).await;
                let work = this.update(cx, |m, cx| m.poll_once(cx)).ok().flatten();
                let Some(work) = work else {
                    let _ = this.update(cx, |m, cx| {
                        tracing::debug!("nothing pending; Downloads watcher stopped");
                        m.poller = None;
                        cx.notify();
                    });
                    break;
                };
                let placements = work.await.unwrap_or_default();
                let _ = this.update(cx, |m, cx| m.apply_placements(placements, true, cx));
            }
        }));
        cx.notify();
    }

    /// Snapshot of every pending file (with its instance dir) for a blocking pass.
    fn flat(&self, only: Option<&str>, cx: &App) -> Vec<(String, PathBuf, PendingFile)> {
        self.by_instance
            .iter()
            .filter(|(id, _)| only.is_none_or(|o| o == id.as_str()))
            .filter_map(|(id, files)| self.dir_of(id, cx).map(|d| (id, d, files)))
            .flat_map(|(id, dir, files)| files.iter().map(move |f| (id.clone(), dir.clone(), f.clone())))
            .collect()
    }

    /// One watcher pass on the blocking pool. `None` when nothing is pending (the poller stops).
    fn poll_once(&mut self, cx: &mut Context<Self>) -> Option<Task<Result<Vec<Placement>, tokio::task::JoinError>>> {
        let flat = self.flat(None, cx);
        if flat.is_empty() {
            return None;
        }
        let watcher = self.watcher.clone();
        let folders = self.folders.clone();
        Some(crate::rt::spawn_blocking(cx, move || {
            let Ok(mut w) = watcher.lock() else { return Vec::new() };
            let downloads: Vec<_> = flat.iter().map(|(_, _, f)| f.download.clone()).collect();
            let found = w.poll(&folders, &downloads);
            place_found(&flat, found, Some(&mut w))
        }))
    }

    fn apply_placements(&mut self, placements: Vec<Placement>, from_watcher: bool, cx: &mut Context<Self>) {
        let mut touched: HashSet<String> = HashSet::new();
        for p in placements {
            match p.result {
                Ok(_) => {
                    touched.insert(p.instance_id.clone());
                    let name = self.instance_name(&p.instance_id, cx);
                    let id = if from_watcher { "missing-toast-found" } else { "missing-toast-located" };
                    let msg = Message::new(id).arg("file", p.file.download.file_name.as_str()).arg("instance", name);
                    AppModels::get(cx).toasts.update(cx, |t, cx| {
                        t.push(ToastKind::Success, msg, None, cx);
                    });
                }
                // The watcher retries on its own (e.g. the instance is running); no toast spam.
                Err(e) if from_watcher => tracing::warn!("could not place {}: {e}", p.file.download.file_name),
                Err(e) => {
                    let err = super::user_error(&e);
                    AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                }
            }
        }
        if !touched.is_empty() {
            self.placed_revision += 1;
            for id in touched {
                self.reload(&id, cx);
                AppModels::get(cx).content.update(cx, |r, cx| r.bump(&id, cx));
            }
        }
        cx.notify();
    }

    /// "Check Downloads again": a full scan of the Downloads folder for this instance's files.
    pub fn check_now(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        if self.mock {
            AppModels::get(cx).toasts.update(cx, |t, cx| t.info(Message::new("missing-toast-none-found"), cx));
            return;
        }
        let flat = self.flat(Some(instance_id), cx);
        if flat.is_empty() || !self.checking.insert(instance_id.to_owned()) {
            return;
        }
        let folders = self.folders.clone();
        let task = crate::rt::spawn_blocking(cx, move || {
            let downloads: Vec<_> = flat.iter().map(|(_, _, f)| f.download.clone()).collect();
            let found = hermes_platforms::pack::find_manual_downloads(&folders, &downloads);
            place_found(&flat, found, None)
        });
        let id = instance_id.to_owned();
        self.load_tasks.push(cx.spawn(async move |this, cx| {
            let placements = task.await.unwrap_or_default();
            let _ = this.update(cx, |m, cx| {
                m.checking.remove(&id);
                if placements.is_empty() {
                    AppModels::get(cx).toasts.update(cx, |t, cx| t.info(Message::new("missing-toast-none-found"), cx));
                }
                m.apply_placements(placements, true, cx);
            });
        }));
        cx.notify();
    }

    /// "Locate file…": verifies the picked file by hash before accepting it.
    pub fn locate(&mut self, instance_id: &str, index: usize, path: PathBuf, cx: &mut Context<Self>) {
        let pending = self.pending(instance_id).to_vec();
        if self.mock {
            if let Some(f) = pending.get(index).cloned() {
                let mut rest = pending;
                rest.remove(index);
                self.set_pending(instance_id, rest);
                let placement = Placement { instance_id: instance_id.to_owned(), file: f, result: Ok(path) };
                self.apply_placements(vec![placement], false, cx);
            }
            return;
        }
        let Some(dir) = self.dir_of(instance_id, cx) else { return };
        let id = instance_id.to_owned();
        let task = crate::rt::spawn_blocking(cx, move || {
            let r = manual::locate(&dir, &pending, index, &path);
            match r {
                Ok((i, dest)) => Placement { instance_id: id, file: pending[i].clone(), result: Ok(dest) },
                Err(e) => {
                    let file = pending.get(index).cloned();
                    Placement { instance_id: id, file: file.unwrap_or_else(|| pending[0].clone()), result: Err(e) }
                }
            }
        });
        self.load_tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(p) = task.await {
                let _ = this.update(cx, |m, cx| m.apply_placements(vec![p], false, cx));
            }
        }));
    }

    /// Removes a file from the list without downloading it (it no longer blocks launching).
    pub fn dismiss(&mut self, instance_id: &str, index: usize, cx: &mut Context<Self>) {
        let mut files = self.pending(instance_id).to_vec();
        if index >= files.len() {
            return;
        }
        let removed = files.remove(index);
        self.set_pending(instance_id, files);
        cx.notify();
        if let Some(dir) = (!self.mock).then(|| self.dir_of(instance_id, cx)).flatten() {
            crate::rt::spawn_blocking(cx, move || {
                if let Err(e) = manual::remove_pending(&dir, &removed) {
                    tracing::warn!("could not update the pending manual downloads: {e}");
                }
            })
            .detach();
        }
    }

    /// Files dropped onto an instance view: pending manual downloads first (hash), then new content;
    /// modpacks open the import flow.
    pub fn drop_files(&mut self, instance_id: &str, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.mock {
            AppModels::get(cx).toasts.update(cx, |t, cx| t.info(Message::new("toast-mock-action"), cx));
            return;
        }
        let Some(dir) = self.dir_of(instance_id, cx) else { return };
        let pending = self.pending(instance_id).to_vec();
        let task = crate::rt::spawn_blocking(cx, move || {
            let mut pending = pending;
            let mut out = Vec::new();
            for p in paths.into_iter().take(64) {
                let o = manual::handle_dropped(&dir, &pending, &p);
                if let DropOutcome::Manual { file_name } = &o {
                    pending.retain(|f| &f.download.file_name != file_name);
                }
                out.push(o);
            }
            out
        });
        let id = instance_id.to_owned();
        self.load_tasks.push(cx.spawn(async move |this, cx| {
            let Ok(outcomes) = task.await else { return };
            let _ = this.update(cx, |m, cx| m.apply_drops(&id, outcomes, cx));
        }));
    }

    fn apply_drops(&mut self, instance_id: &str, outcomes: Vec<DropOutcome>, cx: &mut Context<Self>) {
        let name = self.instance_name(instance_id, cx);
        let (mut added, mut manual_found, mut present) = (0u64, 0u64, 0u64);
        let mut imports = Vec::new();
        let mut errors = Vec::new();
        for o in outcomes {
            match o {
                DropOutcome::Added { .. } => added += 1,
                DropOutcome::Manual { .. } => manual_found += 1,
                DropOutcome::AlreadyPresent { .. } => present += 1,
                DropOutcome::Import(p) => imports.push(p),
                DropOutcome::Rejected { file_name, reason } => errors.push((file_name, reason)),
            }
        }
        let toasts = AppModels::get(cx).toasts;
        toasts.update(cx, |t, cx| {
            if manual_found > 0 {
                t.push(
                    ToastKind::Success,
                    Message::new("missing-toast-drop-resolved")
                        .arg("count", manual_found)
                        .arg("instance", name.clone()),
                    None,
                    cx,
                );
            }
            if added > 0 {
                t.push(
                    ToastKind::Success,
                    Message::new("missing-toast-drop-added").arg("count", added).arg("instance", name.clone()),
                    None,
                    cx,
                );
            }
            if present > 0 {
                t.info(Message::new("missing-toast-drop-present").arg("count", present), cx);
            }
            for (file, reason) in errors.into_iter().take(2) {
                // The reason is a whole message of its own (scanner finding, instance error…).
                let reason_text = cx.global::<crate::i18n::I18n>().message(&reason);
                let err = hermes_core::jobs::UserFacingError {
                    title: Message::new("error-title-generic"),
                    message: Message::new("missing-toast-drop-rejected")
                        .arg("file", file.as_str())
                        .arg("reason", reason_text),
                    actions: Vec::new(),
                    technical: format!("dropped file rejected: {file} ({})", reason.id),
                };
                t.error(&err, cx);
            }
        });
        if added + manual_found > 0 {
            self.placed_revision += 1;
            self.reload(instance_id, cx);
            AppModels::get(cx).content.update(cx, |r, cx| r.bump(instance_id, cx));
        }
        if let Some(p) = imports.into_iter().next() {
            with_shell(cx, move |app, cx| crate::ui::new_instance::open_import(app, p, cx));
        }
        cx.notify();
    }
}

/// Places every found file, also into other instances waiting for the very same file.
fn place_found(
    flat: &[(String, PathBuf, PendingFile)],
    found: Vec<hermes_platforms::pack::FoundManual>,
    mut watcher: Option<&mut DownloadsWatcher>,
) -> Vec<Placement> {
    let mut out = Vec::new();
    let mut done: HashSet<usize> = HashSet::new();
    for f in found {
        let matched = &flat[f.index].2.download;
        for (i, (id, dir, file)) in flat.iter().enumerate() {
            let same = i == f.index || (file.download.hashes == matched.hashes && file.download.size == matched.size);
            if !same || !done.insert(i) {
                continue;
            }
            let result = manual::resolve_with_file(dir, file, &f.path);
            if result.is_err()
                && let Some(w) = watcher.as_deref_mut()
            {
                w.forget(&f.path);
            }
            out.push(Placement { instance_id: id.clone(), file: file.clone(), result });
        }
    }
    out
}

/// Launch guard: required files are still missing. Toast with "Show" and "Launch anyway".
pub fn launch_blocked(instance_id: &str, instance_name: &str, missing: usize, options: LaunchOptions, cx: &mut App) {
    let id = instance_id.to_owned();
    let anyway = ToastAction {
        label: Message::new("missing-action-launch-anyway"),
        run: Rc::new(move |cx: &mut App| {
            let opts = LaunchOptions { ignore_missing_files: true, ..options.clone() };
            AppModels::get(cx).sessions.update(cx, |s, cx| s.play(&id, opts, cx));
        }),
    };
    let msg = Message::new("missing-launch-blocked").arg("count", missing as u64).arg("instance", instance_name);
    AppModels::get(cx).toasts.update(cx, |t, cx| {
        t.push_actions(ToastKind::Warning, msg, vec![show_action(instance_id), anyway], cx);
    });
}
