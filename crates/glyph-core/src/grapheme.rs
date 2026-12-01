//! Extended grapheme cluster boundaries over a rope, without copying text.
//!
//! Every function takes and returns char indices. An index past the end is
//! treated as the end; stepping stops at `0` and at `len_chars`.
//!
//! A boundary is a UAX #29 boundary, with two additions that keep every
//! step within about `3 * SCAN_CAP` bytes of scanning:
//!
//! - a position whose rule needs more than `SCAN_CAP` bytes of text before
//!   it (a long run of regional indicators) is a boundary;
//! - a cap point is a boundary: the first char start at or after a
//!   multiple of `SCAN_CAP` bytes with no UAX #29 boundary in the
//!   `SCAN_CAP` bytes before it, so a longer cluster splits into pieces.
//!
//! Both depend only on the text, so a step always lands where
//! `is_grapheme_boundary` holds and snapping keeps it there.

use std::borrow::Cow;

use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

use crate::text::RopeSlice;

pub const SCAN_CAP: usize = 4096;

#[must_use]
pub fn is_grapheme_boundary(text: RopeSlice<'_>, char_idx: usize) -> bool {
    is_boundary_at(text, to_byte(text, char_idx))
}

#[must_use]
pub fn next_grapheme_boundary(text: RopeSlice<'_>, char_idx: usize) -> usize {
    nth_next_grapheme_boundary(text, char_idx, 1)
}

#[must_use]
pub fn prev_grapheme_boundary(text: RopeSlice<'_>, char_idx: usize) -> usize {
    nth_prev_grapheme_boundary(text, char_idx, 1)
}

#[must_use]
pub fn nth_next_grapheme_boundary(text: RopeSlice<'_>, char_idx: usize, n: usize) -> usize {
    let mut byte = to_byte(text, char_idx);
    for _ in 0..n {
        if byte == text.len_bytes() {
            break;
        }
        byte = next_boundary_after(text, byte);
    }
    text.byte_to_char(byte)
}

#[must_use]
pub fn nth_prev_grapheme_boundary(text: RopeSlice<'_>, char_idx: usize, n: usize) -> usize {
    let mut byte = to_byte(text, char_idx);
    for _ in 0..n {
        if byte == 0 {
            break;
        }
        byte = prev_boundary_before(text, byte);
    }
    text.byte_to_char(byte)
}

/// `char_idx` if it is a boundary, else the next boundary after it.
#[must_use]
pub fn snap_to_grapheme_next(text: RopeSlice<'_>, char_idx: usize) -> usize {
    if is_grapheme_boundary(text, char_idx) {
        char_idx.min(text.len_chars())
    } else {
        next_grapheme_boundary(text, char_idx)
    }
}

/// `char_idx` if it is a boundary, else the boundary before it.
#[must_use]
pub fn snap_to_grapheme_prev(text: RopeSlice<'_>, char_idx: usize) -> usize {
    if is_grapheme_boundary(text, char_idx) {
        char_idx.min(text.len_chars())
    } else {
        prev_grapheme_boundary(text, char_idx)
    }
}

/// The graphemes of `text` in order, split where `next_grapheme_boundary`
/// steps. Each is borrowed from the rope unless it crosses a chunk edge.
#[must_use]
pub fn graphemes(text: RopeSlice<'_>) -> Graphemes<'_> {
    Graphemes {
        text,
        chunk: Chunk::containing(text, 0),
        byte: 0,
    }
}

/// Iterator returned by [`graphemes`]; it looks a chunk up once per chunk,
/// not once per grapheme.
#[derive(Clone, Debug)]
pub struct Graphemes<'a> {
    text: RopeSlice<'a>,
    chunk: Chunk<'a>,
    byte: usize,
}

impl<'a> Iterator for Graphemes<'a> {
    type Item = Cow<'a, str>;

    fn next(&mut self) -> Option<Self::Item> {
        let from = self.byte;
        if from >= self.text.len_bytes() {
            return None;
        }
        let to = next_boundary_in(self.text, self.chunk, from);
        self.byte = to;
        let grapheme = if to <= self.chunk.end() {
            Cow::Borrowed(&self.chunk.text[from - self.chunk.start..to - self.chunk.start])
        } else {
            Cow::Owned(self.text.byte_slice(from..to).chunks().collect())
        };
        if to >= self.chunk.end() && to < self.text.len_bytes() {
            self.chunk = Chunk::containing(self.text, to);
        }
        Some(grapheme)
    }
}

