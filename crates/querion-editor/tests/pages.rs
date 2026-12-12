use querion_core::{Range, Selection};
use querion_editor::{Block, BlockSource, Editor, Mode, VirtualRow, cursor_position};

use crate::common::{file_editor, keys, state};

const LINES: usize = 100;

fn numbered() -> String {
    (0..LINES)
        .map(|line| format!("line {line:02}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn pos(editor: &Editor, line: usize, column: usize) -> usize {
    editor.focused_document().text().line_to_char(line) + column
}

/// An editor on 100 numbered lines, 10 rows tall, cursors at the
/// `(line, column)`s of `at`, the first primary.
fn lines_at(mode: Mode, at: &[(usize, usize)]) -> Editor {
    text_at(mode, &numbered(), at)
}

fn text_at(mode: Mode, text: &str, at: &[(usize, usize)]) -> Editor {
    let mut editor = file_editor(Mode::Normal, &format!("#[|]#{text}"), "a.txt");
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 10, 80), Ok(()));
    let ranges = at
        .iter()
        .map(|&(line, column)| {
            let from = pos(&editor, line, column);
            Range::new(from, from + 1)
        })
        .collect();
    let selection = Selection::new(ranges, 0).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.set_selection(view, selection), Ok(()));
    editor.set_mode(mode);
    editor
}

/// As `lines_at`, with line 15 holding `x` alone.
fn short_line_at(at: &[(usize, usize)]) -> Editor {
    let text = numbered().replace("line 15", "x");
    text_at(Mode::Normal, &text, at)
}

/// The line and column of each cursor, and the view's top line.
fn cursors(editor: &Editor) -> (Vec<(usize, usize)>, usize) {
    let text = editor.focused_document().text().slice(..);
    let at = editor
        .focused_view()
        .selection()
        .iter()
        .map(|&range| {
            let pos = cursor_position(text, range);
            let line = text.char_to_line(pos);
            (line, pos - text.line_to_char(line))
        })
        .collect();
    (at, editor.focused_view().top())
}

#[test]
fn half_pages_keep_the_cursor_on_its_screen_row() {
    let mut editor = lines_at(Mode::Normal, &[(10, 2)]);
    assert_eq!(cursors(&editor), (vec![(10, 2)], 4));
    keys(&mut editor, "C-d");
    assert_eq!(cursors(&editor), (vec![(15, 2)], 9));
    keys(&mut editor, "C-u");
    assert_eq!(cursors(&editor), (vec![(10, 2)], 4));
}

#[test]
fn pages_overlap_by_two_rows() {
    let mut editor = lines_at(Mode::Normal, &[(10, 2)]);
    keys(&mut editor, "C-f");
    assert_eq!(cursors(&editor), (vec![(18, 2)], 12));
    keys(&mut editor, "pagedown");
    assert_eq!(cursors(&editor), (vec![(26, 2)], 20));
    keys(&mut editor, "C-b pageup");
    assert_eq!(cursors(&editor), (vec![(10, 2)], 4));
}

#[test]
fn a_count_multiplies_the_page() {
    let mut editor = lines_at(Mode::Normal, &[(10, 2)]);
    keys(&mut editor, "2 C-d");
    assert_eq!(cursors(&editor), (vec![(20, 2)], 14));
    keys(&mut editor, "2 C-b");
    assert_eq!(cursors(&editor), (vec![(4, 2)], 0));
}

#[test]
fn pages_stop_scrolling_at_the_ends_and_the_cursor_goes_on() {
    let mut editor = lines_at(Mode::Normal, &[(95, 2)]);
    assert_eq!(cursors(&editor), (vec![(95, 2)], 89));
    keys(&mut editor, "C-f");
    assert_eq!(cursors(&editor), (vec![(99, 2)], 96));
    keys(&mut editor, "C-f");
    assert_eq!(cursors(&editor), (vec![(99, 2)], 96));
    let mut editor = lines_at(Mode::Normal, &[(3, 2)]);
    keys(&mut editor, "C-u");
    assert_eq!(cursors(&editor), (vec![(0, 2)], 0));
}

#[test]
fn a_page_keeps_the_primary_cursor_inside_the_scroll_off() {
    let mut editor = lines_at(Mode::Normal, &[(0, 2)]);
    keys(&mut editor, "C-d");
    assert_eq!(cursors(&editor), (vec![(8, 2)], 5));
}

#[test]
fn pages_move_every_cursor() {
    let mut editor = lines_at(Mode::Normal, &[(10, 2), (12, 4)]);
    keys(&mut editor, "C-d");
    assert_eq!(cursors(&editor), (vec![(15, 2), (17, 4)], 9));
}

#[test]
fn pages_extend_in_select_mode() {
    let mut editor = lines_at(Mode::Select, &[(10, 2)]);
    keys(&mut editor, "C-d");
    let range = editor.focused_view().selection().primary();
    assert_eq!(range.from(), pos(&editor, 10, 2));
    assert_eq!(cursors(&editor), (vec![(15, 2)], 9));
}

#[test]
fn page_keys_work_in_insert_mode() {
    let mut editor = lines_at(Mode::Insert, &[(10, 2)]);
    keys(&mut editor, "pagedown");
    assert_eq!(cursors(&editor).1, 12);
    assert_eq!(editor.mode(), Mode::Insert);
    keys(&mut editor, "pageup");
    assert_eq!(cursors(&editor).1, 4);
}

