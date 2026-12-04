use std::path::PathBuf;
use std::time::{Duration, Instant};

use querion_core::{Range, Rope, Selection};
use querion_editor::words::{self, WordSet};
use querion_editor::{
    CompletionItem, CompletionSettings, DocumentId, Editor, Request, ServerFeatures,
};

use crate::popups::{asked, features, item, keys, labels, served, text, typed};

fn settings(auto: bool, words: bool) -> CompletionSettings {
    CompletionSettings {
        auto,
        words,
        ..CompletionSettings::default()
    }
}

fn set(text: &str) -> WordSet {
    words::scan(Rope::from_str(text).slice(..))
}

/// The word indexes asked since the last call, as (document, version),
/// each answered with the words of its text.
fn index(editor: &mut Editor) -> Vec<(DocumentId, u64)> {
    let mut asked = Vec::new();
    for request in editor.take_requests() {
        if let Request::IndexWords {
            document,
            version,
            text,
        } = request
        {
            asked.push((document, version));
            assert!(
                editor
                    .words_result(document, version, words::scan(text.slice(..)))
                    .is_ok()
            );
        }
    }
    asked
}

/// `served` with words on and every document indexed.
fn worded(
    text: &str,
    cursor: usize,
    features: Option<ServerFeatures>,
    auto: bool,
) -> (Editor, DocumentId) {
    let (mut editor, doc) = served(text, cursor, features);
    editor.set_completion_settings(settings(auto, true));
    assert_eq!(index(&mut editor), [(doc, 0)]);
    (editor, doc)
}

fn no_server() -> Option<ServerFeatures> {
    None
}

fn details(editor: &Editor) -> Vec<Option<String>> {
    editor.popups().menu().map_or_else(Vec::new, |menu| {
        (0..menu.len())
            .filter_map(|n| menu.item(n).map(|item| item.detail.clone()))
            .collect()
    })
}

#[test]
fn without_a_server_words_open_after_the_delay_and_tab_inserts_one() {
    let now = Instant::now();
    let (mut editor, _) = worded("alpha alpine beta\n\n", 18, no_server(), true);
    keys(&mut editor, "i", now);
    typed(&mut editor, "a", now);
    assert_eq!(editor.deadline(), None);
    typed(&mut editor, "l", now);
    let due = now + Duration::from_millis(250);
    assert_eq!(editor.deadline(), Some(due));
    editor.tick(due);
    assert_eq!(asked(&mut editor), []);
    assert_eq!(labels(&editor), ["alpha", "alpine"]);
    let menu = editor.popups().menu().unwrap_or_else(|| panic!("no menu"));
    assert_eq!(menu.item(0).map(CompletionItem::kind_tag), Some("tx"));
    assert!(menu.doc().is_none());
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "alpha alpine beta\nalpha\n");
    assert!(editor.popups().menu().is_none());
}

#[test]
fn without_a_server_ctrl_x_opens_words_at_once_whatever_auto_says() {
    let now = Instant::now();
    let (mut editor, _) = worded("alpha beta\n\n", 11, no_server(), false);
    keys(&mut editor, "i", now);
    typed(&mut editor, "be", now);
    assert_eq!(editor.deadline(), None);
    assert!(editor.popups().menu().is_none());
    keys(&mut editor, "C-x", now);
    assert_eq!(labels(&editor), ["beta"]);
    typed(&mut editor, "q", now);
    assert!(editor.popups().menu().is_none());
    keys(&mut editor, "esc C-x", now);
    assert!(editor.popups().menu().is_none());
}

