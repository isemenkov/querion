use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use crate::common::{case, case_n, file_editor, parse, print, run, setup, state};
use proptest::prelude::*;
use querion_config::{Key, KeyCode, Modifiers};
use querion_core::grapheme::{is_grapheme_boundary, next_grapheme_boundary, snap_to_grapheme_prev};
use querion_core::position::line_content_len;
use querion_core::search::escape;
use querion_core::{DEFAULT_PAUSE, Range, Rope, Selection};
use querion_editor::{
    Editor, EditorError, Invocation, KeyPress, Mode, PromptKind, Scope, commands,
};

const N: Mode = Mode::Normal;
const I: Mode = Mode::Insert;

const NAMES: [&str; 255] = [
    "move_char_left",
    "move_char_right",
    "move_line_down",
    "move_line_up",
    "move_text_up",
    "move_text_down",
    "move_text_left",
    "move_text_right",
    "goto_line_start",
    "goto_line_end",
    "insert_mode",
    "append_mode",
    "open_below",
    "normal_mode",
    "select_mode",
    "delete_selection",
    "delete_selection_noyank",
    "extend_line_below",
    "select_all",
    "yank",
    "paste_after",
    "paste_before",
    "replace_with_yanked",
    "yank_to_clipboard",
    "paste_clipboard_after",
    "paste_clipboard_before",
    "insert_register",
    "exp_snippets_next",
    "exp_snippets_prev",
    "exp_snippets_end",
    "ssh_connect",
    "ssh_reconnect",
    "hex_toggle",
    "database_open",
    "database_connect",
    "database_bind",
    "database_docker",
    "database_docker_save",
    "database_add",
    "database_edit",
    "database_export",
    "database_remove",
    "database_config",
    "database_statement",
    "database_tree",
    "database_tree_rows",
    "database_tree_console",
    "database_tree_copy_name",
    "database_tree_ddl",
    "database_tree_refresh",
    "database_tree_system",
    "database_tree_all",
    "database_more",
    "database_cancel",
    "database_disconnect",
    "database_restart",
    "database_console",
    "database_attach",
    "database_run",
    "database_run_all",
    "database_pin",
    "database_commit",
    "database_rollback",
    "database_commit_mode",
    "database_forget_password",
    "database_cell_next",
    "database_cell_prev",
    "database_cell_down",
    "database_cell_up",
    "database_row_select",
    "database_column_select",
    "database_copy_tsv",
    "database_copy_csv",
    "database_copy_tsv_with_header",
    "database_copy_csv_with_header",
    "database_show_cell",
    "database_column_fit",
    "database_column_widen",
    "database_column_narrow",
    "delete_char_backward",
    "delete_char_forward",
    "insert_newline",
    "insert_tab",
    "undo",
    "redo",
    "write",
    "command_mode",
    "command_palette",
    "completion",
    "collapse_selection",
    "flip_selections",
    "keep_primary_selection",
    "remove_primary_selection",
    "rotate_selections_forward",
    "rotate_selections_backward",
    "copy_selection_on_next_line",
    "copy_selection_on_prev_line",
    "split_selection_on_newline",
    "move_next_word_start",
    "move_prev_word_start",
    "move_next_word_end",
    "move_next_long_word_start",
    "move_prev_long_word_start",
    "move_next_long_word_end",
    "find_next_char",
    "till_next_char",
    "find_prev_char",
    "till_prev_char",
    "goto_next_diagnostic",
    "goto_next_paragraph",
    "goto_prev_diagnostic",
    "open_diagnostic_docs",
    "copy_diagnostic",
    "goto_prev_paragraph",
    "hover",
    "goto_definition",
    "goto_declaration",
    "goto_type_definition",
    "goto_implementation",
    "goto_references",
    "rename_symbol",
    "code_action",
    "format",
    "format_selections",
    "goto_file_start",
    "goto_line",
    "goto_last_line",
    "match_brackets",
    "page_down",
    "page_up",
    "page_cursor_half_down",
    "page_cursor_half_up",
    "goto_window_top",
    "goto_window_center",
    "goto_window_bottom",
    "goto_first_nonwhitespace",
    "repeat_last_motion",
    "change_selection",
    "change_selection_noyank",
    "search",
    "rsearch",
    "search_next",
    "search_prev",
    "search_selection_detect_word_boundaries",
    "search_selection",
    "select_regex",
    "split_selection",
    "keep_selections",
    "remove_selections",
    "expand_selection",
    "shrink_selection",
    "signature_help",
    "select_node_label",
    "select_textobject_inner",
    "select_textobject_around",
    "surround_add",
    "surround_delete",
    "surround_replace",
    "file_picker",
    "buffer_picker",
    "picker_resume",
    "global_search",
    "file_explorer_in_current_buffer_directory",
    "file_explorer",
    "git_log",
    "git_log_refresh",
    "git_log_branches",
    "git_log_filter",
    "git_log_details",
    "git_log_copy_hash",
    "git_log_order",
    "git_log_switch",
    "git_log_files",
    "git_log_reword",
    "goto_next_change",
    "goto_prev_change",
    "goto_first_change",
    "goto_last_change",
    "git_select_hunk",
    "git_revert_hunk",
    "git_stage_hunk",
    "git_unstage_hunk",
    "git_diff_toggle",
    "git_status",
    "git_commit",
    "git_commit_amend",
    "git_push",
    "git_pull",
    "git_fetch",
    "git_cancel",
    "git_switch",
    "git_branch_create",
    "git_conflict_next",
    "git_conflict_prev",
    "git_conflict_ours",
    "git_conflict_theirs",
    "git_conflict_base",
    "git_conflict_both",
    "git_conflict_both_reverse",
    "git_continue",
    "git_abort",
    "project_picker",
    "dashboard",
    "buffer_next",
    "buffer_previous",
    "buffer_close",
    "copy_location",
    "vsplit",
    "hsplit",
    "wclose",
    "wonly",
    "new_window",
    "rotate_view",
    "jump_view_left",
    "jump_view_down",
    "jump_view_up",
    "jump_view_right",
    "jump_backward",
    "jump_forward",
    "save_selection",
    "set_mark",
    "goto_mark",
    "jump_picker",
    "marks_picker",
    "goto_label",
    "toggle_left_dock",
    "toggle_right_dock",
    "toggle_bottom_dock",
    "toggle_soft_wrap",
    "toggle_code_blocks",
    "toggle_inline_diagnostics",
    "toggle_color_preview",
    "problems_panel",
    "locations_panel",
    "lsp_messages",
    "next_location",
    "prev_location",
    "grow_dock",
    "shrink_dock",
    "panel_down",
    "panel_up",
    "panel_first",
    "panel_last",
    "panel_page_down",
    "panel_page_up",
    "panel_expand",
    "panel_collapse",
    "panel_open",
    "panel_filter",
    "panel_next_tab",
    "panel_prev_tab",
    "panel_close",
    "panel_leave",
    "symbol_picker",
    "workspace_symbol_picker",
];

