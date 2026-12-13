use crate::config::{Config, DesktopAnimation};
use std::time::Duration;

pub const FRAME_COUNT: usize = 12;
pub const SENTRY_FRAME_COUNT: usize = 25;
pub const OTTER_FRAME_COUNT: usize = 24;
pub const OTTER_SLEEP_FRAME_COUNT: usize = 24;

pub fn frame_at(elapsed: Duration, fps: u32) -> usize {
    (elapsed.as_nanos() * fps as u128 / 1_000_000_000 % FRAME_COUNT as u128) as usize
}

pub fn next_wake(elapsed: Duration, config: &Config) -> Option<Duration> {
    if !(config.show_desktop && config.animate_desktop) {
        return None;
    }
    if !(1..=30).contains(&config.fps) {
        return None;
    }
    let now = elapsed.as_nanos();
    let tick = now * config.fps as u128 / 1_000_000_000;
    let deadline = ((tick + 1) * 1_000_000_000).div_ceil(config.fps as u128);
    Some(Duration::from_nanos((deadline - now) as u64))
}

/// Active sentry rest poses in the 25-frame sky-watching atlas (`sentry-atlas.png`).
/// Frames `0..4` are reserved for the static front portrait (`sentry_portrait`) and never played here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SentryPose {
    UpCenter,
    UpRight,
    TiltRight,
    UpLeft,
    TiltLeft,
    SideRight,
    SideLeft,
}

impl SentryPose {
    pub const fn frame(self) -> usize {
        match self {
            Self::UpCenter => 4,
            Self::UpRight => 8,
            Self::TiltRight => 11,
            Self::UpLeft => 15,
            Self::TiltLeft => 18,
            Self::SideRight => 21,
            Self::SideLeft => 24,
        }
    }

    pub const fn is_sky(self) -> bool {
        matches!(self, Self::UpCenter | Self::UpRight | Self::UpLeft)
    }

    pub const fn is_left(self) -> bool {
        matches!(self, Self::UpLeft | Self::TiltLeft | Self::SideLeft)
    }
}

/// Maximum number of frames in any continuous transition path (e.g. `UpLeft -> UpCenter -> UpRight`).
const MAX_PATH: usize = 9;

#[derive(Clone, Copy, Debug)]
struct FramePath {
    frames: [u8; MAX_PATH],
    len: usize,
}

impl FramePath {
    const fn from_slice(src: &[u8]) -> Self {
        let mut frames = [0u8; MAX_PATH];
        let mut i = 0;
        while i < src.len() {
            frames[i] = src[i];
            i += 1;
        }
        Self {
            frames,
            len: src.len(),
        }
    }

    fn reversed(self) -> Self {
        let mut frames = [0u8; MAX_PATH];
        for i in 0..self.len {
            frames[i] = self.frames[self.len - 1 - i];
        }
        Self {
            frames,
            len: self.len,
        }
    }

    fn concat(first: Self, second: Self) -> Self {
        debug_assert!(first.len > 0 && second.len > 0);
        debug_assert_eq!(first.frames[first.len - 1], second.frames[0]);
        let mut frames = first.frames;
        let mut len = first.len;
        for &frame in &second.frames[1..second.len] {
            frames[len] = frame;
            len += 1;
        }
        Self { frames, len }
    }

    fn sample(self, progress: f64) -> usize {
        if self.len <= 1 {
            return usize::from(self.frames[0]);
        }
        let clamped = progress.clamp(0.0, 1.0);
        // Snappy ease-out curve so head snaps feel crisp and bird-like.
        let eased = 1.0 - (1.0 - clamped) * (1.0 - clamped);
        let idx = (eased * (self.len - 1) as f64).round() as usize;
        usize::from(self.frames[idx.min(self.len - 1)])
    }
}

