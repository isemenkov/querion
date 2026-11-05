#[allow(dead_code)]
mod common;

use std::path::PathBuf;
use std::time::Instant;

use common::keys;
use glyph_config::keymap::{self, KeymapFile};
use glyph_config::{Key, KeyCode, Languages, Modifiers};
use glyph_core::Rope;
use glyph_editor::{
    DocumentId, Editor, FileText, KeyPress, Keymap, Mode, PickerId, PickerKind, RANK_CAP, Ranked,
    Request, picker,
};

const ROOT: &str = "/w";

fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_directories(PathBuf::from(ROOT), PathBuf::from(ROOT));
    editor.set_languages(Languages::default());
    editor
}

fn open(editor: &mut Editor, path: &str, text: &str) -> DocumentId {
    editor.open_file(PathBuf::from(path), FileText::new(Rope::from_str(text)))
}

/// `space f` and the `ListFiles` it asks for.
fn file_picker(editor: &mut Editor) -> PickerId {
    keys(editor, "space f");
    let requests = editor.take_requests();
    let [Request::ListFiles { picker, root }] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    assert_eq!(root, &PathBuf::from(ROOT));
    *picker
}

fn listed(editor: &mut Editor, labels: &[&str], done: bool) -> PickerId {
    let picker = file_picker(editor);
    let labels = labels.iter().map(|label| (*label).to_owned()).collect();
    assert!(editor.picker_items(picker, labels, done));
    picker
}

fn type_text(editor: &mut Editor, text: &str) {
    for c in text.chars() {
        let press = KeyPress {
            key: Key::new(KeyCode::Char(c), Modifiers::NONE),
            fallback: None,
            text: Some(c.to_string()),
        };
        editor
            .key(&press, Instant::now())
            .unwrap_or_else(|err| panic!("{c}: {err}"));
    }
}

/// The rankings asked for, as `(picker, generation, query, items)`.
fn rankings(editor: &mut Editor) -> Vec<(PickerId, u64, String, Ranked)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::RankPicker {
                picker,
                generation,
                query,
                kind,
                items,
            } => {
                let ranked = picker::rank(&items, &query, &kind, RANK_CAP);
                Some((picker, generation, query, ranked))
            }
            _ => None,
        })
        .collect()
}

/// Answers every ranking asked for, in order.
fn answer(editor: &mut Editor) {
    for (picker, generation, _, ranked) in rankings(editor) {
        editor.picker_ranked(picker, generation, ranked);
    }
}

fn rows(editor: &Editor) -> Vec<String> {
    let Some(picker) = editor.picker() else {
        return Vec::new();
    };
    (0..picker.len())
        .filter_map(|n| picker.row(n))
        .map(|(item, _)| item.label.clone())
        .collect()
}

fn selected(editor: &Editor) -> Option<String> {
    let picker = editor.picker()?;
    let (item, _) = picker.row(picker.selected()?)?;
    Some(item.label.clone())
}

#[test]
fn space_f_lists_the_root_and_batches_show_in_order() {
    let mut editor = editor();
    let picker = listed(&mut editor, &["b.rs", "a.rs"], false);
    let open = editor
        .picker()
        .map(|p| (p.id(), p.kind().clone(), p.walking()));
    assert_eq!(
        open,
        Some((
            picker,
            PickerKind::Files {
                root: PathBuf::from(ROOT)
            },
            true
        ))
    );
    assert!(editor.picker_items(picker, vec!["src/c.rs".to_owned()], true));
    assert_eq!(rows(&editor), ["b.rs", "a.rs", "src/c.rs"]);
    assert_eq!(editor.take_requests(), []);
    let p = editor.picker().unwrap_or_else(|| panic!("closed"));
    assert!(!p.walking() && !p.is_stale());
    assert_eq!((p.matched(), p.items().len()), (3, 3));
    let target = p.items().get(2).map(|item| item.target.clone());
    assert_eq!(
        target,
        Some(glyph_editor::Target::Path(PathBuf::from("/w/src/c.rs")))
    );
}

