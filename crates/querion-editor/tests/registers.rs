use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::common::{file_editor, setup, state};
use querion_config::keymap;
use querion_config::{Key, KeyCode, KeySequence};
use querion_core::Rope;
use querion_editor::{
    Editor, EditorError, Invocation, KeyPress, Keymap, MAX_HELD, Mode, PasteError, Place,
    PromptKind, Request, SelectionTarget,
};

const N: Mode = Mode::Normal;
const I: Mode = Mode::Insert;
const CLIPBOARD: SelectionTarget = SelectionTarget::Clipboard;
const PRIMARY: SelectionTarget = SelectionTarget::Primary;

fn editor(mode: Mode, marked: &str) -> Editor {
    let user = keymap::parse("", Path::new("keymap.toml")).unwrap_or_else(|err| panic!("{err:?}"));
    let mut editor = setup(mode, marked);
    let keymap = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_primary_selection(false);
    editor
}

/// An editor that reaches the system clipboard, its requests taken.
fn system(mode: Mode, marked: &str) -> Editor {
    let mut editor = editor(mode, marked);
    editor.set_clipboard_available(true);
    editor.take_requests();
    editor
}

fn press(key: Key) -> KeyPress {
    let text = match key.code {
        KeyCode::Char(c) => Some(c.to_string()),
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

fn after(mode: Mode, before: &str, typed: &str) -> String {
    let mut editor = editor(mode, before);
    keys(&mut editor, typed);
    state(&editor)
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

fn selections(editor: &mut Editor) -> Vec<(SelectionTarget, String)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::SetSelection { target, text } => Some((target, text.to_string())),
            _ => None,
        })
        .collect()
}

fn paste_seq(editor: &mut Editor) -> u64 {
    let requests = editor.take_requests();
    match requests.as_slice() {
        [Request::Paste { seq, .. }] => *seq,
        other => panic!("not one paste request: {other:?}"),
    }
}

