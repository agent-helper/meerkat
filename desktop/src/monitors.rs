//! Queried on native window events, never from a polling timer.
use meerkat::positions::Monitor;

#[cfg(target_os = "macos")]
pub fn available() -> Vec<Monitor> {
    use objc2::{MainThreadMarker, msg_send};
    use objc2_app_kit::NSScreen;
    use objc2_foundation::NSString;
    let screens = NSScreen::screens(MainThreadMarker::new().expect("monitors on main thread"));
    let Some(primary) = screens.firstObject() else {
        return Vec::new();
    };
    let top = primary.frame().origin.y + primary.frame().size.height;
    screens
        .iter()
        .map(|screen| {
            let frame = screen.visibleFrame();
            let description = screen.deviceDescription();
            let key = NSString::from_str("NSScreenNumber");
            let number = description.objectForKey(&key);
            // NSScreenNumber is documented as an NSNumber containing CGDirectDisplayID.
            let id: u32 =
                number.map_or(0, |number| unsafe { msg_send![&*number, unsignedIntValue] });
            Monitor {
                id: format!("display-{id}"),
                origin: [
                    frame.origin.x as f32,
                    (top - frame.origin.y - frame.size.height) as f32,
                ],
                size: [frame.size.width as f32, frame.size.height as f32],
                scale: 1.,
            }
        })
        .collect()
}

#[cfg(target_os = "windows")]
pub fn available() -> Vec<Monitor> {
    use windows_sys::Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
        UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
    };
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> i32 {
        let monitors = unsafe { &mut *(data as *mut Vec<Monitor>) };
        let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) } != 0 {
            let rect = info.monitorInfo.rcWork;
            let mut x = 96;
            let mut y = 96;
            unsafe {
                GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
            }
            let length = info
                .szDevice
                .iter()
                .position(|v| *v == 0)
                .unwrap_or(info.szDevice.len());
            let item = Monitor {
                id: String::from_utf16_lossy(&info.szDevice[..length]),
                origin: [rect.left as f32, rect.top as f32],
                size: [
                    (rect.right - rect.left) as f32,
                    (rect.bottom - rect.top) as f32,
                ],
                scale: x.max(1) as f32 / 96.,
            };
            if info.monitorInfo.dwFlags & 1 != 0 {
                monitors.insert(0, item);
            } else {
                monitors.push(item);
            }
        }
        1
    }
    let mut monitors = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(collect),
            &mut monitors as *mut _ as LPARAM,
        );
    }
    monitors
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn available() -> Vec<Monitor> {
    Vec::new()
}