#[test]
fn one_ranking_per_generation_and_stale_answers_are_dropped() {
    let mut editor = editor();
    let picker = listed(&mut editor, &["ab", "b", "abc"], true);
    type_text(&mut editor, "a");
    type_text(&mut editor, "b");
    let asked = rankings(&mut editor);
    let queries: Vec<(u64, &str)> = asked.iter().map(|(_, g, q, _)| (*g, q.as_str())).collect();
    assert_eq!(queries, [(2, "ab")]);
    assert_eq!(rankings(&mut editor).len(), 0);
    assert_eq!(rows(&editor), ["ab", "b", "abc"]);
    assert!(editor.picker().is_some_and(glyph_editor::Picker::is_stale));
    let (_, generation, _, ranked) = asked[0].clone();
    assert!(!editor.picker_ranked(picker, generation + 1, ranked.clone()));
    assert!(editor.picker_ranked(picker, generation, ranked.clone()));
    assert_eq!(rows(&editor), ["ab", "abc"]);
    assert!(!editor.picker_ranked(picker, generation, ranked));
    type_text(&mut editor, "c");
    let asked = rankings(&mut editor);
    assert_eq!(asked.len(), 1);
    assert_eq!(rows(&editor), ["ab", "abc"]);
    let items = editor
        .picker()
        .map(|p| p.items().clone())
        .unwrap_or_default();
    let older = picker::rank(&items, "a", &PickerKind::Buffers, RANK_CAP);
    assert!(!editor.picker_ranked(picker, 1, older));
    answer_with(&mut editor, asked);
    assert_eq!(rows(&editor), ["abc"]);
    keys(&mut editor, "esc");
    let id = file_picker(&mut editor);
    assert_ne!(id, picker);
    type_text(&mut editor, "a");
    let late = picker::rank(
        &glyph_editor::Items::default(),
        "a",
        &PickerKind::Buffers,
        1,
    );
    assert!(!editor.picker_ranked(picker, 9, late));
}

fn answer_with(editor: &mut Editor, asked: Vec<(PickerId, u64, String, Ranked)>) {
    for (picker, generation, _, ranked) in asked {
        assert!(editor.picker_ranked(picker, generation, ranked));
    }
}

#[test]
fn items_arriving_with_a_query_are_ranked_again() {
    let mut editor = editor();
    let picker = listed(&mut editor, &["main.rs"], false);
    type_text(&mut editor, "m");
    answer(&mut editor);
    assert!(editor.picker_items(picker, vec!["src/mod.rs".to_owned(), "x".to_owned()], true));
    assert_eq!(rows(&editor), ["main.rs"]);
    assert_eq!(
        editor.picker().map(|p| (p.matched(), p.items().len())),
        Some((1, 3))
    );
    answer(&mut editor);
    assert_eq!(rows(&editor), ["main.rs", "src/mod.rs"]);
}

#[test]
fn the_selection_moves_wraps_and_stays_on_its_item() {
    let mut editor = editor();
    listed(&mut editor, &["a1", "b", "a2", "a3", "a4"], true);
    editor.set_picker_height(2);
    keys(&mut editor, "up");
    assert_eq!(selected(&editor).as_deref(), Some("a4"));
    keys(&mut editor, "down");
    assert_eq!(selected(&editor).as_deref(), Some("a1"));
    keys(&mut editor, "pagedown");
    assert_eq!(selected(&editor).as_deref(), Some("a2"));
    assert_eq!(editor.picker().map(glyph_editor::Picker::scroll), Some(1));
    keys(&mut editor, "pageup");
    assert_eq!(selected(&editor).as_deref(), Some("a1"));
    keys(&mut editor, "C-n C-n C-n");
    assert_eq!(selected(&editor).as_deref(), Some("a3"));
    type_text(&mut editor, "a");
    answer(&mut editor);
    assert_eq!(rows(&editor), ["a1", "a2", "a3", "a4"]);
    assert_eq!(selected(&editor).as_deref(), Some("a3"));
    type_text(&mut editor, "4");
    answer(&mut editor);
    assert_eq!(selected(&editor).as_deref(), Some("a4"));
    keys(&mut editor, "backspace backspace");
    assert_eq!(selected(&editor).as_deref(), Some("a4"));
    type_text(&mut editor, "b");
    answer(&mut editor);
    assert_eq!(selected(&editor).as_deref(), Some("b"));
}

#[test]
fn ret_opens_a_file_or_shows_it_when_open() {
    let mut editor = editor();
    let a = open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, "i x esc");
    listed(&mut editor, &["b.rs", "a.rs"], true);
    keys(&mut editor, "ret");
    assert!(editor.picker().is_none());
    assert_eq!(
        editor.take_requests(),
        [Request::Open {
            path: PathBuf::from("/w/b.rs")
        }]
    );
    let b = open(&mut editor, "/w/b.rs", "b\n");
    listed(&mut editor, &["b.rs", "a.rs"], true);
    keys(&mut editor, "down ret");
    assert_eq!(editor.focused_view().document(), a);
    assert_eq!(editor.take_requests(), []);
    assert!(editor.document(b).is_err());
}

#[test]
fn ret_without_a_row_does_nothing() {
    let mut editor = editor();
    listed(&mut editor, &[], true);
    keys(&mut editor, "ret");
    assert!(editor.picker().is_some());
    assert_eq!(editor.take_requests(), []);
}