fn paste(editor: &mut Editor, seq: u64, text: &str) {
    editor
        .paste_result(seq, CLIPBOARD, Ok(text.to_owned()), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
}

fn with_crlf(marked: &str) -> Editor {
    let mut editor = system(N, "#[|]#");
    let doc = editor.open_document(Rope::from_str(marked), None);
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(view, querion_core::Selection::single(0, 1))
        .unwrap_or_else(|err| panic!("{err}"));
    editor
}

#[test]
fn x_selects_the_line_with_its_break() {
    assert_eq!(after(N, "#[a|]#b\ncd\n", "x"), "#[ab\n|]#cd\n");
    assert_eq!(after(N, "ab\nc#[d|]#\n", "x"), "ab\n#[cd\n|]#");
    assert_eq!(after(N, "a\r\n#[b|]#\r\nc", "x"), "a\r\n#[b\r\n|]#c");
}

#[test]
fn x_again_or_with_a_count_extends() {
    assert_eq!(after(N, "#[a|]#b\ncd\ne", "x x"), "#[ab\ncd\n|]#e");
    assert_eq!(after(N, "#[a|]#\nb\nc\nd", "3 x"), "#[a\nb\nc\n|]#d");
    assert_eq!(after(N, "#[a|]#\nb\nc\nd", "x 2 x"), "#[a\nb\nc\n|]#d");
    assert_eq!(after(N, "#[a|]#\nb", "x x x"), "#[a\nb|]#");
}

#[test]
fn x_on_the_last_line_without_a_break() {
    assert_eq!(after(N, "a\n#[b|]#c", "x"), "a\n#[bc|]#");
    assert_eq!(after(N, "a\n#[|]#", "x"), "a\n#[|]#");
}

#[test]
fn select_all_takes_the_whole_text() {
    assert_eq!(after(N, "#[|]#", "%"), "#[|]#");
    assert_eq!(after(N, "a#[b|]#\nc", "%"), "#[ab\nc|]#");
}

#[test]
fn selection_commands_do_nothing_in_insert_mode() {
    let mut editor = editor(I, "a#[|]#b\nc");
    for command in ["extend_line_below", "select_all"] {
        editor
            .run(command, querion_editor::Invocation::new(Instant::now()))
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(state(&editor), "a#[|]#b\nc", "{command}");
    }
}

#[test]
fn insert_and_append_on_a_line_selection() {
    let mut editor = editor(N, "x\n#[a|]#b\ncd");
    keys(&mut editor, "x i");
    assert_eq!(
        (state(&editor), editor.mode()),
        ("x\n#[|]#ab\ncd".to_owned(), I)
    );
    let mut editor = editor_after_x("x a");
    assert_eq!(
        (state(&editor), editor.mode()),
        ("x\nab\n#[|]#cd".to_owned(), I)
    );
    keys(&mut editor, "esc");
    assert_eq!(editor.mode(), N);
}

fn editor_after_x(typed: &str) -> Editor {
    let mut editor = editor(N, "x\n#[a|]#b\ncd");
    keys(&mut editor, typed);
    editor
}

#[test]
fn a_motion_collapses_a_line_selection() {
    assert_eq!(after(N, "a#[b|]#\nc", "x h"), "#[a|]#b\nc");
    assert_eq!(after(N, "a#[b|]#\nc", "x l"), "a#[b|]#\nc");
}

#[test]
fn linewise_paste_goes_below_or_above() {
    assert_eq!(after(N, "#[a|]#\nb", "x y p"), "a\n#[a\n|]#b");
    assert_eq!(after(N, "#[a|]#\nb", "x y P"), "#[a\n|]#a\nb");
    assert_eq!(after(N, "a\n#[b|]#c", "k x y j P"), "a\n#[a\n|]#bc");
}

#[test]
fn linewise_paste_after_a_last_line_without_a_break() {
    assert_eq!(after(N, "#[a|]#\nb", "x y j p"), "a\nb\n#[a\n|]#");
    assert_eq!(after(N, "#[a|]#\n", "x y j p"), "a\n#[a\n|]#");
}

#[test]
fn a_line_ended_by_a_lone_cr_pastes_linewise() {
    assert_eq!(after(N, "#[a|]#\rb", "x y j p"), "a\rb\n#[a\r|]#");
    assert_eq!(after(N, "#[a|]#\rb\n\nc", "x y j j P"), "a\rb\n#[a\n|]#\nc");
    assert_eq!(after(N, "#[a|]#\rb\n\nc", "x y j j P u"), "a\rb\n#[\n|]#c");
}

#[test]
fn charwise_paste_after_and_before() {
    assert_eq!(after(N, "#[a|]#bc", "y p"), "a#[a|]#bc");
    assert_eq!(after(N, "#[a|]#bc", "y P"), "#[a|]#abc");
    assert_eq!(after(N, "#[a|]#bc", "y l p"), "ab#[a|]#c");
}

#[test]
fn a_count_repeats_the_value() {
    assert_eq!(after(N, "#[a|]#b", "y 3 p"), "a#[aaa|]#b");
    assert_eq!(after(N, "#[a|]#\nb", "x y 2 p"), "a\n#[a\na\n|]#b");
}

#[test]
fn one_undo_step_takes_the_paste_back() {
    let mut editor = editor(N, "#[a|]#b");
    keys(&mut editor, "y 3 p");
    keys(&mut editor, "u");
    assert_eq!(state(&editor), "#[a|]#b");
    keys(&mut editor, "U");
    assert_eq!(editor.focused_document().text().to_string(), "aaaab");
}

#[test]
fn delete_yanks_into_the_default_register() {
    let mut editor = editor(N, "a#[b|]#c");
    keys(&mut editor, "d");
    assert_eq!(register(&editor, '"').as_deref(), Some("b"));
    keys(&mut editor, "P");
    assert_eq!(state(&editor), "a#[b|]#c");
}

#[test]
fn alt_d_and_the_black_hole_leave_the_register() {
    let mut editor = editor(N, "#[a|]#bcd");
    keys(&mut editor, "y l A-d");
    assert_eq!(state(&editor), "a#[c|]#d");
    keys(&mut editor, "\" _ d");
    assert_eq!(state(&editor), "a#[d|]#");
    assert_eq!(register(&editor, '"').as_deref(), Some("a"));
    assert_eq!(register(&editor, '_'), None);
    keys(&mut editor, "p");
    assert_eq!(state(&editor), "ad#[a|]#");
}

#[test]
fn named_registers_are_independent() {
    let mut editor = editor(N, "#[a|]#b");
    keys(&mut editor, "\" a y l \" b y");
    assert_eq!(register(&editor, 'a').as_deref(), Some("a"));
    assert_eq!(register(&editor, 'b').as_deref(), Some("b"));
    assert_eq!(register(&editor, '"'), None);
    keys(&mut editor, "\" a p");
    assert_eq!(state(&editor), "ab#[a|]#");
    keys(&mut editor, "\" b P");
    assert_eq!(state(&editor), "ab#[b|]#a");
}

#[test]
fn an_empty_register_is_an_error_and_changes_nothing() {
    let mut editor = editor(N, "#[a|]#b");
    assert_eq!(
        try_keys(&mut editor, "p"),
        Err(EditorError::EmptyRegister('"'))
    );
    assert_eq!(
        try_keys(&mut editor, "\" q P"),
        Err(EditorError::EmptyRegister('q'))
    );
    assert_eq!(
        try_keys(&mut editor, "\" _ p"),
        Err(EditorError::EmptyRegister('_'))
    );
    assert_eq!(state(&editor), "#[a|]#b");
    assert_eq!(editor.focused_document().version(), 0);
}

#[test]
fn the_register_prefix_with_a_count_on_either_side() {
    let mut editor = editor(N, "#[a|]#b");
    keys(&mut editor, "\"");
    assert_eq!(editor.pending().to_string(), "\"");
    keys(&mut editor, "a");
    assert_eq!(editor.pending().to_string(), "\"a");
    assert_eq!(editor.pending().register(), Some('a'));
    keys(&mut editor, "y 3 \" a p");
    assert_eq!(state(&editor), "a#[aaa|]#b");
    keys(&mut editor, "u \" a 2");
    assert_eq!(editor.pending().to_string(), "2 \"a");
    keys(&mut editor, "P");
    assert_eq!(state(&editor), "#[aa|]#ab");
    assert!(editor.pending().is_empty());
}

#[test]
fn an_unknown_register_name_is_an_error() {
    let mut editor = editor(N, "#[a|]#b");
    assert_eq!(
        try_keys(&mut editor, "\" Q"),
        Err(EditorError::UnknownRegister('Q'))
    );
    assert!(editor.pending().is_empty());
    keys(&mut editor, "l");
    assert_eq!(state(&editor), "a#[b|]#");
}

#[test]
fn esc_after_the_prefix_drops_it() {
    let mut editor = editor(N, "#[a|]#b");
    keys(&mut editor, "3 \" esc");
    assert!(editor.pending().is_empty());
    keys(&mut editor, "l");
    assert_eq!(state(&editor), "a#[b|]#");
}

#[test]
fn a_shifted_layout_prefix_and_fallback_name() {
    let mut editor = editor(N, "#[a|]#b");
    keys(&mut editor, "\"");
    let cyrillic = KeyPress {
        key: Key::new(KeyCode::Char('ф'), querion_config::Modifiers::NONE),
        fallback: Some(Key::new(
            KeyCode::Char('a'),
            querion_config::Modifiers::NONE,
        )),
        text: Some("ф".to_owned()),
    };
    editor
        .key(&cyrillic, Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.pending().register(), Some('a'));
}

#[test]
fn ctrl_r_inserts_a_register_in_the_typing_step() {
    let mut editor = editor(N, "#[a|]#b");
    keys(&mut editor, "\" a y i");
    let now = Instant::now();
    editor
        .insert_text("x", now)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "C-r");
    assert_eq!(editor.pending().to_string(), "C-r");
    keys(&mut editor, "a");
    assert_eq!(state(&editor), "xa#[|]#ab");
    keys(&mut editor, "esc u");
    assert_eq!(state(&editor), "#[a|]#b");
}