/// The commands that run from a panel too; every other one edits or
/// moves in the text.
const GLOBAL: [&str; 108] = [
    "ssh_connect",
    "ssh_reconnect",
    "database_open",
    "database_connect",
    "database_bind",
    "database_docker",
    "database_docker_save",
    "database_add",
    "database_edit",
    "database_export",
    "database_remove",
    "database_config",
    "database_statement",
    "database_tree",
    "database_tree_rows",
    "database_tree_console",
    "database_tree_copy_name",
    "database_tree_ddl",
    "database_tree_refresh",
    "database_tree_system",
    "database_tree_all",
    "database_more",
    "database_cancel",
    "database_disconnect",
    "database_restart",
    "database_console",
    "database_attach",
    "database_run",
    "database_run_all",
    "database_pin",
    "database_commit",
    "database_rollback",
    "database_commit_mode",
    "database_forget_password",
    "write",
    "command_mode",
    "global_search",
    "file_picker",
    "buffer_picker",
    "project_picker",
    "picker_resume",
    "file_explorer_in_current_buffer_directory",
    "file_explorer",
    "git_log",
    "git_log_refresh",
    "git_log_branches",
    "git_log_filter",
    "git_log_details",
    "git_log_copy_hash",
    "git_log_order",
    "git_log_switch",
    "git_log_files",
    "git_log_reword",
    "git_status",
    "git_commit",
    "git_commit_amend",
    "git_push",
    "git_pull",
    "git_fetch",
    "git_cancel",
    "git_switch",
    "git_branch_create",
    "git_continue",
    "git_abort",
    "dashboard",
    "buffer_next",
    "buffer_previous",
    "command_palette",
    "vsplit",
    "hsplit",
    "wclose",
    "wonly",
    "new_window",
    "rotate_view",
    "jump_view_left",
    "jump_view_down",
    "jump_view_up",
    "jump_view_right",
    "jump_picker",
    "marks_picker",
    "toggle_left_dock",
    "toggle_right_dock",
    "toggle_bottom_dock",
    "toggle_soft_wrap",
    "toggle_code_blocks",
    "toggle_inline_diagnostics",
    "toggle_color_preview",
    "problems_panel",
    "locations_panel",
    "lsp_messages",
    "next_location",
    "prev_location",
    "grow_dock",
    "shrink_dock",
    "panel_down",
    "panel_up",
    "panel_first",
    "panel_last",
    "panel_page_down",
    "panel_page_up",
    "panel_expand",
    "panel_collapse",
    "panel_open",
    "panel_filter",
    "panel_next_tab",
    "panel_prev_tab",
    "panel_close",
    "panel_leave",
];

const PICKERS: [&str; 14] = [
    "database_connect",
    "database_console",
    "database_attach",
    "database_add",
    "database_edit",
    "database_remove",
    "file_picker",
    "global_search",
    "buffer_picker",
    "project_picker",
    "command_palette",
    "jump_picker",
    "marks_picker",
    "picker_resume",
];

const MARKS: [&str; 2] = ["set_mark", "goto_mark"];

const MARK_CHARS: [char; 4] = ['a', 'b', 'Z', '1'];

const SPOT_PICKERS: [&str; 2] = ["jump_picker", "marks_picker"];

const PICKER_KEYS: [&str; 25] = [
    "a",
    "down",
    "up",
    "tab",
    "S-tab",
    "A-a",
    "A-p",
    "S-down",
    "S-up",
    "S-pagedown",
    "C-up",
    "C-down",
    "pagedown",
    "backspace",
    "C-w",
    "left",
    "C-u",
    "x",
    "A-r",
    "A-c",
    "A-w",
    "A-f",
    ">",
    "/",
    "?",
];

const PATTERN_PROMPTS: [&str; 6] = [
    "search",
    "rsearch",
    "select_regex",
    "split_selection",
    "keep_selections",
    "remove_selections",
];

const FINDS: [&str; 4] = [
    "find_next_char",
    "till_next_char",
    "find_prev_char",
    "till_prev_char",
];

const FIND_CHARS: [char; 8] = ['a', 'Z', ' ', '\n', '\t', '\u{e9}', 'e', '('];

const OBJECTS: [&str; 2] = ["select_textobject_inner", "select_textobject_around"];

const SURROUNDS: [&str; 3] = ["surround_add", "surround_delete", "surround_replace"];

const SURROUND_CHARS: [char; 9] = ['(', ')', '{', '"', '*', 'm', 't', 'a', ' '];

const OBJECT_CHARS: [char; 10] = ['w', 'W', 'p', '(', ')', '"', 'm', '<', 'f', 'x'];

const STEP: Duration = Duration::from_millis(10);

fn revisions(editor: &Editor) -> usize {
    editor.focused_document().history().revision_count()
}

fn insert_text(editor: &mut Editor, text: &str, now: Instant) -> bool {
    editor
        .insert_text(text, now)
        .unwrap_or_else(|err| panic!("{err}"))
}

#[test]
fn notation_round_trips() {
    for marked in [
        "#[|]#",
        "a#[b|]#c",
        "a#[|bc]#d",
        "#(|)#a#[b|]##(c|)#",
        "#(|)##[a|]#",
        "e\u{301}#[\r\n|]#|",
    ] {
        let (text, selection) = parse(marked);
        assert_eq!(print(&text, &selection), marked);
    }
}

#[test]
fn notation_reads_ranges() {
    let (text, selection) = parse("a#(|bc)#d#[e|]##(|)#");
    assert_eq!(text, "abcde");
    assert_eq!(
        selection.ranges(),
        [Range::new(3, 1), Range::new(4, 5), Range::point(5)]
    );
    assert_eq!(selection.primary_index(), 1);
    let (text, selection) = parse("a|#[|]#");
    assert_eq!((text.as_str(), selection), ("a|", Selection::point(2)));
}

#[test]
#[should_panic(expected = "no |")]
fn notation_needs_a_head() {
    parse("#[a]#");
}

#[test]
#[should_panic(expected = "not at an edge")]
fn notation_head_at_an_edge() {
    parse("#[a|b]#");
}

#[test]
#[should_panic(expected = "no primary")]
fn notation_needs_a_primary() {
    parse("#(a|)#");
}

#[test]
#[should_panic(expected = "two primary")]
fn notation_one_primary() {
    parse("#[a|]##[b|]#");
}

#[test]
#[should_panic(expected = "unclosed")]
fn notation_closes_ranges() {
    parse("#[a|");
}

#[test]
#[should_panic(expected = "two |")]
fn notation_one_head() {
    parse("#[|a|]#");
}

