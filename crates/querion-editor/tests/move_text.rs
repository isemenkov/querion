use std::path::PathBuf;
use std::time::Instant;

use proptest::prelude::*;
use querion_core::{Rope, Selection};
use querion_editor::{Editor, EditorError, FileText, Invocation, Mode, Place, ReadOnly};

use crate::common::{case, case_n, file_editor, keys, parse, run, setup, state};

const N: Mode = Mode::Normal;
const S: Mode = Mode::Select;

const UP: &str = "move_text_up";
const DOWN: &str = "move_text_down";
const LEFT: &str = "move_text_left";
const RIGHT: &str = "move_text_right";

fn revisions(editor: &Editor) -> usize {
    editor.focused_document().history().revision_count()
}

fn moved(path: &str, before: &str, command: &str, after: &str) {
    let mut editor = file_editor(N, before, path);
    run(&mut editor, command, 1, Instant::now());
    assert_eq!(state(&editor), after, "{command} on {before:?}");
}

fn sql(before: &str, command: &str, after: &str) {
    moved("/a/main.sql", before, command, after);
}

fn json(before: &str, command: &str, after: &str) {
    moved("/a/data.json", before, command, after);
}

#[test]
fn lines_move_down_and_up() {
    case(N, "#[a|]#\nb\nc\n", DOWN, "b\n#[a|]#\nc\n");
    case(N, "a\n#[b|]#\nc\n", UP, "#[b|]#\na\nc\n");
    case(N, "a#[b|]#c\nd\n", DOWN, "d\na#[b|]#c\n");
    case_n(N, "#[a|]#\nb\nc\nd\n", DOWN, 2, "b\nc\n#[a|]#\nd\n");
    case_n(N, "a\nb\nc\n#[d|]#\n", UP, 2, "a\n#[d|]#\nb\nc\n");
}

#[test]
fn a_count_clamps_at_the_edge() {
    case_n(N, "#[a|]#\nb\nc\n", DOWN, 5, "b\nc\n#[a|]#\n");
    case_n(N, "a\nb\n#[c|]#\n", UP, 9, "#[c|]#\na\nb\n");
}

#[test]
fn nothing_changes_at_the_edge() {
    for (before, command) in [
        ("a\n#[b|]#\n", DOWN),
        ("#[a|]#\nb\n", UP),
        ("a\nb\n#[|]#", UP),
        ("a\nb\n#[|]#", DOWN),
        ("#[|]#", DOWN),
    ] {
        let editor = case(N, before, command, before);
        assert_eq!(revisions(&editor), 1, "{command} on {before:?}");
        assert!(editor.message().is_none(), "{command} on {before:?}");
    }
}

#[test]
fn selected_lines_move_as_a_block() {
    case(N, "#[a\nb\n|]#c\nd\n", DOWN, "c\n#[a\nb\n|]#d\n");
    case(N, "a\n#[b\nc\n|]#d\n", UP, "#[b\nc\n|]#a\nd\n");
    case(N, "a\n#[b\nc|]#\nd\n", UP, "#[b\nc|]#\na\nd\n");
}

#[test]
fn ranges_on_shared_or_touching_lines_move_together() {
    case(N, "#[a|]#b#(c|)#\nd\n", DOWN, "d\n#[a|]#b#(c|)#\n");
    case(N, "#[a|]#\n#(b|)#\nc\n", DOWN, "c\n#[a|]#\n#(b|)#\n");
    case(N, "a\n#[b|]#\n#(c|)#\n", UP, "#[b|]#\n#(c|)#\na\n");
}

#[test]
fn blocks_keep_their_distance_clamped_by_the_one_nearest_the_edge() {
    case_n(
        N,
        "#[a|]#\nb\n#(c|)#\nd\n",
        DOWN,
        3,
        "b\n#[a|]#\nd\n#(c|)#\n",
    );
    case_n(
        N,
        "a\nb\n#[c|]#\nd\n#(e|)#\nf\n",
        UP,
        2,
        "#[c|]#\na\n#(e|)#\nb\nd\nf\n",
    );
}

