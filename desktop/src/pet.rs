use meerkat::{
    config::{Config, DesktopAnimation},
    custom_sprite::{Sprite, asset_path},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

/// Alpha threshold (~5%) matching macOS WindowServer transparent hit-testing.
pub(crate) const HIT_ALPHA_THRESHOLD: u8 = 13;
const MIN_CROP_SIDE: f32 = 16.0;
const CROP_PADDING: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PetCrop {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

impl PetCrop {
    pub(crate) fn full(side: f32) -> Self {
        Self {
            left: 0.,
            top: 0.,
            width: side,
            height: side,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct FrameMask {
    width: u32,
    height: u32,
    opaque: Vec<u8>,
    /// Inclusive-exclusive opaque pixel bounds `(min_x, min_y, max_x, max_y)`.
    bounds: Option<(u32, u32, u32, u32)>,
}

impl FrameMask {
    pub(crate) fn from_rgba(image: &image::RgbaImage) -> Self {
        let (width, height) = image.dimensions();
        let count = (width as usize).saturating_mul(height as usize);
        let mut opaque = vec![0u8; count.div_ceil(8)];
        let mut min_x = width;
        let mut min_y = height;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        for (y, x, pixel) in image.enumerate_pixels().map(|(x, y, pixel)| (y, x, pixel)) {
            if pixel[3] >= HIT_ALPHA_THRESHOLD {
                let index = y as usize * width as usize + x as usize;
                opaque[index / 8] |= 1 << (index % 8);
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + 1);
                max_y = max_y.max(y + 1);
            }
        }
        let bounds = (min_x < max_x && min_y < max_y).then_some((min_x, min_y, max_x, max_y));
        Self {
            width,
            height,
            opaque,
            bounds,
        }
    }

    fn is_opaque(&self, x: u32, y: u32) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let index = y as usize * self.width as usize + x as usize;
        (self.opaque[index / 8] & (1 << (index % 8))) != 0
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PetHitState {
    frames: Arc<[FrameMask]>,
    frame: usize,
    shrink_for_busy: bool,
    show_badge: bool,
}

pub(crate) fn pet_shrinks_for_busy(animation: DesktopAnimation, activity: PetActivity) -> bool {
    animation == DesktopAnimation::Custom && activity == PetActivity::Busy
}

pub(crate) fn pet_shows_badge(animation: DesktopAnimation, activity: PetActivity) -> bool {
    match animation {
        DesktopAnimation::Meerkat => false,
        DesktopAnimation::Otter => activity == PetActivity::Attention,
        DesktopAnimation::Custom => activity != PetActivity::Idle,
    }
}

impl PetHitState {
    pub(crate) fn set_frames(&mut self, frames: Arc<[FrameMask]>) {
        self.frames = frames;
        self.frame = self.frame.min(self.frames.len().saturating_sub(1));
    }

    pub(crate) fn set_presentation(
        &mut self,
        frame: usize,
        animation: DesktopAnimation,
        activity: PetActivity,
    ) {
        self.frame = frame.min(self.frames.len().saturating_sub(1));
        self.shrink_for_busy = pet_shrinks_for_busy(animation, activity);
        self.show_badge = pet_shows_badge(animation, activity);
    }

    pub(crate) fn crop(
        &self,
        animation: DesktopAnimation,
        activity: PetActivity,
        side: f32,
    ) -> PetCrop {
        Self::tight_crop(&self.frames, animation, activity, side)
    }

    pub(crate) fn tight_crop(
        frames: &[FrameMask],
        animation: DesktopAnimation,
        activity: PetActivity,
        side: f32,
    ) -> PetCrop {
        if side <= 0. || frames.is_empty() {
            return PetCrop::full(side.max(0.));
        }
        let shrink_for_busy = pet_shrinks_for_busy(animation, activity);
        let show_badge = pet_shows_badge(animation, activity);
        let range = match animation {
            DesktopAnimation::Meerkat => match activity {
                PetActivity::Busy => 0..crate::assets::SLEEP_START.min(frames.len()),
                PetActivity::Idle => {
                    crate::assets::SLEEP_START..crate::assets::BURROW_START.min(frames.len())
                }
                PetActivity::Attention => crate::assets::BURROW_START..frames.len(),
            },
            DesktopAnimation::Otter => match activity {
                PetActivity::Idle => {
                    crate::assets::OTTER_SLEEP_START.min(frames.len())
                        ..crate::assets::OTTER_SLEEP_END.min(frames.len())
                }
                PetActivity::Busy | PetActivity::Attention => {
                    0..crate::assets::OTTER_SLEEP_START.min(frames.len())
                }
            },
            DesktopAnimation::Custom => 0..frames.len(),
        };
        let slice = if range.is_empty() {
            frames
        } else {
            &frames[range]
        };

        let container_w = side;
        let container_h = if shrink_for_busy { side * 0.88 } else { side };
        let container_top = side - container_h;

        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        for mask in slice {
            let Some((bx0, by0, bx1, by1)) = mask.bounds else {
                continue;
            };
            if mask.width == 0 || mask.height == 0 {
                continue;
            }
            let img_w = mask.width as f32;
            let img_h = mask.height as f32;
            let scale = (container_w / img_w).min(container_h / img_h);
            let drawn_w = img_w * scale;
            let drawn_h = img_h * scale;
            let drawn_left = (container_w - drawn_w) * 0.5;
            let drawn_top = container_top + (container_h - drawn_h) * 0.5;

            min_x = min_x.min(drawn_left + (bx0 as f32 / img_w) * drawn_w);
            min_y = min_y.min(drawn_top + (by0 as f32 / img_h) * drawn_h);
            max_x = max_x.max(drawn_left + (bx1 as f32 / img_w) * drawn_w);
            max_y = max_y.max(drawn_top + (by1 as f32 / img_h) * drawn_h);
        }

        if show_badge {
            min_x = min_x.min(side - 28.0);
            min_y = min_y.min(4.0);
            max_x = max_x.max(side - 4.0);
            max_y = max_y.max(28.0);
        }

        if !min_x.is_finite() || !min_y.is_finite() || min_x >= max_x || min_y >= max_y {
            return PetCrop::full(side);
        }

        let (left, width) = pad_and_clamp_span(min_x, max_x, side);
        let (top, height) = pad_and_clamp_span(min_y, max_y, side);
        PetCrop {
            left,
            top,
            width,
            height,
        }
    }

    pub(crate) fn contains(&self, x: f32, y: f32, side: f32) -> bool {
        if side <= 0. || !(0. ..side).contains(&x) || !(0. ..side).contains(&y) {
            return false;
        }
        if self.show_badge {
            // Matches `top(4).right(4).size(24).rounded_full()` in `Pet::render`.
            let radius = 12.0_f32;
            let cx = side - 4.0 - radius;
            let cy = 4.0 + radius;
            let dx = x - cx;
            let dy = y - cy;
            if dx * dx + dy * dy <= radius * radius {
                return true;
            }
        }
        let Some(mask) = self.frames.get(self.frame) else {
            return false;
        };
        if mask.width == 0 || mask.height == 0 {
            return false;
        }
        let container_w = side;
        let container_h = if self.shrink_for_busy {
            side * 0.88
        } else {
            side
        };
        let container_top = side - container_h;
        let img_w = mask.width as f32;
        let img_h = mask.height as f32;
        // Matches GPUI's default `ObjectFit::Contain` inside `items_end().justify_center()`.
        let scale = (container_w / img_w).min(container_h / img_h);
        let drawn_w = img_w * scale;
        let drawn_h = img_h * scale;
        let drawn_left = (container_w - drawn_w) * 0.5;
        let drawn_top = container_top + (container_h - drawn_h) * 0.5;
        if x < drawn_left || x >= drawn_left + drawn_w || y < drawn_top || y >= drawn_top + drawn_h
        {
            return false;
        }
        let px = (((x - drawn_left) / drawn_w) * img_w).floor() as u32;
        let py = (((y - drawn_top) / drawn_h) * img_h).floor() as u32;
        mask.is_opaque(px.min(mask.width - 1), py.min(mask.height - 1))
    }
}

fn pad_and_clamp_span(min: f32, max: f32, limit: f32) -> (f32, f32) {
    let mut start = (min - CROP_PADDING).floor().clamp(0., limit);
    let mut end = (max + CROP_PADDING).ceil().clamp(start, limit);
    let min_span = MIN_CROP_SIDE.min(limit);
    if end - start < min_span {
        let center = (start + end) * 0.5;
        start = (center - min_span * 0.5)
            .floor()
            .clamp(0., limit - min_span);
        end = (start + min_span).min(limit);
    }
    (start, end - start)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PetActivity {
    Idle,
    Busy,
    Attention,
}

impl crate::state::State {
    pub(crate) fn pet_activity(&self) -> PetActivity {
        let mut activity = PetActivity::Idle;
        for session in self
            .hosts
            .listed()
            .filter_map(|host| host.live_snapshot())
            .flat_map(|snapshot| &snapshot.sessions)
        {
            if session.state.waiting_input || session.state.waiting_approval {
                return PetActivity::Attention;
            }
            if session.state.running || session.state.background {
                activity = PetActivity::Busy;
            }
        }
        activity
    }
}

#[derive(Default)]
pub struct CustomPet {
    preview_revision: u64,
    playback_revision: u64,
    loaded_id: Option<String>,
    sprite: Option<Sprite>,
    draft: Option<(Sprite, Instant)>,
    pub sequence_fps: u32,
    started: Option<Duration>,
    pub error: Option<String>,
}

impl CustomPet {
    pub fn load(config_path: &Path, config: &Config) -> Self {
        let mut pet = Self::default();
        pet.reload(config_path, config);
        pet
    }

    fn reload(&mut self, config_path: &Path, config: &Config) {
        {
            self.preview_revision = self.preview_revision.wrapping_add(1);
        }
        self.reset();
        self.loaded_id.clone_from(&config.custom_sprite_id);
        self.sprite = None;
        self.error = None;
        if let Some(id) = &self.loaded_id {
            let result = asset_path(config_path, id)
                .ok_or_else(|| "invalid sprite ID".into())
                .and_then(|path| Sprite::load(&path).map_err(|error| error.to_string()));
            match result {
                Ok(sprite) => self.sprite = Some(sprite),
                Err(error) => {
                    self.error = Some(format!("Cannot load the custom desktop pet: {error}"))
                }
            }
        } else if config.desktop_animation == DesktopAnimation::Custom {
            self.error = Some("The custom desktop pet has no saved artwork".into());
        }
    }

    pub fn is_animated(&self) -> bool {
        self.sprite
            .as_ref()
            .is_some_and(|sprite| sprite.frames().len() > 1)
    }

    pub fn available(&self) -> bool {
        self.sprite.is_some()
    }

    pub fn effective(&self, selected: DesktopAnimation) -> DesktopAnimation {
        if selected == DesktopAnimation::Custom && !self.available() {
            DesktopAnimation::Meerkat
        } else {
            selected
        }
    }

    pub(crate) fn preview_sprite(&self) -> Option<&Sprite> {
        self.draft
            .as_ref()
            .map(|(sprite, _)| sprite)
            .or(self.sprite.as_ref())
    }

    pub(crate) fn preview_revision(&self) -> u64 {
        self.preview_revision
    }

    pub(crate) fn playback_revision(&self) -> u64 {
        self.playback_revision
    }

    pub(crate) fn playback_started(&self) -> bool {
        self.started.is_some()
    }

    pub(crate) fn sprite(&self) -> Option<&Sprite> {
        self.sprite.as_ref()
    }

    pub(crate) fn stage_import_result(&mut self, result: Result<Sprite, String>) {
        self.discard();
        self.error = None;
        self.finish_import(result);
    }

    fn finish_import(&mut self, result: Result<Sprite, String>) {
        {
            self.preview_revision = self.preview_revision.wrapping_add(1);
        }
        match result {
            Ok(sprite) => {
                self.draft = Some((sprite, Instant::now()));
                self.sequence_fps = meerkat::custom_sprite::SEQUENCE_FPS;
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub fn discard(&mut self) {
        {
            self.preview_revision = self.preview_revision.wrapping_add(1);
        }
        self.draft = None;
    }

    pub fn has_draft(&self) -> bool {
        self.draft.is_some()
    }

    pub fn draft_is_sequence(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|(sprite, _)| sprite.is_sequence())
    }

    pub fn set_sequence_fps(&mut self, fps: u32) {
        if let Some((sprite, start)) = &mut self.draft {
            {
                self.playback_revision = self.playback_revision.wrapping_add(1);
            }
            self.sequence_fps = fps;
            sprite.set_sequence_fps(fps);
            *start = Instant::now();
        }
    }

    pub fn save_draft(&self, config_path: &Path) -> Result<(String, Option<PathBuf>), String> {
        let (sprite, _) = self.draft.as_ref().ok_or("No sprite to save")?;
        let id = sprite.id();
        let path = asset_path(config_path, &id).expect("SHA-256 in hex");
        let existed = path.try_exists().map_err(|error| error.to_string())?;
        sprite
            .save(&path)
            .map_err(|error| format!("Cannot save the custom desktop pet: {error}"))?;
        Ok((id, (!existed).then_some(path)))
    }

    pub fn accept_draft(&mut self, id: String) {
        {
            self.preview_revision = self.preview_revision.wrapping_add(1);
        }
        self.loaded_id = Some(id);
        self.sprite = self.draft.take().map(|(sprite, _)| sprite);
        self.reset();
        self.error = None;
    }

    pub fn reset(&mut self) {
        {
            self.playback_revision = self.playback_revision.wrapping_add(1);
        }
        self.started = None;
    }

    pub fn start(&mut self, active: Duration) {
        {
            self.playback_revision = self.playback_revision.wrapping_add(1);
        }
        self.started = Some(active);
    }
}

#[cfg(test)]
mod preview_tests {
    use super::CustomPet;
    use meerkat::custom_sprite::Sprite;
    use std::time::Duration;

    #[test]
    fn replacement_artwork_invalidates_the_cache_but_timing_edits_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (1..=2)
            .map(|frame| dir.path().join(format!("frame{frame}.png")))
            .collect();
        for path in &paths {
            image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 0, 0, 255]))
                .save(path)
                .unwrap();
        }
        let mut pet = CustomPet::default();
        pet.stage_import_result(Sprite::import(paths.clone()));
        assert!(pet.has_draft());
        let artwork = pet.preview_revision();
        let timing = pet.playback_revision();
        pet.set_sequence_fps(5);
        assert_eq!(
            pet.preview_revision(),
            artwork,
            "frame pixels remain cached"
        );
        assert_ne!(pet.playback_revision(), timing);
        let (frame, _) = pet.preview_sprite().unwrap().timeline().sample(
            Duration::from_millis(150),
            meerkat::custom_sprite::Playback::Loop,
        );
        assert_eq!(frame, 0, "new sequence timing is visible");
        pet.discard();
        for path in &paths {
            image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 255, 255]))
                .save(path)
                .unwrap();
        }
        pet.stage_import_result(Sprite::import(paths));
        assert!(pet.has_draft());
        assert_ne!(
            pet.preview_revision(),
            artwork,
            "allocator address reuse cannot reuse old artwork"
        );
    }
}

#[cfg(test)]
mod activity_tests {
    use super::PetActivity;
    use crate::state::{fixtures, multi_host_tests as hosts};
    use crate::tray::Action;

    #[test]
    fn pet_activity_follows_all_live_hosts() {
        let mut session = fixtures::summary(&fixtures::address("shared"), "Task");
        let (mut state, _directory) = hosts::two_hosts(vec![session.clone()]);
        assert_eq!(state.pet_activity(), PetActivity::Idle);
        session.state.running = true;
        hosts::list_on(&mut state, &hosts::local(), vec![session.clone()], vec![]);
        assert_eq!(state.pet_activity(), PetActivity::Busy);
        session.state.running = false;
        for approval in [false, true] {
            session.state.waiting_approval = approval;
            session.state.waiting_input = !approval;
            hosts::list_on(&mut state, &hosts::remote(), vec![session.clone()], vec![]);
            assert_eq!(state.pet_activity(), PetActivity::Attention);
        }
        state.apply(Action::DisconnectRemote(hosts::remote()));
        assert_eq!(state.pet_activity(), PetActivity::Busy);
        hosts::list_on(&mut state, &hosts::local(), vec![], vec![]);
        assert_eq!(state.pet_activity(), PetActivity::Idle);
    }
}

#[cfg(test)]
mod hit_mask_tests {
    use super::{FrameMask, PetActivity, PetHitState};
    use meerkat::config::DesktopAnimation;
    use std::sync::Arc;

    #[test]
    fn transparent_margins_pass_through_while_sprite_and_badge_hit() {
        // 40x20 custom sprite with opaque pixels only in its center 20x10 band.
        let mut sprite = image::RgbaImage::from_pixel(40, 20, image::Rgba([0, 0, 0, 0]));
        for y in 5..15 {
            for x in 10..30 {
                sprite.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        let mut hit = PetHitState::default();
        hit.set_frames(Arc::from([FrameMask::from_rgba(&sprite)]));
        hit.set_presentation(0, DesktopAnimation::Custom, PetActivity::Idle);

        // With ObjectFit::Contain in 128x128, 40x20 draws at y in [32, 96], x in [0, 128].
        // Top/bottom letterbox margins and transparent left/right ends must not hit.
        assert!(!hit.contains(64., 10., 128.));
        assert!(!hit.contains(64., 118., 128.));
        assert!(!hit.contains(10., 64., 128.));
        assert!(!hit.contains(118., 64., 128.));
        // Center of the sprite hits.
        assert!(hit.contains(64., 64., 128.));
        // Badge is hidden when Idle.
        assert!(!hit.contains(112., 16., 128.));

        // When Busy on non-Meerkat, the circular badge at top-right (112, 16) hits.
        hit.set_presentation(0, DesktopAnimation::Custom, PetActivity::Busy);
        assert!(hit.contains(112., 16., 128.));
        // Outside the badge circle in the top-left transparent margin still misses.
        assert!(!hit.contains(16., 16., 128.));
    }

    #[test]
    fn sleeping_meerkat_leaves_upper_transparent_area_unoccupied() {
        let frames = crate::assets::desktop_frames(DesktopAnimation::Meerkat);
        let masks: Arc<[FrameMask]> = frames.iter().map(FrameMask::from_rgba).collect();
        let mut hit = PetHitState::default();
        hit.set_frames(masks);
        hit.set_presentation(
            crate::assets::SLEEP_START,
            DesktopAnimation::Meerkat,
            PetActivity::Idle,
        );
        // Upper corners of the sleeping frame are transparent and must pass through.
        assert!(!hit.contains(10., 10., 128.));
        assert!(!hit.contains(118., 10., 128.));
        assert!(!hit.contains(64., 10., 128.));
        // Lower center where the curled meerkat rests must hit.
        assert!(hit.contains(64., 100., 128.));

        let idle_crop = hit.crop(DesktopAnimation::Meerkat, PetActivity::Idle, 128.);
        let busy_crop = hit.crop(DesktopAnimation::Meerkat, PetActivity::Busy, 128.);
        // Sleeping meerkat leaves >35pt transparent headroom; patrolling leaves >30pt on the left.
        assert!(idle_crop.top >= 35.);
        assert!(idle_crop.height < 90.);
        assert!(busy_crop.left >= 30.);
        assert!(busy_crop.width < 95.);

        // All-transparent custom sprite falls back to the full 128x128 canvas.
        let empty = image::RgbaImage::from_pixel(32, 32, image::Rgba([0, 0, 0, 0]));
        let fallback = PetHitState::tight_crop(
            &[FrameMask::from_rgba(&empty)],
            DesktopAnimation::Custom,
            PetActivity::Idle,
            128.,
        );
        assert_eq!(fallback, super::PetCrop::full(128.));

        // Otter uses dedicated sleep (Idle) and shell-smash (Busy/Attention) ranges,
        // never shrinks on Busy, and only shows the attention badge on Attention.
        assert!(!super::pet_shrinks_for_busy(
            DesktopAnimation::Otter,
            PetActivity::Busy
        ));
        assert!(!super::pet_shows_badge(
            DesktopAnimation::Otter,
            PetActivity::Idle
        ));
        assert!(!super::pet_shows_badge(
            DesktopAnimation::Otter,
            PetActivity::Busy
        ));
        assert!(super::pet_shows_badge(
            DesktopAnimation::Otter,
            PetActivity::Attention
        ));
    }
}