#[test]
fn builtin_commands_are_registered_once() {
    let editor = Editor::with_builtin_commands();
    let names: BTreeSet<_> = commands::builtin().map(|c| c.name).collect();
    assert_eq!(names, NAMES.into_iter().collect());
    assert_eq!(editor.registry().len(), NAMES.len());
    for command in commands::builtin() {
        assert!(!command.doc.is_empty(), "{}", command.name);
        assert!(editor.registry().get(command.name).is_some());
        let scope = if GLOBAL.contains(&command.name) {
            Scope::Global
        } else {
            Scope::Text
        };
        assert_eq!(command.scope, scope, "{}", command.name);
    }
    assert!(Editor::new().registry().is_empty());
}

#[test]
fn char_left_and_right() {
    let cases = [
        ("a#[b|]#c", "move_char_left", "#[a|]#bc"),
        ("#[a|]#bc", "move_char_left", "#[a|]#bc"),
        ("a\n#[b|]#", "move_char_left", "a\n#[b|]#"),
        ("a#[b|]#c", "move_char_right", "ab#[c|]#"),
        ("ab#[c|]#\nd", "move_char_right", "ab#[c|]#\nd"),
        ("e\u{301}#[x|]#", "move_char_left", "#[e\u{301}|]#x"),
        (
            "#[a|]#e\u{301}\u{1f469}\u{200d}\u{1f4bb}\u{1f1fa}\u{1f1e6}",
            "move_char_right",
            "a#[e\u{301}|]#\u{1f469}\u{200d}\u{1f4bb}\u{1f1fa}\u{1f1e6}",
        ),
        (
            "ae\u{301}#[\u{1f469}\u{200d}\u{1f4bb}|]#\u{1f1fa}\u{1f1e6}",
            "move_char_right",
            "ae\u{301}\u{1f469}\u{200d}\u{1f4bb}#[\u{1f1fa}\u{1f1e6}|]#",
        ),
        ("a\n#[\n|]#b", "move_char_left", "a\n#[\n|]#b"),
        ("a\n#[\n|]#b", "move_char_right", "a\n#[\n|]#b"),
        ("a\n#[|]#", "move_char_left", "a\n#[|]#"),
        ("a#[b|]#c\nd#(e|)#", "move_char_left", "#[a|]#bc\n#(d|)#e"),
        ("#[a|]#b\n#(c|)#d", "move_char_right", "a#[b|]#\nc#(d|)#"),
    ];
    for (before, command, after) in cases {
        case(N, before, command, after);
    }
    case_n(N, "abc#[d|]#", "move_char_left", 3, "#[a|]#bcd");
    case_n(
        N,
        "#[a|]#e\u{301}\u{1f469}\u{200d}\u{1f4bb}\u{1f1fa}\u{1f1e6}",
        "move_char_right",
        3,
        "ae\u{301}\u{1f469}\u{200d}\u{1f4bb}#[\u{1f1fa}\u{1f1e6}|]#",
    );
    case_n(N, "#[a|]#bc", "move_char_right", 9, "ab#[c|]#");
    case(I, "a#[|]#b", "move_char_right", "ab#[|]#");
    case(I, "ab#[|]#\nc", "move_char_right", "ab#[|]#\nc");
    case(I, "a\n#[|]#b", "move_char_left", "a\n#[|]#b");
}

#[test]
fn line_down_and_up() {
    let cases = [
        ("a#[b|]#c\ndef", "move_line_down", "abc\nd#[e|]#f"),
        ("abc\nd#[e|]#f", "move_line_up", "a#[b|]#c\ndef"),
        ("ab#[c|]#\nd", "move_line_down", "abc\n#[d|]#"),
        ("a#[b|]#\n\nc", "move_line_down", "ab\n#[\n|]#c"),
        ("ab\n#[\n|]#cd", "move_line_down", "ab\n\n#[c|]#d"),
        ("ab\n#[\n|]#cd", "move_line_up", "#[a|]#b\n\ncd"),
        ("a#[b|]#\nc", "move_line_up", "a#[b|]#\nc"),
        ("ab\nc#[d|]#", "move_line_down", "ab\nc#[d|]#"),
        ("a#[b|]#\n", "move_line_down", "ab\n#[|]#"),
        ("ab\n#[|]#", "move_line_up", "#[a|]#b\n"),
        ("ab\n#[|]#", "move_line_down", "ab\n#[|]#"),
        ("a#[b|]#\r\ncd", "move_line_down", "ab\r\nc#[d|]#"),
        ("ab\r#[c|]#d", "move_line_up", "#[a|]#b\rcd"),
        ("ab\r\n#[\r\n|]#c", "move_line_up", "#[a|]#b\r\n\r\nc"),
        ("e\u{301}#[x|]#\nab", "move_line_down", "e\u{301}x\na#[b|]#"),
        (
            "a#[b|]#\n\u{4e2d}\u{4e2d}",
            "move_line_down",
            "ab\n\u{4e2d}#[\u{4e2d}|]#",
        ),
        (
            "#[a|]#b\n#(c|)#d\ne",
            "move_line_down",
            "ab\n#[c|]#d\n#(e|)#",
        ),
        ("ab\n#[c|]#d\n#(e|)#", "move_line_up", "#[a|]#b\n#(c|)#d\ne"),
        ("#[a|]#\n#(b|)#", "move_line_down", "a\n#[b|]#"),
    ];
    for (before, command, after) in cases {
        case(N, before, command, after);
    }
    case_n(N, "#[a|]#\nb\nc\nd", "move_line_down", 2, "a\nb\n#[c|]#\nd");
    case_n(N, "a\nb\nc\n#[d|]#", "move_line_up", 9, "#[a|]#\nb\nc\nd");
    case(I, "ab#[|]#\ncde", "move_line_down", "ab\ncd#[|]#e");
    case(I, "abc\nab#[|]#", "move_line_up", "ab#[|]#c\nab");
    case(I, "abc#[|]#\nx", "move_line_down", "abc\nx#[|]#");
}

#[test]
fn line_start_and_end() {
    let cases = [
        ("ab#[c|]#", "goto_line_start", "#[a|]#bc"),
        ("#[a|]#bc\nd", "goto_line_end", "ab#[c|]#\nd"),
        ("a\n#[\n|]#b", "goto_line_start", "a\n#[\n|]#b"),
        ("a\n#[\n|]#b", "goto_line_end", "a\n#[\n|]#b"),
        ("a\n#[b|]#cd", "goto_line_end", "a\nbc#[d|]#"),
        ("a\nbc#[d|]#", "goto_line_start", "a\n#[b|]#cd"),
        ("a\n#[|]#", "goto_line_start", "a\n#[|]#"),
        ("a\n#[|]#", "goto_line_end", "a\n#[|]#"),
        ("#[a|]#e\u{301}\r\n", "goto_line_end", "a#[e\u{301}|]#\r\n"),
        ("a#[b|]#\nc#(d|)#", "goto_line_start", "#[a|]#b\n#(c|)#d"),
        ("#[a|]#b\n#(c|)#d", "goto_line_end", "a#[b|]#\nc#(d|)#"),
    ];
    for (before, command, after) in cases {
        case(N, before, command, after);
    }
    case(I, "#[|]#ab\nc", "goto_line_end", "ab#[|]#\nc");
    case(I, "ab#[|]#\nc", "goto_line_start", "#[|]#ab\nc");
}

