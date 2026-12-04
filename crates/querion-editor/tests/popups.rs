use std::path::PathBuf;
use std::time::{Duration, Instant};

use querion_config::{Key, KeyCode, KeymapFile, keymap};
use querion_core::Rope;
use querion_core::Selection;
use querion_core::position::{Encoding, LineCol};
use querion_editor::completion::TextEdit;
use querion_editor::signature::{Parameter, ParameterLabel, Signature, SignatureHelp};
use querion_editor::{
    CompletionItem, CompletionSettings, CompletionTrigger, Diagnostic, Doc, DocumentId, Editor,
    KeyPress, Keymap, Mode, Request, ServerFeatures, Severity, SignatureTrigger,
};

pub(crate) fn features() -> ServerFeatures {
    ServerFeatures {
        hover: true,
        completion: Some(vec![".".to_owned()]),
        resolve: true,
        signature: Some((vec!["(".to_owned()], vec![")".to_owned()])),
        ..ServerFeatures::default()
    }
}

/// An editor showing `text` with the cursor at `cursor`, synced in
/// UTF-16 and served with `features`.
pub(crate) fn served(
    text: &str,
    cursor: usize,
    features: Option<ServerFeatures>,
) -> (Editor, DocumentId) {
    let mut editor = Editor::with_builtin_commands();
    let keys = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    editor.set_keymap(keys);
    let doc = editor.open_document(Rope::from_str(text), Some(PathBuf::from("/w/a.rs")));
    editor
        .show_document(doc)
        .unwrap_or_else(|err| panic!("{err}"));
    if let Some(features) = features {
        editor
            .sync(doc, Encoding::Utf16)
            .unwrap_or_else(|err| panic!("{err}"));
        editor
            .set_server_features(doc, features)
            .unwrap_or_else(|err| panic!("{err}"));
    }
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

/// The popup requests made since the last call, as (kind, seq, position).
pub(crate) fn asked(editor: &mut Editor) -> Vec<(String, u64, LineCol)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Hover { seq, position, .. } => Some(("hover".to_owned(), seq, position)),
            Request::Completion {
                seq,
                position,
                trigger,
                ..
            } => Some((format!("completion {trigger:?}"), seq, position)),
            Request::SignatureHelp {
                seq,
                position,
                trigger,
                retrigger,
                ..
            } => Some((format!("signature {trigger:?} {retrigger}"), seq, position)),
            Request::Resolve { seq, item, .. } => {
                Some((format!("resolve {item}"), seq, LineCol::new(0, 0)))
            }
            _ => None,
        })
        .collect()
}

pub(crate) fn item(label: &str) -> CompletionItem {
    CompletionItem {
        label: label.to_owned(),
        ..CompletionItem::default()
    }
}

fn edit(start: usize, end: usize, text: &str) -> TextEdit {
    TextEdit {
        start,
        end,
        text: text.to_owned(),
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
        docs: None,
        server: 0,
    }
}

#[allow(clippy::unnecessary_wraps)]
fn docs(text: &str) -> Option<Doc> {
    Some(Doc {
        markdown: true,
        text: text.to_owned(),
    })
}

/// Asks with `C-x` in insert mode and answers with `items`.
pub(crate) fn menu_of(
    editor: &mut Editor,
    doc: DocumentId,
    items: Vec<CompletionItem>,
    now: Instant,
) -> u64 {
    keys(editor, "C-x", now);
    let Some(&(_, seq, _)) = asked(editor).last() else {
        panic!("not asked");
    };
    assert!(editor.completion_result(doc, seq, false, items, now));
    seq
}

#[test]
fn hover_shows_the_diagnostics_at_once_most_severe_first() {
    let now = Instant::now();
    let (mut editor, doc) = served("let x = 1;\n", 4, Some(features()));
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
    let requests = asked(&mut editor);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, "hover");
    assert_eq!(requests[0].2, LineCol::new(0, 4));
    let Some(hover) = editor.popups().hover() else {
        panic!("no popup");
    };
    assert_eq!(hover.anchor(), 4);
    assert_eq!(
        rows(hover.markup(), 40),
        ["error: bad", "type (rustc)", "", "warning: unused (rustc)"]
    );
    assert!(editor.hover_result(doc, requests[0].1, docs("Docs `x`.")));
    let Some(hover) = editor.popups().hover() else {
        panic!("no popup");
    };
    assert_eq!(
        rows(hover.markup(), 40),
        [
            "error: bad",
            "type (rustc)",
            "",
            "warning: unused (rustc)",
            "",
            "───────────────────────",
            "",
            "Docs x."
        ]
    );
}

