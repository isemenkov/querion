use std::path::PathBuf;
use std::time::Instant;

use crate::common::{keys, try_keys};
use glyph_config::keymap::{self, KeymapFile};
use glyph_core::{ChangeSet, Edit, Range, Rope, Selection, Transaction};
use glyph_editor::{
    Diagnostic, DocumentId, Editor, EditorError, Encoding, FileText, Keymap, Mode, Place, Request,
    Severity, Where, cursor_position,
};

const TEXT: &str = "zero\none x\ntwo\nthree x x x\nfour\nfive\nsix x\nseven (y)\neight\nnine\n";

fn file(text: &str) -> FileText {
    FileText::new(Rope::from_str(text))
}

fn open(editor: &mut Editor, path: &str, text: &str) -> DocumentId {
    editor.open_file(PathBuf::from(path), file(text), Place::Focused)
}

/// Closes a document no view shows, as `buffer_close` would have.
fn close(editor: &mut Editor, document: DocumentId) {
    editor
        .close_document(document)
        .unwrap_or_else(|err| panic!("{err}"));
}

/// `/t/a.txt` holding `TEXT` in the only view, nothing in its jump list.
fn editor() -> (Editor, DocumentId) {
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_directories(PathBuf::from("/t"), PathBuf::from("/t"));
    let doc = open(&mut editor, "/t/a.txt", TEXT);
    let view = editor.focused();
    editor
        .set_view_size(view, 4, 80)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
    assert_eq!(jumps(&editor), Vec::<usize>::new());
    (editor, doc)
}

/// The cursor on the first character of `line`.
fn go(editor: &mut Editor, line: usize) {
    let at = editor.focused_document().text().line_to_char(line);
    let view = editor.focused();
    editor
        .set_selection(view, Selection::single(at, at + 1))
        .unwrap_or_else(|err| panic!("{err}"));
}

fn line(editor: &Editor) -> usize {
    let text = editor.focused_document().text().slice(..);
    text.char_to_line(cursor_position(
        text,
        editor.focused_view().selection().primary(),
    ))
}

/// The line of each entry of the focused view's jump list, oldest first;
/// a closed document's as it closed.
fn jumps(editor: &Editor) -> Vec<usize> {
    editor
        .focused_view()
        .jumps()
        .entries()
        .iter()
        .map(|spot| match spot.at() {
            Where::Open(id) => {
                let text = editor
                    .document(*id)
                    .unwrap_or_else(|err| panic!("{err}"))
                    .text()
                    .slice(..);
                text.char_to_line(cursor_position(text, spot.selection().primary()))
            }
            Where::Closed { line, .. } => *line,
        })
        .collect()
}

fn position(editor: &Editor) -> usize {
    editor.focused_view().jumps().position()
}

fn open_requests(editor: &mut Editor) -> Vec<PathBuf> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Open { path, .. } => Some(path),
            _ => None,
        })
        .collect()
}

#[test]
fn g_g_then_c_o_goes_back_and_c_i_forward() {
    let (mut editor, _) = editor();
    go(&mut editor, 5);
    keys(&mut editor, "g g");
    assert_eq!((line(&editor), jumps(&editor)), (0, vec![5]));
    keys(&mut editor, "C-o");
    assert_eq!((line(&editor), jumps(&editor)), (5, vec![5, 0]));
    assert_eq!(position(&editor), 0);
    keys(&mut editor, "C-i");
    assert_eq!((line(&editor), position(&editor)), (0, 1));
    keys(&mut editor, "C-i");
    assert_eq!(line(&editor), 0);
    keys(&mut editor, "C-o");
    assert_eq!(line(&editor), 5);
    keys(&mut editor, "tab");
    assert_eq!(line(&editor), 0);
}