#[test]
fn pages_count_virtual_rows() {
    let mut editor = lines_at(Mode::Normal, &[(10, 2)]);
    let view = editor.focused();
    let block = Block {
        line: 12,
        rows: vec![VirtualRow::default(), VirtualRow::default()],
    };
    assert_eq!(
        editor.set_blocks(view, BlockSource::Test, vec![block]),
        Ok(())
    );
    keys(&mut editor, "C-d");
    assert_eq!(cursors(&editor), (vec![(13, 2)], 9));
}

#[test]
fn pages_wait_for_a_view_height() {
    let mut editor = file_editor(Mode::Normal, &format!("#[l|]#{}", numbered()), "a.txt");
    keys(&mut editor, "C-d C-f");
    assert_eq!(cursors(&editor), (vec![(0, 0)], 0));
}

#[test]
fn screen_motions_stay_inside_the_scroll_off() {
    let mut editor = lines_at(Mode::Normal, &[(40, 2)]);
    assert_eq!(cursors(&editor), (vec![(40, 2)], 34));
    keys(&mut editor, "g t");
    assert_eq!(cursors(&editor), (vec![(37, 0)], 34));
    keys(&mut editor, "g b");
    assert_eq!(cursors(&editor), (vec![(40, 0)], 34));
    keys(&mut editor, "g c");
    assert_eq!(cursors(&editor), (vec![(38, 0)], 34));
}

#[test]
fn screen_motions_count_lines_from_the_edge() {
    let mut editor = lines_at(Mode::Normal, &[(40, 2)]);
    keys(&mut editor, "2 g t");
    assert_eq!(cursors(&editor), (vec![(37, 0)], 34));
    keys(&mut editor, "5 g t");
    assert_eq!(cursors(&editor), (vec![(38, 0)], 34));
    keys(&mut editor, "5 g b");
    assert_eq!(cursors(&editor), (vec![(39, 0)], 34));
}

#[test]
fn screen_motions_reach_the_text_ends() {
    let mut editor = lines_at(Mode::Normal, &[(5, 2)]);
    keys(&mut editor, "g t");
    assert_eq!(cursors(&editor), (vec![(0, 0)], 0));
    keys(&mut editor, "g b");
    assert_eq!(cursors(&editor), (vec![(6, 0)], 0));
    let mut editor = lines_at(Mode::Normal, &[(99, 2)]);
    assert_eq!(cursors(&editor).1, 90);
    keys(&mut editor, "g t");
    assert_eq!(cursors(&editor), (vec![(93, 0)], 90));
    keys(&mut editor, "g b");
    assert_eq!(cursors(&editor), (vec![(99, 0)], 90));
}

#[test]
fn screen_motions_extend_in_select_mode() {
    let mut editor = lines_at(Mode::Select, &[(40, 2)]);
    keys(&mut editor, "g t");
    let range = editor.focused_view().selection().primary();
    assert_eq!(range.from(), pos(&editor, 37, 0));
    assert_eq!(range.to(), pos(&editor, 40, 3));
}

fn check(before: &str, typed: &str, after: &str) {
    let mut editor = file_editor(Mode::Normal, before, "a.txt");
    keys(&mut editor, typed);
    assert_eq!(state(&editor), after, "{typed} on {before:?}");
}

#[test]
fn first_nonwhitespace_skips_spaces_and_tabs() {
    check("\t  ab#[c|]#\n", "g s", "\t  #[a|]#bc\n");
    check("x\n  #[a|]#b", "g s", "x\n  #[a|]#b");
    check("#[ |]#  \nx", "g s", "  #[ |]#\nx");
    check("a\n#[\n|]#b", "g s", "a\n#[\n|]#b");
    let mut editor = file_editor(Mode::Select, "  ab#[c|]#", "a.txt");
    keys(&mut editor, "g s");
    assert_eq!(state(&editor), "  #[|abc]#");
}

#[test]
fn repeat_runs_the_last_find_again() {
    check("#[a|]#xbxcx", "f x A-.", "a#[xbx|]#cx");
    check("#[a|]#xbxcxdx", "f x 2 A-.", "axb#[xcx|]#dx");
    check("#[a|]#xbxcxdx", "2 f x A-.", "axb#[xcxdx|]#");
    check("#[a|]#xbxcx", "A-.", "#[a|]#xbxcx");
}

#[test]
fn repeat_grows_a_text_object() {
    check("((#[a|]#))", "m a ( A-.", "#[((a))|]#");
}

#[test]
fn repeat_goes_on_to_the_next_paragraph() {
    check("#[a|]#\n\nb\n\nc", "] p A-.", "a\n\n#[b\n\n|]#c");
}

#[test]
fn pages_keep_each_column_across_a_short_line() {
    let mut editor = short_line_at(&[(10, 5), (11, 3)]);
    keys(&mut editor, "C-d");
    assert_eq!(cursors(&editor).0, [(15, 0), (16, 3)]);
    keys(&mut editor, "C-d");
    assert_eq!(cursors(&editor).0, [(20, 5), (21, 3)]);
}

#[test]
fn cursors_merged_by_a_page_lose_their_columns() {
    let mut editor = short_line_at(&[(10, 5), (10, 2)]);
    keys(&mut editor, "C-d");
    assert_eq!(cursors(&editor).0, [(15, 0)]);
    keys(&mut editor, "C-d");
    assert_eq!(cursors(&editor).0, [(20, 0)]);
}