#[test]
fn hover_shows_each_diagnostic_s_link_under_its_message() {
    let now = Instant::now();
    let (mut editor, doc) = served("let x = 1;\n", 4, None);
    editor
        .set_diagnostics(
            doc,
            vec![
                Diagnostic {
                    code: Some("E0308".to_owned()),
                    docs: Some("https://x.dev/E0308".to_owned()),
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
        [
            "error: bad (rustc E0308)",
            "https://x.dev/E0308",
            "",
            "warning: unused (rustc)"
        ]
    );
    let link = &hover.markup().rows(40)[1];
    assert_eq!(link.spans.len(), 1);
    assert_eq!(link.spans[0].bytes, 0.."https://x.dev/E0308".len());
    assert_eq!(link.spans[0].role, querion_editor::Role::Link);
}

#[test]
fn hover_without_diagnostics_opens_with_the_answer() {
    let now = Instant::now();
    let (mut editor, doc) = served("abc\n", 1, Some(features()));
    keys(&mut editor, "space k", now);
    let seq = asked(&mut editor)[0].1;
    assert!(editor.popups().hover().is_none());
    assert!(editor.hover_result(doc, seq, docs("Some *docs*")));
    let markup = editor.popups().hover().map(|h| rows(h.markup(), 40));
    assert_eq!(markup, Some(vec!["Some docs".to_owned()]));
    keys(&mut editor, "space k", now);
    let seq = asked(&mut editor)[0].1;
    assert!(editor.popups().hover().is_none());
    assert!(editor.hover_result(doc, seq, None));
    assert_eq!(editor.message(), Some("no hover information"));
}

#[test]
fn hover_without_a_server_shows_diagnostics_or_a_message() {
    let now = Instant::now();
    let (mut editor, doc) = served("abc\n", 1, None);
    keys(&mut editor, "space k", now);
    assert_eq!(editor.message(), Some("no hover information"));
    assert!(editor.popups().hover().is_none());
    assert_eq!(asked(&mut editor), []);
    editor
        .set_diagnostics(doc, vec![diagnostic(0, 3, Severity::Info, "note")])
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "space k", now);
    assert!(editor.popups().hover().is_some());
    let (mut bare, _) = served(
        "abc\n",
        1,
        Some(ServerFeatures {
            hover: false,
            ..features()
        }),
    );
    keys(&mut bare, "space k", now);
    assert_eq!(asked(&mut bare), []);
    assert_eq!(bare.message(), Some("no hover information"));
}

#[test]
fn stale_hover_answers_are_dropped() {
    let now = Instant::now();
    let (mut editor, doc) = served("abc\n", 1, Some(features()));
    keys(&mut editor, "space k", now);
    let first = asked(&mut editor)[0].1;
    keys(&mut editor, "space k", now);
    let second = asked(&mut editor)[0].1;
    assert!(!editor.hover_result(doc, first, docs("old")));
    assert!(editor.hover_result(doc, second, docs("new")));
    keys(&mut editor, "space k", now);
    let third = asked(&mut editor)[0].1;
    keys(&mut editor, "i x esc", now);
    assert!(!editor.hover_result(doc, third, docs("late")));
}

#[test]
fn hover_scrolls_by_half_a_box_and_other_keys_close_it() {
    let now = Instant::now();
    let (mut editor, doc) = served("abc\n", 0, Some(features()));
    keys(&mut editor, "space k", now);
    let seq = asked(&mut editor)[0].1;
    let text = (1..=10)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    assert!(editor.hover_result(doc, seq, docs(&text)));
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
fn trigger_chars_ask_at_once_and_word_chars_after_the_delay() {
    let now = Instant::now();
    let (mut editor, _) = served("\n", 0, Some(features()));
    keys(&mut editor, "i", now);
    typed(&mut editor, "a", now);
    assert_eq!(asked(&mut editor), []);
    assert_eq!(editor.deadline(), None);
    typed(&mut editor, "b", now);
    assert_eq!(editor.deadline(), Some(now + Duration::from_millis(250)));
    editor.tick(now + Duration::from_millis(249));
    assert_eq!(asked(&mut editor), []);
    editor.tick(now + Duration::from_millis(250));
    let requests = asked(&mut editor);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, "completion Invoked");
    assert_eq!(requests[0].2, LineCol::new(0, 2));
    assert_eq!(editor.deadline(), None);
    let (mut dotted, _) = served("x\n", 1, Some(features()));
    keys(&mut dotted, "a", now);
    typed(&mut dotted, ".", now);
    let requests = asked(&mut dotted);
    assert_eq!(requests[0].0, "completion Character(\".\")");
    assert_eq!(requests[0].2, LineCol::new(0, 2));
}

#[test]
fn ctrl_x_asks_whatever_the_word_and_settings() {
    let now = Instant::now();
    let (mut editor, _) = served("\n", 0, Some(features()));
    editor.set_completion_settings(CompletionSettings {
        auto: false,
        ..CompletionSettings::default()
    });
    keys(&mut editor, "i", now);
    typed(&mut editor, "abc", now);
    assert_eq!(editor.deadline(), None);
    assert_eq!(asked(&mut editor), []);
    keys(&mut editor, "C-x", now);
    assert_eq!(asked(&mut editor)[0].0, "completion Invoked");
    let (mut none, _) = served(
        "\n",
        0,
        Some(ServerFeatures {
            completion: None,
            ..features()
        }),
    );
    keys(&mut none, "i", now);
    typed(&mut none, "abc.", now);
    keys(&mut none, "C-x", now);
    assert!(
        asked(&mut none)
            .iter()
            .all(|(kind, _, _)| !kind.starts_with("completion"))
    );
    keys(&mut none, "esc C-x", now);
    assert_eq!(asked(&mut none), []);
}

#[test]
fn the_menu_filters_as_the_word_grows_and_closes_without_a_match() {
    let now = Instant::now();
    let (mut editor, doc) = served("\n", 0, Some(features()));
    keys(&mut editor, "i", now);
    menu_of(
        &mut editor,
        doc,
        vec![item("into_iter"), item("iter"), item("len")],
        now,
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
    let (mut editor, doc) = served("a.\n", 2, Some(features()));
    keys(&mut editor, "i", now);
    menu_of(&mut editor, doc, vec![item("len")], now);
    typed(&mut editor, "l", now);
    keys(&mut editor, "backspace", now);
    assert!(editor.popups().menu().is_some());
    keys(&mut editor, "backspace", now);
    assert!(editor.popups().menu().is_none());
}

#[test]
fn incomplete_lists_are_asked_again_keeping_the_old_rows() {
    let now = Instant::now();
    let (mut editor, doc) = served("\n", 0, Some(features()));
    keys(&mut editor, "i C-x", now);
    let seq = asked(&mut editor)[0].1;
    assert!(editor.completion_result(doc, seq, true, vec![item("aa"), item("ab")], now));
    typed(&mut editor, "a", now);
    let again = asked(&mut editor);
    assert_eq!(again[0].0, "completion Incomplete");
    assert_eq!(labels(&editor), ["aa", "ab"]);
    typed(&mut editor, "b", now);
    let latest = asked(&mut editor)[0].1;
    assert_eq!(labels(&editor), ["ab"]);
    assert!(!editor.completion_result(doc, again[0].1, false, vec![item("x")], now));
    assert!(editor.completion_result(doc, latest, false, vec![item("abc"), item("abd")], now));
    assert_eq!(labels(&editor), ["abc", "abd"]);
    typed(&mut editor, "c", now);
    assert_eq!(asked(&mut editor), []);
    assert_eq!(labels(&editor), ["abc"]);
}

#[test]
fn a_late_answer_lands_on_the_word_typed_since() {
    let now = Instant::now();
    let (mut editor, doc) = served("x = \n", 4, Some(features()));
    keys(&mut editor, "i", now);
    typed(&mut editor, "fo", now);
    editor.tick(now + Duration::from_secs(1));
    let seq = asked(&mut editor)[0].1;
    typed(&mut editor, "ox", now);
    keys(&mut editor, "backspace", now);
    let foo = CompletionItem {
        edit: Some(edit(4, 6, "foobar")),
        ..item("foobar")
    };
    assert!(editor.completion_result(doc, seq, false, vec![foo, item("fob")], now));
    assert_eq!(labels(&editor), ["foobar"]);
    assert_eq!(
        editor.popups().menu().map(querion_editor::Menu::anchor),
        Some(4)
    );
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "x = foobar\n");
    assert_eq!(cursor(&editor), 10);
}

#[test]
fn answers_after_leaving_the_word_or_an_edit_elsewhere_are_dropped() {
    let now = Instant::now();
    let (mut editor, doc) = served("ab cd\n", 2, Some(features()));
    keys(&mut editor, "i C-x", now);
    let seq = asked(&mut editor)[0].1;
    keys(&mut editor, "right right", now);
    assert!(!editor.completion_result(doc, seq, false, vec![item("abc")], now));
    assert!(editor.popups().menu().is_none());
    keys(&mut editor, "C-x", now);
    let seq = asked(&mut editor)[0].1;
    let other = editor
        .split_view(querion_editor::Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    let tx = querion_core::Transaction::new(
        querion_core::ChangeSet::from_edits(6, [querion_core::Edit::insert(0, "z")])
            .unwrap_or_else(|err| panic!("{err}")),
    );
    editor
        .apply(other, &tx, now)
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(!editor.completion_result(doc, seq, false, vec![item("abc")], now));
}

#[test]
fn menu_keys_step_wrap_accept_and_close() {
    let now = Instant::now();
    let (mut editor, doc) = served("\n", 0, Some(features()));
    keys(&mut editor, "i", now);
    menu_of(&mut editor, doc, vec![item("a"), item("b"), item("c")], now);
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
    menu_of(&mut editor, doc, vec![item("x")], now);
    keys(&mut editor, "ret", now);
    assert_eq!(text(&editor), "b\n\n");
    assert!(editor.popups().menu().is_none());
    menu_of(&mut editor, doc, vec![item("x")], now);
    keys(&mut editor, "esc", now);
    assert_eq!(editor.mode(), Mode::Normal);
    assert!(editor.popups().menu().is_none());
}

#[test]
fn accept_uses_the_edit_then_insert_text_then_label() {
    let now = Instant::now();
    let (mut editor, doc) = served("v.le\n", 4, Some(features()));
    keys(&mut editor, "i", now);
    let len = CompletionItem {
        edit: Some(edit(2, 4, "len()")),
        ..item("len")
    };
    menu_of(&mut editor, doc, vec![len], now);
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "v.len()\n");
    let (mut editor, doc) = served("ma\n", 2, Some(features()));
    keys(&mut editor, "i", now);
    let insert = CompletionItem {
        insert_text: Some("map(".to_owned()),
        ..item("map")
    };
    menu_of(&mut editor, doc, vec![insert], now);
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "map(\n");
    typed(&mut editor, " ", now);
    menu_of(&mut editor, doc, vec![item("x")], now);
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "map( x\n");
}