fn to_byte(text: RopeSlice<'_>, char_idx: usize) -> usize {
    text.char_to_byte(char_idx.min(text.len_chars()))
}

fn is_boundary_at(text: RopeSlice<'_>, byte: usize) -> bool {
    uax_boundary_at(text, byte) || is_cap_point(text, byte)
}

fn uax_boundary_at(text: RopeSlice<'_>, byte: usize) -> bool {
    let mut cursor = GraphemeCursor::new(byte, text.len_bytes(), true);
    let chunk = Chunk::containing(text, byte);
    loop {
        match cursor.is_boundary(chunk.text, chunk.start) {
            Ok(boundary) => return boundary,
            Err(GraphemeIncomplete::PreContext(end)) => {
                if !provide_context(text, &mut cursor, end) {
                    return true;
                }
            }
            Err(_) => return true,
        }
    }
}

/// Whether `byte`, a char start that is no UAX #29 boundary, is a cap
/// point.
fn is_cap_point(text: RopeSlice<'_>, byte: usize) -> bool {
    if byte < SCAN_CAP || byte >= text.len_bytes() || !on_grid(text, byte) {
        return false;
    }
    let window = char_start_at_or_before(text, byte - SCAN_CAP);
    uax_next_before(text, window, byte) >= byte
}

/// Whether `byte`, a char start, is the first one at or after a multiple
/// of `SCAN_CAP`.
fn on_grid(text: RopeSlice<'_>, byte: usize) -> bool {
    let past = byte % SCAN_CAP;
    if past == 0 {
        return true;
    }
    if past >= 4 {
        return false;
    }
    let chunk = Chunk::containing(text, byte - 1);
    chunk.text[..byte - chunk.start]
        .chars()
        .next_back()
        .is_some_and(|ch| ch.len_utf8() > past)
}

/// The grid points in `lo..=hi` when `upward`, else in `lo..hi`, nearest
/// to the scan's start first.
fn grid_points(
    text: RopeSlice<'_>,
    lo: usize,
    hi: usize,
    upward: bool,
) -> impl Iterator<Item = usize> + '_ {
    let (first, last) = if upward {
        (lo / SCAN_CAP + 1, hi / SCAN_CAP)
    } else {
        let first = lo.saturating_sub(3).div_ceil(SCAN_CAP).max(1);
        (first, hi.saturating_sub(1) / SCAN_CAP)
    };
    (0..(last + 1).saturating_sub(first))
        .map(move |i| if upward { first + i } else { last - i })
        .map(move |k| char_start_at_or_after(text, k * SCAN_CAP))
        .filter(move |&g| {
            if upward {
                lo < g && g <= hi
            } else {
                lo <= g && g < hi
            }
        })
}

fn char_start_at_or_before(text: RopeSlice<'_>, byte: usize) -> usize {
    text.char_to_byte(text.byte_to_char(byte))
}

fn char_start_at_or_after(text: RopeSlice<'_>, byte: usize) -> usize {
    let char_idx = text.byte_to_char(byte);
    let start = text.char_to_byte(char_idx);
    if start == byte {
        start
    } else {
        text.char_to_byte(char_idx + 1)
    }
}

fn next_boundary_after(text: RopeSlice<'_>, byte: usize) -> usize {
    next_boundary_in(text, Chunk::containing(text, byte), byte)
}

/// [`next_boundary_after`] with `chunk`, the chunk containing `byte`,
/// already found.
fn next_boundary_in(text: RopeSlice<'_>, chunk: Chunk<'_>, byte: usize) -> usize {
    let mut from = byte;
    let mut chunk = chunk;
    loop {
        let found = scan_forward_in(text, chunk, from);
        let reach = found.unwrap_or_else(|end| end);
        let mut caps = grid_points(text, from, reach, true)
            .filter(|&g| g >= byte + SCAN_CAP || is_cap_point(text, g));
        if let Some(cap) = caps.next() {
            return cap;
        }
        if found.is_ok() || uax_boundary_at(text, reach) {
            return reach;
        }
        from = reach;
        chunk = Chunk::containing(text, from);
    }
}

