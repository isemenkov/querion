use std::time::Instant;

use crate::common::{run, setup, state};
use proptest::prelude::*;
use querion_core::{Rope, Selection};
use querion_editor::{ClickKind, Editor, EditorError, Mode, Unit, cursor_position};

fn click(editor: &mut Editor, pos: usize, unit: Unit, kind: ClickKind) {
    let view = editor.focused();
    assert_eq!(editor.click(view, pos, unit, kind), Ok(true));
}

fn clicked(mode: Mode, before: &str, pos: usize, unit: Unit, kind: ClickKind) -> String {
    let mut editor = setup(mode, before);
    click(&mut editor, pos, unit, kind);
    assert_eq!(editor.mode(), mode);
    state(&editor)
}

fn dragged(mode: Mode, text: &str, press: usize, unit: Unit, to: &[usize]) -> String {
    let mut editor = setup(mode, &format!("#[|]#{text}"));
    let view = editor.focused();
    click(&mut editor, press, unit, ClickKind::Replace);
    for &pos in to {
        assert_eq!(editor.drag(view, pos).map(|_| ()), Ok(()));
    }
    state(&editor)
}

#[test]
fn a_click_places_the_cursor_of_the_mode() {
    let before = "#(o|)#ne #[t|]#wo\nthree";
    let r = ClickKind::Replace;
    let g = Unit::Grapheme;
    assert_eq!(
        clicked(Mode::Normal, before, 2, g, r),
        "on#[e|]# two\nthree"
    );
    assert_eq!(
        clicked(Mode::Select, before, 2, g, r),
        "on#[e|]# two\nthree"
    );
    assert_eq!(
        clicked(Mode::Insert, before, 2, g, r),
        "on#[|]#e two\nthree"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 7, g, r),
        "one tw#[o|]#\nthree"
    );
    assert_eq!(
        clicked(Mode::Insert, before, 7, g, r),
        "one two#[|]#\nthree"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 99, g, r),
        "one two\nthre#[e|]#"
    );
    assert_eq!(
        clicked(Mode::Normal, "#[o|]#ne\n\ntwo", 4, g, r),
        "one\n#[\n|]#two"
    );
}

#[test]
fn shift_extends_the_primary_and_alt_adds_a_cursor() {
    let before = "#(o|)#ne #[t|]#wo three";
    assert_eq!(
        clicked(Mode::Normal, before, 10, Unit::Grapheme, ClickKind::Extend),
        "#(o|)#ne #[two thr|]#ee"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 1, Unit::Grapheme, ClickKind::Extend),
        "#(o|)##[|ne t]#wo three"
    );
    assert_eq!(
        clicked(
            Mode::Insert,
            "one #[|]#two",
            1,
            Unit::Grapheme,
            ClickKind::Extend
        ),
        "o#[|ne ]#two"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 8, Unit::Grapheme, ClickKind::Add),
        "#(o|)#ne #(t|)#wo #[t|]#hree"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 0, Unit::Grapheme, ClickKind::Add),
        "#[o|]#ne #(t|)#wo three"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 9, Unit::Word, ClickKind::Add),
        "#(o|)#ne #(t|)#wo #[three|]#"
    );
}

#[test]
fn double_clicks_select_words_and_triple_clicks_lines() {
    let before = "#[|]#let x = foo.bar  baz;\nnext\nlast";
    let w = Unit::Word;
    let r = ClickKind::Replace;
    assert_eq!(
        clicked(Mode::Normal, before, 9, w, r),
        "let x = #[foo|]#.bar  baz;\nnext\nlast"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 11, w, r),
        "let x = foo#[.|]#bar  baz;\nnext\nlast"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 16, w, r),
        "let x = foo.bar#[  |]#baz;\nnext\nlast"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 20, w, r),
        "let x = foo.bar  baz#[;|]#\nnext\nlast"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 21, w, r),
        "let x = foo.bar  baz#[;|]#\nnext\nlast"
    );
    assert_eq!(
        clicked(Mode::Insert, before, 9, w, r),
        "let x = #[foo|]#.bar  baz;\nnext\nlast"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 25, Unit::Line, r),
        "let x = foo.bar  baz;\n#[next\n|]#last"
    );
    assert_eq!(
        clicked(Mode::Normal, before, 99, Unit::Line, r),
        "let x = foo.bar  baz;\nnext\n#[last|]#"
    );
}

