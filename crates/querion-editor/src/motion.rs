//! Word, find, paragraph, goto and bracket motions. The scans are pure
//! functions over the text; the commands run them through
//! `commands::span_motion` (motions that select what they move over) and
//! `commands::motion` (motions that move the block).

use querion_core::grapheme::{next_grapheme_boundary, prev_grapheme_boundary};
use querion_core::{Direction, Range, RopeSlice};

use crate::command::{Command, Context, Handler, Invocation, Scope};
use crate::commands::{motion, screen_row_motion, span_motion, text_row_near};
use crate::cursor;
use crate::document::WHOLE_FILE_LIMIT;
use crate::editor::scroll_off;
use crate::error::EditorError;
use crate::jump::jumping;
use crate::mode::Mode;
use crate::mouse::{band, top_within};
use crate::rows::ViewRow;

pub(crate) const BUILTIN: [Command; 25] = [
    Command {
        name: "move_next_word_start",
        doc: "Select to the start of the next word.",
        run: Handler::Fallible(move_next_word_start),
        scope: Scope::Text,
    },
    Command {
        name: "move_prev_word_start",
        doc: "Select back to the start of the previous word.",
        run: Handler::Fallible(move_prev_word_start),
        scope: Scope::Text,
    },
    Command {
        name: "move_next_word_end",
        doc: "Select to the end of the next word.",
        run: Handler::Fallible(move_next_word_end),
        scope: Scope::Text,
    },
    Command {
        name: "move_next_long_word_start",
        doc: "Select to the start of the next WORD (words and punctuation joined).",
        run: Handler::Fallible(move_next_long_word_start),
        scope: Scope::Text,
    },
    Command {
        name: "move_prev_long_word_start",
        doc: "Select back to the start of the previous WORD.",
        run: Handler::Fallible(move_prev_long_word_start),
        scope: Scope::Text,
    },
    Command {
        name: "move_next_long_word_end",
        doc: "Select to the end of the next WORD.",
        run: Handler::Fallible(move_next_long_word_end),
        scope: Scope::Text,
    },
    Command {
        name: "find_next_char",
        doc: "Select to the next occurrence of the character typed next.",
        run: Handler::Fallible(find_next_char),
        scope: Scope::Text,
    },
    Command {
        name: "till_next_char",
        doc: "Select up to before the next occurrence of the character typed next.",
        run: Handler::Fallible(till_next_char),
        scope: Scope::Text,
    },
    Command {
        name: "find_prev_char",
        doc: "Select back to the previous occurrence of the character typed next.",
        run: Handler::Fallible(find_prev_char),
        scope: Scope::Text,
    },
    Command {
        name: "till_prev_char",
        doc: "Select back to after the previous occurrence of the character typed next.",
        run: Handler::Fallible(till_prev_char),
        scope: Scope::Text,
    },
    Command {
        name: "goto_next_paragraph",
        doc: "Select to the start of the next paragraph.",
        run: Handler::Fallible(goto_next_paragraph),
        scope: Scope::Text,
    },
    Command {
        name: "goto_prev_paragraph",
        doc: "Select back to the start of the paragraph.",
        run: Handler::Fallible(goto_prev_paragraph),
        scope: Scope::Text,
    },
    Command {
        name: "goto_file_start",
        doc: "Go to the first line, or to line count.",
        run: Handler::Fallible(goto_file_start),
        scope: Scope::Text,
    },
    Command {
        name: "goto_line",
        doc: "Go to line count, or to the last line.",
        run: Handler::Fallible(goto_line),
        scope: Scope::Text,
    },
    Command {
        name: "goto_last_line",
        doc: "Go to the last line.",
        run: Handler::Fallible(goto_last_line),
        scope: Scope::Text,
    },
    Command {
        name: "match_brackets",
        doc: "Go to the bracket matching the one under the cursor.",
        run: Handler::Fallible(match_brackets),
        scope: Scope::Text,
    },
    Command {
        name: "page_down",
        doc: "Scroll a page down, the cursors moving with the text.",
        run: Handler::Fallible(page_down),
        scope: Scope::Text,
    },
    Command {
        name: "page_up",
        doc: "Scroll a page up, the cursors moving with the text.",
        run: Handler::Fallible(page_up),
        scope: Scope::Text,
    },
    Command {
        name: "page_cursor_half_down",
        doc: "Scroll half a page down, the cursors moving with the text.",
        run: Handler::Fallible(page_cursor_half_down),
        scope: Scope::Text,
    },
    Command {
        name: "page_cursor_half_up",
        doc: "Scroll half a page up, the cursors moving with the text.",
        run: Handler::Fallible(page_cursor_half_up),
        scope: Scope::Text,
    },
    Command {
        name: "goto_window_top",
        doc: "Go to the top line on screen, or count lines below it.",
        run: Handler::Fallible(goto_window_top),
        scope: Scope::Text,
    },
    Command {
        name: "goto_window_center",
        doc: "Go to the middle line on screen.",
        run: Handler::Fallible(goto_window_center),
        scope: Scope::Text,
    },
    Command {
        name: "goto_window_bottom",
        doc: "Go to the bottom line on screen, or count lines above it.",
        run: Handler::Fallible(goto_window_bottom),
        scope: Scope::Text,
    },
    Command {
        name: "goto_first_nonwhitespace",
        doc: "Go to the first non-blank character of the line.",
        run: Handler::Fallible(goto_first_nonwhitespace),
        scope: Scope::Text,
    },
    Command {
        name: "repeat_last_motion",
        doc: "Repeat the last find, paragraph or text object motion.",
        run: Handler::Fallible(repeat_last_motion),
        scope: Scope::Text,
    },
];

