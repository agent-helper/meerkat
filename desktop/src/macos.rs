//! Main-thread AppKit integration; the companion outlives its operation windows.
use crate::pet::PetCrop;
use futures_util::{FutureExt, future::Shared};
use objc2::{
    AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSCursor, NSEvent, NSImage, NSImageView,
    NSModalResponseOK, NSOpenPanel, NSResponder, NSTrackingArea, NSTrackingAreaOptions, NSView,
    NSVisualEffectView, NSWindow,
};
use objc2_foundation::{
    NSData, NSNotificationCenter, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
    NSURL,
};
use std::{
    cell::Cell,
    ffi::c_void,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Once,
    time::{Duration, Instant},
};

const K_CF_RUN_LOOP_BEFORE_WAITING: usize = 1 << 5;
const K_CF_RUN_LOOP_AFTER_WAITING: usize = 1 << 6;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSMainConnectionID() -> i32;
    fn CGSSetConnectionProperty(
        cid: i32,
        target_cid: i32,
        key: *const c_void,
        value: *const c_void,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: *const c_void;
    static kCFRunLoopCommonModes: *const c_void;
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopObserverCreate(
        allocator: *const c_void,
        activities: usize,
        repeats: u8,
        order: isize,
        callout: extern "C" fn(*mut c_void, usize, *mut c_void),
        context: *mut c_void,
    ) -> *mut c_void;
    fn CFRunLoopAddObserver(rl: *mut c_void, observer: *mut c_void, mode: *const c_void);
    fn CFRunLoopObserverInvalidate(observer: *mut c_void);
    fn CFRelease(cf: *const c_void);
}

/// The Dock removes a demoted app's tile asynchronously (measured 0.5–0.7 s). Exiting
/// earlier leaves a stale tile that claims the app is running until the Dock restarts.
const DOCK_SETTLE: Duration = Duration::from_secs(1);
/// Runtime Dock artwork, up to 128 pt @2x; the bundle's Resources keep the full icon.
const DOCK_ICON: &[u8] = include_bytes!("../assets/meerkat-dock-icon.icns");

pub fn align_gpui_traffic_lights(window: &gpui_kit::Window, height: f32) {
    if window.is_fullscreen() {
        return;
    }
    if let Some(window) = gpui_native_view(window).and_then(NSView::window) {
        align_traffic_lights(&window, 12., f64::from(height) / 2., f64::from(height));
    }
}

fn align_traffic_lights(window: &NSWindow, left: f64, center: f64, height: f64) {
    use objc2_app_kit::NSWindowButton;
    let Some(close) = window.standardWindowButton(NSWindowButton::CloseButton) else {
        return;
    };
    // SAFETY: AppKit views are accessed on the main thread and retained locally.
    let Some((bar, container, theme)) = (unsafe {
        close.superview().and_then(|bar| {
            let container = bar.superview()?;
            let theme = container.superview()?;
            Some((bar, container, theme))
        })
    }) else {
        return;
    };
    // Extend the native hit-test container as well as moving its buttons.
    let mut frame = container.frame();
    frame.size.height = height;
    let bounds = theme.bounds();
    frame.origin.y = if theme.isFlipped() {
        bounds.origin.y
    } else {
        bounds.origin.y + bounds.size.height - height
    };
    if container.frame() != frame {
        container.setFrame(frame);
    }
    if bar.frame() != container.bounds() {
        bar.setFrame(container.bounds());
    }
    let offset_x = left - close.frame().origin.x;
    for kind in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        let Some(button) = window.standardWindowButton(kind) else {
            continue;
        };
        let frame = button.frame();
        let bounds = bar.bounds();
        let mut origin = frame.origin;
        origin.x += offset_x;
        origin.y = if bar.isFlipped() {
            bounds.origin.y + center - frame.size.height / 2.
        } else {
            bounds.origin.y + bounds.size.height - center - frame.size.height / 2.
        };
        if frame.origin != origin {
            button.setFrameOrigin(origin);
        }
    }
}

