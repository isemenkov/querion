use std::ops::RangeInclusive;
use std::path::Path;

use querion_core::grapheme::{
    next_grapheme_boundary, prev_grapheme_boundary, snap_to_grapheme_next, snap_to_grapheme_prev,
};
use querion_core::{
    Assoc, ChangeError, ChangeSet, Direction, Edit, Range, Rope, RopeSlice, Selection, Transaction,
};

use crate::command::{Command, Context, Scope};
use crate::cursor;
use crate::diagnostic;
use crate::document::{LineEnding, fits_whole_file};
use crate::editor::{Editor, PasteInto};
use crate::error::EditorError;
use crate::format;
use crate::indent;
use crate::input::INSERT_REGISTER_COMMAND;
use crate::jump;
use crate::layout::{Axis, Direction as ViewDirection};
use crate::mode::Mode;
use crate::motion;
use crate::mouse::Wanted;
use crate::navigate;
use crate::object;
use crate::pairs;
use crate::popup;
use crate::prompt::{Prompt, PromptKind};
use crate::register::{CLIPBOARD, DEFAULT_REGISTER, SelectionTarget, is_register};
use crate::request::Request;
use crate::rows::{Top, ViewRows};
use crate::search;
use crate::select;
use crate::surround;
use crate::workspace_edit;

/// Where a paste goes relative to each range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    After,
    Before,
    /// At the cursor, which then sits after the text, as typing does.
    Cursor,
    /// In place of each range.
    Replace,
}

