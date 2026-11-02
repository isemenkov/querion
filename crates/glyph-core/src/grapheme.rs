//! Extended grapheme cluster boundaries over a rope, without copying text.
//!
//! Every function takes and returns char indices. An index past the end is
//! treated as the end; stepping stops at `0` and at `len_chars`.

use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

use crate::text::RopeSlice;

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

fn to_byte(text: RopeSlice<'_>, char_idx: usize) -> usize {
    text.char_to_byte(char_idx.min(text.len_chars()))
}

fn is_boundary_at(text: RopeSlice<'_>, byte: usize) -> bool {
    let mut cursor = GraphemeCursor::new(byte, text.len_bytes(), true);
    let chunk = Chunk::containing(text, byte);
    loop {
        match cursor.is_boundary(chunk.text, chunk.start) {
            Ok(boundary) => return boundary,
            Err(GraphemeIncomplete::PreContext(end)) => provide_context(text, &mut cursor, end),
            Err(_) => return true,
        }
    }
}

// A `GraphemeCursor` carried across a chunk edge counts regional indicators
// (and InCB linkers) twice when it then asks for pre-context
// (unicode-segmentation 1.13.3), splitting flags. So no cursor outlives its
// chunk: at an edge the edge itself is tested and stepping restarts there.
fn next_boundary_after(text: RopeSlice<'_>, byte: usize) -> usize {
    let len = text.len_bytes();
    let mut from = byte;
    loop {
        let mut cursor = GraphemeCursor::new(from, len, true);
        let chunk = Chunk::containing(text, from);
        loop {
            match cursor.next_boundary(chunk.text, chunk.start) {
                Ok(Some(next)) => return next,
                Ok(None) => return len,
                Err(GraphemeIncomplete::PreContext(end)) => provide_context(text, &mut cursor, end),
                Err(_) => break,
            }
        }
        from = chunk.end();
        if is_boundary_at(text, from) {
            return from;
        }
    }
}

fn prev_boundary_before(text: RopeSlice<'_>, byte: usize) -> usize {
    let len = text.len_bytes();
    let mut from = byte;
    while from > 0 {
        let mut cursor = GraphemeCursor::new(from, len, true);
        let chunk = Chunk::containing(text, from - 1);
        loop {
            match cursor.prev_boundary(chunk.text, chunk.start) {
                Ok(Some(prev)) => return prev,
                Ok(None) => return 0,
                Err(GraphemeIncomplete::PreContext(end)) => provide_context(text, &mut cursor, end),
                Err(_) => break,
            }
        }
        from = chunk.start;
        if is_boundary_at(text, from) {
            return from;
        }
    }
    0
}

fn provide_context(text: RopeSlice<'_>, cursor: &mut GraphemeCursor, end: usize) {
    let chunk = Chunk::containing(text, end - 1);
    cursor.provide_context(chunk.text, chunk.start);
}

#[derive(Clone, Copy)]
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
}