fn prev_boundary_before(text: RopeSlice<'_>, byte: usize) -> usize {
    let mut from = byte;
    loop {
        let found = scan_chunk_backward(text, from);
        let reach = found.unwrap_or_else(|start| start);
        let mut caps = grid_points(text, reach, from, false)
            .filter(|&g| g >= reach + SCAN_CAP || is_cap_point(text, g));
        if let Some(cap) = caps.next() {
            return cap;
        }
        if found.is_ok() || uax_boundary_at(text, reach) {
            return reach;
        }
        from = reach;
    }
}

/// The first UAX #29 boundary after `from` and before `limit`, else a
/// chunk edge at or past `limit`.
fn uax_next_before(text: RopeSlice<'_>, from: usize, limit: usize) -> usize {
    let mut from = from;
    loop {
        match scan_chunk_forward(text, from) {
            Ok(boundary) => return boundary,
            Err(end) if end >= limit || uax_boundary_at(text, end) => return end,
            Err(end) => from = end,
        }
    }
}

// A `GraphemeCursor` carried across a chunk edge counts regional indicators
// (and InCB linkers) twice when it then asks for pre-context
// (unicode-segmentation 1.13.3), splitting flags. So no cursor outlives its
// chunk: the scans below stop at the edge, and the caller tests the edge
// itself and restarts there.

/// The first UAX #29 boundary after `from` in its chunk, else the chunk's
/// end.
fn scan_chunk_forward(text: RopeSlice<'_>, from: usize) -> Result<usize, usize> {
    scan_forward_in(text, Chunk::containing(text, from), from)
}

fn scan_forward_in(text: RopeSlice<'_>, chunk: Chunk<'_>, from: usize) -> Result<usize, usize> {
    let len = text.len_bytes();
    let mut cursor = GraphemeCursor::new(from, len, true);
    loop {
        match cursor.next_boundary(chunk.text, chunk.start) {
            Ok(Some(next)) => return Ok(next),
            Ok(None) => return Ok(len),
            Err(GraphemeIncomplete::PreContext(end)) => {
                if !provide_context(text, &mut cursor, end) {
                    return Ok(cursor.cur_cursor());
                }
            }
            Err(_) => return Err(chunk.end()),
        }
    }
}

/// The last UAX #29 boundary before `from` in the chunk holding the char
/// before it, else the chunk's start.
fn scan_chunk_backward(text: RopeSlice<'_>, from: usize) -> Result<usize, usize> {
    let mut cursor = GraphemeCursor::new(from, text.len_bytes(), true);
    let chunk = Chunk::containing(text, from - 1);
    loop {
        match cursor.prev_boundary(chunk.text, chunk.start) {
            Ok(Some(prev)) => return Ok(prev),
            Ok(None) => return Ok(0),
            Err(GraphemeIncomplete::PreContext(end)) => {
                if !provide_context(text, &mut cursor, end) {
                    return Ok(cursor.cur_cursor());
                }
            }
            Err(_) => return Err(chunk.start),
        }
    }
}

/// Feeds the chunk ending at `end`, or returns false when the cursor has
/// already been given `SCAN_CAP` bytes before the position it tests.
fn provide_context(text: RopeSlice<'_>, cursor: &mut GraphemeCursor, end: usize) -> bool {
    if cursor.cur_cursor() - end >= SCAN_CAP {
        return false;
    }
    let chunk = Chunk::containing(text, end - 1);
    cursor.provide_context(chunk.text, chunk.start);
    true
}

#[derive(Clone, Copy, Debug)]
struct Chunk<'a> {
    text: &'a str,
    start: usize,
}

impl<'a> Chunk<'a> {
    fn containing(text: RopeSlice<'a>, byte: usize) -> Self {
        let (chunk, start, _, _) = text.chunk_at_byte(byte);
        Self { text: chunk, start }
    }

