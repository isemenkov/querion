use std::error::Error;
use std::fmt;

use crate::change::{Assoc, ChangeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionError {
    Empty,
    PrimaryOutOfRange { index: usize, len: usize },
}

impl fmt::Display for SelectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Empty => write!(f, "a selection needs at least one range"),
            Self::PrimaryOutOfRange { index, len } => {
                write!(
                    f,
                    "primary range {index} does not exist (the selection has {len} ranges)"
                )
            }
        }
    }
}

impl Error for SelectionError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Forward,
    Backward,
}

/// Chars between the gap indices `anchor` and `head`; empty when they are
/// equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Range {
    pub anchor: usize,
    pub head: usize,
}

impl Range {
    #[must_use]
    pub const fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    #[must_use]
    pub const fn point(pos: usize) -> Self {
        Self::new(pos, pos)
    }

    #[must_use]
    pub fn from(&self) -> usize {
        self.anchor.min(self.head)
    }

    #[must_use]
    pub fn to(&self) -> usize {
        self.anchor.max(self.head)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.to() - self.from()
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// `Forward` for an empty range.
    #[must_use]
    pub const fn direction(&self) -> Direction {
        if self.head < self.anchor {
            Direction::Backward
        } else {
            Direction::Forward
        }
    }

    /// Whether the char at `pos` is inside; never true for an empty range.
    #[must_use]
    pub fn contains(&self, pos: usize) -> bool {
        self.from() <= pos && pos < self.to()
    }

    fn with_direction(from: usize, to: usize, direction: Direction) -> Self {
        match direction {
            Direction::Forward => Self::new(from, to),
            Direction::Backward => Self::new(to, from),
        }
    }

    fn merges_with(&self, other: &Self) -> bool {
        (self.from() < other.to() && other.from() < self.to()) || self == other
    }
}

/// Non-empty list of ranges with one primary.
///
/// Normal form: sorted by `from`; overlapping ranges, an empty range strictly
/// inside another and empty ranges at one point are merged. Touching ranges
/// stay separate.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Selection {
    ranges: Vec<Range>,
    primary: usize,
}

impl Selection {
    #[must_use]
    pub fn point(pos: usize) -> Self {
        Self::single(pos, pos)
    }

    #[must_use]
    pub fn single(anchor: usize, head: usize) -> Self {
        Self {
            ranges: vec![Range::new(anchor, head)],
            primary: 0,
        }
    }

    /// # Errors
    ///
    /// `Empty` without ranges, `PrimaryOutOfRange` if `primary` is not an
    /// index into `ranges`.
    pub fn new(ranges: Vec<Range>, primary: usize) -> Result<Self, SelectionError> {
        if ranges.is_empty() {
            return Err(SelectionError::Empty);
        }
        if primary >= ranges.len() {
            return Err(SelectionError::PrimaryOutOfRange {
                index: primary,
                len: ranges.len(),
            });
        }
        Ok(Self::normalized(ranges, primary))
    }

    #[must_use]
    pub fn ranges(&self) -> &[Range] {
        &self.ranges
    }

    #[must_use]
    pub fn primary(&self) -> Range {
        self.ranges[self.primary]
    }

    #[must_use]
    pub const fn primary_index(&self) -> usize {
        self.primary
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.ranges.len()
    }

