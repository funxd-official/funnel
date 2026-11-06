//! One Funnel per data folder on Windows. A second launch (a double click
//! too many) kept its own copy of the collections, and each window's
//! autosave undid the other's edits. macOS already opens the running app
//! instead, so there this does nothing.

use std::path::Path;

/// Held for as long as the app runs.
pub struct Guard {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}

/// `None`: Funnel already runs on this data folder. Its window was brought
/// to the front, and this launch should end.
#[cfg(not(windows))]
pub fn claim(_data_dir: &Path) -> Option<Guard> {
    Some(Guard {})
}

#[cfg(windows)]
pub fn claim(data_dir: &Path) -> Option<Guard> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let name: Vec<u16> = mutex_name(data_dir).encode_utf16().chain([0]).collect();
    // SAFETY: a plain Win32 call with a null-terminated name.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        // Can't tell; better a second window than none.
        return Some(Guard { handle });
    }
    // SAFETY: right after the call it describes.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // SAFETY: our handle; the other process keeps its own.
        unsafe { CloseHandle(handle) };
        bring_to_front(data_dir);
        return None;
    }
    let _ = std::fs::create_dir_all(data_dir);
    let _ = std::fs::write(data_dir.join("instance.pid"), std::process::id().to_string());
    Some(Guard { handle })
}

#[cfg(windows)]
impl Drop for Guard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: closed once. Windows also releases it if the app dies.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.handle) };
        }
    }
}

/// Per data folder, so Funnels with their own folder (FUNNEL_HOME) can run
/// side by side. `Local\`: per signed-in user.
#[cfg(windows)]
fn mutex_name(data_dir: &Path) -> String {
    let key = data_dir.to_string_lossy().replace('/', "\\").to_lowercase();
    let key = key.trim_end_matches('\\');
    // FNV-1a: the same number from every build, unlike the std hasher.
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("Local\\Funnel-{hash:016x}")
}

/// Show the running Funnel's window (restored if minimized).
#[cfg(windows)]
fn bring_to_front(data_dir: &Path) {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
        ShowWindow, SW_RESTORE,
    };

    let Some(pid) = std::fs::read_to_string(data_dir.join("instance.pid"))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
    else {
        return;
    };
    struct Search {
        pid: u32,
        found: HWND,
    }
    // The app's own window, not the small helper windows a GUI process has.
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `Search` below, alive for the whole enumeration.
        let search = unsafe { &mut *(data as *mut Search) };
        let mut owner = 0u32;
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: plain queries on a window handle Windows gave us.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut owner);
            if owner == search.pid && IsWindowVisible(hwnd) != 0 && GetWindowRect(hwnd, &mut r) != 0 {
                // A minimized window keeps a tiny rect; it's still the one.
                if r.right - r.left > 200 || IsIconic(hwnd) != 0 {
                    search.found = hwnd;
                    return 0;
                }
            }
        }
        1
    }
    let mut search = Search {
        pid,
        found: std::ptr::null_mut(),
    };
    // SAFETY: `visit` only reads and writes `search` while EnumWindows runs.
    unsafe {
        EnumWindows(Some(visit), &mut search as *mut Search as LPARAM);
        if !search.found.is_null() {
            if IsIconic(search.found) != 0 {
                ShowWindow(search.found, SW_RESTORE);
            }
            // Allowed: this launch is the app the user just started.
            SetForegroundWindow(search.found);
        }
    }
}
