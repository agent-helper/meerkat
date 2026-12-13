use super::DesktopAction;
use crate::pet::{
    FrameMask, PetActivity, PetCrop, PetHitState, pet_shows_badge, pet_shrinks_for_busy,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use meerkat::{
    animation::Sentry,
    config::{Config, DesktopAnimation},
    custom_sprite::{Playback, Sprite, Timeline},
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedSender;

#[cfg(target_os = "windows")]
fn disable_window_frame(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::HWND,
        Graphics::Dwm::{DWMNCRP_DISABLED, DWMWA_NCRENDERING_POLICY, DwmSetWindowAttribute},
    };

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    // DirectComposition draws the sprite. Suppress the separate DWM frame.
    let policy = DWMNCRP_DISABLED;
    let result = unsafe {
        DwmSetWindowAttribute(
            HWND(handle.hwnd.get() as _),
            DWMWA_NCRENDERING_POLICY,
            std::ptr::from_ref(&policy).cast(),
            size_of_val(&policy) as u32,
        )
    };
    if let Err(error) = result {
        log::warn!("Failed to disable desktop pet window frame: {error}");
    }
}

pub(super) struct Pet {
    pub(super) activity: PetActivity,
    activity_started: Option<Duration>,
    clock: Sentry,
    start: Instant,
    frames: Vec<Arc<RenderImage>>,
    animation: DesktopAnimation,
    frame: usize,
    animate: bool,
    fps: u32,
    custom_id: Option<String>,
    timeline: Option<Timeline>,
    playback: Playback,
    playback_started: Option<Duration>,
    tick: Option<Task<()>>,
    dispatch: UnboundedSender<DesktopAction>,
    menu: tray_icon::menu::Menu,
    press: Option<Point<Pixels>>,
    hit: PetHitState,
    crop: PetCrop,
    native_crop: Rc<Cell<PetCrop>>,
    #[cfg(target_os = "macos")]
    _cursor: Option<crate::macos::PetCursorGuard>,
    _visibility: Subscription,
    _bounds: Subscription,
}

fn load_raw_frames(animation: DesktopAnimation, custom: Option<&Sprite>) -> Vec<image::RgbaImage> {
    let custom = custom.filter(|_| animation == DesktopAnimation::Custom);
    let mut frames = custom.map_or_else(
        || crate::assets::desktop_frames(animation),
        |sprite| sprite.frames().to_vec(),
    );
    if frames.is_empty() {
        frames.push(crate::assets::sentry_portrait());
    }
    frames
}

fn render_images(frames: Vec<image::RgbaImage>) -> Vec<Arc<RenderImage>> {
    frames
        .into_iter()
        .map(|mut pixels| {
            // GPUI's render images expect BGRA.
            for pixel in pixels.pixels_mut() {
                pixel.0.swap(0, 2);
            }
            Arc::new(RenderImage::new([image::Frame::new(pixels)]))
        })
        .collect()
}

impl Pet {
    pub(super) fn open(
        config: &Config,
        activity: PetActivity,
        custom: Option<&Sprite>,
        dispatch: UnboundedSender<DesktopAction>,
        menu: tray_icon::menu::Menu,
        cx: &mut App,
    ) -> Task<gpui_kit::Result<(AnyWindowHandle, Entity<Self>)>> {
        let canvas = crate::assets::SIZE as f32;
        let raw_frames = load_raw_frames(config.desktop_animation, custom);
        let masks: Arc<[FrameMask]> = raw_frames.iter().map(FrameMask::from_rgba).collect();
        let initial_crop =
            PetHitState::tight_crop(&masks, config.desktop_animation, activity, canvas);
        let timeline = custom
            .filter(|_| config.desktop_animation == DesktopAnimation::Custom)
            .map(|sprite| sprite.timeline().clone());
        let native_crop = Rc::new(Cell::new(initial_crop));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(
                    px(config.position[0] + initial_crop.left),
                    px(config.position[1] + initial_crop.top),
                ),
                size(px(initial_crop.width), px(initial_crop.height)),
            ))),
            kind: WindowKind::PopUp,
            window_background: WindowBackgroundAppearance::Transparent,
            titlebar: None,
            focus: false,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        let restore_crop = Rc::clone(&native_crop);
        let placement = config.desktop_position.clone();
        let config = config.clone();
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| {
                let mut hit = PetHitState::default();
                hit.set_frames(masks);
                hit.set_presentation(0, config.desktop_animation, activity);
                let mut pet = Self {
                    activity,
                    activity_started: None,
                    clock: Sentry::new(1),
                    start: Instant::now(),
                    frames: render_images(raw_frames),
                    animation: config.desktop_animation,
                    frame: 0,
                    animate: config.animate_desktop,
                    fps: config.fps.clamp(1, 30),
                    custom_id: config.custom_sprite_id.clone(),
                    timeline,
                    playback: config.custom_sprite_playback,
                    playback_started: None,
                    tick: None,
                    dispatch,
                    menu,
                    press: None,
                    hit,
                    crop: initial_crop,
                    native_crop,
                    #[cfg(target_os = "macos")]
                    _cursor: crate::macos::install_gpui_pet_cursor(window),
                    _bounds: cx.observe_window_bounds(window, |pet: &mut Self, window, _| {
                        if window.is_visible()
                            && let Some(placement) =
                                super::placement::capture_pet(window, pet.native_crop.get())
                        {
                            let _ = pet.dispatch.send(DesktopAction::WindowMoved(
                                meerkat::positions::WindowKind::Desktop,
                                placement,
                            ));
                        }
                    }),
                    _visibility: cx.observe_window_visibility(
                        window,
                        |pet: &mut Self, _, window, cx| {
                            pet.schedule(window, cx);
                        },
                    ),
                };
                pet.schedule(window, cx);
                pet
            })
        });
        cx.spawn(async move |cx| {
            let (handle, pet) = opening.await?;
            handle.update(cx, |_, window, cx| {
                #[cfg(target_os = "macos")]
                {
                    crate::macos::disable_gpui_window_shadow(window);
                }
                #[cfg(target_os = "windows")]
                disable_window_frame(window);
                if let Some(placement) = &placement {
                    super::placement::restore_pet(window, placement, restore_crop, cx);
                }
                gpui_kit::base::Root::update(window, cx, |root, _, _| {
                    root.style().background = Some(transparent_black().into());
                });
            })?;
            Ok((handle, pet))
        })
    }

    #[cfg(feature = "diagnostics")]
    pub(super) fn capture_placement(
        &self,
        window: &Window,
    ) -> Option<meerkat::positions::WindowPosition> {
        super::placement::capture_pet(window, self.native_crop.get())
    }

    #[cfg(feature = "diagnostics")]
    pub(super) fn restore_placement(
        &self,
        window: &Window,
        saved: &meerkat::positions::WindowPosition,
        cx: &App,
    ) {
        super::placement::restore_pet(window, saved, Rc::clone(&self.native_crop), cx);
    }

    #[cfg(feature = "diagnostics")]
    pub(super) fn diagnostic_frame(&self) -> usize {
        self.frame
    }

    #[cfg(feature = "diagnostics")]
    pub(super) fn diagnostic_scheduled(&self) -> bool {
        self.tick.is_some()
    }

    fn reload_frames(&mut self, custom: Option<&Sprite>) {
        let custom = custom.filter(|_| self.animation == DesktopAnimation::Custom);
        self.activity_started = None;
        self.timeline = custom.map(|sprite| sprite.timeline().clone());
        self.playback_started = None;
        let frames = load_raw_frames(self.animation, custom);
        let masks: Arc<[FrameMask]> = frames.iter().map(FrameMask::from_rgba).collect();
        self.hit.set_frames(masks);
        self.hit.set_presentation(0, self.animation, self.activity);
        self.frames = render_images(frames);
    }

    fn sync_crop(&mut self, window: &Window, cx: &mut Context<Self>) {
        let target = self
            .hit
            .crop(self.animation, self.activity, crate::assets::SIZE as f32);
        if self.crop == target {
            return;
        }
        self.crop = target;
        super::placement::resize_pet(window, Rc::clone(&self.native_crop), target, cx);
        cx.spawn_in(window, async move |pet, cx| {
            let _ = pet.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn sync_hit_presentation(&mut self) {
        self.hit
            .set_presentation(self.frame, self.animation, self.activity);
    }

    fn hits(&self, position: Point<Pixels>) -> bool {
        let crop = self.native_crop.get();
        self.hit.contains(
            position.x.as_f32() + crop.left,
            position.y.as_f32() + crop.top,
            crate::assets::SIZE as f32,
        )
    }

    pub(super) fn sync(
        &mut self,
        config: &Config,
        custom: Option<&Sprite>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let animation_changed =
            config.desktop_animation != self.animation || config.custom_sprite_id != self.custom_id;
        let playback_changed = self.playback != config.custom_sprite_playback;
        if animation_changed {
            self.animation = config.desktop_animation;
            self.custom_id.clone_from(&config.custom_sprite_id);
            self.reload_frames(custom);
            self.frame = 0;
            self.sync_crop(window, cx);
            cx.notify();
        }
        if playback_changed {
            self.playback = config.custom_sprite_playback;
            self.playback_started = None;
        }
        if animation_changed
            || playback_changed
            || self.animate != config.animate_desktop
            || self.fps != config.fps.clamp(1, 30)
        {
            self.fps = config.fps.clamp(1, 30);
            self.animate = config.animate_desktop;
            self.schedule(window, cx);
        }
    }

    pub(super) fn set_activity(
        &mut self,
        activity: PetActivity,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.activity != activity {
            self.activity = activity;
            self.activity_started = None;
            if self.animation == DesktopAnimation::Meerkat && activity == PetActivity::Busy {
                self.clock.restart_alert();
            }
            self.sync_hit_presentation();
            self.sync_crop(window, cx);
            self.schedule(window, cx);
            cx.notify();
        }
    }

    pub(super) fn play(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.playback_started = Some(self.clock.active_time());
        self.schedule(window, cx);
    }

    fn schedule(&mut self, window: &Window, cx: &mut Context<Self>) {
        let wants_playback = self.timeline.is_none()
            || self.playback == Playback::Loop
            || self.playback_started.is_some();
        let running = self.animate
            && !cx.reduce_motion()
            && window.is_visible()
            && self.frames.len() > 1
            && wants_playback;
        self.clock.advance(self.start.elapsed(), running);
        let (frame, next) = if let Some(timeline) = &self.timeline {
            let active = self.clock.active_time();
            if self.playback == Playback::Loop && self.playback_started.is_none() {
                self.playback_started = Some(active);
            }
            let sample = self.playback_started.map_or((0, None), |started| {
                timeline.sample(active.saturating_sub(started), self.playback)
            });
            if self.playback == Playback::Once && sample.1.is_none() {
                self.playback_started = None;
                self.clock.advance(self.start.elapsed(), false);
            }
            sample
        } else {
            (
                self.clock.sample_for(self.animation).texture_index(),
                Some(self.clock.next_delay(self.animation, self.fps)),
            )
        };
        let (frame, next) = match self.animation {
            DesktopAnimation::Meerkat => {
                let active = self.clock.active_time();
                let elapsed = active - *self.activity_started.get_or_insert(active);
                meerkat_activity_frame(
                    self.activity,
                    elapsed,
                    self.animate && !cx.reduce_motion(),
                    (frame, next),
                    self.fps,
                )
            }
            DesktopAnimation::Otter => {
                let active = self.clock.active_time();
                let elapsed = active - *self.activity_started.get_or_insert(active);
                otter_activity_frame(
                    self.activity,
                    elapsed,
                    self.animate && !cx.reduce_motion(),
                    (frame, next),
                    self.fps,
                )
            }
            DesktopAnimation::Custom => (frame, next),
        };
        if next.is_none() {
            self.clock.advance(self.start.elapsed(), false);
        }
        let frame = frame.min(self.frames.len() - 1);
        if self.frame != frame {
            self.frame = frame;
            self.sync_hit_presentation();
            cx.notify();
        }
        self.tick = next.filter(|_| running).map(|delay| {
            let timer = cx.background_executor().timer(delay);
            cx.spawn_in(window, async move |pet, cx| {
                timer.await;
                let _ = pet.update_in(cx, |pet, window, cx| pet.schedule(window, cx));
            })
        });
    }
}

fn meerkat_activity_frame(
    activity: PetActivity,
    elapsed: Duration,
    animate: bool,
    patrol: (usize, Option<Duration>),
    fps: u32,
) -> (usize, Option<Duration>) {
    use crate::assets::{BURROW_LAST, BURROW_START, SLEEP_START};
    let millis = elapsed.as_millis();
    match activity {
        PetActivity::Busy => patrol,
        PetActivity::Idle => {
            let step = (millis / 500 % 6) as usize;
            let frame = SLEEP_START + 3 - step.abs_diff(3);
            (
                frame,
                Some(Duration::from_millis((500 - millis % 500) as u64)),
            )
        }
        PetActivity::Attention if animate && millis < 800 => {
            let frame = BURROW_START + (millis / 100) as usize;
            let delay = Duration::from_millis((100 - millis % 100) as u64);
            (
                frame,
                Some(delay.max(Duration::from_secs_f64(1. / f64::from(fps)))),
            )
        }
        PetActivity::Attention => (BURROW_LAST, None),
    }
}

const OTTER_SLEEP_FRAME_MS: u128 = 100;

fn otter_activity_frame(
    activity: PetActivity,
    elapsed: Duration,
    animate: bool,
    smash: (usize, Option<Duration>),
    fps: u32,
) -> (usize, Option<Duration>) {
    use crate::assets::OTTER_SLEEP_START;
    use meerkat::animation::OTTER_SLEEP_FRAME_COUNT;
    match activity {
        PetActivity::Idle if animate => {
            let millis = elapsed.as_millis();
            let step = (millis / OTTER_SLEEP_FRAME_MS % OTTER_SLEEP_FRAME_COUNT as u128) as usize;
            let delay = Duration::from_millis(
                (OTTER_SLEEP_FRAME_MS - millis % OTTER_SLEEP_FRAME_MS) as u64,
            );
            (
                OTTER_SLEEP_START + step,
                Some(delay.max(Duration::from_secs_f64(1. / f64::from(fps.max(1))))),
            )
        }
        PetActivity::Idle => (OTTER_SLEEP_START, None),
        PetActivity::Busy | PetActivity::Attention => smash,
    }
}

impl Render for Pet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let canvas = px(crate::assets::SIZE as f32);
        let crop = self.native_crop.get();
        div()
            .id("pet")
            .relative()
            .size_full()
            .overflow_hidden()
            .occlude()
            .cursor_default()
            .child(
                div()
                    .absolute()
                    .left(px(-crop.left))
                    .top(px(-crop.top))
                    .size(canvas)
                    .flex()
                    .items_end()
                    .justify_center()
                    .child(img(self.frames[self.frame].clone()).w_full().h(
                        if pet_shrinks_for_busy(self.animation, self.activity) {
                            relative(0.88)
                        } else {
                            relative(1.)
                        },
                    ))
                    .when(pet_shows_badge(self.animation, self.activity), |pet| {
                        let (symbol, color) = match self.activity {
                            PetActivity::Attention => ("!", 0xb84918),
                            _ => ("•••", 0x245d83),
                        };
                        pet.child(
                            div()
                                .absolute()
                                .top(px(4.))
                                .right(px(4.))
                                .size(px(24.))
                                .rounded_full()
                                .bg(rgb(color))
                                .text_color(rgb(0xffffff))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(symbol),
                        )
                    }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|pet, event: &MouseDownEvent, _, _| {
                    if pet.hits(event.position) {
                        pet.press = Some(event.position);
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|pet, event: &MouseUpEvent, window, cx| {
                    pet.press = None;
                    if !pet.hits(event.position) {
                        return;
                    }
                    cx.stop_propagation();
                    #[cfg(target_os = "macos")]
                    if let Some(view) = crate::macos::gpui_native_view(window) {
                        use objc2::Message as _;
                        let view = view.retain();
                        let menu = pet.menu.clone();
                        // AppKit tracks the menu in a nested event loop. Release the
                        // GPUI input and window borrows before entering that loop.
                        cx.foreground_executor()
                            .spawn(async move {
                                if view.window().is_some_and(|window| window.isVisible()) {
                                    crate::tray::show_appkit_context_menu(&menu, &view);
                                }
                            })
                            .detach();
                    }
                    #[cfg(target_os = "windows")]
                    {
                        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                        if let Ok(handle) = HasWindowHandle::window_handle(window)
                            && let RawWindowHandle::Win32(handle) = handle.as_raw()
                        {
                            let hwnd = handle.hwnd.get();
                            let menu = pet.menu.clone();
                            cx.foreground_executor().spawn(async move {
                                use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
                                // SAFETY: Check the native handle on the owning UI thread.
                                if unsafe { IsWindowVisible(hwnd as _) } != 0 {
                                    crate::tray::show_windows_context_menu(&menu, hwnd);
                                }
                            }).detach();
                        }
                    }
                }),
            )
            .on_mouse_move(cx.listener(|pet, event: &MouseMoveEvent, window, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    pet.press = None;
                } else if pet.press.is_some_and(|start| {
                    (event.position.x - start.x).abs() > px(4.)
                        || (event.position.y - start.y).abs() > px(4.)
                }) {
                    pet.press = None;
                    super::placement::start_move(window, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|pet, _, _, _| {
                    if pet.press.take().is_some() {
                        let _ = pet.dispatch.send(DesktopAction::ShowChat);
                    }
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DesktopAnimation, Duration, PetActivity, meerkat_activity_frame, otter_activity_frame,
    };
    use crate::assets::{
        BURROW_LAST, BURROW_START, OTTER_SLEEP_END, OTTER_SLEEP_START, SLEEP_START,
    };

    #[test]
    fn activity_frames_sleep_patrol_and_retreat_once() {
        let patrol = (12, Some(Duration::from_millis(50)));
        let sample = |activity, millis, animate| {
            meerkat_activity_frame(activity, Duration::from_millis(millis), animate, patrol, 20)
        };
        assert_eq!(sample(PetActivity::Idle, 0, true).0, SLEEP_START);
        assert_eq!(sample(PetActivity::Idle, 1500, true).0, SLEEP_START + 3);
        assert_eq!(sample(PetActivity::Idle, 3000, true).0, SLEEP_START);
        assert_eq!(sample(PetActivity::Busy, 500, true), patrol);
        assert_eq!(sample(PetActivity::Attention, 0, true).0, BURROW_START);
        assert_eq!(
            sample(PetActivity::Attention, 400, true).0,
            BURROW_START + 4
        );
        for (time, animate) in [(800, true), (6000, true), (0, false)] {
            assert_eq!(
                sample(PetActivity::Attention, time, animate),
                (BURROW_LAST, None)
            );
        }
        let frames = crate::assets::desktop_frames(DesktopAnimation::Meerkat);
        assert_eq!(frames.len(), BURROW_LAST + 1);
        assert_ne!(frames[BURROW_START], frames[BURROW_LAST]);
    }

    #[test]
    fn otter_activity_frames_drift_while_idle_and_smash_while_busy() {
        let smash = (5, Some(Duration::from_millis(33)));
        let sample = |activity, millis, animate| {
            otter_activity_frame(activity, Duration::from_millis(millis), animate, smash, 30)
        };
        assert_eq!(sample(PetActivity::Idle, 0, true).0, OTTER_SLEEP_START);
        assert_eq!(
            sample(PetActivity::Idle, 600, true).0,
            OTTER_SLEEP_START + 6
        );
        assert_eq!(sample(PetActivity::Idle, 2400, true).0, OTTER_SLEEP_START);
        assert_eq!(
            sample(PetActivity::Idle, 500, false),
            (OTTER_SLEEP_START, None)
        );
        assert_eq!(sample(PetActivity::Busy, 500, true), smash);
        assert_eq!(sample(PetActivity::Attention, 500, true), smash);
        let frames = crate::assets::desktop_frames(DesktopAnimation::Otter);
        assert_eq!(frames.len(), OTTER_SLEEP_END);
        assert_ne!(frames[OTTER_SLEEP_START], frames[OTTER_SLEEP_START + 6]);
    }
}