#[test]
fn insert_and_append() {
    let cases = [
        ("a#[b|]#c", "insert_mode", "a#[|]#bc"),
        ("a#[b|]#c", "append_mode", "ab#[|]#c"),
        ("a#[b|]#\nc", "append_mode", "ab#[|]#\nc"),
        ("a\n#[\n|]#b", "insert_mode", "a\n#[|]#\nb"),
        ("a\n#[\n|]#b", "append_mode", "a\n#[|]#\nb"),
        ("a\n#[\r\n|]#b", "append_mode", "a\n#[|]#\r\nb"),
        ("a\n#[|]#", "append_mode", "a\n#[|]#"),
        ("#[|]#", "insert_mode", "#[|]#"),
        ("#[|]#", "append_mode", "#[|]#"),
        ("#[e\u{301}|]#x", "append_mode", "e\u{301}#[|]#x"),
        ("#[a|]#b#(c|)#", "insert_mode", "#[|]#ab#(|)#c"),
        ("#[a|]#b#(c|)#", "append_mode", "a#[|]#bc#(|)#"),
    ];
    for (before, command, after) in cases {
        let editor = case(N, before, command, after);
        assert_eq!(editor.mode(), I, "{command} on {before:?}");
    }
}

#[test]
fn open_below() {
    let cases = [
        ("a#[b|]#\ncd", "ab\n#[|]#\ncd"),
        ("a\nb#[c|]#", "a\nbc\n#[|]#"),
        ("#[|]#", "\n#[|]#"),
        ("#[a|]#\r\nb", "a\r\n#[|]#\r\nb"),
        ("a\n#[\n|]#b", "a\n\n#[|]#\nb"),
        ("#[a|]##(b|)#", "ab\n#[|]#"),
        ("#[a|]#b\n#(c|)#d", "ab\n#[|]#\ncd\n#(|)#"),
    ];
    for (before, after) in cases {
        let editor = case(N, before, "open_below", after);
        assert_eq!(editor.mode(), I);
    }
}

#[test]
fn open_below_and_typing_are_one_undo_step() {
    let mut editor = setup(N, "#[a|]#b\n#(c|)#d");
    let now = Instant::now();
    run(&mut editor, "open_below", 1, now);
    assert!(insert_text(&mut editor, "x", now + STEP));
    run(&mut editor, "normal_mode", 1, now + STEP);
    assert_eq!(state(&editor), "ab\n#[x|]#\ncd\n#(x|)#");
    assert_eq!(revisions(&editor), 2);
    run(&mut editor, "undo", 1, now + STEP);
    assert_eq!(state(&editor), "#[a|]#b\n#(c|)#d");
}

#[test]
fn normal_mode_leaves_the_line_break_only() {
    let cases = [
        ("a#[|]#bc", "a#[b|]#c"),
        ("#[|]#ab", "#[a|]#b"),
        ("ab#[|]#\nc", "a#[b|]#\nc"),
        ("ab#[|]#", "a#[b|]#"),
        ("a\n#[|]#\nb", "a\n#[\n|]#b"),
        ("a\r\n#[|]#\r\nb", "a\r\n#[\r\n|]#b"),
        ("a\n#[|]#", "a\n#[|]#"),
        ("#[|]#", "#[|]#"),
        ("e\u{301}#[|]#", "#[e\u{301}|]#"),
        ("#[|]#ab#(|)#c", "#[a|]#b#(c|)#"),
        ("a#[b|]#c", "a#[b|]#c"),
    ];
    for (before, after) in cases {
        let editor = case(I, before, "normal_mode", after);
        assert_eq!(editor.mode(), N);
    }
}

#[test]
fn insert_then_normal_is_identity() {
    for marked in ["a#[b|]#c", "ab#[c|]#", "a\n#[\n|]#b", "a\n#[|]#", "#[|]#"] {
        let mut editor = setup(N, marked);
        run(&mut editor, "insert_mode", 1, Instant::now());
        run(&mut editor, "normal_mode", 1, Instant::now());
        assert_eq!(state(&editor), marked);
    }
}

#[test]
fn append_type_and_leave() {
    for (before, after) in [
        ("a#[b|]#c", "abxy#[c|]#"),
        ("a#[b|]#\nd", "abx#[y|]#\nd"),
        ("a#[b|]#", "abx#[y|]#"),
    ] {
        let mut editor = setup(N, before);
        let now = Instant::now();
        run(&mut editor, "append_mode", 1, now);
        assert!(insert_text(&mut editor, "xy", now));
        run(&mut editor, "normal_mode", 1, now);
        assert_eq!(state(&editor), after);
    }
}

#[test]
fn delete_selection() {
    let cases = [
        ("a#[b|]#c", "a#[c|]#"),
        ("a#[\u{1f469}\u{200d}\u{1f4bb}|]#c", "a#[c|]#"),
        ("a\n#[\n|]#b", "a\n#[b|]#"),
        ("a\n#[\r\n|]#b", "a\n#[b|]#"),
        ("a#[b|]#", "#[a|]#"),
        ("a#[b|]#\nc", "#[a|]#\nc"),
        ("#[a|]#", "#[|]#"),
        ("#[a|]#b#(c|)#d", "#[b|]##(d|)#"),
        ("#[a|]##(b|)#c", "#[c|]#"),
    ];
    for (before, after) in cases {
        let editor = case(N, before, "delete_selection", after);
        assert_eq!(revisions(&editor), 2);
        assert_eq!(editor.focused_document().version(), 1);
    }
    for unchanged in ["a\n#[|]#", "#[|]#"] {
        let editor = case(N, unchanged, "delete_selection", unchanged);
        assert_eq!(revisions(&editor), 1);
        assert_eq!(editor.focused_document().version(), 0);
    }
}

#[test]
fn backspace_and_delete() {
    let cases = [
        ("ab#[|]#c", "delete_char_backward", "a#[|]#c"),
        ("a#[|]#bc", "delete_char_forward", "a#[|]#c"),
        ("a\r\n#[|]#b", "delete_char_backward", "a#[|]#b"),
        ("a#[|]#\r\nb", "delete_char_forward", "a#[|]#b"),
        ("ae\u{301}#[|]#", "delete_char_backward", "a#[|]#"),
        ("#[|]#\u{1f1fa}\u{1f1e6}a", "delete_char_forward", "#[|]#a"),
        ("\re#[|]#\n", "delete_char_backward", "\n#[|]#\n"),
        ("\r#[|]#e\n", "delete_char_forward", "\n#[|]#\n"),
        ("a#[|]#bc#(|)#", "delete_char_backward", "#[|]#b#(|)#"),
        ("#[|]#ab#(|)#c", "delete_char_forward", "#[|]#b#(|)#"),
        ("ab#[|]##(c|)#", "delete_char_backward", "a#[|]#c"),
    ];
    for (before, command, after) in cases {
        let editor = case(I, before, command, after);
        assert_eq!(revisions(&editor), 2, "{command} on {before:?}");
    }
    for (unchanged, command) in [
        ("#[|]#ab", "delete_char_backward"),
        ("ab#[|]#", "delete_char_forward"),
        ("#[|]#", "delete_char_forward"),
    ] {
        let editor = case(I, unchanged, command, unchanged);
        assert_eq!(revisions(&editor), 1);
    }
}

