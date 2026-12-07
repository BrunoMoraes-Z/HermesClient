use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

/// Stage of a job, shown in the tasks panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    ResolvingVersion,
    DownloadingLibraries,
    DownloadingAssets,
    DownloadingClient,
    InstallingLoader,
    InstallingJava,
    ExtractingNatives,
    VerifyingFiles,
    ScanningContent,
    DownloadingContent,
    Launching,
    Custom(String),
}

/// Receives progress from long-running operations. Implemented by the UI (`hermes-app`) and tests.
/// Must be cheap: implementations throttle on their own.
pub trait ProgressSink: Send + Sync + 'static {
    fn stage(&self, stage: Stage);
    fn bytes(&self, done: u64, total: Option<u64>);
    fn items(&self, done: u32, total: u32);
    fn log(&self, level: LogLevel, msg: &str);
}

/// Sink that discards everything (tests, silent operations).
#[derive(Debug, Default, Clone, Copy)]
pub struct NullProgress;

impl ProgressSink for NullProgress {
    fn stage(&self, _: Stage) {}
    fn bytes(&self, _: u64, _: Option<u64>) {}
    fn items(&self, _: u32, _: u32) {}
    fn log(&self, _: LogLevel, _: &str) {}
}