    fn end(self) -> usize {
        self.start + self.text.len()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::text::Rope;

    const CLUSTERS: [&str; 5] = ["e\u{301}", "👩\u{200d}💻", "🇺🇦", "\r\n", "x"];

    fn boundaries(text: RopeSlice<'_>) -> Vec<usize> {
        (0..=text.len_chars())
            .filter(|&idx| is_grapheme_boundary(text, idx))
            .collect()
    }

    fn chunk_starts(text: RopeSlice<'_>) -> Vec<usize> {
        text.chunks()
            .scan(0, |start, chunk| {
                let this = *start;
                *start += chunk.chars().count();
                Some(this)
            })
            .collect()
    }

    #[test]
    fn each_cluster_is_one_step() {
        let text: String = CLUSTERS.concat();
        let rope = Rope::from_str(&text);
        let slice = rope.slice(..);
        let expected = [0, 2, 5, 7, 9, 10];
        assert_eq!(boundaries(slice), expected);
        let forward: Vec<usize> = (1..expected.len())
            .map(|n| nth_next_grapheme_boundary(slice, 0, n))
            .collect();
        assert_eq!(forward, expected[1..]);
        let backward: Vec<usize> = (1..expected.len())
            .map(|n| nth_prev_grapheme_boundary(slice, 10, n))
            .collect();
        let mut reversed = expected[..expected.len() - 1].to_vec();
        reversed.reverse();
        assert_eq!(backward, reversed);
        for pair in expected.windows(2) {
            assert_eq!(next_grapheme_boundary(slice, pair[0]), pair[1]);
            assert_eq!(prev_grapheme_boundary(slice, pair[1]), pair[0]);
        }
    }

    #[test]
    fn clusters_straddle_chunk_edges() {
        let rope = Rope::from_str("ab👩\u{200d}💻🇺🇦🇺🇦e\u{301}\u{301}");
        let slice = rope.slice(..);
        let starts = chunk_starts(slice);
        assert!(starts.iter().any(|s| (3..5).contains(s)), "{starts:?}");
        assert!(starts.iter().any(|s| (6..9).contains(s)), "{starts:?}");
        assert_eq!(boundaries(slice), [0, 1, 2, 5, 7, 9, 12]);
        assert_eq!(nth_next_grapheme_boundary(slice, 0, 4), 7);
        assert_eq!(nth_prev_grapheme_boundary(slice, 12, 3), 5);
        assert_eq!(snap_to_grapheme_next(slice, 3), 5);
        assert_eq!(snap_to_grapheme_prev(slice, 8), 7);
    }

    #[test]
    fn crlf_stays_one_step_in_small_chunks() {
        let rope = Rope::from_str("abcdefgh\r\nij\r\n");
        let slice = rope.slice(..);
        assert_eq!(rope.len_lines(), 3);
        assert_eq!(next_grapheme_boundary(slice, 8), 10);
        assert_eq!(prev_grapheme_boundary(slice, 10), 8);
        assert!(!is_grapheme_boundary(slice, 9));
        assert!(!is_grapheme_boundary(slice, 13));
    }

    #[test]
    fn steps_clamp_at_both_ends() {
        let rope = Rope::from_str("ab");
        let slice = rope.slice(..);
        assert_eq!(nth_next_grapheme_boundary(slice, 0, 5), 2);
        assert_eq!(nth_prev_grapheme_boundary(slice, 2, 5), 0);
        assert_eq!(next_grapheme_boundary(slice, 2), 2);
        assert_eq!(prev_grapheme_boundary(slice, 0), 0);
        assert_eq!(nth_next_grapheme_boundary(slice, 1, 0), 1);
        assert_eq!(nth_prev_grapheme_boundary(slice, 1, 0), 1);
        assert_eq!(next_grapheme_boundary(slice, 9), 2);
        assert_eq!(prev_grapheme_boundary(slice, 9), 1);
        assert!(is_grapheme_boundary(slice, 9));
        assert_eq!(snap_to_grapheme_next(slice, 9), 2);
        assert_eq!(snap_to_grapheme_prev(slice, 9), 2);
    }

    #[test]
    fn empty_text() {
        let rope = Rope::new();
        let slice = rope.slice(..);
        assert!(is_grapheme_boundary(slice, 0));
        assert_eq!(next_grapheme_boundary(slice, 0), 0);
        assert_eq!(prev_grapheme_boundary(slice, 0), 0);
        assert_eq!(snap_to_grapheme_next(slice, 0), 0);
    }

    #[test]
    fn snap_keeps_boundaries_and_moves_inner_indices() {
        let rope = Rope::from_str("e\u{301}x");
        let slice = rope.slice(..);
        assert_eq!(snap_to_grapheme_next(slice, 0), 0);
        assert_eq!(snap_to_grapheme_prev(slice, 2), 2);
        assert_eq!(snap_to_grapheme_next(slice, 1), 2);
        assert_eq!(snap_to_grapheme_prev(slice, 1), 0);
    }

    #[test]
    fn sub_slice_starting_inside_a_cluster() {
        let rope = Rope::from_str("e\u{301}\u{301}x");
        let slice = rope.slice(1..);
        assert_eq!(boundaries(slice), [0, 2, 3]);
    }

    fn expected_cap_points(text: &str, cluster_start: usize, cluster_end: usize) -> Vec<usize> {
        let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
        (1..=text.len() / SCAN_CAP)
            .filter_map(|k| starts.iter().copied().find(|&at| at >= k * SCAN_CAP))
            .filter(|&at| at >= cluster_start + SCAN_CAP && at < cluster_end)
            .collect()
    }

    #[test]
    fn a_huge_cluster_splits_at_cap_points() {
        for prefix in ["", "\u{e9}", "ab", "😀x"] {
            let marks = "\u{301}".repeat(3 * SCAN_CAP / 2);
            let text = format!("{prefix}a{marks}x");
            let rope = Rope::from_str(&text);
            let slice = rope.slice(..);
            let len = rope.len_chars();
            let start = prefix.len();
            let caps: Vec<usize> = expected_cap_points(&text, start, text.len() - 1)
                .into_iter()
                .map(|at| slice.byte_to_char(at))
                .collect();
            assert_eq!(caps.len(), 2, "{prefix:?}");
            let mut expected: Vec<usize> = (0..=prefix.chars().count()).collect();
            expected.extend(&caps);
            expected.extend([len - 1, len]);
            assert_eq!(boundaries(slice), expected, "{prefix:?}");
            for pair in expected.windows(2) {
                assert_eq!(next_grapheme_boundary(slice, pair[0]), pair[1]);
                assert_eq!(prev_grapheme_boundary(slice, pair[1]), pair[0]);
                for inner in [pair[0] + 1, usize::midpoint(pair[0], pair[1]), pair[1] - 1] {
                    if inner <= pair[0] || inner >= pair[1] {
                        continue;
                    }
                    assert_eq!(next_grapheme_boundary(slice, inner), pair[1]);
                    assert_eq!(prev_grapheme_boundary(slice, inner), pair[0]);
                    assert_eq!(snap_to_grapheme_next(slice, inner), pair[1]);
                    assert_eq!(snap_to_grapheme_prev(slice, inner), pair[0]);
                }
            }
            for &at in &expected {
                assert_eq!(snap_to_grapheme_next(slice, at), at);
                assert_eq!(snap_to_grapheme_prev(slice, at), at);
            }
            let cluster = prefix.chars().count();
            assert_eq!(nth_next_grapheme_boundary(slice, cluster, 3), len - 1);
            assert_eq!(nth_prev_grapheme_boundary(slice, len - 1, 3), cluster);
        }
    }

    #[test]
    fn a_cluster_shorter_than_the_cap_stays_whole() {
        let text = format!("ab{}x", "\u{301}".repeat(SCAN_CAP / 2 - 1));
        let rope = Rope::from_str(&text);
        let slice = rope.slice(..);
        let len = rope.len_chars();
        assert!(text.len() > SCAN_CAP);
        assert_eq!(boundaries(slice), [0, 1, len - 1, len]);
    }

    #[test]
    fn a_long_regional_indicator_run_steps_within_the_cap() {
        let text = "🇺🇦".repeat(3 * SCAN_CAP / 8);
        let rope = Rope::from_str(&text);
        let slice = rope.slice(..);
        let len = rope.len_chars();
        let mut at = 0;
        let mut steps = Vec::new();
        while at < len {
            let next = next_grapheme_boundary(slice, at);
            assert!(next > at && next - at <= 2, "{at} -> {next}");
            assert!(is_grapheme_boundary(slice, next), "{next}");
            steps.push(next - at);
            at = next;
        }
        assert!(steps[..SCAN_CAP / 16].iter().all(|&step| step == 2));
        assert!(steps.contains(&1));
        while at > 0 {
            let prev = prev_grapheme_boundary(slice, at);
            assert!(prev < at && at - prev <= 2, "{at} -> {prev}");
            assert!(is_grapheme_boundary(slice, prev), "{prev}");
            at = prev;
        }
        assert!(is_grapheme_boundary(slice, len - 1));
        assert!(!is_grapheme_boundary(slice, 1));
    }

    fn stepped(text: RopeSlice<'_>) -> Vec<String> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < text.len_chars() {
            let next = next_grapheme_boundary(text, at);
            out.push(text.slice(at..next).to_string());
            at = next;
        }
        out
    }

