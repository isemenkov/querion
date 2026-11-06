#[allow(dead_code)]
mod common;

use std::path::Path;
use std::time::Instant;

use common::{setup, state};
use glyph_config::keymap;
use glyph_config::{Key, KeyCode, KeySequence};
use glyph_editor::{Editor, EditorError, KeyPress, Keymap, Mode};

const N: Mode = Mode::Normal;
const S: Mode = Mode::Select;
const I: Mode = Mode::Insert;

fn editor(mode: Mode, marked: &str) -> Editor {
    let user = keymap::parse("", Path::new("keymap.toml")).unwrap_or_else(|err| panic!("{err:?}"));
    let mut editor = setup(mode, marked);
    let keymap = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_primary_selection(false);
    editor
}

fn press(key: Key) -> KeyPress {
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

fn try_keys(editor: &mut Editor, keys: &str) -> Result<(), EditorError> {
    let sequence = KeySequence::parse(keys).unwrap_or_else(|err| panic!("{err}"));
    let now = Instant::now();
    for key in sequence.keys() {
        editor.key(&press(*key), now)?;
    }
    Ok(())
}

fn keys(editor: &mut Editor, keys: &str) {
    try_keys(editor, keys).unwrap_or_else(|err| panic!("{keys}: {err}"));
}

/// The state and mode after typing `typed` on `before`.
fn after(before: &str, typed: &str) -> (String, Mode) {
    let mut editor = editor(N, before);
    keys(&mut editor, typed);
    (state(&editor), editor.mode())
}

fn check(before: &str, typed: &str, expected: &str, mode: Mode) {
    assert_eq!(
        after(before, typed),
        (expected.to_owned(), mode),
        "{typed} on {before:?}"
    );
}

fn register(editor: &Editor, name: char) -> Option<String> {
    editor.registers().get(name).map(|values| {
        values
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("|")
    })
}

#[test]
fn motions_extend_in_select_mode() {
    check("#[a|]#bcd", "v", "#[a|]#bcd", S);
    check("#[a|]#bcd", "v l l", "#[abc|]#d", S);
    check("#[a|]#bcde", "v 3 l", "#[abcd|]#e", S);
    check("a#[b|]#c\nxyz", "v j", "a#[bc\nxy|]#z", S);
    check("abc#[d|]#", "v g h", "#[|abcd]#", S);
    check("#[a|]#bcd", "v g l", "#[abcd|]#", S);
}

#[test]
fn crossing_the_anchor_keeps_its_grapheme() {
    check("a#[b|]#cde", "v l l h h h", "#[|ab]#cde", S);
    check("a#[b|]#cde", "v h l l", "a#[bc|]#de", S);
    check("ab#[|cd]#e", "v l l", "abc#[de|]#", S);
}

#[test]
fn select_mode_never_splits_a_grapheme() {
    let text = "\u{1f469}\u{200d}\u{1f4bb}e\u{301}\u{1f1fa}\u{1f1e6}\r\nb";
    check(
        "#[\u{1f469}\u{200d}\u{1f4bb}|]#e\u{301}\u{1f1fa}\u{1f1e6}\r\nb",
        "v l l l j",
        &format!("#[{text}|]#"),
        S,
    );
    check(
        "\u{1f469}\u{200d}\u{1f4bb}e\u{301}\u{1f1fa}\u{1f1e6}\r\n#[b|]#",
        "v k l",
        "\u{1f469}\u{200d}\u{1f4bb}#[|e\u{301}\u{1f1fa}\u{1f1e6}\r\nb]#",
        S,
    );
}

#[test]
fn select_mode_from_the_end_cursor() {
    check("ab\n#[|]#", "v k", "#[|ab\n]#", S);
    check("ab\n#[|]#", "v k j", "ab\n#[|]#", S);
}

#[test]
fn leaving_select_mode_keeps_the_ranges() {
    check("#[a|]#bcd", "v l l esc", "#[abc|]#d", N);
    check("#[a|]#bcd", "v l l v", "#[abc|]#d", N);
    check("#[a|]#bcd", "v l l v l", "abc#[d|]#", N);
}

/// The state and mode after typing `typed` on `before` in select mode.
fn check_select(before: &str, typed: &str, expected: &str, mode: Mode) {
    let mut editor = editor(S, before);
    keys(&mut editor, typed);
    assert_eq!(
        (state(&editor), editor.mode()),
        (expected.to_owned(), mode),
        "{typed} on {before:?}"
    );
}

#[test]
fn leaving_select_mode_fits_a_block_on_a_line_break() {
    check("()\n#[|]#", "v [ p ] p y", "(#[)|]#\n", N);
    check("()\n#[|]#", "v [ p ] p space y", "(#[)|]#\n", N);
    check_select("ab#[\n|]#cd", "space y", "a#[b|]#\ncd", N);
    check("()\n#[|]#", "v [ p ] p esc", "(#[)|]#\n", N);
    check("()\n#[|]#", "v [ p ] p v", "(#[)|]#\n", N);
    check_select("ab#[\n|]#cd", "y", "a#[b|]#\ncd", N);
    check_select("ab#[|\n]#cd", "esc", "a#[b|]#\ncd", N);
    check_select("ab#[\n|]#cd#(\n|)#", "y", "a#[b|]#\nc#(d|)#\n", N);
}

#[test]
fn leaving_select_mode_keeps_valid_ranges() {
    check_select("a\n#[\n|]#b", "y", "a\n#[\n|]#b", N);
    check_select("a\n#[|\n]#b", "esc", "a\n#[|\n]#b", N);
    check_select("a#[b\n|]#cd", "y", "a#[b\n|]#cd", N);
    check_select("a#[|b\n]#cd", "v", "a#[|b\n]#cd", N);
    check_select("ab\n#[|]#", "y", "ab\n#[|]#", N);
    check_select("ab#[\n|]#c#(d|)#", "y", "a#[b|]#\nc#(d|)#", N);
    check_select("#[|a]#b\n#(\n|)#c", "esc", "#[|a]#b\n#(\n|)#c", N);
}

#[test]
fn a_selected_line_break_is_acted_on() {
    let mut yanked = editor(S, "ab#[\n|]#cd");
    keys(&mut yanked, "y");
    assert_eq!(register(&yanked, '"').as_deref(), Some("\n"));
    check_select("ab#[\n|]#cd", "d", "ab#[c|]#d", N);
    check_select("ab#[\n|]#cd", "A-d", "ab#[c|]#d", N);
    check("#[x|]#b\n", "y j v [ p ] p R", "xb#[x|]#", N);
}

#[test]
fn leaving_select_mode_without_an_edit_fits() {
    let mut pasted = editor(S, "ab#[\n|]#cd");
    let result = try_keys(&mut pasted, "p");
    assert_eq!(result, Err(EditorError::EmptyRegister('"')));
    assert_eq!(
        (state(&pasted), pasted.mode()),
        ("a#[b|]#\ncd".to_owned(), N)
    );
    check_select("ab#[\n|]#cd", ": s / z / y / ret", "a#[b|]#\ncd", N);
    let mut deleted = editor(S, "ab#[\n|]#cd");
    let result = try_keys(&mut deleted, "\" ? d");
    assert_eq!(result, Err(EditorError::UnknownRegister('?')));
    assert_eq!(
        (state(&deleted), deleted.mode()),
        ("ab#[\n|]#cd".to_owned(), S)
    );
}

#[test]
fn actions_return_to_normal_mode() {
    let mut editor = editor(N, "#[a|]#bcd");
    keys(&mut editor, "v l d");
    assert_eq!((state(&editor), editor.mode()), ("#[c|]#d".to_owned(), N));
    assert_eq!(register(&editor, '"').as_deref(), Some("ab"));
    let mut editor = editor_in("#[a|]#bcd", "v l y");
    assert_eq!((state(&editor), editor.mode()), ("#[ab|]#cd".to_owned(), N));
    assert_eq!(register(&editor, '"').as_deref(), Some("ab"));
    keys(&mut editor, "v l A-d");
    assert_eq!((state(&editor), editor.mode()), ("#[d|]#".to_owned(), N));
    assert_eq!(register(&editor, '"').as_deref(), Some("ab"));
    check("#[a|]#b", "y l v p", "ab#[a|]#", N);
    check("#[a|]#bcd", "v l y l l v P", "abc#[ab|]#d", N);
    check("#[a|]#bcd", "v l y l l v R", "abc#[ab|]#", N);
}

fn editor_in(before: &str, typed: &str) -> Editor {
    let mut editor = editor(N, before);
    keys(&mut editor, typed);
    editor
}

#[test]
fn insert_commands_enter_insert_mode_from_select() {
    check("#[a|]#bcd", "v l i", "#[|]#abcd", I);
    check("#[a|]#bcd", "v l a", "ab#[|]#cd", I);
    check("#[a|]#b\ncd", "v o", "ab\n#[|]#\ncd", I);
}

#[test]
fn selection_commands_stay_in_select_mode() {
    check("#[a|]#b\ncd", "v x", "#[ab\n|]#cd", S);
    check("#[a|]#b\ncd", "v x j", "#[ab\ncd|]#", S);
    check("#[a|]#b\ncd", "v %", "#[ab\ncd|]#", S);
    check("a#[b|]#cd", "v l ;", "ab#[c|]#d", S);
}

#[test]
fn undo_in_select_mode_keeps_the_mode() {
    check("#[a|]#bcd", "d v l u", "#[a|]#bcd", S);
    check("#[a|]#bcd", "v l d v u", "#[ab|]#cd", S);
    check("#[a|]#bcd", "v l d u v", "a#[b|]#cd", S);
}

#[test]
fn count_and_register_in_select_mode() {
    let mut editor = editor_in("#[a|]#bcd", "v 2 l 3 \" a y");
    assert_eq!((state(&editor), editor.mode()), ("#[abc|]#d".to_owned(), N));
    assert_eq!(register(&editor, 'a').as_deref(), Some("abc"));
    keys(&mut editor, "v \" b 2 l");
    assert_eq!(editor.pending().to_string(), "");
    assert_eq!(state(&editor), "#[abcd|]#");
}

#[test]
fn collapse_and_flip() {
    check("#[abc|]#d", ";", "ab#[c|]#d", N);
    check("#[|abc]#d", ";", "#[a|]#bcd", N);
    check("#[abc|]#d", "A-;", "#[|abc]#d", N);
    check("#[abc|]#d", "A-; ;", "#[a|]#bcd", N);
    check("#[a|]#bcd", "A-;", "#[|a]#bcd", N);
    check("#[ab\n|]#cd", ";", "a#[b|]#\ncd", N);
}

#[test]
fn keep_and_remove_primary() {
    check("#(a|)#b#[c|]#d", ",", "ab#[c|]#d", N);
    check("#(a|)#b#[c|]#d#(e|)#", "A-,", "#(a|)#bcd#[e|]#", N);
    check("#(a|)#b#[c|]#", "A-,", "#[a|]#bc", N);
    let mut editor = editor(N, "a#[b|]#");
    assert_eq!(
        try_keys(&mut editor, "A-,"),
        Err(EditorError::OnlySelection)
    );
    assert_eq!(state(&editor), "a#[b|]#");
}

#[test]
fn rotate_with_count_and_wrapping() {
    let three = "#[a|]##(b|)##(c|)#";
    check(three, ")", "#(a|)##[b|]##(c|)#", N);
    check(three, "2 )", "#(a|)##(b|)##[c|]#", N);
    check(three, "4 )", "#(a|)##[b|]##(c|)#", N);
    check(three, "(", "#(a|)##(b|)##[c|]#", N);
    check(three, "2 (", "#(a|)##[b|]##(c|)#", N);
    check(three, "3 (", three, N);
    check("#[a|]#b", ")", "#[a|]#b", N);
}

#[test]
fn copy_on_the_next_and_previous_line() {
    check("#[a|]#bc\nde\nf", "C", "#(a|)#bc\n#[d|]#e\nf", N);
    check("a#[b|]#c\nd\nxyz", "C", "a#(b|)#c\nd\nx#[y|]#z", N);
    check("abc\nd\nx#[y|]#z", "A-C", "a#[b|]#c\nd\nx#(y|)#z", N);
    check("#[a|]#b\nc", "A-C", "#[a|]#b\nc", N);
    check("a\n#[b|]#", "C", "a\n#[b|]#", N);
    check("#[a|]#\nb\nc\nd", "2 C", "#(a|)#\n#(b|)#\n#[c|]#\nd", N);
    check(
        "#[a|]#\nb\nc\nd",
        "9 C",
        "#(a|)#\n#(b|)#\n#(c|)#\n#[d|]#",
        N,
    );
    check("#[a\nb|]#\nc\nd\ne", "C", "#(a\nb|)#\n#[c\nd|]#\ne", N);
    check("#[a|]#\n#(b|)#", "C", "#(a|)#\n#[b|]#", N);
    check("#[|ab]#c\nxyz", "C", "#(|ab)#c\n#[|xy]#z", N);
    check("a#[b|]#\n\nc", "C", "a#[b|]#\n\nc", N);
    check("#[a|]#\n\nc", "C", "#(a|)#\n#[\n|]#c", N);
    check("#[a|]#b\n", "C", "#(a|)#b\n#[|]#", N);
}

#[test]
fn copy_of_a_line_selection_matches_helix() {
    check("#[ab\n|]#cd\nxyz", "C", "#(ab\n|)##[cd\n|]#xyz", N);
    check("#[ab\n|]#xyz", "C", "#(ab\n|)##[xyz|]#", N);
    check("#[ab\n|]#c\nxyz", "C", "#(ab\n|)#c\n#[xyz|]#", N);
}

#[test]
fn copy_in_select_mode_then_extend_every_range() {
    check("#[a|]#b\ncd", "v C l", "#(ab|)#\n#[cd|]#", S);
}

#[test]
fn split_on_newline() {
    check("#[ab\ncd\nef|]#", "A-s", "#(ab|)#\n#(cd|)#\n#[ef|]#", N);
    check("#[ab\ncd\n|]#ef", "A-s", "#(ab|)#\n#[cd|]#\nef", N);
    check("#[a\r\nb|]#", "A-s", "#(a|)#\r\n#[b|]#", N);
    check("a\n#[\n|]#b", "A-s", "a\n#[\n|]#b", N);
    check("#[a\n\nb|]#", "A-s", "#(a|)#\n\n#[b|]#", N);
    check("#[|a\nb]#", "A-s", "#[|a]#\n#(|b)#", N);
    check("a#[bc|]#", "A-s", "a#[bc|]#", N);
    check(
        "#[ab\nc|]##(d\ne|)#",
        "A-s",
        "#(ab|)#\n#[c|]##(d|)#\n#(e|)#",
        N,
    );
}

fn revisions(editor: &Editor) -> usize {
    editor.focused_document().history().revision_count()
}

#[test]
fn edits_on_three_ranges_are_one_undo_step() {
    let marked = "#[a|]#b#(c|)#d#(e|)#f";
    for (typed, expected) in [
        ("d", "#[b|]##(d|)##(f|)#"),
        ("y p", "a#[a|]#bc#(c|)#de#(e|)#f"),
        ("R", "#[a|]#b#(c|)#d#(e|)#f"),
    ] {
        let mut editor = editor(N, marked);
        if typed == "R" {
            keys(&mut editor, "y");
        }
        keys(&mut editor, typed);
        assert_eq!(state(&editor), expected, "{typed}");
        assert_eq!(revisions(&editor), 2, "{typed}");
        keys(&mut editor, "u");
        assert_eq!(state(&editor), marked, "{typed}");
    }
    let mut editor = editor(N, marked);
    keys(&mut editor, "i");
    assert!(
        editor
            .insert_text("X", Instant::now())
            .unwrap_or_else(|err| panic!("{err}"))
    );
    keys(&mut editor, "esc");
    assert_eq!(state(&editor), "X#[a|]#bX#(c|)#dX#(e|)#f");
    assert_eq!(revisions(&editor), 2);
    keys(&mut editor, "u");
    assert_eq!(editor.focused_document().text().to_string(), "abcdef");
}
