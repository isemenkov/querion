#[allow(dead_code)]
mod common;

use std::path::Path;
use std::time::Instant;

use common::{setup, state};
use glyph_config::keymap;
use glyph_config::{Key, KeyCode, KeySequence, Modifiers};
use glyph_editor::{Editor, KeyPress, Keymap, Lookup, MAX_COUNT, Mode};
use proptest::prelude::*;

const N: Mode = Mode::Normal;
const I: Mode = Mode::Insert;

fn keymap_with(source: &str) -> Keymap {
    let user =
        keymap::parse(source, Path::new("keymap.toml")).unwrap_or_else(|err| panic!("{err:?}"));
    let editor = Editor::with_builtin_commands();
    Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"))
}

fn editor(mode: Mode, marked: &str) -> Editor {
    let mut editor = setup(mode, marked);
    editor.set_keymap(keymap_with(""));
    editor
}

fn key(text: &str) -> Key {
    Key::parse(text).unwrap_or_else(|err| panic!("{err}"))
}

/// The key as a US layout reports it: characters and `space` type their
/// text unless `C-` or `A-` is held.
fn press(text: &str) -> KeyPress {
    let key = key(text);
    let typed = match key.code {
        KeyCode::Char(c) => Some(c.to_string()),
        _ => None,
    };
    KeyPress {
        key,
        fallback: None,
        text: typed,
    }
}

fn send(editor: &mut Editor, press: &KeyPress) {
    editor
        .key(press, Instant::now())
        .unwrap_or_else(|err| panic!("{}: {err}", press.key));
}

/// Presses each key of `keys`, written in key notation.
fn keys(editor: &mut Editor, keys: &str) {
    let sequence = KeySequence::parse(keys).unwrap_or_else(|err| panic!("{err}"));
    for key in sequence.keys() {
        send(editor, &press(&key.to_string()));
    }
}

fn after(mode: Mode, before: &str, typed: &str) -> Editor {
    let mut editor = editor(mode, before);
    keys(&mut editor, typed);
    editor
}

fn pending(editor: &Editor) -> String {
    editor.pending().to_string()
}

const LINES: &str = "#[0|]#\n1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";

#[test]
fn a_key_runs_its_command() {
    let editor = after(N, "#[a|]#\nb\nc\nd\n", "j");
    assert_eq!(state(&editor), "a\n#[b|]#\nc\nd\n");
    assert!(editor.pending().is_empty());
}

#[test]
fn a_count_repeats_the_command() {
    let editor = after(N, "#[a|]#\nb\nc\nd\n", "3 j");
    assert_eq!(state(&editor), "a\nb\nc\n#[d|]#\n");
    assert!(editor.pending().is_empty());
}

#[test]
fn zero_extends_a_count() {
    let mut editor = editor(N, LINES);
    keys(&mut editor, "1 0");
    assert_eq!(pending(&editor), "10");
    keys(&mut editor, "j");
    assert_eq!(
        editor
            .focused_document()
            .text()
            .char_to_line(cursor(&editor)),
        10
    );
}

#[test]
fn zero_alone_is_dropped() {
    let mut editor = editor(N, LINES);
    keys(&mut editor, "0");
    assert!(editor.pending().is_empty());
    assert_eq!(state(&editor), LINES);
    keys(&mut editor, "0 j");
    assert_eq!(
        editor
            .focused_document()
            .text()
            .char_to_line(cursor(&editor)),
        1
    );
}

#[test]
fn the_count_saturates() {
    let mut editor = editor(N, "#[a|]#b\n");
    keys(&mut editor, "9 9 9 9 9 9 9 9");
    assert_eq!(
        editor.pending().count().map(std::num::NonZeroUsize::get),
        Some(MAX_COUNT)
    );
    keys(&mut editor, "l");
    assert_eq!(state(&editor), "a#[b|]#\n");
}

