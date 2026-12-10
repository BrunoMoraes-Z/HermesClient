//! Links and folders the sandboxed game asks to open (docs/02-sandbox.md §5.2).
//!
//! The game cannot start the browser or Explorer itself (the sandbox blocks child processes).
//! `hermes_launch::broker` receives its requests and validates them. Here, links are opened
//! only after the user says yes in a native dialog. The dialog stays above the game and
//! belongs to Hermes, which the game cannot click into. Folders inside the instance are shown
//! without asking: they are only displayed, never run.
//!
//! A [`LinkGate`] per session ignores requests while a question is open and beyond
//! [`MAX_PER_MINUTE`], so a misbehaving mod cannot flood the user with dialogs.

use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

use hermes_launch::GameRequest;

use crate::i18n::I18n;

/// Requests accepted per session and minute (links and folders together).
pub const MAX_PER_MINUTE: usize = 3;
const WINDOW: Duration = Duration::from_secs(60);
/// Longest link shown in the dialog (the host is always shown in full).
const SHOWN_URL_LEN: usize = 300;

/// Rate limit and "one question at a time" for one game session.
#[derive(Debug, Default)]
pub struct LinkGate {
    recent: VecDeque<Instant>,
    asking: bool,
}

impl LinkGate {
    /// Whether to act on a request arriving at `now`. `ask`: it needs the user's answer;
    /// call [`LinkGate::answered`] once it arrives.
    pub fn admit(&mut self, now: Instant, ask: bool) -> bool {
        while self.recent.front().is_some_and(|t| now.duration_since(*t) >= WINDOW) {
            self.recent.pop_front();
        }
        if (ask && self.asking) || self.recent.len() >= MAX_PER_MINUTE {
            return false;
        }
        self.recent.push_back(now);
        self.asking |= ask;
        true
    }

    pub fn answered(&mut self) {
        self.asking = false;
    }
}

/// What a log line quotes for a request.
pub fn target_label(request: &GameRequest) -> String {
    match request {
        GameRequest::OpenUrl { url, .. } => url.clone(),
        GameRequest::ShowPath(path) => path.to_string_lossy().into_owned(),
    }
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut s: String = text.chars().take(max).collect();
    s.push('…');
    s
}

/// Title and text of the confirmation for a link.
pub fn prompt(i18n: &I18n, instance: &str, host: &str, url: &str) -> (String, String) {
    let title = i18n.t("game-link-title");
    let lead = i18n.t_args("game-link-prompt", crate::args![("instance", instance)]);
    let warning = i18n.t("game-link-warning");
    (title, format!("{lead}\n\n{host}\n\n{}\n\n{warning}", shorten(url, SHOWN_URL_LEN)))
}

/// Asks yes/no in a native dialog, off the UI thread. Resolves to `true` for "Yes"; "No" is the
/// default button.
pub fn confirm(title: String, text: String) -> futures::channel::oneshot::Receiver<bool> {
    let (tx, rx) = futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(ask_native(&title, &text));
    });
    rx
}

#[cfg(windows)]
fn ask_native(title: &str, text: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW,
    };
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (title, text) = (wide(title), wide(text));
    // Topmost: the game is often fullscreen (GLFW makes those windows topmost too, and the
    // newest topmost window is drawn above).
    let flags = MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TOPMOST | MB_SETFOREGROUND;
    // SAFETY: both strings are NUL-terminated UTF-16 buffers that outlive the call; no owner window.
    let answer = unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), flags) };
    answer == IDYES
}

#[cfg(not(windows))]
fn ask_native(title: &str, text: &str) -> bool {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title(title)
        .set_description(text)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}

/// Shows a folder (its contents) or a file (selected in its folder) without opening it.
pub fn show_path(path: &Path, cx: &mut gpui_kit::App) {
    #[cfg(windows)]
    if path.is_dir() {
        let path = path.to_path_buf();
        std::thread::spawn(move || explore(&path));
        return;
    }
    cx.reveal_path(path);
}

/// Opens a folder in Explorer with the `explore` verb, which only folders have. If the game
/// swapped the folder for a program after the check, nothing runs.
#[cfg(windows)]
fn explore(path: &Path) {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx};
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let file: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "explore".encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: plain Win32 calls with NUL-terminated buffers that outlive them, on a thread of
    // our own (COM is initialized for it as `ShellExecuteW` requires).
    let code = unsafe {
        CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if code <= 32 {
        tracing::warn!(path = %path.display(), code, "could not open the folder the game asked for");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_question_at_a_time_and_a_few_per_minute() {
        let t0 = Instant::now();
        let mut gate = LinkGate::default();
        assert!(gate.admit(t0, true));
        // A second link while the first question is open is ignored; folders still work.
        assert!(!gate.admit(t0, true));
        assert!(gate.admit(t0, false));
        gate.answered();
        assert!(gate.admit(t0 + Duration::from_secs(1), true));
        gate.answered();
        // Limit reached for this minute.
        assert!(!gate.admit(t0 + Duration::from_secs(2), false));
        assert!(!gate.admit(t0 + Duration::from_secs(59), true));
        assert!(gate.admit(t0 + Duration::from_secs(60), true));
    }

    #[test]
    fn the_prompt_shows_the_host_and_a_short_link() {
        let i18n = I18n::new(hermes_core::Locale::EnUs);
        let url = format!("https://example.com/{}", "a".repeat(1000));
        let (title, text) = prompt(&i18n, "My Pack", "example.com", &url);
        assert!(!title.is_empty() && !title.starts_with("game-link"));
        assert!(text.contains("My Pack"));
        assert!(text.contains("\n\nexample.com\n\n"));
        assert!(text.len() < 700, "{}", text.len());
        assert!(!text.contains("game-link"), "{text}");
    }
}
