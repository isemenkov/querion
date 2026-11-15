use std::collections::BTreeSet;
use std::path::Path;

use glyph_config::keymap::{self, KeymapFile};
use glyph_config::{Key, KeyCode, KeySequence, Modifiers};
use glyph_editor::{Editor, Keymap, Lookup, Mode};

const USER: &str = "/c/glyph/keymap.toml";

fn user(source: &str) -> KeymapFile {
    let parsed = keymap::parse(source, Path::new(USER));
    assert!(parsed.is_ok(), "{parsed:?}");
    parsed.unwrap_or_default()
}

fn resolve(source: &str) -> Result<Keymap, Vec<String>> {
    let editor = Editor::with_builtin_commands();
    Keymap::resolve(&keymap::defaults(), &user(source), editor.registry())
        .map_err(|errors| errors.iter().map(ToString::to_string).collect())
}

fn builtin() -> Keymap {
    let resolved = resolve("");
    assert!(resolved.is_ok(), "{resolved:?}");
    resolved.unwrap_or_default()
}

fn keys(text: &str) -> Vec<Key> {
    KeySequence::parse(text).map_or_default(|seq| seq.keys().to_vec())
}

#[test]
fn builtin_keymap_resolves_against_builtin_commands() {
    let keymap = builtin();
    assert!(!keymap.is_empty());
    let editor = Editor::with_builtin_commands();
    let bound: BTreeSet<&str> = [Mode::Normal, Mode::Select, Mode::Insert]
        .into_iter()
        .flat_map(|mode| keymap.bindings(mode).map(|(_, name)| name))
        .chain(keymap.panel_bindings().map(|(_, name)| name))
        .collect();
    let commands: BTreeSet<&str> = editor
        .registry()
        .iter()
        .map(|c| c.name)
        .filter(|&name| {
            !matches!(
                name,
                "insert_register"
                    | "save_selection"
                    | "buffer_close"
                    | "signature_help"
                    | "format"
                    | "dashboard"
                    | "copy_location"
                    | "git_log_refresh"
                    | "git_log_branches"
                    | "git_log_filter"
                    | "git_log_details"
                    | "git_log_copy_hash"
                    | "git_log_order"
                    | "git_select_hunk"
                    | "git_stage_hunk"
                    | "git_unstage_hunk"
                    | "git_revert_hunk"
                    | "git_diff_toggle"
                    | "git_commit"
                    | "git_commit_amend"
                    | "git_push"
                    | "git_pull"
                    | "git_fetch"
                    | "git_cancel"
                    | "git_switch"
                    | "git_branch_create"
                    | "git_conflict_next"
                    | "git_conflict_prev"
                    | "git_conflict_ours"
                    | "git_conflict_theirs"
                    | "git_conflict_base"
                    | "git_conflict_both"
                    | "git_conflict_both_reverse"
                    | "git_continue"
                    | "git_abort"
            )
        })
        .collect();
    assert_eq!(bound, commands);
    assert_eq!(keymap.len(), 298);
}

#[test]
fn explorer_symbols_and_git_have_default_keys() {
    let keymap = builtin();
    let n = |k| keymap.lookup(Mode::Normal, &keys(k));
    let core_keys = [
        ("space e", "file_explorer"),
        ("space E", "file_explorer_in_current_buffer_directory"),
        ("space s", "symbol_picker"),
        ("space S", "workspace_symbol_picker"),
        ("space g", "git_status"),
        ("space G", "git_log"),
        ("] g", "goto_next_change"),
        ("[ g", "goto_prev_change"),
        ("] G", "goto_last_change"),
        ("[ G", "goto_first_change"),
    ];
    for (k, command) in core_keys {
        assert_eq!(n(k), Lookup::Command(command), "{k}");
    }
}

