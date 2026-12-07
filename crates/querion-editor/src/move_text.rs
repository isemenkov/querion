//! Moving the selected text: the lines of each range up and down,
//! reindented from the syntax tree, and a selection inside a line or the
//! indentation of lines left and right. Selections move with the text,
//! and a run of moves is one undo step.

use querion_core::grapheme::{
    next_grapheme_boundary, prev_grapheme_boundary, snap_to_grapheme_next, snap_to_grapheme_prev,
};
use querion_core::{Assoc, ChangeSet, Edit, Range, RopeSlice, Selection, Transaction};
use querion_syntax::LineIndent;

use crate::command::{Command, Context, Handler, Scope};
use crate::cursor;
use crate::document::Document;
use crate::error::EditorError;
use crate::indent::IndentUnit;
use crate::mode::Mode;

pub(crate) const BUILTIN: [Command; 4] = [
    Command {
        name: "move_text_up",
        doc: "Move the lines of each selection up, reindented.",
        run: Handler::Fallible(move_text_up),
        scope: Scope::Text,
    },
    Command {
        name: "move_text_down",
        doc: "Move the lines of each selection down, reindented.",
        run: Handler::Fallible(move_text_down),
        scope: Scope::Text,
    },
    Command {
        name: "move_text_left",
        doc: "Move each selection left inside its line; dedent the lines of a cursor or of selected lines.",
        run: Handler::Fallible(move_text_left),
        scope: Scope::Text,
    },
    Command {
        name: "move_text_right",
        doc: "Move each selection right inside its line; indent the lines of a cursor or of selected lines.",
        run: Handler::Fallible(move_text_right),
        scope: Scope::Text,
    },
];

fn move_text_up(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    vertical(ctx, false)
}

fn move_text_down(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    vertical(ctx, true)
}

fn move_text_left(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    horizontal(ctx, false)
}

fn move_text_right(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    horizontal(ctx, true)
}

/// Lines with text or a break: the empty line after a final break is not
/// one.
fn real_lines(text: RopeSlice<'_>) -> usize {
    let lines = text.len_lines();
    if lines > 1 && text.line(lines - 1).len_chars() == 0 {
        lines - 1
    } else {
        lines
    }
}

/// The first and last line `range` touches; a range ending right after a
/// line break does not touch the next line. `None` on the empty line
/// after a final break.
fn line_span(text: RopeSlice<'_>, range: Range, lines: usize) -> Option<(usize, usize)> {
    let first = cursor::line_of(text, range.from());
    let end_line = cursor::line_of(text, range.to());
    let last = if range.to() > range.from() && range.to() == cursor::line_start(text, end_line) {
        end_line - 1
    } else {
        end_line
    };
    (first < lines).then(|| (first, last.min(lines - 1)))
}

/// The start of the line after `line`, or the text end.
fn line_end(text: RopeSlice<'_>, line: usize) -> usize {
    if line + 1 < text.len_lines() {
        cursor::line_start(text, line + 1)
    } else {
        text.len_chars()
    }
}

fn is_blank(text: RopeSlice<'_>, line: usize) -> bool {
    let start = cursor::line_start(text, line);
    let end = cursor::line_content_end(text, line);
    text.slice(start..end)
        .chars()
        .all(|c| matches!(c, ' ' | '\t'))
}

fn leading_whitespace(text: RopeSlice<'_>, line: usize) -> usize {
    let start = cursor::line_start(text, line);
    let end = cursor::line_content_end(text, line);
    text.slice(start..end)
        .chars()
        .take_while(|&c| matches!(c, ' ' | '\t'))
        .count()
}

/// Display columns of leading whitespace.
fn width(whitespace: impl Iterator<Item = char>, tab: usize) -> usize {
    whitespace.fold(0, |col, c| {
        if c == '\t' {
            (col / tab + 1) * tab
        } else {
            col + 1
        }
    })
}

fn render(columns: usize, unit: IndentUnit, tab: usize) -> String {
    match unit {
        IndentUnit::Tab => "\t".repeat(columns / tab) + &" ".repeat(columns % tab),
        IndentUnit::Spaces(_) => " ".repeat(columns),
    }
}

const fn unit_width(unit: IndentUnit, tab: usize) -> usize {
    match unit {
        IndentUnit::Tab => tab,
        IndentUnit::Spaces(n) => n as usize,
    }
}

