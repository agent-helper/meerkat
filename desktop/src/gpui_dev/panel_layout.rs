//! Geometry for the transient details panel; opening it never changes the saved split tree.
use super::{PANE_GAP, PaneAxis, PaneNode, Selection};
use gpui_kit::*;

pub(super) fn width(content: f32, preview: bool, remembered: Option<f32>) -> f32 {
    if preview {
        remembered
            .unwrap_or(content * 0.55)
            .clamp(360., (content - 360.).max(360.))
            .min(content)
    } else {
        (content * 0.45).clamp(360., 640.).min(content)
    }
}

pub(super) struct Popover {
    pub panes: Vec<(Selection, Bounds<Pixels>)>,
    pub left: bool,
    pub width: Pixels,
}

pub(super) fn popover(node: &PaneNode, selected: &Selection, extent: Size<Pixels>) -> Popover {
    let mut panes = Vec::new();
    collect(
        node,
        Bounds {
            origin: point(px(0.), px(0.)),
            size: extent,
        },
        &mut panes,
    );
    let selected_bounds = panes
        .iter()
        .find(|(key, _)| key == selected)
        .map(|(_, bounds)| *bounds)
        .unwrap_or(Bounds {
            origin: point(px(0.), px(0.)),
            size: extent,
        });
    let at_left = selected_bounds.left() <= px(0.5);
    let at_right = selected_bounds.right() >= extent.width - px(0.5);
    let left = at_right && !at_left;
    let shift = if at_left || at_right {
        px(0.)
    } else {
        selected_bounds.left()
    };
    // Keep the selected pane usable even when the window is narrower than the
    // usual 360-point panel plus 240-point pane minimum.
    let gap = px(14.).min(extent.width);
    let width = (extent.width - selected_bounds.size.width - gap)
        .max(px(360.))
        .min(px(640.))
        .min((extent.width - px(240.) - gap).max(px(0.)));
    for (key, bounds) in &mut panes {
        bounds.origin.x -= shift;
        if key == selected {
            if left {
                let right = bounds.right();
                bounds.origin.x = bounds.left().max(width + gap).min(right);
                bounds.size.width = right - bounds.left();
            } else {
                bounds.size.width = bounds
                    .size
                    .width
                    .min((extent.width - width - gap - bounds.left()).max(px(0.)));
            }
        }
    }
    Popover { panes, left, width }
}

fn collect(node: &PaneNode, bounds: Bounds<Pixels>, panes: &mut Vec<(Selection, Bounds<Pixels>)>) {
    match node {
        PaneNode::Pane(key) => panes.push((key.clone(), bounds)),
        PaneNode::Split { axis, ratio, a, b } => {
            let mut first = bounds;
            let mut second = bounds;
            if *axis == PaneAxis::Column {
                let available = (bounds.size.height - px(PANE_GAP)).max(px(0.));
                first.size.height = available * *ratio;
                second.origin.y += first.size.height + px(PANE_GAP);
                second.size.height = available * (1. - ratio);
            } else {
                let available = (bounds.size.width - px(PANE_GAP)).max(px(0.));
                first.size.width = available * *ratio;
                second.origin.x += first.size.width + px(PANE_GAP);
                second.size.width = available * (1. - ratio);
            }
            collect(a, first, panes);
            collect(b, second, panes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::sessions::DraftId;

    fn key(id: u64) -> Selection {
        Selection::Draft(DraftId(id))
    }
    fn row(a: PaneNode, b: PaneNode) -> PaneNode {
        PaneNode::Split {
            axis: PaneAxis::Row,
            ratio: 0.5,
            a: Box::new(a),
            b: Box::new(b),
        }
    }
    #[::core::prelude::v1::test]
    fn details_width_does_not_inherit_preview_resize() {
        assert_eq!(width(1000., false, Some(600.)), 450.);
        assert_eq!(width(2000., false, None), 640.);
        assert_eq!(width(1000., true, Some(600.)), 600.);
        assert_eq!(width(300., false, None), 300.);
    }
    #[::core::prelude::v1::test]
    fn panel_leaves_selected_pane_visible_on_either_side() {
        let tree = row(PaneNode::leaf(key(1)), PaneNode::leaf(key(2)));
        for selected in [key(1), key(2)] {
            let layout = popover(&tree, &selected, size(px(1000.), px(700.)));
            let pane = layout
                .panes
                .iter()
                .find(|(key, _)| key == &selected)
                .unwrap()
                .1;
            assert_eq!(layout.left, selected == key(2));
            if layout.left {
                assert!(pane.left() >= layout.width + px(14.));
            } else {
                assert!(pane.right() <= px(1000.) - layout.width - px(14.));
            }
            assert!(pane.size.width >= px(240.));
        }
    }
    #[::core::prelude::v1::test]
    fn middle_pane_shifts_into_view_without_changing_saved_tree() {
        let tree = row(
            row(PaneNode::leaf(key(1)), PaneNode::leaf(key(2))),
            PaneNode::leaf(key(3)),
        );
        let before = tree.clone();
        let layout = popover(&tree, &key(2), size(px(1200.), px(700.)));
        let pane = layout
            .panes
            .iter()
            .find(|(key, _)| key == &self::key(2))
            .unwrap()
            .1;
        assert!(!layout.left);
        assert_eq!(pane.left(), px(0.));
        assert!(pane.right() <= px(1200.) - layout.width - px(14.));
        assert_eq!(tree, before);
    }
}