#[test]
fn edits_in_normal_mode_keep_blocks() {
    case(N, "a#[b|]#c", "insert_newline", "a\n#[b|]#c");
    case(N, "a#[b|]#c", "delete_char_backward", "#[b|]#c");
    case(N, "a#[b|]#c", "delete_char_forward", "a#[c|]#");
}

#[test]
fn newline() {
    case(I, "a#[|]#b", "insert_newline", "a\n#[|]#b");
    case(I, "#[|]#", "insert_newline", "\n#[|]#");
    case(I, "#[|]#a#(|)#b", "insert_newline", "\n#[|]#a\n#(|)#b");
}

#[test]
fn two_cursors_in_one_gap_each_break_the_line() {
    let plain = [
        ("ZZ#[|]# #(|)# aa", "ZZ\n#[|]#\n#(|)#aa"),
        ("ZZ#[|]# #(|)# #(|)# aa", "ZZ\n#[|]#\n#(|)#\n#(|)#aa"),
        ("  a#[|]# #(|)# b", "  a\n  #[|]#\n  #(|)#b"),
        ("(#[|]# #(|)#)", "(\n#[|]#\n#(|)#)"),
        ("(#[|]#  #(|)#)", "(\n#[|]#\n#(|)#)"),
        ("(#[|]#)#(|)#", "(\n    #[|]#\n)\n#(|)#"),
        ("(#[|]# #(|)#  )", "(\n#[|]#\n#(|)#)"),
    ];
    for (before, after) in plain {
        case(I, before, "insert_newline", after);
    }
    let rust = [
        (
            "fn f() {\n    a();#[|]# #(|)# b();\n}\n",
            "fn f() {\n    a();\n    #[|]#\n    #(|)#b();\n}\n",
        ),
        (
            "fn f() {\n    a();#[|]# #(|)# #(|)# b();\n}\n",
            "fn f() {\n    a();\n    #[|]#\n    #(|)#\n    #(|)#b();\n}\n",
        ),
        (
            "fn f() {#[|]# #(|)#}\n",
            "fn f() {\n    #[|]#\n    #(|)#\n}\n",
        ),
    ];
    for (before, after) in rust {
        let mut editor = file_editor(I, before, "/a/main.rs");
        run(&mut editor, "insert_newline", 1, Instant::now());
        assert_eq!(state(&editor), after, "insert_newline on {before:?}");
    }
}

#[test]
fn edits_next_to_a_lone_cr_keep_every_line() {
    let now = Instant::now();
    let cases: [(Mode, &str, &[&str], &str); 4] = [
        (
            N,
            "e\u{301}aa\r#[\r\n|]#b",
            &["yank", "insert_register"],
            "e\u{301}aa\n#[\n|]#\r\nb",
        ),
        (I, "a\r#[|]#b", &["insert_newline"], "a\n\n#[|]#b"),
        (N, "a\r#[x|]#\nb", &["delete_selection"], "a\n#[\n|]#b"),
        (N, "a\r#[x|]#\r\nb", &["delete_selection"], "a\r#[\r\n|]#b"),
    ];
    for (mode, before, commands, after) in cases {
        let mut editor = setup(mode, before);
        for command in commands {
            run(&mut editor, command, 1, now);
        }
        assert_eq!(state(&editor), after, "{before:?}");
        let view = editor.focused();
        while editor.undo(view).unwrap_or_else(|err| panic!("{err}")) {}
        assert_eq!(state(&editor), before, "{before:?}");
    }
}

#[test]
fn typing_next_to_a_lone_cr_keeps_every_line() {
    let now = Instant::now();
    for (before, typed, after) in [
        ("a\r#[|]#b", "\n", "a\n\n#[|]#b"),
        ("a\r\nx\r#[|]#b", "\n", "a\r\nx\r\n\n#[|]#b"),
        ("a#[|]#\nb", "x\r", "ax\n#[|]#\nb"),
    ] {
        let mut editor = setup(I, before);
        assert!(insert_text(&mut editor, typed, now));
        assert_eq!(state(&editor), after, "{before:?}");
        run(&mut editor, "undo", 1, now);
        assert_eq!(
            editor.focused_document().text().to_string(),
            parse(before).0
        );
    }
}

#[test]
fn typing() {
    let now = Instant::now();
    let mut editor = setup(I, "a#[|]#b#(|)#c");
    assert!(insert_text(&mut editor, "x\u{4e2d}", now));
    assert_eq!(state(&editor), "ax\u{4e2d}#[|]#bx\u{4e2d}#(|)#c");
    assert_eq!(revisions(&editor), 2);

    let mut editor = setup(I, "a#[b|]#c");
    assert!(insert_text(&mut editor, "x", now));
    assert_eq!(state(&editor), "ax#[|]#bc");

    let mut editor = setup(I, "#[|]#\u{301}");
    assert!(insert_text(&mut editor, "e", now));
    assert_eq!(state(&editor), "e\u{301}#[|]#");

    let mut editor = setup(I, "a#[|]#");
    assert!(!insert_text(&mut editor, "", now));
    assert_eq!(state(&editor), "a#[|]#");
    assert_eq!(revisions(&editor), 1);

    let mut editor = setup(N, "a#[b|]#c");
    assert!(!insert_text(&mut editor, "x", now));
    assert_eq!(state(&editor), "a#[b|]#c");
    assert_eq!(revisions(&editor), 1);
}

#[test]
fn typing_merges_until_a_pause() {
    let now = Instant::now();
    let mut editor = setup(I, "#[|]#");
    assert!(insert_text(&mut editor, "a", now));
    assert!(insert_text(&mut editor, "b", now + STEP));
    assert_eq!(revisions(&editor), 2);
    assert!(insert_text(&mut editor, "c", now + STEP + DEFAULT_PAUSE));
    assert_eq!(revisions(&editor), 3);
    run(&mut editor, "undo", 1, now);
    assert_eq!(state(&editor), "ab#[|]#");
}

#[test]
fn undo_restores_a_block() {
    let now = Instant::now();
    let mut editor = setup(N, "a#[b|]#c");
    run(&mut editor, "insert_mode", 1, now);
    assert!(insert_text(&mut editor, "xy", now));
    run(&mut editor, "normal_mode", 1, now);
    assert_eq!(state(&editor), "axy#[b|]#c");
    run(&mut editor, "undo", 1, now);
    assert_eq!(state(&editor), "a#[b|]#c");
    run(&mut editor, "redo", 1, now);
    assert_eq!(state(&editor), "axy#[b|]#c");
}