/// `mapped` from `old` on grapheme boundaries of the new text, which can
/// join a moved grapheme with a mark after it: a block cursor stays the
/// block at its place, also when the text under it went away, a gap stays
/// a gap and other ranges grow to whole graphemes. A range left over one
/// grapheme is a block cursor, placed as one: a moved empty last line can
/// leave only a line break of it.
fn kept(
    old_text: RopeSlice<'_>,
    new: RopeSlice<'_>,
    old: Range,
    mapped: Range,
    mode: Mode,
) -> Range {
    if old.is_empty() {
        return Range::point(snap_to_grapheme_prev(new, mapped.head));
    }
    let block = |pos: usize| {
        let block = cursor::place(new, pos, mode);
        if old.head < old.anchor {
            Range::new(block.to(), block.from())
        } else {
            block
        }
    };
    if next_grapheme_boundary(old_text, old.from()) >= old.to() || mapped.is_empty() {
        return block(mapped.from());
    }
    let grown = if mapped.anchor <= mapped.head {
        Range::new(
            snap_to_grapheme_prev(new, mapped.anchor),
            snap_to_grapheme_next(new, mapped.head),
        )
    } else {
        Range::new(
            snap_to_grapheme_next(new, mapped.anchor),
            snap_to_grapheme_prev(new, mapped.head),
        )
    };
    if next_grapheme_boundary(new, grown.from()) >= grown.to() {
        return block(grown.from());
    }
    grown
}

/// The text after `changes`.
fn changed(text: RopeSlice<'_>, changes: &ChangeSet) -> Result<querion_core::Rope, EditorError> {
    let mut rope = querion_core::Rope::from(text);
    changes.apply(&mut rope)?;
    Ok(rope)
}

/// A run of whole lines moving together.
struct Block {
    first: usize,
    last: usize,
    /// The free line it lands next to: below it moving down, above it
    /// moving up.
    passed: usize,
    /// The line it comes after at its new place.
    after: Option<usize>,
}

/// One line of a block as it is inserted: its offset in the old and the
/// new block text and the length of its leading whitespace in both.
struct Placed {
    old_start: usize,
    old_ws: usize,
    new_start: usize,
    new_ws: usize,
}

/// A block's text at its new place and how to find positions in it.
struct Moved {
    old_start: usize,
    old_len: usize,
    prefix: usize,
    body: usize,
    lines: Vec<Placed>,
    new_start: usize,
}

impl Moved {
    fn map(&self, pos: usize) -> usize {
        let off = pos.saturating_sub(self.old_start).min(self.old_len);
        let at = self.lines.partition_point(|line| line.old_start <= off) - 1;
        let line = &self.lines[at];
        let col = off - line.old_start;
        let col = if col >= line.old_ws {
            col - line.old_ws + line.new_ws
        } else {
            col.min(line.new_ws)
        };
        self.new_start + self.prefix + (line.new_start + col).min(self.body)
    }
}