#[test]
fn ctrl_r_esc_inserts_nothing() {
    let mut editor = editor(N, "#[a|]#b");
    keys(&mut editor, "y i C-r esc");
    assert_eq!(state(&editor), "#[|]#ab");
    assert_eq!(editor.mode(), I);
    assert!(editor.pending().is_empty());
}

#[test]
fn pasted_breaks_take_the_documents_line_ending() {
    let mut editor = with_crlf("a\r\nb");
    keys(&mut editor, "space p");
    let seq = paste_seq(&mut editor);
    paste(&mut editor, seq, "x\ny\r\nz\rw\n");
    assert_eq!(
        editor.focused_document().text().to_string(),
        "a\r\nx\r\ny\r\nz\rw\r\nb"
    );
    let mut editor = system(N, "#[a|]#\nb");
    keys(&mut editor, "space p");
    let seq = paste_seq(&mut editor);
    paste(&mut editor, seq, "x\r\ny");
    assert_eq!(state(&editor), "a#[x\ny|]#\nb");
}

#[test]
fn pastes_keep_grapheme_clusters_whole() {
    assert_eq!(after(N, "#[e\u{301}|]#x", "y p"), "e\u{301}#[e\u{301}|]#x");
    let emoji = "\u{1f469}\u{200d}\u{1f4bb}";
    assert_eq!(
        after(N, &format!("#[{emoji}|]#x"), "y p"),
        format!("{emoji}#[{emoji}|]#x")
    );
    let mut editor = system(N, "#[e|]#x");
    keys(&mut editor, "space P");
    let seq = paste_seq(&mut editor);
    paste(&mut editor, seq, "a\u{301}");
    assert_eq!(state(&editor), "#[a\u{301}|]#ex");
    let mut editor = system(N, "#[e|]#x");
    keys(&mut editor, "space p");
    let seq = paste_seq(&mut editor);
    paste(&mut editor, seq, "\u{301}");
    assert_eq!(state(&editor), "#[e\u{301}|]#x");
}

