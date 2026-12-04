use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use querion_config::keymap::{self, KeymapFile};
use querion_config::{Key, KeyCode, KeySequence, Modifiers};
use querion_editor::{Editor, Keymap, Lookup, Mode};

const USER: &str = "/c/querion/keymap.toml";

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
        .chain(keymap.git_log_bindings().map(|(_, name)| name))
        .chain(keymap.grid_bindings().map(|(_, name)| name))
        .chain(keymap.tree_bindings().map(|(_, name)| name))
        .collect();
    let commands: BTreeSet<&str> = editor
        .registry()
        .iter()
        .map(|c| c.name)
        .filter(|&name| {
            name != "insert_register" && !name.starts_with(querion_config::EXPERIMENTAL_PREFIX)
        })
        .collect();
    assert_eq!(bound, commands);
    assert_eq!(keymap.len(), 477);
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
        ("space g g", "git_status"),
        ("space g l", "git_log"),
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
fn hex_and_ssh_have_default_keys() {
    let keymap = builtin();
    for (k, command) in [
        ("space t h", "hex_toggle"),
        ("space O", "ssh_connect"),
        ("space R", "ssh_reconnect"),
    ] {
        for mode in [Mode::Normal, Mode::Select] {
            assert_eq!(
                keymap.lookup(mode, &keys(k)),
                Lookup::Command(command),
                "{k}"
            );
        }
        assert_eq!(keymap.lookup(Mode::Insert, &keys(k)), Lookup::None, "{k}");
    }
}

#[test]
fn databases_have_default_keys() {
    let keymap = builtin();
    for (k, command) in [
        ("space q f", "database_open"),
        ("space q c", "database_connect"),
        ("space q ,", "database_config"),
        ("space q i", "database_statement"),
        ("space q n", "database_more"),
        ("space q x", "database_cancel"),
        ("space q X", "database_restart"),
        ("space q d", "database_disconnect"),
        ("space q k", "database_forget_password"),
    ] {
        for mode in [Mode::Normal, Mode::Select] {
            assert_eq!(
                keymap.lookup(mode, &keys(k)),
                Lookup::Command(command),
                "{k}"
            );
        }
        assert_eq!(keymap.lookup(Mode::Insert, &keys(k)), Lookup::None, "{k}");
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
    assert_eq!(i("tab"), Lookup::Command("insert_tab"));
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
            "{USER}:4: no mode named visual, use normal, select, insert, panel, git-log, database-grid or database-tree"
        )])
    );
}

