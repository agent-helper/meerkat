//! Taskbar colors follow Windows mode, independently of app mode.
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, WAIT_OBJECT_0},
    System::{
        Registry::{
            HKEY_CURRENT_USER, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, RRF_RT_REG_DWORD,
            RegCloseKey, RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW,
        },
        Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects},
    },
    UI::{
        HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi},
        WindowsAndMessaging::SM_CXSMICON,
    },
};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn taskbar_is_dark() -> bool {
    let mut light = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: Names are NUL terminated and the output buffer holds one DWORD.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(KEY).as_ptr(),
            wide("SystemUsesLightTheme").as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut light as *mut u32).cast(),
            &mut size,
        )
    };
    // Prefer white on the default dark taskbar when the setting is unavailable.
    result != ERROR_SUCCESS || light == 0
}

/// Notification area icons use the small icon size at the system DPI.
pub fn small_icon_size() -> u32 {
    // SAFETY: Neither call takes pointers.
    let side = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) };
    u32::try_from(side)
        .ok()
        .filter(|&side| side > 0)
        .unwrap_or(16)
}

/// Registry events wake the UI only when personalization changes. The UI thread
/// owns and updates the tray; this worker never touches native tray objects.
pub struct ThemeWatch {
    stop: HANDLE,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl ThemeWatch {
    pub fn new(changed_callback: impl Fn() + Send + 'static) -> Option<Self> {
        // SAFETY: Unnamed manual-reset event with default security.
        let stop = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if stop.is_null() {
            log::warn!("Cannot create taskbar theme stop event");
            return None;
        }
        // Pass the handle value; ownership stays here until the worker joins.
        let stop_value = stop as usize;
        let worker = std::thread::spawn(move || {
            let mut key = std::ptr::null_mut();
            // SAFETY: Valid output handle and NUL-terminated key path.
            let result = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    wide(KEY).as_ptr(),
                    0,
                    KEY_NOTIFY,
                    &mut key,
                )
            };
            if result != ERROR_SUCCESS {
                log::warn!("Cannot watch taskbar theme: {result}");
                return;
            }
            // SAFETY: Unnamed auto-reset event, owned by this worker.
            let changed = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
            if !changed.is_null() {
                loop {
                    // SAFETY: Both handles stay open throughout the wait.
                    let result = unsafe {
                        RegNotifyChangeKeyValue(key, 0, REG_NOTIFY_CHANGE_LAST_SET, changed, 1)
                    };
                    if result != ERROR_SUCCESS {
                        log::warn!("Taskbar theme watch failed: {result}");
                        break;
                    }
                    // Read after arming to cover changes during startup/rearming.
                    changed_callback();
                    let handles = [stop_value as HANDLE, changed];
                    // SAFETY: Two valid event handles; no timeout or polling.
                    if unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) }
                        != WAIT_OBJECT_0 + 1
                    {
                        break;
                    }
                }
                // SAFETY: Worker owns this event and has stopped waiting on it.
                unsafe { CloseHandle(changed) };
            }
            // SAFETY: Worker owns this registry handle.
            unsafe { RegCloseKey(key) };
        });
        Some(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for ThemeWatch {
    fn drop(&mut self) {
        // SAFETY: Handle stays valid until the worker stops using it.
        unsafe { SetEvent(self.stop) };
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // SAFETY: The worker has joined and no longer uses this event.
        unsafe { CloseHandle(self.stop) };
    }
}
