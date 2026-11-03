mod common;

use std::fmt::Write;

use common::Case;
use glyph_core::{Range, Selection};
use glyph_editor::Mode;
use insta::assert_snapshot;

const CODE: &str = "fn main() {\n    body();\n}\n";

#[test]
fn empty_scratch() {
    assert_snapshot!(Case::new("", None).snapshot(true));
}

#[test]
fn normal_block_at_line_start() {
    let mut case = Case::new(CODE, Some("main.rs")).select(Selection::single(0, 1));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn normal_block_mid_line() {
    let mut case = Case::new(CODE, Some("main.rs")).select(Selection::single(16, 17));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn insert_bar_at_line_end() {
    let mut case = Case::new(CODE, Some("main.rs"))
        .mode(Mode::Insert)
        .select(Selection::point(11));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn end_cursor_on_the_empty_last_line() {
    let mut case = Case::new(CODE, Some("main.rs")).select(Selection::point(26));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn primary_and_other_cursor() {
    let ranges = vec![Range::new(0, 1), Range::new(16, 17)];
    let selection = Selection::new(ranges, 1).unwrap_or_else(|err| panic!("{err}"));
    let mut case = Case::new(CODE, Some("main.rs")).select(selection);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn selection_over_two_lines_with_its_break() {
    let mut case = Case::new(CODE, Some("main.rs")).select(Selection::single(3, 17));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn cursor_hidden_by_the_blink() {
    let mut case = Case::new(CODE, Some("main.rs")).select(Selection::single(16, 17));
    assert_snapshot!(case.snapshot(false));
}

#[test]
fn view_scrolled_to_the_cursor() {
    let text = (0..40).fold(String::new(), |mut text, n| {
        let _ = writeln!(text, "line {n}");
        text
    });
    let case = Case::new(&text, None);
    let at = case.editor.focused_document().text().line_to_char(30);
    let mut case = case.select(Selection::single(at, at + 1));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn block_over_a_tab() {
    let mut case =
        Case::new("\tx \u{1f469}\u{200d}\u{1f4bb} y\n", None).select(Selection::single(0, 1));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn block_over_a_zwj_emoji() {
    let mut case =
        Case::new("\tx \u{1f469}\u{200d}\u{1f4bb} y\n", None).select(Selection::single(3, 6));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn line_wider_than_the_pane_is_clipped() {
    let mut case = Case::new(&"x".repeat(200), None).select(Selection::single(150, 151));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_with_path_and_crlf() {
    let mut case =
        Case::new("ab\r\ncd\r\n", Some("/tmp/dir/notes.txt")).select(Selection::single(5, 6));
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn tiny_window_shows_only_the_status_bar() {
    let mut case = Case::sized(CODE, None, (400.0, 15.0));
    assert_eq!(case.editor.focused_view().height(), 0);
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_shows_the_pending_count() {
    let mut case = Case::new(CODE, Some("main.rs")).keys("2");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_shows_the_pending_keys() {
    let mut case = Case::new(CODE, Some("main.rs")).keys("g");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn status_bar_shows_the_count_and_keys() {
    let mut case = Case::new(CODE, Some("main.rs")).keys("3 g");
    assert_snapshot!(case.snapshot(true));
}

#[test]
fn caret_is_the_block_in_normal_mode() {
    let mut case = Case::new(CODE, None).select(Selection::single(16, 17));
    assert_eq!(case.caret(), Some("41.60 24.00 8.40 20.00".to_owned()));
}

#[test]
fn caret_is_the_bar_in_insert_mode() {
    let mut case = Case::new(CODE, None)
        .mode(Mode::Insert)
        .select(Selection::point(11));
    assert_eq!(case.caret(), Some("100.40 4.00 2.00 20.00".to_owned()));
}

#[test]
fn caret_at_the_end_is_one_cell() {
    let mut case = Case::new(CODE, None).select(Selection::point(26));
    assert_eq!(case.caret(), Some("8.00 64.00 8.40 20.00".to_owned()));
}

#[test]
fn caret_outside_the_pane_is_none() {
    let mut case = Case::new(&"x".repeat(200), None).select(Selection::single(150, 151));
    assert_eq!(case.caret(), None);
    let mut tiny = Case::sized(CODE, None, (400.0, 15.0));
    assert_eq!(tiny.caret(), None);
}
