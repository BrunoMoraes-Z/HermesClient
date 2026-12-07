//! Bridge between the tokio runtime and GPUI executors (`docs/01-architecture.md` §4).
//!
//! GPUI's executors do not provide a tokio reactor, while every domain crate (reqwest, tokio::fs,
//! processes) needs one. We own a multi-thread tokio runtime stored as a GPUI [`Global`] and expose
//! [`spawn`], which runs a future on tokio and hands back a [`gpui_kit::Task`]. Dropping that task
//! aborts the tokio task, so views that drop their pending work also cancel it.
//!
//! Own implementation of the idea behind Zed's `gpui_tokio` (which is not published on crates.io).

use std::future::Future;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};

use gpui_kit::{App, Global, Task};
use tokio::runtime::{Handle, Runtime};
use tokio::task::{JoinError, JoinHandle};

/// The tokio runtime shared by the whole app.
pub struct Tokio {
    runtime: Runtime,
}

impl Global for Tokio {}

impl Tokio {
    /// Builds the multi-thread runtime: `min(cpus, 8)` workers.
    pub fn build() -> std::io::Result<Self> {
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .thread_name("hermes-tokio")
            .enable_all()
            .build()?;
        Ok(Self { runtime })
    }

    /// Handle of the runtime (before it becomes a GPUI global).
    pub fn handle_ref(&self) -> &Handle {
        self.runtime.handle()
    }

    pub fn handle(cx: &App) -> Handle {
        cx.global::<Tokio>().runtime.handle().clone()
    }
}

/// Aborts the tokio task when dropped before completion.
struct AbortOnDrop<R> {
    handle: JoinHandle<R>,
}

impl<R> Future for AbortOnDrop<R> {
    type Output = Result<R, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.handle).poll(cx)
    }
}

impl<R> Drop for AbortOnDrop<R> {
    fn drop(&mut self) {
        // No-op when the task has already finished.
        self.handle.abort();
    }
}

/// Runs `fut` on the tokio runtime. Await the returned task from `cx.spawn`; dropping it aborts the work.
pub fn spawn<F, R>(cx: &App, fut: F) -> Task<Result<R, JoinError>>
where
    F: Future<Output = R> + Send + 'static,
    R: Send + 'static,
{
    let handle = Tokio::handle(cx).spawn(fut);
    cx.background_executor().spawn(AbortOnDrop { handle })
}

/// Runs blocking work (file I/O, hashing) on tokio's blocking pool.
pub fn spawn_blocking<F, R>(cx: &App, f: F) -> Task<Result<R, JoinError>>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let handle = Tokio::handle(cx).spawn_blocking(f);
    cx.background_executor().spawn(AbortOnDrop { handle })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn abort_on_drop_cancels_tokio_task() {
        let rt = Tokio::build().unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let f = finished.clone();
        let handle = rt.runtime.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            f.store(true, Ordering::SeqCst);
        });
        drop(AbortOnDrop { handle });
        std::thread::sleep(std::time::Duration::from_millis(400));
        assert!(!finished.load(Ordering::SeqCst));
    }

    #[test]
    fn completed_task_yields_value() {
        let rt = Tokio::build().unwrap();
        let handle = rt.runtime.spawn(async { 40 + 2 });
        let v = rt.runtime.block_on(AbortOnDrop { handle }).unwrap();
        assert_eq!(v, 42);
    }
}