const EDGE_UP_RIGHT: FramePath = FramePath::from_slice(&[4, 5, 6, 7, 8]);
const EDGE_UP_LEFT: FramePath = FramePath::from_slice(&[4, 12, 13, 14, 15]);
const EDGE_UP_TILT_R: FramePath = FramePath::from_slice(&[4, 9, 10, 11]);
const EDGE_UP_TILT_L: FramePath = FramePath::from_slice(&[4, 16, 17, 18]);
const EDGE_UPRIGHT_SIDE_R: FramePath = FramePath::from_slice(&[8, 19, 20, 21]);
const EDGE_UPLEFT_SIDE_L: FramePath = FramePath::from_slice(&[15, 22, 23, 24]);

fn path_to_up_center(pose: SentryPose) -> FramePath {
    match pose {
        SentryPose::UpCenter => FramePath::from_slice(&[4]),
        SentryPose::UpRight => EDGE_UP_RIGHT.reversed(),
        SentryPose::UpLeft => EDGE_UP_LEFT.reversed(),
        SentryPose::TiltRight => EDGE_UP_TILT_R.reversed(),
        SentryPose::TiltLeft => EDGE_UP_TILT_L.reversed(),
        SentryPose::SideRight => {
            FramePath::concat(EDGE_UPRIGHT_SIDE_R.reversed(), EDGE_UP_RIGHT.reversed())
        }
        SentryPose::SideLeft => {
            FramePath::concat(EDGE_UPLEFT_SIDE_L.reversed(), EDGE_UP_LEFT.reversed())
        }
    }
}

fn path_from_up_center(pose: SentryPose) -> FramePath {
    path_to_up_center(pose).reversed()
}

