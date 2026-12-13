//! Native desktop coordinates preserve monitor identity and per-monitor DPI.
use crate::pet::PetCrop;
use gpui_kit::{App, Window};
use meerkat::positions::{Monitor, WindowPosition};
use std::{cell::Cell, rc::Rc};

/// WindowOptions uses logical points; fit against the same monitor restoration selects.
pub(super) fn initial_main_size(
    saved_size: Option<[f32; 2]>,
    saved_position: Option<&WindowPosition>,
    monitors: &[Monitor],
) -> [f32; 2] {
    meerkat::positions::fit(
        saved_size.unwrap_or([1000., 680.]),
        saved_position,
        monitors,
    )
}

pub(super) fn main_is_maximized(window: &Window) -> bool {
    #[cfg(target_os = "macos")]
    if let Some(native) = crate::macos::gpui_native_view(window).and_then(|view| view.window()) {
        // AppKit's zoom frame can differ from the display's entire visible frame.
        return native.isZoomed() || window.is_maximized();
    }
    window.is_maximized()
}

pub(super) fn capture(window: &Window) -> Option<WindowPosition> {
    #[cfg(target_os = "macos")]
    return crate::macos::gpui_window_placement(window);
    #[cfg(target_os = "windows")]
    return capture_with_monitors(window, &crate::monitors::available());
}

pub(super) fn capture_pet(window: &Window, crop: PetCrop) -> Option<WindowPosition> {
    let mut placement = capture(window)?;
    placement.offset[0] -= crop.left;
    placement.offset[1] -= crop.top;
    Some(placement)
}

#[cfg(windows)]
pub(super) fn capture_with_monitors(
    window: &Window,
    monitors: &[Monitor],
) -> Option<WindowPosition> {
    let handle = native_handle(window)?;
    let mut rect = windows_sys::Win32::Foundation::RECT::default();
    // SAFETY: GPUI owns this live window and rect is a valid output buffer.
    if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(handle, &mut rect) } == 0
    {
        return None;
    }
    meerkat::positions::capture([rect.left as f32, rect.top as f32], monitors)
}

pub(super) fn restore(window: &Window, saved: &WindowPosition, cx: &App) {
    #[cfg(target_os = "macos")]
    crate::macos::restore_gpui_window_placement(window, saved, cx);
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::{
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
            },
        };
        let Some(handle) = native_handle(window) else {
            return;
        };
        let mut rect = windows_sys::Win32::Foundation::RECT::default();
        // SAFETY: The window handle and output rectangle are valid.
        if unsafe { GetWindowRect(handle, &mut rect) } == 0 {
            return;
        }
        let scale = unsafe { GetDpiForWindow(handle) }.max(96) as f32 / 96.;
        let size = [
            (rect.right - rect.left) as f32 / scale,
            (rect.bottom - rect.top) as f32 / scale,
        ];
        let Some([x, y]) = meerkat::positions::restore(saved, size, &crate::monitors::available())
        else {
            return;
        };
        let handle = handle as usize;
        // Native move notifications re-enter GPUI; release the App borrow first.
        cx.foreground_executor()
            .spawn(async move {
                // SAFETY: Execute on the UI thread and only move a still-live window.
                unsafe {
                    let handle = handle as windows_sys::Win32::Foundation::HWND;
                    if windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(handle) != 0 {
                        SetWindowPos(
                            handle,
                            std::ptr::null_mut(),
                            x.round() as i32,
                            y.round() as i32,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                        );
                    }
                }
            })
            .detach();
    }
}

