//! `ut-ui`: toolkit-agnostic UI layout models.
//!
//! A real GUI toolkit (GTK, a custom wgpu-based renderer, whatever gets
//! chosen) sits above this crate and turns its output into actual pixels
//! and event handlers; nothing here imports a toolkit. Implemented so far:
//! [`Layout`], the pane split tree behind Section 4 "Panes" — horizontal/
//! vertical/nested splits, resizing, closing, and zoom — as pure data with
//! no rendering dependency, so `ut-session::Tab` can eventually hold one of
//! these instead of (or alongside) its flat pane list, and any renderer can
//! turn it into rectangles via [`Layout::rects`].
//!
//! Windows/tabs chrome, the command palette, and everything else under
//! Sections 4/20 that's genuinely toolkit-specific is future work.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Children side by side (a vertical divider line between them).
    Horizontal,
    /// Children stacked (a horizontal divider line between them).
    Vertical,
}

pub type PaneId = u64;

/// A pane split tree: either one pane, or a directional split of two or
/// more children, each with a ratio of the available space (ratios within
/// one `Split` always sum to 1.0).
#[derive(Debug, Clone, PartialEq)]
pub enum Layout {
    Leaf(PaneId),
    Split { direction: Direction, children: Vec<(Layout, f32)> },
}