#[test]
fn every_problem_is_reported_and_the_keymap_rejected() {
    assert_eq!(
        resolve("[normal]\nw = \"nope\"\n[Insert]\n[insert]\nx = \"also_nope\"\n").err(),
        Some(vec![
            format!("{USER}:2: no command named nope"),
            format!(
                "{USER}:3: no mode named Insert, use normal, select, insert, panel, git-log, database-grid or database-tree"
            ),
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
    assert_eq!(resolved.map_err(|errors| errors.len()).err(), Some(306));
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

#[test]
fn the_git_log_layer_is_checked() {
    assert_eq!(
        resolve("[git-log]\n5 = \"undo\"\n\"\\\"\" = \"redo\"\nq = \"nope\"\n").err(),
        Some(vec![
            format!("{USER}:2: 5 is the count prefix in the git log"),
            format!("{USER}:3: \" is the register prefix in the git log"),
            format!("{USER}:4: no command named nope"),
        ])
    );
    let keymap = resolve("[git-log]\nret = \"\"\nq = \"git_log_order\"\n").unwrap_or_default();
    let g = |k| keymap.lookup_git_log(&keys(k));
    assert_eq!(g("ret"), Lookup::None);
    assert_eq!(g("q"), Lookup::Command("git_log_order"));
    assert_eq!(g("y"), Lookup::Command("git_log_copy_hash"));
    assert_eq!(
        keymap.lookup(Mode::Normal, &keys("y")),
        Lookup::Command("yank")
    );
}

#[test]
fn redesigned_keys_run_their_commands() {
    let keymap = builtin();
    let n = |k| keymap.lookup(Mode::Normal, &keys(k));
    let i = |k| keymap.lookup(Mode::Insert, &keys(k));
    let g = |k| keymap.lookup_git_log(&keys(k));
    let normal = [
        ("space g c", "git_commit"),
        ("space g P", "git_push"),
        ("space g ret", "git_continue"),
        ("m g", "git_select_hunk"),
        ("] x", "git_conflict_next"),
        ("[ x", "git_conflict_prev"),
        ("] l", "next_location"),
        ("[ l", "prev_location"),
        ("] b", "buffer_next"),
        ("[ b", "buffer_previous"),
        ("g n", "buffer_next"),
        ("space x", "buffer_close"),
        ("space Y", "copy_location"),
        ("space =", "format"),
        ("space h", "dashboard"),
        ("space J", "save_selection"),
        ("C-w left", "jump_view_left"),
        ("C-w right", "jump_view_right"),
        ("space t w", "toggle_soft_wrap"),
        ("space t b", "toggle_code_blocks"),
        ("space t d", "toggle_inline_diagnostics"),
        ("space t c", "toggle_color_preview"),
    ];
    for (k, command) in normal {
        assert_eq!(n(k), Lookup::Command(command), "{k}");
    }
    assert_eq!(n("space g"), Lookup::Prefix);
    assert_eq!(n("space t"), Lookup::Prefix);
    assert_eq!(n("space w"), Lookup::None);
    assert_eq!(n("space i"), Lookup::None);
    assert_eq!(n("space G"), Lookup::None);
    assert_eq!(n("] q"), Lookup::None);
    assert_eq!(n("[ q"), Lookup::None);
    assert_eq!(i("C-space"), Lookup::Command("completion"));
    assert_eq!(i("C-x"), Lookup::Command("completion"));
    assert_eq!(i("C-k"), Lookup::Command("signature_help"));
    assert_eq!(
        keymap.lookup_panel(&keys("C-n")),
        Lookup::Command("panel_down")
    );
    assert_eq!(
        keymap.lookup_panel(&keys("C-p")),
        Lookup::Command("panel_up")
    );
    assert_eq!(g("ret"), Lookup::Command("git_log_details"));
    assert_eq!(g("p"), Lookup::Command("git_log_branches"));
    assert_eq!(g("P"), Lookup::Command("git_log_filter"));
    assert_eq!(g("j"), Lookup::None);
}

type Tables = BTreeMap<String, BTreeSet<(String, String)>>;

/// The `Keys` and `Command` cells of every table row under a heading
/// that names a keymap table as `` (`[name]`) ``, up to the next `##`
/// heading that names none.
fn documented_bindings(text: &str) -> Tables {
    let mut tables = Tables::new();
    let mut table: Option<String> = None;
    for line in text.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            table = heading
                .split_once("(`[")
                .and_then(|(_, rest)| rest.split_once("]`)"))
                .map(|(name, _)| name.to_owned());
            continue;
        }
        let Some(name) = &table else {
            continue;
        };
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() < 4 || !cells[0].is_empty() || cells[1].starts_with("---") {
            continue;
        }
        let quoted = |cell: &str| -> Vec<String> {
            cell.split('`')
                .skip(1)
                .step_by(2)
                .map(str::to_owned)
                .collect()
        };
        let commands = quoted(cells[2]);
        let [command] = commands.as_slice() else {
            continue;
        };
        for typed in quoted(cells[1]) {
            let parsed = KeySequence::parse(&typed);
            assert!(parsed.is_ok(), "{name}: {typed}: {parsed:?}");
            let keys = parsed.map_or_default(|keys| keys.to_string());
            let fresh = tables
                .entry(name.clone())
                .or_default()
                .insert((keys, command.clone()));
            assert!(fresh, "{name}: {typed} listed twice");
        }
    }
    tables
}

#[test]
fn the_keymap_doc_lists_every_default_binding() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/keymap.md");
    let text = std::fs::read_to_string(&path);
    assert!(text.is_ok(), "{}: {text:?}", path.display());
    let documented = documented_bindings(&text.unwrap_or_default());
    let defaults: Tables = keymap::defaults()
        .modes
        .iter()
        .map(|table| {
            let bindings = table
                .bindings
                .iter()
                .filter_map(|binding| {
                    let command = binding.command.clone()?;
                    Some((binding.keys.to_string(), command))
                })
                .collect();
            (table.mode.clone(), bindings)
        })
        .collect();
    for (name, bindings) in &defaults {
        let listed = documented.get(name).cloned().unwrap_or_default();
        let missing: Vec<_> = bindings.difference(&listed).collect();
        let extra: Vec<_> = listed.difference(bindings).collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "[{name}] missing from docs/keymap.md: {missing:?}; not bound: {extra:?}"
        );
    }
    let unknown: Vec<_> = documented
        .keys()
        .filter(|name| !defaults.contains_key(*name))
        .collect();
    assert!(unknown.is_empty(), "{unknown:?}");
}