pub(super) fn restore_pet(
    window: &Window,
    saved: &WindowPosition,
    native_crop: Rc<Cell<PetCrop>>,
    cx: &App,
) {
    #[cfg(target_os = "macos")]
    crate::macos::restore_gpui_pet_placement(window, saved, native_crop, cx);
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::{
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos},
        };
        let Some(handle) = native_handle(window) else {
            return;
        };
        let canvas = crate::assets::SIZE as f32;
        let Some([x, y]) =
            meerkat::positions::restore(saved, [canvas, canvas], &crate::monitors::available())
        else {
            return;
        };
        let handle = handle as usize;
        cx.foreground_executor()
            .spawn(async move {
                // SAFETY: Execute on the UI thread and only move a still-live window.
                unsafe {
                    let handle = handle as windows_sys::Win32::Foundation::HWND;
                    if windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(handle) != 0 {
                        let scale = GetDpiForWindow(handle).max(96) as f32 / 96.;
                        let crop = native_crop.get();
                        SetWindowPos(
                            handle,
                            std::ptr::null_mut(),
                            (x + crop.left * scale).round() as i32,
                            (y + crop.top * scale).round() as i32,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                        );
                    }
                }
            })
            .detach();
    }
}

pub(super) fn resize_pet(
    window: &Window,
    native_crop: Rc<Cell<PetCrop>>,
    target: PetCrop,
    cx: &App,
) {
    #[cfg(target_os = "macos")]
    crate::macos::resize_gpui_pet_window(window, native_crop, target, cx);
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::{
            Foundation::RECT,
            UI::{
                HiDpi::GetDpiForWindow,
                WindowsAndMessaging::{
                    GetWindowRect, IsWindow, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
                },
            },
        };
        let Some(handle) = native_handle(window) else {
            native_crop.set(target);
            return;
        };
        let handle = handle as usize;
        cx.foreground_executor()
            .spawn(async move {
                let old = native_crop.get();
                if old == target {
                    return;
                }
                let handle = handle as windows_sys::Win32::Foundation::HWND;
                // SAFETY: Execute on the UI thread and only resize a still-live window.
                unsafe {
                    if IsWindow(handle) == 0 {
                        return;
                    }
                    let mut rect = RECT::default();
                    if GetWindowRect(handle, &mut rect) == 0 {
                        return;
                    }
                    let scale = GetDpiForWindow(handle).max(96) as f32 / 96.;
                    let canvas_left = rect.left as f32 - old.left * scale;
                    let canvas_top = rect.top as f32 - old.top * scale;
                    native_crop.set(target);
                    SetWindowPos(
                        handle,
                        std::ptr::null_mut(),
                        (canvas_left + target.left * scale).round() as i32,
                        (canvas_top + target.top * scale).round() as i32,
                        (target.width * scale).round().max(1.) as i32,
                        (target.height * scale).round().max(1.) as i32,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                }
            })
            .detach();
    }
}

#[cfg(windows)]
pub(super) fn use_native_caption_drag(window: &Window) {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                DefWindowProcW, HTCAPTION, WM_NCDESTROY, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN,
            },
        },
    };

    unsafe extern "system" fn caption_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        _: usize,
    ) -> LRESULT {
        // GPUI otherwise forwards the caption press as a client MouseDown
        // before entering the native move loop, which can consume its release.
        unsafe {
            if matches!(message, WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK)
                && wparam == HTCAPTION as WPARAM
            {
                return DefWindowProcW(hwnd, message, wparam, lparam);
            }
            if message == WM_NCDESTROY {
                RemoveWindowSubclass(hwnd, Some(caption_proc), id);
            }
            DefSubclassProc(hwnd, message, wparam, lparam)
        }
    }

    if let Some(hwnd) = native_handle(window) {
        // SAFETY: Called on the owner thread with a live GPUI window.
        if unsafe { SetWindowSubclass(hwnd, Some(caption_proc), 0, 0) } == 0 {
            log::warn!("Could not install native caption drag handler");
        }
    }
}

