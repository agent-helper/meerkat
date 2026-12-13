use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

/// Opens `url` in the app registered for its scheme, as `start` would.
pub fn open_url(url: &str) -> Result<(), String> {
    let (verb, file) = (wide("open"), wide(url));
    // SAFETY: NUL-terminated strings; no parent window, parameters or directory.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Above 32 is success; below, an error code.
    if result as isize > 32 {
        Ok(())
    } else {
        Err(format!("Cannot open {url} (error {})", result as isize))
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