#[test]
fn a_yank_to_a_system_register_offers_it() {
    let mut editor = system(N, "#[a|]#\nb");
    keys(&mut editor, "x \" + y");
    assert_eq!(selections(&mut editor), [(CLIPBOARD, "a\n".to_owned())]);
    keys(&mut editor, "\" * y space y");
    assert_eq!(
        selections(&mut editor),
        [(PRIMARY, "a\n".to_owned()), (CLIPBOARD, "a\n".to_owned())]
    );
    assert_eq!(register(&editor, '+').as_deref(), Some("a\n"));
}

#[test]
fn a_system_paste_waits_and_replays_held_keys_after_it() {
    let mut editor = system(N, "#[a|]#\nb");
    keys(&mut editor, "space p j l");
    assert_eq!(editor.waiting_paste(), Some(0));
    assert_eq!(state(&editor), "#[a|]#\nb");
    let seq = paste_seq(&mut editor);
    paste(&mut editor, seq, "XY");
    assert_eq!(editor.waiting_paste(), None);
    assert_eq!(state(&editor), "aXY\n#[b|]#");
    assert_eq!(register(&editor, '+').as_deref(), Some("XY"));
}

#[test]
fn held_text_replays_in_insert_mode() {
    let mut editor = system(I, "#[|]#z");
    keys(&mut editor, "C-r +");
    let seq = paste_seq(&mut editor);
    assert_eq!(editor.insert_text("q", Instant::now()), Ok(true));
    paste(&mut editor, seq, "ab");
    assert_eq!(state(&editor), "abq#[|]#z");
}

#[test]
fn a_timeout_replays_without_pasting() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, "space p l");
    let seq = paste_seq(&mut editor);
    assert_eq!(
        editor.paste_timeout(seq),
        Err(EditorError::Paste(PasteError::TimedOut))
    );
    assert_eq!(state(&editor), "a#[b|]#");
    assert_eq!(editor.paste_timeout(seq), Ok(()));
}

#[test]
fn esc_cancels_and_a_late_result_is_dropped() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, "space p l esc l");
    assert_eq!(editor.waiting_paste(), None);
    assert_eq!(state(&editor), "a#[b|]#");
    paste(&mut editor, 0, "late");
    assert_eq!(state(&editor), "a#[b|]#");
}

#[test]
fn a_held_paste_waits_again() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, "space p space p l");
    let first = paste_seq(&mut editor);
    paste(&mut editor, first, "1");
    assert_eq!(editor.waiting_paste(), Some(1));
    let second = paste_seq(&mut editor);
    paste(&mut editor, second, "2");
    assert_eq!(state(&editor), "a12#[b|]#");
}

#[test]
fn paste_errors_become_editor_errors() {
    for error in [
        PasteError::NoText,
        PasteError::NotUtf8,
        PasteError::TooLarge,
    ] {
        let mut editor = system(N, "#[a|]#b");
        keys(&mut editor, "space p l");
        let seq = paste_seq(&mut editor);
        assert_eq!(
            editor.paste_result(seq, CLIPBOARD, Err(error.clone()), Instant::now()),
            Err(EditorError::Paste(error))
        );
        assert_eq!(state(&editor), "a#[b|]#");
    }
}

#[test]
fn an_empty_system_paste_changes_nothing() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, "space p");
    let seq = paste_seq(&mut editor);
    paste(&mut editor, seq, "");
    assert_eq!(state(&editor), "#[a|]#b");
    assert_eq!(editor.focused_document().version(), 0);
}

#[test]
fn an_owned_selection_pastes_at_once() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, "space y");
    editor.set_selection_owned(CLIPBOARD, true);
    editor.take_requests();
    keys(&mut editor, "space p");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(state(&editor), "a#[a|]#b");
    editor.set_selection_owned(CLIPBOARD, false);
    keys(&mut editor, "space p");
    assert_eq!(editor.waiting_paste(), Some(0));
}