    fn walked(text: RopeSlice<'_>) -> Vec<String> {
        graphemes(text).map(Cow::into_owned).collect()
    }

    #[test]
    fn graphemes_match_steps_across_chunk_edges() {
        let rope = Rope::from_str("ab👩\u{200d}💻🇺🇦🇺🇦e\u{301}\u{301}\r\n\tx");
        let slice = rope.slice(..);
        assert!(chunk_starts(slice).len() > 2);
        let found = walked(slice);
        assert_eq!(found, stepped(slice));
        assert_eq!(
            found,
            [
                "a",
                "b",
                "👩\u{200d}💻",
                "🇺🇦",
                "🇺🇦",
                "e\u{301}\u{301}",
                "\r\n",
                "\t",
                "x"
            ]
        );
        assert!(graphemes(slice).any(|g| matches!(g, Cow::Owned(_))));
        assert!(graphemes(slice).any(|g| matches!(g, Cow::Borrowed(_))));
    }

    #[test]
    fn graphemes_of_empty_text_and_sub_slices() {
        let rope = Rope::new();
        assert_eq!(graphemes(rope.slice(..)).count(), 0);
        let rope = Rope::from_str("e\u{301}\u{301}x");
        assert_eq!(walked(rope.slice(1..)), ["\u{301}\u{301}", "x"]);
        assert_eq!(walked(rope.slice(..2)), ["e\u{301}"]);
    }

