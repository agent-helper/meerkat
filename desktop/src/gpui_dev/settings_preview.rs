//! Settings preview owns decoded textures and wakes only for a visible animated pet.

use crate::state::{SettingsPage, State};
use gpui_kit::*;
use meerkat::{
    animation::Sentry,
    config::DesktopAnimation,
    custom_sprite::{Playback, Timeline},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Source {
    animation: DesktopAnimation,
    revision: u64,
    draft: bool,
}

pub(super) struct Preview {
    source: Option<Source>,
    frames: Vec<Arc<RenderImage>>,
    timeline: Option<Timeline>,
    clock: Sentry,
    epoch: Instant,
    frame: usize,
    active: bool,
    animated: bool,
    hidden_label: Option<String>,
    fps: u32,
    playback: Playback,
    playback_revision: u64,
    playback_started: Option<Duration>,
    tick: Option<Task<()>>,
    _visibility: Subscription,
}

impl Preview {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            source: None,
            frames: Vec::new(),
            timeline: None,
            clock: Sentry::new(1),
            epoch: Instant::now(),
            frame: 0,
            active: false,
            animated: false,
            hidden_label: None,
            fps: 30,
            playback: Playback::Loop,
            playback_revision: 0,
            playback_started: None,
            tick: None,
            _visibility: cx.observe_window_visibility(window, |view: &mut Self, _, window, cx| {
                view.schedule(window, cx);
            }),
        }
    }

    pub(super) fn sync(&mut self, state: &State, window: &Window, cx: &mut Context<Self>) {
        let draft = state.custom_pet.has_draft();
        let animation = state.custom_pet.effective(state.config.desktop_animation);
        self.active = state.settings_open
            && state.settings_page() == SettingsPage::Pet
            && !state.configuration_recovery_pending;
        self.hidden_label = (!draft && !state.config.show_desktop).then(|| {
            state
                .locale()
                .text("The desktop pet is hidden", "桌面宠物已隐藏")
                .to_owned()
        });
        self.animated = draft || state.config.animate_desktop;
        self.fps = state.config.fps.clamp(1, 30);
        // Changing settings away from the Pet page must cancel its task immediately.
        if !self.active {
            self.schedule(window, cx);
            return;
        }
        let source = Source {
            animation,
            revision: if draft || animation == DesktopAnimation::Custom {
                state.custom_pet.preview_revision()
            } else {
                0
            },
            draft,
        };
        let source_changed = self.source != Some(source);
        if source_changed {
            let sprite = state
                .custom_pet
                .preview_sprite()
                .filter(|_| draft || animation == DesktopAnimation::Custom);
            self.timeline = sprite.map(|sprite| sprite.timeline().clone());
            let mut frames = sprite.map_or_else(
                || crate::assets::frames_for(animation),
                |sprite| sprite.frames().to_vec(),
            );
            if frames.is_empty() {
                frames.push(crate::assets::sentry_portrait());
            }
            self.frames = frames
                .into_iter()
                .map(|mut pixels| {
                    for pixel in pixels.pixels_mut() {
                        pixel.0.swap(0, 2);
                    }
                    Arc::new(RenderImage::new([image::Frame::new(pixels)]))
                })
                .collect();
            self.source = Some(source);
            self.clock = Sentry::new(1);
            self.epoch = Instant::now();
            self.frame = 0;
            self.playback_started = None;
        }
        let playback = if draft {
            Playback::Loop
        } else {
            state.config.custom_sprite_playback
        };
        let revision = state.custom_pet.playback_revision();
        if draft && self.playback_revision != revision {
            self.timeline = state
                .custom_pet
                .preview_sprite()
                .map(|sprite| sprite.timeline().clone());
        }
        if source_changed || self.playback != playback || self.playback_revision != revision {
            self.playback = playback;
            self.playback_revision = revision;
            self.playback_started =
                (draft || playback == Playback::Loop || state.custom_pet.playback_started())
                    .then(|| self.clock.active_time());
        }
        self.schedule(window, cx);
        cx.notify();
    }

    fn schedule(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.tick = None;
        let running = self.active
            && self.hidden_label.is_none()
            && self.animated
            && window.is_visible()
            && !cx.reduce_motion()
            && self.frames.len() > 1
            && (self.timeline.is_none() || self.playback_started.is_some());
        self.clock.advance(self.epoch.elapsed(), running);
        let (frame, next) = if let Some(timeline) = &self.timeline {
            self.playback_started.map_or((self.frame, None), |start| {
                timeline.sample(
                    self.clock.active_time().saturating_sub(start),
                    self.playback,
                )
            })
        } else {
            let animation = self
                .source
                .map_or(DesktopAnimation::Meerkat, |source| source.animation);
            (
                self.clock.sample_for(animation).texture_index(),
                Some(self.clock.next_delay(animation, self.fps)),
            )
        };
        if self.frame != frame {
            self.frame = frame;
            cx.notify();
        }
        if self.timeline.is_some() && self.playback == Playback::Once && next.is_none() {
            self.playback_started = None;
        }
        if let Some(delay) = next.filter(|_| running) {
            let timer = cx.background_executor().timer(delay);
            self.tick = Some(cx.spawn_in(window, async move |view, cx| {
                timer.await;
                let _ = view.update_in(cx, |view, window, cx| view.schedule(window, cx));
            }));
        }
    }
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut stage = div().size_full().flex().items_center().justify_center();
        if let Some(label) = &self.hidden_label {
            stage = stage.child(div().text_xs().child(label.clone()));
        } else if let Some(frame) = self.frames.get(self.frame) {
            stage = stage.child(img(frame.clone()).size_full());
        }
        stage
    }
}