fn transition_path(from: SentryPose, to: SentryPose) -> FramePath {
    if from == to {
        return FramePath::from_slice(&[from.frame() as u8]);
    }
    match (from, to) {
        (SentryPose::UpRight, SentryPose::SideRight) => EDGE_UPRIGHT_SIDE_R,
        (SentryPose::SideRight, SentryPose::UpRight) => EDGE_UPRIGHT_SIDE_R.reversed(),
        (SentryPose::UpLeft, SentryPose::SideLeft) => EDGE_UPLEFT_SIDE_L,
        (SentryPose::SideLeft, SentryPose::UpLeft) => EDGE_UPLEFT_SIDE_L.reversed(),
        (SentryPose::UpCenter, target) => path_from_up_center(target),
        (source, SentryPose::UpCenter) => path_to_up_center(source),
        (source, target) => {
            let a = path_to_up_center(source);
            let b = path_from_up_center(target);
            if a.len + b.len - 1 <= MAX_PATH {
                FramePath::concat(a, b)
            } else {
                a
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SentrySample {
    pub pose: usize,
    pub left: bool,
    pub breath: f32,
}

impl SentrySample {
    pub fn texture_index(self) -> usize {
        self.pose
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Hold(SentryPose),
    Move {
        from: SentryPose,
        to: SentryPose,
        path: FramePath,
    },
}

/// Active-time animation clock for the sky-watching sentry meerkat (and otter).
/// UI visibility and pause only gate `advance`.
pub struct Sentry {
    time: Duration,
    last: Option<Duration>,
    running: bool,
    phase: Phase,
    phase_time: Duration,
    phase_duration: Duration,
    /// Tracks consecutive sky poses so the sentry stays sky-focused (~75–85%)
    /// while mixing in occasional curious head-cocks and brief horizon checks.
    sky_streak: u8,
    gaze_rng: u64,
}

fn next_u64(rng: &mut u64) -> u64 {
    *rng ^= *rng << 13;
    *rng ^= *rng >> 7;
    *rng ^= *rng << 17;
    *rng
}

fn random_between(rng: &mut u64, min_ms: u64, max_ms: u64) -> Duration {
    Duration::from_millis(min_ms + next_u64(rng) % (max_ms - min_ms + 1))
}

fn transition_duration(path: FramePath, rng: &mut u64) -> Duration {
    let steps = path.len.saturating_sub(1) as u64;
    let ms_per_step = 30 + (next_u64(rng) % 10); // 30–39ms per frame (~26–33fps feel)
    Duration::from_millis((steps * ms_per_step).clamp(95, 300))
}

fn hold_duration(pose: SentryPose, rng: &mut u64) -> Duration {
    let burst = next_u64(rng) % 100;
    match pose {
        // Sky watch: mostly brisk alert scans (0.48–1.55s) mixed with focused watches (1.55–2.2s).
        SentryPose::UpCenter | SentryPose::UpRight | SentryPose::UpLeft => {
            if burst < 34 {
                random_between(rng, 480, 880)
            } else if burst < 80 {
                random_between(rng, 900, 1550)
            } else {
                random_between(rng, 1550, 2200)
            }
        }
        // Spirited curious head-cock before snapping back to the sky.
        SentryPose::TiltRight | SentryPose::TiltLeft => random_between(rng, 680, 1200),
        // Brief horizon check directly off UpLeft / UpRight.
        SentryPose::SideRight | SentryPose::SideLeft => random_between(rng, 520, 960),
    }
}

impl Sentry {
    pub fn active_time(&self) -> Duration {
        self.time
    }

    pub fn new(seed: u64) -> Self {
        let mut gaze_rng = seed.max(1);
        // Start immediately looking up at the sky; no front-facing pose in sentry duty.
        let phase_duration = random_between(&mut gaze_rng, 420, 780);
        Self {
            time: Duration::ZERO,
            last: None,
            running: false,
            phase: Phase::Hold(SentryPose::UpCenter),
            phase_time: Duration::ZERO,
            phase_duration,
            sky_streak: 1,
            gaze_rng,
        }
    }

    /// Resets the sentry choreography to an immediate sky-watch stance while keeping active time monotonic.
    pub fn restart_alert(&mut self) {
        let initial = match next_u64(&mut self.gaze_rng) % 3 {
            0 => SentryPose::UpCenter,
            1 => SentryPose::UpRight,
            _ => SentryPose::UpLeft,
        };
        self.phase = Phase::Hold(initial);
        self.phase_time = Duration::ZERO;
        self.phase_duration = random_between(&mut self.gaze_rng, 420, 780);
        self.sky_streak = 1;
    }

    fn pick_next_pose(&mut self, current: SentryPose) -> SentryPose {
        let roll = next_u64(&mut self.gaze_rng) % 100;
        match current {
            SentryPose::UpCenter => {
                // Keep scanning upper-left / upper-right sky most of the time; occasionally cock head curiously.
                if self.sky_streak < 3 || roll < 76 {
                    if next_u64(&mut self.gaze_rng) & 1 == 0 {
                        SentryPose::UpLeft
                    } else {
                        SentryPose::UpRight
                    }
                } else {
                    self.sky_streak = 0;
                    if next_u64(&mut self.gaze_rng) & 1 == 0 {
                        SentryPose::TiltLeft
                    } else {
                        SentryPose::TiltRight
                    }
                }
            }
            SentryPose::UpRight => {
                // Sweep directly across the sky to UpLeft, check zenith, or dip briefly to mid-right horizon.
                if self.sky_streak < 2 {
                    if roll < 58 {
                        SentryPose::UpLeft
                    } else {
                        SentryPose::UpCenter
                    }
                } else if roll < 50 {
                    SentryPose::UpLeft
                } else if roll < 82 {
                    SentryPose::UpCenter
                } else {
                    self.sky_streak = 0;
                    SentryPose::SideRight
                }
            }
            SentryPose::UpLeft => {
                if self.sky_streak < 2 {
                    if roll < 58 {
                        SentryPose::UpRight
                    } else {
                        SentryPose::UpCenter
                    }
                } else if roll < 50 {
                    SentryPose::UpRight
                } else if roll < 82 {
                    SentryPose::UpCenter
                } else {
                    self.sky_streak = 0;
                    SentryPose::SideLeft
                }
            }
            // After a curious head-cock, snap right back up to scan the sky (or occasionally tilt opposite).
            SentryPose::TiltRight => {
                if roll < 45 {
                    SentryPose::UpCenter
                } else if roll < 75 {
                    SentryPose::UpRight
                } else if roll < 90 {
                    SentryPose::UpLeft
                } else {
                    SentryPose::TiltLeft
                }
            }
            SentryPose::TiltLeft => {
                if roll < 45 {
                    SentryPose::UpCenter
                } else if roll < 75 {
                    SentryPose::UpLeft
                } else if roll < 90 {
                    SentryPose::UpRight
                } else {
                    SentryPose::TiltRight
                }
            }
            // After a brief horizon glance, snap right back up to the sky.
            SentryPose::SideRight => {
                if roll < 75 {
                    SentryPose::UpRight
                } else {
                    SentryPose::UpCenter
                }
            }
            SentryPose::SideLeft => {
                if roll < 75 {
                    SentryPose::UpLeft
                } else {
                    SentryPose::UpCenter
                }
            }
        }
    }

    pub fn advance(&mut self, elapsed: Duration, enabled: bool) {
        let previous = self.last.replace(elapsed);
        let delta = if enabled && self.running {
            previous.map_or(Duration::ZERO, |last| elapsed.saturating_sub(last))
        } else {
            Duration::ZERO
        };
        self.running = enabled;
        self.time += delta;
        self.phase_time += delta;
        while self.phase_time >= self.phase_duration {
            self.phase_time -= self.phase_duration;
            match self.phase {
                Phase::Hold(current) => {
                    let target = self.pick_next_pose(current);
                    let path = transition_path(current, target);
                    let duration = transition_duration(path, &mut self.gaze_rng);
                    self.phase = Phase::Move {
                        from: current,
                        to: target,
                        path,
                    };
                    self.phase_duration = duration;
                }
                Phase::Move { to, .. } => {
                    if to.is_sky() {
                        self.sky_streak = self.sky_streak.saturating_add(1);
                    }
                    self.phase = Phase::Hold(to);
                    self.phase_duration = hold_duration(to, &mut self.gaze_rng);
                }
            }
        }
    }

    /// Optimal sleep duration until the next visible frame change for the given animation.
    pub fn next_delay(&self, animation: DesktopAnimation, fps: u32) -> Duration {
        let step = Duration::from_secs_f64(1.0 / f64::from(fps.clamp(1, 30)));
        match animation {
            DesktopAnimation::Meerkat => match self.phase {
                Phase::Hold(_) => self
                    .phase_duration
                    .saturating_sub(self.phase_time)
                    .max(Duration::from_millis(16)),
                Phase::Move { .. } => step,
            },
            DesktopAnimation::Otter | DesktopAnimation::Custom => step,
        }
    }

    /// Otter plays an 800ms, 30 FPS loop of three shell strikes on the active clock.
    pub fn sample_for(&self, animation: DesktopAnimation) -> SentrySample {
        match animation {
            DesktopAnimation::Meerkat => self.sample(),
            DesktopAnimation::Custom => SentrySample {
                pose: 0,
                left: false,
                breath: 0.0,
            },
            DesktopAnimation::Otter => SentrySample {
                pose: (self.time.as_nanos() * 30 / 1_000_000_000 % OTTER_FRAME_COUNT as u128)
                    as usize,
                left: false,
                breath: 0.0,
            },
        }
    }

    pub fn current_pose(&self) -> Option<SentryPose> {
        match self.phase {
            Phase::Hold(pose) => Some(pose),
            Phase::Move { .. } => None,
        }
    }

    pub fn sample(&self) -> SentrySample {
        let (frame, left) = match self.phase {
            Phase::Hold(pose) => (pose.frame(), pose.is_left()),
            Phase::Move { from, to, path } => {
                let t = if self.phase_duration.is_zero() {
                    1.0
                } else {
                    self.phase_time.as_secs_f64() / self.phase_duration.as_secs_f64()
                };
                (path.sample(t), to.is_left() || (from.is_left() && t < 0.5))
            }
        };
        SentrySample {
            pose: frame,
            left,
            breath: (0.5 + 0.5 * (self.time.as_secs_f64() * std::f64::consts::TAU / 3.4).sin())
                as f32,
        }
    }
}
