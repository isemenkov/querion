use std::path::Path;
use std::time::Instant;

use crate::common::{parse, setup, state};
use querion_config::keymap;
use querion_config::{Key, KeyCode, KeySequence};
use querion_core::grapheme::{SCAN_CAP, is_grapheme_boundary};
use querion_editor::{
    DEFAULT_REGISTER, Editor, EditorError, KeyPress, Keymap, Mode, cursor_position,
};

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

fn check_in(mode: Mode, before: &str, typed: &str, expected: &str, after: Mode) {
    let mut editor = editor(mode, before);
    keys(&mut editor, typed);
    assert_eq!(
        (state(&editor), editor.mode()),
        (expected.to_owned(), after),
        "{typed} on {before:?}"
    );
}

fn check(before: &str, typed: &str, expected: &str) {
    check_in(N, before, typed, expected, N);
}

fn typed(editor: &mut Editor, line: &str) -> Result<(), EditorError> {
    editor.run_typed(line, Instant::now())
}

#[test]
fn word_motions_select_in_normal_mode() {
    check("#[a|]#b cd", "w", "#[ab |]#cd");
    check("#[a|]#a bb cc dd", "3 w", "aa bb #[cc |]#dd");
    check("#[a|]#b cd", "e", "#[ab|]# cd");
    check("#[a|]#b cd", "2 e", "ab#[ cd|]#");
    check("ab c#[d|]#", "b", "ab #[|cd]#");
    check("ab c#[d|]#", "2 b", "#[|ab ]#cd");
    check("#[a|]#.b c", "w", "a#[.|]#b c");
    check("#[a|]#.b c", "W", "#[a.b |]#c");
    check("#[a|]#.b c", "E", "#[a.b|]# c");
    check("a.b #[c|]#", "B", "#[|a.b ]#c");
    check("a#[b|]#\ncd", "w", "ab\n#[cd|]#");
    check("#[a|]#b\ncd", "w", "#[ab|]#\ncd");
    check("a#[b|]#", "w", "a#[b|]#");
    check("#[a|]#b", "b", "#[a|]#b");
}

#[test]
fn w_d_deletes_a_word() {
    let mut editor = editor(N, "#[a|]#b cd");
    keys(&mut editor, "w d");
    assert_eq!(state(&editor), "#[c|]#d");
    let yanked = editor
        .registers()
        .get(DEFAULT_REGISTER)
        .map(|values| values.iter().map(ToString::to_string).collect::<Vec<_>>());
    assert_eq!(yanked, Some(vec!["ab ".to_owned()]));
}

#[test]
fn word_motions_extend_in_select_mode() {
    check_in(N, "#[a|]#a bb cc", "v w w", "#[aa bb |]#cc", S);
    check_in(N, "aa #[b|]#b cc", "v w b", "aa #[b|]#b cc", S);
    check_in(N, "aa #[b|]#b cc", "v w b b", "#[|aa b]#b cc", S);
    check_in(N, "#[a|]#a bb", "v e", "#[aa|]# bb", S);
}

#[test]
fn find_and_till() {
    check("#[a|]#bxcx", "f x", "#[abx|]#cx");
    check("#[a|]#bxcx", "2 f x", "#[abxcx|]#");
    check("#[a|]#bxcx", "3 f x", "#[a|]#bxcx");
    check("#[a|]#bxcx", "t x", "#[ab|]#xcx");
    check("#[a|]#xbx", "t x", "#[axb|]#x");
    check("xaxb#[c|]#", "F x", "xa#[|xbc]#");
    check("xaxb#[c|]#", "T x", "xax#[|bc]#");
    check("xax#[c|]#", "T x", "x#[|axc]#");
    check("#[a|]#b\ncd", "f ret", "#[ab\n|]#cd");
    check("#[a|]#b\r\ncd\ne", "2 f ret", "#[ab\r\ncd\n|]#e");
    check("#[a|]#b\tc", "f tab", "#[ab\t|]#c");
    check("#[a|]#bc", "f z", "#[a|]#bc");
    check("#[a|]#e\u{301}e", "f e", "#[ae\u{301}e|]#");
}

#[test]
fn find_extends_in_select_mode() {
    check_in(N, "#[a|]#bxcx", "v f x f x", "#[abxcx|]#", S);
    check_in(N, "xa#[b|]#cx", "v F x", "#[|xab]#cx", S);
}

#[test]
fn waiting_for_the_char_shows_and_cancels() {
    let mut editor = editor(N, "#[a|]#bc");
    keys(&mut editor, "f");
    assert_eq!(editor.pending().to_string(), "f");
    assert_eq!(editor.pending().waiting(), Some("find_next_char"));
    keys(&mut editor, "esc");
    assert!(editor.pending().is_empty());
    assert_eq!(state(&editor), "#[a|]#bc");
    keys(&mut editor, "l");
    assert_eq!(state(&editor), "a#[b|]#c");
    keys(&mut editor, "f C-a");
    assert!(editor.pending().is_empty());
    assert_eq!(state(&editor), "a#[b|]#c");
    keys(&mut editor, "f left l");
    assert_eq!(state(&editor), "ab#[c|]#");
}