type Case = (&'static str, fn(&mut Editor));

#[test]
fn far_moves_push_once() {
    let mut cases: Vec<Case> = vec![
        ("3 G", |e| keys(e, "3 G")),
        ("G", |e| keys(e, "G")),
        ("g e", |e| keys(e, "g e")),
        (":goto", |e| {
            e.run_typed("goto 3", Instant::now())
                .unwrap_or_else(|err| panic!("{err}"));
        }),
        ("/ ret", |e| keys(e, "/ x ret")),
        ("? ret", |e| keys(e, "? x ret")),
        ("n", |e| {
            keys(e, "/ x ret");
            go(e, 4);
            keys(e, "n");
        }),
        ("N", |e| {
            keys(e, "/ x ret");
            go(e, 4);
            keys(e, "N");
        }),
    ];
    cases.push(("] d", |e| {
        let doc = e.focused_view().document();
        let at = e.focused_document().text().line_to_char(8);
        let item = Diagnostic {
            start: at,
            end: at + 1,
            severity: Severity::Error,
            message: "bad".into(),
            source: None,
            code: None,
        };
        e.set_diagnostics(doc, vec![item])
            .unwrap_or_else(|err| panic!("{err}"));
        go(e, 4);
        keys(e, "] d");
    }));
    for (name, run) in cases {
        let (mut editor, _) = editor();
        go(&mut editor, 4);
        run(&mut editor);
        let pushed = jumps(&editor);
        assert_eq!(pushed.last(), Some(&4), "{name}: {pushed:?}");
        assert_ne!(line(&editor), 4, "{name}");
        let before = pushed.len();
        keys(&mut editor, "C-o");
        assert_eq!(line(&editor), 4, "{name}");
        assert_eq!(jumps(&editor).len(), before + 1, "{name}");
    }
}

#[test]
fn near_moves_and_failed_searches_push_nothing() {
    let (mut editor, _) = editor();
    go(&mut editor, 7);
    keys(&mut editor, "w f ( m m * j k / x esc");
    assert_eq!(jumps(&editor), Vec::<usize>::new());
    keys(&mut editor, "/ q q ret");
    assert_eq!(editor.message(), Some("no match for qq"));
    keys(&mut editor, "n N");
    assert_eq!(jumps(&editor), Vec::<usize>::new());
    keys(&mut editor, "C-o");
    assert_eq!(jumps(&editor), Vec::<usize>::new());
}

#[test]
fn hits_along_one_line_leave_one_entry() {
    let (mut editor, _) = editor();
    keys(&mut editor, "/ x ret n n n");
    assert_eq!(line(&editor), 3);
    assert_eq!(jumps(&editor), [0, 1, 3]);
}

#[test]
fn counts_go_further_back_and_clamp_to_the_oldest() {
    let (mut editor, _) = editor();
    for target in ["2 G", "4 G", "6 G", "8 G"] {
        keys(&mut editor, target);
    }
    assert_eq!(jumps(&editor), [0, 1, 3, 5]);
    keys(&mut editor, "2 C-o");
    assert_eq!(line(&editor), 3);
    keys(&mut editor, "9 C-o");
    assert_eq!(line(&editor), 0);
    keys(&mut editor, "9 C-i");
    assert_eq!(line(&editor), 7);
}

#[test]
fn a_jump_after_going_back_drops_the_forward_entries() {
    let (mut editor, _) = editor();
    for target in ["2 G", "4 G", "6 G"] {
        keys(&mut editor, target);
    }
    keys(&mut editor, "2 C-o");
    assert_eq!(line(&editor), 1);
    keys(&mut editor, "g e");
    assert_eq!(jumps(&editor), [0, 1]);
    keys(&mut editor, "C-i");
    assert_eq!(line(&editor), 9);
}

#[test]
fn every_range_comes_back() {
    let (mut editor, _) = editor();
    let several = Selection::new(vec![Range::new(5, 8), Range::new(14, 11)], 1)
        .unwrap_or_else(|err| panic!("{err}"));
    let view = editor.focused();
    editor
        .set_selection(view, several.clone())
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "g e C-o");
    assert_eq!(editor.focused_view().selection(), &several);
}

