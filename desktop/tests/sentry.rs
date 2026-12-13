use meerkat::animation::{OTTER_FRAME_COUNT, SENTRY_FRAME_COUNT, Sentry, SentryPose};
use meerkat::config::DesktopAnimation;
use std::time::Duration;

#[test]
fn sentry_primarily_watches_sky_with_lively_rhythm_and_curious_tilts() {
    let mut pet = Sentry::new(42);
    let mut sky_ms = 0u64;
    let mut total_hold_ms = 0u64;
    let mut seen_up_center = false;
    let mut seen_up_left = false;
    let mut seen_up_right = false;
    let mut seen_tilt = false;
    let mut seen_side = false;
    let mut holds = Vec::new();
    let mut hold_start = 0u64;
    let mut was_holding = true;
    let mut move_start = 0u64;

    for ms in (0..180_000).step_by(10) {
        pet.advance(Duration::from_millis(ms), true);
        let sample = pet.sample();
        assert!(
            (4..SENTRY_FRAME_COUNT).contains(&sample.texture_index()),
            "sentry animation should never show front-facing frames 0..4, got {}",
            sample.texture_index()
        );
        assert!((0.0..=1.0).contains(&sample.breath));

        let pose = pet.current_pose();
        let holding = pose.is_some();
        if let Some(p) = pose {
            total_hold_ms += 10;
            if p.is_sky() {
                sky_ms += 10;
            }
            seen_up_center |= p == SentryPose::UpCenter;
            seen_up_left |= p == SentryPose::UpLeft;
            seen_up_right |= p == SentryPose::UpRight;
            seen_tilt |= matches!(p, SentryPose::TiltLeft | SentryPose::TiltRight);
            seen_side |= matches!(p, SentryPose::SideLeft | SentryPose::SideRight);
        }
        if was_holding && !holding {
            holds.push(ms - hold_start);
            move_start = ms;
        } else if !was_holding && holding {
            assert!(
                ms - move_start <= 320,
                "head transition should be snappy, took {}ms",
                ms - move_start
            );
            hold_start = ms;
        }
        was_holding = holding;
    }

    assert!(seen_up_center && seen_up_left && seen_up_right);
    assert!(
        seen_tilt,
        "sentry should occasionally show curious head-tilt"
    );
    assert!(seen_side, "sentry should occasionally check perimeter");
    // Sky-watching should dominate sentry duty (>= 70% of hold time).
    assert!(
        sky_ms * 100 >= total_hold_ms * 70,
        "sky hold ratio too low: {sky_ms}/{total_hold_ms}"
    );
    // Initial sky-watch hold is brisk (<= 850ms) and no hold stalls like the old 4-8s pauses.
    assert!(holds[0] <= 850, "initial sky scan should move promptly");
    assert!(
        holds.iter().all(|&ms| (400..=2300).contains(&ms)),
        "holds should stay lively and varied: min={:?}, max={:?}",
        holds.iter().min(),
        holds.iter().max()
    );
    assert!(holds.windows(2).any(|pair| pair[0] != pair[1]));
}

#[test]
fn sentry_next_delay_sleeps_during_holds_and_steps_during_motion() {
    let mut pet = Sentry::new(9);
    pet.advance(Duration::ZERO, true);
    assert!(pet.current_pose().is_some());
    // While holding a pose, next_delay sleeps until the phase boundary instead of polling at 30fps.
    let hold_delay = pet.next_delay(DesktopAnimation::Meerkat, 30);
    assert!(hold_delay >= Duration::from_millis(180));

    // Advance into a transition and verify smooth frame-rate stepping.
    pet.advance(hold_delay + Duration::from_millis(10), true);
    assert!(pet.current_pose().is_none());
    let move_delay = pet.next_delay(DesktopAnimation::Meerkat, 30);
    assert!(move_delay <= Duration::from_millis(40));
}

#[test]
fn pause_freezes_every_animation_channel_and_resume_does_not_jump() {
    let mut pet = Sentry::new(7);
    pet.advance(Duration::ZERO, true);
    pet.advance(Duration::from_secs(1), true);
    let before = pet.sample();
    pet.advance(Duration::from_secs(2), false);
    pet.advance(Duration::from_secs(100), false);
    pet.advance(Duration::from_secs(101), true);
    assert_eq!(pet.sample(), before);
    pet.advance(Duration::from_millis(101_100), true);
    assert_ne!(pet.sample().breath, before.breath);
}

#[test]
fn delayed_rendering_catches_up_to_the_same_timeline() {
    let mut regular = Sentry::new(123);
    let mut delayed = Sentry::new(123);
    for ms in (0..=60_000).step_by(10) {
        regular.advance(Duration::from_millis(ms), true);
    }
    delayed.advance(Duration::ZERO, true);
    delayed.advance(Duration::from_secs(60), true);
    assert_eq!(regular.sample(), delayed.sample());
}

#[test]
fn explicit_frame_rate_survives_loading_and_saving() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("settings.json");
    std::fs::write(&path, r#"{"fps":2}"#).unwrap();
    let config = meerkat::config::Config::load(&path).unwrap();
    assert_eq!(config.fps, 2);
    config.save(&path).unwrap();
    assert_eq!(meerkat::config::Config::load(&path).unwrap().fps, 2);
}

#[test]
fn otter_cycle_wraps_and_freezes_while_hidden_or_paused() {
    let mut pet = Sentry::new(1);
    pet.advance(Duration::ZERO, true);
    let first = pet.sample_for(DesktopAnimation::Otter);
    pet.advance(Duration::from_millis(100), true);
    assert_eq!(pet.sample_for(DesktopAnimation::Otter).texture_index(), 3);
    pet.advance(Duration::from_millis(800), true);
    assert_eq!(pet.sample_for(DesktopAnimation::Otter), first);
    pet.advance(Duration::from_millis(900), true);
    let before = pet.sample_for(DesktopAnimation::Otter);
    pet.advance(Duration::from_millis(1000), false);
    pet.advance(Duration::from_secs(60), false);
    pet.advance(Duration::from_secs(61), true);
    assert_eq!(pet.sample_for(DesktopAnimation::Otter), before);
    pet.advance(Duration::from_millis(61_050), true);
    assert_ne!(pet.sample_for(DesktopAnimation::Otter), before);
    assert!(pet.sample_for(DesktopAnimation::Otter).texture_index() < OTTER_FRAME_COUNT);
}

#[test]
fn otter_uses_every_smooth_frame_without_breathing_or_mirroring() {
    let mut pet = Sentry::new(11);
    let mut seen = std::collections::BTreeSet::new();
    for ms in 0..800 {
        pet.advance(Duration::from_millis(ms), true);
        let sample = pet.sample_for(DesktopAnimation::Otter);
        seen.insert(sample.texture_index());
        assert_eq!(sample.breath, 0.0);
        assert!(!sample.left);
    }
    assert_eq!(seen, (0..24).collect());
    pet.advance(Duration::from_secs(60), true);
    assert_eq!(pet.sample_for(DesktopAnimation::Otter).texture_index(), 0);
}