#[test]
fn the_wait_keeps_count_and_register() {
    let mut editor = editor(N, "#[a|]#bxcxdx");
    keys(&mut editor, "\" a 2 f");
    assert_eq!(editor.pending().to_string(), "2 \"a f");
    assert_eq!(editor.pending().register(), Some('a'));
    keys(&mut editor, "x");
    assert_eq!(state(&editor), "#[abxcx|]#dx");
    assert!(editor.pending().is_empty());
}

#[test]
fn digits_and_the_register_prefix_are_chars_while_waiting() {
    check("#[a|]#b1c", "f 1", "#[ab1|]#c");
    check("#[a|]#b\"c", "f \"", "#[ab\"|]#c");
}

#[test]
fn a_mode_change_drops_the_wait() {
    let mut editor = editor(N, "#[a|]#bc");
    keys(&mut editor, "f");
    editor.set_mode(I);
    assert!(editor.pending().is_empty());
    keys(&mut editor, "x");
    assert_eq!(editor.focused_document().text().to_string(), "xabc");
}

#[test]
fn a_command_run_by_name_waits_too() {
    let mut editor = editor(N, "#[a|]#bxc");
    keys(&mut editor, ":");
    for c in "find_next_char".chars() {
        let key = Key::new(KeyCode::Char(c), querion_config::Modifiers::NONE);
        editor
            .key(&press(key), Instant::now())
            .unwrap_or_else(|err| panic!("{err}"));
    }
    keys(&mut editor, "ret");
    assert_eq!(editor.pending().to_string(), "find_next_char");
    keys(&mut editor, "x");
    assert_eq!(state(&editor), "#[abx|]#c");
}

#[test]
fn paragraphs() {
    let text = "#[a|]#\nb\n\nc\nd\n";
    check(text, "] p", "#[a\nb\n\n|]#c\nd\n");
    check(text, "2 ] p", "#[a\nb\n\nc\nd\n|]#");
    check("a\nb\n#[\n|]#c\nd\n", "] p", "a\nb\n\n#[c\nd\n|]#");
    check("a\nb\n\nc\n#[d|]#\n", "[ p", "a\nb\n\n#[|c\nd]#\n");
    check("a\nb\n\n#[c|]#\nd\n", "[ p", "#[|a\nb\n\n]#c\nd\n");
    check("a\nb\n\nc\n#[d|]#\n", "2 [ p", "#[|a\nb\n\nc\nd]#\n");
    check("#[a|]#b", "] p", "#[ab|]#");
    check_in(N, text, "v ] p", "#[a\nb\n\n|]#c\nd\n", S);
}

#[test]
fn goto_lines() {
    let text = "a\nb\n#[c|]#\nd\n";
    check(text, "g g", "#[a|]#\nb\nc\nd\n");
    check(text, "2 g g", "a\n#[b|]#\nc\nd\n");
    check(text, "G", "a\nb\nc\n#[d|]#\n");
    check(text, "1 G", "#[a|]#\nb\nc\nd\n");
    check(text, "9 9 9 G", "a\nb\nc\n#[d|]#\n");
    check(text, "g e", "a\nb\nc\n#[d|]#\n");
    check("#[a|]#\nb", "G", "a\n#[b|]#");
    check("#[a|]#\n\n", "G", "a\n#[\n|]#");
    check("  a\nb#[c|]#", "g g", "#[ |]# a\nbc");
    check_in(N, text, "v g g", "#[|a\nb\nc]#\nd\n", S);
}

#[test]
fn goto_typed() {
    let text = "a\nb\n#[c|]#\nd\n";
    let mut editor = editor(N, text);
    assert_eq!(typed(&mut editor, "goto 2"), Ok(()));
    assert_eq!(state(&editor), "a\n#[b|]#\nc\nd\n");
    assert_eq!(typed(&mut editor, "g 4"), Ok(()));
    assert_eq!(state(&editor), "a\nb\nc\n#[d|]#\n");
    assert_eq!(typed(&mut editor, "goto 0"), Ok(()));
    assert_eq!(state(&editor), "#[a|]#\nb\nc\nd\n");
    assert_eq!(typed(&mut editor, "goto 99"), Ok(()));
    assert_eq!(state(&editor), "a\nb\nc\n#[d|]#\n");
    assert_eq!(
        typed(&mut editor, "goto x"),
        Err(EditorError::NotALineNumber("x".to_owned()))
    );
    assert_eq!(
        typed(&mut editor, "goto -1"),
        Err(EditorError::NotALineNumber("-1".to_owned()))
    );
    assert_eq!(
        typed(&mut editor, "goto"),
        Err(EditorError::MissingArgument {
            command: "goto".to_owned(),
            what: "line number",
        })
    );
    assert_eq!(state(&editor), "a\nb\nc\n#[d|]#\n");
}

