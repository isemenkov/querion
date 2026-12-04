use std::time::Instant;

use querion_config::{EXPERIMENTS, Experiments};
use querion_core::{Edit, Range, Selection, Transaction};
use querion_editor::{CompletionItem, DocumentId, Editor, Invocation, KeyPress};

use crate::popups::{features, item, keys, labels, menu_of, press, served, text, typed};

fn snippets(on: bool) -> Experiments {
    let mut experiments = Experiments::none(EXPERIMENTS);
    assert!(experiments.set("snippets", on));
    experiments
}

fn snippet(label: &str, body: &str) -> CompletionItem {
    CompletionItem {
        insert_text: Some(body.to_owned()),
        snippet: true,
        ..item(label)
    }
}

/// `text` in insert mode at `cursor` with the experiment on, `body`
/// accepted from the menu.
fn accepted(text: &str, cursor: usize, body: &str) -> (Editor, DocumentId, Instant) {
    let now = Instant::now();
    let (mut editor, doc) = served(text, cursor, Some(features()));
    editor.set_experiments(snippets(true));
    keys(&mut editor, "i", now);
    menu_of(&mut editor, doc, vec![snippet("foo", body)], now);
    keys(&mut editor, "tab", now);
    (editor, doc, now)
}

/// `tab` as a keyboard sends it, with its text.
fn tab(editor: &mut Editor, now: Instant) {
    let press = KeyPress {
        text: Some("\t".to_owned()),
        ..press("tab")
    };
    editor
        .key(&press, now)
        .unwrap_or_else(|err| panic!("{err}"));
}

/// Each range as (anchor, head).
fn ranges(editor: &Editor) -> Vec<(usize, usize)> {
    editor
        .focused_view()
        .selection()
        .iter()
        .map(|range| (range.anchor, range.head))
        .collect()
}

#[test]
fn tab_walks_the_tabstops_and_ends_at_the_final_stop() {
    let (mut editor, _, now) = accepted("\n", 0, "foo(${1:a}, ${2:b})$0;");
    assert_eq!(text(&editor), "foo(a, b);\n");
    assert!(editor.in_snippet());
    assert_eq!(ranges(&editor), [(5, 4)]);
    assert_eq!(editor.snippet_marks(editor.focused()), [(4, 5), (7, 8)]);
    keys(&mut editor, "tab", now);
    assert_eq!(ranges(&editor), [(8, 7)]);
    keys(&mut editor, "S-tab", now);
    assert_eq!(ranges(&editor), [(5, 4)]);
    keys(&mut editor, "tab tab", now);
    assert_eq!(ranges(&editor), [(9, 9)]);
    assert!(!editor.in_snippet());
    assert_eq!(editor.snippet_marks(editor.focused()), []);
    tab(&mut editor, now);
    assert_eq!(text(&editor), "foo(a, b)   ;\n");
    assert_eq!(ranges(&editor), [(12, 12)]);
}

#[test]
fn the_first_edit_replaces_the_placeholder() {
    let (mut editor, _, now) = accepted("\n", 0, "foo(${1:abc}, ${2:b})$0;");
    typed(&mut editor, "xy", now);
    assert_eq!(text(&editor), "foo(xy, b);\n");
    assert!(editor.in_snippet());
    keys(&mut editor, "tab", now);
    assert_eq!(ranges(&editor), [(9, 8)]);
    keys(&mut editor, "backspace", now);
    assert_eq!(text(&editor), "foo(xy, );\n");
    keys(&mut editor, "S-tab", now);
    assert_eq!(ranges(&editor), [(6, 4)]);
    keys(&mut editor, "del", now);
    assert_eq!(text(&editor), "foo(, );\n");
    assert!(editor.in_snippet());
}

#[test]
fn a_motion_keeps_the_placeholder_and_moves_the_cursor() {
    let (mut editor, _, now) = accepted("\n", 0, "foo(${1:abc})$0");
    keys(&mut editor, "right", now);
    assert_eq!(ranges(&editor), [(5, 5)]);
    typed(&mut editor, "x", now);
    assert_eq!(text(&editor), "foo(axbc)\n");
    assert!(editor.in_snippet());
    keys(&mut editor, "tab", now);
    assert_eq!(ranges(&editor), [(9, 9)]);
}

#[test]
fn mirrors_are_edited_together() {
    let (mut editor, _, now) = accepted("\n", 0, "let ${1:x} = $1 + ${1:y};");
    assert_eq!(text(&editor), "let x = x + x;\n");
    assert_eq!(ranges(&editor), [(5, 4), (9, 8), (13, 12)]);
    typed(&mut editor, "ab", now);
    assert_eq!(text(&editor), "let ab = ab + ab;\n");
    keys(&mut editor, "backspace", now);
    assert_eq!(text(&editor), "let a = a + a;\n");
}

#[test]
fn a_snippet_goes_in_at_every_cursor() {
    let now = Instant::now();
    let (mut editor, doc) = served("fo\nfo\nfo\n", 2, Some(features()));
    editor.set_experiments(snippets(true));
    keys(&mut editor, "i", now);
    let cursors = Selection::new(vec![Range::point(2), Range::point(5), Range::point(8)], 0)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(editor.focused(), cursors)
        .unwrap_or_else(|err| panic!("{err}"));
    menu_of(&mut editor, doc, vec![snippet("foo", "foo(${1:x})$0")], now);
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "foo(x)\nfoo(x)\nfoo(x)\n");
    assert_eq!(ranges(&editor), [(5, 4), (12, 11), (19, 18)]);
    typed(&mut editor, "yz", now);
    assert_eq!(text(&editor), "foo(yz)\nfoo(yz)\nfoo(yz)\n");
    keys(&mut editor, "tab", now);
    assert_eq!(ranges(&editor), [(7, 7), (15, 15), (23, 23)]);
}