#[test]
fn clicks_count_up_to_three_units_and_wrap() {
    let units: Vec<Unit> = (1..=7).map(Unit::of_clicks).collect();
    assert_eq!(
        units,
        [
            Unit::Grapheme,
            Unit::Word,
            Unit::Line,
            Unit::Grapheme,
            Unit::Word,
            Unit::Line,
            Unit::Grapheme
        ]
    );
}

#[test]
fn drags_extend_by_the_press_unit() {
    let text = "one two three\nfour five\nsix";
    assert_eq!(
        dragged(Mode::Normal, text, 1, Unit::Grapheme, &[5]),
        "o#[ne tw|]#o three\nfour five\nsix"
    );
    assert_eq!(
        dragged(Mode::Normal, text, 5, Unit::Grapheme, &[9, 1]),
        "o#[|ne tw]#o three\nfour five\nsix"
    );
    assert_eq!(
        dragged(Mode::Normal, text, 5, Unit::Grapheme, &[5]),
        "one t#[w|]#o three\nfour five\nsix"
    );
    assert_eq!(
        dragged(Mode::Insert, text, 5, Unit::Grapheme, &[2]),
        "on#[|e t]#wo three\nfour five\nsix"
    );
    assert_eq!(
        dragged(Mode::Normal, text, 5, Unit::Word, &[16]),
        "one #[two three\nfour|]# five\nsix"
    );
    assert_eq!(
        dragged(Mode::Normal, text, 5, Unit::Word, &[16, 1]),
        "#[|one two]# three\nfour five\nsix"
    );
    assert_eq!(
        dragged(Mode::Normal, text, 15, Unit::Line, &[1]),
        "#[|one two three\nfour five\n]#six"
    );
    assert_eq!(
        dragged(Mode::Normal, text, 1, Unit::Line, &[25]),
        "#[one two three\nfour five\nsix|]#"
    );
}

#[test]
fn a_shift_click_drag_keeps_the_old_anchor() {
    let mut editor = setup(Mode::Normal, "ab#[c|]#defgh");
    let view = editor.focused();
    click(&mut editor, 5, Unit::Grapheme, ClickKind::Extend);
    assert_eq!(editor.drag(view, 0), Ok(true));
    assert_eq!(state(&editor), "#[|abc]#defgh");
    assert_eq!(editor.drag(view, 6), Ok(true));
    assert_eq!(state(&editor), "ab#[cdefg|]#h");
}

#[test]
fn a_drag_keeps_the_other_ranges_and_ends_with_release() {
    let mut editor = setup(Mode::Normal, "#(a|)#bc def #[g|]#hi");
    let view = editor.focused();
    click(&mut editor, 9, Unit::Grapheme, ClickKind::Add);
    assert_eq!(editor.drag(view, 10), Ok(true));
    assert_eq!(state(&editor), "#(a|)#bc def #(g|)##[hi|]#");
    assert_eq!(editor.drag(view, 10), Ok(false));
    editor.release();
    assert_eq!(editor.drag(view, 4), Ok(false));
    assert_eq!(state(&editor), "#(a|)#bc def #(g|)##[hi|]#");
}

