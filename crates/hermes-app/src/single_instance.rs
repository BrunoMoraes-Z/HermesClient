//! Single instance per data root (Windows): starting `hermes.exe` again while a launcher process
//! for the same data root is alive (window open, hidden in the tray, or headless while a game
//! runs) brings that process's window to the front instead of starting a second launcher.
//!
//! Mechanism: a named auto-reset kernel event `Local\HermesClient.activate.<hash of data root>`.
//! The first process creates it and waits on it in a background thread; a later process finds it
//! already exists, signals it and exits. Kernel objects die with the last handle, so a crashed
//! launcher never blocks the next start. Different data roots (`HERMES_DATA_DIR`) are separate
//! launchers. Other platforms: no-op (every start is a new launcher).

use std::path::Path;

use futures::channel::mpsc::UnboundedReceiver;
use sha2::{Digest as _, Sha256};

/// Outcome of [`acquire`].
pub enum Instance {
    /// This is the first launcher for the data root: activation requests arrive on the receiver.
    Primary(UnboundedReceiver<()>),
    /// Another launcher owns the data root and was asked to show its window: exit.
    Secondary,
}

/// Kernel object name for a data root (case-insensitive on Windows paths).
pub fn event_name(root: &Path) -> String {
    let key = root.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let hash = hex::encode(&Sha256::digest(key.as_bytes())[..8]);
    format!("Local\\HermesClient.activate.{hash}")
}

#[cfg(windows)]
pub fn acquire(root: &Path) -> Instance {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

    let name: Vec<u16> = event_name(root).encode_utf16().chain(Some(0)).collect();
    // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call; null security
    // attributes = default.
    let event: HANDLE = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
    // SAFETY: reads the calling thread's last-error value set by `CreateEventW`.
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let (tx, rx) = futures::channel::mpsc::unbounded();
    if event.is_null() {
        tracing::warn!("single-instance event unavailable: {}", std::io::Error::last_os_error());
        return Instance::Primary(rx);
    }
    if existed {
        // SAFETY: `event` is a valid event handle we own. Letting any process take the foreground
        // lets the running launcher raise its window (we, the process the user just started, hold
        // the foreground right).
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
            SetEvent(event);
        }
        return Instance::Secondary;
    }
    // Handles are plain integers in windows-sys; move it to the waiter thread as such. The handle
    // stays open for the life of the process (that is what marks the launcher as running).
    let raw = event as usize;
    let spawned = std::thread::Builder::new().name("hermes-single-instance".into()).spawn(move || {
        loop {
            // SAFETY: the handle is never closed while the process lives.
            let r = unsafe { WaitForSingleObject(raw as HANDLE, INFINITE) };
            if r != 0 || tx.unbounded_send(()).is_err() {
                break;
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("single-instance listener not started: {e}");
    }
    Instance::Primary(rx)
}

#[cfg(not(windows))]
pub fn acquire(_root: &Path) -> Instance {
    Instance::Primary(futures::channel::mpsc::unbounded().1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_name_is_per_data_root_and_case_insensitive() {
        let a = event_name(Path::new(r"C:\Users\Me\AppData\Local\HermesClient"));
        assert_eq!(a, event_name(Path::new(r"c:\users\me\appdata\local\hermesclient\")));
        assert_eq!(a, event_name(Path::new("C:/Users/Me/AppData/Local/HermesClient")));
        assert_ne!(a, event_name(Path::new(r"D:\Hermes")));
        assert!(
            a.starts_with("Local\\HermesClient.activate.") && a.len() == "Local\\HermesClient.activate.".len() + 16
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_second_acquire_signals_the_first() {
        use futures::StreamExt as _;
        let dir = tempfile::tempdir().unwrap();
        let Instance::Primary(mut rx) = acquire(dir.path()) else { panic!("first acquire must be primary") };
        assert!(matches!(acquire(dir.path()), Instance::Secondary));
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), rx.next()).await;
        assert!(matches!(got, Ok(Some(()))), "the primary is asked to show its window");
    }
}