define_class!(
    // SAFETY: NSView is main-thread-only; this subclass adds no ivars or Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    struct SidebarBackdrop;

    impl SidebarBackdrop {
        // It only draws: GPUI's view above it takes every event, title bar drags included.
        // SAFETY: This matches NSView's hitTest: signature.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

/// Liquid Glass (`NSGlassEffectView`) exists from macOS 26; older AppKit lacks the class,
/// so it is looked up by name.
pub fn has_liquid_glass() -> bool {
    objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some()
}

pub fn gpui_sidebar_material(window: &gpui_kit::Window, width: Option<f32>, dark: bool) {
    let Some(view) = gpui_native_view(window) else {
        return;
    };
    // SAFETY: The view hierarchy is accessed on GPUI’s main thread.
    if let Some(content) = unsafe { view.superview() } {
        sidebar_material(
            &content,
            width.map(|width| (width, window.viewport_size().height.as_f32())),
            dark,
        );
    }
}

define_class!(
    // SAFETY: NSObject subclass with no ivars or Drop, accessed only on AppKit's main
    // thread as the owner of the desktop pet window's NSTrackingArea.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct PetCursorOwner;

    impl PetCursorOwner {
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: Option<&NSEvent>) {
            claim_pet_cursor(event);
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, event: Option<&NSEvent>) {
            claim_pet_cursor(event);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, event: Option<&NSEvent>) {
            let exited =
                event.and_then(|event| MainThreadMarker::new().and_then(|mtm| event.window(mtm)));
            restore_active_window_cursor(exited.as_deref());
        }
    }
);

pub(crate) struct PetCursorGuard {
    view: Retained<NSView>,
    _owner: Retained<PetCursorOwner>,
    area: Retained<NSTrackingArea>,
}

impl Drop for PetCursorGuard {
    fn drop(&mut self) {
        if MainThreadMarker::new().is_some() {
            self.view.removeTrackingArea(&self.area);
            restore_active_window_cursor(self.view.window().as_deref());
        }
    }
}

fn enable_background_cursor() {
    static ENABLED: Once = Once::new();
    ENABLED.call_once(|| {
        let key = NSString::from_str("SetsCursorInBackground");
        // SAFETY: CoreGraphics and CoreFoundation are linked by AppKit. `key` is
        // toll-free bridged to CFStringRef and `kCFBooleanTrue` is a valid CFBooleanRef.
        unsafe {
            let cid = CGSMainConnectionID();
            if cid == 0 {
                return;
            }
            let status =
                CGSSetConnectionProperty(cid, cid, Retained::as_ptr(&key).cast(), kCFBooleanTrue);
            if status != 0 {
                log::debug!("Could not enable background cursor updates for desktop pet: {status}");
            }
        }
    });
}

fn claim_pet_cursor(event: Option<&NSEvent>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if !NSApplication::sharedApplication(mtm).isActive() {
        return;
    }
    if event
        .and_then(|event| event.window(mtm))
        .is_some_and(|window| !window.isVisible())
    {
        return;
    }
    NSCursor::arrowCursor().set();
}

fn restore_active_window_cursor(exited_window: Option<&NSWindow>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    if !app.isActive() {
        return;
    }
    let Some(active) = app.keyWindow().or_else(|| app.mainWindow()) else {
        return;
    };
    if exited_window.is_some_and(|exited| std::ptr::eq(exited, &*active)) {
        return;
    }
    if let Some(content) = active.contentView() {
        active.invalidateCursorRectsForView(&content);
        for subview in content.subviews().iter() {
            active.invalidateCursorRectsForView(&subview);
        }
    }
}

fn pet_cursor_tracking_options() -> NSTrackingAreaOptions {
    // Only claim the cursor while Meerkat itself is active so hovering the floating
    // pet never fights an active foreground app's cursor rects during mouse movement.
    NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::CursorUpdate
        | NSTrackingAreaOptions::ActiveInActiveApp
        | NSTrackingAreaOptions::InVisibleRect
}

pub(crate) fn install_gpui_pet_cursor(window: &gpui_kit::Window) -> Option<PetCursorGuard> {
    use objc2::Message as _;
    let mtm = MainThreadMarker::new()?;
    let view = gpui_native_view(window)?.retain();
    // SAFETY: NSObject's designated initializer, inherited unchanged.
    let owner: Retained<PetCursorOwner> = unsafe { msg_send![PetCursorOwner::alloc(mtm), init] };
    let owner_ref: &AnyObject = owner.as_ref();
    // SAFETY: `owner` is retained by `PetCursorGuard` until `Drop` removes `area` from `view`.
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            NSRect::ZERO,
            pet_cursor_tracking_options(),
            Some(owner_ref),
            None,
        )
    };
    view.addTrackingArea(&area);
    Some(PetCursorGuard {
        view,
        _owner: owner,
        area,
    })
}

