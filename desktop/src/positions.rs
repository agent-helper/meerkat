//! Window placement independent of the UI toolkit and native monitor enumeration.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPosition {
    pub monitor: String,
    /// Offset from the work area's top-left, in logical points.
    pub offset: [f32; 2],
}

#[derive(Clone, Debug)]
pub struct Monitor {
    pub id: String,
    /// Work area in native desktop coordinates (points on macOS, pixels on Windows).
    pub origin: [f32; 2],
    pub size: [f32; 2],
    /// Native desktop coordinate units per logical point.
    pub scale: f32,
}

pub fn capture(position: [f32; 2], monitors: &[Monitor]) -> Option<WindowPosition> {
    let monitor = monitors
        .iter()
        .min_by(|a, b| distance(position, a).total_cmp(&distance(position, b)))?;
    Some(WindowPosition {
        monitor: monitor.id.clone(),
        offset: std::array::from_fn(|i| (position[i] - monitor.origin[i]) / monitor.scale),
    })
}

fn distance(position: [f32; 2], monitor: &Monitor) -> f32 {
    (0..2)
        .map(|i| {
            let nearest = position[i].clamp(monitor.origin[i], monitor.origin[i] + monitor.size[i]);
            (position[i] - nearest).powi(2)
        })
        .sum()
}

/// The saved monitor, or the first one when it is gone or nothing was saved.
fn target<'a>(saved: Option<&WindowPosition>, monitors: &'a [Monitor]) -> Option<&'a Monitor> {
    saved
        .and_then(|saved| monitors.iter().find(|m| m.id == saved.monitor))
        .or_else(|| monitors.first())
}

pub fn restore(saved: &WindowPosition, size: [f32; 2], monitors: &[Monitor]) -> Option<[f32; 2]> {
    let monitor = target(Some(saved), monitors)?;
    Some(std::array::from_fn(|i| {
        let available = (monitor.size[i] - size[i] * monitor.scale).max(0.);
        monitor.origin[i] + (saved.offset[i] * monitor.scale).clamp(0., available)
    }))
}

/// Shrinks a size in logical points to the work area of the monitor `restore` chooses.
pub fn fit(size: [f32; 2], saved: Option<&WindowPosition>, monitors: &[Monitor]) -> [f32; 2] {
    match target(saved, monitors) {
        Some(monitor) => std::array::from_fn(|i| size[i].min(monitor.size[i] / monitor.scale)),
        None => size,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKind {
    Desktop,
    Settings,
    Main,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowSnapshot {
    pub position: [f32; 2],
    pub size: [f32; 2],
    pub scale: f32,
}