#[test]
fn the_last_line_without_a_break_keeps_the_text_without_one() {
    case(N, "a\n#[b|]#", UP, "#[b|]#\na");
    case(N, "#[a|]#\nb", DOWN, "b\n#[a|]#");
    case(N, "#[a\n|]#b", DOWN, "b\n#[a|]#");
    case(N, "é#[|\n\n]#é", DOWN, "é\n#[|é]#\n");
    case_n(N, "#[a|]#\nb\nc", DOWN, 2, "b\nc\n#[a|]#");
    case(N, "a\r\n#[b|]#", UP, "#[b|]#\r\na");
    case(N, "#[a|]#\r\nb\r\n", DOWN, "b\r\n#[a|]#\r\n");
}

#[test]
fn the_mode_and_select_ranges_stay() {
    let editor = case(S, "#[ab|]#\nc\n", DOWN, "c\n#[ab|]#\n");
    assert_eq!(editor.mode(), S);
    let editor = case(S, "a\n#[|bc]#\n", UP, "#[|bc]#\na\n");
    assert_eq!(editor.mode(), S);
}

#[test]
fn lines_reindent_into_and_out_of_blocks() {
    sql(
        "create table t (\n    a int,\n);\n#[b|]# int,\n",
        UP,
        "create table t (\n    a int,\n    #[b|]# int,\n);\n",
    );
    json("[\n  #[1|]#\n]\n", DOWN, "[\n]\n#[1|]#\n");
    json(
        "{\n  \"a\": [\n    1\n  ],\n#[  \"b\": [\n    2\n  ]\n|]#}\n",
        UP,
        "{\n  \"a\": [\n    1\n#[    \"b\": [\n      2\n    ]\n|]#  ],\n}\n",
    );
}

#[test]
fn closing_lines_take_one_level_less_only_for_their_own_closer() {
    sql(
        "create table t (\n    a int\n#[)|]#;\n",
        UP,
        "create table t (\n#[)|]#;\n    a int\n",
    );
    json(
        "{\n  \"a\": [\n    1\n  #[]|]#,\n  \"b\": 2\n}\n",
        DOWN,
        "{\n  \"a\": [\n    1\n  \"b\": 2\n  #[]|]#,\n}\n",
    );
}

#[test]
fn indentation_stays_without_a_tree() {
    case(N, "  #[a|]#\nb\n", DOWN, "b\n  #[a|]#\n");
    sql(
        "insert into t values (\n    'x\n#[y|]#\nz\nw'\n);\n",
        DOWN,
        "insert into t values (\n    'x\nz\n#[y|]#\nw'\n);\n",
    );
}

#[test]
fn tab_indented_files_indent_with_tabs() {
    sql(
        "create table t (\n\ta int,\n);\n#[b|]# int,\n",
        UP,
        "create table t (\n\ta int,\n\t#[b|]# int,\n);\n",
    );
}

#[test]
fn quick_moves_without_a_parse_reindent_as_with_one() {
    let start = "#[x|]#\n{\n  \"a\": [\n    1\n  ],\n  \"c\": 3\n}\n{}\n";
    let mut quick = file_editor(N, start, "/a/data.json");
    let mut parsed = file_editor(N, start, "/a/data.json");
    let mut states = Vec::new();
    for _ in 0..10 {
        run(&mut quick, DOWN, 1, Instant::now());
        run(&mut parsed, DOWN, 1, Instant::now());
        crate::common::parse_trees(&mut parsed);
        assert_eq!(state(&quick), state(&parsed));
        states.push(state(&quick));
    }
    assert_eq!(
        states[2],
        "{\n  \"a\": [\n    1\n    #[x|]#\n  ],\n  \"c\": 3\n}\n{}\n"
    );
    assert_eq!(
        states[4],
        "{\n  \"a\": [\n    1\n  ],\n  \"c\": 3\n  #[x|]#\n}\n{}\n"
    );
    assert_eq!(
        states[9],
        "{\n  \"a\": [\n    1\n  ],\n  \"c\": 3\n}\n{}\n#[x|]#\n"
    );
}