#[test]
fn a_drag_stops_when_the_text_changes_or_in_another_view() {
    let mut editor = setup(Mode::Normal, "#[a|]#bc def");
    let view = editor.focused();
    click(&mut editor, 1, Unit::Grapheme, ClickKind::Replace);
    let other = editor
        .open_view(editor.focused_view().document())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.drag(other, 3), Ok(false));
    assert_eq!(editor.focus(view), Ok(()));
    run(&mut editor, "delete_selection", 1, Instant::now());
    assert_eq!(editor.drag(view, 4), Ok(false));
    assert_eq!(state(&editor), "a#[c|]# def");
}

#[test]
fn a_click_focuses_its_view_and_ends_insert_typing() {
    let mut editor = setup(Mode::Insert, "#[|]#abc");
    let first = editor.focused();
    let now = Instant::now();
    assert_eq!(editor.insert_text("x", now), Ok(true));
    let second = editor
        .open_view(editor.focused_view().document())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.focused(), second);
    assert_eq!(
        editor.click(first, 2, Unit::Grapheme, ClickKind::Replace),
        Ok(true)
    );
    assert_eq!(editor.focused(), first);
    assert_eq!(editor.insert_text("y", now), Ok(true));
    run(&mut editor, "undo", 1, now);
    assert_eq!(state(&editor), "xa#[|]#bc");
}

#[test]
fn the_gutter_and_the_status_line_take_clicks() {
    let mut editor = setup(Mode::Normal, "#[o|]#ne\ntwo\nthree");
    let view = editor.focused();
    assert_eq!(editor.click_line(view, 1, ClickKind::Replace), Ok(true));
    assert_eq!(state(&editor), "one\n#[two\n|]#three");
    assert_eq!(editor.drag(view, 0), Ok(true));
    assert_eq!(state(&editor), "#[|one\ntwo\n]#three");
    assert_eq!(editor.click_line(view, 9, ClickKind::Replace), Ok(true));
    assert_eq!(state(&editor), "one\ntwo\n#[three|]#");
    let other = editor
        .open_view(editor.focused_view().document())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.focused(), other);
    assert_eq!(editor.click_status(view), Ok(true));
    assert_eq!(editor.focused(), view);
}

fn prompted(open: &str) -> Editor {
    let mut editor = editor_lines(40);
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 10, 80), Ok(()));
    run(&mut editor, open, 1, Instant::now());
    editor
}

#[test]
fn a_prompt_or_picker_refuses_clicks_but_not_the_wheel() {
    for open in ["command_mode", "buffer_picker"] {
        let mut editor = prompted(open);
        let view = editor.focused();
        let document = editor.focused_view().document();
        let before = editor.focused_view().selection().clone();
        assert_eq!(
            editor.click(view, 5, Unit::Grapheme, ClickKind::Replace),
            Ok(false),
            "{open}"
        );
        assert_eq!(editor.click_line(view, 2, ClickKind::Replace), Ok(false));
        assert_eq!(editor.drag(view, 7), Ok(false));
        assert_eq!(editor.click_status(view), Ok(false));
        assert_eq!(editor.click_tab(document), Ok(false));
        assert_eq!(editor.close_tab(document), Ok(false));
        assert_eq!(editor.focused_view().selection(), &before);
        assert_eq!(editor.scroll_view(view, 5), Ok(true), "{open}");
        assert_eq!(editor.focused_view().top(), 5);
        assert!(editor.prompt().is_some() || editor.picker().is_some());
    }
}

fn editor_lines(n: usize) -> Editor {
    let text = (0..n).fold(String::new(), |text, line| text + &format!("line {line}\n"));
    let mut editor = Editor::with_builtin_commands();
    let doc = editor.open_document(Rope::from_str(&text), None);
    editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    editor
}

fn place(editor: &Editor) -> (usize, usize, usize) {
    let text = editor.focused_document().text().slice(..);
    let pos = cursor_position(text, editor.focused_view().selection().primary());
    let line = text.char_to_line(pos);
    (
        editor.focused_view().top(),
        line,
        pos - text.line_to_char(line),
    )
}

