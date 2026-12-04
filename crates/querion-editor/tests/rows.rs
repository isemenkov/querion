use std::time::Instant;

use querion_core::Rope;
use querion_editor::{Block, BlockSource, Editor, Invocation, Top, VirtualRow, cursor_position};

fn editor_lines(n: usize, height: usize) -> Editor {
    let text = (0..n).fold(String::new(), |text, line| text + &format!("line {line}\n"));
    let mut editor = Editor::with_builtin_commands();
    let doc = editor.open_document(Rope::from_str(text.trim_end()), None);
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.set_view_size(view, height, 80), Ok(()));
    editor
}

fn block(line: usize, rows: usize) -> Block {
    Block {
        line,
        rows: (0..rows)
            .map(|n| VirtualRow {
                text: format!("old {n}"),
                ..VirtualRow::default()
            })
            .collect(),
    }
}

fn set(editor: &mut Editor, blocks: Vec<Block>) {
    let view = editor.focused();
    assert_eq!(editor.set_blocks(view, BlockSource::Test, blocks), Ok(()));
}

fn lines(editor: &Editor) -> usize {
    editor.focused_document().text().len_lines()
}

fn top_row(editor: &Editor) -> usize {
    editor.focused_view().top_row(lines(editor))
}

fn cursor_line(editor: &Editor) -> usize {
    let text = editor.focused_document().text().slice(..);
    text.char_to_line(cursor_position(
        text,
        editor.focused_view().selection().primary(),
    ))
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

#[test]
fn line_moves_skip_virtual_rows_and_show_the_block_with_the_cursor() {
    let mut editor = editor_lines(100, 10);
    set(&mut editor, vec![block(20, 4)]);
    run(&mut editor, "move_line_down", 19);
    assert_eq!(cursor_line(&editor), 19);
    run(&mut editor, "move_line_down", 1);
    assert_eq!(cursor_line(&editor), 20);
    let rows = editor.focused_view().rows();
    let (start, row) = (rows.block_start(20, 100), rows.row_of(20, 100));
    let top = top_row(&editor);
    assert!(top <= start && row + 3 < top + 10, "top {top}");
    run(&mut editor, "move_line_up", 1);
    assert_eq!(cursor_line(&editor), 19);
}

#[test]
fn the_cursor_line_keeps_its_scroll_off_in_rows() {
    let mut editor = editor_lines(100, 10);
    set(&mut editor, vec![block(5, 3), block(8, 2)]);
    run(&mut editor, "move_line_down", 9);
    assert_eq!(cursor_line(&editor), 9);
    let row = editor.focused_view().rows().row_of(9, 100);
    assert_eq!(row, 14);
    assert_eq!(top_row(&editor), row + 3 + 1 - 10);
}

#[test]
fn the_wheel_scrolls_row_by_row_through_a_tall_block() {
    let mut editor = editor_lines(100, 10);
    let view = editor.focused();
    set(&mut editor, vec![block(20, 30)]);
    for step in 1..=45 {
        assert_eq!(editor.scroll_view(view, 1), Ok(true));
        assert_eq!(top_row(&editor), step);
    }
    assert_eq!(editor.focused_view().anchor(), Top { line: 20, skip: 25 });
    let line = cursor_line(&editor);
    assert!(line == 19 || line == 20, "line {line}");
    assert_eq!(editor.scroll_view(view, 10), Ok(true));
    let row = editor
        .focused_view()
        .rows()
        .row_of(cursor_line(&editor), 100);
    let top = top_row(&editor);
    assert!(row >= top + 3 && row < top + 7, "row {row} top {top}");
}

#[test]
fn rows_after_the_last_line_scroll_into_view() {
    let mut editor = editor_lines(30, 10);
    let view = editor.focused();
    set(&mut editor, vec![block(30, 5)]);
    assert_eq!(editor.focused_view().rows().total(30), 35);
    assert_eq!(editor.scroll_view_to(view, 1000), Ok(true));
    assert_eq!(top_row(&editor), 31);
    assert_eq!(editor.focused_view().anchor(), Top { line: 30, skip: 1 });
    run(&mut editor, "goto_last_line", 1);
    assert_eq!(cursor_line(&editor), 29);
}

#[test]
fn a_removed_block_puts_the_top_on_its_line() {
    let mut editor = editor_lines(100, 10);
    let view = editor.focused();
    set(&mut editor, vec![block(20, 30)]);
    assert_eq!(editor.scroll_view_to(view, 25), Ok(true));
    assert_eq!(editor.focused_view().anchor(), Top { line: 20, skip: 5 });
    set(&mut editor, vec![block(20, 2)]);
    assert_eq!(editor.focused_view().anchor(), Top { line: 20, skip: 2 });
    set(&mut editor, Vec::new());
    assert_eq!(editor.focused_view().anchor(), Top { line: 20, skip: 0 });
    assert!(editor.focused_view().rows().is_empty());
}

#[test]
fn blocks_of_one_line_merge() {
    let mut editor = editor_lines(10, 10);
    set(&mut editor, vec![block(3, 1), block(1, 2), block(3, 2)]);
    let view = editor.focused();
    let Ok(blocks) = editor.blocks(view) else {
        panic!("no blocks");
    };
    assert_eq!(
        blocks
            .iter()
            .map(|b| (b.line, b.rows.len()))
            .collect::<Vec<_>>(),
        [(1, 2), (3, 3)]
    );
    let generation = editor.focused_view().rows().generation();
    set(&mut editor, vec![block(3, 1)]);
    assert!(editor.focused_view().rows().generation() > generation);
}

#[test]
fn splits_keep_the_blocks() {
    let mut editor = editor_lines(10, 10);
    set(&mut editor, vec![block(3, 1)]);
    let split = editor.split_view(querion_editor::Axis::Vertical);
    assert!(split.is_ok());
    assert_eq!(editor.focused_view().rows().total(10), 11);
}