#[test]
fn match_brackets() {
    check("#[(|]#a[b]c)", "m m", "(a[b]c#[)|]#");
    check("(a[b]c#[)|]#", "m m", "#[(|]#a[b]c)");
    check("(a#[[|]#b]c)", "m m", "(a[b#[]|]#c)");
    check("#[(|]#(a))", "m m", "((a)#[)|]#");
    check("(#[(|]#a))", "m m", "((a#[)|]#)");
    check_in(N, "#[(|]#ab)", "v m m", "#[(ab)|]#", S);
    for marked in ["#[a|]#(b)", "#[(|]#ab", "(ab#[]|]#"] {
        let mut editor = editor(N, marked);
        assert_eq!(
            try_keys(&mut editor, "m m"),
            Err(EditorError::NoMatchingBracket),
            "{marked}"
        );
        assert_eq!(state(&editor), marked);
    }
}

#[test]
fn match_brackets_moves_the_ranges_that_have_a_match() {
    check("#[(|]#a) #(b|)#", "m m", "(a#[)|]# #(b|)#");
}

#[test]
fn vertical_motion_keeps_the_column() {
    let text = "abc#[d|]#\nxy\nabcd";
    check(text, "j", "abcd\nx#[y|]#\nabcd");
    check(text, "j j", "abcd\nxy\nabc#[d|]#");
    check(text, "j j k", "abcd\nx#[y|]#\nabcd");
    check(text, "j j k k", "abc#[d|]#\nxy\nabcd");
    check(text, "2 j", "abcd\nxy\nabc#[d|]#");
    check(text, "j h j", "abcd\nxy\n#[a|]#bcd");
    check("abc#[d|]#\n\nabcd", "j j", "abcd\n\nabc#[d|]#");
    check_in(N, text, "v j j", "abc#[d\nxy\nabcd|]#", S);
    check_in(N, text, "j v j", "abcd\nx#[y\nabcd|]#", S);
}

#[test]
fn cursors_merged_on_a_short_line_lose_their_columns() {
    check("a#[b|]#c#(d|)#\nx\nabcd", "j j", "abcd\nx\n#[a|]#bcd");
}

#[test]
fn an_edit_drops_the_column() {
    let mut editor = editor(N, "abc#[d|]#\nxy\nabcd");
    keys(&mut editor, "j d");
    assert_eq!(state(&editor), "abcd\n#[x|]#\nabcd");
    keys(&mut editor, "j");
    assert_eq!(state(&editor), "abcd\nx\n#[a|]#bcd");
}

#[test]
fn a_new_selection_drops_the_column() {
    let mut editor = editor(N, "abc#[d|]#\nxy\nabcd");
    keys(&mut editor, "j");
    let (_, selection) = parse("abcd\n#[x|]#y\nabcd");
    let view = editor.focused();
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "j");
    assert_eq!(state(&editor), "abcd\nxy\n#[a|]#bcd");
}

#[test]
fn each_range_keeps_its_column() {
    check(
        "abc#[d|]#\nxy\nab#(c|)#d",
        "j j",
        "abcd\nxy\nab#(c|)##[d|]#",
    );
}

#[test]
fn insert_mode_is_unchanged() {
    let mut editor = editor(I, "#[|]#ab cd");
    keys(&mut editor, "w f x");
    assert_eq!(editor.focused_document().text().to_string(), "wfxab cd");
}

fn cursor(editor: &Editor) -> usize {
    let text = editor.focused_document().text().slice(..);
    cursor_position(text, editor.focused_view().selection().primary())
}

fn press_until(editor: &mut Editor, key: &str, stop: usize) -> usize {
    let mut presses = 0;
    while cursor(editor) != stop {
        let before = cursor(editor);
        keys(editor, key);
        assert_ne!(cursor(editor), before, "{key} at {before}");
        presses += 1;
        assert!(
            presses <= 4,
            "{key} took more than 4 presses to reach {stop}"
        );
    }
    presses
}

#[test]
fn keys_cross_a_huge_cluster_in_pieces() {
    let marks = "\u{301}".repeat(3 * SCAN_CAP / 2);
    let mut editor = editor(N, &format!("#[a|]#{marks}x\n"));
    let last = editor.focused_document().text().len_chars() - 2;
    assert_eq!(press_until(&mut editor, "l", last), 3);
    assert_eq!(press_until(&mut editor, "h", 0), 3);
    keys(&mut editor, "l d");
    let text = editor.focused_document().text();
    assert!(text.len_chars() < last + 2);
    assert!(text.len_chars() > 2);
    assert!(is_grapheme_boundary(text.slice(..), cursor(&editor)));
    keys(&mut editor, "x d");
    assert_eq!(editor.focused_document().text().to_string(), "");
}