/// What a grapheme is for word motions, by its first char.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    Break,
    Space,
    Word,
    Punctuation,
}

pub(crate) fn class_of(c: char) -> Class {
    match c {
        '\n' | '\r' => Class::Break,
        c if c.is_whitespace() => Class::Space,
        c if c.is_alphanumeric() || c == '_' => Class::Word,
        _ => Class::Punctuation,
    }
}

/// Where a word motion goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WordTarget {
    NextStart,
    NextEnd,
    PrevStart,
}

const fn reverse(direction: Direction) -> Direction {
    match direction {
        Direction::Forward => Direction::Backward,
        Direction::Backward => Direction::Forward,
    }
}

/// The next grapheme from the boundary `pos` going `direction`: its class
/// and the boundary on its far side.
pub(crate) fn step(
    text: RopeSlice<'_>,
    pos: usize,
    direction: Direction,
) -> Option<(Class, usize)> {
    match direction {
        Direction::Forward if pos < text.len_chars() => {
            Some((class_of(text.char(pos)), next_grapheme_boundary(text, pos)))
        }
        Direction::Backward if pos > 0 => {
            let start = prev_grapheme_boundary(text, pos);
            Some((class_of(text.char(start)), start))
        }
        Direction::Forward | Direction::Backward => None,
    }
}

/// Graphemes from the boundary `from` going `direction`, as `(start,
/// end)`, while they start before `bound` (forward) or end after it.
fn graphemes(
    text: RopeSlice<'_>,
    from: usize,
    direction: Direction,
    bound: usize,
) -> impl Iterator<Item = (usize, usize)> {
    let mut at = from;
    std::iter::from_fn(move || match direction {
        Direction::Forward if at < bound => {
            let start = at;
            at = next_grapheme_boundary(text, at);
            Some((start, at))
        }
        Direction::Backward if at > bound => {
            let end = at;
            at = prev_grapheme_boundary(text, at);
            Some((at, end))
        }
        Direction::Forward | Direction::Backward => None,
    })
}

/// The char index `limit` bytes from `pos` going `direction`, within the
/// text.
pub(crate) fn scan_bound(
    text: RopeSlice<'_>,
    pos: usize,
    direction: Direction,
    limit: usize,
) -> usize {
    let byte = text.char_to_byte(pos.min(text.len_chars()));
    match direction {
        Direction::Forward => text.byte_to_char(byte.saturating_add(limit).min(text.len_bytes())),
        Direction::Backward => text.byte_to_char(byte.saturating_sub(limit)),
    }
}

/// Whether going from a grapheme of class `prev` to one of `next` reaches
/// `target`.
fn reached(target: WordTarget, long: bool, prev: Class, next: Class) -> bool {
    let joined = |class| match class {
        Class::Punctuation if long => Class::Word,
        class => class,
    };
    if joined(prev) == joined(next) {
        return false;
    }
    match target {
        WordTarget::NextStart => next != Class::Space,
        WordTarget::NextEnd | WordTarget::PrevStart => {
            matches!(prev, Class::Word | Class::Punctuation) || next == Class::Break
        }
    }
}

/// The span a word motion selects from `range`, `count` times; `long`
/// for WORDs. It starts at the cursor's grapheme, or past the line breaks
/// after it, and never takes in a line break. At the text end (start for
/// `PrevStart`) `range` is returned as it is.
pub(crate) fn word(
    text: RopeSlice<'_>,
    range: Range,
    count: usize,
    target: WordTarget,
    long: bool,
) -> Range {
    let direction = match target {
        WordTarget::PrevStart => Direction::Backward,
        WordTarget::NextStart | WordTarget::NextEnd => Direction::Forward,
    };
    let at_edge = match direction {
        Direction::Forward => range.head >= text.len_chars(),
        Direction::Backward => range.head == 0,
    };
    if at_edge {
        return range;
    }
    let pos = cursor::cursor_position(text, range);
    let end = next_grapheme_boundary(text, pos);
    let mut span = match direction {
        Direction::Forward => Range::new(pos, end),
        Direction::Backward => Range::new(end, pos),
    };
    for _ in 0..count {
        let next = word_step(text, span, direction, |prev, next| {
            reached(target, long, prev, next)
        });
        if next == span {
            break;
        }
        span = next;
    }
    span
}

