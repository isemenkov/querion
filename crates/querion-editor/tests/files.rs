use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::common::{case, parse, run, setup, state, taken};
use querion_config::{Key, KeyCode, Modifiers};
use querion_core::grapheme::is_grapheme_boundary;
use querion_core::{ChangeSet, Edit, Revision, Rope, Selection};
use querion_editor::{
    DocumentId, Editor, EditorError, Encoding, FileText, Invocation, KeyPress, Mode, Place,
    ReadOnly, Request,
};

const N: Mode = Mode::Normal;
const I: Mode = Mode::Insert;
const STEP: Duration = Duration::from_millis(10);

fn file(text: &str) -> FileText {
    FileText::new(Rope::from_str(text))
}

fn read_only(text: &str, why: ReadOnly) -> FileText {
    FileText {
        read_only: Some(why),
        ..file(text)
    }
}

fn opened(marked: &str, contents: FileText, mode: Mode) -> (Editor, DocumentId) {
    let (text, selection) = parse(marked);
    assert_eq!(contents.text, text.as_str());
    let mut editor = Editor::with_builtin_commands();
    let doc = editor.open_file(PathBuf::from("/tmp/a.txt"), contents, Place::Focused);
    let view = editor.focused();
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_mode(mode);
    (editor, doc)
}

fn try_run(editor: &mut Editor, command: &str) -> Result<(), EditorError> {
    editor.run(command, Invocation::new(Instant::now()))
}

fn modified(editor: &Editor) -> bool {
    editor.focused_document().is_modified()
}

fn revision(editor: &Editor) -> Revision {
    editor.focused_document().history().current()
}

fn version(editor: &Editor) -> u64 {
    editor.focused_document().version()
}

fn replace(len: usize, from: usize, to: usize, text: &str) -> ChangeSet {
    ChangeSet::from_edits(len, [Edit::replace(from, to, text)])
        .unwrap_or_else(|err| panic!("{err}"))
}

#[test]
fn open_file_replaces_an_unmodified_scratch_in_the_focused_view() {
    let mut editor = Editor::with_builtin_commands();
    let view = editor.focused();
    let scratch = editor.focused_view().document();
    let doc = editor.open_file(PathBuf::from("/tmp/a.txt"), file("ab"), Place::Focused);
    assert_eq!(editor.focused(), view);
    assert_eq!(editor.focused_view().document(), doc);
    assert_eq!(editor.focused_view().selection(), &Selection::single(0, 1));
    assert!(editor.document(scratch).is_err());
    assert_eq!(editor.documents().count(), 1);
    assert_eq!(
        editor.focused_document().path(),
        Some(PathBuf::from("/tmp/a.txt").as_path())
    );
}

#[test]
fn open_file_keeps_a_modified_scratch() {
    let mut editor = setup(I, "#[|]#");
    let scratch = editor.focused_view().document();
    assert!(
        editor
            .insert_text("x", Instant::now())
            .unwrap_or_else(|err| panic!("{err}"))
    );
    let doc = editor.open_file(PathBuf::from("/tmp/a.txt"), file(""), Place::Focused);
    assert_eq!(editor.focused_view().document(), doc);
    assert!(editor.document(scratch).is_ok());
}

#[test]
fn read_only_refuses_edits_and_keeps_text_and_version() {
    for why in [ReadOnly::InvalidUtf8, ReadOnly::Binary, ReadOnly::Hex] {
        let (mut editor, _) = opened("#[a|]#b\n", read_only("ab\n", why), N);
        let refused = Err(EditorError::ReadOnly(why));
        let refused_bool: Result<bool, _> = Err(EditorError::ReadOnly(why));
        for command in ["delete_selection", "open_below", "undo", "redo", "write"] {
            assert_eq!(try_run(&mut editor, command), refused, "{command}");
            assert_eq!(editor.mode(), N, "{command}");
        }
        editor.set_mode(I);
        for command in [
            "insert_newline",
            "insert_tab",
            "delete_char_backward",
            "delete_char_forward",
        ] {
            assert_eq!(try_run(&mut editor, command), refused, "{command}");
        }
        assert_eq!(editor.insert_text("x", Instant::now()), refused_bool);
        let view = editor.focused();
        assert_eq!(editor.undo(view), refused_bool);
        assert_eq!(editor.redo(view), refused_bool);
        assert_eq!(editor.focused_document().text(), "ab\n");
        assert_eq!(version(&editor), 0);
        assert_eq!(taken(&mut editor), Vec::new());
    }
}

