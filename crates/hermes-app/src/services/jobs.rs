//! Background jobs: queue, per-instance lock, throttled progress, cancel and retry.
//!
//! A job is an async closure run on tokio. It receives a [`JobCtx`] (cancellation token + a
//! [`ProgressSink`] to report stages/bytes/items) and returns `Result<T, UserFacingError>`. On
//! success `on_success(T, cx)` runs on the UI thread. Progress written by the job is copied into the
//! job state at most every [`TICK`] (~20 Hz), so a chatty downloader never floods the UI.
//!
//! ```ignore
//! let models = AppModels::get(cx);
//! models.jobs.update(cx, |jobs, cx| {
//!     jobs.submit(
//!         JobRequest::new(JobKind::UpdateContent, Message::new("job-check-updates").arg("name", name))
//!             .instance(id),
//!         move |ctx| async move { /* domain work, ctx.sink() for progress */ Ok(result) },
//!         |result, cx| { /* apply result to a model */ },
//!         cx,
//!     )
//! });
//! ```

use std::any::Any;
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::{App, Context, Task};
use hermes_core::jobs::{JobId, JobKind, JobState, Progress, ResourceClass, UserFacingError};
use hermes_core::{LogLevel, Message, ProgressSink, Stage};
use tokio_util::sync::CancellationToken;

use super::errors::internal_error;

/// Progress is pulled into the job states at this interval (20 Hz).
pub const TICK: Duration = Duration::from_millis(50);
/// Jobs running at the same time (others wait in the queue).
pub const MAX_PARALLEL: usize = 4;
/// Finished jobs kept in the panel.
const MAX_FINISHED: usize = 30;

type Erased = Box<dyn Any + Send>;
type JobFuture = Pin<Box<dyn Future<Output = Result<Erased, UserFacingError>> + Send>>;
type JobFn = Arc<dyn Fn(JobCtx) -> JobFuture + Send + Sync>;
type DoneFn = Rc<dyn Fn(Erased, &mut App)>;

/// What to run.
#[derive(Debug, Clone)]
pub struct JobRequest {
    pub kind: JobKind,
    /// Localized title shown in the tasks panel.
    pub title: Message,
    /// Instance the job works on (instance id). With `exclusive`, only one such job per instance
    /// runs at a time; the others wait.
    pub instance: Option<String>,
    pub exclusive: bool,
    pub class: ResourceClass,
}

impl JobRequest {
    pub fn new(kind: JobKind, title: Message) -> Self {
        let class = match kind {
            JobKind::Launch => ResourceClass::Launch,
            JobKind::Scan => ResourceClass::Cpu,
            JobKind::Refresh => ResourceClass::Disk,
            _ => ResourceClass::Network,
        };
        Self { kind, title, instance: None, exclusive: false, class }
    }

    /// Ties the job to an instance and takes its lock (exclusive).
    pub fn instance(mut self, id: impl Into<String>) -> Self {
        self.instance = Some(id.into());
        self.exclusive = true;
        self
    }

    /// Ties the job to an instance without taking the lock (read-only work).
    pub fn shared_instance(mut self, id: impl Into<String>) -> Self {
        self.instance = Some(id.into());
        self.exclusive = false;
        self
    }
}

/// Live progress written by the job (any thread) and pulled by the UI.
#[derive(Debug, Clone)]
pub struct LiveProgress {
    pub stage: Option<Stage>,
    pub progress: Progress,
    /// Secondary line (e.g. "142 / 230", file name).
    pub detail: Option<Message>,
    pub last_log: Option<String>,
    /// Instance the job created while running (see [`JobCtx::bind_instance`]).
    pub instance: Option<String>,
}

impl Default for LiveProgress {
    fn default() -> Self {
        Self { stage: None, progress: empty_progress(), detail: None, last_log: None, instance: None }
    }
}

/// Progress with nothing done yet.
pub fn empty_progress() -> Progress {
    Progress { fraction: None, bytes_done: 0, bytes_total: None, items_done: 0, items_total: 0 }
}

#[derive(Default)]
struct ProgressCell {
    inner: Mutex<LiveProgress>,
    dirty: AtomicBool,
}