#[cfg(target_os = "windows")]
pub(super) fn set_main_window_visible(window: &Window, visible: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsWindowVisible, SW_HIDE, SW_SHOWNA, ShowWindow,
    };

    if let Some(hwnd) = native_handle(window) {
        // SAFETY: The handle belongs to the live GPUI window on this thread.
        unsafe {
            if (IsWindowVisible(hwnd) != 0) != visible {
                ShowWindow(hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn native_handle(window: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return None;
    };
    Some(handle.hwnd.get() as windows_sys::Win32::Foundation::HWND)
}

pub(super) fn start_move(window: &Window, cx: &App) {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cx;
        window.start_window_move();
    }
    #[cfg(target_os = "windows")]
    if let Some(handle) = native_handle(window) {
        let handle = handle as usize;
        cx.foreground_executor()
            .spawn(async move {
                use windows::Win32::UI::Input::KeyboardAndMouse::{
                    GetAsyncKeyState, ReleaseCapture, VK_LBUTTON,
                };
                use windows_sys::Win32::UI::WindowsAndMessaging::{
                    IsWindow, IsWindowVisible, SC_MOVE, SendMessageW, WM_SYSCOMMAND,
                };
                let handle = handle as windows_sys::Win32::Foundation::HWND;
                // SAFETY: The UI thread enters the native move loop after GPUI releases
                // its event borrow. SC_MOVE | HTCAPTION starts a mouse-driven move.
                unsafe {
                    if IsWindow(handle) != 0
                        && IsWindowVisible(handle) != 0
                        && GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0
                    {
                        let _ = ReleaseCapture();
                        SendMessageW(handle, WM_SYSCOMMAND, (SC_MOVE | 2) as usize, 0);
                    }
                }
            })
            .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::initial_main_size;
    use meerkat::positions::{Monitor, WindowPosition, capture, restore};

    #[test]
    fn initial_main_size_fits_small_workareas_in_points_and_high_dpi_pixels() {
        for scale in [1., 2.] {
            let monitors = [
                Monitor {
                    id: "primary".into(),
                    origin: [0., 24. * scale],
                    size: [800. * scale, 560. * scale],
                    scale,
                },
                Monitor {
                    id: "secondary".into(),
                    origin: [-640. * scale, 0.],
                    size: [640. * scale, 480. * scale],
                    scale,
                },
            ];
            let saved = WindowPosition {
                monitor: "secondary".into(),
                offset: [200., 100.],
            };
            let size = initial_main_size(Some([1400., 900.]), Some(&saved), &monitors);
            assert_eq!(size, [640., 480.]);
            assert_eq!(restore(&saved, size, &monitors), Some([-640. * scale, 0.]));
            // An unplugged display falls back to the primary workarea for size and position.
            let missing = WindowPosition {
                monitor: "unplugged".into(),
                offset: [200., 100.],
            };
            let size = initial_main_size(Some([1400., 900.]), Some(&missing), &monitors);
            assert_eq!(size, [800., 560.]);
            assert_eq!(restore(&missing, size, &monitors), Some([0., 24. * scale]));
            assert_eq!(initial_main_size(None, None, &monitors), [800., 560.]);
            assert_eq!(
                initial_main_size(Some([500., 400.]), Some(&saved), &monitors),
                [500., 400.]
            );
        }
        assert_eq!(initial_main_size(None, None, &[]), [1000., 680.]);
    }

    #[test]
    fn main_and_pet_positions_restore_on_a_rescaled_secondary_work_area() {
        let original = Monitor {
            id: "secondary".into(),
            origin: [-2560., 40.],
            size: [2560., 1400.],
            scale: 2.,
        };
        let saved = capture([-2360., 200.], &[original]).unwrap();
        assert_eq!(saved.offset, [100., 80.]);
        let resized = Monitor {
            id: "secondary".into(),
            origin: [-1920., 30.],
            size: [1920., 1050.],
            scale: 1.5,
        };
        for (size, expected) in [
            ([1000., 680.], [-1770., 60.]),
            ([128., 128.], [-1770., 150.]),
        ] {
            assert_eq!(
                restore(&saved, size, std::slice::from_ref(&resized)),
                Some(expected)
            );
        }
        let edge = meerkat::positions::WindowPosition {
            monitor: saved.monitor,
            offset: [10000., 10000.],
        };
        assert_eq!(
            restore(&edge, [128., 128.], &[resized]),
            Some([-192., 888.])
        );
    }
}
