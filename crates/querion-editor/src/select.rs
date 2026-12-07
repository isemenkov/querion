//! Commands that make, drop and reshape the ranges of the selection.

use querion_core::grapheme::{next_grapheme_boundary, prev_grapheme_boundary};
use querion_core::{Direction, Range, RopeSlice, Selection};

use crate::command::{Command, Context, Handler, Scope};
use crate::cursor;
use crate::error::EditorError;
use crate::mode::Mode;

pub(crate) const BUILTIN: [Command; 9] = [
    Command {
        name: "collapse_selection",
        doc: "Make each selection the block at its cursor.",
        run: Handler::Fallible(collapse_selection),
        scope: Scope::Text,
    },
    Command {
        name: "flip_selections",
        doc: "Swap the anchor and the cursor of each selection.",
        run: Handler::Fallible(flip_selections),
        scope: Scope::Text,
    },
    Command {
        name: "keep_primary_selection",
        doc: "Drop every selection but the primary one.",
        run: Handler::Fallible(keep_primary_selection),
        scope: Scope::Text,
    },
    Command {
        name: "remove_primary_selection",
        doc: "Drop the primary selection; the next one becomes primary.",
        run: Handler::Fallible(remove_primary_selection),
        scope: Scope::Text,
    },
    Command {
        name: "rotate_selections_forward",
        doc: "Make the next selection primary.",
        run: Handler::Fallible(rotate_selections_forward),
        scope: Scope::Text,
    },
    Command {
        name: "rotate_selections_backward",
        doc: "Make the previous selection primary.",
        run: Handler::Fallible(rotate_selections_backward),
        scope: Scope::Text,
    },
    Command {
        name: "copy_selection_on_next_line",
        doc: "Add a copy of each selection on the next line it fits. Normal and select mode only.",
        run: Handler::Fallible(copy_selection_on_next_line),
        scope: Scope::Text,
    },
    Command {
        name: "copy_selection_on_prev_line",
        doc: "Add a copy of each selection on the previous line it fits. Normal and select mode only.",
        run: Handler::Fallible(copy_selection_on_prev_line),
        scope: Scope::Text,
    },
    Command {
        name: "split_selection_on_newline",
        doc: "Split each selection into one per line, without the line breaks. Normal and select mode only.",
        run: Handler::Fallible(split_selection_on_newline),
        scope: Scope::Text,
    },
];

fn collapse_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let mode = ctx.mode();
    let text = ctx.text().slice(..);
    let selection = ctx
        .selection()
        .transform(|range| cursor::place(text, cursor::cursor_position(text, range), mode));
    ctx.set_selection(selection)
}

fn flip_selections(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let selection = ctx
        .selection()
        .transform(|range| Range::new(range.head, range.anchor));
    ctx.set_selection(selection)
}

fn keep_primary_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let primary = ctx.selection().primary();
    ctx.set_selection(Selection::single(primary.anchor, primary.head))
}

fn remove_primary_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let selection = ctx.selection();
    if selection.len() == 1 {
        return Err(EditorError::OnlySelection);
    }
    let removed = selection.primary_index();
    let mut ranges = selection.ranges().to_vec();
    ranges.remove(removed);
    let primary = if removed < ranges.len() { removed } else { 0 };
    with_primary(ctx, ranges, primary)
}

fn rotate_selections_forward(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    rotate(ctx, Direction::Forward)
}

fn rotate_selections_backward(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    rotate(ctx, Direction::Backward)
}

fn rotate(ctx: &mut Context<'_>, direction: Direction) -> Result<(), EditorError> {
    let selection = ctx.selection();
    let len = selection.len();
    let step = ctx.count() % len;
    let current = selection.primary_index();
    let primary = match direction {
        Direction::Forward => (current + step) % len,
        Direction::Backward => (current + len - step) % len,
    };
    if primary == current {
        return Ok(());
    }
    with_primary(ctx, selection.ranges().to_vec(), primary)
}

fn copy_selection_on_next_line(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    copy_on_line(ctx, Direction::Forward)
}

fn copy_selection_on_prev_line(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    copy_on_line(ctx, Direction::Backward)
}