const BUILTIN: [Command; 60] = [
    Command {
        name: "move_char_left",
        doc: "Move each cursor one grapheme left within its line.",
        run: move_char_left,
        scope: Scope::Text,
    },
    Command {
        name: "move_char_right",
        doc: "Move each cursor one grapheme right within its line.",
        run: move_char_right,
        scope: Scope::Text,
    },
    Command {
        name: "move_line_down",
        doc: "Move each cursor one line down.",
        run: move_line_down,
        scope: Scope::Text,
    },
    Command {
        name: "move_line_up",
        doc: "Move each cursor one line up.",
        run: move_line_up,
        scope: Scope::Text,
    },
    Command {
        name: "goto_line_start",
        doc: "Move each cursor to the start of its line.",
        run: goto_line_start,
        scope: Scope::Text,
    },
    Command {
        name: "goto_line_end",
        doc: "Move each cursor to the end of its line's content.",
        run: goto_line_end,
        scope: Scope::Text,
    },
    Command {
        name: "insert_mode",
        doc: "Insert before each selection.",
        run: insert_mode,
        scope: Scope::Text,
    },
    Command {
        name: "append_mode",
        doc: "Insert after each selection.",
        run: append_mode,
        scope: Scope::Text,
    },
    Command {
        name: "open_below",
        doc: "Open an indented line below each cursor and insert there.",
        run: open_below,
        scope: Scope::Text,
    },
    Command {
        name: "normal_mode",
        doc: "Return to normal mode.",
        run: normal_mode,
        scope: Scope::Text,
    },
    Command {
        name: "select_mode",
        doc: "Enter select mode, where motions extend each selection.",
        run: select_mode,
        scope: Scope::Text,
    },
    Command {
        name: "delete_selection",
        doc: "Delete each selection.",
        run: delete_selection,
        scope: Scope::Text,
    },
    Command {
        name: "delete_selection_noyank",
        doc: "Delete each selection without yanking it.",
        run: delete_selection_noyank,
        scope: Scope::Text,
    },
    Command {
        name: "change_selection",
        doc: "Delete each selection and insert in its place.",
        run: change_selection,
        scope: Scope::Text,
    },
    Command {
        name: "change_selection_noyank",
        doc: "Delete each selection without yanking it and insert in its place.",
        run: change_selection_noyank,
        scope: Scope::Text,
    },
    Command {
        name: "extend_line_below",
        doc: "Select each cursor's whole line; again, extend by a line. Normal mode only.",
        run: extend_line_below,
        scope: Scope::Text,
    },
    Command {
        name: "select_all",
        doc: "Select the whole text. Normal mode only.",
        run: select_all,
        scope: Scope::Text,
    },
    Command {
        name: "yank",
        doc: "Copy each selection into the register.",
        run: yank,
        scope: Scope::Text,
    },
    Command {
        name: "paste_after",
        doc: "Paste the register after each selection.",
        run: paste_after,
        scope: Scope::Text,
    },
    Command {
        name: "paste_before",
        doc: "Paste the register before each selection.",
        run: paste_before,
        scope: Scope::Text,
    },
    Command {
        name: "yank_to_clipboard",
        doc: "Copy each selection to the system clipboard.",
        run: yank_to_clipboard,
        scope: Scope::Text,
    },
    Command {
        name: "replace_with_yanked",
        doc: "Replace each selection with the register.",
        run: replace_with_yanked,
        scope: Scope::Text,
    },
    Command {
        name: "paste_clipboard_after",
        doc: "Paste the system clipboard after each selection.",
        run: paste_clipboard_after,
        scope: Scope::Text,
    },
    Command {
        name: "paste_clipboard_before",
        doc: "Paste the system clipboard before each selection.",
        run: paste_clipboard_before,
        scope: Scope::Text,
    },
    Command {
        name: INSERT_REGISTER_COMMAND,
        doc: "Insert the register at each cursor.",
        run: insert_register,
        scope: Scope::Text,
    },
    Command {
        name: "delete_char_backward",
        doc: "Delete the grapheme before each cursor.",
        run: delete_char_backward,
        scope: Scope::Text,
    },
    Command {
        name: "delete_char_forward",
        doc: "Delete the grapheme after each cursor.",
        run: delete_char_forward,
        scope: Scope::Text,
    },
    Command {
        name: "insert_newline",
        doc: "Insert a line break at each cursor and indent the new line.",
        run: insert_newline,
        scope: Scope::Text,
    },
    Command {
        name: "insert_tab",
        doc: "Insert one indentation step at each cursor: a tab, or spaces to the next indent stop.",
        run: indent::insert_tab,
        scope: Scope::Text,
    },
    Command {
        name: "undo",
        doc: "Undo the last change.",
        run: undo,
        scope: Scope::Text,
    },
    Command {
        name: "redo",
        doc: "Redo the last undone change.",
        run: redo,
        scope: Scope::Text,
    },
    Command {
        name: "write",
        doc: "Save the document to its file.",
        run: write,
        scope: Scope::Global,
    },
    Command {
        name: "command_mode",
        doc: "Read a command in the minibuffer.",
        run: command_mode,
        scope: Scope::Global,
    },
    Command {
        name: "file_picker",
        doc: "Pick a file under the project root to open.",
        run: file_picker,
        scope: Scope::Global,
    },
    Command {
        name: "buffer_picker",
        doc: "Pick an open document to show.",
        run: buffer_picker,
        scope: Scope::Global,
    },
    Command {
        name: "project_picker",
        doc: "Open a recent project in a new Querion.",
        run: project_picker,
        scope: Scope::Global,
    },
    Command {
        name: "picker_resume",
        doc: "Open the last closed picker again with its query, selection and marks.",
        run: picker_resume,
        scope: Scope::Global,
    },
    Command {
        name: "file_explorer_in_current_buffer_directory",
        doc: "Browse the focused document's directory in the file explorer.",
        run: file_explorer_in_current_buffer_directory,
        scope: Scope::Global,
    },
    Command {
        name: "file_explorer",
        doc: "Browse the project in the file explorer, where it was left last.",
        run: file_explorer,
        scope: Scope::Global,
    },
    Command {
        name: "dashboard",
        doc: "Show the start dashboard over the panes.",
        run: dashboard,
        scope: Scope::Global,
    },
    Command {
        name: "buffer_next",
        doc: "Show the next tab's document, or count tabs on.",
        run: buffer_next,
        scope: Scope::Global,
    },
    Command {
        name: "buffer_previous",
        doc: "Show the previous tab's document, or count tabs back.",
        run: buffer_previous,
        scope: Scope::Global,
    },
    Command {
        name: "buffer_close",
        doc: "Close the document; its views show another one.",
        run: buffer_close,
        scope: Scope::Text,
    },
    Command {
        name: "copy_location",
        doc: "Copy where each selection is as path:line or path:start-end, the path relative to the repository root.",
        run: copy_location,
        scope: Scope::Text,
    },
    Command {
        name: "command_palette",
        doc: "Open the command palette.",
        run: command_palette,
        scope: Scope::Global,
    },
    Command {
        name: "vsplit",
        doc: "Split the view, the new one to the right.",
        run: vsplit,
        scope: Scope::Global,
    },
    Command {
        name: "hsplit",
        doc: "Split the view, the new one below.",
        run: hsplit,
        scope: Scope::Global,
    },
    Command {
        name: "wclose",
        doc: "Close the view; the last one stays.",
        run: wclose,
        scope: Scope::Global,
    },
    Command {
        name: "wonly",
        doc: "Close every other view.",
        run: wonly,
        scope: Scope::Global,
    },
    Command {
        name: "new_window",
        doc: "Open another window on this project, showing the same documents.",
        run: new_window,
        scope: Scope::Global,
    },
    Command {
        name: "rotate_view",
        doc: "Focus the next view.",
        run: rotate_view,
        scope: Scope::Global,
    },
    Command {
        name: "jump_view_left",
        doc: "Focus the view to the left.",
        run: jump_view_left,
        scope: Scope::Global,
    },
    Command {
        name: "jump_view_down",
        doc: "Focus the view below.",
        run: jump_view_down,
        scope: Scope::Global,
    },
    Command {
        name: "jump_view_up",
        doc: "Focus the view above.",
        run: jump_view_up,
        scope: Scope::Global,
    },
    Command {
        name: "jump_view_right",
        doc: "Focus the view to the right.",
        run: jump_view_right,
        scope: Scope::Global,
    },
    Command {
        name: "toggle_soft_wrap",
        doc: "Wrap lines wider than the view, or stop wrapping them.",
        run: toggle_soft_wrap,
        scope: Scope::Global,
    },
    Command {
        name: "toggle_code_blocks",
        doc: "Tint blocks of code by depth, or stop tinting them.",
        run: toggle_code_blocks,
        scope: Scope::Global,
    },
    Command {
        name: "ssh_connect",
        doc: "Start a Querion whose files are on an ssh host: ssh://[user@]host[:port]/path.",
        run: ssh_connect,
        scope: Scope::Global,
    },
    Command {
        name: "ssh_reconnect",
        doc: "Connect this Querion to its ssh host again after the connection was lost.",
        run: ssh_reconnect,
        scope: Scope::Global,
    },
    Command {
        name: "hex_toggle",
        doc: "Read the file again as its hex dump, or from the dump back as text.",
        run: hex_toggle,
        scope: Scope::Text,
    },
];