#[test]
fn without_the_system_clipboard_plus_is_a_register() {
    let mut editor = editor(N, "#[a|]#b");
    keys(&mut editor, "space y");
    assert_eq!(editor.message(), Some("system clipboard not available"));
    assert_eq!(selections(&mut editor), []);
    keys(&mut editor, "space p");
    assert_eq!(editor.message(), None);
    assert_eq!(state(&editor), "a#[a|]#b");
    assert_eq!(editor.take_requests(), []);
}

#[test]
fn losing_the_clipboard_ends_ownership() {
    let mut editor = system(N, "#[a|]#b");
    editor.set_selection_owned(PRIMARY, true);
    editor.set_clipboard_available(false);
    assert!(!editor.registers().owns(PRIMARY));
    assert!(!editor.registers().available());
}

#[test]
fn held_input_is_capped() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, "space p");
    let seq = paste_seq(&mut editor);
    let l = press(Key::new(
        KeyCode::Char('l'),
        querion_config::Modifiers::NONE,
    ));
    let now = Instant::now();
    for _ in 0..MAX_HELD {
        assert_eq!(editor.key(&l, now), Ok(()));
    }
    assert_eq!(editor.key(&l, now), Err(EditorError::InputDropped));
    assert_eq!(editor.insert_text("x", now), Err(EditorError::InputDropped));
    paste(&mut editor, seq, "");
    assert_eq!(state(&editor), "a#[b|]#");
}

#[test]
fn a_read_only_document_refuses_a_paste() {
    let mut editor = editor(N, "#[a|]#b");
    keys(&mut editor, "y");
    let file = querion_editor::FileText {
        text: Rope::from_str("ro"),
        encoding: querion_editor::Encoding::Utf8,
        read_only: Some(querion_editor::ReadOnly::InvalidUtf8),
    };
    editor.open_file("/ro".into(), file, Place::Focused);
    let result = try_keys(&mut editor, "p");
    assert!(
        matches!(result, Err(EditorError::ReadOnly(_))),
        "{result:?}"
    );
    keys(&mut editor, "y");
    assert_eq!(register(&editor, '"').as_deref(), Some("r"));
}

#[test]
fn a_huge_paste_is_refused() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, "9 9 9 9 9 space p");
    let seq = paste_seq(&mut editor);
    let big = "x".repeat(4096);
    assert_eq!(
        editor.paste_result(seq, CLIPBOARD, Ok(big), Instant::now()),
        Err(EditorError::PasteTooLarge)
    );
    assert_eq!(editor.focused_document().version(), 0);
}

#[test]
fn a_selection_becomes_the_primary_selection_once() {
    let mut editor = system(N, "#[a|]#b\ncd");
    editor.set_primary_selection(true);
    keys(&mut editor, "x");
    assert_eq!(selections(&mut editor), [(PRIMARY, "ab\n".to_owned())]);
    assert_eq!(register(&editor, '*').as_deref(), Some("ab\n"));
    keys(&mut editor, "y");
    assert_eq!(selections(&mut editor), []);
    keys(&mut editor, "h l");
    assert_eq!(selections(&mut editor), []);
    keys(&mut editor, "%");
    assert_eq!(selections(&mut editor), [(PRIMARY, "ab\ncd".to_owned())]);
}

#[test]
fn the_primary_selection_is_off_by_config() {
    let mut editor = system(N, "#[a|]#b\ncd");
    keys(&mut editor, "x");
    assert_eq!(selections(&mut editor), []);
    keys(&mut editor, "\" * y");
    assert_eq!(selections(&mut editor), [(PRIMARY, "ab\n".to_owned())]);
}

#[test]
fn the_primary_selection_waits_for_a_paste() {
    let mut editor = system(N, "#[a|]#b\ncd");
    editor.set_primary_selection(true);
    keys(&mut editor, "space p x");
    let seq = paste_seq(&mut editor);
    paste(&mut editor, seq, "Z");
    assert_eq!(selections(&mut editor), [(PRIMARY, "aZb\n".to_owned())]);
}

fn typed(mode: Mode, marked: &str, typed: &str) -> Editor {
    let mut editor = editor(mode, marked);
    keys(&mut editor, typed);
    editor
}

#[test]
fn as_many_values_as_ranges_paste_one_each() {
    let mut editor = typed(N, "#[a|]#b#(c|)#d#(e|)#f", "y l p");
    assert_eq!(state(&editor), "ab#[a|]#cd#(c|)#ef#(e|)#");
    keys(&mut editor, "u");
    keys(&mut editor, "P");
    assert_eq!(state(&editor), "a#[a|]#bc#(c|)#de#(e|)#f");
}