impl ProgressCell {
    fn with(&self, f: impl FnOnce(&mut LiveProgress)) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut g);
        self.dirty.store(true, Ordering::Release);
    }

    fn take(&self) -> Option<LiveProgress> {
        if self.dirty.swap(false, Ordering::AcqRel) {
            Some(self.inner.lock().unwrap_or_else(|p| p.into_inner()).clone())
        } else {
            None
        }
    }
}

struct CellSink(Arc<ProgressCell>);

impl ProgressSink for CellSink {
    fn stage(&self, stage: Stage) {
        self.0.with(|p| {
            p.stage = Some(stage);
            p.progress = empty_progress();
        });
    }

    fn bytes(&self, done: u64, total: Option<u64>) {
        self.0.with(|p| {
            p.progress.bytes_done = done;
            p.progress.bytes_total = total;
            p.progress.fraction = total.filter(|t| *t > 0).map(|t| (done as f64 / t as f64).clamp(0., 1.) as f32);
        });
    }

    fn items(&self, done: u32, total: u32) {
        self.0.with(|p| {
            p.progress.items_done = done;
            p.progress.items_total = total;
            if p.progress.bytes_total.is_none() && total > 0 {
                p.progress.fraction = Some((done as f32 / total as f32).clamp(0., 1.));
            }
        });
    }

    fn log(&self, level: LogLevel, msg: &str) {
        if level >= LogLevel::Info {
            let msg = msg.to_owned();
            self.0.with(|p| p.last_log = Some(msg));
        }
    }
}

/// Handed to the job body.
#[derive(Clone)]
pub struct JobCtx {
    pub cancel: CancellationToken,
    cell: Arc<ProgressCell>,
}

impl JobCtx {
    /// A context outside the job manager (tests that run a job body directly, dry runs such as the
    /// modpack update preview).
    pub fn detached() -> Self {
        Self { cancel: CancellationToken::new(), cell: Arc::new(ProgressCell::default()) }
    }

    /// Progress sink to pass to the domain crates.
    pub fn sink(&self) -> Arc<dyn ProgressSink> {
        Arc::new(CellSink(self.cell.clone()))
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Sets the secondary line shown under the title.
    pub fn detail(&self, msg: Message) {
        self.cell.with(|p| p.detail = Some(msg));
    }

    /// Sets an explicit fraction (0.0..=1.0).
    pub fn fraction(&self, f: f32) {
        self.cell.with(|p| p.progress.fraction = Some(f.clamp(0., 1.)));
    }

    pub fn stage(&self, stage: Stage) {
        CellSink(self.cell.clone()).stage(stage);
    }

    /// Ties a running job to the instance it just created (instance creation, modpack imports):
    /// from then on the job takes the instance lock and the library card and instance page show
    /// it as installing, with Play disabled, until it finishes.
    pub fn bind_instance(&self, id: &str) {
        let id = id.to_owned();
        self.cell.with(|p| p.instance = Some(id));
    }
}

/// Emitted by the [`JobManager`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobEvent {
    /// A running job created this instance (the instance list should pick it up).
    InstanceBound(String),
    /// A job that installs or changes files of this instance finished (succeeded, failed or was
    /// cancelled): views listing its content must reload.
    ContentChanged(String),
}

pub struct Job {
    pub id: JobId,
    pub request: JobRequest,
    pub state: JobState,
    pub live: LiveProgress,
    pub finished_at: Option<Instant>,
    run: JobFn,
    on_success: DoneFn,
    cell: Arc<ProgressCell>,
    cancel: CancellationToken,
    task: Option<Task<()>>,
}

impl Job {
    pub fn is_active(&self) -> bool {
        matches!(self.state, JobState::Queued | JobState::Running { .. } | JobState::Retrying { .. } | JobState::Paused)
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, JobState::Running { .. } | JobState::Retrying { .. })
    }

    /// Progress fraction when known.
    pub fn fraction(&self) -> Option<f32> {
        match &self.state {
            JobState::Running { progress, .. } => progress.fraction,
            JobState::Succeeded => Some(1.),
            _ => None,
        }
    }
}