#[test]
fn builtin_bindings() {
    let keymap = builtin();
    let n = |k| keymap.lookup(Mode::Normal, &keys(k));
    let i = |k| keymap.lookup(Mode::Insert, &keys(k));
    assert_eq!(n("h"), Lookup::Command("move_char_left"));
    assert_eq!(n("g h"), Lookup::Command("goto_line_start"));
    assert_eq!(n("home"), Lookup::Command("goto_line_start"));
    assert_eq!(n("C-o"), Lookup::Command("jump_backward"));
    assert_eq!(n("C-i"), Lookup::Command("jump_forward"));
    assert_eq!(n("tab"), Lookup::Command("jump_forward"));
    assert_eq!(n("M"), Lookup::Command("set_mark"));
    assert_eq!(n("'"), Lookup::Command("goto_mark"));
    assert_eq!(n("space j"), Lookup::Command("jump_picker"));
    assert_eq!(n("space '"), Lookup::Command("marks_picker"));
    assert_eq!(
        keymap.lookup(Mode::Select, &keys("C-o")),
        Lookup::Command("jump_backward")
    );
    assert_eq!(i("C-o"), Lookup::None);
    assert_eq!(n("g l"), Lookup::Command("goto_line_end"));
    assert_eq!(n("end"), Lookup::Command("goto_line_end"));
    assert_eq!(n("U"), Lookup::Command("redo"));
    assert_eq!(n("esc"), Lookup::Command("normal_mode"));
    assert_eq!(i("esc"), Lookup::Command("normal_mode"));
    assert_eq!(i("ret"), Lookup::Command("insert_newline"));
    assert_eq!(n("C-s"), Lookup::Command("write"));
    assert_eq!(i("C-s"), Lookup::Command("write"));
    assert_eq!(n(":"), Lookup::Command("command_mode"));
    assert_eq!(i(":"), Lookup::None);
    assert_eq!(i("h"), Lookup::None);
    let selection_keys = [
        ("v", "select_mode"),
        (";", "collapse_selection"),
        ("A-;", "flip_selections"),
        (",", "keep_primary_selection"),
        ("A-,", "remove_primary_selection"),
        (")", "rotate_selections_forward"),
        ("(", "rotate_selections_backward"),
        ("C", "copy_selection_on_next_line"),
        ("A-C", "copy_selection_on_prev_line"),
        ("A-s", "split_selection_on_newline"),
        ("R", "replace_with_yanked"),
    ];
    for (k, command) in selection_keys {
        assert_eq!(n(k), Lookup::Command(command), "{k}");
    }
    let s = |k| keymap.lookup(Mode::Select, &keys(k));
    let motion_keys = [
        ("w", "move_next_word_start"),
        ("b", "move_prev_word_start"),
        ("e", "move_next_word_end"),
        ("W", "move_next_long_word_start"),
        ("B", "move_prev_long_word_start"),
        ("E", "move_next_long_word_end"),
        ("f", "find_next_char"),
        ("t", "till_next_char"),
        ("F", "find_prev_char"),
        ("T", "till_prev_char"),
        ("] p", "goto_next_paragraph"),
        ("[ p", "goto_prev_paragraph"),
        ("g g", "goto_file_start"),
        ("G", "goto_line"),
        ("g e", "goto_last_line"),
        ("m m", "match_brackets"),
        ("m i", "select_textobject_inner"),
        ("m a", "select_textobject_around"),
        ("A-o", "expand_selection"),
        ("A-up", "expand_selection"),
        ("A-i", "shrink_selection"),
        ("A-down", "shrink_selection"),
    ];
    for (k, command) in motion_keys {
        assert_eq!(n(k), Lookup::Command(command), "{k}");
        assert_eq!(s(k), Lookup::Command(command), "{k}");
        assert_eq!(i(k), Lookup::None, "{k}");
    }
    let search_keys = [
        ("/", "search"),
        ("?", "rsearch"),
        ("n", "search_next"),
        ("N", "search_prev"),
        ("*", "search_selection_detect_word_boundaries"),
        ("A-*", "search_selection"),
        ("s", "select_regex"),
        ("S", "split_selection"),
        ("K", "keep_selections"),
        ("A-K", "remove_selections"),
        ("c", "change_selection"),
        ("A-c", "change_selection_noyank"),
    ];
    for (k, command) in search_keys {
        assert_eq!(n(k), Lookup::Command(command), "{k}");
        assert_eq!(s(k), Lookup::Command(command), "{k}");
        assert_eq!(i(k), Lookup::None, "{k}");
    }
}

#[test]
fn select_mode_inherits_normal_mode() {
    let keymap = builtin();
    let s = |k| keymap.lookup(Mode::Select, &keys(k));
    assert_eq!(s("v"), Lookup::Command("normal_mode"));
    assert_eq!(s("esc"), Lookup::Command("normal_mode"));
    assert_eq!(s("h"), Lookup::Command("move_char_left"));
    assert_eq!(s("g"), Lookup::Prefix);
    assert_eq!(s("g l"), Lookup::Command("goto_line_end"));
    assert_eq!(s("d"), Lookup::Command("delete_selection"));
    assert_eq!(s("ret"), Lookup::None);
    let normal: Vec<_> = keymap
        .bindings(Mode::Normal)
        .filter(|(keys, _)| keys.to_string() != "v")
        .collect();
    let select: Vec<_> = keymap
        .bindings(Mode::Select)
        .filter(|(keys, _)| keys.to_string() != "v")
        .collect();
    assert_eq!(normal, select);
}