#[test]
fn other_counts_paste_the_joined_values_everywhere() {
    let editor = typed(N, "#[a|]#b#(c|)#d#(e|)#f", "y A-, p");
    assert_eq!(state(&editor), "abc#[a\nc\ne|]#de#(a\nc\ne|)#f");
    let editor = typed(N, "#[a|]#b#(c|)#", "y , p");
    assert_eq!(state(&editor), "a#[a\nc|]#bc");
}

#[test]
fn values_per_range_with_a_count_and_linewise() {
    let editor = typed(N, "#[a|]#b#(c|)#d", "y l 2 p");
    assert_eq!(state(&editor), "ab#[aa|]#cd#(cc|)#");
    let mut editor = typed(N, "#[a|]#\n#(b|)#\nc", "x y");
    assert_eq!(register(&editor, '"').as_deref(), Some("a\n|b\n"));
    keys(&mut editor, "p");
    assert_eq!(state(&editor), "a\n#[a\n|]#b\n#(b\n|)#c");
}

#[test]
fn values_per_range_at_one_spot_keep_their_order() {
    let mut editor = typed(N, "#[x\n|]##(y\n|)#", "y");
    let doc = editor.open_document(Rope::from_str("ab\ncd"), None);
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    let selection = querion_core::Selection::new(
        vec![
            querion_core::Range::new(0, 1),
            querion_core::Range::new(1, 2),
        ],
        1,
    )
    .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "p");
    assert_eq!(state(&editor), "ab\n#(x\n|)##[y\n|]#cd");
}

#[test]
fn system_registers_paste_one_value() {
    let editor = typed(N, "#[a|]#b#(c|)#d", "space y l space p");
    assert_eq!(state(&editor), "ab#[a\nc|]#cd#(a\nc|)#");
}

#[test]
fn replace_with_yanked_per_range_or_joined() {
    let editor = typed(N, "#[a|]#b#(c|)#d", "y l R");
    assert_eq!(state(&editor), "a#[a|]#c#(c|)#");
    assert_eq!(register(&editor, '"').as_deref(), Some("a|c"));
    let editor = typed(N, "#[x|]#a\nbc", "y l C R");
    assert_eq!(state(&editor), "x#(x|)#\nb#[x|]#");
    let editor = typed(N, "#[x|]#a\nbc", "y l 3 R");
    assert_eq!(state(&editor), "x#[xxx|]#\nbc");
    let editor = typed(N, "#[a\n|]#bc", "y j l R");
    assert_eq!(state(&editor), "a\nb#[a\n|]#");
    let editor = typed(N, "#[\n|]#ab", "y j l R");
    assert_eq!(state(&editor), "\n#[a|]#\n");
}

#[test]
fn replace_with_yanked_is_refused_on_a_read_only_document() {
    let mut editor = typed(N, "#[a|]#b", "y");
    let file = querion_editor::FileText {
        text: Rope::from_str("ro"),
        encoding: querion_editor::Encoding::Utf8,
        read_only: Some(querion_editor::ReadOnly::InvalidUtf8),
    };
    editor.open_file("/ro".into(), file, Place::Focused);
    let result = try_keys(&mut editor, "R");
    assert!(
        matches!(result, Err(EditorError::ReadOnly(_))),
        "{result:?}"
    );
    assert_eq!(editor.focused_document().text().to_string(), "ro");
}

#[test]
fn replace_from_a_system_paste() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, "\" + R");
    let seq = paste_seq(&mut editor);
    paste(&mut editor, seq, "XY");
    assert_eq!(state(&editor), "#[XY|]#b");
}

#[test]
fn ctrl_r_with_as_many_values_as_cursors() {
    let editor = typed(N, "#[a|]#b#(c|)#d", "y i C-r \"");
    assert_eq!(state(&editor), "a#[|]#abc#(|)#cd");
    assert_eq!(editor.mode(), I);
}

#[test]
fn a_paste_at_the_cursor_ends_after_the_cluster_it_completes() {
    let mut editor = editor(N, "#[e|]#\n\u{301}");
    keys(&mut editor, "y j i C-r \"");
    assert_eq!(state(&editor), "e\ne\u{301}#[|]#");
}

fn spans(lines: &[(usize, usize)]) -> Vec<RangeInclusive<usize>> {
    lines.iter().map(|&(first, last)| first..=last).collect()
}

