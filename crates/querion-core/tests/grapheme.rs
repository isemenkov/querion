#[allow(dead_code)]
mod common;

use common::{grapheme_boundaries, text};
use proptest::prelude::*;
use querion_core::Rope;
use querion_core::grapheme::{
    SCAN_CAP, is_grapheme_boundary, next_grapheme_boundary, nth_next_grapheme_boundary,
    nth_prev_grapheme_boundary, prev_grapheme_boundary, snap_to_grapheme_next,
    snap_to_grapheme_prev,
};
use unicode_segmentation::UnicodeSegmentation;

/// The boundaries the module's rules give, as char indices: the UAX #29
/// ones, and each first char start at or after a multiple of `SCAN_CAP`
/// bytes with no UAX #29 boundary after the char start `SCAN_CAP` bytes
/// before it. Without long regional indicator runs.
fn capped_boundaries(text: &str) -> Vec<usize> {
    let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    let uax: Vec<usize> = text.grapheme_indices(true).map(|(at, _)| at).collect();
    let mut bytes = uax.clone();
    bytes.push(text.len());
    for k in 1..=text.len() / SCAN_CAP {
        let Some(&point) = starts.iter().find(|&&at| at >= k * SCAN_CAP) else {
            continue;
        };
        let window = starts
            .iter()
            .copied()
            .rfind(|&at| at <= point - SCAN_CAP)
            .unwrap_or(0);
        if !uax.iter().any(|&at| window < at && at <= point) {
            bytes.push(point);
        }
    }
    bytes.sort_unstable();
    bytes.dedup();
    bytes
        .into_iter()
        .map(|byte| starts.partition_point(|&at| at < byte))
        .collect()
}

fn assert_steps_follow(text: &str) {
    let rope = Rope::from_str(text);
    let slice = rope.slice(..);
    let expected = capped_boundaries(text);
    let len = rope.len_chars();
    for idx in 0..=len {
        assert_eq!(
            is_grapheme_boundary(slice, idx),
            expected.binary_search(&idx).is_ok(),
            "{} bytes, char {idx}",
            text.len()
        );
    }
    let mut forward = vec![0];
    while let Some(&at) = forward.last().filter(|&&at| at < len) {
        forward.push(next_grapheme_boundary(slice, at));
    }
    assert_eq!(forward, expected, "{} bytes forward", text.len());
    let mut backward = vec![len];
    while let Some(&at) = backward.last().filter(|&&at| at > 0) {
        backward.push(prev_grapheme_boundary(slice, at));
    }
    backward.reverse();
    assert_eq!(backward, expected, "{} bytes backward", text.len());
    for k in 1..=text.len() / SCAN_CAP {
        let near = slice.byte_to_char(k * SCAN_CAP);
        for idx in near.saturating_sub(2)..=(near + 2).min(len) {
            let next = expected.iter().copied().find(|&b| b > idx).unwrap_or(len);
            let prev = expected.iter().copied().rfind(|&b| b < idx).unwrap_or(0);
            assert_eq!(next_grapheme_boundary(slice, idx), next, "next from {idx}");
            assert_eq!(prev_grapheme_boundary(slice, idx), prev, "prev from {idx}");
        }
    }
}

#[test]
fn long_clusters_split_at_grid_points_whatever_their_char_widths() {
    for mark in ["\u{301}", "\u{20d0}", "\u{1d167}"] {
        for prefix in ["", "z", "zz", "zzz"] {
            let count = (3 * SCAN_CAP + 64) / mark.len();
            let text = format!("{prefix}a{}x", mark.repeat(count));
            assert_steps_follow(&text);
        }
    }
}

#[test]
fn a_cluster_from_the_start_splits_at_the_first_grid_point() {
    let text = format!("\u{e9}{}x", "\u{301}".repeat(3 * SCAN_CAP / 2));
    assert_eq!(capped_boundaries(&text)[1], SCAN_CAP / 2);
    assert_steps_follow(&text);
}

#[test]
fn a_cluster_starting_at_a_chunk_edge_keeps_the_grid_point_it_crosses() {
    let plain = format!("\u{e9}{}x", "\u{301}".repeat(3 * SCAN_CAP / 2));
    let rope = Rope::from_str(&plain);
    let edges: Vec<usize> = rope
        .chunks()
        .scan(0, |at, chunk| {
            *at += chunk.len();
            Some(*at)
        })
        .collect();
    let edge = edges
        .iter()
        .copied()
        .rfind(|&at| SCAN_CAP < at && at < 2 * SCAN_CAP - 2)
        .expect("a chunk edge between the first two grid points");
    let text = format!("{}\u{e9}{}", &plain[..edge], &plain[edge + 2..]);
    let rope = Rope::from_str(&text);
    let mut at = 0;
    assert!(rope.chunks().any(|chunk| {
        at += chunk.len();
        at == edge
    }));
    let boundaries = capped_boundaries(&text);
    assert!(!boundaries.contains(&rope.byte_to_char(2 * SCAN_CAP)));
    assert_steps_follow(&text);
}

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