#[test]
fn imports_go_in_the_same_undo_step_as_the_typing() {
    let now = Instant::now();
    let (mut editor, doc) = served("fn a() {}\n", 9, Some(features()));
    keys(&mut editor, "i", now);
    typed(&mut editor, "Ha", now);
    let map = CompletionItem {
        edit: Some(edit(9, 11, "HashMap")),
        additional: vec![edit(0, 0, "use std::collections::HashMap;\n")],
        ..item("HashMap")
    };
    menu_of(&mut editor, doc, vec![map], now);
    keys(&mut editor, "tab", now);
    assert_eq!(
        text(&editor),
        "use std::collections::HashMap;\nfn a() {}HashMap\n"
    );
    keys(&mut editor, "esc u", now);
    assert_eq!(text(&editor), "fn a() {}\n");
}

#[test]
fn other_cursors_with_the_same_word_get_the_same_edit() {
    let now = Instant::now();
    let (mut editor, doc) = served("ab\nab\nxb\n", 2, Some(features()));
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
    let abc = CompletionItem {
        edit: Some(edit(0, 2, "abc")),
        ..item("abc")
    };
    menu_of(&mut editor, doc, vec![abc], now);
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
fn snippet_items_are_inserted_as_plain_text() {
    let now = Instant::now();
    let (mut editor, doc) = served("\n", 0, Some(features()));
    keys(&mut editor, "i", now);
    let snippet = CompletionItem {
        insert_text: Some("foo(${1:a}, $2)$0;".to_owned()),
        snippet: true,
        ..item("foo")
    };
    menu_of(&mut editor, doc, vec![snippet], now);
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "foo(a, );\n");
    assert_eq!(cursor(&editor), 8);
}