fn word_step(
    text: RopeSlice<'_>,
    span: Range,
    direction: Direction,
    reached: impl Fn(Class, Class) -> bool,
) -> Range {
    let (mut anchor, mut head) = (span.anchor, span.head);
    let mut prev = step(text, head, reverse(direction)).map(|(class, _)| class);
    while let Some((Class::Break, past)) = step(text, head, direction) {
        prev = Some(Class::Break);
        head = past;
    }
    if prev == Some(Class::Break) {
        anchor = head;
    }
    let start = head;
    while let Some((class, past)) = step(text, head, direction) {
        if prev.is_none_or(|prev| reached(prev, class)) {
            if head != start {
                break;
            }
            anchor = head;
        }
        prev = Some(class);
        head = past;
    }
    Range::new(anchor, head)
}

/// Whether the grapheme `start..end` is what `f` looks for with `c`: any
/// line break for `\n`, else exactly `c`.
fn is_target(text: RopeSlice<'_>, start: usize, end: usize, c: char) -> bool {
    let first = text.char(start);
    if c == '\n' {
        class_of(first) == Class::Break
    } else {
        end == start + 1 && first == c
    }
}

/// Where a find from the cursor grapheme at `pos` starts looking.
fn scan_start(text: RopeSlice<'_>, pos: usize, direction: Direction) -> usize {
    match direction {
        Direction::Forward => next_grapheme_boundary(text, pos),
        Direction::Backward => pos,
    }
}

/// The start of the `count`th grapheme matching `c` after the grapheme at
/// `pos` (`Forward`) or before `pos`, looking at most `limit` bytes away.
pub(crate) fn find(
    text: RopeSlice<'_>,
    pos: usize,
    c: char,
    count: usize,
    direction: Direction,
    limit: usize,
) -> Option<usize> {
    let bound = scan_bound(text, pos, direction, limit);
    graphemes(text, scan_start(text, pos, direction), direction, bound)
        .filter(|&(start, end)| is_target(text, start, end, c))
        .nth(count.saturating_sub(1))
        .map(|(start, _)| start)
}

/// The span `f` (`Forward`, `till` false), `t`, `F` or `T` selects from
/// the cursor of `range`: to the `count`th `c`, or for `till` to the
/// grapheme before it (after it backwards), a `c` right next to the
/// cursor not counted. `range` when there is no such `c`.
pub(crate) fn find_span(
    text: RopeSlice<'_>,
    range: Range,
    c: char,
    count: usize,
    direction: Direction,
    till: bool,
    limit: usize,
) -> Range {
    let pos = cursor::cursor_position(text, range);
    let edge = match direction {
        Direction::Forward => text.len_chars(),
        Direction::Backward => 0,
    };
    let adjacent = till
        && graphemes(text, scan_start(text, pos, direction), direction, edge)
            .next()
            .is_some_and(|(start, end)| is_target(text, start, end, c));
    let count = if adjacent {
        count.saturating_add(1)
    } else {
        count
    };
    let Some(hit) = find(text, pos, c, count, direction, limit) else {
        return range;
    };
    let target = match (till, direction) {
        (false, _) => hit,
        (true, Direction::Forward) => prev_grapheme_boundary(text, hit),
        (true, Direction::Backward) => next_grapheme_boundary(text, hit),
    };
    cursor::extend(text, cursor::block_at(text, pos), target)
}

pub(crate) fn blank(text: RopeSlice<'_>, line: usize) -> bool {
    cursor::line_content_end(text, line) == cursor::line_start(text, line)
}

/// The span `] p` selects from `range`, `count` times: to the start of
/// the line after the paragraph and the blank lines after it. A cursor
/// on the last blank line before a paragraph starts with that paragraph.
/// `range` when the scan would go more than `limit` bytes.
pub(crate) fn next_paragraph(
    text: RopeSlice<'_>,
    range: Range,
    count: usize,
    limit: usize,
) -> Range {
    let lines = text.len_lines();
    let pos = cursor::cursor_position(text, range);
    let block_end = next_grapheme_boundary(text, pos);
    let mut line = cursor::line_of(text, pos);
    let last_grapheme = prev_grapheme_boundary(text, text.line_to_char(line + 1)) == pos;
    let skip = blank(text, line) && !blank(text, (line + 1).min(lines - 1)) && last_grapheme;
    if skip {
        line += 1;
    }
    let bound = scan_bound(text, pos, Direction::Forward, limit);
    let cut = bound < text.len_chars();
    let mut last = line;
    for _ in 0..count {
        for is_blank in [false, true] {
            while line < lines && blank(text, line) == is_blank {
                if cut && cursor::line_start(text, line) >= bound {
                    return range;
                }
                line += 1;
            }
        }
        if line == last {
            break;
        }
        last = line;
    }
    let anchor = if skip { block_end } else { pos };
    Range::new(anchor, text.line_to_char(line))
}