#[test]
fn read_only_allows_motions_and_mode_changes() {
    let (mut editor, _) = opened("#[a|]#b\n", read_only("ab\n", ReadOnly::Binary), N);
    run(&mut editor, "move_char_right", 1, Instant::now());
    assert_eq!(state(&editor), "a#[b|]#\n");
    run(&mut editor, "insert_mode", 1, Instant::now());
    assert_eq!(editor.mode(), I);
    run(&mut editor, "normal_mode", 1, Instant::now());
    assert_eq!(editor.mode(), N);
}

#[test]
fn modified_follows_the_saved_revision() {
    let (mut editor, doc) = opened("#[|]#", file(""), I);
    let now = Instant::now();
    assert!(!modified(&editor));
    assert_eq!(editor.insert_text("a", now), Ok(true));
    assert!(modified(&editor));
    run(&mut editor, "normal_mode", 1, now);
    run(&mut editor, "undo", 1, now);
    assert!(!modified(&editor));
    run(&mut editor, "redo", 1, now);
    let saved = revision(&editor);
    assert_eq!(editor.mark_saved(doc, saved), Ok(()));
    assert!(!modified(&editor));
    editor.set_mode(I);
    assert_eq!(editor.insert_text("b", now + STEP * 200), Ok(true));
    assert!(modified(&editor));
    run(&mut editor, "normal_mode", 1, now);
    run(&mut editor, "undo", 1, now);
    assert_eq!(revision(&editor), saved);
    assert!(!modified(&editor));
    run(&mut editor, "undo", 1, now);
    editor.set_mode(I);
    assert_eq!(editor.insert_text("c", now + STEP * 400), Ok(true));
    assert!(modified(&editor), "another branch");
    assert_eq!(editor.mark_unsaved(doc), Ok(()));
    assert!(modified(&editor));
}

#[test]
fn a_save_of_an_older_revision_reads_modified_after_later_edits() {
    let (mut editor, doc) = opened("#[|]#", file(""), I);
    let now = Instant::now();
    assert_eq!(editor.insert_text("a", now), Ok(true));
    run(&mut editor, "write", 1, now);
    let Some(Request::Save { revision, .. }) = taken(&mut editor).pop() else {
        panic!("no save request");
    };
    assert_eq!(editor.insert_text("b", now + STEP), Ok(true));
    assert_eq!(editor.mark_saved(doc, revision), Ok(()));
    assert!(
        modified(&editor),
        "typing after write starts a new revision"
    );
    run(&mut editor, "normal_mode", 1, now);
    run(&mut editor, "undo", 1, now);
    assert_eq!(editor.focused_document().text(), "a");
    assert!(!modified(&editor));
}

#[test]
fn newline_commands_insert_the_line_ending() {
    let crlf = |marked: &str| {
        let (text, _) = parse(marked);
        opened(marked, file(&text), I).0
    };
    let mut editor = crlf("a\r\n#[|]#b");
    run(&mut editor, "insert_newline", 1, Instant::now());
    assert_eq!(state(&editor), "a\r\n\r\n#[|]#b");
    let mut editor = crlf("a#[|]#b\r\n#(|)#c");
    run(&mut editor, "insert_newline", 1, Instant::now());
    assert_eq!(state(&editor), "a\r\n#[|]#b\r\n\r\n#(|)#c");
    let mut editor = crlf("a\r\n#[|]#b");
    editor.set_mode(N);
    run(&mut editor, "open_below", 1, Instant::now());
    assert_eq!(state(&editor), "a\r\nb\r\n#[|]#");
    case(I, "a\n#[|]#b", "insert_newline", "a\n\n#[|]#b");
    case(N, "#[a|]#\nb", "open_below", "a\n#[|]#\nb");
}

#[test]
fn write_requests_a_save_of_the_focused_document() {
    let (mut editor, doc) = opened("#[|]#", file(""), I);
    let now = Instant::now();
    assert_eq!(editor.insert_text("ab", now), Ok(true));
    run(&mut editor, "write", 1, now);
    assert_eq!(
        taken(&mut editor),
        [Request::Save {
            document: doc,
            version: 1,
            revision: Revision::new(1),
            path: PathBuf::from("/tmp/a.txt"),
            text: Rope::from_str("ab"),
            force: false,
            rename: false,
        }]
    );
    assert_eq!(editor.mode(), I);
}

#[test]
fn write_without_a_path_is_an_error() {
    let mut editor = setup(N, "#[a|]#");
    assert_eq!(try_run(&mut editor, "write"), Err(EditorError::NoPath));
    assert_eq!(taken(&mut editor), Vec::new());
}