    /// Always false: a selection has at least one range.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Range> {
        self.ranges.iter()
    }

    #[must_use]
    pub fn transform(&self, f: impl FnMut(Range) -> Range) -> Self {
        Self::normalized(self.ranges.iter().copied().map(f).collect(), self.primary)
    }

    #[must_use]
    pub fn is_within(&self, len: usize) -> bool {
        self.ranges.iter().all(|range| range.to() <= len)
    }

    /// A cursor maps with `After`, so text typed at it goes before it. A
    /// range keeps text inserted at its edges outside, unless the range was
    /// replaced as a whole: then it covers the new text.
    #[must_use]
    pub fn map(&self, changes: &ChangeSet) -> Self {
        let mut positions = Vec::with_capacity(self.ranges.len() * 4);
        for range in &self.ranges {
            if range.is_empty() {
                positions.push((range.head, Assoc::After));
            } else {
                positions.extend([
                    (range.from(), Assoc::After),
                    (range.to(), Assoc::Before),
                    (range.from(), Assoc::Before),
                    (range.to(), Assoc::After),
                ]);
            }
        }
        changes.map_positions(&mut positions);
        let mut mapped = positions.iter().map(|&(pos, _)| pos);
        let ranges = self
            .ranges
            .iter()
            .map(|range| {
                if range.is_empty() {
                    let pos = mapped.next().unwrap_or_default();
                    return Range::point(pos);
                }
                let mut next = || mapped.next().unwrap_or_default();
                let (inner_from, inner_to, outer_from, outer_to) = (next(), next(), next(), next());
                let (from, to) = if inner_from < inner_to {
                    (inner_from, inner_to)
                } else {
                    (outer_from, outer_to)
                };
                Range::with_direction(from, to, range.direction())
            })
            .collect();
        Self::normalized(ranges, self.primary)
    }

    fn normalized(ranges: Vec<Range>, primary: usize) -> Self {
        let mut tagged: Vec<(Range, bool)> = ranges
            .into_iter()
            .enumerate()
            .map(|(idx, range)| (range, idx == primary))
            .collect();
        tagged.sort_by_key(|(range, _)| (range.from(), range.to(), range.anchor));
        let mut merged: Vec<(Range, bool)> = Vec::with_capacity(tagged.len());
        for (range, is_primary) in tagged {
            match merged.last_mut() {
                Some((last, last_primary)) if last.merges_with(&range) => {
                    let direction = if range.to() > last.to() {
                        range.direction()
                    } else {
                        last.direction()
                    };
                    *last =
                        Range::with_direction(last.from(), last.to().max(range.to()), direction);
                    *last_primary |= is_primary;
                }
                _ => merged.push((range, is_primary)),
            }
        }
        let primary = merged
            .iter()
            .position(|&(_, is_primary)| is_primary)
            .unwrap_or_default();
        Self {
            ranges: merged.into_iter().map(|(range, _)| range).collect(),
            primary,
        }
    }
}

impl<'a> IntoIterator for &'a Selection {
    type Item = &'a Range;
    type IntoIter = std::slice::Iter<'a, Range>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::Edit;

    fn sel(ranges: &[(usize, usize)], primary: usize) -> Selection {
        let ranges = ranges.iter().map(|&(a, h)| Range::new(a, h)).collect();
        Selection::new(ranges, primary).unwrap()
    }

    fn pairs(selection: &Selection) -> Vec<(usize, usize)> {
        selection.iter().map(|r| (r.anchor, r.head)).collect()
    }

    #[test]
    fn range_accessors() {
        let range = Range::new(5, 2);
        assert_eq!((range.from(), range.to(), range.len()), (2, 5, 3));
        assert_eq!(range.direction(), Direction::Backward);
        assert_eq!(Range::new(2, 5).direction(), Direction::Forward);
        assert_eq!(Range::point(3).direction(), Direction::Forward);
        assert!(!range.is_empty());
        assert!(Range::point(3).is_empty());
        assert!(range.contains(2) && range.contains(4));
        assert!(!range.contains(1) && !range.contains(5));
        assert!(!Range::point(3).contains(3));
    }

    #[test]
    fn bad_input_is_an_error() {
        assert_eq!(Selection::new(vec![], 0), Err(SelectionError::Empty));
        assert_eq!(
            Selection::new(vec![Range::point(0), Range::point(1)], 2),
            Err(SelectionError::PrimaryOutOfRange { index: 2, len: 2 })
        );
    }

    #[test]
    fn single_and_point() {
        let single = Selection::single(4, 1);
        assert_eq!(pairs(&single), [(4, 1)]);
        assert_eq!(single.primary(), Range::new(4, 1));
        assert_eq!((single.len(), single.primary_index()), (1, 0));
        assert!(!single.is_empty());
        assert_eq!(Selection::point(3), sel(&[(3, 3)], 0));
    }

    #[test]
    fn overlapping_ranges_merge_and_the_primary_follows() {
        let selection = sel(&[(8, 9), (0, 3), (2, 5)], 1);
        assert_eq!(pairs(&selection), [(0, 5), (8, 9)]);
        assert_eq!(selection.primary_index(), 0);
        let selection = sel(&[(8, 9), (0, 3), (2, 5)], 2);
        assert_eq!(selection.primary_index(), 0);
        let selection = sel(&[(8, 9), (0, 3), (2, 5)], 0);
        assert_eq!(selection.primary_index(), 1);
        assert_eq!(selection.primary(), Range::new(8, 9));
    }