#[test]
fn a_cursor_indents_and_dedents_its_line() {
    case(N, "a#[b|]#c\n", RIGHT, "    a#[b|]#c\n");
    case_n(N, "#[a|]#\n", RIGHT, 2, "        #[a|]#\n");
    case(N, "      a#[b|]#\n", LEFT, "  a#[b|]#\n");
    case(N, "  a#[b|]#\n", LEFT, "a#[b|]#\n");
    case(N, "\ta#[b|]#\n", LEFT, "a#[b|]#\n");
    let editor = case(N, "a#[b|]#\n", LEFT, "a#[b|]#\n");
    assert_eq!(revisions(&editor), 1);
}

#[test]
fn a_selection_inside_a_line_moves_past_graphemes() {
    case(N, "#[ab|]# cd\n", RIGHT, " #[ab|]#cd\n");
    case_n(N, "#[ab|]# cd\n", RIGHT, 2, " c#[ab|]#d\n");
    case_n(N, "x #[ab|]#\n", LEFT, 5, "#[ab|]#x \n");
    case(N, "a #[|cd]#\n", LEFT, "a#[|cd]# \n");
    case(N, "#[ab|]#e\u{301}x\n", RIGHT, "e\u{301}#[ab|]#x\n");
    case(N, "#[ab|]#漢x\n", RIGHT, "漢#[ab|]#x\n");
    case(N, "#[ab|]##(cd|)#e\n", RIGHT, "e#[ab|]##(cd|)#\n");
    case_n(N, "#[ab|]# #(cd|)#\n", RIGHT, 3, " #[ab|]##(cd|)#\n");
}

#[test]
fn a_selection_at_the_line_edge_stays() {
    for (before, command) in [("a #[cd|]#\n", RIGHT), ("#[ab|]# c\n", LEFT)] {
        let editor = case(N, before, command, before);
        assert_eq!(revisions(&editor), 1, "{command} on {before:?}");
    }
}

#[test]
fn selected_lines_indent_and_dedent_skipping_blank_ones() {
    case(
        N,
        "#[a\n\n  \nb\n|]#c\n",
        RIGHT,
        "#[    a\n\n  \n    b\n|]#c\n",
    );
    case(N, "#[  a\n      b\n|]#c\n", LEFT, "#[a\n  b\n|]#c\n");
    case(N, "x#[a\nb|]#c\n", RIGHT, "    x#[a\n    b|]#c\n");
    case(N, "#[ab|]# #(c|)#\n", RIGHT, "    #[ab|]# #(c|)#\n");
}

#[test]
fn a_run_of_moves_undoes_in_one_step() {
    let mut editor = setup(N, "#[a|]#\nb\nc\nd\n");
    let now = Instant::now();
    for command in [DOWN, DOWN, RIGHT, UP] {
        run(&mut editor, command, 1, now);
    }
    assert_eq!(state(&editor), "b\n    #[a|]#\nc\nd\n");
    assert_eq!(revisions(&editor), 2);
    run(&mut editor, "undo", 1, now);
    assert_eq!(state(&editor), "#[a|]#\nb\nc\nd\n");
    run(&mut editor, "redo", 1, now);
    assert_eq!(state(&editor), "b\n    #[a|]#\nc\nd\n");
}

#[test]
fn a_selection_change_or_another_edit_starts_a_new_step() {
    let mut editor = setup(N, "#[a|]#b\nc\nd\n");
    let now = Instant::now();
    run(&mut editor, DOWN, 1, now);
    run(&mut editor, "move_char_right", 1, now);
    run(&mut editor, DOWN, 1, now);
    assert_eq!(state(&editor), "c\nd\na#[b|]#\n");
    run(&mut editor, "undo", 1, now);
    assert_eq!(state(&editor), "c\na#[b|]#\nd\n");
    let mut editor = setup(N, "#[a|]#b\nc\nd\n");
    run(&mut editor, DOWN, 1, now);
    run(&mut editor, "delete_selection", 1, now);
    run(&mut editor, UP, 1, now);
    assert_eq!(revisions(&editor), 4);
}

