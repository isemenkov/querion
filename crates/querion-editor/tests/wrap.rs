use std::time::Instant;

use querion_core::{Rope, Selection};
use querion_editor::{
    Block, BlockSource, Editor, Invocation, Measure, Top, ViewRow, VirtualRow, cursor_position,
};

const CELL: f32 = 10.0;

fn editor_with(text: &str, height: usize, cells: usize) -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let doc = editor.open_document(Rope::from_str(text), None);
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.set_view_size(view, height, cells), Ok(()));
    let width = f32::from(u16::try_from(cells).unwrap_or(u16::MAX)) * CELL + 1.0;
    assert_eq!(editor.set_view_width(view, width), Ok(()));
    editor.set_measure(Measure::cells(CELL, 4));
    editor.set_soft_wrap(true);
    editor
}

fn run(editor: &mut Editor, name: &str, times: usize) {
    for _ in 0..times {
        assert_eq!(
            editor.run(name, Invocation::new(Instant::now())),
            Ok(()),
            "{name}"
        );
    }
}

fn cursor(editor: &Editor) -> usize {
    let text = editor.focused_document().text().slice(..);
    cursor_position(text, editor.focused_view().selection().primary())
}

fn place(editor: &mut Editor, pos: usize) {
    let view = editor.focused();
    assert_eq!(
        editor.set_selection(view, Selection::single(pos, pos + 1)),
        Ok(())
    );
}

fn shown(editor: &Editor) -> Vec<ViewRow> {
    let view = editor.focused();
    let rows = editor.view_rows(view).unwrap_or_else(|err| panic!("{err}"));
    let v = editor.focused_view();
    rows.rows_from(v.anchor(), v.height())
}

/// Ten-cell rows: `aaaa bbbb ` / `cccc dddd ` / `eeee`.
const LONG: &str = "aaaa bbbb cccc dddd eeee\nshort\n";

#[test]
fn a_long_line_shows_on_several_rows() {
    let editor = editor_with(LONG, 10, 10);
    let rows = shown(&editor);
    assert_eq!(
        rows,
        [
            ViewRow::Line { line: 0, part: 0 },
            ViewRow::Line { line: 0, part: 1 },
            ViewRow::Line { line: 0, part: 2 },
            ViewRow::Line { line: 1, part: 0 },
            ViewRow::Line { line: 2, part: 0 },
        ]
    );
    let layout = editor
        .view_rows(editor.focused())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(layout.span(0, 1), (10, 20));
    assert_eq!(layout.span(0, 2), (20, 24));
}

#[test]
fn line_moves_walk_rows_and_keep_their_x() {
    let mut editor = editor_with(LONG, 10, 10);
    place(&mut editor, 2);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursor(&editor), 12);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursor(&editor), 22);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursor(&editor), 27);
    run(&mut editor, "move_line_up", 1);
    assert_eq!(cursor(&editor), 22);
    run(&mut editor, "move_line_up", 2);
    assert_eq!(cursor(&editor), 2);
}

#[test]
fn line_moves_find_the_row_of_a_cursor_past_the_first_line() {
    let mut editor = editor_with("abcdefghi\naaaa bbbb cccc dddd eeee\n", 10, 10);
    place(&mut editor, 12);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursor(&editor), 22);
    run(&mut editor, "move_line_up", 1);
    assert_eq!(cursor(&editor), 12);
}

#[test]
fn a_short_row_keeps_the_wanted_x_for_the_next() {
    let mut editor = editor_with("aaaaaaaa x\nb\naaaaaaaaaa\n", 10, 10);
    place(&mut editor, 7);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursor(&editor), 9);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursor(&editor), 11);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursor(&editor), 20);
}

#[test]
fn the_cursor_row_keeps_its_scroll_off_in_rows() {
    let text = "x ".repeat(100) + "\n" + &"y\n".repeat(20);
    let mut editor = editor_with(&text, 10, 10);
    for _ in 0..12 {
        run(&mut editor, "move_line_down", 1);
        let rows = shown(&editor);
        let at = editor
            .view_rows(editor.focused())
            .unwrap_or_else(|err| panic!("{err}"))
            .row_of_pos(cursor(&editor));
        let n = rows
            .iter()
            .position(|row| match *row {
                ViewRow::Line { line, part } => (line, part) == (at.line, at.skip),
                ViewRow::Virtual { .. } => false,
            })
            .unwrap_or_else(|| panic!("cursor row not shown"));
        assert!(n <= 6, "row {n}");
    }
    assert_eq!(editor.focused_view().anchor(), Top { line: 0, skip: 6 });
}

#[test]
fn the_wheel_scrolls_by_rows_inside_a_line() {
    let text = "x ".repeat(100) + "\n";
    let mut editor = editor_with(&text, 5, 10);
    let view = editor.focused();
    assert_eq!(editor.scroll_view(view, 3), Ok(true));
    assert_eq!(editor.focused_view().anchor(), Top { line: 0, skip: 3 });
    assert_eq!(cursor(&editor), 50);
    assert_eq!(editor.scroll_view(view, -2), Ok(true));
    assert_eq!(editor.focused_view().anchor(), Top { line: 0, skip: 1 });
}