/// The span `[ p` selects from `range`, `count` times: back to the start
/// of the paragraph, or of the one before when the cursor is on the first
/// grapheme after blank lines. `range` when the scan would go more than
/// `limit` bytes.
pub(crate) fn prev_paragraph(
    text: RopeSlice<'_>,
    range: Range,
    count: usize,
    limit: usize,
) -> Range {
    let pos = cursor::cursor_position(text, range);
    let mut line = cursor::line_of(text, pos);
    let first_grapheme = cursor::line_start(text, line) == pos;
    let after_blank = blank(text, line.saturating_sub(1)) && !blank(text, line);
    if after_blank && !first_grapheme {
        line += 1;
    }
    let bound = scan_bound(text, pos, Direction::Backward, limit);
    let cut = bound > 0;
    let mut last = line;
    for _ in 0..count {
        for is_blank in [true, false] {
            while line > 0 && blank(text, line - 1) == is_blank {
                if cut && text.line_to_char(line) <= bound {
                    return range;
                }
                line -= 1;
            }
        }
        if line == last {
            break;
        }
        last = line;
    }
    let anchor = if after_blank && first_grapheme {
        pos
    } else {
        next_grapheme_boundary(text, pos)
    };
    Range::new(anchor, cursor::line_start(text, line))
}

pub(crate) const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// The bracket matching the one-char grapheme at `pos`, nested pairs of
/// the same kind skipped, looking at most `limit` bytes away. Plain text:
/// brackets in strings and comments count too.
pub(crate) fn matching_bracket(text: RopeSlice<'_>, pos: usize, limit: usize) -> Option<usize> {
    if pos >= text.len_chars() || next_grapheme_boundary(text, pos) != pos + 1 {
        return None;
    }
    let c = text.char(pos);
    let &pair = PAIRS
        .iter()
        .find(|&&(open, close)| c == open || c == close)?;
    let (from, direction) = if c == pair.0 {
        (pos + 1, Direction::Forward)
    } else {
        (pos, Direction::Backward)
    };
    unmatched(
        text,
        from,
        direction,
        pair,
        scan_bound(text, pos, direction, limit),
    )
}

/// The first one-char grapheme from the boundary `from` going `direction`
/// that no nested pair takes: the `close` of `pair` forward, its `open`
/// backward. Graphemes up to `bound` are looked at, as `graphemes` takes
/// it.
pub(crate) fn unmatched(
    text: RopeSlice<'_>,
    from: usize,
    direction: Direction,
    (open, close): (char, char),
    bound: usize,
) -> Option<usize> {
    let (same, other) = match direction {
        Direction::Forward => (open, close),
        Direction::Backward => (close, open),
    };
    let mut depth: usize = 0;
    for (start, end) in graphemes(text, from, direction, bound) {
        if end != start + 1 {
            continue;
        }
        let ch = text.char(start);
        if ch == same {
            depth += 1;
        } else if ch == other {
            if depth == 0 {
                return Some(start);
            }
            depth -= 1;
        }
    }
    None
}

/// The last line `G` goes to: the one before an empty last line.
fn last_line(text: RopeSlice<'_>) -> usize {
    let last = text.len_lines() - 1;
    if last > 0 && cursor::line_start(text, last) == text.len_chars() {
        last - 1
    } else {
        last
    }
}

/// Moves each cursor to the start of the 0-based `line`, clamped to the
/// last line; select mode extends.
pub(crate) fn goto_line_index(ctx: &mut Context<'_>, line: usize) -> Result<(), EditorError> {
    motion(ctx, move |text, _, _, _| {
        cursor::line_start(text, line.min(last_line(text)))
    })
}

fn word_motion(ctx: &mut Context<'_>, target: WordTarget, long: bool) -> Result<(), EditorError> {
    let count = ctx.count();
    span_motion(ctx, |text, range| word(text, range, count, target, long))
}

fn move_next_word_start(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    word_motion(ctx, WordTarget::NextStart, false)
}

fn move_prev_word_start(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    word_motion(ctx, WordTarget::PrevStart, false)
}

fn move_next_word_end(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    word_motion(ctx, WordTarget::NextEnd, false)
}

fn move_next_long_word_start(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    word_motion(ctx, WordTarget::NextStart, true)
}

fn move_prev_long_word_start(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    word_motion(ctx, WordTarget::PrevStart, true)
}

fn move_next_long_word_end(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    word_motion(ctx, WordTarget::NextEnd, true)
}

fn find_char(ctx: &mut Context<'_>, direction: Direction, till: bool) -> Result<(), EditorError> {
    let Some(c) = ctx.char_arg() else {
        ctx.wait_for_char();
        return Ok(());
    };
    ctx.repeatable();
    let count = ctx.count();
    span_motion(ctx, |text, range| {
        find_span(text, range, c, count, direction, till, WHOLE_FILE_LIMIT)
    })
}

fn find_next_char(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    find_char(ctx, Direction::Forward, false)
}

fn till_next_char(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    find_char(ctx, Direction::Forward, true)
}

fn find_prev_char(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    find_char(ctx, Direction::Backward, false)
}

fn till_prev_char(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    find_char(ctx, Direction::Backward, true)
}