#[test]
fn the_wheel_scrolls_and_the_cursor_follows_inside_the_scroll_off() {
    let mut editor = editor_lines(100);
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 10, 80), Ok(()));
    let at = editor.focused_document().text().line_to_char(2) + 5;
    assert_eq!(
        editor.set_selection(view, Selection::single(at, at + 1)),
        Ok(())
    );
    assert_eq!(editor.scroll_view(view, -3), Ok(false));
    assert_eq!(editor.scroll_view(view, 1), Ok(true));
    assert_eq!(place(&editor), (1, 4, 5));
    assert_eq!(editor.scroll_view(view, 3), Ok(true));
    assert_eq!(place(&editor), (4, 7, 5));
    assert_eq!(editor.scroll_view(view, -2), Ok(true));
    assert_eq!(place(&editor), (2, 7, 5));
    assert_eq!(editor.scroll_view(view, 1000), Ok(true));
    assert_eq!(place(&editor), (97, 100, 0));
    assert_eq!(editor.scroll_view(view, 1), Ok(false));
    assert_eq!(editor.scroll_view(view, -1000), Ok(true));
    assert_eq!(place(&editor), (0, 6, 5));
    let selection = editor.focused_view().selection().clone();
    assert_eq!(editor.set_selection(view, selection), Ok(()));
    assert_eq!(editor.focused_view().top(), 0);
}

#[test]
fn the_cursor_keeps_its_wanted_column_while_scrolling() {
    let text = "long line here\n".repeat(10) + "x\n" + &"long line here\n".repeat(30);
    let mut editor = Editor::with_builtin_commands();
    let doc = editor.open_document(Rope::from_str(&text), None);
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.set_view_size(view, 10, 80), Ok(()));
    let at = editor.focused_document().text().line_to_char(7) + 9;
    assert_eq!(
        editor.set_selection(view, Selection::single(at, at + 1)),
        Ok(())
    );
    assert_eq!(editor.scroll_view_to(view, 5), Ok(true));
    assert_eq!(place(&editor), (5, 8, 9));
    assert_eq!(editor.scroll_view_to(view, 7), Ok(true));
    assert_eq!(place(&editor), (7, 10, 0));
    assert_eq!(editor.scroll_view_to(view, 8), Ok(true));
    assert_eq!(place(&editor), (8, 11, 9));
    assert_eq!(editor.scroll_view_to(view, 0), Ok(true));
    assert_eq!(place(&editor), (0, 6, 9));
    run(&mut editor, "move_line_down", 1, Instant::now());
    assert_eq!(place(&editor), (1, 7, 9));
}

#[test]
fn scrolling_extends_in_select_mode_and_leaves_other_views() {
    let mut editor = editor_lines(50);
    let first = editor.focused();
    let other = editor
        .open_view(editor.focused_view().document())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.set_view_size(first, 10, 80), Ok(()));
    assert_eq!(editor.set_view_size(other, 10, 80), Ok(()));
    assert_eq!(editor.focus(first), Ok(()));
    editor.set_mode(Mode::Select);
    assert_eq!(editor.scroll_view(first, 2), Ok(true));
    let primary = editor.focused_view().selection().primary();
    assert_eq!(primary.anchor, 0);
    let rope = editor.focused_document().text().slice(..);
    assert_eq!(rope.char_to_line(cursor_position(rope, primary)), 5);
    assert_eq!(editor.view(other).map(querion_editor::View::top), Ok(0));
    assert_eq!(editor.scroll_view(other, 4), Ok(true));
    assert_eq!(editor.focused(), first);
    assert_eq!(editor.view(first).map(querion_editor::View::top), Ok(2));
    assert_eq!(editor.view(other).map(querion_editor::View::top), Ok(4));
}