#[test]
fn undo_and_redo_take_a_count() {
    let now = Instant::now();
    let mut editor = setup(N, "#[a|]#bcd");
    for _ in 0..3 {
        run(&mut editor, "delete_selection", 1, now);
    }
    assert_eq!(state(&editor), "#[d|]#");
    run(&mut editor, "undo", 2, now);
    assert_eq!(state(&editor), "#[b|]#cd");
    run(&mut editor, "redo", 2, now);
    assert_eq!(state(&editor), "#[d|]#");
    run(&mut editor, "redo", 1, now);
    run(&mut editor, "undo", 9, now);
    assert_eq!(state(&editor), "#[a|]#bcd");
    assert!(editor.focused_document().history().at_root());
}

#[test]
fn undo_in_insert_mode_gives_gaps() {
    let now = Instant::now();
    let mut editor = setup(N, "a#[b|]#c");
    run(&mut editor, "delete_selection", 1, now);
    run(&mut editor, "insert_mode", 1, now);
    run(&mut editor, "undo", 1, now);
    assert_eq!(state(&editor), "a#[|]#bc");
}

#[test]
fn undo_and_redo_at_the_ends() {
    case(N, "#[a|]#", "undo", "#[a|]#");
    case(N, "#[a|]#", "redo", "#[a|]#");
}

