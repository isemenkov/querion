//! The cursor model. In normal mode a cursor is a block over one grapheme
//! of line content, the break of a line without content, or the empty end
//! cursor on the empty last line; in insert mode it is a gap on a grapheme
//! boundary between the line start and the content end. Selection
//! commands and pastes leave longer ranges in normal mode; a motion turns
//! such a range into the block at its cursor position. Select mode places
//! cursors as normal mode does, and a motion there extends each range
//! from its anchor block to the new cursor block.

use querion_core::grapheme::{
    next_grapheme_boundary, prev_grapheme_boundary, snap_to_grapheme_prev,
};
use querion_core::position::line_content_len;
use querion_core::{Direction, Range, RopeSlice, Selection};

use crate::mode::Mode;

/// Where the cursor of any range is: a gap's head, else the grapheme on
/// the head side.
#[must_use]
pub fn cursor_position(text: RopeSlice<'_>, range: Range) -> usize {
    let pos = if range.is_empty() || range.direction() == Direction::Backward {
        range.head
    } else {
        prev_grapheme_boundary(text, range.head)
    };
    pos.min(text.len_chars())
}

/// Graphemes from the start of `pos`'s line to `pos`.
#[must_use]
pub fn grapheme_column(text: RopeSlice<'_>, pos: usize) -> usize {
    let pos = pos.min(text.len_chars());
    graphemes_between(text, line_start(text, line_of(text, pos)), pos)
}

pub(crate) fn line_of(text: RopeSlice<'_>, pos: usize) -> usize {
    text.char_to_line(pos.min(text.len_chars()))
}

pub(crate) fn line_start(text: RopeSlice<'_>, line: usize) -> usize {
    text.line_to_char(line)
}

/// Before the line's break, or the text end on the last line.
pub(crate) fn line_content_end(text: RopeSlice<'_>, line: usize) -> usize {
    line_start(text, line) + line_content_len(text, line).unwrap_or_default()
}

/// The last place a cursor of `mode` can be on the line.
pub(crate) fn line_last(text: RopeSlice<'_>, line: usize, mode: Mode) -> usize {
    let start = line_start(text, line);
    let end = line_content_end(text, line);
    match mode {
        Mode::Insert => end,
        Mode::Normal | Mode::Select if end > start => prev_grapheme_boundary(text, end),
        Mode::Normal | Mode::Select => start,
    }
}

/// The nearest place a cursor of `mode` can be on the line of `pos`, not
/// after `pos` unless `pos` is past the line's last such place.
pub(crate) fn clamp(text: RopeSlice<'_>, pos: usize, mode: Mode) -> usize {
    let pos = pos.min(text.len_chars());
    let last = line_last(text, line_of(text, pos), mode);
    snap_to_grapheme_prev(text, pos).min(last)
}

/// The grapheme starting at `pos`; empty at the text end.
pub(crate) fn block_at(text: RopeSlice<'_>, pos: usize) -> Range {
    Range::new(pos, next_grapheme_boundary(text, pos))
}

/// A cursor of `mode` at `clamp(pos)`. For a gap in normal mode this is
/// the grapheme after it, or the one before at the content end.
pub(crate) fn place(text: RopeSlice<'_>, pos: usize, mode: Mode) -> Range {
    let pos = clamp(text, pos, mode);
    match mode {
        Mode::Normal | Mode::Select => block_at(text, pos),
        Mode::Insert => Range::point(pos),
    }
}

/// `range` extended to the block at `pos`: from its anchor block (the
/// grapheme on its anchor side) to the cursor block, both included, the
/// head on the cursor side. A range started at the end cursor keeps the
/// empty end cursor as its anchor block.
pub(crate) fn extend(text: RopeSlice<'_>, range: Range, pos: usize) -> Range {
    let len = text.len_chars();
    let pos = pos.min(len);
    let anchor = if range.head >= range.anchor && pos < range.anchor {
        next_grapheme_boundary(text, range.anchor)
    } else if range.head < range.anchor && pos >= range.anchor {
        let end_cursor = range.anchor == len && line_start(text, line_of(text, len)) == len;
        if end_cursor {
            range.anchor
        } else {
            prev_grapheme_boundary(text, range.anchor)
        }
    } else {
        range.anchor
    };
    if anchor <= pos {
        Range::new(anchor, next_grapheme_boundary(text, pos))
    } else {
        Range::new(anchor, pos)
    }
}

