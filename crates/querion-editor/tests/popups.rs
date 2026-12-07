use std::path::PathBuf;
use std::time::Instant;

use querion_config::{Key, KeyCode, KeymapFile, keymap};
use querion_core::Rope;
use querion_core::Selection;
use querion_editor::{
    CompletionItem, Diagnostic, DocumentId, Editor, KeyPress, Keymap, Mode, Severity,
};

/// An editor with the default keys showing `text` with the cursor at
/// `cursor`.
pub(crate) fn served(text: &str, cursor: usize) -> (Editor, DocumentId) {
    let mut editor = Editor::with_builtin_commands();
    let keys = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    editor.set_keymap(keys);
    let doc = editor.open_document(Rope::from_str(text), Some(PathBuf::from("/w/a.sql")));
    editor
        .show_document(doc)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(editor.focused(), Selection::point(cursor))
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_popup_size(40, 6);
    editor.take_requests();
    (editor, doc)
}

pub(crate) fn press(key: &str) -> KeyPress {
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

pub(crate) fn keys(editor: &mut Editor, keys: &str, now: Instant) {
    for key in keys.split(' ') {
        editor
            .key(&press(key), now)
            .unwrap_or_else(|err| panic!("{key}: {err}"));
    }
}

pub(crate) fn typed(editor: &mut Editor, text: &str, now: Instant) {
    for c in text.chars() {
        let key = if c == ' ' {
            "space".to_owned()
        } else {
            c.to_string()
        };
        keys(editor, &key, now);
    }
}

pub(crate) fn text(editor: &Editor) -> String {
    editor.focused_document().text().to_string()
}

fn cursor(editor: &Editor) -> usize {
    editor.focused_view().selection().primary().head
}

pub(crate) fn item(label: &str) -> CompletionItem {
    CompletionItem {
        label: label.to_owned(),
        ..CompletionItem::default()
    }
}

pub(crate) fn labels(editor: &Editor) -> Vec<String> {
    editor.popups().menu().map_or_else(Vec::new, |menu| {
        (0..menu.len())
            .filter_map(|n| menu.item(n).map(|item| item.label.clone()))
            .collect()
    })
}

fn rows(markup: &querion_editor::Markup, width: usize) -> Vec<String> {
    markup
        .rows(width)
        .iter()
        .map(|row| row.text.clone())
        .collect()
}

fn diagnostic(start: usize, end: usize, severity: Severity, message: &str) -> Diagnostic {
    Diagnostic {
        start,
        end,
        severity,
        message: message.to_owned(),
        source: Some("rustc".to_owned()),
        code: None,
        server: 0,
    }
}

/// Opens the menu of `items` on the word before the cursor.
pub(crate) fn menu_of(editor: &mut Editor, items: Vec<CompletionItem>) {
    editor.offer_completions(items);
}

#[test]
fn hover_shows_the_diagnostics_most_severe_first() {
    let now = Instant::now();
    let (mut editor, doc) = served("let x = 1;\n", 4);
    editor
        .set_diagnostics(
            doc,
            vec![
                diagnostic(4, 5, Severity::Warning, "unused"),
                diagnostic(0, 9, Severity::Error, "bad\ntype"),
                diagnostic(7, 8, Severity::Hint, "elsewhere"),
            ],
        )
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "space k", now);
    assert_eq!(editor.take_requests(), []);
    let Some(hover) = editor.popups().hover() else {
        panic!("no popup");
    };
    assert_eq!(hover.anchor(), 4);
    assert_eq!(
        rows(hover.markup(), 40),
        ["error: bad", "type (rustc)", "", "warning: unused (rustc)"]
    );
}

#[test]
fn hover_without_diagnostics_says_so() {
    let now = Instant::now();
    let (mut editor, doc) = served("abc\n", 1);
    keys(&mut editor, "space k", now);
    assert_eq!(editor.message(), Some("no hover information"));
    assert!(editor.popups().hover().is_none());
    editor
        .set_diagnostics(doc, vec![diagnostic(0, 3, Severity::Info, "note")])
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "space k", now);
    assert!(editor.popups().hover().is_some());
}