#[test]
fn server_items_come_first_then_words_not_among_them() {
    let now = Instant::now();
    let (mut editor, doc) = worded("format formula\n\n", 15, Some(features()), true);
    keys(&mut editor, "i", now);
    typed(&mut editor, "fo", now);
    keys(&mut editor, "C-x", now);
    let Some(&(_, seq, _)) = asked(&mut editor).last() else {
        panic!("not asked");
    };
    let fmt = CompletionItem {
        insert_text: Some("formula".to_owned()),
        ..item("formula()")
    };
    let items = vec![item("format"), fmt, item("for_each")];
    assert!(editor.completion_result(doc, seq, false, items, now));
    assert_eq!(labels(&editor), ["for_each", "format", "formula()"]);
    let (mut words, doc) = worded("format formula forge\n\n", 21, Some(features()), true);
    keys(&mut words, "i", now);
    typed(&mut words, "fo", now);
    keys(&mut words, "C-x", now);
    let Some(&(_, seq, _)) = asked(&mut words).last() else {
        panic!("not asked");
    };
    assert!(words.completion_result(doc, seq, false, vec![item("format")], now));
    assert_eq!(labels(&words), ["format", "forge", "formula"]);
    keys(&mut words, "C-n tab", now);
    assert_eq!(text(&words), "format formula forge\nforge\n");
}

#[test]
fn an_empty_server_answer_keeps_the_words() {
    let now = Instant::now();
    let (mut editor, doc) = worded("gamma\n\n", 6, Some(features()), true);
    keys(&mut editor, "i", now);
    typed(&mut editor, "ga", now);
    keys(&mut editor, "C-x", now);
    let Some(&(_, seq, _)) = asked(&mut editor).last() else {
        panic!("not asked");
    };
    assert!(editor.completion_result(doc, seq, false, Vec::new(), now));
    assert_eq!(labels(&editor), ["gamma"]);
    let (mut off, doc) = served("gamma\n\n", 6, Some(features()));
    keys(&mut off, "i", now);
    typed(&mut off, "ga", now);
    keys(&mut off, "C-x", now);
    let Some(&(_, seq, _)) = asked(&mut off).last() else {
        panic!("not asked");
    };
    assert!(off.completion_result(doc, seq, false, Vec::new(), now));
    assert!(off.popups().menu().is_none());
}

#[test]
fn the_word_being_typed_is_left_out_while_it_occurs_once() {
    let now = Instant::now();
    let (mut editor, _) = worded("\n", 0, no_server(), true);
    keys(&mut editor, "i", now);
    typed(&mut editor, "zebra", now);
    keys(&mut editor, "C-x", now);
    assert!(editor.popups().menu().is_none());
    let (mut twice, _) = worded("zebra\n\n", 6, no_server(), true);
    keys(&mut twice, "i", now);
    typed(&mut twice, "zeb", now);
    keys(&mut twice, "C-x", now);
    assert_eq!(labels(&twice), ["zebra"]);
    typed(&mut twice, "ra", now);
    assert_eq!(labels(&twice), ["zebra"]);
}

#[test]
fn a_shorter_word_picks_the_words_again() {
    let now = Instant::now();
    let (mut editor, _) = worded("alpha also\n\n", 11, no_server(), true);
    keys(&mut editor, "i", now);
    typed(&mut editor, "alph", now);
    keys(&mut editor, "C-x", now);
    assert_eq!(labels(&editor), ["alpha"]);
    keys(&mut editor, "backspace backspace", now);
    assert_eq!(labels(&editor), ["alpha", "also"]);
}

#[test]
fn words_of_other_documents_show_their_file_name() {
    let now = Instant::now();
    let (mut editor, _) = worded("gamma\n\n", 6, no_server(), true);
    let other = editor.open_document(
        Rope::from_str("gamut gamma\n"),
        Some(PathBuf::from("/w/notes.md")),
    );
    assert_eq!(index(&mut editor), [(other, 0)]);
    keys(&mut editor, "i", now);
    typed(&mut editor, "gam", now);
    keys(&mut editor, "C-x", now);
    assert_eq!(labels(&editor), ["gamma", "gamut"]);
    assert_eq!(details(&editor), [None, Some("notes.md".to_owned())]);
}

#[test]
fn accept_replaces_the_word_at_every_cursor_typing_it() {
    let now = Instant::now();
    let (mut editor, _) = worded("delta\nde\nde\nxe\n", 8, no_server(), true);
    let selection = Selection::new(vec![Range::point(8), Range::point(11), Range::point(14)], 0)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(editor.focused(), selection)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "i C-x", now);
    assert_eq!(labels(&editor), ["delta"]);
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "delta\ndelta\ndelta\nxe\n");
}