/// Every range turned into a cursor of `mode` at its cursor position.
pub(crate) fn normalize(text: RopeSlice<'_>, selection: &Selection, mode: Mode) -> Selection {
    selection.transform(|range| place(text, cursor_position(text, range), mode))
}

/// Gap for appending after a range: its end, except for a block over a
/// line break, which appends before it; a gap's own head.
pub(crate) fn append_gap(text: RopeSlice<'_>, range: Range) -> usize {
    if range.is_empty() {
        return range.head;
    }
    let last = prev_grapheme_boundary(text, range.to());
    if last > range.from() {
        return range.to();
    }
    if last >= line_content_end(text, line_of(text, last)) {
        last
    } else {
        range.to()
    }
}

/// `n` graphemes left within the line.
pub(crate) fn char_left(text: RopeSlice<'_>, pos: usize, n: usize, mode: Mode) -> usize {
    let mut pos = clamp(text, pos, mode);
    let start = line_start(text, line_of(text, pos));
    for _ in 0..n {
        if pos <= start {
            break;
        }
        pos = prev_grapheme_boundary(text, pos);
    }
    pos
}

/// `n` graphemes right, up to the line's last cursor place.
pub(crate) fn char_right(text: RopeSlice<'_>, pos: usize, n: usize, mode: Mode) -> usize {
    let pos = clamp(text, pos, mode);
    let last = line_last(text, line_of(text, pos), mode);
    step_right(text, pos, n, last)
}

/// `n` lines down (`Forward`) or up, keeping the grapheme column where the
/// line is long enough.
#[cfg(test)]
pub(crate) fn motion_lines(
    text: RopeSlice<'_>,
    pos: usize,
    n: usize,
    direction: Direction,
    mode: Mode,
) -> usize {
    let column = grapheme_column(text, clamp(text, pos, mode));
    lines_to_column(text, pos, n, direction, column, mode)
}

/// `n` lines down (`Forward`) or up, to grapheme `column` where the line
/// is long enough, else to its last cursor place.
pub(crate) fn lines_to_column(
    text: RopeSlice<'_>,
    pos: usize,
    n: usize,
    direction: Direction,
    column: usize,
    mode: Mode,
) -> usize {
    let line = line_of(text, clamp(text, pos, mode));
    let target = match direction {
        Direction::Forward => line.saturating_add(n).min(text.len_lines() - 1),
        Direction::Backward => line.saturating_sub(n),
    };
    let last = line_last(text, target, mode);
    step_right(text, line_start(text, target), column, last)
}

fn step_right(text: RopeSlice<'_>, mut pos: usize, n: usize, last: usize) -> usize {
    for _ in 0..n {
        if pos >= last {
            break;
        }
        pos = next_grapheme_boundary(text, pos);
    }
    pos
}