/// Adds `count` copies of each range on the lines after (`Forward`) or
/// before it, stepping by its line span, where its anchor and cursor
/// grapheme columns both fit; the last copy of the primary becomes
/// primary.
fn copy_on_line(ctx: &mut Context<'_>, direction: Direction) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let count = ctx.count();
    let text = ctx.text().slice(..);
    let lines = text.len_lines();
    let selection = ctx.selection();
    let mut ranges = selection.ranges().to_vec();
    let mut primary = selection.primary_index();
    for (idx, &range) in selection.iter().enumerate() {
        let ends = [
            anchor_position(text, range),
            cursor::cursor_position(text, range),
        ];
        let [anchor, head] = ends.map(|pos| Spot::of(text, pos));
        let height = anchor.line.abs_diff(head.line) + 1;
        let mut added = 0;
        let mut step: usize = 1;
        while added < count {
            let offset = step.saturating_mul(height);
            let rows = match direction {
                Direction::Forward => (
                    anchor.line.checked_add(offset),
                    head.line.checked_add(offset),
                ),
                Direction::Backward => (
                    anchor.line.checked_sub(offset),
                    head.line.checked_sub(offset),
                ),
            };
            let (Some(anchor_line), Some(head_line)) = rows else {
                break;
            };
            if anchor_line >= lines || head_line >= lines {
                break;
            }
            if let (Some(from), Some(to)) = (anchor.on(text, anchor_line), head.on(text, head_line))
            {
                ranges.push(cursor::extend(text, Range::point(from), to));
                if idx == selection.primary_index() {
                    primary = ranges.len() - 1;
                }
                added += 1;
            }
            step += 1;
        }
    }
    with_primary(ctx, ranges, primary)
}

/// Where a grapheme of a range sits: its line, its grapheme column and
/// whether it is at the line's content end (a line break or the text
/// end).
#[derive(Debug, Clone, Copy)]
struct Spot {
    line: usize,
    column: usize,
    at_end: bool,
}

impl Spot {
    fn of(text: RopeSlice<'_>, pos: usize) -> Self {
        let line = cursor::line_of(text, pos);
        Self {
            line,
            column: cursor::grapheme_column(text, pos),
            at_end: pos >= cursor::line_content_end(text, line),
        }
    }

    /// The grapheme at this column on `line`, if the line has one there.
    /// A grapheme of content needs content there; the break of a line
    /// with content takes only a grapheme that was at a content end.
    fn on(self, text: RopeSlice<'_>, line: usize) -> Option<usize> {
        let start = cursor::line_start(text, line);
        let end = cursor::line_content_end(text, line);
        let mut pos = start;
        for _ in 0..self.column {
            if pos >= end {
                return None;
            }
            pos = next_grapheme_boundary(text, pos);
        }
        if pos < end || start == end {
            return Some(pos);
        }
        (self.at_end && end < text.len_chars()).then_some(pos)
    }
}

/// The grapheme on the anchor side of `range`.
fn anchor_position(text: RopeSlice<'_>, range: Range) -> usize {
    match range.direction() {
        Direction::Backward => prev_grapheme_boundary(text, range.anchor),
        Direction::Forward => range.anchor.min(text.len_chars()),
    }
}

/// Each range split at its line breaks into the pieces of line content
/// it covers, direction kept; a range covering no content stays whole.
/// The primary piece is the one holding the primary cursor.
fn split_selection_on_newline(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let text = ctx.text().slice(..);
    let selection = ctx.selection();
    let mut ranges = Vec::with_capacity(selection.len());
    let mut primary = 0;
    for (idx, &range) in selection.iter().enumerate() {
        let mut pieces = Vec::new();
        if !range.is_empty() {
            let first = cursor::line_of(text, range.from());
            let last = cursor::line_of(text, prev_grapheme_boundary(text, range.to()));
            for line in first..=last {
                let from = range.from().max(cursor::line_start(text, line));
                let to = range.to().min(cursor::line_content_end(text, line));
                if from < to {
                    pieces.push(match range.direction() {
                        Direction::Forward => Range::new(from, to),
                        Direction::Backward => Range::new(to, from),
                    });
                }
            }
        }
        if pieces.is_empty() {
            pieces.push(range);
        }
        if idx == selection.primary_index() {
            primary = match range.direction() {
                Direction::Forward => ranges.len() + pieces.len() - 1,
                Direction::Backward => ranges.len(),
            };
        }
        ranges.extend(pieces);
    }
    with_primary(ctx, ranges, primary)
}

fn with_primary(
    ctx: &mut Context<'_>,
    ranges: Vec<Range>,
    primary: usize,
) -> Result<(), EditorError> {
    match Selection::new(ranges, primary) {
        Ok(selection) => ctx.set_selection(selection),
        Err(_) => Ok(()),
    }
}