#[test]
fn turning_wrap_off_and_on_keeps_the_cursor_on_screen() {
    let text = "x ".repeat(100) + "\n" + &"y\n".repeat(30);
    let mut editor = editor_with(&text, 5, 10);
    let pos = editor.focused_document().text().line_to_char(25);
    place(&mut editor, pos);
    run(&mut editor, "toggle_soft_wrap", 1);
    assert!(!editor.soft_wrap());
    assert_eq!(editor.message(), Some("soft wrap off"));
    let top = editor.focused_view().anchor().line;
    assert!((top..top + 5).contains(&25), "top {top}");
    place(&mut editor, 20);
    run(&mut editor, "toggle_soft_wrap", 1);
    assert_eq!(editor.message(), Some("soft wrap on"));
    let rows = shown(&editor);
    assert!(
        rows.contains(&ViewRow::Line { line: 0, part: 1 }),
        "{rows:?}"
    );
}

#[test]
fn blocks_above_a_wrapped_line_count_as_rows() {
    let mut editor = editor_with(LONG, 10, 10);
    let view = editor.focused();
    let block = Block {
        line: 1,
        rows: vec![VirtualRow::default(); 2],
    };
    assert_eq!(
        editor.set_blocks(view, BlockSource::Test, vec![block]),
        Ok(())
    );
    assert_eq!(
        shown(&editor)[..6],
        [
            ViewRow::Line { line: 0, part: 0 },
            ViewRow::Line { line: 0, part: 1 },
            ViewRow::Line { line: 0, part: 2 },
            ViewRow::Virtual { line: 1, index: 0 },
            ViewRow::Virtual { line: 1, index: 1 },
            ViewRow::Line { line: 1, part: 0 },
        ]
    );
    place(&mut editor, 22);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursor(&editor), 27);
}

#[test]
fn an_edit_above_the_top_keeps_the_top_on_a_row() {
    let text = "x ".repeat(100) + "\n" + &"y\n".repeat(30);
    let mut editor = editor_with(&text, 5, 10);
    let view = editor.focused();
    assert_eq!(editor.scroll_view(view, 15), Ok(true));
    assert_eq!(editor.focused_view().anchor(), Top { line: 0, skip: 15 });
    place(&mut editor, 0);
    run(&mut editor, "delete_selection", 150);
    let rows = editor.view_rows(view).unwrap_or_else(|err| panic!("{err}"));
    let top = rows.clamp(editor.focused_view().anchor());
    assert!(top.skip < rows.parts(0), "{top:?}");
}

#[test]
fn horizontal_scroll_stays_off_while_wrapping() {
    let mut editor = editor_with(LONG, 10, 10);
    let view = editor.focused();
    assert_eq!(editor.scroll_view_x(view, 50.0), Ok(false));
    assert!(editor.focused_view().left().abs() < f32::EPSILON);
}

#[test]
fn pages_and_screen_motions_count_wrapped_rows() {
    let text = "aaaa bbbb cccc\n".repeat(30);
    let mut editor = editor_with(&text, 10, 10);
    let line = |n: usize| n * 15;
    place(&mut editor, line(5));
    assert_eq!(editor.focused_view().anchor(), Top::line(2));
    run(&mut editor, "page_cursor_half_down", 1);
    assert_eq!(editor.focused_view().anchor(), Top { line: 4, skip: 1 });
    assert_eq!(cursor(&editor), line(7) + 10);
    run(&mut editor, "goto_window_top", 1);
    assert_eq!(cursor(&editor), line(6));
    run(&mut editor, "goto_window_bottom", 1);
    assert_eq!(cursor(&editor), line(7) + 10);
    assert_eq!(editor.focused_view().anchor(), Top { line: 4, skip: 1 });
}

fn cursors(editor: &Editor) -> Vec<usize> {
    let text = editor.focused_document().text().slice(..);
    editor
        .focused_view()
        .selection()
        .iter()
        .map(|&range| cursor_position(text, range))
        .collect()
}

fn place_all(editor: &mut Editor, at: &[usize]) {
    let view = editor.focused();
    let ranges = at
        .iter()
        .map(|&pos| querion_core::Range::new(pos, pos + 1))
        .collect();
    let selection = Selection::new(ranges, 0).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.set_selection(view, selection), Ok(()));
}

#[test]
fn row_moves_keep_each_x_across_a_short_row() {
    let mut editor = editor_with("aaaaaaaa x\nb\naaaaaaaa\nc\naaaaaaaa\naaaaaaaa\n", 10, 10);
    place_all(&mut editor, &[6, 17]);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursors(&editor), [9, 22]);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursors(&editor), [11, 28]);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursors(&editor), [19, 37]);
}

#[test]
fn cursors_merged_on_a_short_row_lose_their_x() {
    let mut editor = editor_with("aaaaaaaa x\nb\naaaaaaaaaa\n", 10, 10);
    place_all(&mut editor, &[2, 6]);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursors(&editor), [9]);
    run(&mut editor, "move_line_down", 2);
    assert_eq!(cursors(&editor), [13]);
}