fn vertical(ctx: &mut Context<'_>, down: bool) -> Result<(), EditorError> {
    ctx.check_writable()?;
    let text = ctx.text().slice(..);
    let lines = real_lines(text);
    let selection = ctx.selection().clone();
    let spans: Vec<_> = selection
        .iter()
        .map(|&range| line_span(text, range, lines))
        .collect();
    let mut sorted: Vec<(usize, usize)> = spans.iter().flatten().copied().collect();
    sorted.sort_unstable();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (first, last) in sorted {
        match runs.last_mut() {
            Some(run) if first <= run.1 + 1 => run.1 = run.1.max(last),
            _ => runs.push((first, last)),
        }
    }
    let (Some(&(top, _)), Some(&(_, bottom))) = (runs.first(), runs.last()) else {
        return Ok(());
    };
    let room = if down { lines - 1 - bottom } else { top };
    let count = ctx.count().min(room);
    if count == 0 {
        return Ok(());
    }
    let blocks = place_blocks(&runs, lines, count, down);
    let tab = ctx.tab_width().max(1);
    let doc = ctx.document();
    let mut edits = Vec::new();
    let mut moved = Vec::new();
    for block in &blocks {
        let (delete, at, inserted, placed) = build(doc, block, down, lines, tab);
        edits.push((delete, None));
        edits.push((at..at, Some((inserted, moved.len()))));
        moved.push(placed);
    }
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut shift: isize = 0;
    for (range, inserted) in &edits {
        if let Some((text, index)) = inserted {
            moved[*index].new_start = range.start.saturating_add_signed(shift);
            shift += text.chars().count().cast_signed();
        }
        shift -= (range.end - range.start).cast_signed();
    }
    let changes = ChangeSet::from_edits(
        text.len_chars(),
        edits.into_iter().map(|(range, inserted)| match inserted {
            Some((text, _)) => Edit::insert(range.start, text),
            None => Edit::delete(range.start, range.end),
        }),
    )?;
    let block_of = |span: (usize, usize)| {
        blocks
            .iter()
            .position(|block| block.first <= span.0 && span.1 <= block.last)
    };
    let mode = ctx.mode();
    let new = changed(text, &changes)?;
    let after = selection.transform(|range| {
        let at = line_span(text, range, lines).and_then(block_of);
        let mapped = match at {
            Some(at) => Range::new(moved[at].map(range.anchor), moved[at].map(range.head)),
            None => Range::new(
                changes.map_pos(range.anchor, Assoc::After),
                changes.map_pos(range.head, Assoc::After),
            ),
        };
        kept(text, new.slice(..), range, mapped, mode)
    });
    ctx.apply_joined(&Transaction::new(changes).with_selection(after))
}

/// The blocks of line runs moving `count` free lines, which every run
/// has room for.
fn place_blocks(runs: &[(usize, usize)], lines: usize, count: usize, down: bool) -> Vec<Block> {
    let free = |line: usize| {
        let at = runs.partition_point(|&(_, last)| last < line);
        runs.get(at).is_none_or(|&(first, _)| line < first)
    };
    let step = |from: usize, n: usize, down: bool| -> Option<usize> {
        let mut line = from;
        let mut left = n;
        while left > 0 {
            line = if down {
                Some(line + 1).filter(|&l| l < lines)?
            } else {
                line.checked_sub(1)?
            };
            if free(line) {
                left -= 1;
            }
        }
        Some(line)
    };
    runs.iter()
        .map(|&(first, last)| {
            let (passed, after) = if down {
                let passed = step(last, count, true).unwrap_or(last);
                (passed, Some(passed))
            } else {
                let passed = step(first, count, false).unwrap_or(first);
                (passed, step(passed, 1, false))
            };
            Block {
                first,
                last,
                passed,
                after,
            }
        })
        .collect()
}

/// A block's deletion, the point and text of its insertion and how
/// positions in it map. Swapping with or past the last line when it has
/// no break moves the break, so the text still ends without one.
fn build(
    doc: &Document,
    block: &Block,
    down: bool,
    lines: usize,
    tab: usize,
) -> (std::ops::Range<usize>, usize, String, Moved) {
    let text = doc.text().slice(..);
    let ending = doc.line_ending().as_str();
    let start = cursor::line_start(text, block.first);
    let end = line_end(text, block.last);
    let breakless = |line: usize| {
        line + 1 == lines && cursor::line_content_end(text, line) == line_end(text, line)
    };
    let (at, prefix, strip, suffix, delete) = if down {
        if breakless(block.passed) {
            let at = cursor::line_content_end(text, block.passed);
            (at, true, true, false, start..end)
        } else {
            (
                line_end(text, block.passed),
                false,
                false,
                false,
                start..end,
            )
        }
    } else {
        let at = cursor::line_start(text, block.passed);
        if breakless(block.last) {
            let from = cursor::line_content_end(text, block.first - 1);
            (at, false, false, true, from..end)
        } else {
            (at, false, false, false, start..end)
        }
    };
    let delta = reindent(doc, text, block, tab);
    let mut body = String::new();
    let mut placed = Vec::new();
    for line in block.first..=block.last {
        let line_start = cursor::line_start(text, line);
        let ws = leading_whitespace(text, line);
        let old_ws = text.slice(line_start..line_start + ws);
        let new_ws = if delta == 0 || is_blank(text, line) {
            old_ws.to_string()
        } else {
            let columns = width(old_ws.chars(), tab).saturating_add_signed(delta);
            render(columns, doc.indent_unit(), tab)
        };
        placed.push(Placed {
            old_start: line_start - start,
            old_ws: ws,
            new_start: body.chars().count(),
            new_ws: new_ws.chars().count(),
        });
        body.push_str(&new_ws);
        body.extend(text.slice(line_start + ws..line_end(text, line)).chars());
    }
    if strip {
        let cut = end - cursor::line_content_end(text, block.last);
        let keep = body.chars().count() - cut;
        body = body.chars().take(keep).collect();
    }
    let moved = Moved {
        old_start: start,
        old_len: end - start,
        prefix: if prefix { ending.chars().count() } else { 0 },
        body: body.chars().count(),
        lines: placed,
        new_start: 0,
    };
    let mut inserted = String::from(if prefix { ending } else { "" });
    inserted.push_str(&body);
    if suffix {
        inserted.push_str(ending);
    }
    (delete, at, inserted, moved)
}