#[test]
fn a_save_or_a_mode_change_starts_a_new_step() {
    let mut editor = setup(N, "#[a|]#\nb\nc\nd\n");
    let now = Instant::now();
    run(&mut editor, DOWN, 1, now);
    let document = editor.focused_view().document();
    let revision = editor.focused_document().history().current();
    assert!(editor.mark_saved(document, revision).is_ok());
    run(&mut editor, DOWN, 1, now);
    assert_eq!(revisions(&editor), 3);
    editor.set_mode(S);
    editor.set_mode(N);
    run(&mut editor, DOWN, 1, now);
    assert_eq!(revisions(&editor), 4);
    run(&mut editor, "undo", 1, now);
    assert_eq!(state(&editor), "b\nc\n#[a|]#\nd\n");
}

#[test]
fn views_do_not_join_each_others_moves() {
    let mut editor = setup(N, "#[a|]#\nb\nc\nd\n");
    let now = Instant::now();
    let first = editor.focused();
    let document = editor.focused_view().document();
    run(&mut editor, DOWN, 1, now);
    let second = editor
        .open_view(document)
        .unwrap_or_else(|err| panic!("{err}"));
    let (_, selection) = parse("b\na\nc\n#[d|]#\n");
    assert!(editor.set_selection(second, selection).is_ok());
    run(&mut editor, UP, 1, now);
    assert_eq!(revisions(&editor), 3);
    assert!(editor.focus(first).is_ok());
    run(&mut editor, DOWN, 1, now);
    assert_eq!(revisions(&editor), 4);
}

#[test]
fn read_only_documents_refuse_the_move() {
    let mut editor = Editor::with_builtin_commands();
    let file = FileText {
        read_only: Some(ReadOnly::Binary),
        ..FileText::new(Rope::from_str("a\nb\n"))
    };
    editor.open_file(PathBuf::from("/a/b.bin"), file, Place::Focused);
    for command in [UP, DOWN, LEFT, RIGHT] {
        let out = editor.run(command, Invocation::new(Instant::now()));
        assert!(matches!(out, Err(EditorError::ReadOnly(_))), "{command}");
    }
}

#[test]
fn the_default_keys_move_text_in_normal_and_select_mode() {
    let mut editor = file_editor(N, "#[a|]#\nb\nc\n", "/a/notes.txt");
    keys(&mut editor, "A-j");
    assert_eq!(state(&editor), "b\n#[a|]#\nc\n");
    keys(&mut editor, "A-l");
    assert_eq!(state(&editor), "b\n    #[a|]#\nc\n");
    keys(&mut editor, "A-h A-k");
    assert_eq!(state(&editor), "#[a|]#\nb\nc\n");
    keys(&mut editor, "v j A-j");
    assert_eq!(state(&editor), "c\n#[a\nb|]#\n");
    assert_eq!(editor.mode(), S);
}

fn line_text() -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(vec!["a", "b", " ", "\t", "é"]), 0..4)
        .prop_map(|parts| parts.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn vertical_moves_permute_lines_and_undo_restores(
        lines in prop::collection::vec(line_text(), 1..8),
        final_break in any::<bool>(),
        seeds in prop::collection::vec((any::<usize>(), any::<usize>()), 1..4),
        moves in prop::collection::vec((any::<bool>(), 1..4_usize), 1..8),
    ) {
        let mut text = lines.join("\n");
        if final_break {
            text.push('\n');
        }
        let rope = Rope::from_str(&text);
        let len = rope.len_chars();
        let ranges = seeds
            .iter()
            .map(|&(a, b)| querion_core::Range::new(a % (len + 1), b % (len + 1)))
            .collect();
        let selection = Selection::new(ranges, 0)?;
        let mut editor = setup(N, "#[|]#");
        let document = editor.open_document(rope, None);
        let view = editor.open_view(document)?;
        editor.set_selection(view, selection)?;
        let now = Instant::now();
        for (down, count) in moves {
            run(&mut editor, if down { DOWN } else { UP }, count, now);
            let moved = editor.focused_document().text().to_string();
            let mut before: Vec<&str> = text.split('\n').collect();
            let mut after: Vec<&str> = moved.split('\n').collect();
            before.sort_unstable();
            after.sort_unstable();
            prop_assert_eq!(before, after);
        }
        prop_assert!(revisions(&editor) <= 2);
        while editor.undo(view)? {}
        prop_assert_eq!(editor.focused_document().text().to_string(), text);
    }
}