#[test]
fn reload_keeps_cursors_outside_the_change() {
    let text = "one\ntwo\nthree\n";
    let (mut editor, doc) = opened("#[o|]#ne\ntwo\nthr#(e|)#e\n", file(text), N);
    let changes = replace(14, 4, 7, "2");
    let new = file("one\n2\nthree\n");
    assert_eq!(editor.reload(doc, 0, &changes, &new), Ok(true));
    assert_eq!(state(&editor), "#[o|]#ne\n2\nthr#(e|)#e\n");
    assert_eq!(version(&editor), 1);
    assert!(!modified(&editor));
    run(&mut editor, "undo", 1, Instant::now());
    assert_eq!(editor.focused_document().text(), text);
    assert!(modified(&editor));
}

#[test]
fn reload_settles_a_cursor_inside_the_change() {
    let (mut editor, doc) = opened("ab#[c|]#d", file("abcd"), N);
    let changes = replace(4, 2, 3, "\u{301}");
    assert_eq!(
        editor.reload(doc, 0, &changes, &file("ab\u{301}d")),
        Ok(true)
    );
    let text = editor.focused_document().text().slice(..);
    let range = editor.focused_view().selection().primary();
    assert!(range.from() < range.to(), "{range:?}");
    assert!(is_grapheme_boundary(text, range.from()), "{range:?}");
    assert!(is_grapheme_boundary(text, range.to()), "{range:?}");

    let (mut editor, doc) = opened("ab#[|]#cd", file("abcd"), I);
    assert_eq!(
        editor.reload(doc, 0, &changes, &file("ab\u{301}d")),
        Ok(true)
    );
    assert_eq!(state(&editor), "ab\u{301}#[|]#d");
}

#[test]
fn reload_maps_other_views() {
    let (mut editor, doc) = opened("#[a|]#bcd", file("abcd"), N);
    let other = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.set_selection(other, Selection::single(3, 4)), Ok(()));
    let changes = replace(4, 0, 1, "xy");
    assert_eq!(editor.reload(doc, 0, &changes, &file("xybcd")), Ok(true));
    assert_eq!(
        editor.view(other).map(|v| v.selection().clone()),
        Ok(Selection::single(4, 5))
    );
}

#[test]
fn reload_of_a_stale_version_is_refused() {
    let (mut editor, doc) = opened("#[|]#", file(""), I);
    assert_eq!(editor.insert_text("a", Instant::now()), Ok(true));
    let changes = replace(0, 0, 0, "b");
    assert_eq!(editor.reload(doc, 0, &changes, &file("b")), Ok(false));
    assert_eq!(editor.focused_document().text(), "a");
}

#[test]
fn reload_can_make_a_document_read_only_and_back() {
    let (mut editor, doc) = opened("#[a|]#", file("a"), N);
    let changes = replace(1, 0, 1, "\u{fffd}");
    let bad = FileText {
        encoding: Encoding::Utf8Bom,
        ..read_only("\u{fffd}", ReadOnly::InvalidUtf8)
    };
    assert_eq!(editor.reload(doc, 0, &changes, &bad), Ok(true));
    let document = editor.focused_document();
    assert_eq!(document.read_only(), Some(ReadOnly::InvalidUtf8));
    assert_eq!(document.encoding(), Encoding::Utf8Bom);
    let changes = replace(1, 0, 1, "b\r\n");
    assert_eq!(editor.reload(doc, 1, &changes, &file("b\r\n")), Ok(true));
    let document = editor.focused_document();
    assert_eq!(document.read_only(), None);
    assert_eq!(document.text(), "b\r\n");
    assert_eq!(document.line_ending().name(), "CRLF");
}

#[test]
fn reload_with_no_change_keeps_the_version() {
    let (mut editor, doc) = opened("#[a|]#", file("a"), N);
    assert_eq!(
        editor.reload(doc, 0, &ChangeSet::identity(1), &file("a")),
        Ok(true)
    );
    assert_eq!(version(&editor), 0);
    assert!(!modified(&editor));
}

#[test]
fn a_message_lasts_until_the_next_key() {
    let mut editor = setup(N, "#[a|]#");
    assert_eq!(editor.message(), None);
    editor.set_message("saved");
    assert_eq!(editor.message(), Some("saved"));
    let press = KeyPress::new(Key::new(KeyCode::Char('l'), Modifiers::NONE));
    assert_eq!(editor.key(&press, Instant::now()), Ok(()));
    assert_eq!(editor.message(), None);
}
