//! Pure timing and geometry for pane alerts.
use crate::state::ALERT_FINISH;
use gpui_kit::{Bounds, Point, point};
const PULSE: f32 = 1.1;
const PULSES: f32 = 2.;
const PULSE_PEAK: f32 = 0.35;
const GLOW: f32 = 0.32;
pub(crate) const MARQUEE: f32 = 3.;
pub(crate) const MARQUEE_START: f32 = PULSE * PULSES;
const OUTLINE: usize = 72;
const SWEEP: f32 = 0.9;
const FINISH_DELAY: f32 = 0.45;
const FLASH: f32 = 1.8;
const DONE: f32 = 2.1;
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FinishPhase {
    pub sweep: f32,
    pub line: f32,
    pub flash: f32,
    pub check: f32,
    pub fade: f32,
}

pub(crate) fn pulse(elapsed: f32) -> f32 {
    if !(0. ..PULSE * PULSES).contains(&elapsed) {
        return 0.;
    }
    let at = elapsed.rem_euclid(PULSE) / PULSE;
    keys(&[(0., 0.), (PULSE_PEAK, GLOW), (1., 0.)], at, ease_out)
}

pub(crate) fn marquee_segments(
    rect: Bounds<f32>,
    radius: f32,
    phase: f32,
) -> Vec<(Point<f32>, Point<f32>, f32)> {
    let half = MARQUEE / 2.;
    let rect = Bounds::from_corners(
        rect.origin + point(half, half),
        rect.bottom_right() - point(half, half),
    );
    let radius = (radius - half)
        .min(rect.size.width / 2.)
        .min(rect.size.height / 2.)
        .max(0.);
    if rect.size.width <= 0. || rect.size.height <= 0. {
        return Vec::new();
    }
    let points = outline(rect, radius, OUTLINE);
    let start = phase.rem_euclid(1.);
    let mut segments = Vec::new();
    for pair in points.windows(2) {
        let [(from, a), (to, b)] = [pair[0], pair[1]];
        let strength = marquee_strength(((a + b) * 0.5 - start).rem_euclid(1.) * 360.);
        if strength > 0. {
            // Keep the same eight-bit opacity quantization as the original renderer.
            let opacity = f32::from((strength * 255. + 0.5) as u8) / 255.;
            segments.push((from, to, opacity));
        }
    }
    segments
}

fn marquee_strength(angle: f32) -> f32 {
    keys(
        &[(250., 0.), (300., 0.5), (330., 1.), (352., 1.), (360., 0.)],
        angle,
        |x| x,
    )
}

fn outline(rect: Bounds<f32>, radius: f32, count: usize) -> Vec<(Point<f32>, f32)> {
    enum Piece {
        Edge(Point<f32>, Point<f32>, f32),
        /// A corner's centre, and its arc's start clockwise from straight up.
        Arc(Point<f32>, f32),
    }
    let r = radius;
    let (w, h) = (rect.size.width - 2. * r, rect.size.height - 2. * r);
    let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let quarter = std::f32::consts::FRAC_PI_2;
    let pieces = [
        Piece::Edge(point(rect.center().x, top), point(1., 0.), w / 2.),
        Piece::Arc(point(right - r, top + r), 0.),
        Piece::Edge(point(right, top + r), point(0., 1.), h),
        Piece::Arc(point(right - r, bottom - r), quarter),
        Piece::Edge(point(right - r, bottom), point(-1., 0.), w),
        Piece::Arc(point(left + r, bottom - r), 2. * quarter),
        Piece::Edge(point(left, bottom - r), point(0., -1.), h),
        Piece::Arc(point(left + r, top + r), 3. * quarter),
        Piece::Edge(point(left + r, top), point(1., 0.), w / 2.),
    ];
    let length = |piece: &Piece| match piece {
        Piece::Edge(_, _, len) => *len,
        Piece::Arc(..) => quarter * r,
    };
    let total: f32 = pieces.iter().map(length).sum();
    let mut points = Vec::new();
    let mut along = 0.;
    for piece in pieces {
        let len = length(&piece);
        if len == 0. {
            continue;
        }
        let steps = match piece {
            Piece::Edge(..) => (len / total * count as f32).ceil() as usize,
            Piece::Arc(..) => 6,
        };
        for step in 0..steps {
            let distance = len * step as f32 / steps as f32;
            let point = match piece {
                Piece::Edge(from, dir, _) => from + dir * distance,
                Piece::Arc(centre, start) => {
                    let angle = start + distance / r;
                    centre + point(angle.sin(), -angle.cos()) * r
                }
            };
            points.push((point, (along + distance) / total));
        }
        along += len;
    }
    points.push((points[0].0, 1.));
    points
}

