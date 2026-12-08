//! Transient notifications shown at the bottom of the window (with optional actions such as
//! "Undo"). Errors from model mutations land here; their [`ErrorAction`]s become buttons.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{App, Context, Task};
use hermes_core::Message;
use hermes_core::jobs::{ErrorAction, UserFacingError};

/// How long a toast stays visible (the undo window, design system §1.4).
pub const TOAST_TTL: Duration = Duration::from_secs(10);
/// Toasts with actions the user has to read first (launch guard, manual downloads) stay longer.
pub const ACTION_TOAST_TTL: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Clone)]
pub struct ToastAction {
    pub label: Message,
    pub run: Rc<dyn Fn(&mut App)>,
}

#[derive(Clone)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub message: Message,
    /// Technical detail of an error (copy button).
    pub detail: Option<String>,
    /// Buttons, in order (the first one is the primary action).
    pub actions: Vec<ToastAction>,
    pub expires: Instant,
}

/// Buttons for the actions of an error that make sense without more context (links and manual
/// downloads). Job-bound actions (retry, logs, folder) are rendered by the tasks panel.
pub fn error_toast_actions(err: &UserFacingError) -> Vec<ToastAction> {
    err.actions
        .iter()
        .filter_map(|a| match a {
            ErrorAction::ManualDownload { url, .. } => {
                crate::services::missing_files::open_url_action("error-action-download-manually", url.clone())
            }
            ErrorAction::OpenUrl(url) => {
                crate::services::missing_files::open_url_action("error-action-open-link", url.clone())
            }
            ErrorAction::Retry | ErrorAction::OpenLogs | ErrorAction::OpenFolder => None,
        })
        .take(2)
        .collect()
}

pub struct Toasts {
    pub items: Vec<Toast>,
    next: u64,
    sweeper: Option<Task<()>>,
}

impl Toasts {
    pub fn new() -> Self {
        Self { items: Vec::new(), next: 1, sweeper: None }
    }

    pub fn push(
        &mut self,
        kind: ToastKind,
        message: Message,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.push_actions(kind, message, action.into_iter().collect(), cx)
    }

    /// Toast with several buttons (e.g. "Show" + "Launch anyway").
    pub fn push_actions(
        &mut self,
        kind: ToastKind,
        message: Message,
        actions: Vec<ToastAction>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.next;
        self.next += 1;
        let ttl = if actions.len() > 1 { ACTION_TOAST_TTL } else { TOAST_TTL };
        self.items.push(Toast { id, kind, message, detail: None, actions, expires: Instant::now() + ttl });
        if self.items.len() > 4 {
            self.items.remove(0);
        }
        self.ensure_sweeper(cx);
        cx.notify();
        id
    }

    pub fn info(&mut self, message: Message, cx: &mut Context<Self>) -> u64 {
        self.push(ToastKind::Info, message, None, cx)
    }

    pub fn error(&mut self, err: &UserFacingError, cx: &mut Context<Self>) -> u64 {
        let id = self.push_actions(ToastKind::Error, err.message.clone(), error_toast_actions(err), cx);
        if let Some(t) = self.items.iter_mut().find(|t| t.id == id) {
            t.detail = Some(err.technical.clone());
        }
        id
    }

    pub fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        self.items.retain(|t| t.id != id);
        cx.notify();
    }

    fn ensure_sweeper(&mut self, cx: &mut Context<Self>) {
        if self.sweeper.is_some() {
            return;
        }
        self.sweeper = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let keep = this
                    .update(cx, |t, cx| {
                        let now = Instant::now();
                        let before = t.items.len();
                        t.items.retain(|x| x.expires > now);
                        if t.items.len() != before {
                            cx.notify();
                        }
                        !t.items.is_empty()
                    })
                    .unwrap_or(false);
                if !keep {
                    let _ = this.update(cx, |t, _| t.sweeper = None);
                    break;
                }
            }
        }));
    }
}

impl Default for Toasts {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_actions_become_link_buttons() {
        let err = UserFacingError {
            title: Message::new("t"),
            message: Message::new("m"),
            actions: vec![
                ErrorAction::Retry,
                ErrorAction::ManualDownload {
                    url: "https://www.curseforge.com/x/download/1".into(),
                    file_name: "x.jar".into(),
                },
                ErrorAction::OpenUrl("javascript:alert(1)".into()),
            ],
            technical: String::new(),
        };
        let actions = error_toast_actions(&err);
        assert_eq!(actions.len(), 1, "retry needs the job; non-https links are never opened");
        assert_eq!(actions[0].label.id, "error-action-download-manually");
    }
}