pub(crate) struct PetMenuCursorGuard {
    window: Option<Retained<NSWindow>>,
    observer: *mut c_void,
}

impl Drop for PetMenuCursorGuard {
    fn drop(&mut self) {
        if !self.observer.is_null() {
            // SAFETY: `observer` was created by `CFRunLoopObserverCreate` and has not
            // been released yet. Invalidating removes it from every registered mode.
            unsafe {
                CFRunLoopObserverInvalidate(self.observer);
                CFRelease(self.observer.cast());
            }
            self.observer = std::ptr::null_mut();
        }
        restore_active_window_cursor(self.window.as_deref());
    }
}

fn pet_menu_cursor_activities() -> usize {
    K_CF_RUN_LOOP_BEFORE_WAITING | K_CF_RUN_LOOP_AFTER_WAITING
}

extern "C" fn pet_menu_cursor_callout(
    _observer: *mut c_void,
    _activity: usize,
    _info: *mut c_void,
) {
    if MainThreadMarker::new().is_some() {
        NSCursor::arrowCursor().set();
    }
}

/// Holds the arrow cursor over the desktop pet's AppKit context menu while it is
/// open, including when another application is frontmost. AppKit's modal menu loop
/// runs directly in `NSEventTrackingRunLoopMode` (bypassing `sendEvent:` local
/// monitors), so observe the main run loop during the popup instead.
pub(crate) fn claim_pet_menu_cursor(view: &NSView) -> PetMenuCursorGuard {
    enable_background_cursor();
    let observer = if MainThreadMarker::new().is_some() {
        NSCursor::arrowCursor().set();
        let tracking_mode = NSString::from_str("NSEventTrackingRunLoopMode");
        // SAFETY: Main thread; `pet_menu_cursor_callout` needs no context pointer, and
        // `observer` is invalidated and released in `PetMenuCursorGuard::drop`.
        unsafe {
            let observer = CFRunLoopObserverCreate(
                std::ptr::null(),
                pet_menu_cursor_activities(),
                1,
                isize::MAX,
                pet_menu_cursor_callout,
                std::ptr::null_mut(),
            );
            if !observer.is_null() {
                let run_loop = CFRunLoopGetMain();
                CFRunLoopAddObserver(run_loop, observer, kCFRunLoopCommonModes);
                CFRunLoopAddObserver(run_loop, observer, Retained::as_ptr(&tracking_mode).cast());
            }
            observer
        }
    } else {
        std::ptr::null_mut()
    };
    PetMenuCursorGuard {
        window: view.window(),
        observer,
    }
}

pub(crate) fn disable_gpui_window_shadow(window: &gpui_kit::Window) {
    if let Some(window) = gpui_native_view(window).and_then(NSView::window) {
        window.setHasShadow(false);
    }
}

pub(crate) fn gpui_native_view(window: &gpui_kit::Window) -> Option<&NSView> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: GPUI owns this AppKit view for the lifetime of the window borrow.
    Some(unsafe { handle.ns_view.cast::<NSView>().as_ref() })
}

pub(crate) fn gpui_window_placement(
    window: &gpui_kit::Window,
) -> Option<meerkat::positions::WindowPosition> {
    let frame = gpui_native_view(window)?.window()?.frame();
    let top = primary_screen_top()?;
    meerkat::positions::capture(
        [
            frame.origin.x as f32,
            (top - frame.origin.y - frame.size.height) as f32,
        ],
        &crate::monitors::available(),
    )
}

pub(crate) fn restore_gpui_window_placement(
    window: &gpui_kit::Window,
    saved: &meerkat::positions::WindowPosition,
    cx: &gpui_kit::App,
) {
    let Some(window) = gpui_native_view(window).and_then(NSView::window) else {
        return;
    };
    let frame = window.frame();
    let size = [frame.size.width as f32, frame.size.height as f32];
    if let Some([x, y]) = meerkat::positions::restore(saved, size, &crate::monitors::available())
        && let Some(top) = primary_screen_top()
    {
        // AppKit reports movement synchronously. Run outside GPUI's App update
        // borrow so its on_moved callback can borrow App to publish the bounds.
        cx.foreground_executor()
            .spawn(async move {
                window.setFrameTopLeftPoint(NSPoint::new(f64::from(x), top - f64::from(y)));
            })
            .detach();
    }
}