    #[test]
    fn cursors_inside_merge_at_edges_do_not() {
        assert_eq!(pairs(&sel(&[(1, 4), (2, 2)], 1)), [(1, 4)]);
        assert_eq!(
            pairs(&sel(&[(1, 4), (1, 1), (4, 4)], 0)),
            [(1, 1), (1, 4), (4, 4)]
        );
        assert_eq!(pairs(&sel(&[(3, 3), (3, 3)], 1)), [(3, 3)]);
        assert_eq!(pairs(&sel(&[(3, 3), (2, 2)], 0)), [(2, 2), (3, 3)]);
    }

    #[test]
    fn touching_ranges_stay_apart() {
        assert_eq!(pairs(&sel(&[(2, 4), (0, 2)], 0)), [(0, 2), (2, 4)]);
    }

    #[test]
    fn merged_direction_follows_the_larger_end() {
        assert_eq!(pairs(&sel(&[(0, 3), (5, 2)], 0)), [(5, 0)]);
        assert_eq!(pairs(&sel(&[(3, 0), (2, 5)], 0)), [(0, 5)]);
        assert_eq!(pairs(&sel(&[(6, 0), (2, 5)], 0)), [(6, 0)]);
        assert_eq!(pairs(&sel(&[(0, 6), (5, 2)], 1)), [(0, 6)]);
        assert_eq!(pairs(&sel(&[(0, 4), (4, 2)], 0)), [(0, 4)]);
        assert_eq!(pairs(&sel(&[(4, 0), (2, 4)], 0)), [(4, 0)]);
    }

    #[test]
    fn transform_renormalizes() {
        let selection = sel(&[(0, 1), (4, 5)], 1).transform(|r| Range::new(r.anchor, 6));
        assert_eq!(pairs(&selection), [(0, 6)]);
        assert_eq!(selection.primary_index(), 0);
    }

    #[test]
    fn within_bounds() {
        let selection = sel(&[(0, 1), (4, 2)], 0);
        assert!(selection.is_within(4));
        assert!(!selection.is_within(3));
    }

    fn mapped(selection: &Selection, len: usize, edits: Vec<Edit>) -> Vec<(usize, usize)> {
        pairs(&selection.map(&ChangeSet::from_edits(len, edits).unwrap()))
    }

    #[test]
    fn cursors_move_past_inserted_text() {
        let selection = sel(&[(1, 1), (3, 3), (5, 5)], 0);
        assert_eq!(
            mapped(&selection, 6, vec![Edit::insert(3, "ab")]),
            [(1, 1), (5, 5), (7, 7)]
        );
    }

    #[test]
    fn insert_at_range_edges_stays_outside() {
        let selection = sel(&[(2, 4)], 0);
        let edits = vec![Edit::insert(2, "x"), Edit::insert(4, "yz")];
        assert_eq!(mapped(&selection, 6, edits), [(3, 5)]);
        let backward = sel(&[(4, 2)], 0);
        let edits = vec![Edit::insert(2, "x"), Edit::insert(4, "yz")];
        assert_eq!(mapped(&backward, 6, edits), [(5, 3)]);
    }

    #[test]
    fn range_replaced_as_a_whole_covers_the_new_text() {
        let selection = sel(&[(5, 2)], 0);
        assert_eq!(
            mapped(&selection, 6, vec![Edit::replace(2, 5, "abcd")]),
            [(6, 2)]
        );
        assert_eq!(
            mapped(&selection, 6, vec![Edit::replace(1, 6, "ab")]),
            [(3, 1)]
        );
    }

    #[test]
    fn deleted_range_becomes_a_cursor() {
        let selection = sel(&[(2, 4)], 0);
        assert_eq!(mapped(&selection, 6, vec![Edit::delete(1, 5)]), [(1, 1)]);
    }

    #[test]
    fn collapsed_ranges_merge() {
        let selection = sel(&[(1, 2), (3, 4)], 1);
        let mapped = selection.map(&ChangeSet::from_edits(6, [Edit::delete(1, 4)]).unwrap());
        assert_eq!(pairs(&mapped), [(1, 1)]);
        assert_eq!(mapped.primary_index(), 0);
    }

    #[test]
    fn errors_name_their_numbers() {
        let text = SelectionError::PrimaryOutOfRange { index: 7, len: 3 }.to_string();
        assert!(text.contains('7') && text.contains('3'), "{text}");
        assert_ne!(SelectionError::Empty.to_string(), "");
    }
}