#[test]
fn documents_are_indexed_on_open_and_a_second_after_the_last_edit() {
    let now = Instant::now();
    let (mut editor, doc) = worded("one two \n", 8, no_server(), true);
    assert_eq!(index(&mut editor), []);
    keys(&mut editor, "i", now);
    typed(&mut editor, "three ", now);
    assert_eq!(index(&mut editor), []);
    let at = editor.deadline().unwrap_or_else(|| panic!("no deadline"));
    assert!(at > now && at <= Instant::now() + Duration::from_secs(1));
    typed(&mut editor, "x", now);
    assert_eq!(index(&mut editor), []);
    let later = editor.deadline().unwrap_or_else(|| panic!("no deadline"));
    assert!(later >= at);
    let before = later
        .checked_sub(Duration::from_millis(1))
        .unwrap_or_else(|| panic!("no time before"));
    editor.tick(before);
    assert_eq!(index(&mut editor), []);
    editor.tick(later);
    let version = editor.focused_document().version();
    assert_eq!(index(&mut editor), [(doc, version)]);
    let held = editor
        .document_words(doc)
        .map(|set| set.iter().collect::<Vec<_>>());
    assert_eq!(held, Some(vec!["one", "three", "two"]));
    assert_eq!(editor.deadline(), None);
}

#[test]
fn an_older_index_is_dropped() {
    let (mut editor, doc) = worded("one\n", 0, no_server(), true);
    assert!(editor.words_result(doc, 3, set("newer")).is_ok());
    assert!(editor.words_result(doc, 2, set("older")).is_err());
    assert!(editor.words_result(doc, 3, set("again")).is_ok());
    let held = editor
        .document_words(doc)
        .map(|set| set.iter().collect::<Vec<_>>());
    assert_eq!(held, Some(vec!["again"]));
}

#[test]
fn turned_off_nothing_is_indexed_and_the_menu_is_the_servers() {
    let now = Instant::now();
    let (mut editor, doc) = worded("gamma\n\n", 6, Some(features()), true);
    editor.set_completion_settings(settings(true, false));
    assert_eq!(editor.document_words(doc).map(WordSet::len), Some(0));
    assert!(editor.words_result(doc, 0, set("gamma")).is_err());
    keys(&mut editor, "i", now);
    typed(&mut editor, "ga", now);
    keys(&mut editor, "C-x", now);
    let Some(&(_, seq, _)) = asked(&mut editor).last() else {
        panic!("not asked");
    };
    assert!(editor.completion_result(doc, seq, false, vec![item("garden")], now));
    assert_eq!(labels(&editor), ["garden"]);
    assert_eq!(index(&mut editor), []);
    let (mut none, _) = served("gamma\n\n", 6, no_server());
    keys(&mut none, "i", now);
    typed(&mut none, "ga", now);
    assert_eq!(none.deadline(), None);
    keys(&mut none, "C-x", now);
    assert!(none.popups().menu().is_none());
    editor.set_completion_settings(settings(true, true));
    assert_eq!(
        index(&mut editor),
        [(doc, editor.focused_document().version())]
    );
}

#[test]
fn an_incomplete_list_asked_again_keeps_the_words() {
    let now = Instant::now();
    let (mut editor, doc) = worded("gamma gamut\n\n", 12, Some(features()), true);
    keys(&mut editor, "i", now);
    typed(&mut editor, "ga", now);
    keys(&mut editor, "C-x", now);
    let Some(&(_, seq, _)) = asked(&mut editor).last() else {
        panic!("not asked");
    };
    assert!(editor.completion_result(doc, seq, true, vec![item("gap")], now));
    assert_eq!(labels(&editor), ["gap", "gamma", "gamut"]);
    typed(&mut editor, "m", now);
    let requests = asked(&mut editor);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, "completion Incomplete");
    assert_eq!(labels(&editor), ["gamma", "gamut"]);
    let seq = requests[0].1;
    assert!(editor.completion_result(doc, seq, false, vec![item("gamut")], now));
    assert_eq!(labels(&editor), ["gamut", "gamma"]);
}
