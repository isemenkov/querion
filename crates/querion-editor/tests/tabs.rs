use std::path::PathBuf;
use std::time::Instant;

use crate::common::{keys, try_keys};
use querion_config::keymap::{self, KeymapFile};
use querion_core::{Rope, Selection};
use querion_editor::{
    Axis, DocumentId, Editor, EditorError, FileText, Invocation, Keymap, Place, Where,
    cursor_position,
};

const TEXT: &str = "zero\none\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";

/// The built-in keymap and the start-up scratch in the only view.
fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor
}

fn open(editor: &mut Editor, path: &str) -> DocumentId {
    let document = editor.open_file(
        PathBuf::from(path),
        FileText::new(Rope::from_str(TEXT)),
        Place::Focused,
    );
    let view = editor.focused();
    editor
        .set_view_size(view, 4, 80)
        .unwrap_or_else(|err| panic!("{err}"));
    document
}

/// `a`, `b` and `c` opened in that order, `c` shown.
fn three() -> (Editor, [DocumentId; 3]) {
    let mut editor = editor();
    let a = open(&mut editor, "/t/a.txt");
    let b = open(&mut editor, "/t/b.txt");
    let c = open(&mut editor, "/t/c.txt");
    (editor, [a, b, c])
}

fn shown(editor: &Editor) -> DocumentId {
    editor.focused_view().document()
}

fn line(editor: &Editor) -> usize {
    let text = editor.focused_document().text().slice(..);
    text.char_to_line(cursor_position(
        text,
        editor.focused_view().selection().primary(),
    ))
}

fn go(editor: &mut Editor, line: usize) {
    let at = editor.focused_document().text().line_to_char(line);
    let view = editor.focused();
    editor
        .set_selection(view, Selection::single(at, at + 1))
        .unwrap_or_else(|err| panic!("{err}"));
}

fn typed(editor: &mut Editor, line: &str) -> Result<(), EditorError> {
    editor.run_typed(line, Instant::now())
}

#[test]
fn opening_a_file_keeps_the_one_it_replaces_and_drops_the_empty_scratch() {
    let mut editor = editor();
    let scratch = shown(&editor);
    let a = open(&mut editor, "/t/a.txt");
    assert!(editor.document(scratch).is_err());
    let b = open(&mut editor, "/t/b.txt");
    assert_eq!(shown(&editor), b);
    assert_eq!(editor.tabs(), [a, b]);
}

#[test]
fn tabs_leave_out_only_an_unmodified_scratch_no_view_shows() {
    let mut editor = editor();
    let scratch = shown(&editor);
    let other = editor.open_document(Rope::from_str("x"), None);
    assert_eq!(editor.tabs(), [scratch]);
    keys(&mut editor, "i y esc");
    let typed_in = editor.open_document(Rope::new(), None);
    editor
        .show_document(typed_in)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.tabs(), [scratch, typed_in]);
    editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .show_document(other)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.tabs(), [scratch, other, typed_in]);
    let saved = editor.open_document(Rope::new(), Some(PathBuf::from("/t/s.txt")));
    assert_eq!(editor.tabs(), [scratch, other, typed_in, saved]);
}

#[test]
fn g_n_and_g_p_step_through_the_tabs_and_wrap() {
    let (mut editor, [a, b, c]) = three();
    keys(&mut editor, "g n");
    assert_eq!(shown(&editor), a);
    keys(&mut editor, "g n");
    assert_eq!(shown(&editor), b);
    keys(&mut editor, "g p g p");
    assert_eq!(shown(&editor), c);
    keys(&mut editor, "2 g n");
    assert_eq!(shown(&editor), b);
    keys(&mut editor, "4 g p");
    assert_eq!(shown(&editor), a);
    keys(&mut editor, "3 g n");
    assert_eq!(shown(&editor), a);
    assert_eq!(editor.tabs(), [a, b, c]);
}

#[test]
fn typed_commands_step_through_the_tabs() {
    let (mut editor, [a, b, c]) = three();
    typed(&mut editor, "bn").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(shown(&editor), a);
    typed(&mut editor, "buffer-next").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(shown(&editor), b);
    typed(&mut editor, "bp").unwrap_or_else(|err| panic!("{err}"));
    typed(&mut editor, "buffer-previous").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(shown(&editor), c);
    assert_eq!(
        typed(&mut editor, "bn x"),
        Err(EditorError::NoArgument("bn".to_owned()))
    );
}

#[test]
fn one_tab_does_not_move() {
    let mut editor = editor();
    let a = open(&mut editor, "/t/a.txt");
    go(&mut editor, 3);
    keys(&mut editor, "g n g p");
    assert_eq!(shown(&editor), a);
    assert_eq!(line(&editor), 3);
    assert_eq!(editor.focused_view().jumps().entries(), []);
}

#[test]
fn a_tab_comes_back_where_it_was_left_and_the_step_is_a_jump() {
    let (mut editor, [a, _, c]) = three();
    go(&mut editor, 7);
    keys(&mut editor, "g n");
    assert_eq!(shown(&editor), a);
    assert_eq!(line(&editor), 0);
    go(&mut editor, 2);
    keys(&mut editor, "g p");
    assert_eq!(shown(&editor), c);
    assert_eq!(line(&editor), 7);
    assert!(editor.focused_view().top() > 0);
    keys(&mut editor, "C-o");
    assert_eq!((shown(&editor), line(&editor)), (a, 2));
}

