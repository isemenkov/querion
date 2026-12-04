#[allow(dead_code)]
mod common;

use common::text_and_edits;
use proptest::prelude::*;
use querion_core::{ChangeSet, Range, Selection};

fn selection(
    len: usize,
    seeds: &[(usize, usize)],
    primary: usize,
) -> Result<Selection, TestCaseError> {
    let ranges = seeds
        .iter()
        .map(|&(anchor, head)| Range::new(anchor % (len + 1), head % (len + 1)))
        .collect();
    Ok(Selection::new(ranges, primary % seeds.len())?)
}

fn check_normal(selection: &Selection) -> Result<(), TestCaseError> {
    prop_assert!(!selection.ranges().is_empty());
    prop_assert!(selection.primary_index() < selection.len());
    for pair in selection.ranges().windows(2) {
        let (a, b) = (pair[0], pair[1]);
        prop_assert!(a.from() <= b.from(), "{:?}", selection);
        let overlap = a.from() < b.to() && b.from() < a.to();
        prop_assert!(!overlap && a != b, "{:?}", selection);
    }
    let again = Selection::new(selection.ranges().to_vec(), selection.primary_index())?;
    prop_assert_eq!(&again, selection);
    Ok(())
}

proptest! {
    #[test]
    fn new_normalizes_and_covers_the_input(
        seeds in prop::collection::vec((0..24_usize, 0..24_usize), 1..8),
        primary in any::<usize>(),
    ) {
        let selection = selection(20, &seeds, primary)?;
        check_normal(&selection)?;
        let input = seeds[primary % seeds.len()];
        let input = Range::new(input.0 % 21, input.1 % 21);
        let primary = selection.primary();
        prop_assert!(primary.from() <= input.from() && input.to() <= primary.to());
        for &(anchor, head) in &seeds {
            let range = Range::new(anchor % 21, head % 21);
            let covered = selection
                .iter()
                .any(|out| out.from() <= range.from() && range.to() <= out.to());
            prop_assert!(covered, "{:?} not in {:?}", range, selection);
        }
    }

    #[test]
    fn map_gives_a_normal_selection_in_bounds(
        (_model, rope, edits) in text_and_edits(),
        seeds in prop::collection::vec((any::<usize>(), any::<usize>()), 1..8),
        primary in any::<usize>(),
    ) {
        let changes = ChangeSet::from_edits(rope.len_chars(), edits).unwrap();
        let selection = selection(rope.len_chars(), &seeds, primary)?;
        let mapped = selection.map(&changes);
        check_normal(&mapped)?;
        prop_assert!(mapped.is_within(changes.len_after()));
    }
}
