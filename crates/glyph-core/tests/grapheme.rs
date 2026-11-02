#[allow(dead_code)]
mod common;

use common::{grapheme_boundaries, text};
use glyph_core::grapheme::{
    is_grapheme_boundary, next_grapheme_boundary, nth_next_grapheme_boundary,
    nth_prev_grapheme_boundary, prev_grapheme_boundary, snap_to_grapheme_next,
    snap_to_grapheme_prev,
};
use proptest::prelude::*;

proptest! {
    #[test]
    fn boundaries_match_the_model((model, rope) in text()) {
        let slice = rope.slice(..);
        let expected = grapheme_boundaries(&model);
        let len = rope.len_chars();
        for idx in 0..=len {
            prop_assert_eq!(is_grapheme_boundary(slice, idx), expected.contains(&idx), "at {}", idx);
        }
    }

    #[test]
    fn steps_walk_the_boundaries_both_ways((model, rope) in text()) {
        let slice = rope.slice(..);
        let expected = grapheme_boundaries(&model);
        let len = rope.len_chars();
        for idx in 0..=len {
            let next = expected.iter().copied().find(|&b| b > idx).unwrap_or(len);
            let prev = expected.iter().copied().rev().find(|&b| b < idx).unwrap_or(0);
            prop_assert_eq!(next_grapheme_boundary(slice, idx), next, "next from {}", idx);
            prop_assert_eq!(prev_grapheme_boundary(slice, idx), prev, "prev from {}", idx);
        }
        let last = expected.len() - 1;
        for n in 0..=last + 1 {
            prop_assert_eq!(nth_next_grapheme_boundary(slice, 0, n), expected[n.min(last)]);
            prop_assert_eq!(
                nth_prev_grapheme_boundary(slice, len, n),
                expected[last.saturating_sub(n)]
            );
        }
    }

    #[test]
    fn snapping_lands_on_the_nearest_boundary((model, rope) in text()) {
        let slice = rope.slice(..);
        let expected = grapheme_boundaries(&model);
        for idx in 0..=rope.len_chars() {
            let up = expected.iter().copied().find(|&b| b >= idx);
            let down = expected.iter().copied().rev().find(|&b| b <= idx);
            prop_assert_eq!(Some(snap_to_grapheme_next(slice, idx)), up);
            prop_assert_eq!(Some(snap_to_grapheme_prev(slice, idx)), down);
        }
    }

    #[test]
    fn sub_slices_start_a_cluster((model, rope) in text(), seed in any::<usize>()) {
        let start = seed % (rope.len_chars() + 1);
        let slice = rope.slice(start..);
        let rest: String = model.chars().skip(start).collect();
        let expected = grapheme_boundaries(&rest);
        for idx in 0..=slice.len_chars() {
            prop_assert_eq!(is_grapheme_boundary(slice, idx), expected.contains(&idx), "at {}", idx);
        }
        let mut walked = vec![0];
        while let Some(&at) = walked.last().filter(|&&at| at < slice.len_chars()) {
            walked.push(next_grapheme_boundary(slice, at));
        }
        prop_assert_eq!(walked, expected);
    }
}