/// Columns to add to every line of the block, from the indentation a line
/// opened where it lands gets, never taking a line below column 0; 0
/// without a tree or inside a string or comment.
fn reindent(doc: &Document, text: RopeSlice<'_>, block: &Block, tab: usize) -> isize {
    let Some(syntax) = doc.syntax() else {
        return 0;
    };
    let Some(head) = (block.first..=block.last).find(|&line| !is_blank(text, line)) else {
        return 0;
    };
    let byte = block.after.map_or(0, |line| {
        text.char_to_byte(cursor::line_content_end(text, line))
    });
    let Some(found) = querion_syntax::indent_for_line(syntax, doc.text(), byte) else {
        return 0;
    };
    let columns_of = |line: usize| {
        let start = cursor::line_start(text, line);
        width(
            text.slice(start..start + leading_whitespace(text, line))
                .chars(),
            tab,
        )
    };
    let target = match found {
        LineIndent::Top => 0,
        LineIndent::In {
            base_line,
            levels,
            closer,
        } => {
            let start = cursor::line_start(text, head) + leading_whitespace(text, head);
            let content = text.slice(start..cursor::line_content_end(text, head));
            let closes = closer.is_some_and(|closer| {
                content.len_chars() >= closer.chars().count()
                    && content.chars().zip(closer.chars()).all(|(a, b)| a == b)
            });
            let levels = usize::from(levels).saturating_sub(usize::from(closes));
            columns_of(base_line) + levels * unit_width(doc.indent_unit(), tab)
        }
    };
    let least = (block.first..=block.last)
        .filter(|&line| !is_blank(text, line))
        .map(columns_of)
        .min()
        .unwrap_or_default();
    let delta = target.cast_signed() - columns_of(head).cast_signed();
    delta.max(-least.cast_signed())
}

fn horizontal(ctx: &mut Context<'_>, right: bool) -> Result<(), EditorError> {
    ctx.check_writable()?;
    let text = ctx.text().slice(..);
    let selection = ctx.selection().clone();
    let lines_mode = selection.iter().any(|range| {
        next_grapheme_boundary(text, range.from()) >= range.to()
            || text
                .slice(range.from()..range.to())
                .chars()
                .any(|c| matches!(c, '\n' | '\r'))
    });
    if lines_mode {
        shift_lines(ctx, &selection, right)
    } else {
        move_inside_lines(ctx, &selection, right)
    }
}

