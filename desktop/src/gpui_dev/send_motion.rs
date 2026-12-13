//! A local submission moves into its actual laid-out bubble. Layout and scroll
//! geometry stay at their final positions; only prepaint is translated.
use gpui_kit::*;
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(super) struct Flight(Rc<FlightState>);
struct FlightState {
    text: String,
    after: Option<u64>,
    origin: Point<Pixels>,
    clip: Option<Bounds<Pixels>>,
    submitted: Instant,
    started: Cell<Option<Instant>>,
    row: Cell<Option<u64>>,
    finished: Cell<bool>,
}
impl Flight {
    pub(super) fn new(
        text: String,
        after: Option<u64>,
        origin: Point<Pixels>,
        clip: Option<Bounds<Pixels>>,
    ) -> Self {
        Self(Rc::new(FlightState {
            text,
            after,
            origin,
            clip,
            submitted: Instant::now(),
            started: Cell::new(None),
            row: Cell::new(None),
            finished: Cell::new(false),
        }))
    }
    pub(super) fn expired(&self) -> bool {
        self.0.finished.get() || self.0.submitted.elapsed() > Duration::from_secs(2)
    }
    pub(super) fn matches(&self, id: u64, text: &str) -> bool {
        if self.expired() || self.0.after.is_some_and(|after| id <= after) || text != self.0.text {
            return false;
        }
        match self.0.row.get() {
            Some(row) => row == id,
            None => {
                self.0.row.set(Some(id));
                true
            }
        }
    }
    fn offset(&self, bounds: Bounds<Pixels>, window: &Window, cx: &App) -> Point<Pixels> {
        if self.expired() || cx.reduce_motion() || !window.is_visible() {
            self.0.finished.set(true);
            return Point::default();
        }
        let now = Instant::now();
        let started = self.0.started.get().unwrap_or_else(|| {
            self.0.started.set(Some(now));
            now
        });
        let remaining = remaining(now.duration_since(started));
        if remaining == 0. {
            self.0.finished.set(true);
        } else {
            window.request_animation_frame();
        }
        (self.0.origin - bounds.origin) * remaining
    }
}
fn remaining(elapsed: Duration) -> f32 {
    (1. - (elapsed.as_secs_f32() / 0.28).min(1.)).powi(3)
}

pub(super) fn bubble(child: AnyElement, flight: Option<Flight>) -> impl IntoElement {
    MovingBubble {
        child: Some(child),
        flight,
    }
}
struct MovingBubble {
    child: Option<AnyElement>,
    flight: Option<Flight>,
}
impl Element for MovingBubble {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.as_mut().unwrap().request_layout(window, cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let offset = self
            .flight
            .as_ref()
            .map(|flight| flight.offset(bounds, window, cx))
            .unwrap_or_default();
        if !offset.is_zero() {
            let clip = self
                .flight
                .as_ref()
                .and_then(|flight| flight.0.clip)
                .map(|bounds| ContentMask { bounds });
            window.defer_draw(
                self.child.take().unwrap(),
                window.element_offset() + offset,
                0,
                clip,
            );
        } else {
            self.child.as_mut().unwrap().prepaint(window, cx);
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            child.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn only_submitted_new_message_animates_once() {
        let flight = Flight::new("hello".into(), Some(10), Point::default(), None);
        assert!(!flight.matches(10, "hello"));
        assert!(!flight.matches(11, "other"));
        assert!(flight.matches(11, "hello"));
        assert!(!flight.matches(12, "hello"));
        flight.0.finished.set(true);
        assert!(!flight.matches(11, "hello"));
    }
    #[::core::prelude::v1::test]
    fn flight_settles_without_overshoot() {
        assert_eq!(remaining(Duration::ZERO), 1.);
        assert!(remaining(Duration::from_millis(140)) > 0.);
        assert_eq!(remaining(Duration::from_millis(280)), 0.);
        assert_eq!(remaining(Duration::from_secs(1)), 0.);
    }
}
