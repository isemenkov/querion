use glyph_core::grapheme::{
    next_grapheme_boundary, prev_grapheme_boundary, snap_to_grapheme_next, snap_to_grapheme_prev,
};
use glyph_core::{
    Assoc, ChangeError, ChangeSet, Direction, Edit, Range, RopeSlice, Selection, Transaction,
};

use crate::command::{Command, Context};
use crate::cursor;
use crate::error::EditorError;
use crate::mode::Mode;
use crate::request::Request;

const BUILTIN: [Command; 17] = [
    Command {
        name: "move_char_left",
        doc: "Move each cursor one grapheme left within its line.",
        run: move_char_left,
    },
    Command {
        name: "move_char_right",
        doc: "Move each cursor one grapheme right within its line.",
        run: move_char_right,
    },
    Command {
        name: "move_line_down",
        doc: "Move each cursor one line down.",
        run: move_line_down,
    },
    Command {
        name: "move_line_up",
        doc: "Move each cursor one line up.",
        run: move_line_up,
    },
    Command {
        name: "goto_line_start",
        doc: "Move each cursor to the start of its line.",
        run: goto_line_start,
    },
    Command {
        name: "goto_line_end",
        doc: "Move each cursor to the end of its line's content.",
        run: goto_line_end,
    },
    Command {
        name: "insert_mode",
        doc: "Insert before each selection.",
        run: insert_mode,
    },
    Command {
        name: "append_mode",
        doc: "Insert after each selection.",
        run: append_mode,
    },
    Command {
        name: "open_below",
        doc: "Open a new line below each cursor and insert there.",
        run: open_below,
    },
    Command {
        name: "normal_mode",
        doc: "Return to normal mode.",
        run: normal_mode,
    },
    Command {
        name: "delete_selection",
        doc: "Delete each selection.",
        run: delete_selection,
    },
    Command {
        name: "delete_char_backward",
        doc: "Delete the grapheme before each cursor.",
        run: delete_char_backward,
    },
    Command {
        name: "delete_char_forward",
        doc: "Delete the grapheme after each cursor.",
        run: delete_char_forward,
    },
    Command {
        name: "insert_newline",
        doc: "Insert a line break at each cursor.",
        run: insert_newline,
    },
    Command {
        name: "undo",
        doc: "Undo the last change.",
        run: undo,
    },
    Command {
        name: "redo",
        doc: "Redo the last undone change.",
        run: redo,
    },
    Command {
        name: "write",
        doc: "Save the document to its file.",
        run: write,
    },
];

pub fn builtin() -> impl Iterator<Item = Command> {
    BUILTIN.into_iter()
}