#[test]
fn select_mode_stays_with_its_ranges() {
    let (mut editor, _) = editor();
    go(&mut editor, 2);
    keys(&mut editor, "v l l");
    let before = editor.focused_view().selection().clone();
    keys(&mut editor, "g e");
    assert_eq!(jumps(&editor), [2]);
    keys(&mut editor, "C-o");
    assert_eq!(editor.mode(), Mode::Select);
    assert_eq!(editor.focused_view().selection(), &before);
}

#[test]
fn entries_follow_edits_undo_reload_and_restore() {
    let (mut editor, doc) = editor();
    go(&mut editor, 5);
    keys(&mut editor, "g g i");
    assert!(
        editor
            .insert_text("new\n", Instant::now())
            .unwrap_or_else(|err| panic!("{err}"))
    );
    keys(&mut editor, "esc");
    assert_eq!(jumps(&editor), [6]);
    keys(&mut editor, "u");
    assert_eq!(jumps(&editor), [5]);
    let version = editor
        .document(doc)
        .unwrap_or_else(|err| panic!("{err}"))
        .version();
    let len = TEXT.chars().count();
    let insert = ChangeSet::from_edits(len, [Edit::insert(0, "a\nb\n")])
        .unwrap_or_else(|err| panic!("{err}"));
    let new = format!("a\nb\n{TEXT}");
    assert_eq!(editor.reload(doc, version, &insert, &file(&new)), Ok(true));
    assert_eq!(jumps(&editor), [7]);
    let delete =
        ChangeSet::from_edits(len + 4, [Edit::delete(0, 2)]).unwrap_or_else(|err| panic!("{err}"));
    let restored = editor.restore(
        Some(PathBuf::from("/t/a.txt")),
        file(&new),
        &delete,
        Encoding::Utf8,
    );
    assert_eq!(restored, Ok(doc));
    assert_eq!(jumps(&editor), [6]);
    keys(&mut editor, "C-o");
    assert_eq!(line(&editor), 6);
    assert_eq!(
        editor.focused_document().text().line(6).to_string(),
        "five\n"
    );
}

#[test]
fn an_edit_over_an_entry_collapses_it() {
    let (mut editor, _) = editor();
    go(&mut editor, 5);
    keys(&mut editor, "g g");
    let text = editor.focused_document().text().clone();
    let (from, to) = (text.line_to_char(4), text.line_to_char(7));
    let changes = ChangeSet::from_edits(text.len_chars(), [Edit::delete(from, to)])
        .unwrap_or_else(|err| panic!("{err}"));
    let view = editor.focused();
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let entry = &editor.focused_view().jumps().entries()[0];
    assert!(entry.selection().primary().is_empty());
    keys(&mut editor, "C-o");
    assert_eq!(
        editor.focused_view().selection(),
        &Selection::single(from, from + 1)
    );
}