pub(crate) fn finish_phase(elapsed: f32) -> FinishPhase {
    if !(0. ..ALERT_FINISH.as_secs_f32()).contains(&elapsed) {
        return FinishPhase::default();
    }
    let sweep_ease = |x| cubic_bezier(0.3, 0., 0.2, 1., x);
    let swept = elapsed / SWEEP;
    let flashed = (elapsed - FINISH_DELAY) / FLASH;
    let done = (elapsed - FINISH_DELAY) / DONE;
    FinishPhase {
        sweep: keys(&[(0., 0.), (0.55, 1.)], swept, sweep_ease),
        line: keys(&[(0., 1.), (0.55, 1.), (1., 0.)], swept, sweep_ease),
        flash: keys(&[(0., 0.), (0.2, 1.), (1., 0.)], flashed, ease_out),
        check: keys(
            &[(0., 0.4), (0.12, 1.08), (0.2, 1.), (1., 1.)],
            done,
            ease_out,
        ),
        fade: keys(
            &[(0., 0.), (0.12, 1.), (0.75, 1.), (1., 0.)],
            done,
            ease_out,
        ),
    }
}

fn keys(frames: &[(f32, f32)], at: f32, timing: impl Fn(f32) -> f32) -> f32 {
    let (first, last) = (frames[0], frames[frames.len() - 1]);
    if at <= first.0 {
        return first.1;
    }
    for pair in frames.windows(2) {
        let ((from, a), (to, b)) = (pair[0], pair[1]);
        if at <= to {
            let x = if to > from {
                (at - from) / (to - from)
            } else {
                1.
            };
            return a + (b - a) * timing(x);
        }
    }
    last.1
}

fn ease_out(x: f32) -> f32 {
    cubic_bezier(0., 0., 0.58, 1., x)
}

fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let curve = |a: f32, b: f32, t: f32| {
        let u = 1. - t;
        3. * a * t * u * u + 3. * b * t * t * u + t * t * t
    };
    let x = x.clamp(0., 1.);
    let (mut low, mut high) = (0_f32, 1_f32);
    for _ in 0..24 {
        let mid = (low + high) / 2.;
        if curve(x1, x2, mid) < x {
            low = mid;
        } else {
            high = mid;
        }
    }
    curve(y1, y2, (low + high) / 2.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }
    #[test]
    fn pulse_peaks_at_35_percent_twice_then_stays_off() {
        assert!(close(pulse(0.), 0.));
        assert!(close(pulse(0.35 * PULSE), GLOW));
        assert!(close(pulse(PULSE + 0.35 * PULSE), GLOW));
        assert!(pulse(0.2) > 0. && pulse(0.2) < GLOW);
        assert!(pulse(0.8) > 0. && pulse(0.8) < GLOW);
        assert!(close(pulse(PULSE - 1e-4), 0.));
        for after in [2.2, 2.5, 3.3, 10.] {
            assert_eq!(pulse(after), 0., "{after}");
        }
    }

    #[test]
    fn finish_leaves_nothing_after_2_6_seconds() {
        let early = finish_phase(0.3);
        assert!(early.sweep > 0. && early.sweep < 1. && close(early.line, 1.));
        assert_eq!(early.fade, 0., "the ✓ waits for the sweep");
        let popped = finish_phase(FINISH_DELAY + 0.12 * DONE);
        assert!(close(popped.check, 1.08) && close(popped.fade, 1.));
        assert!(close(finish_phase(FINISH_DELAY + 0.2 * FLASH).flash, 1.));
        for at in [2.6, 2.7, 30.] {
            assert_eq!(finish_phase(at), FinishPhase::default(), "{at}");
        }
        let near = finish_phase(2.59);
        assert!(near.line == 0. && near.flash == 0. && near.fade < 0.02);
    }
    #[test]
    fn marquee_follows_the_perimeter_and_repeats_after_one_lap() {
        let rect = Bounds::from_corners(point(0., 0.), point(800., 120.));
        let points = outline(rect, 0., OUTLINE);
        assert_eq!(points.first(), Some(&(point(400., 0.), 0.)));
        assert_eq!(points.last(), Some(&(point(400., 0.), 1.)));
        for pair in points.windows(2) {
            let [(from, a), (to, b)] = [pair[0], pair[1]];
            assert!(from.x == to.x || from.y == to.y, "corner cut");
            let distance = ((to.x - from.x).powi(2) + (to.y - from.y).powi(2)).sqrt();
            assert!(close(distance, (b - a) * 1840.));
        }
        assert_eq!(
            marquee_segments(rect, 10., 0.),
            marquee_segments(rect, 10., 1.)
        );
        let lit = marquee_segments(rect, 10., 0.3);
        assert!(lit.len() > OUTLINE / 5 && lit.len() < outline(rect, 10., OUTLINE).len() / 2);
        assert!(lit.iter().any(|(_, _, opacity)| *opacity == 1.));
        assert!(
            marquee_segments(Bounds::from_corners(point(0., 0.), point(1., 1.)), 10., 0.)
                .is_empty()
        );
    }
}
