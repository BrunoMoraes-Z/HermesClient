//! The Windows side: package detection, the game process and opening URIs. Other systems get
//! stubs that report the edition as unsupported.

use std::path::PathBuf;

/// The installed game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// Package version, e.g. `1.26.7101.0`.
    pub package_version: String,
    /// What the player knows it as, e.g. `26.71`.
    pub version: String,
    pub install_dir: PathBuf,
}

/// Bedrock Edition can run on this system.
pub fn is_supported() -> bool {
    cfg!(windows)
}

#[cfg(windows)]
pub use windows_impl::{detect, find_game, has_window, open_uri, request_close, wait_exit};

#[cfg(not(windows))]
mod other {
    use super::Install;
    use crate::error::{BedrockError, Result};

    pub fn detect() -> Option<Install> {
        None
    }

    pub fn find_game() -> Option<u32> {
        None
    }

    pub fn open_uri(_uri: &str) -> Result<()> {
        Err(BedrockError::Unsupported)
    }

    pub fn request_close(_pid: u32) {}

    pub fn has_window(_pid: u32) -> bool {
        false
    }

    pub fn wait_exit(_pid: u32) -> Option<i32> {
        None
    }
}

#[cfg(not(windows))]
pub use other::{detect, find_game, has_window, open_uri, request_close, wait_exit};

#[cfg(windows)]
mod windows_impl {
    use std::path::PathBuf;

    use windows::Management::Deployment::PackageManager;
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        WaitForSingleObject,
    };
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SW_SHOWNORMAL, WM_CLOSE,
    };
    use windows::core::{BOOL, HSTRING, PCWSTR, w};

    use super::Install;
    use crate::error::{BedrockError, Result};
    use crate::link::PACKAGE_FAMILY;

    /// Image name of the game process (`GameLaunchHelper.exe` starts it).
    const GAME_EXE: &str = "Minecraft.Windows.exe";

    /// The package of the current user, if installed. Blocking.
    pub fn detect() -> Option<Install> {
        let manager = PackageManager::new().ok()?;
        let packages = manager
            .FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &HSTRING::from(PACKAGE_FAMILY))
            .ok()?;
        let package = packages.into_iter().next()?;
        let v = package.Id().ok()?.Version().ok()?;
        let package_version = format!("{}.{}.{}.{}", v.Major, v.Minor, v.Build, v.Revision);
        let install_dir = PathBuf::from(package.InstalledPath().ok()?.to_os_string());
        Some(Install { version: crate::version::display_version(&package_version), package_version, install_dir })
    }

    /// PID of a running game.
    pub fn find_game() -> Option<u32> {
        // SAFETY: the snapshot handle is closed below; `entry` has its size set as required.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
            let mut entry =
                PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut found = None;
            let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
            while more {
                let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
                if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(GAME_EXE) {
                    found = Some(entry.th32ProcessID);
                    break;
                }
                more = Process32NextW(snapshot, &mut entry).is_ok();
            }
            let _ = CloseHandle(snapshot);
            found
        }
    }

    /// Opens a URI with its registered handler (no command interpreter involved).
    pub fn open_uri(uri: &str) -> Result<()> {
        let target = HSTRING::from(uri);
        // SAFETY: all strings are NUL-terminated and outlive the call.
        let result = unsafe { ShellExecuteW(None, w!("open"), &target, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
        // Values up to 32 are error codes.
        let code = result.0 as isize;
        if code > 32 {
            Ok(())
        } else {
            Err(BedrockError::Open { uri: uri.to_owned(), reason: format!("ShellExecute error {code}") })
        }
    }

    unsafe extern "system" fn close_window(window: HWND, pid: LPARAM) -> BOOL {
        // SAFETY: called by `EnumWindows` with a valid window handle.
        unsafe {
            let mut owner = 0u32;
            GetWindowThreadProcessId(window, Some(&mut owner));
            if owner == pid.0 as u32 && IsWindowVisible(window).as_bool() {
                let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        true.into()
    }

    struct Search {
        pid: u32,
        found: bool,
    }

    unsafe extern "system" fn find_window(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` is the `Search` borrowed by `has_window` for the whole enumeration.
        unsafe {
            let search = &mut *(search.0 as *mut Search);
            let mut owner = 0u32;
            GetWindowThreadProcessId(window, Some(&mut owner));
            if owner == search.pid && IsWindowVisible(window).as_bool() {
                search.found = true;
                return false.into();
            }
        }
        true.into()
    }

    /// The process shows a window (minimized counts).
    pub fn has_window(pid: u32) -> bool {
        let mut search = Search { pid, found: false };
        // SAFETY: the pointer is only used by the callback during this call. Stopping early makes
        // `EnumWindows` report an error, which is expected.
        unsafe {
            let _ = EnumWindows(Some(find_window), LPARAM(std::ptr::from_mut(&mut search) as isize));
        }
        search.found
    }

    /// Asks the game to close its windows, as the close button would (the world gets saved). It
    /// is never killed.
    pub fn request_close(pid: u32) {
        // SAFETY: the callback only reads the PID passed in `lparam`.
        unsafe {
            let _ = EnumWindows(Some(close_window), LPARAM(pid as isize));
        }
    }

    /// Blocks until the process ends; returns its exit code when Windows gives one.
    pub fn wait_exit(pid: u32) -> Option<i32> {
        // SAFETY: the handle is closed before returning.
        unsafe {
            let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
            let Ok(process) = OpenProcess(access, false, pid) else {
                // No handle: watch the process list instead.
                while find_game() == Some(pid) {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                }
                return None;
            };
            WaitForSingleObject(process, INFINITE);
            let mut code = 0u32;
            let ok = GetExitCodeProcess(process, &mut code).is_ok();
            let _ = CloseHandle(process);
            ok.then_some(code as i32)
        }
    }
}
