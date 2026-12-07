//! Transient notifications shown at the bottom of the window (with an optional action such as
//! "Undo"). Errors from model mutations land here.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{App, Context, Task};
use hermes_core::Message;
use hermes_core::jobs::UserFacingError;

/// How long a toast stays visible (the undo window, design system §1.4).
pub const TOAST_TTL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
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
    pub action: Option<ToastAction>,
    pub expires: Instant,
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

    pub fn push(&mut self, kind: ToastKind, message: Message, action: Option<ToastAction>, cx: &mut Context<Self>) -> u64 {
        let id = self.next;
        self.next += 1;
        self.items.push(Toast { id, kind, message, detail: None, action, expires: Instant::now() + TOAST_TTL });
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
        let id = self.push(ToastKind::Error, err.message.clone(), None, cx);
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