    #[test]
    fn graphemes_split_a_huge_cluster_at_cap_points() {
        let text = format!("ab{}x", "\u{301}".repeat(3 * SCAN_CAP / 2));
        let rope = Rope::from_str(&text);
        let slice = rope.slice(..);
        let found = walked(slice);
        assert_eq!(found, stepped(slice));
        assert!(found.len() > 4);
        assert_eq!(found.concat(), text);
        let flags = "🇺🇦".repeat(3 * SCAN_CAP / 8);
        let rope = Rope::from_str(&flags);
        assert_eq!(walked(rope.slice(..)), stepped(rope.slice(..)));
    }

    fn piece() -> impl Strategy<Value = &'static str> {
        prop::sample::select(vec![
            "a",
            "b",
            " ",
            "\t",
            "\r",
            "\n",
            "\r\n",
            "\u{301}",
            "\u{4e2d}",
            "🇺",
            "🇦",
            "\u{200d}",
            "👩",
            "💻",
            "\u{fe0f}",
            "\u{94d}",
            "\u{915}",
            "\u{1f3fb}",
        ])
    }

    proptest! {
        #[test]
        fn graphemes_rebuild_the_text_and_follow_the_steps(
            pieces in prop::collection::vec(piece(), 0..400),
            cut in 0usize..400,
        ) {
            let text = pieces.concat();
            let rope = Rope::from_str(&text);
            let len = rope.len_chars();
            for slice in [rope.slice(..), rope.slice(cut.min(len)..), rope.slice(..cut.min(len))] {
                let found = walked(slice);
                prop_assert_eq!(found.concat(), slice.to_string());
                prop_assert!(found.iter().all(|g| !g.is_empty()));
                prop_assert_eq!(found, stepped(slice));
            }
        }
    }
}
