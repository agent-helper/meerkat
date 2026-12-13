//! A tab's panes: a split tree. Leaves are the panes' selections; a split divides its area
//! between `a` (left / top) and `b`, `ratio` being `a`'s share. Pure data, independent of the UI toolkit.

use super::Selection;

/// The narrowest share a split leaves either side; dividers stop there.
pub const MIN_RATIO: f32 = 0.15;
pub const MAX_RATIO: f32 = 0.85;
/// Distance from a split's midpoint at which a dragged divider snaps, in logical points.
pub const DIVIDER_CENTER_SNAP: f32 = 8.;
/// How far one keyboard nudge moves a divider.
const NUDGE_STEP: f32 = 0.05;
const EPS: f32 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Side by side: `a` is on the left.
    Row,
    /// Stacked: `a` is on top.
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    A,
    B,
}

/// The way from the root to a split: `A` / `B` at each level.
pub type SplitPath = Vec<Half>;

#[derive(Clone, Debug, PartialEq)]
pub enum PaneNode {
    Pane(Selection),
    Split {
        axis: Axis,
        ratio: f32,
        a: Box<PaneNode>,
        b: Box<PaneNode>,
    },
}

/// Where a pane sits in the unit square.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneRect {
    pub pane: Selection,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl PaneNode {
    pub fn leaf(pane: Selection) -> Self {
        Self::Pane(pane)
    }

    /// The panes left to right, top to bottom.
    pub fn panes(&self) -> Vec<Selection> {
        match self {
            Self::Pane(p) => vec![p.clone()],
            Self::Split { a, b, .. } => {
                let mut out = a.panes();
                out.extend(b.panes());
                out
            }
        }
    }

    pub fn contains(&self, pane: &Selection) -> bool {
        match self {
            Self::Pane(p) => p == pane,
            Self::Split { a, b, .. } => a.contains(pane) || b.contains(pane),
        }
    }

    /// Splits `target` in two, `new` taking the `side` half.
    pub fn split_at(&self, target: &Selection, new: Selection, side: Side) -> Self {
        match self {
            Self::Pane(p) if p == target => {
                let axis = match side {
                    Side::Left | Side::Right => Axis::Row,
                    Side::Top | Side::Bottom => Axis::Column,
                };
                let first = matches!(side, Side::Left | Side::Top);
                let (old, fresh) = (self.clone(), Self::Pane(new));
                let (a, b) = if first { (fresh, old) } else { (old, fresh) };
                Self::Split {
                    axis,
                    ratio: 0.5,
                    a: Box::new(a),
                    b: Box::new(b),
                }
            }
            Self::Pane(_) => self.clone(),
            Self::Split { axis, ratio, a, b } => Self::Split {
                axis: *axis,
                ratio: *ratio,
                a: Box::new(a.split_at(target, new.clone(), side)),
                b: Box::new(b.split_at(target, new, side)),
            },
        }
    }

    /// Inserts an intact split tree beside a leaf.
    pub fn insert_at(&self, target: &Selection, tree: Self, side: Side) -> Self {
        match self {
            Self::Pane(p) if p == target => {
                let axis = match side {
                    Side::Left | Side::Right => Axis::Row,
                    _ => Axis::Column,
                };
                let (a, b) = if matches!(side, Side::Left | Side::Top) {
                    (tree, self.clone())
                } else {
                    (self.clone(), tree)
                };
                Self::Split {
                    axis,
                    ratio: 0.5,
                    a: Box::new(a),
                    b: Box::new(b),
                }
            }
            Self::Pane(_) => self.clone(),
            Self::Split { axis, ratio, a, b } => Self::Split {
                axis: *axis,
                ratio: *ratio,
                a: Box::new(a.insert_at(target, tree.clone(), side)),
                b: Box::new(b.insert_at(target, tree, side)),
            },
        }
    }

    /// Takes `pane` out; its sibling takes the split's place. `None` once nothing is left.
    pub fn remove(&self, pane: &Selection) -> Option<Self> {
        match self {
            Self::Pane(p) => (p != pane).then(|| self.clone()),
            Self::Split { axis, ratio, a, b } => match (a.remove(pane), b.remove(pane)) {
                (None, b) => b,
                (a, None) => a,
                (Some(a), Some(b)) => Some(Self::Split {
                    axis: *axis,
                    ratio: *ratio,
                    a: Box::new(a),
                    b: Box::new(b),
                }),
            },
        }
    }

    /// The pane to select once `pane` is closed: the first pane of the half beside it.
    pub fn sibling_of(&self, pane: &Selection) -> Option<Selection> {
        let Self::Split { a, b, .. } = self else {
            return None;
        };
        match (a.as_ref(), b.as_ref()) {
            (Self::Pane(p), _) if p == pane => b.panes().into_iter().next(),
            (_, Self::Pane(p)) if p == pane => a.panes().into_iter().next(),
            _ if a.contains(pane) => a.sibling_of(pane),
            _ => b.sibling_of(pane),
        }
    }

    pub fn replace(&self, from: &Selection, to: Selection) -> Self {
        match self {
            Self::Pane(p) if p == from => Self::Pane(to),
            Self::Pane(_) => self.clone(),
            Self::Split { axis, ratio, a, b } => Self::Split {
                axis: *axis,
                ratio: *ratio,
                a: Box::new(a.replace(from, to.clone())),
                b: Box::new(b.replace(from, to)),
            },
        }
    }

    /// Sets the ratio of the split at `path`, clamped to `MIN_RATIO..=MAX_RATIO`.
    pub fn set_ratio(&self, path: &[Half], ratio: f32) -> Self {
        let Self::Split {
            axis,
            ratio: current,
            a,
            b,
        } = self
        else {
            return self.clone();
        };
        match path.split_first() {
            None => Self::Split {
                axis: *axis,
                ratio: ratio.clamp(MIN_RATIO, MAX_RATIO),
                a: a.clone(),
                b: b.clone(),
            },
            Some((step, rest)) => {
                let (a, b) = match step {
                    Half::A => (Box::new(a.set_ratio(rest, ratio)), b.clone()),
                    Half::B => (a.clone(), Box::new(b.set_ratio(rest, ratio))),
                };
                Self::Split {
                    axis: *axis,
                    ratio: *current,
                    a,
                    b,
                }
            }
        }
    }

    /// Where each pane sits in the unit square.
    pub fn rects(&self) -> Vec<PaneRect> {
        let mut out = Vec::new();
        self.collect(
            0.0,
            0.0,
            1.0,
            1.0,
            &mut Vec::new(),
            &mut out,
            &mut Vec::new(),
        );
        out
    }

    /// Every split's area in the unit square, for dragging its divider.
    #[cfg(test)]
    pub fn split_paths(&self) -> Vec<(SplitPath, Axis, PaneRect)> {
        let mut splits = Vec::new();
        self.collect(
            0.0,
            0.0,
            1.0,
            1.0,
            &mut Vec::new(),
            &mut Vec::new(),
            &mut splits,
        );
        splits
    }

    #[allow(clippy::too_many_arguments)]
    fn collect(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        path: &mut SplitPath,
        panes: &mut Vec<PaneRect>,
        splits: &mut Vec<(SplitPath, Axis, PaneRect)>,
    ) {
        match self {
            Self::Pane(p) => panes.push(PaneRect {
                pane: p.clone(),
                x,
                y,
                w,
                h,
            }),
            Self::Split { axis, ratio, a, b } => {
                // The split's own area stands in a `PaneRect` whose pane is its first leaf.
                splits.push((
                    path.clone(),
                    *axis,
                    PaneRect {
                        pane: self.panes().remove(0),
                        x,
                        y,
                        w,
                        h,
                    },
                ));
                let ((ax, ay, aw, ah), (bx, by, bw, bh)) = match axis {
                    Axis::Row => {
                        let wa = w * ratio;
                        ((x, y, wa, h), (x + wa, y, w - wa, h))
                    }
                    Axis::Column => {
                        let ha = h * ratio;
                        ((x, y, w, ha), (x, y + ha, w, h - ha))
                    }
                };
                path.push(Half::A);
                a.collect(ax, ay, aw, ah, path, panes, splits);
                path.pop();
                path.push(Half::B);
                b.collect(bx, by, bw, bh, path, panes, splits);
                path.pop();
            }
        }
    }

    /// The pane next to `pane` toward `dir`, as terminals step between splits: of the panes
    /// whose edge touches that side, the one sharing the most of it (then the nearest to its
    /// middle). `None` at the window's edge: no wrapping.
    pub fn neighbor(&self, pane: &Selection, dir: Dir) -> Option<Selection> {
        let all = self.rects();
        let from = all.iter().find(|r| &r.pane == pane)?;
        let across = matches!(dir, Dir::Left | Dir::Right);
        let edge = match dir {
            Dir::Left => from.x,
            Dir::Right => from.x + from.w,
            Dir::Up => from.y,
            Dir::Down => from.y + from.h,
        };
        let mut best: Option<(&Selection, f32, f32)> = None;
        for r in all.iter().filter(|r| &r.pane != pane) {
            let near = match dir {
                Dir::Left => r.x + r.w,
                Dir::Right => r.x,
                Dir::Up => r.y + r.h,
                Dir::Down => r.y,
            };
            if (near - edge).abs() > EPS {
                continue;
            }
            let (a0, a1, b0, b1) = if across {
                (from.y, from.y + from.h, r.y, r.y + r.h)
            } else {
                (from.x, from.x + from.w, r.x, r.x + r.w)
            };
            let overlap = a1.min(b1) - a0.max(b0);
            if overlap <= EPS {
                continue;
            }
            let gap = (((a0 + a1) - (b0 + b1)) / 2.0).abs();
            let better = match best {
                None => true,
                Some((_, bo, bg)) => {
                    overlap > bo + EPS || ((overlap - bo).abs() <= EPS && gap < bg)
                }
            };
            if better {
                best = Some((&r.pane, overlap, gap));
            }
        }
        best.map(|(p, _, _)| p.clone())
    }

    /// Moves the divider nearest `pane` that runs across `dir` one step toward `dir`, as
    /// tmux's resize-pane: the innermost split of that axis holding the pane. Unchanged when
    /// there is none; the ratio stops at `MIN_RATIO` / `MAX_RATIO`.
    pub fn nudge(&self, pane: &Selection, dir: Dir) -> Self {
        let want = match dir {
            Dir::Left | Dir::Right => Axis::Row,
            Dir::Up | Dir::Down => Axis::Column,
        };
        let sign = if matches!(dir, Dir::Right | Dir::Down) {
            1.0
        } else {
            -1.0
        };
        let mut path: SplitPath = Vec::new();
        let mut found: Option<(SplitPath, f32)> = None;
        let mut node = self;
        while let Self::Split { axis, ratio, a, b } = node {
            let half = if a.contains(pane) {
                Half::A
            } else if b.contains(pane) {
                Half::B
            } else {
                return self.clone();
            };
            if *axis == want {
                found = Some((path.clone(), *ratio));
            }
            path.push(half);
            node = if half == Half::A { a } else { b };
        }
        match (node, found) {
            (Self::Pane(p), Some((at, ratio))) if p == pane => {
                self.set_ratio(&at, ratio + sign * NUDGE_STEP)
            }
            _ => self.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::sessions::DraftId;

    fn k(n: u64) -> Selection {
        Selection::Draft(DraftId(n))
    }
    fn leaf(n: u64) -> PaneNode {
        PaneNode::leaf(k(n))
    }
    fn split(axis: Axis, a: PaneNode, b: PaneNode, ratio: f32) -> PaneNode {
        PaneNode::Split {
            axis,
            ratio,
            a: Box::new(a),
            b: Box::new(b),
        }
    }
    fn row(a: PaneNode, b: PaneNode, ratio: f32) -> PaneNode {
        split(Axis::Row, a, b, ratio)
    }
    fn column(a: PaneNode, b: PaneNode, ratio: f32) -> PaneNode {
        split(Axis::Column, a, b, ratio)
    }
    fn ratio_of(n: &PaneNode) -> f32 {
        match n {
            PaneNode::Split { ratio, .. } => *ratio,
            PaneNode::Pane(_) => panic!("not a split"),
        }
    }
    /// a | (b over c)
    fn three() -> PaneNode {
        row(leaf(1), column(leaf(2), leaf(3), 0.5), 0.5)
    }

    #[test]
    fn split_at_right_puts_the_new_pane_after_the_target() {
        assert_eq!(
            leaf(1).split_at(&k(1), k(2), Side::Right),
            row(leaf(1), leaf(2), 0.5)
        );
    }

    #[test]
    fn split_at_top_puts_the_new_pane_first_in_a_column() {
        assert_eq!(
            leaf(1).split_at(&k(1), k(2), Side::Top),
            column(leaf(2), leaf(1), 0.5)
        );
    }

    #[test]
    fn split_at_only_replaces_the_target() {
        let out = row(leaf(1), leaf(2), 0.5).split_at(&k(2), k(3), Side::Bottom);
        let PaneNode::Split { a, .. } = &out else {
            panic!("not a split");
        };
        assert_eq!(**a, leaf(1));
        assert_eq!(out.panes(), vec![k(1), k(2), k(3)]);
    }

    #[test]
    fn remove_pane_lets_the_sibling_take_its_place() {
        let tree = row(leaf(1), column(leaf(2), leaf(3), 0.5), 0.3);
        assert_eq!(tree.remove(&k(2)), Some(row(leaf(1), leaf(3), 0.3)));
        assert_eq!(leaf(1).remove(&k(1)), None);
        let tree = row(leaf(1), leaf(2), 0.5);
        assert_eq!(tree.remove(&k(9)), Some(tree.clone()));
    }

    #[test]
    fn replace_renames_one_pane() {
        assert_eq!(
            row(leaf(1), leaf(2), 0.5).replace(&k(2), k(9)),
            row(leaf(1), leaf(9), 0.5)
        );
    }

    #[test]
    fn set_ratio_clamps() {
        let tree = row(leaf(1), column(leaf(2), leaf(3), 0.5), 0.5);
        assert_eq!(ratio_of(&tree.set_ratio(&[], 0.95)), 0.85);
        assert_eq!(ratio_of(&tree.set_ratio(&[], 0.05)), 0.15);
        assert_eq!(
            tree.set_ratio(&[Half::B], 0.3),
            row(leaf(1), column(leaf(2), leaf(3), 0.3), 0.5)
        );
    }

    #[test]
    fn rects_follow_the_ratios() {
        let out = row(leaf(1), leaf(2), 0.3).rects();
        let want = [(k(1), 0.0, 0.0, 0.3, 1.0), (k(2), 0.3, 0.0, 0.7, 1.0)];
        assert_eq!(out.len(), 2);
        for (r, (pane, x, y, w, h)) in out.iter().zip(want) {
            assert_eq!(r.pane, pane);
            for (got, exp) in [(r.x, x), (r.y, y), (r.w, w), (r.h, h)] {
                assert!((got - exp).abs() < 1e-6, "{got} != {exp}");
            }
        }
    }

    #[test]
    fn sibling_of_gives_the_first_pane_next_to_the_one_closed() {
        let tree = three();
        assert_eq!(tree.sibling_of(&k(1)), Some(k(2)));
        assert_eq!(tree.sibling_of(&k(3)), Some(k(2)));
        assert_eq!(tree.sibling_of(&k(2)), Some(k(3)));
        assert_eq!(leaf(1).sibling_of(&k(1)), None);
    }

    #[test]
    fn neighbor_steps_by_direction_and_stops_at_the_edge() {
        let t = three();
        assert_eq!(t.neighbor(&k(1), Dir::Right), Some(k(2)));
        assert_eq!(t.neighbor(&k(2), Dir::Down), Some(k(3)));
        assert_eq!(t.neighbor(&k(3), Dir::Up), Some(k(2)));
        assert_eq!(t.neighbor(&k(3), Dir::Left), Some(k(1)));
        assert_eq!(t.neighbor(&k(1), Dir::Left), None);
        assert_eq!(t.neighbor(&k(2), Dir::Up), None);
        assert_eq!(leaf(1).neighbor(&k(1), Dir::Right), None);
    }

    #[test]
    fn neighbor_prefers_the_pane_sharing_more_of_the_edge() {
        let l = row(column(leaf(1), leaf(2), 0.7), leaf(3), 0.5);
        assert_eq!(l.neighbor(&k(3), Dir::Left), Some(k(1)));
    }

    #[test]
    fn nudge_moves_the_innermost_divider_of_that_direction() {
        let t = three();
        let right = t.nudge(&k(3), Dir::Right);
        assert!((ratio_of(&right) - 0.55).abs() < 1e-6);
        let down = t.nudge(&k(3), Dir::Down);
        let PaneNode::Split { b, a, .. } = &down else {
            panic!("not a split");
        };
        assert!((ratio_of(b) - 0.55).abs() < 1e-6);
        assert_eq!(ratio_of(&down), 0.5);
        assert_eq!(**a, leaf(1));
        let PaneNode::Split { b: rb, .. } = &right else {
            panic!("not a split");
        };
        assert_eq!(**rb, column(leaf(2), leaf(3), 0.5));
        assert_eq!(t.nudge(&k(1), Dir::Up), t);
        assert_eq!(leaf(1).nudge(&k(1), Dir::Left), leaf(1));
    }

    #[test]
    fn nudge_stops_at_the_clamp() {
        let mut l = three();
        for _ in 0..20 {
            l = l.nudge(&k(1), Dir::Left);
        }
        assert_eq!(ratio_of(&l), 0.15);
    }

    #[test]
    fn split_paths_give_each_divider_its_area() {
        let t = row(leaf(1), column(leaf(2), leaf(3), 0.5), 0.4);
        let paths = t.split_paths();
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0].0, Vec::<Half>::new());
        assert_eq!(paths[1].0, vec![Half::B]);
        assert_eq!(paths[1].1, Axis::Column);
        assert!((paths[1].2.x - 0.4).abs() < 1e-6 && (paths[1].2.w - 0.6).abs() < 1e-6);
    }
}
