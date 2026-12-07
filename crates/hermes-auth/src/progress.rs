//! Login steps shown by the UI (Browser → Xbox Live → Minecraft → Profile).

use hermes_core::{Localize, Message};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LoginStep {
    /// Waiting for the user in the browser / on another device; also the MSA refresh.
    Browser,
    /// Xbox Live + XSTS.
    XboxLive,
    /// `login_with_xbox` + game ownership check.
    Minecraft,
    /// Reading the Java profile (name, UUID, skins).
    Profile,
    Done,
}

impl Localize for LoginStep {
    fn message(&self) -> Message {
        Message::new(match self {
            Self::Browser => "auth-step-browser",
            Self::XboxLive => "auth-step-xbox-live",
            Self::Minecraft => "auth-step-minecraft",
            Self::Profile => "auth-step-profile",
            Self::Done => "auth-step-done",
        })
    }
}

/// Receives login steps. Implemented for closures and tokio channels.
pub trait LoginProgress: Send + Sync {
    fn step(&self, step: LoginStep);
}

impl<F: Fn(LoginStep) + Send + Sync> LoginProgress for F {
    fn step(&self, step: LoginStep) {
        self(step)
    }
}

impl LoginProgress for tokio::sync::mpsc::UnboundedSender<LoginStep> {
    fn step(&self, step: LoginStep) {
        let _ = self.send(step);
    }
}

impl LoginProgress for tokio::sync::watch::Sender<LoginStep> {
    fn step(&self, step: LoginStep) {
        self.send_replace(step);
    }
}

/// Discards progress.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoProgress;

impl LoginProgress for NoProgress {
    fn step(&self, _: LoginStep) {}
}