fn graphemes_between(text: RopeSlice<'_>, from: usize, to: usize) -> usize {
    let mut pos = from;
    let mut count = 0;
    while pos < to {
        pos = next_grapheme_boundary(text, pos);
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use querion_core::Rope;

    use super::*;

    const N: Mode = Mode::Normal;
    const S: Mode = Mode::Select;
    const I: Mode = Mode::Insert;
    const DOWN: Direction = Direction::Forward;
    const UP: Direction = Direction::Backward;

    fn with<T>(text: &str, f: impl FnOnce(RopeSlice<'_>) -> T) -> T {
        let rope = Rope::from_str(text);
        f(rope.slice(..))
    }

    #[test]
    fn cursor_position_reads_any_range() {
        with("ae\u{301}b", |t| {
            assert_eq!(cursor_position(t, Range::point(1)), 1);
            assert_eq!(cursor_position(t, Range::new(1, 3)), 1);
            assert_eq!(cursor_position(t, Range::new(0, 4)), 3);
            assert_eq!(cursor_position(t, Range::new(3, 1)), 1);
            assert_eq!(cursor_position(t, Range::point(9)), 4);
        });
    }

    #[test]
    fn grapheme_column_counts_from_the_line_start() {
        with("ae\u{301}b\n\u{1f469}\u{200d}\u{1f4bb}x", |t| {
            assert_eq!(grapheme_column(t, 0), 0);
            assert_eq!(grapheme_column(t, 1), 1);
            assert_eq!(grapheme_column(t, 3), 2);
            assert_eq!(grapheme_column(t, 4), 3);
            assert_eq!(grapheme_column(t, 5), 0);
            assert_eq!(grapheme_column(t, 8), 1);
            assert_eq!(grapheme_column(t, 9), 2);
            assert_eq!(grapheme_column(t, 99), 2);
        });
        with("", |t| assert_eq!(grapheme_column(t, 0), 0));
    }

    #[test]
    fn content_end_skips_every_break() {
        with("ab\ncd\r\nef\rg", |t| {
            let ends: Vec<_> = (0..t.len_lines()).map(|l| line_content_end(t, l)).collect();
            assert_eq!(ends, [2, 5, 9, 11]);
        });
        with("a\n", |t| assert_eq!(line_content_end(t, 1), 2));
        with("", |t| assert_eq!(line_content_end(t, 0), 0));
    }

    #[test]
    fn line_last_per_mode() {
        with("ab\n\r\n\u{1f469}\u{200d}\u{1f4bb}\n", |t| {
            assert_eq!(line_last(t, 0, N), 1);
            assert_eq!(line_last(t, 0, I), 2);
            assert_eq!(line_last(t, 1, N), 3);
            assert_eq!(line_last(t, 1, I), 3);
            assert_eq!(line_last(t, 2, N), 5);
            assert_eq!(line_last(t, 2, I), 8);
            assert_eq!(line_last(t, 3, N), 9);
            assert_eq!(line_last(t, 3, I), 9);
        });
    }

    #[test]
    fn clamp_keeps_cursors_on_content() {
        with("ab\ncd", |t| {
            assert_eq!(clamp(t, 1, N), 1);
            assert_eq!(clamp(t, 2, N), 1);
            assert_eq!(clamp(t, 2, I), 2);
            assert_eq!(clamp(t, 5, N), 4);
            assert_eq!(clamp(t, 5, I), 5);
            assert_eq!(clamp(t, 7, I), 5);
        });
        with("e\u{301}x", |t| {
            assert_eq!(clamp(t, 1, N), 0);
            assert_eq!(clamp(t, 1, I), 0);
        });
        with("a\r\n\r\n", |t| {
            assert_eq!(clamp(t, 2, N), 0);
            assert_eq!(clamp(t, 2, I), 1);
            assert_eq!(clamp(t, 4, N), 3);
            assert_eq!(clamp(t, 5, N), 5);
        });
    }

    #[test]
    fn place_makes_blocks_and_gaps() {
        with("a\u{1f1fa}\u{1f1e6}\n\n", |t| {
            assert_eq!(place(t, 1, N), Range::new(1, 3));
            assert_eq!(place(t, 3, N), Range::new(1, 3));
            assert_eq!(place(t, 3, I), Range::point(3));
            assert_eq!(place(t, 4, N), Range::new(4, 5));
            assert_eq!(place(t, 5, N), Range::point(5));
        });
        with("", |t| assert_eq!(place(t, 0, N), Range::point(0)));
        with("\r", |t| {
            assert_eq!(place(t, 0, N), Range::new(0, 1));
            assert_eq!(place(t, 1, N), Range::point(1));
        });
        with("ab", |t| {
            assert_eq!(block_at(t, 2), Range::point(2));
            assert_eq!(place(t, 2, N), Range::new(1, 2));
        });
    }

    #[test]
    fn normalize_every_range() {
        with("abc", |t| {
            let sel = Selection::new(vec![Range::point(0), Range::point(3)], 1).unwrap();
            let blocks = normalize(t, &sel, N);
            assert_eq!(blocks.ranges(), [Range::new(0, 1), Range::new(2, 3)]);
            assert_eq!(blocks.primary_index(), 1);
            let gaps = normalize(t, &blocks, I);
            assert_eq!(gaps.ranges(), [Range::point(0), Range::point(2)]);
        });
    }

    #[test]
    fn append_gap_stays_on_the_line() {
        with("ab\n\nc\r\n", |t| {
            assert_eq!(append_gap(t, Range::new(1, 2)), 2);
            assert_eq!(append_gap(t, Range::new(0, 1)), 1);
            assert_eq!(append_gap(t, Range::new(3, 4)), 3);
            assert_eq!(append_gap(t, Range::new(5, 7)), 5);
            assert_eq!(append_gap(t, Range::new(4, 5)), 5);
            assert_eq!(append_gap(t, Range::point(7)), 7);
            assert_eq!(append_gap(t, Range::new(0, 3)), 3);
            assert_eq!(append_gap(t, Range::new(4, 7)), 7);
            assert_eq!(append_gap(t, Range::new(7, 4)), 7);
        });
    }

    #[test]
    fn char_motions_stay_in_the_line() {
        with("ae\u{301}\u{1f469}\u{200d}\u{1f4bb}b\nc", |t| {
            assert_eq!(char_right(t, 0, 1, N), 1);
            assert_eq!(char_right(t, 1, 1, N), 3);
            assert_eq!(char_right(t, 3, 1, N), 6);
            assert_eq!(char_right(t, 0, 3, N), 6);
            assert_eq!(char_right(t, 6, 1, N), 6);
            assert_eq!(char_right(t, 6, 1, I), 7);
            assert_eq!(char_right(t, 0, usize::MAX, I), 7);
            assert_eq!(char_left(t, 6, 2, N), 1);
            assert_eq!(char_left(t, 6, 9, N), 0);
            assert_eq!(char_left(t, 8, 1, N), 8);
            assert_eq!(char_left(t, 7, 1, I), 6);
        });
        with("\n", |t| {
            assert_eq!(char_right(t, 0, 1, N), 0);
            assert_eq!(char_left(t, 0, 1, N), 0);
        });
    }

    #[test]
    fn line_motions_keep_the_grapheme_column() {
        with("e\u{301}bc\nx\n\nabcd\n", |t| {
            assert_eq!(motion_lines(t, 3, 1, DOWN, N), 5);
            assert_eq!(motion_lines(t, 3, 2, DOWN, N), 7);
            assert_eq!(motion_lines(t, 3, 3, DOWN, N), 10);
            assert_eq!(motion_lines(t, 10, 3, UP, N), 3);
            assert_eq!(motion_lines(t, 10, 9, UP, N), 3);
            assert_eq!(motion_lines(t, 10, 1, DOWN, N), 13);
            assert_eq!(motion_lines(t, 13, 1, DOWN, N), 13);
            assert_eq!(motion_lines(t, 13, 1, UP, N), 8);
            assert_eq!(motion_lines(t, 3, 1, DOWN, I), 6);
            assert_eq!(motion_lines(t, 12, usize::MAX, UP, I), 4);
        });
        with("a\r\nbc\rd", |t| {
            assert_eq!(motion_lines(t, 4, 1, UP, N), 0);
            assert_eq!(motion_lines(t, 4, 1, DOWN, N), 6);
            assert_eq!(motion_lines(t, 1, 1, DOWN, I), 4);
        });
        with("", |t| assert_eq!(motion_lines(t, 0, 1, DOWN, N), 0));
    }

    #[test]
    fn select_mode_places_blocks() {
        with("ab\ncd", |t| {
            assert_eq!(line_last(t, 0, S), 1);
            assert_eq!(clamp(t, 2, S), 1);
            assert_eq!(place(t, 2, S), Range::new(1, 2));
        });
    }

    #[test]
    fn extend_keeps_the_anchor_block() {
        with("abcd", |t| {
            assert_eq!(extend(t, Range::new(1, 2), 3), Range::new(1, 4));
            assert_eq!(extend(t, Range::new(1, 4), 0), Range::new(2, 0));
            assert_eq!(extend(t, Range::new(2, 0), 1), Range::new(2, 1));
            assert_eq!(extend(t, Range::new(2, 0), 3), Range::new(1, 4));
            assert_eq!(extend(t, Range::new(2, 0), 2), Range::new(1, 3));
            assert_eq!(extend(t, Range::new(1, 2), 1), Range::new(1, 2));
        });
        with("a\u{1f1fa}\u{1f1e6}e\u{301}", |t| {
            assert_eq!(extend(t, Range::new(1, 3), 3), Range::new(1, 5));
            assert_eq!(extend(t, Range::new(1, 5), 0), Range::new(3, 0));
            assert_eq!(extend(t, Range::new(3, 0), 3), Range::new(1, 5));
        });
        with("a\r\nb", |t| {
            assert_eq!(extend(t, Range::new(0, 1), 3), Range::new(0, 4));
            assert_eq!(extend(t, Range::new(3, 4), 1), Range::new(4, 1));
        });
    }

    #[test]
    fn extend_from_the_end_cursor() {
        with("ab\n", |t| {
            assert_eq!(extend(t, Range::point(3), 0), Range::new(3, 0));
            assert_eq!(extend(t, Range::new(3, 0), 3), Range::point(3));
            assert_eq!(extend(t, Range::new(3, 0), 1), Range::new(3, 1));
            assert_eq!(extend(t, Range::new(0, 1), 3), Range::new(0, 3));
            assert_eq!(extend(t, Range::point(3), 3), Range::point(3));
        });
        with("abc", |t| {
            assert_eq!(extend(t, Range::new(3, 0), 2), Range::new(3, 2));
        });
    }
}