#[test]
fn esc_and_ctrl_c_close_and_later_answers_are_dropped() {
    for close in ["esc", "C-c"] {
        let mut editor = editor();
        let picker = listed(&mut editor, &["a"], false);
        type_text(&mut editor, "a");
        let asked = rankings(&mut editor);
        keys(&mut editor, close);
        assert!(editor.picker().is_none(), "{close}");
        assert!(!editor.picker_items(picker, vec!["b".to_owned()], true));
        assert!(!editor.picker_error(picker, "gone"));
        for (picker, generation, _, ranked) in asked {
            assert!(!editor.picker_ranked(picker, generation, ranked));
        }
        assert!(editor.message().is_none());
        assert_eq!(editor.mode(), Mode::Normal);
    }
}

#[test]
fn the_query_takes_line_editing_and_input_method_text() {
    let mut editor = editor();
    listed(&mut editor, &[], true);
    type_text(&mut editor, "ab cd");
    keys(&mut editor, "C-w left backspace");
    assert!(
        editor
            .insert_text("\u{e9}", Instant::now())
            .unwrap_or_else(|err| panic!("{err}"))
    );
    assert!(
        !editor
            .insert_text("\n", Instant::now())
            .unwrap_or_else(|err| panic!("{err}"))
    );
    let query = editor.picker().map(|p| (p.query().to_owned(), p.cursor()));
    assert_eq!(query, Some(("a\u{e9} ".to_owned(), 2)));
    keys(&mut editor, "C-a del C-e C-u");
    assert_eq!(editor.picker().map(glyph_editor::Picker::query), Some(""));
}

#[test]
fn keymap_bindings_do_not_run_while_open() {
    let mut editor = editor();
    let doc = open(&mut editor, "/w/a.rs", "abc\n");
    listed(&mut editor, &["x"], true);
    type_text(&mut editor, "dx%:");
    keys(&mut editor, "space b");
    assert_eq!(
        editor
            .picker()
            .map(|p| (p.kind().clone(), p.query().to_owned())),
        Some((
            PickerKind::Files {
                root: PathBuf::from(ROOT)
            },
            "dx%: b".to_owned()
        ))
    );
    assert!(editor.prompt().is_none());
    assert_eq!(
        editor.document(doc).map(|d| d.text().to_string()).ok(),
        Some("abc\n".to_owned())
    );
}

#[test]
fn space_b_lists_the_most_recently_shown_first() {
    let mut editor = editor();
    let scratch = editor.open_document(Rope::from_str(""), None);
    let a = open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, "i x esc");
    open(&mut editor, "/w/src/b.rs", "b\n");
    keys(&mut editor, "i x esc");
    open(&mut editor, "/elsewhere/c.rs", "c\n");
    keys(&mut editor, "space b");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(
        rows(&editor),
        ["/elsewhere/c.rs", "src/b.rs [+]", "a.rs [+]", "[scratch]"]
    );
    keys(&mut editor, "down down ret");
    assert_eq!(editor.focused_view().document(), a);
    keys(&mut editor, "space b");
    assert_eq!(rows(&editor), ["a.rs [+]", "src/b.rs [+]", "[scratch]"]);
    keys(&mut editor, "esc");
    keys(&mut editor, "space b");
    keys(&mut editor, "up");
    editor
        .close_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "ret");
    assert_eq!(editor.message(), Some("buffer closed"));
    assert!(editor.picker().is_none());
    assert_eq!(editor.focused_view().document(), a);
}

#[test]
fn a_listing_error_is_reported_and_stops_the_walk() {
    let mut editor = editor();
    let picker = listed(&mut editor, &["a"], false);
    assert!(editor.picker_error(picker, "permission denied"));
    assert_eq!(
        editor.message(),
        Some("cannot list files: permission denied")
    );
    let p = editor.picker().unwrap_or_else(|| panic!("closed"));
    assert!(!p.walking());
    assert_eq!(p.items().len(), 1);
}

#[test]
fn pickers_do_not_open_in_insert_mode() {
    let mut editor = editor();
    editor.set_mode(Mode::Insert);
    editor
        .run("file_picker", glyph_editor::Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .run(
            "buffer_picker",
            glyph_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.picker().is_none());
    assert!(
        !editor
            .take_requests()
            .iter()
            .any(|request| matches!(request, Request::ListFiles { .. }))
    );
}

#[test]
fn pickers_open_in_select_mode_and_replace_a_prompt() {
    let mut editor = editor();
    keys(&mut editor, "v space b");
    assert_eq!(editor.mode(), Mode::Select);
    assert!(editor.picker().is_some());
    keys(&mut editor, "esc :");
    assert!(editor.prompt().is_some());
    editor
        .run(
            "buffer_picker",
            glyph_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.prompt().is_none());
    assert!(editor.picker().is_some());
    keys(&mut editor, "esc");
    editor
        .run(
            "command_mode",
            glyph_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.picker().is_none());
}

#[test]
fn the_recovery_offer_waits_for_the_picker() {
    let mut editor = editor();
    keys(&mut editor, "space b");
    editor.offer_recovery(&["a.rs".to_owned()]);
    assert!(editor.prompt().is_none());
    keys(&mut editor, "esc");
    assert!(editor.prompt().is_some());
}