pub(crate) fn restore_gpui_pet_placement(
    window: &gpui_kit::Window,
    saved: &meerkat::positions::WindowPosition,
    native_crop: Rc<Cell<PetCrop>>,
    cx: &gpui_kit::App,
) {
    let Some(window) = gpui_native_view(window).and_then(NSView::window) else {
        return;
    };
    let canvas = crate::assets::SIZE as f32;
    if let Some([x, y]) =
        meerkat::positions::restore(saved, [canvas, canvas], &crate::monitors::available())
        && let Some(top) = primary_screen_top()
    {
        cx.foreground_executor()
            .spawn(async move {
                let crop = native_crop.get();
                window.setFrameTopLeftPoint(NSPoint::new(
                    f64::from(x + crop.left),
                    top - f64::from(y + crop.top),
                ));
            })
            .detach();
    }
}

fn pet_appkit_frame(current: NSRect, old: PetCrop, next: PetCrop) -> NSRect {
    let canvas_left = current.origin.x - f64::from(old.left);
    let canvas_top = current.origin.y + current.size.height + f64::from(old.top);
    let new_left = canvas_left + f64::from(next.left);
    let new_top = canvas_top - f64::from(next.top);
    let new_height = f64::from(next.height);
    NSRect::new(
        NSPoint::new(new_left, new_top - new_height),
        NSSize::new(f64::from(next.width), new_height),
    )
}

pub(crate) fn resize_gpui_pet_window(
    window: &gpui_kit::Window,
    native_crop: Rc<Cell<PetCrop>>,
    target: PetCrop,
    cx: &gpui_kit::App,
) {
    let Some(window) = gpui_native_view(window).and_then(NSView::window) else {
        native_crop.set(target);
        return;
    };
    cx.foreground_executor()
        .spawn(async move {
            let old = native_crop.get();
            if old == target {
                return;
            }
            let next = pet_appkit_frame(window.frame(), old, target);
            native_crop.set(target);
            window.setFrame_display(next, true);
        })
        .detach();
}

type FullScreenExit = Shared<gpui_kit::Task<Result<(), &'static str>>>;

#[derive(Default)]
pub(crate) struct OperationWindowVisibility {
    // A new show/hide request can supersede the old one during the Space animation.
    // All requests must wait for the same native exit, even if the style mask changed.
    exiting: Option<FullScreenExit>,
}

impl OperationWindowVisibility {
    pub(crate) fn exiting_full_screen(&self) -> bool {
        self.exiting
            .as_ref()
            .is_some_and(|exit| exit.peek().is_none())
    }

    pub(crate) fn set_open(
        &mut self,
        window: &gpui_kit::Window,
        open: bool,
        cx: &gpui_kit::App,
    ) -> impl Future<Output = Result<(), &'static str>> + use<> {
        let native = gpui_native_view(window).and_then(NSView::window);
        if !self.exiting_full_screen() {
            self.exiting = None;
        }
        if !open
            && self.exiting.is_none()
            && window.is_fullscreen()
            && let Some(native) = &native
        {
            self.exiting = Some(exit_operation_window_full_screen(native.clone(), cx).shared());
        }
        let exiting = self.exiting.clone();
        async move {
            let native = native.ok_or("Cannot find the native Meerkat window")?;
            if let Some(exiting) = exiting {
                let result = exiting.await;
                if !open {
                    result?;
                }
            }
            if open {
                show_in_dock(true)?;
                if native.isMiniaturized() {
                    native.deminiaturize(None);
                }
                native.makeKeyAndOrderFront(None);
                let mtm = MainThreadMarker::new().expect("AppKit requires the main thread");
                #[allow(deprecated)]
                NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
            } else {
                native.orderOut(None);
                show_in_dock(false)?;
            }
            log::debug!(
                "GPUI operation window: open={open}, visible={}, minimized={}",
                native.isVisible(),
                native.isMiniaturized(),
            );
            Ok(())
        }
    }
}