fn location_request(editor: &mut Editor) -> Option<(PathBuf, Vec<(usize, usize)>)> {
    editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::CopyLocation { path, lines } => Some((
                path,
                lines
                    .iter()
                    .map(|span| (*span.start(), *span.end()))
                    .collect(),
            )),
            _ => None,
        })
}

fn location_lines(mode: Mode, marked: &str) -> Vec<(usize, usize)> {
    let mut editor = file_editor(mode, marked, "/p/a.txt");
    editor.take_requests();
    editor
        .run("copy_location", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let (path, lines) = location_request(&mut editor).unwrap_or_else(|| panic!("no request"));
    assert_eq!(path, Path::new("/p/a.txt"));
    lines
}

#[test]
fn copy_location_asks_for_the_lines_of_each_selection() {
    assert_eq!(location_lines(N, "a#[b|]#c\nd"), [(1, 1)]);
    assert_eq!(location_lines(N, "a\n#[b\nc|]#\nd"), [(2, 3)]);
    assert_eq!(location_lines(N, "#[a\n|]#b"), [(1, 1)]);
    assert_eq!(location_lines(N, "a#[\nb|]#"), [(1, 2)]);
    assert_eq!(location_lines(I, "#[|]#"), [(1, 1)]);
    assert_eq!(location_lines(I, "a\n#[|]#"), [(2, 2)]);
    assert_eq!(location_lines(N, "#[a|]#\nb\n#(c|)#"), [(1, 1), (3, 3)]);
    assert_eq!(
        location_lines(N, "#[a|]#b#(c|)#\n#(d|)#\n#(e\nf|)#"),
        [(1, 1), (2, 2), (3, 4)]
    );
}

#[test]
fn copy_location_runs_from_the_command_line_and_needs_a_file() {
    let mut editor = file_editor(N, "a\n#[b|]#", "/p/a.txt");
    editor.take_requests();
    assert_eq!(editor.run_typed("copy-location", Instant::now()), Ok(()));
    assert_eq!(
        location_request(&mut editor),
        Some((PathBuf::from("/p/a.txt"), vec![(2, 2)]))
    );
    let mut scratch = system(N, "#[a|]#");
    assert_eq!(
        scratch.run("copy_location", Invocation::new(Instant::now())),
        Ok(())
    );
    assert_eq!(scratch.message(), Some("no file name"));
    assert_eq!(scratch.take_requests(), []);
}

#[test]
fn a_location_result_copies_one_reference_per_span() {
    let mut editor = system(N, "#[a|]#");
    editor.location_result("src/a.rs", &spans(&[(3, 3)]));
    assert_eq!(register(&editor, '+').as_deref(), Some("src/a.rs:3"));
    assert_eq!(editor.message(), Some("copied src/a.rs:3"));
    assert_eq!(
        selections(&mut editor),
        [(CLIPBOARD, "src/a.rs:3".to_owned())]
    );
    editor.location_result("src/a.rs", &spans(&[(1, 1), (2, 4)]));
    assert_eq!(
        register(&editor, '+').as_deref(),
        Some("src/a.rs:1|src/a.rs:2-4")
    );
    assert_eq!(editor.message(), Some("copied 2 locations"));
    assert_eq!(
        selections(&mut editor),
        [(CLIPBOARD, "src/a.rs:1\nsrc/a.rs:2-4".to_owned())]
    );
}

fn prompt_line(editor: &Editor) -> Option<(String, usize)> {
    editor
        .prompt()
        .map(|prompt| (prompt.input().to_owned(), prompt.cursor()))
}

fn line(text: &str, cursor: usize) -> (String, usize) {
    (text.to_owned(), cursor)
}

#[test]
fn ctrl_v_pastes_the_clipboard_into_the_prompt_as_one_line() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, ": C-v");
    assert_eq!(editor.waiting_paste(), Some(0));
    let requests = editor.take_requests();
    assert!(
        matches!(
            requests.as_slice(),
            [Request::Paste {
                target: CLIPBOARD,
                seq: 0
            }]
        ),
        "{requests:?}"
    );
    paste(&mut editor, 0, "open a.txt\n");
    assert_eq!(prompt_line(&editor), Some(line("open a.txt", 10)));
    assert_eq!(register(&editor, '+').as_deref(), Some("open a.txt\n"));
    assert_eq!(state(&editor), "#[a|]#b");
}

#[test]
fn keys_typed_while_the_prompt_waits_come_after_the_paste() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, ": x C-v y");
    let seq = paste_seq(&mut editor);
    assert_eq!(editor.insert_text("z", Instant::now()), Ok(true));
    paste(&mut editor, seq, "a\r\nb");
    assert_eq!(prompt_line(&editor), Some(line("xa byz", 6)));
}

