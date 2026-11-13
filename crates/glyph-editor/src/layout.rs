use crate::view::ViewId;

/// How a split lays out its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Side by side, a line between them.
    Vertical,
    /// One above the other.
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Left,
    Down,
    Up,
    Right,
}

/// A rectangle in whole units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    #[must_use]
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    const fn right(self) -> u32 {
        self.x + self.width
    }

    const fn bottom(self) -> u32 {
        self.y + self.height
    }
}

/// The space left between side-by-side (`vertical`) and between stacked
/// (`horizontal`) siblings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Gaps {
    pub vertical: u32,
    pub horizontal: u32,
}

/// The side of the square `candidates` lays the tree out in.
const UNIT: u32 = 65_536;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    View(ViewId),
    Split { axis: Axis, children: Vec<Self> },
}

/// A layout's tree with anything at its leaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shape<T> {
    Leaf(T),
    Split(Axis, Vec<Self>),
}

/// The views of the window as a tree of splits, children sharing their
/// parent's space equally.
///
/// Every view is a leaf once; a split has at least two children and none
/// of them is a split of its own axis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    root: Node,
}

impl Layout {
    pub(crate) const fn new(view: ViewId) -> Self {
        Self {
            root: Node::View(view),
        }
    }

    pub(crate) fn shape(&self) -> Shape<ViewId> {
        shape_of(&self.root)
    }

    /// The layout of `shape` with the invariants restored: splits without
    /// leaves dropped, one-child splits replaced by their child, splits
    /// merged into a parent of their axis. `None` without a leaf or with a
    /// view on two leaves.
    pub(crate) fn from_shape(shape: Shape<ViewId>) -> Option<Self> {
        let mut root = node_of(shape)?;
        normalize(&mut root);
        let layout = Self { root };
        let mut leaves = layout.leaves();
        leaves.sort_unstable();
        let count = leaves.len();
        leaves.dedup();
        (leaves.len() == count).then_some(layout)
    }

    /// In order: left to right, top to bottom within each split.
    #[must_use]
    pub fn leaves(&self) -> Vec<ViewId> {
        let mut leaves = Vec::new();
        collect(&self.root, &mut leaves);
        leaves
    }

    #[must_use]
    pub fn contains(&self, view: ViewId) -> bool {
        self.leaves().contains(&view)
    }

    /// Puts `new` right of (`Vertical`) or below (`Horizontal`) `at`: as
    /// its next sibling in a split of that axis, else in a new split with
    /// it. False when `at` is not a leaf.
    pub(crate) fn split(&mut self, at: ViewId, new: ViewId, axis: Axis) -> bool {
        split_in(&mut self.root, at, new, axis)
    }

    /// Drops `view`'s leaf and returns the view that takes its space: the
    /// last leaf of the sibling before it, else the first of the one
    /// after. `None`, and no change, when `view` is not a leaf or is the
    /// only one.
    pub(crate) fn remove(&mut self, view: ViewId) -> Option<ViewId> {
        let heir = remove_in(&mut self.root, view)?;
        normalize(&mut self.root);
        Some(heir)
    }

    /// Each leaf's part of `area` in leaf order. Siblings share their
    /// parent's length less the gaps between them in whole units, the
    /// remainder one unit each to the first; gaps that do not fit are 0.
    #[must_use]
    pub fn areas(&self, area: Area, gaps: Gaps) -> Vec<(ViewId, Area)> {
        let mut out = Vec::new();
        areas_in(&self.root, area, gaps, &mut out);
        out
    }

    /// The views whose area starts where `view`'s ends towards
    /// `direction` and overlaps it across, with the overlap, in leaf
    /// order.
    #[must_use]
    pub fn candidates(&self, view: ViewId, direction: Direction) -> Vec<(ViewId, u32)> {
        let areas = self.areas(Area::new(0, 0, UNIT, UNIT), Gaps::default());
        let Some(&(_, from)) = areas.iter().find(|(id, _)| *id == view) else {
            return Vec::new();
        };
        areas
            .iter()
            .filter(|(id, _)| *id != view)
            .filter_map(|&(id, to)| {
                let touches = match direction {
                    Direction::Left => to.right() == from.x,
                    Direction::Right => to.x == from.right(),
                    Direction::Up => to.bottom() == from.y,
                    Direction::Down => to.y == from.bottom(),
                };
                let overlap = match direction {
                    Direction::Left | Direction::Right => {
                        overlap((from.y, from.bottom()), (to.y, to.bottom()))
                    }
                    Direction::Up | Direction::Down => {
                        overlap((from.x, from.right()), (to.x, to.right()))
                    }
                };
                (touches && overlap > 0).then_some((id, overlap))
            })
            .collect()
    }