/// One edit at the cursor position of every range, at most one per
/// position; each range becomes a gap after its edit.
pub(crate) fn cursor_transaction(
    text: RopeSlice<'_>,
    selection: &Selection,
    edit: impl Fn(RopeSlice<'_>, usize) -> Edit,
) -> Result<Transaction, ChangeError> {
    let mut positions: Vec<usize> = selection
        .iter()
        .map(|&range| cursor::cursor_position(text, range))
        .collect();
    positions.sort_unstable();
    positions.dedup();
    let changes = ChangeSet::from_edits(
        text.len_chars(),
        positions.into_iter().map(|pos| edit(text, pos)),
    )?;
    let after = selection.transform(|range| {
        Range::point(changes.map_pos(cursor::cursor_position(text, range), Assoc::After))
    });
    Ok(Transaction::new(changes).with_selection(after))
}

/// The cursors after an edit made as cursors of `mode`: blocks in normal
/// mode, gaps moved by `snap` off a grapheme the edit joined in insert
/// mode. `None` when the selection is that already.
pub(crate) fn settle(
    text: RopeSlice<'_>,
    selection: &Selection,
    mode: Mode,
    snap: fn(RopeSlice<'_>, usize) -> usize,
) -> Option<Selection> {
    let settled = match mode {
        Mode::Normal => cursor::normalize(text, selection, mode),
        Mode::Insert => selection
            .transform(|range| Range::point(snap(text, cursor::cursor_position(text, range)))),
    };
    (settled != *selection).then_some(settled)
}

fn motion(
    ctx: &mut Context<'_>,
    to: impl Fn(RopeSlice<'_>, usize, usize, Mode) -> usize,
) -> Result<(), EditorError> {
    let (mode, count) = (ctx.mode(), ctx.count());
    let text = ctx.text().slice(..);
    let selection = ctx.selection().transform(|range| {
        let pos = to(text, cursor::cursor_position(text, range), count, mode);
        cursor::place(text, pos, mode)
    });
    ctx.set_selection(selection)
}

fn move_char_left(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    motion(ctx, cursor::char_left)
}

fn move_char_right(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    motion(ctx, cursor::char_right)
}

fn move_line_down(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    motion(ctx, |text, pos, n, mode| {
        cursor::motion_lines(text, pos, n, Direction::Forward, mode)
    })
}

fn move_line_up(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    motion(ctx, |text, pos, n, mode| {
        cursor::motion_lines(text, pos, n, Direction::Backward, mode)
    })
}

fn goto_line_start(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    motion(ctx, |text, pos, _, _| {
        cursor::line_start(text, cursor::line_of(text, pos))
    })
}

fn goto_line_end(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    motion(ctx, |text, pos, _, mode| {
        cursor::line_last(text, cursor::line_of(text, pos), mode)
    })
}

fn insert_mode(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let selection = ctx
        .selection()
        .transform(|range| Range::point(range.from()));
    ctx.set_mode(Mode::Insert);
    ctx.set_selection(selection)
}

fn append_mode(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let text = ctx.text().slice(..);
    let selection = ctx
        .selection()
        .transform(|range| Range::point(cursor::append_gap(text, range)));
    ctx.set_mode(Mode::Insert);
    ctx.set_selection(selection)
}

fn open_below(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.check_writable()?;
    let ending = ctx.document().line_ending().as_str();
    let text = ctx.text().slice(..);
    let content_end = |range: Range| {
        let pos = cursor::cursor_position(text, range);
        cursor::line_content_end(text, cursor::line_of(text, pos))
    };
    let mut ends: Vec<usize> = ctx.selection().iter().map(|&r| content_end(r)).collect();
    ends.sort_unstable();
    ends.dedup();
    let changes = ChangeSet::from_edits(
        text.len_chars(),
        ends.into_iter().map(|end| Edit::insert(end, ending)),
    )?;
    let selection = ctx
        .selection()
        .transform(|range| Range::point(changes.map_pos(content_end(range), Assoc::After)));
    let tx = Transaction::new(changes).with_selection(selection);
    ctx.set_mode(Mode::Insert);
    ctx.apply(&tx)
}

fn normal_mode(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.set_mode(Mode::Normal);
    settle_cursors(ctx, snap_to_grapheme_prev)
}

fn delete_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let tx = Transaction::change_by_selection(ctx.text().len_chars(), ctx.selection(), |r| {
        Edit::delete(r.from(), r.to())
    })?;
    ctx.apply(&tx)?;
    settle_cursors(ctx, snap_to_grapheme_prev)
}

fn delete_char_backward(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    edit_cursors(
        ctx,
        |text, pos| Edit::delete(prev_grapheme_boundary(text, pos), pos),
        snap_to_grapheme_prev,
    )
}

fn delete_char_forward(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    edit_cursors(
        ctx,
        |text, pos| Edit::delete(pos, next_grapheme_boundary(text, pos)),
        snap_to_grapheme_prev,
    )
}

fn insert_newline(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let ending = ctx.document().line_ending().as_str();
    edit_cursors(
        ctx,
        |_, pos| Edit::insert(pos, ending),
        snap_to_grapheme_next,
    )
}

fn undo(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    for _ in 0..ctx.count() {
        if !ctx.undo()? {
            break;
        }
    }
    settle_cursors(ctx, snap_to_grapheme_prev)
}

fn redo(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    for _ in 0..ctx.count() {
        if !ctx.redo()? {
            break;
        }
    }
    settle_cursors(ctx, snap_to_grapheme_prev)
}

fn write(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let document = ctx.document();
    if let Some(why) = document.read_only() {
        return Err(EditorError::ReadOnly(why));
    }
    let path = document.path().ok_or(EditorError::NoPath)?.to_path_buf();
    ctx.seal();
    let request = Request::Save {
        document: ctx.view().document(),
        version: ctx.document().version(),
        revision: ctx.document().history().current(),
        path,
        text: ctx.text().clone(),
    };
    ctx.request(request);
    Ok(())
}

fn edit_cursors(
    ctx: &mut Context<'_>,
    edit: impl Fn(RopeSlice<'_>, usize) -> Edit,
    snap: fn(RopeSlice<'_>, usize) -> usize,
) -> Result<(), EditorError> {
    let tx = cursor_transaction(ctx.text().slice(..), ctx.selection(), edit)?;
    ctx.apply(&tx)?;
    settle_cursors(ctx, snap)
}

fn settle_cursors(
    ctx: &mut Context<'_>,
    snap: fn(RopeSlice<'_>, usize) -> usize,
) -> Result<(), EditorError> {
    let settled = settle(ctx.text().slice(..), ctx.selection(), ctx.mode(), snap);
    match settled {
        Some(selection) => ctx.set_selection(selection),
        None => Ok(()),
    }
}