struct FullScreenExitNotification {
    center: Retained<NSNotificationCenter>,
    observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    signal: std::sync::Arc<tokio::sync::Notify>,
}

impl FullScreenExitNotification {
    fn observe(center: Retained<NSNotificationCenter>, window: &AnyObject) -> Self {
        let signal = std::sync::Arc::new(tokio::sync::Notify::new());
        let notify = signal.clone();
        let block = block2::RcBlock::new(move |_| notify.notify_one());
        // SAFETY: The center filters by object identity. The block is sendable
        // and only signals the waiter, without calling AppKit from the callback.
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(objc2_app_kit::NSWindowDidExitFullScreenNotification),
                Some(window),
                None,
                &block,
            )
        };
        Self {
            center,
            observer,
            signal,
        }
    }
}

impl Drop for FullScreenExitNotification {
    fn drop(&mut self) {
        // SAFETY: This token came from this notification center.
        unsafe { self.center.removeObserver((*self.observer).as_ref()) };
    }
}

fn exit_operation_window_full_screen(
    native: Retained<NSWindow>,
    cx: &gpui_kit::App,
) -> gpui_kit::Task<Result<(), &'static str>> {
    let background = cx.background_executor().clone();
    cx.foreground_executor().spawn(async move {
        let exit =
            FullScreenExitNotification::observe(NSNotificationCenter::defaultCenter(), &native);
        native.toggleFullScreen(None);
        // AppKit restores the windowed frame before posting didExit. If the
        // transition fails, keep the window visible and let the user retry.
        futures_util::select_biased! {
            _ = exit.signal.notified().fuse() => Ok(()),
            _ = background.timer(Duration::from_secs(10)).fuse() => {
                Err("macOS did not finish exiting full screen")
            },
        }
    })
}

fn primary_screen_top() -> Option<f64> {
    let screens = objc2_app_kit::NSScreen::screens(MainThreadMarker::new()?);
    let frame = screens.firstObject()?.frame();
    Some(frame.origin.y + frame.size.height)
}

fn sidebar_material(content: &NSView, dimensions: Option<(f32, f32)>, dark: bool) {
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSAutoresizingMaskOptions, NSGlassEffectView, NSGlassEffectViewStyle,
        NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
        NSWindowOrderingMode,
    };
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let existing = content
        .subviews()
        .iter()
        .find_map(|view| view.downcast::<SidebarBackdrop>().ok());
    let Some((width, height)) = dimensions else {
        if let Some(backdrop) = existing {
            backdrop.setHidden(true);
        }
        return;
    };
    let backdrop = existing.unwrap_or_else(|| {
        // SAFETY: NSView's designated initializer, inherited unchanged.
        let backdrop: Retained<SidebarBackdrop> =
            unsafe { msg_send![SidebarBackdrop::alloc(mtm), initWithFrame: NSRect::ZERO] };
        // Keep the backdrop below GPUI's drawable. Create its layer now so
        // AppKit cannot insert it later without the required zPosition.
        backdrop.setWantsLayer(true);
        content.addSubview_positioned_relativeTo(&backdrop, NSWindowOrderingMode::Below, None);
        // SAFETY: The backdrop is layer-backed; zPosition is a CGFloat.
        let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&backdrop, layer] };
        if let Some(layer) = layer {
            let _: () = unsafe { msg_send![&layer, setZPosition: -1.0_f64] };
        }
        let effect: Retained<NSView> = if has_liquid_glass() {
            // Regular, not Clear: the history's text sits on it. Square, unlike floating
            // glass: the window rounds the outer corners, and the inner edge meets the
            // conversation.
            let view = NSGlassEffectView::new(mtm);
            view.setStyle(NSGlassEffectViewStyle::Regular);
            view.setCornerRadius(0.);
            view.into_super()
        } else {
            let view = NSVisualEffectView::new(mtm);
            view.setMaterial(NSVisualEffectMaterial::Sidebar);
            view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            view.setState(NSVisualEffectState::FollowsWindowActiveState);
            view.into_super()
        };
        effect.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        backdrop.addSubview(&effect);
        backdrop
    });
    // Keep the material at the same height as the drawable during an animated
    // resize. AppKit autoresizing would expose material below the old frame.
    let frame = NSRect::new(
        NSPoint::ZERO,
        NSSize::new(f64::from(width), f64::from(height)),
    );
    if backdrop.frame() != frame {
        backdrop.setFrame(frame);
    }
    if backdrop.isHidden() {
        backdrop.setHidden(false);
    }
    // The theme can differ from the system's; the backdrop follows the app's.
    // SAFETY: AppKit's appearance name constants are immutable NSStrings.
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    if backdrop
        .appearance()
        .is_none_or(|appearance| &*appearance.name() != name)
    {
        backdrop.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    }
}

