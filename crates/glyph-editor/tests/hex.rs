use std::path::{Path, PathBuf};
use std::time::Instant;

use glyph_config::Experiments;
use glyph_core::{Rope, Selection};
use glyph_editor::{
    Editor, EditorError, Encoding, FileText, Invocation, Mode, Place, ReadOnly, Request, hex,
};

fn dump(bytes: &[u8]) -> FileText {
    FileText {
        text: hex::dump(bytes),
        encoding: Encoding::Utf8,
        read_only: Some(ReadOnly::Hex),
    }
}

fn text(text: &str) -> FileText {
    FileText::new(Rope::from_str(text))
}

fn editor(on: bool) -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let mut experiments = Experiments::default();
    assert!(experiments.set(hex::EXPERIMENT, on));
    editor.set_experiments(experiments);
    editor.take_requests();
    editor
}

fn toggle(editor: &mut Editor) -> Result<(), EditorError> {
    editor.run("exp_hex_toggle", Invocation::new(Instant::now()))
}

fn rereads(editor: &mut Editor) -> Vec<Request> {
    editor
        .take_requests()
        .into_iter()
        .filter(|request| matches!(request, Request::Reread { .. }))
        .collect()
}

fn asks_for_language(requests: &[Request]) -> bool {
    requests.iter().any(|request| {
        matches!(
            request,
            Request::LanguageServer { .. } | Request::GitRepo { .. } | Request::Parse { .. }
        )
    })
}

#[test]
fn a_dump_has_no_language_server_or_git() {
    let mut editor = editor(true);
    let doc = editor.open_file(
        PathBuf::from("/w/a.rs"),
        dump(b"fn a() {}\n"),
        Place::Focused,
    );
    assert!(!asks_for_language(&editor.take_requests()));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(document.language(), None);
    assert!(document.syntax().is_none());
    assert!(!document.has_language_server());
}

#[test]
fn a_dump_refuses_edits_and_saves() {
    let mut editor = editor(true);
    editor.open_file(PathBuf::from("/w/a.bin"), dump(b"\0\x01"), Place::Focused);
    let refused = Err(EditorError::ReadOnly(ReadOnly::Hex));
    for command in ["delete_selection", "open_below", "write", "format"] {
        let result = editor.run(command, Invocation::new(Instant::now()));
        if command == "format" {
            assert!(result.is_ok() || result == refused, "{command}");
        } else {
            assert_eq!(result, refused, "{command}");
        }
    }
    editor.set_mode(Mode::Insert);
    assert_eq!(
        editor.insert_text("x", Instant::now()),
        Err(EditorError::ReadOnly(ReadOnly::Hex))
    );
    assert_eq!(editor.focused_document().text(), &hex::dump(b"\0\x01"));
}

#[test]
fn the_toggle_asks_to_read_the_file_again() {
    let mut editor = editor(true);
    let doc = editor.open_file(PathBuf::from("/w/a.txt"), text("abc\n"), Place::Focused);
    assert_eq!(toggle(&mut editor), Ok(()));
    assert_eq!(
        rereads(&mut editor),
        [Request::Reread {
            document: doc,
            version: 0,
            path: PathBuf::from("/w/a.txt"),
            hex: true,
        }]
    );
    let bin = editor.open_file(PathBuf::from("/w/a.bin"), dump(b"\0"), Place::Focused);
    assert_eq!(toggle(&mut editor), Ok(()));
    assert_eq!(
        rereads(&mut editor),
        [Request::Reread {
            document: bin,
            version: 0,
            path: PathBuf::from("/w/a.bin"),
            hex: false,
        }]
    );
}

#[test]
fn the_toggle_refuses_a_scratch_and_a_modified_document() {
    let mut editor = editor(true);
    assert_eq!(toggle(&mut editor), Ok(()));
    assert_eq!(editor.message(), Some("no file name"));
    assert_eq!(rereads(&mut editor), []);
    editor.open_file(PathBuf::from("/w/a.txt"), text("abc\n"), Place::Focused);
    editor.set_mode(Mode::Insert);
    assert_eq!(editor.insert_text("x", Instant::now()), Ok(true));
    editor.set_mode(Mode::Normal);
    assert_eq!(toggle(&mut editor), Ok(()));
    assert_eq!(editor.message(), Some("save or undo the changes first"));
    assert_eq!(rereads(&mut editor), []);
}