/// An axis-aligned rectangle in whatever units the caller's `x/y/w/h` were in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Layout {
    pub fn leaf(id: PaneId) -> Self {
        Layout::Leaf(id)
    }

    /// Does this (sub)tree contain `id`?
    pub fn contains(&self, id: PaneId) -> bool {
        match self {
            Layout::Leaf(leaf_id) => *leaf_id == id,
            Layout::Split { children, .. } => children.iter().any(|(c, _)| c.contains(id)),
        }
    }

    /// Split the leaf `target` into two panes (`target` and `new_pane`),
    /// arranged along `direction`, each taking half the space `target` had.
    /// Returns `false` if `target` wasn't found.
    pub fn split(&mut self, target: PaneId, new_pane: PaneId, direction: Direction) -> bool {
        match self {
            Layout::Leaf(id) if *id == target => {
                *self = Layout::Split { direction, children: vec![(Layout::Leaf(target), 0.5), (Layout::Leaf(new_pane), 0.5)] };
                true
            }
            Layout::Leaf(_) => false,
            Layout::Split { children, .. } => children.iter_mut().any(|(c, _)| c.split(target, new_pane, direction)),
        }
    }

    /// Remove pane `target` from the tree, collapsing single-child splits
    /// and renormalizing sibling ratios. Returns `None` if the whole tree
    /// was just that one pane (nothing left — the caller must close the tab).
    pub fn close(self, target: PaneId) -> Option<Layout> {
        match self {
            Layout::Leaf(id) if id == target => None,
            Layout::Leaf(id) => Some(Layout::Leaf(id)),
            Layout::Split { direction, children } => {
                let mut kept: Vec<(Layout, f32)> = Vec::new();
                for (child, ratio) in children {
                    if let Some(c) = child.close(target) {
                        kept.push((c, ratio));
                    }
                }
                match kept.len() {
                    0 => None,
                    1 => Some(kept.into_iter().next().unwrap().0),
                    _ => {
                        let total: f32 = kept.iter().map(|(_, r)| r).sum();
                        let children = kept.into_iter().map(|(c, r)| (c, r / total)).collect();
                        Some(Layout::Split { direction, children })
                    }
                }
            }
        }
    }

    /// Set `target`'s ratio within its immediate parent split to
    /// `new_ratio` (clamped to a sane minimum), shrinking/growing its
    /// siblings proportionally so the split still sums to 1.0.
    pub fn resize(&mut self, target: PaneId, new_ratio: f32) -> bool {
        let new_ratio = new_ratio.clamp(0.05, 0.95);
        if let Layout::Split { children, .. } = self {
            if let Some(idx) = children.iter().position(|(c, _)| matches!(c, Layout::Leaf(id) if *id == target)) {
                let old_ratio = children[idx].1;
                let remaining_old: f32 = children.iter().enumerate().filter(|(i, _)| *i != idx).map(|(_, (_, r))| r).sum();
                let remaining_new = 1.0 - new_ratio;
                children[idx].1 = new_ratio;
                if remaining_old > 0.0 {
                    for (i, (_, r)) in children.iter_mut().enumerate() {
                        if i != idx {
                            *r = *r / remaining_old * remaining_new;
                        }
                    }
                }
                let _ = old_ratio;
                return true;
            }
            for (child, _) in children.iter_mut() {
                if child.resize(target, new_ratio) {
                    return true;
                }
            }
        }
        false
    }

    /// Compute each leaf's on-screen rectangle within the container `bounds`.
    pub fn rects(&self, bounds: Rect) -> Vec<(PaneId, Rect)> {
        match self {
            Layout::Leaf(id) => vec![(*id, bounds)],
            Layout::Split { direction, children } => {
                let mut out = Vec::new();
                let mut offset = 0.0;
                for (child, ratio) in children {
                    let child_bounds = match direction {
                        Direction::Horizontal => Rect { x: bounds.x + offset * bounds.w, y: bounds.y, w: ratio * bounds.w, h: bounds.h },
                        Direction::Vertical => Rect { x: bounds.x, y: bounds.y + offset * bounds.h, w: bounds.w, h: ratio * bounds.h },
                    };
                    out.extend(child.rects(child_bounds));
                    offset += ratio;
                }
                out
            }
        }
    }

    /// Every border between two neighbouring children of a split, so a
    /// front end can let the user drag it. `bounds` is the same container
    /// rectangle passed to [`Layout::rects`].
    pub fn dividers(&self, bounds: Rect) -> Vec<Divider> {
        let mut out = Vec::new();
        self.collect_dividers(bounds, &mut Vec::new(), &mut out);
        out
    }

    fn collect_dividers(&self, bounds: Rect, path: &mut Vec<usize>, out: &mut Vec<Divider>) {
        let Layout::Split { direction, children } = self else { return };
        let mut offset = 0.0;
        for (i, (child, ratio)) in children.iter().enumerate() {
            let child_bounds = match direction {
                Direction::Horizontal => Rect { x: bounds.x + offset * bounds.w, y: bounds.y, w: ratio * bounds.w, h: bounds.h },
                Direction::Vertical => Rect { x: bounds.x, y: bounds.y + offset * bounds.h, w: bounds.w, h: ratio * bounds.h },
            };
            offset += ratio;
            path.push(i);
            child.collect_dividers(child_bounds, path, out);
            path.pop();
            if i + 1 < children.len() {
                let at = match direction {
                    Direction::Horizontal => bounds.x + offset * bounds.w,
                    Direction::Vertical => bounds.y + offset * bounds.h,
                };
                out.push(Divider { path: path.clone(), index: i, direction: *direction, at, container: bounds });
            }
        }
    }

    /// Move a divider (from [`Layout::dividers`]) so it sits at `at` (an x
    /// coordinate for a side-by-side split, a y for a stacked one). Only the
    /// two children it separates change size; each keeps at least 5% of
    /// the split. Returns false if the divider no longer exists.
    pub fn move_divider(&mut self, divider: &Divider, at: f32) -> bool {
        let mut node = self;
        for &i in &divider.path {
            match node {
                Layout::Split { children, .. } if i < children.len() => node = &mut children[i].0,
                _ => return false,
            }
        }
        let Layout::Split { direction, children } = node else { return false };
        if *direction != divider.direction || divider.index + 1 >= children.len() {
            return false;
        }
        let (start, size) = match direction {
            Direction::Horizontal => (divider.container.x, divider.container.w),
            Direction::Vertical => (divider.container.y, divider.container.h),
        };
        if size <= 0.0 {
            return false;
        }
        let before: f32 = children[..divider.index].iter().map(|(_, r)| r).sum();
        let pair = children[divider.index].1 + children[divider.index + 1].1;
        let min = 0.05_f32.min(pair / 2.0);
        let first = ((at - start) / size - before).clamp(min, pair - min);
        children[divider.index].1 = first;
        children[divider.index + 1].1 = pair - first;
        true
    }

    /// Two panes trade places.
    pub fn swap(&mut self, a: PaneId, b: PaneId) {
        match self {
            Layout::Leaf(id) if *id == a => *id = b,
            Layout::Leaf(id) if *id == b => *id = a,
            Layout::Leaf(_) => {}
            Layout::Split { children, .. } => children.iter_mut().for_each(|(c, _)| c.swap(a, b)),
        }
    }

    /// Lay out `panes` in one of the ready-made arrangements.
    pub fn preset(preset: Preset, panes: &[PaneId]) -> Option<Layout> {
        let even = |direction, items: Vec<Layout>| {
            let share = 1.0 / items.len() as f32;
            Layout::Split { direction, children: items.into_iter().map(|l| (l, share)).collect() }
        };
        let leaves = |ids: &[PaneId]| ids.iter().map(|&id| Layout::Leaf(id)).collect::<Vec<_>>();
        match panes {
            [] => None,
            [one] => Some(Layout::Leaf(*one)),
            [first, rest @ ..] => Some(match preset {
                Preset::Columns => even(Direction::Horizontal, leaves(panes)),
                Preset::Rows => even(Direction::Vertical, leaves(panes)),
                Preset::MainLeft => {
                    let side = if rest.len() == 1 { Layout::Leaf(rest[0]) } else { even(Direction::Vertical, leaves(rest)) };
                    Layout::Split { direction: Direction::Horizontal, children: vec![(Layout::Leaf(*first), 0.6), (side, 0.4)] }
                }
                Preset::Grid => {
                    let per_row = (panes.len() as f32).sqrt().ceil() as usize;
                    let rows: Vec<Layout> = panes
                        .chunks(per_row)
                        .map(|r| if r.len() == 1 { Layout::Leaf(r[0]) } else { even(Direction::Horizontal, leaves(r)) })
                        .collect();
                    if rows.len() == 1 { rows.into_iter().next()? } else { even(Direction::Vertical, rows) }
                }
            }),
        }
    }

    /// The pane next to `from` on the given side: of those touching it
    /// that way, the one that shares the most edge with it.
    pub fn neighbour(&self, from: PaneId, side: Side) -> Option<PaneId> {
        let rects = self.rects(Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 });
        let me = rects.iter().find(|(id, _)| *id == from)?.1;
        let close = |a: f32, b: f32| (a - b).abs() < 0.001;
        let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| a1.min(b1) - a0.max(b0);
        rects
            .iter()
            .filter(|(id, _)| *id != from)
            .filter_map(|(id, r)| {
                let (touches, shared) = match side {
                    Side::Left => (close(r.x + r.w, me.x), overlap(r.y, r.y + r.h, me.y, me.y + me.h)),
                    Side::Right => (close(r.x, me.x + me.w), overlap(r.y, r.y + r.h, me.y, me.y + me.h)),
                    Side::Up => (close(r.y + r.h, me.y), overlap(r.x, r.x + r.w, me.x, me.x + me.w)),
                    Side::Down => (close(r.y, me.y + me.h), overlap(r.x, r.x + r.w, me.x, me.x + me.w)),
                };
                (touches && shared > 0.001).then_some((*id, shared))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }

    /// Move the border on `side` of `target` by `delta` (a share of the
    /// whole area; positive makes `target` larger). Returns false when
    /// that side is the edge of the window.
    pub fn grow(&mut self, target: PaneId, side: Side, delta: f32) -> bool {
        let whole = Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };
        let Some(me) = self.rects(whole).into_iter().find(|(id, _)| *id == target).map(|(_, r)| r) else { return false };
        let (direction, at, sign) = match side {
            Side::Left => (Direction::Horizontal, me.x, -1.0),
            Side::Right => (Direction::Horizontal, me.x + me.w, 1.0),
            Side::Up => (Direction::Vertical, me.y, -1.0),
            Side::Down => (Direction::Vertical, me.y + me.h, 1.0),
        };
        let divider = self.dividers(whole).into_iter().find(|d| {
            d.direction == direction && (d.at - at).abs() < 0.001 && {
                let c = d.container;
                me.x >= c.x - 0.001 && me.y >= c.y - 0.001 && me.x + me.w <= c.x + c.w + 0.001 && me.y + me.h <= c.y + c.h + 0.001
            }
        });
        divider.is_some_and(|d| self.move_divider(&d, at + sign * delta))
    }

    pub fn leaves(&self) -> Vec<PaneId> {
        match self {
            Layout::Leaf(id) => vec![*id],
            Layout::Split { children, .. } => children.iter().flat_map(|(c, _)| c.leaves()).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

/// Ready-made pane arrangements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Columns,
    Rows,
    /// One large pane with the others stacked beside it.
    MainLeft,
    Grid,
}

/// A draggable border between two children of a split.
#[derive(Debug, Clone, PartialEq)]
pub struct Divider {
    /// Child indices from the root down to the split this divider is in.
    pub path: Vec<usize>,
    /// The divider sits between child `index` and child `index + 1`.
    pub index: usize,
    pub direction: Direction,
    /// Where it is: an x for a side-by-side split, a y for a stacked one.
    pub at: f32,
    /// The rectangle of the split it belongs to.
    pub container: Rect,
}

/// A layout plus optional "zoomed" state: while zoomed, [`effective_layout`]
/// returns a single-leaf layout for the zoomed pane, but the real
/// multi-pane `layout` is preserved underneath for when it's un-zoomed
/// ("Zoom current pane" / "Maximize current pane").
///
/// [`effective_layout`]: LayoutState::effective_layout
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutState {
    pub layout: Layout,
    pub zoomed: Option<PaneId>,
}

impl LayoutState {
    pub fn new(layout: Layout) -> Self {
        LayoutState { layout, zoomed: None }
    }

    pub fn zoom(&mut self, pane: PaneId) -> bool {
        if self.layout.contains(pane) {
            self.zoomed = Some(pane);
            true
        } else {
            false
        }
    }

    pub fn unzoom(&mut self) {
        self.zoomed = None;
    }

    pub fn effective_layout(&self) -> Layout {
        match self.zoomed {
            Some(id) if self.layout.contains(id) => Layout::Leaf(id),
            _ => self.layout.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_turns_leaf_into_two_panes() {
        let mut layout = Layout::leaf(1);
        assert!(layout.split(1, 2, Direction::Horizontal));
        assert_eq!(layout.leaves(), vec![1, 2]);
    }

    #[test]
    fn split_targets_nested_leaf() {
        let mut layout = Layout::leaf(1);
        layout.split(1, 2, Direction::Horizontal);
        assert!(layout.split(2, 3, Direction::Vertical));
        assert_eq!(layout.leaves(), vec![1, 2, 3]);
    }

    #[test]
    fn split_missing_target_returns_false() {
        let mut layout = Layout::leaf(1);
        assert!(!layout.split(99, 2, Direction::Horizontal));
    }

    #[test]
    fn close_last_pane_returns_none() {
        let layout = Layout::leaf(1);
        assert_eq!(layout.close(1), None);
    }

    #[test]
    fn close_collapses_two_child_split() {
        let mut layout = Layout::leaf(1);
        layout.split(1, 2, Direction::Horizontal);
        let result = layout.close(2).unwrap();
        assert_eq!(result, Layout::Leaf(1));
    }

    #[test]
    fn close_renormalizes_remaining_ratios() {
        let mut layout = Layout::leaf(1);
        layout.split(1, 2, Direction::Horizontal);
        layout.split(2, 3, Direction::Horizontal);
        // now: Split[ (1, .5), Split[(2,.5),(3,.5)] * .5 ]
        let result = layout.close(1).unwrap();
        // whatever remains should sum ratios to ~1.0 at top level
        if let Layout::Split { children, .. } = &result {
            let total: f32 = children.iter().map(|(_, r)| r).sum();
            assert!((total - 1.0).abs() < 0.001);
        }
        assert_eq!(result.leaves(), vec![2, 3]);
    }

    #[test]
    fn resize_adjusts_target_and_siblings() {
        let mut layout = Layout::leaf(1);
        layout.split(1, 2, Direction::Horizontal);
        assert!(layout.resize(1, 0.8));
        if let Layout::Split { children, .. } = &layout {
            assert!((children[0].1 - 0.8).abs() < 0.001);
            assert!((children[1].1 - 0.2).abs() < 0.001);
        } else {
            panic!("expected split");
        }
    }

    #[test]
    fn rects_split_horizontal_divides_width() {
        let mut layout = Layout::leaf(1);
        layout.split(1, 2, Direction::Horizontal);
        let rects = layout.rects(Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 });
        let r1 = rects.iter().find(|(id, _)| *id == 1).unwrap().1;
        let r2 = rects.iter().find(|(id, _)| *id == 2).unwrap().1;
        assert_eq!(r1.w, 50.0);
        assert_eq!(r2.w, 50.0);
        assert_eq!(r1.x, 0.0);
        assert_eq!(r2.x, 50.0);
        assert_eq!(r1.h, 50.0);
    }

    #[test]
    fn rects_split_vertical_divides_height() {
        let mut layout = Layout::leaf(1);
        layout.split(1, 2, Direction::Vertical);
        let rects = layout.rects(Rect { x: 0.0, y: 0.0, w: 100.0, h: 40.0 });
        let r1 = rects.iter().find(|(id, _)| *id == 1).unwrap().1;
        let r2 = rects.iter().find(|(id, _)| *id == 2).unwrap().1;
        assert_eq!(r1.h, 20.0);
        assert_eq!(r2.h, 20.0);
        assert_eq!(r2.y, 20.0);
    }

    #[test]
    fn zoom_shows_single_pane_layout() {
        let mut layout = Layout::leaf(1);
        layout.split(1, 2, Direction::Horizontal);
        let mut state = LayoutState::new(layout);
        assert!(state.zoom(2));
        assert_eq!(state.effective_layout(), Layout::Leaf(2));
        state.unzoom();
        assert_eq!(state.effective_layout().leaves(), vec![1, 2]);
    }

    #[test]
    fn zoom_unknown_pane_fails() {
        let layout = Layout::leaf(1);
        let mut state = LayoutState::new(layout);
        assert!(!state.zoom(99));
        assert!(state.zoomed.is_none());
    }

    #[test]
    fn dividers_can_be_dragged() {
        let mut layout = Layout::leaf(1);
        layout.split(1, 2, Direction::Horizontal);
        let bounds = Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        let dividers = layout.dividers(bounds);
        assert_eq!(dividers.len(), 1);
        assert!((dividers[0].at - 50.0).abs() < 0.01);
        assert!(layout.move_divider(&dividers[0], 30.0));
        let rects = layout.rects(bounds);
        assert!((rects[0].1.w - 30.0).abs() < 0.01);
        assert!((rects[1].1.w - 70.0).abs() < 0.01);
        // Can't be dragged past the edge.
        assert!(layout.move_divider(&dividers[0], -10.0));
        assert!(layout.rects(bounds)[0].1.w >= 4.9);
    }

    #[test]
    fn nested_dividers_are_found() {
        let mut layout = Layout::leaf(1);
        layout.split(1, 2, Direction::Horizontal);
        layout.split(2, 3, Direction::Vertical);
        let dividers = layout.dividers(Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 });
        assert_eq!(dividers.len(), 2);
        assert!(dividers.iter().any(|d| d.direction == Direction::Vertical && (d.at - 25.0).abs() < 0.01));
    }

    #[test]
    fn neighbours_and_swapping() {
        let mut l = Layout::preset(Preset::MainLeft, &[1, 2, 3]).unwrap();
        assert_eq!(l.neighbour(1, Side::Left), None);
        assert_eq!(l.neighbour(2, Side::Left), Some(1));
        assert_eq!(l.neighbour(2, Side::Down), Some(3));
        l.swap(1, 3);
        assert_eq!(l.leaves(), [3, 2, 1]);
    }

    #[test]
    fn presets_fill_the_window() {
        for preset in [Preset::Columns, Preset::Rows, Preset::MainLeft, Preset::Grid] {
            for n in 1..=7u64 {
                let ids: Vec<u64> = (1..=n).collect();
                let l = Layout::preset(preset, &ids).unwrap();
                assert_eq!(l.leaves(), ids);
                let area: f32 = l.rects(Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }).iter().map(|(_, r)| r.w * r.h).sum();
                assert!((area - 1.0).abs() < 0.01, "{preset:?} with {n}");
            }
        }
        assert_eq!(Layout::preset(Preset::Grid, &[]), None);
    }

    #[test]
    fn growing_moves_the_border_on_that_side() {
        let mut l = Layout::preset(Preset::Columns, &[1, 2]).unwrap();
        assert!(l.grow(1, Side::Right, 0.1));
        let r = l.rects(Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 });
        assert!((r[0].1.w - 0.6).abs() < 0.01);
        assert!(!l.grow(1, Side::Left, 0.1));
    }
}