#[test]
fn esc_while_the_prompt_waits_gives_up_the_paste_only() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, ": a C-v esc");
    assert_eq!(editor.waiting_paste(), None);
    assert_eq!(prompt_line(&editor), Some(line("a", 1)));
    paste(&mut editor, 0, "late");
    assert_eq!(prompt_line(&editor), Some(line("a", 1)));
    keys(&mut editor, "esc");
    assert_eq!(editor.prompt(), None);
}

#[test]
fn a_held_or_unreachable_clipboard_goes_into_the_prompt_at_once() {
    let mut owned = system(N, "#[ab|]#");
    keys(&mut owned, "space y");
    owned.set_selection_owned(CLIPBOARD, true);
    owned.take_requests();
    keys(&mut owned, ": C-v");
    assert_eq!(owned.take_requests(), []);
    assert_eq!(prompt_line(&owned), Some(line("ab", 2)));
    let mut unreachable = editor(N, "#[ab|]#");
    keys(&mut unreachable, "space y : C-V");
    assert_eq!(unreachable.take_requests(), []);
    assert_eq!(prompt_line(&unreachable), Some(line("ab", 2)));
    assert_eq!(unreachable.message(), None);
}

#[test]
fn shifted_and_other_layout_paste_keys_paste_too() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, ": C-V");
    assert_eq!(editor.waiting_paste(), Some(0));
    paste(&mut editor, 0, "q");
    let cyrillic = KeyPress {
        key: Key::new(KeyCode::Char('м'), querion_config::Modifiers::CTRL),
        fallback: Some(Key::new(
            KeyCode::Char('v'),
            querion_config::Modifiers::CTRL,
        )),
        text: Some("м".to_owned()),
    };
    editor
        .key(&cyrillic, Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.waiting_paste(), Some(1));
    paste(&mut editor, 1, "w");
    assert_eq!(prompt_line(&editor), Some(line("qw", 2)));
}

#[test]
fn ctrl_r_inserts_a_register_into_the_prompt() {
    let mut editor = editor(N, "#[a|]#b#(c|)#d");
    keys(&mut editor, "y : C-r");
    assert!(
        editor
            .prompt()
            .is_some_and(querion_editor::Prompt::naming_register)
    );
    keys(&mut editor, "\"");
    assert_eq!(prompt_line(&editor), Some(line("a c", 3)));
    assert!(
        editor
            .prompt()
            .is_some_and(|prompt| !prompt.naming_register())
    );
    assert_eq!(
        try_keys(&mut editor, "C-r q"),
        Err(EditorError::EmptyRegister('q'))
    );
    assert_eq!(
        try_keys(&mut editor, "C-r Q"),
        Err(EditorError::UnknownRegister('Q'))
    );
    assert_eq!(prompt_line(&editor), Some(line("a c", 3)));
    keys(&mut editor, "C-r esc");
    assert_eq!(prompt_line(&editor), Some(line("a c", 3)));
    keys(&mut editor, "C-r C-c x");
    assert_eq!(prompt_line(&editor), Some(line("a cx", 4)));
    keys(&mut editor, "esc");
    assert_eq!(editor.prompt(), None);
}

#[test]
fn ctrl_r_slash_inserts_the_last_pattern() {
    let mut editor = editor(N, "#[a|]#bcb");
    keys(&mut editor, "/ c b ret : C-r /");
    assert_eq!(prompt_line(&editor), Some(line("cb", 2)));
}

#[test]
fn a_paste_into_a_search_prompt_previews_it() {
    let mut editor = system(N, "#[a|]#bcb");
    keys(&mut editor, "/ C-v");
    let seq = paste_seq(&mut editor);
    paste(&mut editor, seq, "cb\n");
    assert_eq!(prompt_line(&editor), Some(line("cb", 2)));
    assert_eq!(state(&editor), "ab#[cb|]#");
}

#[test]
fn yes_no_questions_ignore_the_paste_keys() {
    let mut editor = system(N, "#[a|]#b");
    keys(&mut editor, "i");
    assert_eq!(editor.insert_text("x", Instant::now()), Ok(true));
    keys(&mut editor, "esc : q a ret");
    let quit = editor.prompt().map(|prompt| prompt.kind().clone());
    assert!(matches!(quit, Some(PromptKind::Quit { .. })), "{quit:?}");
    editor.take_requests();
    keys(&mut editor, "C-v");
    assert_eq!(editor.waiting_paste(), None);
    assert_eq!(editor.take_requests(), []);
}
