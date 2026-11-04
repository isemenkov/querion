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
    KeySequence::parse(text)
        .map(|seq| seq.keys().to_vec())
        .unwrap_or_default()
}

#[test]
fn builtin_keymap_resolves_against_builtin_commands() {
    let keymap = builtin();
    assert!(!keymap.is_empty());
    let editor = Editor::with_builtin_commands();
    let bound: BTreeSet<&str> = [Mode::Normal, Mode::Insert]
        .into_iter()
        .flat_map(|mode| keymap.bindings(mode).map(|(_, name)| name))
        .collect();
    let commands: BTreeSet<&str> = editor
        .registry()
        .iter()
        .map(|c| c.name)
        .filter(|&name| name != "insert_register")
        .collect();
    assert_eq!(bound, commands);
    assert_eq!(keymap.len(), 41);
}

#[test]
fn builtin_bindings() {
    let keymap = builtin();
    let n = |k| keymap.lookup(Mode::Normal, &keys(k));
    let i = |k| keymap.lookup(Mode::Insert, &keys(k));
    assert_eq!(n("h"), Lookup::Command("move_char_left"));
    assert_eq!(n("g h"), Lookup::Command("goto_line_start"));
    assert_eq!(n("home"), Lookup::Command("goto_line_start"));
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
            "{USER}:4: no mode named visual, use normal or insert"
        )])
    );
}

#[test]
fn every_problem_is_reported_and_the_keymap_rejected() {
    assert_eq!(
        resolve("[normal]\nw = \"nope\"\n[Insert]\n[insert]\nx = \"also_nope\"\n").err(),
        Some(vec![
            format!("{USER}:2: no command named nope"),
            format!("{USER}:3: no mode named Insert, use normal or insert"),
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
    assert_eq!(resolved.map_err(|errors| errors.len()).err(), Some(41));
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