#[derive(Debug, Clone)]
enum Step {
    Run(&'static str, usize),
    Find(&'static str, usize, char),
    Object(&'static str, char),
    /// A surround command given two characters; a tag prompt it opens
    /// answered with `p` and `ret`, or cancelled.
    Surround(&'static str, usize, char, char, bool),
    Type(&'static str),
    /// A pattern prompt given a literal, then `ret`.
    Pattern(&'static str, String),
    /// A picker opened, given keys, then cancelled with `esc` or `C-c`.
    Picker(&'static str, Vec<&'static str>, bool),
    /// A mark command given its letter.
    Mark(&'static str, char),
    /// A jump or mark picker opened, moved down, then its row taken, or
    /// cancelled when empty.
    Pick(&'static str, usize),
}

const PIECES: [&str; 22] = [
    "a",
    "Z",
    " ",
    "\n",
    "\r\n",
    "\r",
    "\u{e9}",
    "e\u{301}",
    "\u{301}",
    "\u{1f469}\u{200d}\u{1f4bb}",
    "\u{1f1fa}\u{1f1e6}",
    "\u{1f1fa}",
    "\u{4e2d}",
    "\u{200d}",
    "(",
    ")",
    "_",
    "\t",
    "\"",
    "{",
    "<a>",
    "</a>",
];

fn piece() -> impl Strategy<Value = &'static str> {
    prop::sample::select(PIECES.to_vec())
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => (prop::sample::select(NAMES.into_iter().filter(|&name| name != "write" && name != "buffer_close" && name != "dashboard" && !FINDS.contains(&name) && !OBJECTS.contains(&name) && !SURROUNDS.contains(&name) && !PICKERS.contains(&name) && !MARKS.contains(&name)).collect::<Vec<_>>()), 1..4_usize)
            .prop_map(|(name, count)| Step::Run(name, count)),
        1 => (prop::sample::select(FINDS.to_vec()), 1..4_usize, prop::sample::select(FIND_CHARS.to_vec()))
            .prop_map(|(name, count, c)| Step::Find(name, count, c)),
        1 => (prop::sample::select(OBJECTS.to_vec()), prop::sample::select(OBJECT_CHARS.to_vec()))
            .prop_map(|(name, c)| Step::Object(name, c)),
        1 => (prop::sample::select(SURROUNDS.to_vec()), 1..3_usize, prop::sample::select(SURROUND_CHARS.to_vec()), prop::sample::select(SURROUND_CHARS.to_vec()), any::<bool>())
            .prop_map(|(name, count, c, d, answer)| Step::Surround(name, count, c, d, answer)),
        2 => piece().prop_map(Step::Type),
        1 => (prop::sample::select(PATTERN_PROMPTS.to_vec()), prop::collection::vec(piece(), 1..3))
            .prop_map(|(name, pieces)| Step::Pattern(name, escape(&pieces.concat()))),
        1 => (prop::sample::select(PICKERS.to_vec()), prop::collection::vec(prop::sample::select(PICKER_KEYS.to_vec()), 0..6), any::<bool>())
            .prop_map(|(name, keys, esc)| Step::Picker(name, keys, esc)),
        1 => (prop::sample::select(MARKS.to_vec()), prop::sample::select(MARK_CHARS.to_vec()))
            .prop_map(|(name, c)| Step::Mark(name, c)),
        1 => (prop::sample::select(SPOT_PICKERS.to_vec()), 0..3_usize)
            .prop_map(|(name, down)| Step::Pick(name, down)),
    ]
}

fn initial() -> impl Strategy<Value = String> {
    prop::collection::vec(piece(), 0..24).prop_map(|pieces| pieces.concat())
}

fn start(text: &str, seeds: &[usize]) -> Result<Editor, TestCaseError> {
    let rope = Rope::from_str(text);
    let slice = rope.slice(..);
    let ranges = seeds
        .iter()
        .map(|seed| Range::point(snap_to_grapheme_prev(slice, seed % (rope.len_chars() + 1))))
        .collect();
    let selection = Selection::new(ranges, 0)?;
    let mut editor = Editor::with_builtin_commands();
    let mut experiments = querion_config::Experiments::default();
    for experiment in querion_config::EXPERIMENTS {
        experiments.set(experiment.name, true);
    }
    editor.set_experiments(experiments);
    let scratch = editor.focused_view().document();
    let doc = editor.open_document(rope, None);
    let view = editor.open_view(doc)?;
    editor.close_document(scratch)?;
    editor.set_selection(view, selection)?;
    editor.set_mode(I);
    editor.run("normal_mode", Invocation::new(Instant::now()))?;
    Ok(editor)
}

fn apply(editor: &mut Editor, step: &Step, now: Instant) -> Result<(), TestCaseError> {
    match *step {
        Step::Run(name, count) => {
            let invocation = Invocation {
                count: std::num::NonZeroUsize::new(count),
                register: None,
                char: None,
                second_char: None,
                now,
            };
            match editor.run(name, invocation) {
                Err(
                    EditorError::EmptyRegister(_)
                    | EditorError::OnlySelection
                    | EditorError::NoMatchingBracket
                    | EditorError::NoTextObject(_)
                    | EditorError::NoSyntax
                    | EditorError::LastView,
                ) => {}
                result => result?,
            }
        }
        Step::Object(name, c) => {
            let mut invocation = Invocation::new(now);
            invocation.char = Some(c);
            match editor.run(name, invocation) {
                Err(
                    EditorError::NoTextObject(_)
                    | EditorError::UnknownTextObject(_)
                    | EditorError::NoSyntax,
                ) => {}
                result => result?,
            }
        }
        Step::Surround(name, count, c, d, answer) => {
            surround(editor, name, count, (c, d), answer, now)?;
        }
        Step::Find(name, count, c) => {
            let invocation = Invocation {
                count: std::num::NonZeroUsize::new(count),
                register: None,
                char: Some(c),
                second_char: None,
                now,
            };
            editor.run(name, invocation)?;
        }
        Step::Type(text) => {
            editor.insert_text(text, now)?;
        }
        Step::Pattern(name, ref pattern) => search(editor, name, pattern, now)?,
        Step::Picker(name, ref keys, esc) => cancelled_picker(editor, name, keys, esc, now)?,
        Step::Mark(name, c) => {
            let mut invocation = Invocation::new(now);
            invocation.char = Some(c);
            match editor.run(name, invocation) {
                Err(EditorError::NotAMarkName(_) | EditorError::NoMark(_)) => {}
                result => result?,
            }
        }
        Step::Pick(name, down) => {
            editor.close_prompt();
            editor.run(name, Invocation::new(now))?;
            if editor.picker().is_none() {
                return Ok(());
            }
            for _ in 0..down {
                editor.key(&press("down"), now)?;
            }
            let rows = editor.picker().map_or(0, querion_editor::Picker::len);
            editor.key(&press("ret"), now)?;
            if rows == 0 {
                editor.key(&press("esc"), now)?;
            }
            prop_assert!(editor.picker().is_none());
        }
    }
    Ok(())
}

fn search(
    editor: &mut Editor,
    name: &'static str,
    pattern: &str,
    now: Instant,
) -> Result<(), TestCaseError> {
    editor.close_prompt();
    editor.run(name, Invocation::new(now))?;
    let searching = editor
        .prompt()
        .is_some_and(|prompt| matches!(prompt.kind(), PromptKind::Search(_)));
    if searching {
        editor.insert_text(pattern, now)?;
        let enter = KeyPress::new(Key::new(KeyCode::Enter, Modifiers::NONE));
        match editor.key(&enter, now) {
            Err(EditorError::EmptyRegister(_)) => {}
            result => result?,
        }
    }
    Ok(())
}

/// Opens the picker, types `keys` and closes it with `esc` or `C-c`;
/// focus, selection and mode stay as they were.
fn cancelled_picker(
    editor: &mut Editor,
    name: &'static str,
    keys: &[&str],
    esc: bool,
    now: Instant,
) -> Result<(), TestCaseError> {
    editor.close_prompt();
    let mode = editor.mode();
    let before = (editor.focused(), editor.focused_view().selection().clone());
    editor.run(name, Invocation::new(now))?;
    if name != "picker_resume" {
        prop_assert_eq!(editor.picker().is_some(), mode != Mode::Insert);
    }
    if editor.picker().is_none() {
        return Ok(());
    }
    for key in keys {
        editor.key(&press(key), now)?;
    }
    let cancel = if esc { "esc" } else { "C-c" };
    editor.key(&press(cancel), now)?;
    prop_assert!(editor.picker().is_none());
    prop_assert_eq!(editor.mode(), mode);
    let after = (editor.focused(), editor.focused_view().selection().clone());
    prop_assert_eq!(after, before);
    Ok(())
}

fn surround(
    editor: &mut Editor,
    name: &str,
    count: usize,
    (c, d): (char, char),
    answer: bool,
    now: Instant,
) -> Result<(), TestCaseError> {
    editor.close_prompt();
    let mut invocation = Invocation::new(now);
    invocation.count = std::num::NonZeroUsize::new(count);
    invocation.char = Some(c);
    invocation.second_char = Some(d);
    let surround_error = |result: Result<(), EditorError>| match result {
        Err(
            EditorError::NoSurround(_)
            | EditorError::UnknownSurround(_)
            | EditorError::SurroundOverlap,
        ) => Ok(()),
        result => result,
    };
    surround_error(editor.run(name, invocation))?;
    let tag = editor
        .prompt()
        .is_some_and(|prompt| matches!(prompt.kind(), PromptKind::SurroundTag(_)));
    if tag {
        if answer {
            editor.key(&press("C-u"), now)?;
            editor.key(&press("p"), now)?;
            surround_error(editor.key(&press("ret"), now))?;
        } else {
            editor.key(&press("esc"), now)?;
        }
        prop_assert!(editor.prompt().is_none());
    }
    Ok(())
}

fn press(key: &str) -> KeyPress {
    let key = Key::parse(key).unwrap_or_else(|err| panic!("{err}"));
    let text = match key.code {
        KeyCode::Char(c) if key.mods.is_empty() => Some(c.to_string()),
        _ => None,
    };
    KeyPress {
        key,
        fallback: None,
        text,
    }
}

fn check(editor: &Editor) -> Result<(), TestCaseError> {
    let mut leaves = editor.layout().leaves();
    leaves.sort();
    let views: Vec<_> = editor
        .views()
        .map(|(id, _)| id)
        .filter(|&id| editor.window_of_view(id) == Some(editor.active_window()))
        .collect();
    prop_assert_eq!(leaves, views);
    prop_assert!(
        editor
            .views()
            .all(|(id, _)| editor.window_of_view(id).is_some())
    );
    prop_assert!(editor.layout().contains(editor.focused()));
    let rope = editor.focused_document().text();
    let text = rope.slice(..);
    let len = text.len_chars();
    let marked = state(editor);
    for range in editor.focused_view().selection() {
        prop_assert!(range.to() <= len, "{marked:?}");
        prop_assert!(is_grapheme_boundary(text, range.anchor), "{marked:?}");
        prop_assert!(is_grapheme_boundary(text, range.head), "{marked:?}");
        if editor.mode() == Mode::Select {
            continue;
        }
        let pos = range.from();
        let line = text.char_to_line(pos);
        let start = text.line_to_char(line);
        let end = start + line_content_len(text, line)?;
        if editor.mode() == Mode::Normal && range.to() > next_grapheme_boundary(text, pos) {
            continue;
        }
        match editor.mode() {
            Mode::Insert => {
                prop_assert!(range.is_empty(), "{marked:?}");
                prop_assert!(pos <= end, "{marked:?}");
            }
            Mode::Normal if end > start => {
                prop_assert!(pos < end, "{marked:?}");
                prop_assert_eq!(
                    range.to(),
                    next_grapheme_boundary(text, pos),
                    "{:?}",
                    marked
                );
            }
            Mode::Normal if start == len => {
                prop_assert!(range.is_empty(), "{marked:?}");
            }
            Mode::Normal | Mode::Select => {
                prop_assert_eq!(pos, start, "{:?}", marked);
                prop_assert_eq!(
                    range.to(),
                    next_grapheme_boundary(text, start),
                    "{:?}",
                    marked
                );
            }
        }
    }
    Ok(())
}

/// The case the cursor-model proptest found after surround, whose seed
/// was not kept: select mode leaving a block on the line break of `()`.
#[test]
fn yank_from_select_mode_keeps_the_cursor_model() -> Result<(), TestCaseError> {
    let mut editor = start("", &[0])?;
    let steps = [
        Step::Surround("surround_add", 1, '(', '(', false),
        Step::Run("open_below", 1),
        Step::Run("normal_mode", 1),
        Step::Run("select_mode", 1),
        Step::Run("goto_prev_paragraph", 1),
        Step::Run("goto_next_paragraph", 1),
        Step::Run("yank", 1),
    ];
    for (step, now) in steps.iter().zip(times()) {
        apply(&mut editor, step, now)?;
        check(&editor)?;
    }
    prop_assert_eq!(state(&editor), "(#[)|]#\n");
    Ok(())
}

fn times() -> impl Iterator<Item = Instant> {
    let start = Instant::now();
    (1..).map(move |n| start + STEP * n)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn commands_keep_the_cursor_model(
        text in initial(),
        seeds in prop::collection::vec(any::<usize>(), 1..4),
        steps in prop::collection::vec(step(), 0..40),
    ) {
        let mut editor = start(&text, &seeds)?;
        check(&editor)?;
        for (step, now) in steps.iter().zip(times()) {
            apply(&mut editor, step, now)?;
            check(&editor)?;
        }
        let view = editor.focused();
        while editor.undo(view)? {}
        prop_assert_eq!(editor.focused_document().text().to_string(), text);
    }
}

const PAIR_SET: [(char, char); 6] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
];

#[derive(Debug, Clone, Copy)]
enum PairKey {
    Type(char),
    Backspace,
}

fn pair_key() -> impl Strategy<Value = PairKey> {
    let chars = vec![
        '(', ')', '[', ']', '{', '}', '"', '\'', '`', 'a', '_', ' ', '\n',
    ];
    prop_oneof![
        4 => prop::sample::select(chars).prop_map(PairKey::Type),
        1 => Just(PairKey::Backspace),
    ]
}

fn ascii_text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop::sample::select(vec!['(', ')', '{', '}', '"', '\'', 'a', ' ', '\n']),
        0..16,
    )
    .prop_map(String::from_iter)
}

/// The pair rules written out for one cursor in text of one-char
/// graphemes.
fn pair_model(text: &mut Vec<char>, cursor: &mut usize, key: PairKey) {
    let pos = *cursor;
    let line_start = |at: usize| {
        text[..at]
            .iter()
            .rposition(|&c| c == '\n')
            .map_or(0, |i| i + 1)
    };
    let blank = |c: char| c == ' ' || c == '\t';
    let c = match key {
        PairKey::Backspace => {
            if pos == 0 {
                return;
            }
            if pos < text.len() && PAIR_SET.contains(&(text[pos - 1], text[pos])) {
                text.drain(pos - 1..=pos);
            } else {
                text.remove(pos - 1);
            }
            *cursor = pos - 1;
            return;
        }
        PairKey::Type(c) => c,
    };
    let next = text.get(pos).copied();
    let is_closer = |c: char| PAIR_SET.iter().any(|&(_, close)| close == c);
    if next == Some(c) && is_closer(c) {
        *cursor = pos + 1;
        return;
    }
    if let Some(&(open, close)) = PAIR_SET.iter().find(|&&(open, _)| open == c) {
        let next_ok = next.is_none_or(|n| n.is_whitespace() || is_closer(n));
        let prev = pos.checked_sub(1).map(|i| text[i]);
        let prev_ok =
            open != close || !prev.is_some_and(|p| p.is_alphanumeric() || p == '_' || p == c);
        text.insert(pos, c);
        if next_ok && prev_ok {
            text.insert(pos + 1, close);
        }
        *cursor = pos + 1;
        return;
    }
    let start = line_start(pos);
    let bracket = [('(', ')'), ('[', ']'), ('{', '}')]
        .into_iter()
        .find(|&(_, close)| close == c);
    if let Some((open, _)) = bracket
        && text[start..pos].iter().all(|&c| blank(c))
    {
        let mut depth = 0;
        let mut opener = None;
        for i in (0..pos).rev() {
            if text[i] == c {
                depth += 1;
            } else if text[i] == open {
                if depth == 0 {
                    opener = Some(i);
                    break;
                }
                depth -= 1;
            }
        }
        if let Some(at) = opener {
            let from = line_start(at);
            let indent: Vec<char> = text[from..]
                .iter()
                .copied()
                .take_while(|&c| blank(c))
                .collect();
            *cursor = start + indent.len() + 1;
            text.splice(start..pos, indent.into_iter().chain([c]));
            return;
        }
    }
    text.insert(pos, c);
    *cursor = pos + 1;
}

fn start_insert(text: &str, seeds: &[usize]) -> Result<Editor, TestCaseError> {
    let mut editor = start(text, seeds)?;
    editor.set_mode(I);
    let rope = editor.focused_document().text().clone();
    let slice = rope.slice(..);
    let ranges = seeds
        .iter()
        .map(|seed| Range::point(snap_to_grapheme_prev(slice, seed % (rope.len_chars() + 1))))
        .collect();
    editor.set_selection(editor.focused(), Selection::new(ranges, 0)?)?;
    Ok(editor)
}

fn press_pair(editor: &mut Editor, key: PairKey, now: Instant) -> Result<(), TestCaseError> {
    match key {
        PairKey::Type(c) => {
            prop_assert_eq!(editor.insert_text(&c.to_string(), now), Ok(true));
        }
        PairKey::Backspace => editor.run("delete_char_backward", Invocation::new(now))?,
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn typing_pairs_follows_the_rules(
        text in ascii_text(),
        seed in any::<usize>(),
        presses in prop::collection::vec(pair_key(), 0..40),
    ) {
        let mut model: Vec<char> = text.chars().collect();
        let mut cursor = seed % (model.len() + 1);
        let mut editor = start_insert(&text, &[cursor])?;
        for (&key, now) in presses.iter().zip(times()) {
            press_pair(&mut editor, key, now)?;
            pair_model(&mut model, &mut cursor, key);
            let expected = print(&String::from_iter(&model), &Selection::point(cursor));
            prop_assert_eq!(state(&editor), expected, "{:?}", key);
        }
        let view = editor.focused();
        while editor.undo(view)? {}
        prop_assert_eq!(editor.focused_document().text().to_string(), text);
    }

    #[test]
    fn typing_pairs_keeps_cursors_gaps(
        text in initial(),
        seeds in prop::collection::vec(any::<usize>(), 1..5),
        presses in prop::collection::vec(pair_key(), 0..40),
    ) {
        let mut editor = start_insert(&text, &seeds)?;
        check(&editor)?;
        for (&key, now) in presses.iter().zip(times()) {
            press_pair(&mut editor, key, now)?;
            check(&editor)?;
        }
        let view = editor.focused();
        while editor.undo(view)? {}
        prop_assert_eq!(editor.focused_document().text().to_string(), text);
    }
}
