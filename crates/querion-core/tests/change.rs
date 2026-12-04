#[allow(dead_code)]
mod common;

use common::{model_apply, text_and_edits, text_and_two_edits};
use proptest::prelude::*;
use querion_core::{Assoc, ChangeSet, Edit, Operation, Rope};

const ASSOCS: [Assoc; 2] = [Assoc::Before, Assoc::After];

fn applied(rope: &Rope, changes: &ChangeSet) -> Result<Rope, TestCaseError> {
    let mut rope = rope.clone();
    changes.apply(&mut rope)?;
    Ok(rope)
}

fn check_canonical(changes: &ChangeSet) -> Result<(), TestCaseError> {
    let ops: Vec<_> = changes.ops().collect();
    let mut before = 0;
    let mut after = 0;
    for op in &ops {
        match *op {
            Operation::Retain(n) => {
                prop_assert!(n > 0);
                before += n;
                after += n;
            }
            Operation::Delete(n) => {
                prop_assert!(n > 0);
                before += n;
            }
            Operation::Insert(text) => {
                prop_assert!(!text.is_empty());
                after += text.chars().count();
            }
        }
    }
    for pair in ops.windows(2) {
        let same_kind = std::mem::discriminant(&pair[0]) == std::mem::discriminant(&pair[1]);
        prop_assert!(!same_kind, "{:?}", ops);
        let delete_then_insert = matches!(pair, [Operation::Delete(_), Operation::Insert(_)]);
        prop_assert!(!delete_then_insert, "{:?}", ops);
    }
    prop_assert_eq!(before, changes.len_before());
    prop_assert_eq!(after, changes.len_after());
    Ok(())
}

/// Old-text spans `[from, to]` replaced by the change set, endpoints included.
fn replaced_spans(changes: &ChangeSet) -> Vec<(usize, usize)> {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0;
    let mut open = false;
    for op in changes.ops() {
        match op {
            Operation::Retain(n) => {
                pos += n;
                open = false;
            }
            Operation::Delete(_) | Operation::Insert(_) => {
                if !open {
                    spans.push((pos, pos));
                    open = true;
                }
                if let Operation::Delete(n) = op {
                    pos += n;
                }
                if let Some(span) = spans.last_mut() {
                    span.1 = pos;
                }
            }
        }
    }
    spans
}

proptest! {
    #[test]
    fn apply_matches_the_model((model, rope, edits) in text_and_edits()) {
        let expected = model_apply(&model, &edits);
        let changes = ChangeSet::from_edits(rope.len_chars(), edits).unwrap();
        check_canonical(&changes)?;
        prop_assert_eq!(changes.len_after(), expected.chars().count());
        prop_assert_eq!(applied(&rope, &changes)?.to_string(), expected);
    }

    #[test]
    fn inverse_restores_the_text((_model, rope, edits) in text_and_edits()) {
        let changes = ChangeSet::from_edits(rope.len_chars(), edits).unwrap();
        let inverse = changes.invert(rope.slice(..)).unwrap();
        check_canonical(&inverse)?;
        prop_assert_eq!(applied(&applied(&rope, &changes)?, &inverse)?, rope);
    }

    #[test]
    fn compose_equals_sequential_apply((_model, rope, first, second) in text_and_two_edits()) {
        let a = ChangeSet::from_edits(rope.len_chars(), first).unwrap();
        let b = ChangeSet::from_edits(a.len_after(), second).unwrap();
        let composed = a.compose(&b).unwrap();
        check_canonical(&composed)?;
        prop_assert_eq!(applied(&rope, &composed)?, applied(&applied(&rope, &a)?, &b)?);
    }

    #[test]
    fn inverse_of_compose_restores_the_text((_model, rope, first, second) in text_and_two_edits()) {
        let a = ChangeSet::from_edits(rope.len_chars(), first).unwrap();
        let b = ChangeSet::from_edits(a.len_after(), second).unwrap();
        let composed = a.compose(&b).unwrap();
        let inverse = composed.invert(rope.slice(..)).unwrap();
        prop_assert_eq!(applied(&applied(&rope, &composed)?, &inverse)?, rope);
    }

    #[test]
    fn map_pos_is_monotonic_and_bounded((_model, rope, edits) in text_and_edits()) {
        let changes = ChangeSet::from_edits(rope.len_chars(), edits).unwrap();
        let mut previous = [0, 0];
        for pos in 0..=changes.len_before() + 1 {
            let before = changes.map_pos(pos, Assoc::Before);
            let after = changes.map_pos(pos, Assoc::After);
            prop_assert!(before <= after, "at {}", pos);
            prop_assert!(after <= changes.len_after(), "at {}", pos);
            prop_assert!(previous[0] <= before && previous[1] <= after, "at {}", pos);
            previous = [before, after];
        }
    }

    #[test]
    fn map_through_compose_outside_replaced_spans(
        (_model, rope, first, second) in text_and_two_edits()
    ) {
        let a = ChangeSet::from_edits(rope.len_chars(), first).unwrap();
        let b = ChangeSet::from_edits(a.len_after(), second).unwrap();
        let composed = a.compose(&b).unwrap();
        let spans = replaced_spans(&composed);
        let outside = |pos: usize| spans.iter().all(|&(from, to)| pos < from || pos > to);
        for pos in (0..=rope.len_chars()).filter(|&pos| outside(pos)) {
            for assoc in ASSOCS {
                prop_assert_eq!(
                    composed.map_pos(pos, assoc),
                    b.map_pos(a.map_pos(pos, assoc), assoc),
                    "{} {:?}", pos, assoc
                );
            }
        }
    }

    #[test]
    fn map_positions_agrees_with_map_pos(
        (_model, rope, edits) in text_and_edits(),
        seeds in prop::collection::vec((any::<usize>(), any::<bool>()), 0..16),
    ) {
        let changes = ChangeSet::from_edits(rope.len_chars(), edits).unwrap();
        let mut positions: Vec<_> = seeds
            .iter()
            .map(|&(seed, after)| {
                let assoc = if after { Assoc::After } else { Assoc::Before };
                (seed % (changes.len_before() + 2), assoc)
            })
            .collect();
        let expected: Vec<_> = positions
            .iter()
            .map(|&(pos, assoc)| (changes.map_pos(pos, assoc), assoc))
            .collect();
        let mut sorted = positions.clone();
        sorted.sort_unstable_by_key(|&(pos, _)| pos);
        let sorted_expected: Vec<_> = sorted
            .iter()
            .map(|&(pos, assoc)| (changes.map_pos(pos, assoc), assoc))
            .collect();
        changes.map_positions(&mut positions);
        prop_assert_eq!(positions, expected);
        changes.map_positions(&mut sorted);
        prop_assert_eq!(sorted, sorted_expected);
    }
}

#[test]
fn inserts_and_deletes_at_one_point_merge() {
    let changes = ChangeSet::from_edits(
        4,
        [
            Edit::delete(0, 2),
            Edit::insert(2, "x"),
            Edit::insert(2, "y"),
            Edit::delete(2, 3),
        ],
    )
    .unwrap();
    let mut rope = Rope::from_str("abcd");
    changes.apply(&mut rope).unwrap();
    assert_eq!(rope, "xyd");
    assert_eq!(
        changes.ops().collect::<Vec<_>>(),
        [
            Operation::Insert("xy"),
            Operation::Delete(3),
            Operation::Retain(1)
        ]
    );
}