#[test]
fn lines_after_the_first_take_the_indentation_of_the_accept_line() {
    let (editor, _, _) = accepted("    \n", 4, "if ${1:c} {\n\t$0\n}");
    assert_eq!(text(&editor), "    if c {\n        \n    }\n");
    assert_eq!(ranges(&editor), [(8, 7)]);
}

#[test]
fn variables_are_read_at_the_accept() {
    let (editor, _, _) = accepted("\n", 0, "// $TM_FILENAME_BASE ${1:$UNKNOWN}$0");
    assert_eq!(text(&editor), "// a UNKNOWN\n");
    assert_eq!(ranges(&editor), [(12, 5)]);
}

#[test]
fn leaving_the_snippet_ends_the_session() {
    let (mut editor, _, now) = accepted("  \n", 2, "foo(${1:a})$0");
    keys(&mut editor, "home", now);
    assert!(!editor.in_snippet());
    keys(&mut editor, "end", now);
    tab(&mut editor, now);
    assert_eq!(text(&editor), "  foo(a)    \n");
    assert_eq!(ranges(&editor), [(12, 12)]);
}

#[test]
fn leaving_insert_mode_ends_the_session() {
    let (mut editor, _, now) = accepted("\n", 0, "foo(${1:a})$0");
    keys(&mut editor, "esc", now);
    assert!(!editor.in_snippet());
}

#[test]
fn undo_ends_the_session() {
    let (mut editor, _, _) = accepted("\n", 0, "foo(${1:a})$0");
    let view = editor.focused();
    assert!(editor.undo(view).is_ok_and(|undone| undone));
    assert!(!editor.in_snippet());
}

#[test]
fn changes_from_another_view_end_it_only_on_a_tabstop() {
    let (mut editor, doc, now) = accepted("\nend\n", 0, "foo(${1:a}, ${2:b})$0");
    let main = editor.focused();
    let other = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    editor.focus(main).unwrap_or_else(|err| panic!("{err}"));
    let len = editor.focused_document().text().len_chars();
    let insert = |at: usize, len: usize| {
        Transaction::new(
            querion_core::ChangeSet::from_edits(len, vec![Edit::insert(at, "!")])
                .unwrap_or_else(|err| panic!("{err}")),
        )
    };
    editor
        .apply(other, &insert(len - 1, len), now)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(other, &insert(0, len + 1), now)
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.in_snippet());
    assert_eq!(editor.snippet_marks(editor.focused()), [(5, 6), (8, 9)]);
    editor
        .apply(other, &insert(8, len + 2), now)
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(!editor.in_snippet());
}

#[test]
fn a_new_snippet_replaces_the_session() {
    let (mut editor, doc, now) = accepted("\n", 0, "foo(${1:a}, ${2:b})$0");
    keys(&mut editor, "tab", now);
    typed(&mut editor, "ba", now);
    menu_of(&mut editor, doc, vec![snippet("bar", "bar(${1:c})$0")], now);
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "foo(a, bar(c))\n");
    assert_eq!(ranges(&editor), [(12, 11)]);
    keys(&mut editor, "tab", now);
    assert_eq!(ranges(&editor), [(13, 13)]);
    assert!(!editor.in_snippet());
}

#[test]
fn a_choice_opens_the_menu_of_its_options() {
    let (mut editor, _, now) = accepted("\n", 0, "let ${1|one,two,three|} = ${2:v};");
    assert_eq!(text(&editor), "let one = v;\n");
    assert_eq!(labels(&editor), ["one", "two", "three"]);
    keys(&mut editor, "C-n tab", now);
    assert_eq!(text(&editor), "let two = v;\n");
    assert!(editor.popups().menu().is_none());
    assert_eq!(ranges(&editor), [(7, 7)]);
    keys(&mut editor, "tab", now);
    assert_eq!(ranges(&editor), [(11, 10)]);
}

#[test]
fn the_end_command_ends_the_session() {
    let (mut editor, _, now) = accepted("\n", 0, "foo(${1:a}, ${2:b})$0");
    assert!(
        editor
            .run("exp_snippets_next", Invocation::new(now))
            .is_ok()
    );
    assert_eq!(ranges(&editor), [(8, 7)]);
    assert!(
        editor
            .run("exp_snippets_prev", Invocation::new(now))
            .is_ok()
    );
    assert_eq!(ranges(&editor), [(5, 4)]);
    assert!(editor.run("exp_snippets_end", Invocation::new(now)).is_ok());
    assert!(!editor.in_snippet());
    editor.set_experiments(snippets(false));
    assert!(
        editor
            .run("exp_snippets_next", Invocation::new(now))
            .is_err()
    );
}

#[test]
fn with_the_experiment_off_snippets_stay_plain_text() {
    let now = Instant::now();
    let (mut editor, doc) = served("\n", 0, Some(features()));
    editor.set_experiments(snippets(false));
    keys(&mut editor, "i", now);
    menu_of(
        &mut editor,
        doc,
        vec![snippet("foo", "foo(${1:a}, $1)$0;")],
        now,
    );
    keys(&mut editor, "tab", now);
    assert_eq!(text(&editor), "foo(a, );\n");
    assert!(!editor.in_snippet());
    assert_eq!(ranges(&editor), [(8, 8)]);
    tab(&mut editor, now);
    assert_eq!(text(&editor), "foo(a, )    ;\n");
    assert_eq!(ranges(&editor), [(12, 12)]);
}