#[test]
fn menu_keys_step_wrap_accept_and_close() {
    let now = Instant::now();
    let (mut editor, _) = served("\n", 0);
    keys(&mut editor, "i", now);
    menu_of(&mut editor, vec![item("a"), item("b"), item("c")]);
    let selected = |editor: &Editor| editor.popups().menu().map(querion_editor::Menu::selected);
    keys(&mut editor, "C-n down", now);
    assert_eq!(selected(&editor), Some(2));
    keys(&mut editor, "C-n", now);
    assert_eq!(selected(&editor), Some(0));
    keys(&mut editor, "up", now);
    assert_eq!(selected(&editor), Some(2));
    keys(&mut editor, "C-p ret", now);
    assert_eq!(text(&editor), "b\n");
    assert!(editor.popups().menu().is_none());
    menu_of(&mut editor, vec![item("x")]);
    keys(&mut editor, "ret", now);
    assert_eq!(text(&editor), "b\n\n");
    assert!(editor.popups().menu().is_none());
    menu_of(&mut editor, vec![item("x")]);
    keys(&mut editor, "esc", now);
    assert_eq!(editor.mode(), Mode::Normal);
    assert!(editor.popups().menu().is_none());
}

#[test]
fn accept_uses_the_insert_text_then_the_label() {
    let now = Instant::now();
    let (mut editor, _) = served("ma\n", 2);
    keys(&mut editor, "i", now);
    let insert = CompletionItem {
        insert_text: Some("map(".to_owned()),
        ..item("map")
    };
    menu_of(&mut editor, vec![insert]);
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "map(\n");
    typed(&mut editor, " ", now);
    menu_of(&mut editor, vec![item("x")]);
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "map( x\n");
}

#[test]
fn other_cursors_with_the_same_word_get_the_same_edit() {
    let now = Instant::now();
    let (mut editor, _) = served("ab\nab\nxb\n", 2);
    let selection = Selection::new(
        vec![
            querion_core::Range::point(2),
            querion_core::Range::point(5),
            querion_core::Range::point(8),
        ],
        0,
    )
    .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(editor.focused(), selection)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "i", now);
    menu_of(&mut editor, vec![item("abc")]);
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "abc\nabc\nxb\n");
    let heads: Vec<usize> = editor
        .focused_view()
        .selection()
        .iter()
        .map(|range| range.head)
        .collect();
    assert_eq!(heads, [3, 7, 10]);
}

#[test]
fn an_item_s_cursor_lands_inside_its_text() {
    let now = Instant::now();
    let (mut editor, _) = served("\n", 0);
    keys(&mut editor, "i", now);
    let call = CompletionItem {
        insert_text: Some("foo();".to_owned()),
        cursor: Some(4),
        ..item("foo")
    };
    menu_of(&mut editor, vec![call]);
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "foo();\n");
    assert_eq!(cursor(&editor), 4);
}

#[test]
fn the_menu_filters_as_the_word_grows_and_closes_without_a_match() {
    let now = Instant::now();
    let (mut editor, _) = served("\n", 0);
    keys(&mut editor, "i", now);
    menu_of(
        &mut editor,
        vec![item("into_iter"), item("iter"), item("len")],
    );
    assert_eq!(labels(&editor), ["into_iter", "iter", "len"]);
    typed(&mut editor, "it", now);
    assert_eq!(labels(&editor), ["iter", "into_iter"]);
    keys(&mut editor, "backspace backspace", now);
    assert_eq!(labels(&editor), ["into_iter", "iter", "len"]);
    typed(&mut editor, "zq", now);
    assert!(editor.popups().menu().is_none());
}

#[test]
fn backspace_past_the_word_start_closes_the_menu() {
    let now = Instant::now();
    let (mut editor, _) = served("a.\n", 2);
    keys(&mut editor, "i", now);
    menu_of(&mut editor, vec![item("len")]);
    typed(&mut editor, "l", now);
    keys(&mut editor, "backspace", now);
    assert!(editor.popups().menu().is_some());
    keys(&mut editor, "backspace", now);
    assert!(editor.popups().menu().is_none());
}