fn goto_next_paragraph(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.repeatable();
    let count = ctx.count();
    span_motion(ctx, |text, range| {
        next_paragraph(text, range, count, WHOLE_FILE_LIMIT)
    })
}

fn goto_prev_paragraph(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.repeatable();
    let count = ctx.count();
    span_motion(ctx, |text, range| {
        prev_paragraph(text, range, count, WHOLE_FILE_LIMIT)
    })
}

fn goto_file_start(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let line = ctx.count_given().map_or(0, |n| n.get() - 1);
    jumping(ctx, |ctx| goto_line_index(ctx, line))
}

fn goto_line(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let line = ctx.count_given().map_or(usize::MAX, |n| n.get() - 1);
    jumping(ctx, |ctx| goto_line_index(ctx, line))
}

fn goto_last_line(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    jumping(ctx, |ctx| goto_line_index(ctx, usize::MAX))
}

/// Ranges on a bracket move to its match, the others stay; an error when
/// no range has a match.
fn match_brackets(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let mode = ctx.mode();
    let text = ctx.text().slice(..);
    let mut found = false;
    let selection = ctx.selection().transform(|range| {
        let pos = cursor::cursor_position(text, range);
        let Some(to) = matching_bracket(text, pos, WHOLE_FILE_LIMIT) else {
            return range;
        };
        found = true;
        match mode {
            Mode::Select => cursor::extend(text, range, to),
            Mode::Normal | Mode::Insert => cursor::place(text, to, mode),
        }
    });
    if !found {
        return Err(EditorError::NoMatchingBracket);
    }
    ctx.set_selection(selection)
}

/// Scrolls the view `step(height)` rows down or up per count, as far as
/// it goes, and moves each cursor as many rows at the column it wants,
/// to the first or last line past the text's ends; the primary one stays
/// inside the scroll-off band. Nothing before the view has a height.
fn page_motion(
    ctx: &mut Context<'_>,
    step: impl Fn(usize) -> usize,
    down: bool,
) -> Result<(), EditorError> {
    let height = ctx.view().height();
    if height == 0 {
        return Ok(());
    }
    let rows = step(height).max(1).saturating_mul(ctx.count());
    let Some((selection, sticky, top)) = ctx.editor().layout_of(ctx.view()).map(|layout| {
        let before = layout.clamp(ctx.view().top);
        let top = if down {
            top_within(&layout, before, layout.forward(before, rows), height)
        } else {
            layout.backward(before, rows)
        };
        let (low, high) = band(&layout, top, height);
        let primary = ctx.selection().primary_index();
        let (selection, sticky) = screen_row_motion(ctx, &layout, down, |index, row| {
            let to = if down {
                layout.forward(row, rows)
            } else {
                layout.backward(row, rows)
            };
            if index == primary {
                to.clamp(low, high)
            } else {
                to
            }
        });
        (selection, sticky, top)
    }) else {
        return Ok(());
    };
    ctx.set_selection(selection)?;
    ctx.set_wanted(sticky);
    ctx.set_top(top);
    Ok(())
}

fn page_down(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    page_motion(ctx, |height| height.saturating_sub(2), true)
}

fn page_up(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    page_motion(ctx, |height| height.saturating_sub(2), false)
}

fn page_cursor_half_down(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    page_motion(ctx, |height| height / 2, true)
}

fn page_cursor_half_up(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    page_motion(ctx, |height| height / 2, false)
}

/// Where a screen motion goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Top,
    Center,
    Bottom,
}

/// Moves each cursor to the start of the text row on screen `at` names:
/// the top or bottom one inside the scroll-off unless the view shows that
/// end of the text, or count rows from that edge; select mode extends.
fn window_motion(ctx: &mut Context<'_>, at: Screen) -> Result<(), EditorError> {
    let height = ctx.view().height();
    if height == 0 {
        return Ok(());
    }
    let from_edge = ctx.count_given().map_or(0, |n| n.get() - 1);
    let Some(pos) = ctx.editor().layout_of(ctx.view()).and_then(|layout| {
        let top = layout.clamp(ctx.view().top);
        let bottom = layout.bottom(top, height);
        let shown = layout.distance(top, bottom, height).unwrap_or_default();
        let off = scroll_off(height);
        let (row, down) = match at {
            Screen::Top => {
                let edge = if top == layout.first() { 0 } else { off };
                (layout.forward(top, from_edge.max(edge).min(shown)), true)
            }
            Screen::Center => (layout.forward(top, shown / 2), true),
            Screen::Bottom => {
                let edge = if bottom >= layout.last() { 0 } else { off };
                (
                    layout.backward(bottom, from_edge.max(edge).min(shown)),
                    false,
                )
            }
        };
        let ViewRow::Line { line, part } = layout.at(text_row_near(&layout, row, down)?) else {
            return None;
        };
        let (start, _) = layout.span(line, part);
        Some(cursor::line_start(layout.text(), line) + start)
    }) else {
        return Ok(());
    };
    motion(ctx, |_, _, _, _| pos)
}