#[test]
fn a_sequence_waits_then_runs() {
    let mut editor = editor(N, "ab#[c|]#\n");
    keys(&mut editor, "g");
    assert_eq!(pending(&editor), "g");
    assert_eq!(state(&editor), "ab#[c|]#\n");
    keys(&mut editor, "h");
    assert_eq!(state(&editor), "#[a|]#bc\n");
    assert!(editor.pending().is_empty());
}

#[test]
fn count_and_keys_are_both_pending() {
    let mut editor = editor(N, "#[a|]#\nb\n");
    keys(&mut editor, "3 g");
    assert_eq!(pending(&editor), "3 g");
    keys(&mut editor, "x");
    assert!(editor.pending().is_empty());
    assert_eq!(state(&editor), "#[a|]#\nb\n");
}

#[test]
fn an_unbound_key_ends_the_sequence() {
    let mut editor = editor(N, "ab#[c|]#\n");
    keys(&mut editor, "g x");
    assert!(editor.pending().is_empty());
    assert_eq!(state(&editor), "ab#[c|]#\n");
    keys(&mut editor, "h");
    assert_eq!(state(&editor), "a#[b|]#c\n");
}

#[test]
fn esc_cancels_a_sequence_without_a_mode_change() {
    let mut editor = editor(N, "#[a|]#\nb\nc\n");
    keys(&mut editor, "2 g esc");
    assert!(editor.pending().is_empty());
    assert_eq!(editor.mode(), N);
    keys(&mut editor, "j");
    assert_eq!(state(&editor), "a\n#[b|]#\nc\n");
}

#[test]
fn typing_in_insert_mode_is_one_undo_step() {
    let mut editor = editor(N, "#[a|]#b\n");
    keys(&mut editor, "i x y esc");
    assert_eq!(editor.mode(), N);
    assert_eq!(editor.focused_document().text().to_string(), "xyab\n");
    keys(&mut editor, "u");
    assert_eq!(editor.focused_document().text().to_string(), "ab\n");
}

#[test]
fn space_types_a_space() {
    let editor = after(I, "#[|]#a\n", "space");
    assert_eq!(state(&editor), " #[|]#a\n");
}

#[test]
fn ctrl_and_alt_keys_do_not_type() {
    let editor = after(I, "#[|]#a\n", "C-x A-y");
    assert_eq!(state(&editor), "#[|]#a\n");
}

#[test]
fn control_text_does_not_type() {
    let mut editor = editor(I, "#[|]#a\n");
    send(
        &mut editor,
        &KeyPress {
            key: key("f5"),
            fallback: None,
            text: Some("\u{1b}".to_owned()),
        },
    );
    assert_eq!(state(&editor), "#[|]#a\n");
}

#[test]
fn unbound_text_in_normal_mode_does_nothing() {
    let editor = after(N, "#[a|]#b\n", "z");
    assert_eq!(state(&editor), "#[a|]#b\n");
    assert!(editor.pending().is_empty());
}

fn cyrillic(c: char, fallback: &str) -> KeyPress {
    KeyPress {
        key: Key::new(KeyCode::Char(c), Modifiers::NONE),
        fallback: Some(key(fallback)),
        text: Some(c.to_string()),
    }
}

#[test]
fn the_fallback_finds_normal_mode_bindings() {
    let mut editor = editor(N, "#[a|]#\nbc\n");
    send(&mut editor, &cyrillic('о', "j"));
    assert_eq!(state(&editor), "a\n#[b|]#c\n");
    send(&mut editor, &cyrillic('п', "g"));
    assert_eq!(pending(&editor), "g");
    send(&mut editor, &cyrillic('д', "l"));
    assert_eq!(state(&editor), "a\nb#[c|]#\n");
}

#[test]
fn the_fallback_is_not_used_for_typed_text() {
    let mut editor = editor(I, "#[|]#a\n");
    send(&mut editor, &cyrillic('о', "j"));
    assert_eq!(state(&editor), "о#[|]#a\n");
}