pub struct JobManager {
    jobs: Vec<Job>,
    next_id: u64,
    max_parallel: usize,
    locks: HashSet<String>,
    ticker: Option<Task<()>>,
}

impl JobManager {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self { jobs: Vec::new(), next_id: 1, max_parallel: MAX_PARALLEL, locks: HashSet::new(), ticker: None }
    }

    /// All jobs, newest first.
    pub fn jobs(&self) -> impl Iterator<Item = &Job> {
        self.jobs.iter().rev()
    }

    pub fn get(&self, id: JobId) -> Option<&Job> {
        self.jobs.iter().find(|j| j.id == id)
    }

    pub fn active_count(&self) -> usize {
        self.jobs.iter().filter(|j| j.is_active()).count()
    }

    /// The active job of an instance (most recent), if any.
    pub fn active_for(&self, instance: &str) -> Option<&Job> {
        self.jobs.iter().rev().find(|j| j.is_active() && j.request.instance.as_deref() == Some(instance))
    }

    /// The active job that installs, creates or updates an instance (not launches or background
    /// refreshes): the instance shows "Installing x%" and cannot be played meanwhile.
    pub fn installing_for(&self, instance: &str) -> Option<&Job> {
        self.jobs.iter().rev().find(|j| {
            j.is_active() && j.request.instance.as_deref() == Some(instance) && is_install_kind(j.request.kind)
        })
    }

    /// `true` while an exclusive job holds the instance.
    pub fn is_locked(&self, instance: &str) -> bool {
        self.locks.contains(instance)
    }

    /// Queues a job. It starts as soon as a slot and the instance lock are free.
    pub fn submit<T, F, Fut>(
        &mut self,
        request: JobRequest,
        run: F,
        on_success: impl Fn(T, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> JobId
    where
        T: Send + 'static,
        F: Fn(JobCtx) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<T, UserFacingError>> + Send + 'static,
    {
        let run: JobFn = Arc::new(move |ctx| {
            let fut = run(ctx);
            Box::pin(async move { fut.await.map(|t| Box::new(t) as Erased) })
        });
        let on_success: DoneFn = Rc::new(move |any: Erased, cx: &mut App| {
            if let Ok(t) = any.downcast::<T>() {
                on_success(*t, cx);
            }
        });
        let id = JobId(self.next_id);
        self.next_id += 1;
        self.jobs.push(Job {
            id,
            request,
            state: JobState::Queued,
            live: LiveProgress::default(),
            finished_at: None,
            run,
            on_success,
            cell: Arc::new(ProgressCell::default()),
            cancel: CancellationToken::new(),
            task: None,
        });
        self.schedule(cx);
        cx.notify();
        id
    }

    /// Cancels a queued or running job (the tokio task is aborted).
    pub fn cancel(&mut self, id: JobId, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) else { return };
        if !job.is_active() {
            return;
        }
        job.cancel.cancel();
        job.task = None;
        job.state = JobState::Cancelled;
        job.finished_at = Some(Instant::now());
        if job.request.exclusive
            && let Some(i) = &job.request.instance
        {
            self.locks.remove(i);
        }
        // A cancelled install may already have written some files.
        let changed = (job.request.exclusive && is_install_kind(job.request.kind))
            .then(|| job.request.instance.clone())
            .flatten();
        self.schedule(cx);
        cx.notify();
        if let Some(id) = changed {
            cx.emit(JobEvent::ContentChanged(id));
        }
    }

    /// Re-queues a failed or cancelled job with the same body.
    pub fn retry(&mut self, id: JobId, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) else { return };
        if job.is_active() || matches!(job.state, JobState::Succeeded) {
            return;
        }
        job.state = JobState::Queued;
        job.finished_at = None;
        job.live = LiveProgress::default();
        job.cell = Arc::new(ProgressCell::default());
        job.cancel = CancellationToken::new();
        self.schedule(cx);
        cx.notify();
    }

    /// Removes a finished job from the panel.
    pub fn dismiss(&mut self, id: JobId, cx: &mut Context<Self>) {
        self.jobs.retain(|j| j.id != id || j.is_active());
        cx.notify();
    }

    /// Removes every finished job.
    pub fn clear_finished(&mut self, cx: &mut Context<Self>) {
        self.jobs.retain(Job::is_active);
        cx.notify();
    }

    fn can_start(&self, job: &Job, running: usize) -> bool {
        if running >= self.max_parallel && job.request.class != ResourceClass::Launch {
            return false;
        }
        match (&job.request.instance, job.request.exclusive) {
            (Some(i), true) => !self.locks.contains(i),
            _ => true,
        }
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        loop {
            let running = self.jobs.iter().filter(|j| j.is_running()).count();
            let Some(idx) = (0..self.jobs.len())
                .find(|&i| matches!(self.jobs[i].state, JobState::Queued) && self.can_start(&self.jobs[i], running))
            else {
                break;
            };
            self.start(idx, cx);
        }
        self.ensure_ticker(cx);
    }

    fn start(&mut self, idx: usize, cx: &mut Context<Self>) {
        let job = &mut self.jobs[idx];
        if job.request.exclusive
            && let Some(i) = &job.request.instance
        {
            self.locks.insert(i.clone());
        }
        job.state = JobState::Running { stage: Stage::Custom(String::new()), progress: empty_progress() };
        let ctx = JobCtx { cancel: job.cancel.clone(), cell: job.cell.clone() };
        let fut = (job.run)(ctx);
        let id = job.id;
        let tokio_task = crate::rt::spawn(cx, fut);
        job.task = Some(cx.spawn(async move |this, cx| {
            let result = match tokio_task.await {
                Ok(r) => r,
                Err(e) => Err(internal_error(e)),
            };
            let _ = this.update(cx, |m, cx| m.finish(id, result, cx));
        }));
    }

    fn finish(&mut self, id: JobId, result: Result<Erased, UserFacingError>, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) else { return };
        if !job.is_active() {
            return; // cancelled meanwhile
        }
        if let Some(p) = job.cell.take() {
            // Bound right before finishing: record it (the lock is released just below).
            let _ = bind(&mut job.request, p.instance.as_deref());
            job.live = p;
        }
        job.task = None;
        job.finished_at = Some(Instant::now());
        if job.request.exclusive
            && let Some(i) = &job.request.instance
        {
            self.locks.remove(i);
        }
        let mut done: Option<(DoneFn, Erased)> = None;
        match result {
            Ok(value) => {
                job.state = JobState::Succeeded;
                done = Some((job.on_success.clone(), value));
            }
            Err(error) if job.cancel.is_cancelled() => {
                tracing::debug!("job {:?} cancelled: {}", job.id, error.technical);
                job.state = JobState::Cancelled;
            }
            Err(error) => {
                tracing::warn!("job {:?} failed: {}", job.id, error.technical);
                let retryable = error.actions.contains(&hermes_core::jobs::ErrorAction::Retry);
                job.state = JobState::Failed { error, retryable };
            }
        }
        let changed = (job.request.exclusive && is_install_kind(job.request.kind))
            .then(|| job.request.instance.clone())
            .flatten();
        self.prune();
        self.schedule(cx);
        cx.notify();
        if let Some(id) = changed {
            cx.emit(JobEvent::ContentChanged(id));
        }
        if let Some((f, value)) = done {
            cx.defer(move |cx| f(value, cx));
        }
    }

    fn prune(&mut self) {
        let finished = self.jobs.iter().filter(|j| !j.is_active()).count();
        if finished > MAX_FINISHED {
            let mut to_drop = finished - MAX_FINISHED;
            self.jobs.retain(|j| {
                if to_drop > 0 && !j.is_active() {
                    to_drop -= 1;
                    false
                } else {
                    true
                }
            });
        }
    }

    /// Pulls progress from running jobs; returns `true` when something changed, plus the
    /// instances bound since the previous pull.
    fn pull(&mut self) -> (bool, Vec<String>) {
        let mut changed = false;
        let mut bound = Vec::new();
        for job in self.jobs.iter_mut().filter(|j| j.is_running()) {
            if let Some(p) = job.cell.take() {
                job.state = JobState::Running {
                    stage: p.stage.clone().unwrap_or(Stage::Custom(String::new())),
                    progress: p.progress.clone(),
                };
                if let Some(id) = bind(&mut job.request, p.instance.as_deref()) {
                    // The instance did not exist before this job: nobody else holds its lock.
                    self.locks.insert(id.clone());
                    bound.push(id);
                }
                job.live = p;
                changed = true;
            }
        }
        (changed, bound)
    }

    fn ensure_ticker(&mut self, cx: &mut Context<Self>) {
        let running = self.jobs.iter().any(Job::is_running);
        if !running {
            self.ticker = None;
            return;
        }
        if self.ticker.is_some() {
            return;
        }
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let keep = this
                    .update(cx, |m, cx| {
                        let (changed, bound) = m.pull();
                        if changed {
                            cx.notify();
                        }
                        for id in bound {
                            cx.emit(JobEvent::InstanceBound(id));
                        }
                        m.jobs.iter().any(Job::is_running)
                    })
                    .unwrap_or(false);
                if !keep {
                    let _ = this.update(cx, |m, _| m.ticker = None);
                    break;
                }
            }
        }));
    }
}