fn goto_window_top(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    window_motion(ctx, Screen::Top)
}

fn goto_window_center(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    window_motion(ctx, Screen::Center)
}

fn goto_window_bottom(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    window_motion(ctx, Screen::Bottom)
}

/// The first char of `line` that is no whitespace; the line's last
/// cursor position on a blank line.
pub(crate) fn first_nonwhitespace(text: RopeSlice<'_>, line: usize, mode: Mode) -> usize {
    let start = cursor::line_start(text, line);
    let end = cursor::line_content_end(text, line);
    text.slice(start..end)
        .chars()
        .position(|c| !c.is_whitespace())
        .map_or_else(|| cursor::line_last(text, line, mode), |at| start + at)
}

fn goto_first_nonwhitespace(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    motion(ctx, |text, pos, _, mode| {
        first_nonwhitespace(text, cursor::line_of(text, pos), mode)
    })
}

/// Runs the last repeatable motion again, count times, with the count
/// and characters it had; nothing before the first.
fn repeat_last_motion(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let Some((name, invocation)) = ctx.editor().last_motion else {
        return Ok(());
    };
    let Some(command) = ctx.editor().registry().get(name).copied() else {
        return Ok(());
    };
    let invocation = Invocation {
        now: ctx.now(),
        ..invocation
    };
    for _ in 0..ctx.count() {
        command
            .run
            .call(&mut Context::new(ctx.editor_mut(), Some(name), invocation))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use querion_core::Rope;

    use super::*;

    const FWD: Direction = Direction::Forward;
    const BACK: Direction = Direction::Backward;
    const ALL: usize = usize::MAX;

    fn with<T>(text: &str, f: impl FnOnce(RopeSlice<'_>) -> T) -> T {
        let rope = Rope::from_str(text);
        f(rope.slice(..))
    }

    const fn r(anchor: usize, head: usize) -> Range {
        Range::new(anchor, head)
    }

    #[test]
    fn classes_by_first_char() {
        let cases = [
            ('_', Class::Word),
            ('7', Class::Word),
            ('a', Class::Word),
            ('\u{44f}', Class::Word),
            ('\u{4e2d}', Class::Word),
            ('.', Class::Punctuation),
            ('(', Class::Punctuation),
            ('\u{200d}', Class::Punctuation),
            ('\u{1f469}', Class::Punctuation),
            (' ', Class::Space),
            ('\t', Class::Space),
            ('\u{a0}', Class::Space),
            ('\n', Class::Break),
            ('\r', Class::Break),
        ];
        for (c, class) in cases {
            assert_eq!(class_of(c), class, "{c:?}");
        }
    }

    fn words(text: &str, target: WordTarget, long: bool, cases: &[(Range, usize, Range)]) {
        with(text, |t| {
            for &(from, count, to) in cases {
                assert_eq!(
                    word(t, from, count, target, long),
                    to,
                    "{target:?} long {long} x{count} from {from:?} in {text:?}"
                );
            }
        });
    }

    #[test]
    fn next_word_start() {
        use WordTarget::NextStart;
        words(
            "ab cd",
            NextStart,
            false,
            &[
                (r(0, 1), 1, r(0, 3)),
                (r(0, 1), 2, r(3, 5)),
                (r(0, 1), 9, r(3, 5)),
                (r(0, 3), 1, r(3, 5)),
                (r(4, 5), 1, r(4, 5)),
                (r(5, 3), 1, r(3, 5)),
                (Range::point(0), 1, r(0, 3)),
            ],
        );
        words("a.b c", NextStart, false, &[(r(0, 1), 1, r(1, 2))]);
        words("  ab", NextStart, false, &[(r(0, 1), 1, r(0, 2))]);
        words("ab  \ncd", NextStart, false, &[(r(0, 1), 1, r(0, 4))]);
        words(
            "ab\ncd",
            NextStart,
            false,
            &[(r(0, 1), 1, r(0, 2)), (r(1, 2), 1, r(3, 5))],
        );
        words("ab\r\ncd", NextStart, false, &[(r(1, 2), 1, r(4, 6))]);
        words("a\n\nb", NextStart, false, &[(r(0, 1), 1, r(3, 4))]);
        words("ab\n", NextStart, false, &[(r(1, 2), 1, Range::point(3))]);
        words(
            "",
            NextStart,
            false,
            &[(Range::point(0), 1, Range::point(0))],
        );
        words("ae\u{301}b c", NextStart, false, &[(r(0, 1), 1, r(0, 5))]);
        words(
            "\u{1f469}\u{200d}\u{1f4bb} a",
            NextStart,
            false,
            &[(r(0, 3), 1, r(0, 4))],
        );
    }

    #[test]
    fn next_long_word_start() {
        words(
            "a.b c,d e",
            WordTarget::NextStart,
            true,
            &[(r(0, 1), 1, r(0, 4)), (r(0, 1), 2, r(4, 8))],
        );
    }

    #[test]
    fn next_word_end() {
        use WordTarget::NextEnd;
        words(
            "ab cd",
            NextEnd,
            false,
            &[
                (r(0, 1), 1, r(0, 2)),
                (r(0, 2), 1, r(2, 5)),
                (r(0, 1), 2, r(2, 5)),
            ],
        );
        words("ab\ncd", NextEnd, false, &[(r(0, 2), 1, r(3, 5))]);
        words("a\nb", NextEnd, false, &[(r(0, 1), 1, r(2, 3))]);
        words("a.b c", NextEnd, false, &[(r(0, 1), 1, r(1, 2))]);
        words("a.b c", NextEnd, true, &[(r(0, 1), 1, r(0, 3))]);
        words("ae\u{301}b c", NextEnd, false, &[(r(0, 1), 1, r(0, 4))]);
    }

    #[test]
    fn prev_word_start() {
        use WordTarget::PrevStart;
        words(
            "ab cd",
            PrevStart,
            false,
            &[
                (r(4, 5), 1, r(5, 3)),
                (r(5, 3), 1, r(3, 0)),
                (r(4, 5), 2, r(3, 0)),
                (r(0, 1), 1, r(1, 0)),
                (r(1, 0), 1, r(1, 0)),
            ],
        );
        words("ab\ncd", PrevStart, false, &[(r(3, 4), 1, r(2, 0))]);
        words("\nab", PrevStart, false, &[(r(1, 2), 1, Range::point(0))]);
        words("a.b c", PrevStart, true, &[(r(4, 5), 1, r(4, 0))]);
        words("a.b c", PrevStart, false, &[(r(4, 5), 1, r(4, 2))]);
    }

    #[test]
    fn find_counts_hits_after_and_before_the_cursor() {
        with("abcabc", |t| {
            assert_eq!(find(t, 0, 'c', 1, FWD, ALL), Some(2));
            assert_eq!(find(t, 0, 'c', 2, FWD, ALL), Some(5));
            assert_eq!(find(t, 0, 'c', 3, FWD, ALL), None);
            assert_eq!(find(t, 0, 'a', 1, FWD, ALL), Some(3));
            assert_eq!(find(t, 5, 'a', 1, BACK, ALL), Some(3));
            assert_eq!(find(t, 5, 'a', 2, BACK, ALL), Some(0));
            assert_eq!(find(t, 3, 'a', 1, BACK, ALL), Some(0));
            assert_eq!(find(t, 0, 'a', 1, BACK, ALL), None);
            assert_eq!(find(t, 6, 'c', 1, FWD, ALL), None);
            assert_eq!(find(t, 0, 'x', 1, FWD, ALL), None);
        });
    }

    #[test]
    fn find_matches_whole_graphemes() {
        with("xe\u{301}e\r\nf\ng\rh", |t| {
            assert_eq!(find(t, 0, 'e', 1, FWD, ALL), Some(3));
            assert_eq!(find(t, 0, '\n', 1, FWD, ALL), Some(4));
            assert_eq!(find(t, 0, '\n', 2, FWD, ALL), Some(7));
            assert_eq!(find(t, 0, '\n', 3, FWD, ALL), Some(9));
            assert_eq!(find(t, 0, '\r', 1, FWD, ALL), Some(9));
            assert_eq!(find(t, 10, '\n', 1, BACK, ALL), Some(9));
        });
    }

    #[test]
    fn find_stops_at_the_bound() {
        with("a....b", |t| {
            assert_eq!(find(t, 0, 'b', 1, FWD, 3), None);
            assert_eq!(find(t, 0, 'b', 1, FWD, 5), None);
            assert_eq!(find(t, 0, 'b', 1, FWD, 6), Some(5));
            assert_eq!(find(t, 5, 'a', 1, BACK, 4), None);
            assert_eq!(find(t, 5, 'a', 1, BACK, 5), Some(0));
        });
    }

    #[test]
    fn find_spans() {
        with("abcabc", |t| {
            let span = |range, c, count, direction, till| {
                find_span(t, range, c, count, direction, till, ALL)
            };
            assert_eq!(span(r(0, 1), 'c', 1, FWD, false), r(0, 3));
            assert_eq!(span(r(0, 1), 'c', 1, FWD, true), r(0, 2));
            assert_eq!(span(r(0, 1), 'b', 1, FWD, true), r(0, 4));
            assert_eq!(span(r(0, 1), 'b', 2, FWD, true), r(0, 1));
            assert_eq!(span(r(4, 5), 'a', 1, BACK, false), r(5, 3));
            assert_eq!(span(r(4, 5), 'a', 1, BACK, true), r(5, 1));
            assert_eq!(span(r(5, 6), 'a', 1, BACK, true), r(6, 4));
            assert_eq!(span(r(0, 3), 'a', 1, FWD, false), r(2, 4));
            assert_eq!(span(r(0, 1), 'x', 1, FWD, false), r(0, 1));
            assert_eq!(span(r(2, 0), 'x', 1, BACK, true), r(2, 0));
        });
        with("ab\n", |t| {
            let end = Range::point(3);
            assert_eq!(find_span(t, end, 'a', 1, BACK, false, ALL), r(3, 0));
        });
    }

    #[test]
    fn next_paragraphs() {
        with("a\nb\n\nc\nd\n", |t| {
            assert_eq!(next_paragraph(t, r(0, 1), 1, ALL), r(0, 5));
            assert_eq!(next_paragraph(t, r(0, 1), 2, ALL), r(0, 9));
            assert_eq!(next_paragraph(t, r(0, 1), 9, ALL), r(0, 9));
            assert_eq!(next_paragraph(t, r(4, 5), 1, ALL), r(5, 9));
            assert_eq!(next_paragraph(t, r(2, 3), 1, ALL), r(2, 5));
            assert_eq!(next_paragraph(t, Range::point(9), 1, ALL), r(9, 9));
        });
        with("ab", |t| {
            assert_eq!(next_paragraph(t, r(0, 1), 1, ALL), r(0, 2));
            assert_eq!(next_paragraph(t, r(0, 2), 1, ALL), r(1, 2));
        });
        with("a\r\n\r\nb", |t| {
            assert_eq!(next_paragraph(t, r(0, 1), 1, ALL), r(0, 5));
            assert_eq!(next_paragraph(t, r(3, 5), 1, ALL), r(5, 6));
        });
        with("", |t| {
            assert_eq!(next_paragraph(t, Range::point(0), 1, ALL), Range::point(0));
        });
    }

    #[test]
    fn prev_paragraphs() {
        with("a\nb\n\nc\nd\n", |t| {
            assert_eq!(prev_paragraph(t, r(7, 8), 1, ALL), r(8, 5));
            assert_eq!(prev_paragraph(t, r(5, 6), 1, ALL), r(5, 0));
            assert_eq!(prev_paragraph(t, r(7, 8), 2, ALL), r(8, 0));
            assert_eq!(prev_paragraph(t, r(2, 3), 1, ALL), r(3, 0));
            assert_eq!(prev_paragraph(t, r(4, 5), 1, ALL), r(5, 0));
            assert_eq!(prev_paragraph(t, r(0, 1), 1, ALL), r(1, 0));
        });
        with("a\r\n\r\nb", |t| {
            assert_eq!(prev_paragraph(t, r(5, 6), 1, ALL), r(5, 0));
        });
    }

    #[test]
    fn paragraph_scans_stop_at_the_bound() {
        with("a\nb\n\nc", |t| {
            assert_eq!(next_paragraph(t, r(0, 1), 1, 1), r(0, 1));
            assert_eq!(next_paragraph(t, r(0, 1), 1, 5), r(0, 5));
            assert_eq!(prev_paragraph(t, r(5, 6), 2, 1), r(5, 6));
            assert_eq!(prev_paragraph(t, r(5, 6), 2, 5), r(5, 0));
        });
    }

    #[test]
    fn brackets_match_with_nesting() {
        with("(a[b]c)", |t| {
            let found: Vec<_> = (0..8).map(|pos| matching_bracket(t, pos, ALL)).collect();
            assert_eq!(
                found,
                [Some(6), None, Some(4), None, Some(2), None, Some(0), None]
            );
        });
        with("((a)){}", |t| {
            assert_eq!(matching_bracket(t, 0, ALL), Some(4));
            assert_eq!(matching_bracket(t, 1, ALL), Some(3));
            assert_eq!(matching_bracket(t, 4, ALL), Some(0));
            assert_eq!(matching_bracket(t, 5, ALL), Some(6));
        });
        with("(a[b)c]", |t| {
            assert_eq!(matching_bracket(t, 0, ALL), Some(4));
            assert_eq!(matching_bracket(t, 6, ALL), Some(2));
        });
        with("(ab", |t| assert_eq!(matching_bracket(t, 0, ALL), None));
        with(")ab", |t| assert_eq!(matching_bracket(t, 0, ALL), None));
        with("ab(", |t| assert_eq!(matching_bracket(t, 2, ALL), None));
        with("(\u{301}a)", |t| {
            assert_eq!(matching_bracket(t, 0, ALL), None);
        });
        with("(a(\u{301})", |t| {
            assert_eq!(matching_bracket(t, 0, ALL), Some(4));
        });
        with("", |t| assert_eq!(matching_bracket(t, 0, ALL), None));
    }

    #[test]
    fn bracket_scans_stop_at_the_bound() {
        with("(abc)", |t| {
            assert_eq!(matching_bracket(t, 0, 4), None);
            assert_eq!(matching_bracket(t, 0, 5), Some(4));
            assert_eq!(matching_bracket(t, 4, 3), None);
            assert_eq!(matching_bracket(t, 4, 4), Some(0));
        });
    }

    #[test]
    fn last_line_skips_an_empty_last_line() {
        with("a\nb\n", |t| assert_eq!(last_line(t), 1));
        with("a\nb", |t| assert_eq!(last_line(t), 1));
        with("\n", |t| assert_eq!(last_line(t), 0));
        with("", |t| assert_eq!(last_line(t), 0));
    }
}