#[test]
fn short_views_and_short_texts_scroll_within_reach() {
    let mut editor = editor_lines(4);
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 3, 80), Ok(()));
    assert_eq!(editor.scroll_view(view, 10), Ok(true));
    assert_eq!(place(&editor), (3, 4, 0));
    let mut editor = editor_lines(30);
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 1, 80), Ok(()));
    assert_eq!(editor.scroll_view(view, 5), Ok(true));
    assert_eq!(place(&editor), (5, 5, 0));
    let mut editor = editor_lines(30);
    let view = editor.focused();
    assert_eq!(editor.scroll_view_to(view, 12), Ok(true));
    assert_eq!(editor.focused_view().top(), 12);
}

#[test]
fn tabs_take_clicks_and_middle_clicks() {
    let mut editor = Editor::with_builtin_commands();
    let a = editor.open_document(Rope::from_str("a"), Some("/t/a".into()));
    let b = editor.open_document(Rope::from_str("b"), Some("/t/b".into()));
    assert_eq!(editor.show_document(a), Ok(()));
    assert_eq!(editor.click_tab(b), Ok(true));
    assert_eq!(editor.focused_view().document(), b);
    assert_eq!(editor.focused_view().jumps().entries().len(), 1);
    assert_eq!(editor.close_tab(a), Ok(true));
    assert!(editor.document(a).is_err());
    editor.set_mode(Mode::Insert);
    assert_eq!(editor.insert_text("x", Instant::now()), Ok(true));
    editor.set_mode(Mode::Normal);
    assert_eq!(editor.close_tab(b), Err(EditorError::Unsaved));
    assert!(editor.document(b).is_ok());
}

proptest! {
    #[test]
    fn a_scrolled_view_shows_its_primary_cursor(
        lines in 1..80_usize,
        height in 1..30_usize,
        start in 0..100_usize,
        steps in prop::collection::vec(-40..40_isize, 1..8),
        mode in prop::sample::select(vec![Mode::Normal, Mode::Select, Mode::Insert]),
    ) {
        let mut editor = editor_lines(lines);
        let view = editor.focused();
        prop_assert_eq!(editor.set_view_size(view, height, 80), Ok(()));
        let len = editor.focused_document().text().len_chars();
        let at = start.min(len);
        prop_assert_eq!(editor.set_selection(view, Selection::point(at)), Ok(()));
        editor.set_mode(mode);
        for step in steps {
            editor.scroll_view(view, step).unwrap_or_else(|err| panic!("{err}"));
            let top = editor.focused_view().top();
            let selection = editor.focused_view().selection().clone();
            prop_assert_eq!(editor.set_selection(view, selection), Ok(()));
            prop_assert_eq!(editor.focused_view().top(), top);
        }
    }
}

fn measured(cursor: Option<(f32, f32)>) -> querion_editor::FollowX {
    querion_editor::FollowX {
        cursor,
        width: 200.0,
        widest: 1000.0,
        cell: 10.0,
    }
}

fn left(editor: &Editor) -> f32 {
    editor.focused_view().left()
}

#[test]
fn a_moved_cursor_is_followed_sideways_once() {
    let mut editor = setup(Mode::Normal, "#[a|]#bc");
    let view = editor.focused();
    assert_eq!(
        editor.follow_x(view, measured(Some((500.0, 510.0)))),
        Ok(true)
    );
    assert_eq!(left(&editor), 340.0);
    assert_eq!(
        editor.follow_x(view, measured(Some((900.0, 910.0)))),
        Ok(false)
    );
    assert_eq!(left(&editor), 340.0);
    run(&mut editor, "move_char_right", 1, Instant::now());
    assert_eq!(
        editor.follow_x(view, measured(Some((900.0, 910.0)))),
        Ok(true)
    );
    assert_eq!(left(&editor), 740.0);
    assert_eq!(editor.set_view_size(view, 10, 20), Ok(()));
    assert_eq!(
        editor.follow_x(view, measured(Some((100.0, 110.0)))),
        Ok(true)
    );
    assert_eq!(left(&editor), 70.0);
    assert_eq!(editor.set_view_size(view, 10, 20), Ok(()));
    assert_eq!(
        editor.follow_x(view, measured(Some((900.0, 910.0)))),
        Ok(false)
    );
}