impl gpui_kit::EventEmitter<JobEvent> for JobManager {}

/// Job kinds that install, create or update an instance.
pub fn is_install_kind(kind: JobKind) -> bool {
    matches!(kind, JobKind::InstallInstance | JobKind::ImportPack | JobKind::UpdateContent)
}

/// Applies an instance bound by the job body to its request (only when it had none). Returns the
/// newly bound id; the job then holds the instance lock like an exclusive job.
fn bind(request: &mut JobRequest, bound: Option<&str>) -> Option<String> {
    let id = bound.filter(|id| !id.is_empty())?;
    if request.instance.is_some() {
        return None;
    }
    request.instance = Some(id.to_owned());
    request.exclusive = true;
    Some(id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_an_instance_takes_it_once() {
        let mut r = JobRequest::new(JobKind::ImportPack, Message::new("x"));
        assert_eq!(bind(&mut r, None), None);
        assert_eq!(bind(&mut r, Some("")), None);
        assert_eq!(bind(&mut r, Some("atm10")).as_deref(), Some("atm10"));
        assert_eq!(r.instance.as_deref(), Some("atm10"));
        assert!(r.exclusive, "a bound job holds the instance lock");
        assert_eq!(bind(&mut r, Some("other")), None, "an instance is bound only once");
        assert_eq!(r.instance.as_deref(), Some("atm10"));
    }

    #[test]
    fn bind_instance_reaches_the_live_progress() {
        let ctx = JobCtx::detached();
        ctx.bind_instance("atm10");
        assert_eq!(ctx.cell.take().and_then(|p| p.instance).as_deref(), Some("atm10"));
    }

    #[test]
    fn install_kinds() {
        assert!(is_install_kind(JobKind::ImportPack));
        assert!(is_install_kind(JobKind::InstallInstance));
        assert!(is_install_kind(JobKind::UpdateContent));
        assert!(!is_install_kind(JobKind::Launch));
        assert!(!is_install_kind(JobKind::Refresh));
    }

    #[test]
    fn sink_computes_fraction_and_marks_dirty() {
        let cell = Arc::new(ProgressCell::default());
        let sink = CellSink(cell.clone());
        sink.stage(Stage::DownloadingLibraries);
        sink.bytes(50, Some(200));
        let p = cell.take().expect("dirty");
        assert_eq!(p.progress.fraction, Some(0.25));
        assert_eq!(p.stage, Some(Stage::DownloadingLibraries));
        assert!(cell.take().is_none(), "taking clears the dirty flag");
        sink.items(3, 4);
        assert_eq!(cell.take().unwrap().progress.fraction, Some(0.25), "bytes win over items");
    }

    #[test]
    fn request_builder_sets_lock() {
        let r = JobRequest::new(JobKind::UpdateContent, Message::new("x")).instance("abc");
        assert!(r.exclusive);
        assert_eq!(r.instance.as_deref(), Some("abc"));
        assert_eq!(JobRequest::new(JobKind::Launch, Message::new("x")).class, ResourceClass::Launch);
    }
}