    /// The views touching the window's edge towards `direction`, in leaf
    /// order.
    #[must_use]
    pub fn on_edge(&self, direction: Direction) -> Vec<ViewId> {
        self.areas(Area::new(0, 0, UNIT, UNIT), Gaps::default())
            .into_iter()
            .filter(|(_, area)| match direction {
                Direction::Left => area.x == 0,
                Direction::Right => area.right() == UNIT,
                Direction::Up => area.y == 0,
                Direction::Down => area.bottom() == UNIT,
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// The leaf after `view`, the first after the last.
    #[must_use]
    pub fn next(&self, view: ViewId) -> Option<ViewId> {
        let leaves = self.leaves();
        let at = leaves.iter().position(|&id| id == view)?;
        Some(leaves[(at + 1) % leaves.len()])
    }
}

fn shape_of(node: &Node) -> Shape<ViewId> {
    match node {
        Node::View(view) => Shape::Leaf(*view),
        Node::Split { axis, children } => {
            Shape::Split(*axis, children.iter().map(shape_of).collect())
        }
    }
}

fn node_of(shape: Shape<ViewId>) -> Option<Node> {
    match shape {
        Shape::Leaf(view) => Some(Node::View(view)),
        Shape::Split(axis, children) => {
            let children: Vec<Node> = children.into_iter().filter_map(node_of).collect();
            (!children.is_empty()).then_some(Node::Split { axis, children })
        }
    }
}

fn overlap((a1, a2): (u32, u32), (b1, b2): (u32, u32)) -> u32 {
    a2.min(b2).saturating_sub(a1.max(b1))
}

fn collect(node: &Node, leaves: &mut Vec<ViewId>) {
    match node {
        Node::View(view) => leaves.push(*view),
        Node::Split { children, .. } => {
            for child in children {
                collect(child, leaves);
            }
        }
    }
}

fn first_leaf(node: &Node) -> ViewId {
    match node {
        Node::View(view) => *view,
        Node::Split { children, .. } => first_leaf(&children[0]),
    }
}

fn last_leaf(node: &Node) -> ViewId {
    match node {
        Node::View(view) => *view,
        Node::Split { children, .. } => last_leaf(&children[children.len() - 1]),
    }
}

fn is_leaf(node: &Node, view: ViewId) -> bool {
    matches!(node, Node::View(id) if *id == view)
}

fn split_in(node: &mut Node, at: ViewId, new: ViewId, axis: Axis) -> bool {
    match node {
        Node::View(view) if *view == at => {
            *node = Node::Split {
                axis,
                children: vec![Node::View(at), Node::View(new)],
            };
            true
        }
        Node::View(_) => false,
        Node::Split {
            axis: own,
            children,
        } => {
            if let Some(i) = children.iter().position(|child| is_leaf(child, at)) {
                if *own == axis {
                    children.insert(i + 1, Node::View(new));
                } else {
                    children[i] = Node::Split {
                        axis,
                        children: vec![Node::View(at), Node::View(new)],
                    };
                }
                return true;
            }
            children
                .iter_mut()
                .any(|child| split_in(child, at, new, axis))
        }
    }
}

fn remove_in(node: &mut Node, view: ViewId) -> Option<ViewId> {
    let Node::Split { children, .. } = node else {
        return None;
    };
    if let Some(i) = children.iter().position(|child| is_leaf(child, view)) {
        children.remove(i);
        return Some(if i > 0 {
            last_leaf(&children[i - 1])
        } else {
            first_leaf(&children[0])
        });
    }
    children.iter_mut().find_map(|child| remove_in(child, view))
}

/// Replaces one-child splits by their child and merges splits into a
/// parent of their axis.
fn normalize(node: &mut Node) {
    let Node::Split { axis, children } = node else {
        return;
    };
    let mut merged = Vec::with_capacity(children.len());
    for mut child in std::mem::take(children) {
        normalize(&mut child);
        match child {
            Node::Split {
                axis: inner,
                children: grand,
            } if inner == *axis => merged.extend(grand),
            other => merged.push(other),
        }
    }
    if merged.len() == 1 {
        if let Some(only) = merged.pop() {
            *node = only;
        }
    } else {
        *children = merged;
    }
}

fn areas_in(node: &Node, area: Area, gaps: Gaps, out: &mut Vec<(ViewId, Area)>) {
    let (axis, children) = match node {
        Node::View(view) => {
            out.push((*view, area));
            return;
        }
        Node::Split { axis, children } => (*axis, children),
    };
    let (length, gap) = match axis {
        Axis::Vertical => (area.width, gaps.vertical),
        Axis::Horizontal => (area.height, gaps.horizontal),
    };
    let n = u32::try_from(children.len()).unwrap_or(u32::MAX);
    let gaps_total = gap.saturating_mul(n - 1);
    let gap = if gaps_total > length { 0 } else { gap };
    let room = length - gap * (n - 1);
    let (share, extra) = (room / n, room % n);
    let mut at = match axis {
        Axis::Vertical => area.x,
        Axis::Horizontal => area.y,
    };
    for (i, child) in (0..n).zip(children) {
        let size = share + u32::from(i < extra);
        let part = match axis {
            Axis::Vertical => Area::new(at, area.y, size, area.height),
            Axis::Horizontal => Area::new(area.x, at, area.width, size),
        };
        areas_in(child, part, gaps, out);
        at += size + gap;
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const fn v(n: u32) -> ViewId {
        ViewId(n)
    }

    fn leaf(n: u32) -> Node {
        Node::View(v(n))
    }

    fn split(axis: Axis, children: Vec<Node>) -> Node {
        Node::Split { axis, children }
    }

    fn build(splits: &[(u32, u32, Axis)]) -> Layout {
        let mut layout = Layout::new(v(0));
        for &(at, new, axis) in splits {
            assert!(layout.split(v(at), v(new), axis), "{at} not a leaf");
        }
        layout
    }

    use Axis::{Horizontal as H, Vertical as V};

    #[test]
    fn a_split_of_the_same_axis_adds_a_sibling() {
        let layout = build(&[(0, 1, V), (1, 2, V)]);
        assert_eq!(layout.root, split(V, vec![leaf(0), leaf(1), leaf(2)]));
        let first = build(&[(0, 1, V), (0, 2, V)]);
        assert_eq!(first.leaves(), [v(0), v(2), v(1)]);
    }

    #[test]
    fn a_split_across_nests_a_new_split() {
        let layout = build(&[(0, 1, H), (1, 2, V)]);
        assert_eq!(
            layout.root,
            split(H, vec![leaf(0), split(V, vec![leaf(1), leaf(2)])])
        );
        let mut layout = layout;
        assert!(!layout.split(v(9), v(10), V));
    }

    #[test]
    fn remove_collapses_one_child_splits() {
        let mut layout = build(&[(0, 1, H), (1, 2, V), (2, 3, H)]);
        assert_eq!(layout.remove(v(2)), Some(v(3)));
        assert_eq!(
            layout.root,
            split(H, vec![leaf(0), split(V, vec![leaf(1), leaf(3)])])
        );
        assert_eq!(layout.remove(v(1)), Some(v(3)));
        assert_eq!(layout.root, split(H, vec![leaf(0), leaf(3)]));
        assert_eq!(layout.remove(v(3)), Some(v(0)));
        assert_eq!(layout.root, leaf(0));
        assert_eq!(layout.remove(v(0)), None);
        assert_eq!(layout.remove(v(7)), None);
    }

    #[test]
    fn remove_takes_the_last_leaf_before_else_the_first_after() {
        let mut before = build(&[(0, 1, V), (0, 2, H)]);
        assert_eq!(before.remove(v(1)), Some(v(2)));
        let mut after = build(&[(0, 1, V), (1, 2, H)]);
        assert_eq!(after.remove(v(0)), Some(v(1)));
    }

    #[test]
    fn a_collapsed_split_merges_into_its_parent_of_the_same_axis() {
        let mut layout = build(&[(0, 1, V), (1, 2, H), (2, 3, V)]);
        assert_eq!(
            layout.root,
            split(
                V,
                vec![
                    leaf(0),
                    split(H, vec![leaf(1), split(V, vec![leaf(2), leaf(3)])])
                ]
            )
        );
        assert_eq!(layout.remove(v(1)), Some(v(2)));
        assert_eq!(layout.root, split(V, vec![leaf(0), leaf(2), leaf(3)]));
    }

    #[test]
    fn areas_share_with_remainders_and_gaps() {
        let layout = build(&[(0, 1, V), (1, 2, V)]);
        let gaps = Gaps {
            vertical: 1,
            horizontal: 0,
        };
        assert_eq!(
            layout.areas(Area::new(10, 5, 12, 7), gaps),
            [
                (v(0), Area::new(10, 5, 4, 7)),
                (v(1), Area::new(15, 5, 3, 7)),
                (v(2), Area::new(19, 5, 3, 7)),
            ]
        );
        let nested = build(&[(0, 1, H), (1, 2, V)]);
        let gaps = Gaps {
            vertical: 2,
            horizontal: 1,
        };
        assert_eq!(
            nested.areas(Area::new(0, 0, 9, 10), gaps),
            [
                (v(0), Area::new(0, 0, 9, 5)),
                (v(1), Area::new(0, 6, 4, 4)),
                (v(2), Area::new(6, 6, 3, 4)),
            ]
        );
    }

    #[test]
    fn a_gap_that_does_not_fit_is_dropped() {
        let layout = build(&[(0, 1, V), (1, 2, V)]);
        let gaps = Gaps {
            vertical: 2,
            horizontal: 0,
        };
        assert_eq!(
            layout.areas(Area::new(0, 0, 3, 1), gaps),
            [
                (v(0), Area::new(0, 0, 1, 1)),
                (v(1), Area::new(1, 0, 1, 1)),
                (v(2), Area::new(2, 0, 1, 1)),
            ]
        );
        assert_eq!(
            Layout::new(v(0)).areas(Area::new(1, 2, 3, 4), gaps),
            [(v(0), Area::new(1, 2, 3, 4))]
        );
    }

    #[test]
    fn candidates_follow_the_geometry() {
        let layout = build(&[(0, 1, V), (1, 2, H), (2, 3, V)]);
        let half = UNIT / 2;
        let quarter = UNIT / 4;
        assert_eq!(
            layout.candidates(v(0), Direction::Right),
            [(v(1), half), (v(2), half)]
        );
        assert_eq!(layout.candidates(v(0), Direction::Left), []);
        assert_eq!(layout.candidates(v(0), Direction::Up), []);
        assert_eq!(layout.candidates(v(0), Direction::Down), []);
        assert_eq!(layout.candidates(v(1), Direction::Left), [(v(0), half)]);
        assert_eq!(
            layout.candidates(v(1), Direction::Down),
            [(v(2), quarter), (v(3), quarter)]
        );
        assert_eq!(layout.candidates(v(3), Direction::Up), [(v(1), quarter)]);
        assert_eq!(layout.candidates(v(3), Direction::Left), [(v(2), half)]);
        assert_eq!(layout.candidates(v(2), Direction::Left), [(v(0), half)]);
        assert_eq!(layout.candidates(v(3), Direction::Right), []);
        assert_eq!(layout.candidates(v(9), Direction::Right), []);
    }

    #[test]
    fn shapes_round_trip_and_are_normalized() {
        let layout = build(&[(0, 1, H), (1, 2, V), (2, 3, H)]);
        assert_eq!(Layout::from_shape(layout.shape()), Some(layout));
        let shape = Shape::Split(
            V,
            vec![
                Shape::Leaf(v(0)),
                Shape::Split(H, vec![]),
                Shape::Split(
                    H,
                    vec![Shape::Split(V, vec![Shape::Leaf(v(1)), Shape::Leaf(v(2))])],
                ),
            ],
        );
        let normalized = Layout::from_shape(shape).map(|layout| layout.root);
        assert_eq!(normalized, Some(split(V, vec![leaf(0), leaf(1), leaf(2)])));
        assert_eq!(Layout::from_shape(Shape::Split(V, vec![])), None);
        let twice = Shape::Split(H, vec![Shape::Leaf(v(4)), Shape::Leaf(v(4))]);
        assert_eq!(Layout::from_shape(twice), None);
        let one = Shape::Split(H, vec![Shape::Leaf(v(4))]);
        assert_eq!(Layout::from_shape(one), Some(Layout::new(v(4))));
    }

    #[test]
    fn next_wraps() {
        let layout = build(&[(0, 1, V), (0, 2, H)]);
        assert_eq!(layout.leaves(), [v(0), v(2), v(1)]);
        assert_eq!(layout.next(v(0)), Some(v(2)));
        assert_eq!(layout.next(v(2)), Some(v(1)));
        assert_eq!(layout.next(v(1)), Some(v(0)));
        assert_eq!(layout.next(v(5)), None);
        assert_eq!(Layout::new(v(0)).next(v(0)), Some(v(0)));
        assert!(layout.contains(v(2)) && !layout.contains(v(5)));
    }

    fn check(node: &Node, parent: Option<Axis>) -> Result<(), TestCaseError> {
        if let Node::Split { axis, children } = node {
            prop_assert!(children.len() >= 2);
            prop_assert_ne!(Some(*axis), parent);
            for child in children {
                check(child, Some(*axis))?;
            }
        }
        Ok(())
    }

    #[derive(Debug, Clone)]
    enum Op {
        Split(usize, bool),
        Remove(usize),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            2 => (any::<usize>(), any::<bool>()).prop_map(|(at, vertical)| Op::Split(at, vertical)),
            1 => any::<usize>().prop_map(Op::Remove),
        ]
    }

    proptest! {
        #[test]
        fn edits_keep_the_invariants_and_areas_tile(
            ops in prop::collection::vec(op(), 0..30),
            width in 0..400_u32,
            height in 0..300_u32,
            gap in 0..3_u32,
        ) {
            let mut layout = Layout::new(v(0));
            let mut views = vec![v(0)];
            let mut next = 1;
            for op in ops {
                match op {
                    Op::Split(at, vertical) => {
                        let at = views[at % views.len()];
                        let axis = if vertical { V } else { H };
                        prop_assert!(layout.split(at, v(next), axis));
                        views.push(v(next));
                        next += 1;
                    }
                    Op::Remove(at) => {
                        let at = views[at % views.len()];
                        let heir = layout.remove(at);
                        if views.len() == 1 {
                            prop_assert_eq!(heir, None);
                        } else {
                            views.retain(|&id| id != at);
                            prop_assert!(heir.is_some_and(|heir| views.contains(&heir)));
                        }
                    }
                }
                check(&layout.root, None)?;
                let mut leaves = layout.leaves();
                leaves.sort();
                let mut want = views.clone();
                want.sort();
                prop_assert_eq!(leaves, want);
            }
            let gaps = Gaps { vertical: gap, horizontal: gap };
            let whole = Area::new(3, 4, width, height);
            let areas = layout.areas(whole, gaps);
            prop_assert_eq!(areas.len(), views.len());
            let mut covered = 0_u64;
            for (n, &(_, a)) in areas.iter().enumerate() {
                prop_assert!(a.x >= whole.x && a.right() <= whole.right());
                prop_assert!(a.y >= whole.y && a.bottom() <= whole.bottom());
                covered += u64::from(a.width) * u64::from(a.height);
                for &(_, b) in &areas[n + 1..] {
                    let apart = a.right() <= b.x || b.right() <= a.x
                        || a.bottom() <= b.y || b.bottom() <= a.y;
                    prop_assert!(apart, "{a:?} overlaps {b:?}");
                }
            }
            let total = u64::from(width) * u64::from(height);
            prop_assert!(covered <= total);
            if gap == 0 {
                prop_assert_eq!(covered, total);
            }
        }
    }
}