#[test]
fn the_wheel_scrolls_sideways_within_the_widest_line() {
    let mut editor = setup(Mode::Normal, "a#[b|]#c");
    let view = editor.focused();
    assert_eq!(editor.follow_x(view, measured(None)), Ok(false));
    assert_eq!(editor.scroll_view_x(view, -30.0), Ok(false));
    assert_eq!(left(&editor), 0.0);
    assert_eq!(editor.scroll_view_x(view, 300.0), Ok(true));
    assert_eq!(left(&editor), 300.0);
    assert_eq!(editor.scroll_view_x(view, 5000.0), Ok(true));
    assert_eq!(left(&editor), 810.0);
    assert_eq!(editor.scroll_view_x(view, 1.0), Ok(false));
    assert_eq!(editor.scroll_view_x_to(view, -4.0), Ok(true));
    assert_eq!(left(&editor), 0.0);
    assert_eq!(state(&editor), "a#[b|]#c");
    assert_eq!(
        editor.follow_x(view, measured(Some((10.0, 20.0)))),
        Ok(false)
    );
}

#[test]
fn a_view_followed_past_the_widest_line_scrolls_back_from_there() {
    let mut editor = setup(Mode::Normal, "#[a|]#bc");
    let view = editor.focused();
    let far = querion_editor::FollowX {
        widest: 100.0,
        ..measured(Some((990.0, 1000.0)))
    };
    assert_eq!(editor.follow_x(view, far), Ok(true));
    assert_eq!(left(&editor), 830.0);
    assert_eq!(editor.scroll_view_x(view, 10.0), Ok(false));
    assert_eq!(editor.scroll_view_x(view, -30.0), Ok(true));
    assert_eq!(left(&editor), 800.0);
}

#[test]
fn new_blocks_do_not_follow_a_view_scrolled_sideways() {
    let mut editor = setup(Mode::Normal, "#[a|]#bc\nd");
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 10, 20), Ok(()));
    assert_eq!(
        editor.follow_x(view, measured(Some((0.0, 10.0)))),
        Ok(false)
    );
    assert_eq!(editor.scroll_view_x(view, 300.0), Ok(true));
    let block = querion_editor::Block {
        line: 1,
        rows: vec![querion_editor::VirtualRow {
            text: "x".to_owned(),
            spans: Vec::new(),
            background: None,
            marks: Vec::new(),
            guides: Vec::new(),
        }],
    };
    assert_eq!(
        editor.set_blocks(view, querion_editor::BlockSource::Test, vec![block]),
        Ok(())
    );
    assert_eq!(
        editor.follow_x(view, measured(Some((0.0, 10.0)))),
        Ok(false)
    );
    assert_eq!(left(&editor), 300.0);
}

#[test]
fn a_drag_held_past_an_edge_extends_by_lines_to_the_column() {
    let mut editor = setup(Mode::Insert, "#[|]#aa\nbb\ncc\ndd\nee");
    let view = editor.focused();
    click(&mut editor, 10, Unit::Grapheme, ClickKind::Replace);
    assert_eq!(editor.drag_lines(view, -2, 1), Ok(true));
    assert_eq!(state(&editor), "aa\nb#[|b\ncc\nd]#d\nee");
    assert_eq!(editor.drag_lines(view, 10, 5), Ok(true));
    assert_eq!(
        state(&editor),
        "aa\nbb\ncc\nd#[d\nee|]#",
        "the last line's end"
    );
    assert_eq!(editor.drag_lines(view, -10, 0), Ok(true));
    assert_eq!(state(&editor), "#[|aa\nbb\ncc\nd]#d\nee");
    editor.release();
    assert_eq!(editor.drag_lines(view, 1, 0), Ok(false), "released");
}