#[test]
fn the_selected_item_is_resolved_after_it_settles() {
    let now = Instant::now();
    let (mut editor, doc) = served("\n", 0, Some(features()));
    keys(&mut editor, "i", now);
    let documented = CompletionItem {
        documentation: docs("Known."),
        ..item("b")
    };
    menu_of(&mut editor, doc, vec![item("a"), documented], now);
    let due = editor.deadline();
    assert_eq!(due, Some(now + Duration::from_millis(100)));
    keys(&mut editor, "C-n", now);
    assert_eq!(editor.deadline(), None);
    keys(&mut editor, "C-p", now);
    editor.tick(now + Duration::from_millis(100));
    let requests = asked(&mut editor);
    assert_eq!(requests[0].0, "resolve 0");
    assert!(editor.resolve_result(doc, requests[0].1, Some("fn()".to_owned()), docs("Docs.")));
    let shown = editor
        .popups()
        .menu()
        .and_then(|menu| menu.doc().map(|doc| rows(doc, 30)));
    assert_eq!(
        shown,
        Some(vec!["fn()".to_owned(), String::new(), "Docs.".to_owned()])
    );
}

#[test]
fn signature_help_opens_on_a_trigger_and_retriggers_while_shown() {
    let now = Instant::now();
    let (mut editor, doc) = served("f\n", 1, Some(features()));
    keys(&mut editor, "i", now);
    typed(&mut editor, "(", now);
    let requests = asked(&mut editor);
    let sig = requests
        .iter()
        .find(|(kind, _, _)| kind.starts_with("signature"))
        .cloned()
        .unwrap_or_else(|| panic!("{requests:?}"));
    assert_eq!(
        sig.0,
        format!(
            "signature {:?} false",
            SignatureTrigger::Character("(".to_owned())
        )
    );
    let help = SignatureHelp {
        signatures: vec![
            Signature {
                label: "f(a, b)".to_owned(),
                documentation: None,
                parameters: vec![
                    Parameter {
                        label: ParameterLabel::Offsets(2, 3),
                        documentation: None,
                    },
                    Parameter {
                        label: ParameterLabel::Offsets(5, 6),
                        documentation: None,
                    },
                ],
                active_parameter: None,
            },
            Signature {
                label: "f()".to_owned(),
                documentation: None,
                parameters: Vec::new(),
                active_parameter: None,
            },
        ],
        active_signature: None,
        active_parameter: Some(0),
    };
    assert!(editor.signature_result(doc, sig.1, Some(help.clone())));
    let shown = |editor: &Editor| editor.popups().signature().map(|s| rows(s.markup(), 30));
    assert_eq!(shown(&editor), Some(vec!["f(a, b)  1/2".to_owned()]));
    keys(&mut editor, "A-n", now);
    assert_eq!(shown(&editor), Some(vec!["f()  2/2".to_owned()]));
    keys(&mut editor, "A-n", now);
    assert_eq!(shown(&editor), Some(vec!["f(a, b)  1/2".to_owned()]));
    keys(&mut editor, "A-p", now);
    assert_eq!(shown(&editor), Some(vec!["f()  2/2".to_owned()]));
    typed(&mut editor, "x", now);
    let again = asked(&mut editor);
    let retrigger = again
        .iter()
        .find(|(kind, _, _)| kind.starts_with("signature"))
        .cloned()
        .unwrap_or_else(|| panic!("{again:?}"));
    assert_eq!(retrigger.0, "signature ContentChange true");
    assert!(!editor.signature_result(doc, sig.1, Some(help)));
    assert!(editor.signature_result(doc, retrigger.1, None));
    assert!(editor.popups().signature().is_none());
}