#[test]
fn hover_shows_each_diagnostic_with_its_origin() {
    let now = Instant::now();
    let (mut editor, doc) = served("let x = 1;\n", 4);
    editor
        .set_diagnostics(
            doc,
            vec![
                Diagnostic {
                    code: Some("E0308".to_owned()),
                    ..diagnostic(4, 5, Severity::Error, "bad")
                },
                diagnostic(0, 9, Severity::Warning, "unused"),
            ],
        )
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "space k", now);
    let Some(hover) = editor.popups().hover() else {
        panic!("no popup");
    };
    assert_eq!(
        rows(hover.markup(), 40),
        ["error: bad (rustc E0308)", "", "warning: unused (rustc)"]
    );
}

#[test]
fn hover_scrolls_by_half_a_box_and_other_keys_close_it() {
    let now = Instant::now();
    let (mut editor, doc) = served("abc\n", 0);
    let notes = (1..=10)
        .map(|n| diagnostic(0, 3, Severity::Info, &format!("line {n}")))
        .collect();
    editor
        .set_diagnostics(doc, notes)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "space k", now);
    let scroll = |editor: &Editor| {
        editor
            .popups()
            .hover()
            .map(querion_editor::HoverPopup::scroll)
    };
    assert_eq!(scroll(&editor), Some(0));
    keys(&mut editor, "C-d", now);
    assert_eq!(scroll(&editor), Some(3));
    keys(&mut editor, "C-d C-d C-d C-d C-d", now);
    assert_eq!(scroll(&editor), Some(13));
    keys(&mut editor, "C-u", now);
    assert_eq!(scroll(&editor), Some(10));
    editor.set_popup_size(40, 20);
    assert_eq!(scroll(&editor), Some(0));
    editor.set_popup_size(40, 4);
    keys(&mut editor, "C-d C-d", now);
    assert_eq!(scroll(&editor), Some(4));
    editor.set_popup_size(40, 6);
    assert_eq!(scroll(&editor), Some(4));
    keys(&mut editor, "l", now);
    assert!(editor.popups().hover().is_none());
    let primary = editor.focused_view().selection().primary();
    assert_eq!(
        querion_editor::cursor_position(editor.focused_document().text().slice(..), primary),
        1
    );
}

#[test]
fn a_click_closes_every_popup() {
    let now = Instant::now();
    let (mut editor, _) = served("\n", 0);
    keys(&mut editor, "i", now);
    menu_of(&mut editor, vec![item("a")]);
    assert!(editor.popups().is_open());
    editor.close_popups();
    assert!(!editor.popups().is_open());
}

#[test]
fn the_wheel_scrolls_the_hover_else_the_menu_within_their_rows() {
    let now = Instant::now();
    let (mut editor, doc) = served("abc\n", 0);
    assert!(!editor.scroll_popup(1), "no popup");
    let notes = (1..=10)
        .map(|n| diagnostic(0, 3, Severity::Info, &format!("line {n}")))
        .collect();
    editor
        .set_diagnostics(doc, notes)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "space k", now);
    let hover = |editor: &Editor| {
        editor
            .popups()
            .hover()
            .map(querion_editor::HoverPopup::scroll)
    };
    assert!(!editor.scroll_popup(-1), "at the top");
    assert!(editor.scroll_popup(2));
    assert_eq!(hover(&editor), Some(2));
    assert!(editor.scroll_popup(100));
    assert_eq!(hover(&editor), Some(13), "the last rows fill the box");
    assert!(!editor.scroll_popup(1));
    let (mut editor, _) = served("\n", 0);
    keys(&mut editor, "i", now);
    let items = (0..20).map(|n| item(&format!("w{n:02}"))).collect();
    menu_of(&mut editor, items);
    let menu = |editor: &Editor| editor.popups().menu().map(querion_editor::Menu::scroll);
    assert!(editor.scroll_popup(3));
    assert_eq!(menu(&editor), Some(3));
    assert!(editor.scroll_popup(100));
    assert_eq!(menu(&editor), Some(14), "20 items, 6 rows");
    assert!(!editor.scroll_popup(1));
    assert!(editor.scroll_popup(-100));
    assert_eq!(menu(&editor), Some(0));
}