#[test]
fn another_open_document_is_shown_again() {
    let (mut editor, a) = editor();
    keys(&mut editor, "i x esc");
    go(&mut editor, 5);
    let b = editor.open_document(Rope::from_str("b\n"), Some(PathBuf::from("/t/b.txt")));
    keys(&mut editor, "space b");
    let rows: Vec<String> = editor
        .picker()
        .map(|picker| {
            (0..picker.len())
                .filter_map(|n| picker.row(n))
                .map(|(item, _)| item.label.clone())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(rows, ["a.txt [+]", "b.txt"]);
    keys(&mut editor, "down ret");
    assert_eq!(editor.focused_view().document(), b);
    assert_eq!(jumps(&editor), [5]);
    keys(&mut editor, "C-o");
    assert_eq!(editor.focused_view().document(), a);
    assert_eq!(line(&editor), 5);
    assert_eq!(editor.take_requests(), []);
    assert!(editor.document(b).is_ok());
    keys(&mut editor, "C-i");
    assert_eq!(editor.focused_view().document(), b);
    assert_eq!(editor.take_requests(), []);
}

#[test]
fn showing_another_document_at_the_same_selection_pushes_a_jump() {
    let (mut editor, a) = editor();
    let b = open(&mut editor, "/t/b.txt", TEXT);
    let before = jumps(&editor).len();
    let on_b = editor.focused_view().selection().clone();
    editor
        .run_typed("open /t/a.txt", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.focused_view().document(), a);
    assert_eq!(editor.focused_view().selection(), &on_b);
    assert_eq!(jumps(&editor).len(), before + 1);
    keys(&mut editor, "C-o");
    assert_eq!(editor.focused_view().document(), b);
}

#[test]
fn a_closed_document_is_opened_again_and_its_selection_lands() {
    let (mut editor, a) = editor();
    go(&mut editor, 5);
    editor
        .run_typed("open /t/b.txt", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(open_requests(&mut editor), [PathBuf::from("/t/b.txt")]);
    let b = open(&mut editor, "/t/b.txt", "b\nbb\n");
    assert!(editor.document(a).is_ok());
    close(&mut editor, a);
    assert_eq!(editor.document_at(&PathBuf::from("/t/a.txt")), None);
    let entries = editor.focused_view().jumps().entries();
    assert!(
        matches!(entries[0].at(), Where::Closed { path, line: 5, column: 0 }
        if path == &PathBuf::from("/t/a.txt"))
    );
    keys(&mut editor, "C-o");
    assert_eq!(open_requests(&mut editor), [PathBuf::from("/t/a.txt")]);
    let a = open(&mut editor, "/t/a.txt", TEXT);
    assert_eq!(editor.focused_view().document(), a);
    assert_eq!(line(&editor), 5);
    assert_eq!(jumps(&editor), [5, 0]);
    keys(&mut editor, "C-i");
    assert_eq!(editor.focused_view().document(), b);
    assert_eq!(open_requests(&mut editor), Vec::<PathBuf>::new());
}

#[test]
fn a_shorter_file_clamps_the_landing() {
    let (mut editor, a) = editor();
    go(&mut editor, 5);
    open(&mut editor, "/t/b.txt", "b\n");
    close(&mut editor, a);
    keys(&mut editor, "C-o");
    open(&mut editor, "/t/a.txt", "zero\none");
    assert_eq!(state(&editor), "zero\non#[e|]#");
}

#[test]
fn an_answer_for_another_path_or_view_does_not_land() {
    let (mut editor, a) = editor();
    go(&mut editor, 5);
    open(&mut editor, "/t/b.txt", "b\n");
    close(&mut editor, a);
    keys(&mut editor, "C-o");
    open(&mut editor, "/t/c.txt", TEXT);
    assert_eq!(line(&editor), 0);
    open(&mut editor, "/t/a.txt", TEXT);
    assert_eq!(line(&editor), 0);
    let (mut editor, _) = editor_on_b();
    keys(&mut editor, "C-o");
    keys(&mut editor, "C-w v");
    open(&mut editor, "/t/a.txt", TEXT);
    assert_eq!(line(&editor), 0);
}

/// `editor` after `/t/b.txt` replaced `a.txt` at line 5.
fn editor_on_b() -> (Editor, DocumentId) {
    let (mut editor, a) = editor();
    go(&mut editor, 5);
    let b = open(&mut editor, "/t/b.txt", "b\n");
    close(&mut editor, a);
    (editor, b)
}

#[test]
fn entries_on_a_scratch_go_with_it() {
    let (mut editor, a) = editor();
    keys(&mut editor, "i x esc");
    let scratch = editor.open_document(Rope::from_str(TEXT), None);
    keys(&mut editor, "g e");
    editor
        .show_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    go(&mut editor, 5);
    keys(&mut editor, "g g g e");
    assert_eq!(jumps(&editor).len(), 4);
    keys(&mut editor, "C-o");
    assert_eq!(position(&editor), 3);
    editor
        .show_document(a)
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.document(scratch).is_err());
    assert_eq!(jumps(&editor), [0, 9]);
    assert_eq!(position(&editor), 2);
}

#[test]
fn a_split_copies_the_list_and_then_goes_its_own_way() {
    let (mut editor, _) = editor();
    go(&mut editor, 5);
    keys(&mut editor, "g g C-w v");
    let first = editor
        .views()
        .find(|(id, _)| *id != editor.focused())
        .map_or_else(|| panic!("no other view"), |(id, _)| id);
    assert_eq!(jumps(&editor), [5]);
    keys(&mut editor, "g e");
    assert_eq!(jumps(&editor), [5, 0]);
    editor.focus(first).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(jumps(&editor), [5]);
}

#[test]
fn save_selection_adds_the_present_place() {
    let (mut editor, _) = editor();
    go(&mut editor, 3);
    editor
        .run_typed("save_selection", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    go(&mut editor, 7);
    keys(&mut editor, "C-o");
    assert_eq!(line(&editor), 3);
}

fn state(editor: &Editor) -> String {
    crate::common::state(editor)
}

#[test]
fn a_mark_is_kept_and_gone_back_to() {
    let (mut editor, _) = editor();
    go(&mut editor, 5);
    keys(&mut editor, "M");
    assert_eq!(editor.pending().to_string(), "M");
    keys(&mut editor, "a");
    assert!(editor.pending().is_empty());
    go(&mut editor, 2);
    keys(&mut editor, "M A g e '");
    assert_eq!(editor.pending().to_string(), "'");
    keys(&mut editor, "a");
    assert_eq!(line(&editor), 5);
    keys(&mut editor, "' A");
    assert_eq!(line(&editor), 2);
    keys(&mut editor, "C-o");
    assert_eq!(line(&editor), 5);
    keys(&mut editor, "C-o");
    assert_eq!(line(&editor), 9);
    go(&mut editor, 8);
    keys(&mut editor, "M a g g ' a");
    assert_eq!(line(&editor), 8);
}

#[test]
fn mark_names_are_letters_and_unset_ones_are_errors() {
    let (mut editor, _) = editor();
    go(&mut editor, 5);
    assert_eq!(
        try_keys(&mut editor, "M 1"),
        Err(EditorError::NotAMarkName('1'))
    );
    assert_eq!(
        try_keys(&mut editor, "' 1"),
        Err(EditorError::NotAMarkName('1'))
    );
    assert_eq!(try_keys(&mut editor, "' b"), Err(EditorError::NoMark('b')));
    assert_eq!(line(&editor), 5);
    assert_eq!(jumps(&editor), Vec::<usize>::new());
    keys(&mut editor, "M esc");
    assert!(editor.pending().is_empty());
    keys(&mut editor, "a");
    assert_eq!(editor.mode(), Mode::Insert);
}

#[test]
fn a_mark_follows_edits_from_another_view() {
    let (mut editor, _) = editor();
    go(&mut editor, 5);
    keys(&mut editor, "M a C-w v g g i");
    editor
        .insert_text("new\n", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "esc C-w w ' a");
    assert_eq!(line(&editor), 6);
}

#[test]
fn a_mark_in_a_closed_file_opens_it() {
    let (mut editor, a) = editor();
    go(&mut editor, 5);
    keys(&mut editor, "M a");
    let b = open(&mut editor, "/t/b.txt", "b\n");
    close(&mut editor, a);
    keys(&mut editor, "' a");
    assert_eq!(open_requests(&mut editor), [PathBuf::from("/t/a.txt")]);
    open(&mut editor, "/t/a.txt", TEXT);
    assert_eq!(line(&editor), 5);
    keys(&mut editor, "C-o");
    assert_eq!(editor.focused_view().document(), b);
    assert_eq!(open_requests(&mut editor), Vec::<PathBuf>::new());
}

#[test]
fn the_command_line_waits_for_the_letter() {
    let (mut editor, _) = editor();
    go(&mut editor, 5);
    editor
        .run_typed("set_mark", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "q g g");
    editor
        .run_typed("goto_mark", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "q");
    assert_eq!(line(&editor), 5);
}