#[test]
fn esc_closes_signature_help_and_leaves_insert_mode() {
    let now = Instant::now();
    let (mut editor, doc) = served("f\n", 1, Some(features()));
    keys(&mut editor, "i", now);
    typed(&mut editor, "(", now);
    let seq = asked(&mut editor)
        .into_iter()
        .find(|(kind, _, _)| kind.starts_with("signature"))
        .map_or_default(|(_, seq, _)| seq);
    let help = SignatureHelp {
        signatures: vec![Signature {
            label: "f()".to_owned(),
            documentation: None,
            parameters: Vec::new(),
            active_parameter: None,
        }],
        active_signature: None,
        active_parameter: None,
    };
    assert!(editor.signature_result(doc, seq, Some(help)));
    keys(&mut editor, "esc", now);
    assert!(editor.popups().signature().is_none());
    assert_eq!(editor.mode(), Mode::Normal);
    keys(&mut editor, "i", now);
    editor
        .run("signature_help", querion_editor::Invocation::new(now))
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(asked(&mut editor)[0].0, "signature Invoked false");
}

#[test]
fn a_click_closes_every_popup() {
    let now = Instant::now();
    let (mut editor, doc) = served("\n", 0, Some(features()));
    keys(&mut editor, "i", now);
    menu_of(&mut editor, doc, vec![item("a")], now);
    editor.close_popups();
    assert!(!editor.popups().is_open());
    let _ = CompletionTrigger::Invoked;
}