/// A file chosen in the system's open panel, under `message`; an app counts as one. A
/// chosen symlink is kept as is: a CLI's versioned target is replaced on update. Starts
/// in `start`, confirms with `prompt`, and is `None` when cancelled. Modal.
pub fn choose_file(start: Option<&Path>, message: &str, prompt: &str) -> Option<PathBuf> {
    let panel = NSOpenPanel::openPanel(MainThreadMarker::new()?);
    panel.setCanChooseDirectories(false);
    panel.setCanChooseFiles(true);
    panel.setResolvesAliases(false);
    panel.setMessage(Some(&NSString::from_str(message)));
    run_open_panel(&panel, start, prompt)
}

fn run_open_panel(panel: &NSOpenPanel, start: Option<&Path>, prompt: &str) -> Option<PathBuf> {
    panel.setAllowsMultipleSelection(false);
    panel.setPrompt(Some(&NSString::from_str(prompt)));
    if let Some(start) = start {
        let path = NSString::from_str(&start.to_string_lossy());
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&path)));
    }
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    Some(PathBuf::from(panel.URL()?.path()?.to_string()))
}

pub fn show_in_dock(visible: bool) -> Result<(), &'static str> {
    let mtm = MainThreadMarker::new().expect("AppKit requires the main thread");
    let app = NSApplication::sharedApplication(mtm);
    if visible {
        // Prepare artwork before promotion so Dock never starts with a fallback icon.
        install_dock_icon()?;
    }
    let policy = if visible {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    };
    if app.activationPolicy() != policy && !app.setActivationPolicy(policy) {
        return Err("Could not update macOS Dock visibility");
    }
    if visible {
        app.dockTile().display();
    }
    Ok(())
}

/// Remaining time before exiting is safe after the Dock tile was hidden at `hidden`.
pub fn exit_delay(hidden: Option<Instant>, now: Instant) -> Option<Duration> {
    let remaining = DOCK_SETTLE.saturating_sub(now.saturating_duration_since(hidden?));
    (!remaining.is_zero()).then_some(remaining)
}

pub(crate) fn install_dock_icon() -> Result<(), &'static str> {
    let mtm = MainThreadMarker::new().expect("AppKit requires the main thread");
    let app = NSApplication::sharedApplication(mtm);
    let data = NSData::with_bytes(DOCK_ICON);
    // ICNS supplies native size representations and avoids AppKit PNG decoder issues.
    let icon = NSImage::initWithData(NSImage::alloc(), &data)
        .ok_or("Could not decode Meerkat Dock icon")?;
    // SAFETY: AppKit call on the main thread with a valid non-null image.
    unsafe { app.setApplicationIconImage(Some(&icon)) };
    // Paint the actual tile explicitly, including for executables without a bundle.
    let tile = app.dockTile();
    let view = NSImageView::initWithFrame(
        NSImageView::alloc(mtm),
        NSRect::new(NSPoint::ZERO, tile.size()),
    );
    view.setImage(Some(&icon));
    tile.setContentView(Some(&view));
    tile.display();
    Ok(())
}