#[test]
fn the_toggle_is_off_without_the_experiment() {
    let mut editor = editor(false);
    editor.open_file(PathBuf::from("/w/a.txt"), text("abc\n"), Place::Focused);
    assert_eq!(
        toggle(&mut editor),
        Err(EditorError::ExperimentOff("hex".to_owned()))
    );
    assert_eq!(rereads(&mut editor), []);
}

#[test]
fn replace_file_swaps_text_and_dump_keeping_the_top_line() {
    let mut editor = editor(true);
    let lines = "line\n".repeat(100);
    let doc = editor.open_file(PathBuf::from("/w/a.rs"), text(&lines), Place::Focused);
    let view = editor.focused();
    assert_eq!(editor.set_view_size(view, 10, 0), Ok(()));
    assert_eq!(editor.scroll_view_to(view, 50), Ok(true));
    editor.take_requests();
    let bytes = vec![b'a'; 16 * 200];
    assert_eq!(editor.replace_file(doc, 0, dump(&bytes)), Ok(true));
    let requests = editor.take_requests();
    assert!(requests.contains(&Request::DidClose { document: doc }));
    assert!(!asks_for_language(&requests));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(document.text(), &hex::dump(&bytes));
    assert_eq!(document.read_only(), Some(ReadOnly::Hex));
    assert_eq!(document.version(), 1);
    assert!(!document.is_modified());
    assert_eq!(document.language(), None);
    let line_start = document.text().line_to_char(50);
    assert_eq!(editor.focused_view().top(), 50);
    assert_eq!(
        editor.focused_view().selection().primary().from(),
        line_start
    );
    assert_eq!(editor.replace_file(doc, 1, text("a\nb\n")), Ok(true));
    assert!(asks_for_language(&editor.take_requests()));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(document.text(), "a\nb\n");
    assert_eq!(document.read_only(), None);
    assert_eq!(document.language(), Some("rust"));
    let top = editor.focused_view().top();
    assert!(top <= 2, "{top}");
    let cursor = editor.focused_view().selection().primary().head;
    assert_eq!(document.text().char_to_line(cursor), top.min(2));
    assert_eq!(document.history().current(), glyph_core::Revision::ROOT);
}

#[test]
fn replace_file_skips_a_changed_or_modified_document() {
    let mut editor = editor(true);
    let doc = editor.open_file(PathBuf::from("/w/a.txt"), text("abc\n"), Place::Focused);
    assert_eq!(editor.replace_file(doc, 3, dump(b"x")), Ok(false));
    editor.set_mode(Mode::Insert);
    assert_eq!(editor.insert_text("x", Instant::now()), Ok(true));
    let version = editor.focused_document().version();
    assert_eq!(editor.replace_file(doc, version, dump(b"x")), Ok(false));
    assert_eq!(editor.focused_document().text(), "xabc\n");
    assert_eq!(
        editor.focused_document().path(),
        Some(Path::new("/w/a.txt"))
    );
}

#[test]
fn a_mark_on_the_text_stays_on_the_dump_clamped() {
    let mut editor = editor(true);
    let doc = editor.open_file(PathBuf::from("/w/a.txt"), text("a\nb\nc\n"), Place::Focused);
    let view = editor.focused();
    assert_eq!(editor.set_selection(view, Selection::point(4)), Ok(()));
    let mut invocation = Invocation::new(Instant::now());
    invocation.char = Some('m');
    assert_eq!(editor.run("set_mark", invocation), Ok(()));
    assert_eq!(editor.replace_file(doc, 0, dump(&[0; 64])), Ok(true));
    let mut invocation = Invocation::new(Instant::now());
    invocation.char = Some('m');
    assert_eq!(editor.run("goto_mark", invocation), Ok(()));
    assert_eq!(editor.focused_view().selection().primary().from(), 4);
    assert_eq!(editor.replace_file(doc, 1, text("a")), Ok(true));
    let mut invocation = Invocation::new(Instant::now());
    invocation.char = Some('m');
    assert_eq!(editor.run("goto_mark", invocation), Ok(()));
    assert_eq!(editor.focused_view().selection().primary().from(), 0);
}