#[test]
fn the_fallback_is_used_for_ctrl_keys_in_insert_mode() {
    let mut editor = editor(I, "#[|]#a\n");
    editor.set_keymap(keymap_with("[insert]\nC-x = \"normal_mode\"\n"));
    send(
        &mut editor,
        &KeyPress {
            key: Key::new(KeyCode::Char('ч'), Modifiers::CTRL),
            fallback: Some(key("C-x")),
            text: Some("ч".to_owned()),
        },
    );
    assert_eq!(editor.mode(), N);
    assert_eq!(editor.focused_document().text().to_string(), "a\n");
}

#[test]
fn a_mode_change_clears_the_pending_keys() {
    let mut editor = editor(N, "#[a|]#\n");
    keys(&mut editor, "2 g");
    editor.set_mode(I);
    assert!(editor.pending().is_empty());
}

#[test]
fn a_focus_change_or_a_new_keymap_clears_the_pending_keys() {
    let mut editor = editor(N, "#[a|]#\n");
    let first = editor.focused();
    let heir = editor.layout().leaves()[0];
    editor
        .open_view(editor.focused_view().document())
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "g");
    editor.focus(first).unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.pending().is_empty());
    keys(&mut editor, "g");
    editor.focus(first).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(pending(&editor), "g");
    editor
        .close_view(first)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.focused(), heir);
    assert!(editor.pending().is_empty());
    keys(&mut editor, "3");
    editor.set_keymap(keymap_with(""));
    assert!(editor.pending().is_empty());
}

#[test]
fn insert_mode_arrows_split_the_undo_step() {
    let mut editor = editor(N, "#[x|]#y\n");
    keys(&mut editor, "i a right b esc");
    assert_eq!(editor.focused_document().text().to_string(), "axby\n");
    keys(&mut editor, "u");
    assert_eq!(editor.focused_document().text().to_string(), "axy\n");
    keys(&mut editor, "u");
    assert_eq!(editor.focused_document().text().to_string(), "xy\n");
}

#[test]
fn insert_mode_home_and_end() {
    let mut editor = editor(I, "ab#[|]#c\n");
    keys(&mut editor, "home");
    assert_eq!(state(&editor), "#[|]#abc\n");
    keys(&mut editor, "end");
    assert_eq!(state(&editor), "abc#[|]#\n");
}

#[test]
fn normal_mode_arrows() {
    let editor = after(N, "#[a|]#b\ncd\n", "down right");
    assert_eq!(state(&editor), "ab\nc#[d|]#\n");
    let editor = after(N, "ab\nc#[d|]#\n", "up left");
    assert_eq!(state(&editor), "#[a|]#b\ncd\n");
}

fn cursor(editor: &Editor) -> usize {
    glyph_editor::cursor_position(
        editor.focused_document().text().slice(..),
        editor.focused_view().selection().primary(),
    )
}

const ALPHABET: [&str; 14] = [
    "h",
    "j",
    "l",
    "g",
    "0",
    "3",
    "9",
    "i",
    "a",
    "esc",
    "x",
    "z",
    "left",
    "backspace",
];

proptest! {
    #[test]
    fn random_keys_keep_the_pending_input_valid(
        picks in proptest::collection::vec(0..ALPHABET.len(), 0..60)
    ) {
        let mut editor = editor(N, "#[a|]#b\ncd\n\nef\n");
        for pick in picks {
            send(&mut editor, &press(ALPHABET[pick]));
            let pending = editor.pending();
            if !pending.keys().is_empty() {
                prop_assert_eq!(
                    editor.keymap().lookup(editor.mode(), pending.keys()),
                    Lookup::Prefix
                );
            }
            prop_assert!(pending.count().is_none_or(|count| count.get() <= MAX_COUNT));
            prop_assert!(pending.count().is_none() || editor.mode() == N);
        }
    }
}