/// Indents the non-blank lines of every range by `count` units, or takes
/// up to `count` units of leading whitespace off them.
fn shift_lines(
    ctx: &mut Context<'_>,
    selection: &Selection,
    right: bool,
) -> Result<(), EditorError> {
    let count = ctx.count();
    let tab = ctx.tab_width().max(1);
    let doc = ctx.document();
    let unit = doc.indent_unit();
    let text = doc.text().slice(..);
    let lines = real_lines(text);
    let mut touched: Vec<usize> = selection
        .iter()
        .filter_map(|&range| line_span(text, range, lines))
        .flat_map(|(first, last)| first..=last)
        .filter(|&line| !is_blank(text, line))
        .collect();
    touched.sort_unstable();
    touched.dedup();
    let edits: Vec<Edit> = touched
        .into_iter()
        .filter_map(|line| {
            let start = cursor::line_start(text, line);
            if right {
                return Some(Edit::insert(start, unit.as_str().repeat(count)));
            }
            let ws = leading_whitespace(text, line);
            let mut taken = 0;
            for _ in 0..count {
                if taken >= ws {
                    break;
                }
                if text.char(start + taken) == '\t' {
                    taken += 1;
                    continue;
                }
                let mut spaces = 0;
                while spaces < unit_width(unit, tab)
                    && start + taken < start + ws
                    && text.char(start + taken) == ' '
                {
                    taken += 1;
                    spaces += 1;
                }
            }
            (taken > 0).then(|| Edit::delete(start, start + taken))
        })
        .collect();
    if edits.is_empty() {
        return Ok(());
    }
    let changes = ChangeSet::from_edits(text.len_chars(), edits)?;
    let mode = ctx.mode();
    let new = changed(text, &changes)?;
    let at_line_start = |pos: usize| pos == cursor::line_start(text, cursor::line_of(text, pos));
    let after = selection.transform(|range| {
        let holds_break = range.to() > range.from()
            && text
                .slice(range.from()..range.to())
                .chars()
                .any(|c| matches!(c, '\n' | '\r'));
        let assoc = |pos: usize| {
            let edge =
                (pos == range.from() && holds_break) || (pos == range.to() && pos > range.from());
            if edge && at_line_start(pos) {
                Assoc::Before
            } else {
                Assoc::After
            }
        };
        let mapped = Range::new(
            changes.map_pos(range.anchor, assoc(range.anchor)),
            changes.map_pos(range.head, assoc(range.head)),
        );
        kept(text, new.slice(..), range, mapped, mode)
    });
    ctx.apply_joined(&Transaction::new(changes).with_selection(after))
}

/// Moves each run of touching ranges past up to `count` graphemes beside
/// it, not past the line start, the content end or another run.
fn move_inside_lines(
    ctx: &mut Context<'_>,
    selection: &Selection,
    right: bool,
) -> Result<(), EditorError> {
    let count = ctx.count();
    let text = ctx.text().slice(..);
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for range in selection {
        match runs.last_mut() {
            Some(run) if run.1 == range.from() => run.1 = range.to(),
            _ => runs.push((range.from(), range.to())),
        }
    }
    let mut edits = Vec::new();
    let mut shifts = Vec::with_capacity(runs.len());
    for (at, &(from, to)) in runs.iter().enumerate() {
        let line = cursor::line_of(text, from);
        if right {
            let limit = runs
                .get(at + 1)
                .map(|&(next, _)| next)
                .filter(|&next| cursor::line_of(text, next) == line)
                .unwrap_or_else(|| cursor::line_content_end(text, line));
            let mut end = to;
            for _ in 0..count {
                if end >= limit {
                    break;
                }
                end = next_grapheme_boundary(text, end);
            }
            let end = end.min(limit).max(to);
            if end > to {
                edits.push(Edit::insert(from, text.slice(to..end).to_string()));
                edits.push(Edit::delete(to, end));
            }
            shifts.push((from, to, (end - to).cast_signed()));
        } else {
            let limit = at
                .checked_sub(1)
                .map(|before| runs[before].1)
                .filter(|&prev| cursor::line_of(text, prev) == line)
                .unwrap_or_else(|| cursor::line_start(text, line));
            let mut start = from;
            for _ in 0..count {
                if start <= limit {
                    break;
                }
                start = prev_grapheme_boundary(text, start);
            }
            let start = start.max(limit).min(from);
            if start < from {
                edits.push(Edit::delete(start, from));
                edits.push(Edit::insert(to, text.slice(start..from).to_string()));
            }
            shifts.push((from, to, -(from - start).cast_signed()));
        }
    }
    if edits.is_empty() {
        return Ok(());
    }
    let changes = ChangeSet::from_edits(text.len_chars(), edits)?;
    let mode = ctx.mode();
    let new = changed(text, &changes)?;
    let after = selection.transform(|range| {
        let shift = shifts
            .iter()
            .find(|&&(from, to, _)| from <= range.from() && range.to() <= to)
            .map_or(0, |&(_, _, shift)| shift);
        let mapped = Range::new(
            range.anchor.saturating_add_signed(shift),
            range.head.saturating_add_signed(shift),
        );
        kept(text, new.slice(..), range, mapped, mode)
    });
    ctx.apply_joined(&Transaction::new(changes).with_selection(after))
}