#[cfg(feature = "diagnostics")]
pub fn verify_dock(visible: bool) {
    let mtm = MainThreadMarker::new().unwrap();
    let expected = if visible {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    };
    assert_eq!(
        NSApplication::sharedApplication(mtm).activationPolicy(),
        expected
    );
    if visible {
        let icon = NSApplication::sharedApplication(mtm)
            .applicationIconImage()
            .expect("Dock app icon");
        let data = NSData::with_bytes(DOCK_ICON);
        let expected = NSImage::initWithData(NSImage::alloc(), &data).unwrap();
        let tile = NSApplication::sharedApplication(mtm).dockTile();
        let view = tile.contentView(mtm).expect("explicit Dock tile content");
        let view = view
            .downcast::<NSImageView>()
            .expect("Dock tile image view");
        let tile_icon = view.image().expect("Dock tile artwork");
        assert!(
            tile_icon.TIFFRepresentation().unwrap().to_vec()
                == expected.TIFFRepresentation().unwrap().to_vec(),
            "Dock tile must paint Meerkat artwork"
        );
        assert_eq!(
            icon.size(),
            expected.size(),
            "Dock icon must be reapplied after promotion"
        );
    }
}

#[cfg(feature = "diagnostics")]
pub fn request_dock_quit() {
    let mtm = MainThreadMarker::new().unwrap();
    // Same selector as Cmd-Q; Dock Quit reaches the same action through the quit handler.
    NSApplication::sharedApplication(mtm).terminate(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_screen_exit_waits_for_the_closing_windows_notification() {
        let center = NSNotificationCenter::new();
        let closing = NSObject::new();
        let other = NSObject::new();
        let exit = FullScreenExitNotification::observe(center.clone(), &closing);
        let post_exit = |sender: &NSObject| {
            // SAFETY: A private center uses these test objects solely as identity filters.
            unsafe {
                center.postNotificationName_object(
                    objc2_app_kit::NSWindowDidExitFullScreenNotification,
                    Some(sender),
                );
            }
        };
        post_exit(&other);
        assert!(exit.signal.notified().now_or_never().is_none());
        post_exit(&closing);
        assert!(exit.signal.notified().now_or_never().is_some());
    }

    #[test]
    fn exit_waits_for_dock_to_remove_a_just_hidden_tile() {
        let hidden = Instant::now();
        assert_eq!(exit_delay(None, hidden), None);
        assert_eq!(exit_delay(Some(hidden), hidden), Some(DOCK_SETTLE));
        assert_eq!(
            exit_delay(Some(hidden), hidden + Duration::from_millis(400)),
            Some(DOCK_SETTLE - Duration::from_millis(400))
        );
        assert_eq!(exit_delay(Some(hidden), hidden + DOCK_SETTLE), None);
        assert_eq!(
            exit_delay(Some(hidden), hidden + Duration::from_secs(60)),
            None
        );
    }

    #[test]
    fn pet_cursor_tracking_only_claims_cursor_while_app_is_active() {
        let active_app = pet_cursor_tracking_options();
        assert!(active_app.contains(NSTrackingAreaOptions::MouseEnteredAndExited));
        assert!(active_app.contains(NSTrackingAreaOptions::CursorUpdate));
        assert!(active_app.contains(NSTrackingAreaOptions::ActiveInActiveApp));
        assert!(active_app.contains(NSTrackingAreaOptions::InVisibleRect));
        assert!(!active_app.contains(NSTrackingAreaOptions::ActiveAlways));
        assert!(!active_app.contains(NSTrackingAreaOptions::EnabledDuringMouseDrag));

        let activities = pet_menu_cursor_activities();
        assert_ne!(activities & K_CF_RUN_LOOP_BEFORE_WAITING, 0);
        assert_ne!(activities & K_CF_RUN_LOOP_AFTER_WAITING, 0);
    }

    #[test]
    fn pet_appkit_frame_preserves_virtual_canvas_anchor() {
        let sleep = PetCrop {
            left: 8.,
            top: 41.,
            width: 112.,
            height: 78.,
        };
        let patrol = PetCrop {
            left: 36.,
            top: 3.,
            width: 81.,
            height: 120.,
        };
        // Virtual 128x128 canvas sits at AppKit left=500, bottom=200, top=328.
        let sleep_frame = NSRect::new(NSPoint::new(508., 209.), NSSize::new(112., 78.));
        let patrol_frame = pet_appkit_frame(sleep_frame, sleep, patrol);
        assert_eq!(patrol_frame.origin.x, 536.);
        assert_eq!(patrol_frame.origin.y, 205.);
        assert_eq!(patrol_frame.size.width, 81.);
        assert_eq!(patrol_frame.size.height, 120.);
        assert_eq!(pet_appkit_frame(patrol_frame, patrol, sleep), sleep_frame);
    }
}