pub fn builtin() -> impl Iterator<Item = Command> {
    BUILTIN
        .into_iter()
        .chain(select::BUILTIN)
        .chain(motion::BUILTIN)
        .chain(crate::move_text::BUILTIN)
        .chain(search::BUILTIN)
        .chain(object::BUILTIN)
        .chain(surround::BUILTIN)
        .chain(diagnostic::BUILTIN)
        .chain(crate::inline_diagnostics::BUILTIN)
        .chain(crate::colors::BUILTIN)
        .chain(jump::BUILTIN)
        .chain(crate::label::BUILTIN)
        .chain(popup::BUILTIN)
        .chain(crate::snippet::BUILTIN)
        .chain(navigate::BUILTIN)
        .chain(workspace_edit::BUILTIN)
        .chain(format::BUILTIN)
        .chain(crate::panels::BUILTIN)
        .chain(crate::database_tree::BUILTIN)
        .chain(crate::git_log::BUILTIN)
        .chain(crate::git_commit_files::BUILTIN)
        .chain(crate::git_reword::BUILTIN)
        .chain(crate::git_diff::BUILTIN)
        .chain(crate::git_status::BUILTIN)
        .chain(crate::git_commit::BUILTIN)
        .chain(crate::git_sync::BUILTIN)
        .chain(crate::git_branch::BUILTIN)
        .chain(crate::git_conflict::BUILTIN)
        .chain(crate::symbols::BUILTIN)
        .chain(crate::grep::BUILTIN)
        .chain(crate::server_messages::BUILTIN)
        .chain(crate::database::BUILTIN)
        .chain(crate::database_console::BUILTIN)
        .chain(crate::database_export::BUILTIN)
        .chain(crate::database_grid::BUILTIN)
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
/// mode. Select mode keeps each range with its ends snapped out to
/// grapheme boundaries, an empty one made the block at its position.
/// `None` when the selection is that already.
pub(crate) fn settle(
    text: RopeSlice<'_>,
    selection: &Selection,
    mode: Mode,
    snap: fn(RopeSlice<'_>, usize) -> usize,
) -> Option<Selection> {
    let settled = match mode {
        Mode::Normal => cursor::normalize(text, selection, mode),
        Mode::Select => selection.transform(|range| snap_out(text, range, mode)),
        Mode::Insert => selection
            .transform(|range| Range::point(snap(text, cursor::cursor_position(text, range)))),
    };
    (settled != *selection).then_some(settled)
}

/// `range` with `from` snapped back and `to` forward to grapheme
/// boundaries, keeping its direction; an empty range becomes the cursor
/// of `mode` at its position.
pub(crate) fn snap_out(text: RopeSlice<'_>, range: Range, mode: Mode) -> Range {
    if range.is_empty() {
        return cursor::place(text, range.head, mode);
    }
    let from = snap_to_grapheme_prev(text, range.from());
    let to = snap_to_grapheme_next(text, range.to());
    match range.direction() {
        Direction::Forward => Range::new(from, to),
        Direction::Backward => Range::new(to, from),
    }
}

/// `range`, or the cursor of `mode` at its start when it is at most one
/// grapheme, so a lone line break becomes a valid block.
pub(crate) fn fit(text: RopeSlice<'_>, range: Range, mode: Mode) -> Range {
    if range.is_empty() || next_grapheme_boundary(text, range.from()) >= range.to() {
        cursor::place(text, range.from(), mode)
    } else {
        range
    }
}

/// Moves each cursor to `to` of its cursor position; in select mode each
/// range extends to it instead.
pub(crate) fn motion(
    ctx: &mut Context<'_>,
    to: impl Fn(RopeSlice<'_>, usize, usize, Mode) -> usize,
) -> Result<(), EditorError> {
    let (mode, count) = (ctx.mode(), ctx.count());
    let text = ctx.text().slice(..);
    let selection = ctx.selection().transform(|range| {
        let pos = to(text, cursor::cursor_position(text, range), count, mode);
        match mode {
            Mode::Select => cursor::extend(text, range, cursor::clamp(text, pos, mode)),
            Mode::Normal | Mode::Insert => cursor::place(text, pos, mode),
        }
    });
    ctx.set_selection(selection)
}

/// Makes each range the span `to` gives for it, as a motion that selects
/// what it moved over: normal mode takes the span, a span of at most one
/// grapheme becoming the block there; select mode extends each range to
/// the span's cursor; insert mode puts the gap there. A range `to`
/// returns unchanged stays as it is.
pub(crate) fn span_motion(
    ctx: &mut Context<'_>,
    to: impl Fn(RopeSlice<'_>, Range) -> Range,
) -> Result<(), EditorError> {
    let mode = ctx.mode();
    let text = ctx.text().slice(..);
    let selection = ctx.selection().transform(|range| {
        let span = to(text, range);
        if span == range {
            return range;
        }
        match mode {
            Mode::Normal if next_grapheme_boundary(text, span.from()) < span.to() => span,
            Mode::Normal => cursor::place(text, span.from(), mode),
            Mode::Select => cursor::extend(text, range, cursor::cursor_position(text, span)),
            Mode::Insert => cursor::place(text, cursor::cursor_position(text, span), mode),
        }
    });
    ctx.set_selection(selection)
}

/// Moves each cursor `count` lines down (`Forward`) or up to the grapheme
/// column it wants: the one it had before the first of a run of vertical
/// motions, kept while the selection stays the one the last of them left.
fn vertical_motion(ctx: &mut Context<'_>, direction: Direction) -> Result<(), EditorError> {
    if let Some((selection, sticky)) = ctx
        .wrapped_layout()
        .map(|layout| row_motion(ctx, &layout, direction))
    {
        ctx.set_selection(selection)?;
        ctx.set_sticky_x(sticky);
        return Ok(());
    }
    let (mode, count) = (ctx.mode(), ctx.count());
    let text = ctx.text().slice(..);
    let columns: Vec<usize> = ctx.view().sticky_columns().map_or_else(
        || {
            ctx.selection()
                .iter()
                .map(|&range| {
                    let pos = cursor::cursor_position(text, range);
                    cursor::grapheme_column(text, cursor::clamp(text, pos, mode))
                })
                .collect()
        },
        <[usize]>::to_vec,
    );
    let mut wanted = columns.iter();
    let mut moved = Vec::with_capacity(columns.len());
    let selection = ctx.selection().transform(|range| {
        let column = wanted.next().copied().unwrap_or_default();
        let from = cursor::cursor_position(text, range);
        let pos = cursor::lines_to_column(text, from, count, direction, column, mode);
        let to = match mode {
            Mode::Select => cursor::extend(text, range, cursor::clamp(text, pos, mode)),
            Mode::Normal | Mode::Insert => cursor::place(text, pos, mode),
        };
        moved.push(to);
        to
    });
    let mut order: Vec<usize> = (0..moved.len()).collect();
    order.sort_by_key(|&idx| (moved[idx].from(), moved[idx].to()));
    let kept = selection.len() == moved.len()
        && order
            .iter()
            .zip(selection.iter())
            .all(|(&idx, range)| moved[idx] == *range);
    let sticky = kept.then(|| {
        let columns = order.iter().map(|&idx| columns[idx]).collect();
        (selection.clone(), columns)
    });
    ctx.set_selection(selection)?;
    ctx.set_sticky(sticky);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn toggle_soft_wrap(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    let on = !editor.soft_wrap();
    editor.set_soft_wrap(on);
    editor.set_message(if on { "soft wrap on" } else { "soft wrap off" });
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn ssh_connect(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().ssh_connect_prompt();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn ssh_reconnect(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().ssh_reconnect();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn hex_toggle(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().hex_toggle();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn toggle_code_blocks(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    let on = !editor.code_blocks_on();
    editor.set_code_blocks(on);
    editor.set_message(if on {
        "code blocks on"
    } else {
        "code blocks off"
    });
    Ok(())
}

/// The selection a vertical motion leaves over wrapped rows: each cursor
/// `count` rows on at the x it wants on its row, and that x per range
/// while the ranges stay apart and in order.
fn row_motion(
    ctx: &Context<'_>,
    layout: &ViewRows<'_>,
    direction: Direction,
) -> (Selection, Option<(Selection, Vec<f32>)>) {
    let (mode, count) = (ctx.mode(), ctx.count());
    let text = ctx.text().slice(..);
    let xs: Vec<f32> = ctx.view().sticky_xs().map_or_else(
        || {
            ctx.selection()
                .iter()
                .map(|&range| {
                    let pos = cursor::clamp(text, cursor::cursor_position(text, range), mode);
                    layout.x_of(pos).unwrap_or_default()
                })
                .collect()
        },
        <[f32]>::to_vec,
    );
    let mut wanted = xs.iter();
    let mut moved = Vec::with_capacity(xs.len());
    let selection = ctx.selection().transform(|range| {
        let x = wanted.next().copied().unwrap_or_default();
        let from = cursor::clamp(text, cursor::cursor_position(text, range), mode);
        let line = text.char_to_line(from);
        let part = layout.part_of(line, from - text.line_to_char(line));
        let down = direction == Direction::Forward;
        let (line, part) = layout.text_rows_from((line, part), count, down);
        let pos = layout.pos_at_x(line, part, x).unwrap_or(from);
        let to = match mode {
            Mode::Select => cursor::extend(text, range, cursor::clamp(text, pos, mode)),
            Mode::Normal | Mode::Insert => cursor::place(text, pos, mode),
        };
        moved.push(to);
        to
    });
    let mut order: Vec<usize> = (0..moved.len()).collect();
    order.sort_by_key(|&idx| (moved[idx].from(), moved[idx].to()));
    let kept = selection.len() == moved.len()
        && order
            .iter()
            .zip(selection.iter())
            .all(|(&idx, range)| moved[idx] == *range);
    let sticky = kept.then(|| {
        let xs = order.iter().map(|&idx| xs[idx]).collect();
        (selection.clone(), xs)
    });
    (selection, sticky)
}

/// The text row nearest `row`: at or below it when `down`, else at or
/// above it, the other way when there is none.
pub(crate) fn text_row_near(layout: &ViewRows<'_>, row: Top, down: bool) -> Option<Top> {
    let (first, last) = (layout.first(), layout.last());
    if down {
        layout
            .text_row_from(row, last)
            .or_else(|| layout.text_row_until(row, first))
    } else {
        layout
            .text_row_until(row, first)
            .or_else(|| layout.text_row_from(row, last))
    }
}

/// The selection moving each cursor by screen rows leaves: range `index`
/// from its row to the text row nearest `to(index, row)`, below it when
/// `down`, at the column or x the range wants; with what each range wants
/// while the ranges stay apart and in order.
pub(crate) fn screen_row_motion(
    ctx: &Context<'_>,
    layout: &ViewRows<'_>,
    down: bool,
    to: impl Fn(usize, Top) -> Top,
) -> (Selection, Option<(Selection, Wanted)>) {
    let mode = ctx.mode();
    let text = ctx.text().slice(..);
    let wanted = Wanted::of(ctx.view(), layout, mode);
    let mut index = 0;
    let mut moved = Vec::with_capacity(ctx.selection().len());
    let selection = ctx.selection().transform(|range| {
        let from = cursor::clamp(text, cursor::cursor_position(text, range), mode);
        let target = to(index, layout.row_of_pos(from));
        let pos = text_row_near(layout, target, down)
            .map_or(from, |row| wanted.pos_on(layout, row, index, from, mode));
        index += 1;
        let to = match mode {
            Mode::Select => cursor::extend(text, range, cursor::clamp(text, pos, mode)),
            Mode::Normal | Mode::Insert => cursor::place(text, pos, mode),
        };
        moved.push(to);
        to
    });
    let mut order: Vec<usize> = (0..moved.len()).collect();
    order.sort_by_key(|&idx| (moved[idx].from(), moved[idx].to()));
    let kept = selection.len() == moved.len()
        && order
            .iter()
            .zip(selection.iter())
            .all(|(&idx, range)| moved[idx] == *range);
    let sticky = kept.then(|| (selection.clone(), wanted.reordered(&order)));
    (selection, sticky)
}

/// Back to normal mode before an action in select mode, keeping the
/// ranges; a command that does not set the selection afterwards fits it
/// with `fit_selection`.
pub(crate) fn leave_select(ctx: &mut Context<'_>) {
    if ctx.mode() == Mode::Select {
        ctx.set_mode(Mode::Normal);
    }
}

/// In normal mode, every range of at most one grapheme made the block at
/// its start, so a range select mode left on the line break of a line
/// with content moves to its last content grapheme.
pub(crate) fn fit_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() != Mode::Normal {
        return Ok(());
    }
    match fitted(ctx.text().slice(..), ctx.selection()) {
        Some(selection) => ctx.set_selection(selection),
        None => Ok(()),
    }
}

/// `selection` with every range put through `fit` for normal mode, a
/// range whose span it keeps left as it is; `None` when nothing changes.
pub(crate) fn fitted(text: RopeSlice<'_>, selection: &Selection) -> Option<Selection> {
    let fitted = selection.transform(|range| {
        let fit = fit(text, range, Mode::Normal);
        if (fit.from(), fit.to()) == (range.from(), range.to()) {
            range
        } else {
            fit
        }
    });
    (fitted != *selection).then_some(fitted)
}

fn move_char_left(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    motion(ctx, cursor::char_left)
}

fn move_char_right(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    motion(ctx, cursor::char_right)
}

fn move_line_down(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    vertical_motion(ctx, Direction::Forward)
}

fn move_line_up(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    vertical_motion(ctx, Direction::Backward)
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
    let text = ctx.text().slice(..);
    let positions: Vec<usize> = ctx
        .selection()
        .iter()
        .map(|&range| {
            let pos = cursor::cursor_position(text, range);
            cursor::line_content_end(text, cursor::line_of(text, pos))
        })
        .collect();
    ctx.set_mode(Mode::Insert);
    line_breaks(ctx, &positions)
}

/// A line break at each of `positions`, one per range, indented as
/// `indent::line_break` says, as one transaction; each range becomes the
/// gap on its new line. A break reaches from the end of the one before
/// to the next cursor at most, so cursors sharing a gap each get theirs.
fn line_breaks(ctx: &mut Context<'_>, positions: &[usize]) -> Result<(), EditorError> {
    let doc = ctx.document();
    let pairs = ctx.editor().pairs_of(doc);
    let mut sorted = positions.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let len = doc.text().len_chars();
    let mut start = 0;
    let mut removed = 0;
    let mut added = 0;
    let mut edits = Vec::with_capacity(sorted.len());
    let mut places = Vec::with_capacity(sorted.len());
    for (idx, &pos) in sorted.iter().enumerate() {
        let end = sorted.get(idx + 1).copied().unwrap_or(len);
        let (edit, before) = indent::line_break(doc, pos, start..end, pairs);
        places.push((pos, edit.from - removed + added + before));
        start = edit.to;
        removed += edit.to - edit.from;
        added += edit.text.as_deref().map_or(0, |text| text.chars().count());
        edits.push(edit);
    }
    let changes = ChangeSet::from_edits(len, edits)?;
    let mut ranges = positions.iter();
    let selection = ctx.selection().transform(|_| {
        let pos = ranges.next().copied().unwrap_or_default();
        let place = places
            .binary_search_by_key(&pos, |&(at, _)| at)
            .map_or(pos, |idx| places[idx].1);
        Range::point(place)
    });
    let tx = Transaction::new(changes).with_selection(selection);
    ctx.apply(&tx)?;
    settle_cursors(ctx, snap_to_grapheme_next)
}

/// From normal mode itself, also hides the search hits until the next
/// search.
fn normal_mode(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Normal {
        ctx.editor_mut().clear_hits();
    }
    if ctx.mode() == Mode::Select {
        ctx.set_mode(Mode::Normal);
        return fit_selection(ctx);
    }
    ctx.set_mode(Mode::Normal);
    settle_cursors(ctx, snap_to_grapheme_prev)
}

fn select_mode(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        normal_mode(ctx)?;
    }
    ctx.set_mode(Mode::Select);
    Ok(())
}

fn delete_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.check_writable()?;
    yank_to(ctx, ctx.register().unwrap_or(DEFAULT_REGISTER))?;
    delete_selection_noyank(ctx)
}

fn delete_selection_noyank(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    leave_select(ctx);
    let tx = Transaction::change_by_selection(ctx.text().len_chars(), ctx.selection(), |r| {
        Edit::delete(r.from(), r.to())
    })?;
    ctx.apply(&tx)?;
    settle_cursors(ctx, snap_to_grapheme_prev)
}

fn change_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.check_writable()?;
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    yank_to(ctx, ctx.register().unwrap_or(DEFAULT_REGISTER))?;
    change_selection_noyank(ctx)
}

/// The deletion opens the undo step the typing after it joins.
fn change_selection_noyank(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.check_writable()?;
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let tx = Transaction::change_by_selection(ctx.text().len_chars(), ctx.selection(), |r| {
        Edit::delete(r.from(), r.to())
    })?;
    ctx.set_mode(Mode::Insert);
    ctx.apply(&tx)?;
    settle_cursors(ctx, snap_to_grapheme_next)
}

fn extend_line_below(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let count = ctx.count();
    let text = ctx.text().slice(..);
    let line_end = |line: usize| text.line_to_char(line.saturating_add(1).min(text.len_lines()));
    let selection = ctx.selection().transform(|range| {
        let start = cursor::line_start(text, cursor::line_of(text, range.from()));
        let end_line = cursor::line_of(text, range.to().saturating_sub(1).max(range.from()));
        let whole = !range.is_empty() && range.from() == start && range.to() == line_end(end_line);
        let lines = if whole { count } else { count - 1 };
        Range::new(start, line_end(end_line.saturating_add(lines)))
    });
    ctx.set_selection(selection)
}

fn select_all(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let len = ctx.text().len_chars();
    ctx.set_selection(Selection::single(0, len))
}

fn yank(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    yank_to(ctx, ctx.register().unwrap_or(DEFAULT_REGISTER))?;
    fit_selection(ctx)
}

fn yank_to_clipboard(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    yank_to(ctx, CLIPBOARD)?;
    fit_selection(ctx)
}

fn yank_to(ctx: &mut Context<'_>, name: char) -> Result<(), EditorError> {
    if !is_register(name) {
        return Err(EditorError::UnknownRegister(name));
    }
    leave_select(ctx);
    let text = ctx.text().slice(..);
    let values = ctx
        .selection()
        .iter()
        .map(|range| Rope::from(text.slice(range.from()..range.to())))
        .collect();
    ctx.editor_mut().write_register(name, values);
    Ok(())
}

fn paste_after(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    paste_from(
        ctx,
        ctx.register().unwrap_or(DEFAULT_REGISTER),
        Placement::After,
    )
}

fn paste_before(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    paste_from(
        ctx,
        ctx.register().unwrap_or(DEFAULT_REGISTER),
        Placement::Before,
    )
}

fn paste_clipboard_after(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    paste_from(ctx, CLIPBOARD, Placement::After)
}

fn paste_clipboard_before(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    paste_from(ctx, CLIPBOARD, Placement::Before)
}

fn insert_register(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    paste_from(
        ctx,
        ctx.register().unwrap_or(DEFAULT_REGISTER),
        Placement::Before,
    )
}

fn replace_with_yanked(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    paste_from(
        ctx,
        ctx.register().unwrap_or(DEFAULT_REGISTER),
        Placement::Replace,
    )
}

/// Pastes the register's values, one per range when it holds as many
/// values as the selection has ranges and is not a system register, else
/// joined by line breaks at every range. For a system register Querion
/// does not hold, asks for its text and waits. In insert mode the text
/// goes in at the cursor; in select mode the paste returns to normal
/// mode, the selection fitted when nothing is pasted.
fn paste_from(ctx: &mut Context<'_>, name: char, placement: Placement) -> Result<(), EditorError> {
    let placement = match ctx.mode() {
        Mode::Insert => Placement::Cursor,
        Mode::Normal | Mode::Select => placement,
    };
    if !is_register(name) {
        return Err(EditorError::UnknownRegister(name));
    }
    ctx.check_writable()?;
    leave_select(ctx);
    let count = ctx.count_given();
    let editor = ctx.editor_mut();
    if let Some(target) = SelectionTarget::of_register(name) {
        let registers = editor.registers();
        if registers.available() && !registers.owns(target) {
            editor.start_paste(target, PasteInto::Selection { placement, count });
            return Ok(());
        }
        editor.tell_unavailable();
    }
    let pasted = paste_register(ctx, name, placement);
    let fitted = fit_selection(ctx);
    pasted.and(fitted)
}

/// The register's values pasted as `paste_from` describes.
fn paste_register(
    ctx: &mut Context<'_>,
    name: char,
    placement: Placement,
) -> Result<(), EditorError> {
    let ranges = ctx.selection().len();
    let values = ctx
        .editor()
        .registers()
        .get(name)
        .ok_or(EditorError::EmptyRegister(name))?;
    let texts: Vec<String> =
        if values.len() == ranges && ranges > 1 && SelectionTarget::of_register(name).is_none() {
            values.iter().map(ToString::to_string).collect()
        } else {
            let mut joined = String::new();
            for (idx, value) in values.iter().enumerate() {
                if idx > 0 {
                    joined.push('\n');
                }
                joined.extend(value.chunks());
            }
            vec![joined]
        };
    paste_values(ctx, &texts, placement)
}

/// `text` with its line breaks made `ending`; a lone `\r` is kept.
pub(crate) fn convert_line_endings(text: &str, ending: LineEnding) -> String {
    let ending = ending.as_str();
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                out.push_str(ending);
            }
            '\n' => out.push_str(ending),
            c => out.push(c),
        }
    }
    out
}

/// Inserts `text` `count` times at each range as one transaction. Text
/// ending in a line break goes in whole lines, except at the cursor and
/// in place of a range. The pasted text becomes the selection, or the
/// cursor sits after it.
pub(crate) fn paste_text(
    ctx: &mut Context<'_>,
    text: &str,
    placement: Placement,
) -> Result<(), EditorError> {
    paste_values(ctx, &[text.to_owned()], placement)
}

/// One pasted value at one range.
struct Piece {
    range: usize,
    value: usize,
    pos: usize,
    line_break: bool,
}

/// `paste_text` with `texts` either one value for every range or one
/// per range, in range order.
fn paste_values(
    ctx: &mut Context<'_>,
    texts: &[String],
    placement: Placement,
) -> Result<(), EditorError> {
    if texts.iter().all(String::is_empty) {
        return Ok(());
    }
    ctx.check_writable()?;
    let ending = ctx.document().line_ending();
    let count = ctx.count();
    let mut total: usize = 0;
    let mut values = Vec::with_capacity(texts.len());
    for text in texts {
        let value = convert_line_endings(text, ending);
        total = total.saturating_add(value.len().saturating_mul(count));
        if !fits_whole_file(total) {
            return Err(EditorError::PasteTooLarge);
        }
        values.push(value.repeat(count));
    }
    let value_chars: Vec<usize> = values.iter().map(|v| v.chars().count()).collect();
    let rope = ctx.text().slice(..);
    let selection = ctx.selection();
    let mut pieces: Vec<Piece> = selection
        .iter()
        .enumerate()
        .map(|(range, &r)| {
            let value = if values.len() == 1 { 0 } else { range };
            let linewise = matches!(placement, Placement::After | Placement::Before)
                && values[value].ends_with(['\n', '\r']);
            let (pos, line_break) = paste_spot(rope, r, placement, linewise);
            Piece {
                range,
                value,
                pos,
                line_break,
            }
        })
        .collect();
    pieces.sort_by_key(|piece| (piece.pos, piece.range));
    let ending = ending.as_str();
    let ending_chars = ending.chars().count();
    let mut edits: Vec<Edit> = Vec::new();
    let mut ranges = vec![Range::point(0); pieces.len()];
    let mut shift: isize = 0;
    let mut group: Vec<(usize, bool, usize)> = Vec::new();
    let mut idx = 0;
    while idx < pieces.len() {
        let pos = pieces[idx].pos;
        let mut removed = pos;
        let mut inserted = String::new();
        let mut inserted_chars = 0;
        group.clear();
        let start = pos.saturating_add_signed(shift);
        while let Some(piece) = pieces.get(idx).filter(|piece| piece.pos == pos) {
            if placement == Placement::Replace {
                removed = removed.max(selection.ranges()[piece.range].to());
            }
            let same = group.iter().find(|&&(value, line_break, _)| {
                (value, line_break) == (piece.value, piece.line_break)
            });
            let offset = if let Some(&(_, _, offset)) = same {
                offset
            } else {
                if piece.line_break && !inserted.ends_with(['\n', '\r']) {
                    inserted.push_str(ending);
                    inserted_chars += ending_chars;
                }
                group.push((piece.value, piece.line_break, inserted_chars));
                let offset = inserted_chars;
                inserted.push_str(&values[piece.value]);
                inserted_chars += value_chars[piece.value];
                offset
            };
            let from = start + offset;
            let to = from + value_chars[piece.value];
            ranges[piece.range] = match placement {
                Placement::Cursor => Range::point(to),
                Placement::After | Placement::Before | Placement::Replace => Range::new(from, to),
            };
            idx += 1;
        }
        shift += inserted_chars.cast_signed() - (removed - pos).cast_signed();
        edits.push(Edit::replace(pos, removed, inserted));
    }
    let changes = ChangeSet::from_edits(rope.len_chars(), edits)?;
    let pasted = Selection::new(ranges, selection.primary_index()).map_err(|_| {
        EditorError::SelectionOutOfBounds {
            len: rope.len_chars(),
        }
    })?;
    let tx = Transaction::new(changes).with_selection(pasted);
    ctx.apply(&tx)?;
    snap_pasted(ctx, placement)
}

/// The pasted ranges with their ends snapped out to grapheme boundaries;
/// an empty one or one of a single grapheme becomes the cursor of the
/// mode there, so a lone pasted line break never ends up as a block on
/// the break of a line with content.
fn snap_pasted(ctx: &mut Context<'_>, placement: Placement) -> Result<(), EditorError> {
    let mode = ctx.mode();
    let text = ctx.text().slice(..);
    let snapped = ctx.selection().transform(|range| {
        if placement == Placement::Cursor {
            return Range::point(snap_to_grapheme_next(text, range.head));
        }
        let snapped = Range::new(
            snap_to_grapheme_prev(text, range.anchor),
            snap_to_grapheme_next(text, range.head),
        );
        if snapped.is_empty() || next_grapheme_boundary(text, snapped.from()) >= snapped.to() {
            cursor::place(text, snapped.from(), mode)
        } else {
            snapped
        }
    });
    if snapped == *ctx.selection() {
        return Ok(());
    }
    ctx.set_selection(snapped)
}

/// Where a paste into `range` goes, and whether a line break must come
/// first because the line it follows has none.
fn paste_spot(
    text: RopeSlice<'_>,
    range: Range,
    placement: Placement,
    linewise: bool,
) -> (usize, bool) {
    match (placement, linewise) {
        (Placement::Cursor, _) => (cursor::cursor_position(text, range), false),
        (Placement::Before, true) => (
            cursor::line_start(text, cursor::line_of(text, range.from())),
            false,
        ),
        (Placement::After, true) => {
            let last = if range.is_empty() {
                range.head
            } else {
                prev_grapheme_boundary(text, range.to())
            };
            let line = cursor::line_of(text, last);
            if line + 1 < text.len_lines() {
                (cursor::line_start(text, line + 1), false)
            } else {
                let len = text.len_chars();
                (len, cursor::line_start(text, line) < len)
            }
        }
        (Placement::Before, false) | (Placement::Replace, _) => (range.from(), false),
        (Placement::After, false) => (range.to(), false),
    }
}

/// Between an empty pair, deletes its closer too.
fn delete_char_backward(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let doc = ctx.document();
    let text = doc.text().slice(..);
    let pairs = ctx.editor().pairs_of(doc);
    let tx = pairs::transaction(
        text,
        ctx.selection(),
        |pos| (Edit::delete(prev_grapheme_boundary(text, pos), pos), 0),
        |pos| pairs::backspace(text, pos, pairs),
    )?;
    ctx.apply(&tx)?;
    settle_cursors(ctx, snap_to_grapheme_prev)
}

fn delete_char_forward(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    edit_cursors(
        ctx,
        |text, pos| Edit::delete(pos, next_grapheme_boundary(text, pos)),
        snap_to_grapheme_prev,
    )
}

fn insert_newline(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let text = ctx.text().slice(..);
    let positions: Vec<usize> = ctx
        .selection()
        .iter()
        .map(|&range| cursor::cursor_position(text, range))
        .collect();
    line_breaks(ctx, &positions)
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
    ctx.save(None, false)
}

#[allow(clippy::unnecessary_wraps)]
fn command_mode(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut()
        .open_prompt(Prompt::new(PromptKind::Command, ":"));
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn file_picker(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().file_picker();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn buffer_picker(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().buffer_picker();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn project_picker(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().project_picker();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn picker_resume(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().resume_picker();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn file_explorer_in_current_buffer_directory(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().explorer_here();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn file_explorer(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().explorer_root();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn dashboard(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().show_dashboard();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
pub(crate) fn copy_location(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let Some(path) = ctx.document().path().map(Path::to_path_buf) else {
        ctx.editor_mut().set_message("no file name");
        return Ok(());
    };
    let lines = location_lines(ctx.text().slice(..), ctx.selection());
    ctx.request(Request::CopyLocation { path, lines });
    Ok(())
}

/// The 1-based lines each range covers, in selection order, each span
/// once; a range ending right after a line break ends on its line.
fn location_lines(text: RopeSlice<'_>, selection: &Selection) -> Vec<RangeInclusive<usize>> {
    let mut spans: Vec<RangeInclusive<usize>> = Vec::new();
    for range in selection {
        let first = text.char_to_line(range.from());
        let last = if range.to() > range.from() {
            text.char_to_line(range.to() - 1)
        } else {
            first
        };
        let span = first + 1..=last + 1;
        if !spans.contains(&span) {
            spans.push(span);
        }
    }
    spans
}

impl Editor {
    /// Copies the lines of a `Request::CopyLocation` as `path:line` or
    /// `path:start-end`, with `path` as the binary resolved it.
    pub fn location_result(&mut self, path: &str, lines: &[RangeInclusive<usize>]) {
        let locations: Vec<String> = lines
            .iter()
            .map(|span| {
                if span.start() == span.end() {
                    format!("{path}:{}", span.start())
                } else {
                    format!("{path}:{}-{}", span.start(), span.end())
                }
            })
            .collect();
        let message = match locations.as_slice() {
            [] => return,
            [one] => format!("copied {one}"),
            many => format!("copied {} locations", many.len()),
        };
        let values = locations
            .iter()
            .map(|location| Rope::from(location.as_str()))
            .collect();
        self.write_register(CLIPBOARD, values);
        self.set_message(message);
    }
}

#[allow(clippy::unnecessary_wraps)]
fn buffer_next(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let count = ctx.count();
    ctx.editor_mut().step_tab(count, true);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn buffer_previous(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let count = ctx.count();
    ctx.editor_mut().step_tab(count, false);
    Ok(())
}

fn buffer_close(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().close_buffer(false)
}

#[allow(clippy::unnecessary_wraps)]
fn command_palette(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let (count, register) = (ctx.count_given(), ctx.register());
    ctx.editor_mut().command_palette(count, register);
    Ok(())
}

fn vsplit(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().split_view(Axis::Vertical).map(drop)
}

fn hsplit(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().split_view(Axis::Horizontal).map(drop)
}

fn wclose(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let view = ctx.editor().focused();
    ctx.editor_mut().close_view(view)
}

#[allow(clippy::unnecessary_wraps)]
fn wonly(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().close_other_views();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn new_window(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().new_window();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn rotate_view(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().focus_next();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn jump_view(ctx: &mut Context<'_>, direction: ViewDirection) -> Result<(), EditorError> {
    ctx.editor_mut().focus_direction(direction);
    Ok(())
}

fn jump_view_left(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    jump_view(ctx, ViewDirection::Left)
}

fn jump_view_down(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    jump_view(ctx, ViewDirection::Down)
}

fn jump_view_up(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    jump_view(ctx, ViewDirection::Up)
}

fn jump_view_right(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    jump_view(ctx, ViewDirection::Right)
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

pub(crate) fn settle_cursors(
    ctx: &mut Context<'_>,
    snap: fn(RopeSlice<'_>, usize) -> usize,
) -> Result<(), EditorError> {
    let settled = settle(ctx.text().slice(..), ctx.selection(), ctx.mode(), snap);
    match settled {
        Some(selection) => ctx.set_selection(selection),
        None => Ok(()),
    }
}