#[test]
fn the_place_left_follows_edits_from_another_view() {
    let mut editor = editor();
    let a = open(&mut editor, "/t/a.txt");
    go(&mut editor, 5);
    keys(&mut editor, "C-w v C-w w");
    open(&mut editor, "/t/b.txt");
    keys(&mut editor, "C-w w g g i");
    editor
        .insert_text("new\n", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "esc C-w w");
    editor
        .show_document(a)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(line(&editor), 6);
}

#[test]
fn a_tab_comes_back_at_its_scroll_position() {
    let (mut editor, [a, _, c]) = three();
    editor
        .show_document(a)
        .unwrap_or_else(|err| panic!("{err}"));
    for name in ["move_line_down"; 9].into_iter().chain(["move_line_up"; 3]) {
        editor
            .run(name, Invocation::new(Instant::now()))
            .unwrap_or_else(|err| panic!("{err}"));
    }
    let top = editor.focused_view().top();
    assert!(top > 0);
    editor
        .show_document(c)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .show_document(a)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!((line(&editor), editor.focused_view().top()), (6, top));
}

#[test]
fn the_close_command_closes_the_shown_document() {
    let (mut editor, [a, b, c]) = three();
    editor
        .run("buffer_close", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.document(c).is_err());
    assert_eq!(editor.tabs(), [a, b]);
}

#[test]
fn buffer_close_shows_the_most_recently_shown_other_tab() {
    let (mut editor, [a, b, c]) = three();
    editor
        .show_document(a)
        .unwrap_or_else(|err| panic!("{err}"));
    go(&mut editor, 4);
    editor
        .show_document(c)
        .unwrap_or_else(|err| panic!("{err}"));
    typed(&mut editor, "bc").unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.document(c).is_err());
    assert_eq!((shown(&editor), line(&editor)), (a, 4));
    assert_eq!(editor.tabs(), [a, b]);
    typed(&mut editor, "buffer-close").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.tabs(), [b]);
    typed(&mut editor, "bc").unwrap_or_else(|err| panic!("{err}"));
    let scratch = shown(&editor);
    assert_eq!(editor.tabs(), [scratch]);
    assert_eq!(editor.focused_document().path(), None);
    assert!(
        editor
            .focused_view()
            .jumps()
            .entries()
            .iter()
            .all(|spot| matches!(spot.at(), Where::Closed { .. }))
    );
}

#[test]
fn buffer_close_replaces_the_document_in_every_view() {
    let mut editor = editor();
    let a = open(&mut editor, "/t/a.txt");
    let b = open(&mut editor, "/t/b.txt");
    keys(&mut editor, "C-w v");
    let views: Vec<_> = editor.views().map(|(id, _)| id).collect();
    typed(&mut editor, "bc").unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.document(b).is_err());
    for view in views {
        let shows = editor.view(view).map(querion_editor::View::document);
        assert_eq!(shows, Ok(a));
    }
}

#[test]
fn buffer_close_refuses_a_modified_document_without_a_bang() {
    let mut editor = editor();
    let a = open(&mut editor, "/t/a.txt");
    let b = open(&mut editor, "/t/b.txt");
    keys(&mut editor, "i x esc");
    assert_eq!(typed(&mut editor, "bc"), Err(EditorError::Unsaved));
    assert_eq!(
        EditorError::Unsaved.to_string(),
        "the document has unsaved changes, add ! to close it"
    );
    assert_eq!(editor.tabs(), [a, b]);
    typed(&mut editor, "bc!").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.tabs(), [a]);
    assert_eq!(try_keys(&mut editor, "g n"), Ok(()));
    assert_eq!(shown(&editor), a);
}

#[test]
fn marks_on_lists_the_document_marks_by_line() {
    let mut editor = editor();
    let a = open(&mut editor, "/t/a.txt");
    go(&mut editor, 2);
    keys(&mut editor, "M b M Z");
    go(&mut editor, 2);
    keys(&mut editor, "M a");
    go(&mut editor, 6);
    keys(&mut editor, "M C");
    go(&mut editor, 9);
    keys(&mut editor, "M d");
    let b = open(&mut editor, "/t/b.txt");
    go(&mut editor, 3);
    keys(&mut editor, "M e");
    assert_eq!(editor.marks_on(a, 0..10), [(2, 'a'), (6, 'C'), (9, 'd')]);
    assert_eq!(editor.marks_on(a, 3..9), [(6, 'C')]);
    assert_eq!(editor.marks_on(b, 0..10), [(3, 'e')]);
    assert_eq!(editor.marks_on(b, 0..3), []);
}

#[test]
fn the_language_follows_the_path() {
    let mut editor = editor();
    let a = open(&mut editor, "/t/a.txt");
    let language = |editor: &Editor| {
        editor
            .document(a)
            .map(|doc| doc.language().map(str::to_owned))
    };
    assert_eq!(language(&editor), Ok(None));
    editor
        .set_path(a, PathBuf::from("/t/a.sql"))
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(language(&editor), Ok(Some("sql".to_owned())));
    editor
        .set_path(a, PathBuf::from("/t/a.toml"))
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(language(&editor), Ok(Some("toml".to_owned())));
    editor
        .set_path(a, PathBuf::from("/t/a"))
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(language(&editor), Ok(None));
}