#[test]
fn select_mode_takes_user_normal_bindings() {
    let keymap = resolve("[normal]\nq = \"undo\"\nu = \"redo\"\n").unwrap_or_default();
    assert_eq!(
        keymap.lookup(Mode::Select, &keys("q")),
        Lookup::Command("undo")
    );
    assert_eq!(
        keymap.lookup(Mode::Select, &keys("u")),
        Lookup::Command("redo")
    );
}

#[test]
fn select_table_overrides_and_unbinds() {
    let keymap =
        resolve("[normal]\nq = \"undo\"\n[select]\nq = \"redo\"\nu = \"\"\n\"g h\" = \"\"\n")
            .unwrap_or_default();
    let s = |k| keymap.lookup(Mode::Select, &keys(k));
    assert_eq!(s("q"), Lookup::Command("redo"));
    assert_eq!(s("u"), Lookup::None);
    assert_eq!(s("g h"), Lookup::None);
    assert_eq!(s("g l"), Lookup::Command("goto_line_end"));
    assert_eq!(s("v"), Lookup::Command("normal_mode"));
    let n = |k| keymap.lookup(Mode::Normal, &keys(k));
    assert_eq!(n("q"), Lookup::Command("undo"));
    assert_eq!(n("u"), Lookup::Command("undo"));
    assert_eq!(n("g h"), Lookup::Command("goto_line_start"));
    let keymap = resolve("[select]\nv = \"undo\"\n").unwrap_or_default();
    assert_eq!(
        keymap.lookup(Mode::Select, &keys("v")),
        Lookup::Command("undo")
    );
    let keymap = resolve("[select]\n\"v x\" = \"undo\"\n").unwrap_or_default();
    assert_eq!(keymap.lookup(Mode::Select, &keys("v")), Lookup::Prefix);
}

#[test]
fn select_overlap_with_an_inherited_binding_names_the_select_line() {
    assert_eq!(
        resolve("[select]\ng = \"undo\"\n").err(),
        Some(vec![format!(
            "{USER}:2: g and g h from built-in keymap overlap in select: a key cannot both run a command and start a longer sequence"
        )])
    );
    assert_eq!(
        resolve("[normal]\nq = \"undo\"\n[select]\n\"q w\" = \"redo\"\n").err(),
        Some(vec![format!(
            "{USER}:4: q w and q on line 2 overlap in select: a key cannot both run a command and start a longer sequence"
        )])
    );
}

#[test]
fn builtin_select_binding_gives_way_to_a_user_normal_binding() {
    let keymap = resolve("[normal]\n\"v x\" = \"undo\"\n").unwrap_or_default();
    assert_eq!(keymap.lookup(Mode::Normal, &keys("v")), Lookup::Prefix);
    assert_eq!(keymap.lookup(Mode::Select, &keys("v")), Lookup::Prefix);
    assert_eq!(
        keymap.lookup(Mode::Select, &keys("v x")),
        Lookup::Command("undo")
    );
}

#[test]
fn select_bindings_are_checked() {
    assert_eq!(
        resolve("[select]\n5 = \"undo\"\n\"\\\"\" = \"redo\"\nq = \"nope\"\n").err(),
        Some(vec![
            format!("{USER}:2: 5 is the count prefix in select mode"),
            format!("{USER}:3: \" is the register prefix in select mode"),
            format!("{USER}:4: no command named nope"),
        ])
    );
}

#[test]
fn lookup_gives_command_prefix_or_none() {
    let keymap = builtin();
    assert_eq!(keymap.lookup(Mode::Normal, &keys("g")), Lookup::Prefix);
    assert_eq!(keymap.lookup(Mode::Normal, &keys("g x")), Lookup::None);
    assert_eq!(keymap.lookup(Mode::Normal, &keys("g h h")), Lookup::None);
    assert_eq!(keymap.lookup(Mode::Normal, &keys("h h")), Lookup::None);
    assert_eq!(keymap.lookup(Mode::Normal, &keys("z")), Lookup::None);
    assert_eq!(keymap.lookup(Mode::Normal, &[]), Lookup::None);
    let ctrl_h = Key::new(KeyCode::Char('h'), Modifiers::CTRL);
    assert_eq!(keymap.lookup(Mode::Normal, &[ctrl_h]), Lookup::None);
}

#[test]
fn prefix_is_found_past_shorter_neighbours() {
    let keymap = resolve("[normal]\nf = \"undo\"\n\"g a b\" = \"redo\"\n\"g z\" = \"undo\"\n");
    let keymap = keymap.unwrap_or_default();
    assert_eq!(keymap.lookup(Mode::Normal, &keys("g")), Lookup::Prefix);
    assert_eq!(keymap.lookup(Mode::Normal, &keys("g a")), Lookup::Prefix);
    assert_eq!(
        keymap.lookup(Mode::Normal, &keys("g a b")),
        Lookup::Command("redo")
    );
    assert_eq!(keymap.lookup(Mode::Normal, &keys("g q")), Lookup::None);
    assert_eq!(keymap.lookup(Mode::Normal, &keys("g a c")), Lookup::None);
}

#[test]
fn user_bindings_override_defaults() {
    let keymap = resolve("[normal]\nu = \"redo\"\ng = \"undo\"\nU = \"\"\n").unwrap_or_default();
    assert_eq!(
        keymap.lookup(Mode::Normal, &keys("u")),
        Lookup::Command("redo")
    );
    assert_eq!(
        keymap.lookup(Mode::Normal, &keys("g")),
        Lookup::Command("undo")
    );
    assert_eq!(keymap.lookup(Mode::Normal, &keys("g h")), Lookup::None);
    assert_eq!(keymap.lookup(Mode::Normal, &keys("U")), Lookup::None);
    assert_eq!(
        keymap.lookup(Mode::Normal, &keys("home")),
        Lookup::Command("goto_line_start")
    );
}

#[test]
fn unknown_command_has_file_and_line() {
    assert_eq!(
        resolve("[normal]\nh = \"move_char_left\"\nw = \"move_wrod\"\n").err(),
        Some(vec![format!("{USER}:3: no command named move_wrod")])
    );
}

#[test]
fn unknown_mode_has_file_and_line() {
    assert_eq!(
        resolve("[normal]\nh = \"undo\"\n\n[visual]\nx = \"undo\"\n").err(),
        Some(vec![format!(
            "{USER}:4: no mode named visual, use normal, select, insert or panel"
        )])
    );
}

#[test]
fn every_problem_is_reported_and_the_keymap_rejected() {
    assert_eq!(
        resolve("[normal]\nw = \"nope\"\n[Insert]\n[insert]\nx = \"also_nope\"\n").err(),
        Some(vec![
            format!("{USER}:2: no command named nope"),
            format!("{USER}:3: no mode named Insert, use normal, select, insert or panel"),
            format!("{USER}:5: no command named also_nope"),
        ])
    );
}

#[test]
fn empty_registry_rejects_every_binding() {
    let editor = Editor::new();
    let resolved = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    );
    assert_eq!(resolved.map_err(|errors| errors.len()).err(), Some(178));
}

#[test]
fn bindings_cannot_start_with_the_register_prefix() {
    assert_eq!(
        resolve("[normal]\n\"\\\"\" = \"undo\"\n[insert]\n\"C-r a\" = \"undo\"\nC-a = \"undo\"\n")
            .err(),
        Some(vec![
            format!("{USER}:2: \" is the register prefix in normal mode"),
            format!("{USER}:4: C-r is the register prefix in insert mode"),
        ])
    );
}

#[test]
fn normal_mode_bindings_cannot_start_with_a_digit() {
    assert_eq!(
        resolve("[normal]\nh = \"undo\"\n5 = \"redo\"\n\"0 x\" = \"undo\"\n").err(),
        Some(vec![
            format!("{USER}:3: 5 is the count prefix in normal mode"),
            format!("{USER}:4: 0 is the count prefix in normal mode"),
        ])
    );
    let keymap = resolve("[normal]\n\"g 5\" = \"undo\"\nC-5 = \"redo\"\n[insert]\n5 = \"undo\"\n");
    let keymap = keymap.unwrap_or_default();
    assert_eq!(
        keymap.lookup(Mode::Normal, &keys("g 5")),
        Lookup::Command("undo")
    );
    assert_eq!(
        keymap.lookup(Mode::Normal, &keys("C-5")),
        Lookup::Command("redo")
    );
    assert_eq!(
        keymap.lookup(Mode::Insert, &keys("5")),
        Lookup::Command("undo")
    );
}
