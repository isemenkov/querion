use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::common::{file_editor, keys, state, try_keys};
use querion_config::Languages;
use querion_core::position::{Encoding, LineCol};
use querion_core::{Edit, Revision, Rope, Transaction};
use querion_editor::{
    Diagnostic, DocumentId, Editor, EditorError, Mode, Place, Request, Severity, TextChange,
};

const N: Mode = Mode::Normal;

/// The language server requests, the others dropped.
fn lsp_requests(editor: &mut Editor) -> Vec<Request> {
    editor
        .take_requests()
        .into_iter()
        .filter(|request| {
            matches!(
                request,
                Request::LanguageServer { .. }
                    | Request::DidChange { .. }
                    | Request::DidSave { .. }
                    | Request::DidClose { .. }
                    | Request::RestartLanguageServer { .. }
            )
        })
        .collect()
}

fn change(start: (usize, usize), end: (usize, usize), text: &str) -> TextChange {
    TextChange {
        start: LineCol::new(start.0, start.1),
        end: LineCol::new(end.0, end.1),
        text: text.to_owned(),
    }
}

fn diagnostic(start: usize, end: usize, severity: Severity, message: &str) -> Diagnostic {
    Diagnostic {
        start,
        end,
        severity,
        message: message.to_owned(),
        source: None,
        code: None,
        docs: None,
        server: 0,
    }
}

/// The id of a document no longer open.
fn closed(editor: &mut Editor) -> DocumentId {
    let id = editor.open_document(Rope::new(), None);
    editor.close_document(id).unwrap_or_else(|e| panic!("{e}"));
    id
}

fn focused(editor: &Editor) -> DocumentId {
    editor.focused_view().document()
}

fn edit(editor: &mut Editor, edits: Vec<Edit>) {
    let len = editor.focused_document().text().len_chars();
    let changes = querion_core::ChangeSet::from_edits(len, edits).unwrap_or_else(|e| panic!("{e}"));
    let view = editor.focused();
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn a_document_of_a_language_with_a_server_asks_for_it_once() {
    let mut editor = Editor::new();
    let doc = editor.open_document(
        Rope::from_str("fn a() {}\n"),
        Some(PathBuf::from("/w/a.rs")),
    );
    let requests = lsp_requests(&mut editor);
    let [
        Request::LanguageServer {
            document,
            path,
            language,
        },
    ] = requests.as_slice()
    else {
        panic!("{requests:?}");
    };
    assert_eq!((*document, path.as_path()), (doc, Path::new("/w/a.rs")));
    assert_eq!(language.name, "rust");
    assert!(
        editor
            .document(doc)
            .is_ok_and(querion_editor::Document::has_language_server)
    );
    editor.set_languages(Languages::builtin());
    assert_eq!(lsp_requests(&mut editor), []);
    let json = editor.open_document(Rope::from_str("{}"), Some(PathBuf::from("/w/a.json")));
    let scratch = editor.open_document(Rope::new(), None);
    assert_eq!(lsp_requests(&mut editor), []);
    for id in [json, scratch] {
        assert!(editor.document(id).is_ok_and(|d| !d.has_language_server()));
    }
}

#[test]
fn edits_become_changes_once_synced() {
    let mut editor = file_editor(N, "#[f|]#n a() {}\nb é\n", "/w/a.rs");
    let doc = focused(&editor);
    edit(&mut editor, vec![Edit::insert(0, "x")]);
    assert_eq!(lsp_requests(&mut editor), []);
    editor
        .sync(doc, Encoding::Utf16)
        .unwrap_or_else(|e| panic!("{e}"));
    edit(
        &mut editor,
        vec![Edit::replace(1, 3, "N"), Edit::insert(14, "😀")],
    );
    edit(&mut editor, vec![Edit::delete(0, 1)]);
    let requests = lsp_requests(&mut editor);
    let [
        Request::DidChange {
            document,
            version,
            changes,
            text,
        },
    ] = requests.as_slice()
    else {
        panic!("{requests:?}");
    };
    assert_eq!(*document, doc);
    assert_eq!(*version, 3);
    assert_eq!(text.to_string(), "N a() {}\nb é😀\n");
    assert_eq!(
        changes,
        &[
            change((1, 3), (1, 3), "😀"),
            change((0, 1), (0, 3), "N"),
            change((0, 0), (0, 1), ""),
        ]
    );
    assert_eq!(lsp_requests(&mut editor), []);
}

#[test]
fn undo_and_redo_send_changes_too() {
    let mut editor = file_editor(N, "#[a|]#bc\n", "/w/a.rs");
    let doc = focused(&editor);
    editor
        .sync(doc, Encoding::Utf8)
        .unwrap_or_else(|e| panic!("{e}"));
    edit(&mut editor, vec![Edit::insert(1, "XY")]);
    lsp_requests(&mut editor);
    keys(&mut editor, "u");
    let undone = lsp_requests(&mut editor);
    assert!(
        matches!(undone.as_slice(), [Request::DidChange { changes, .. }] if changes == &[change((0, 1), (0, 3), "")]),
        "{undone:?}"
    );
    keys(&mut editor, "U");
    let redone = lsp_requests(&mut editor);
    assert!(
        matches!(redone.as_slice(), [Request::DidChange { changes, .. }] if changes == &[change((0, 1), (0, 1), "XY")]),
        "{redone:?}"
    );
}

#[test]
fn unsync_drops_pending_changes() {
    let mut editor = file_editor(N, "#[a|]#\n", "/w/a.rs");
    let doc = focused(&editor);
    editor
        .sync(doc, Encoding::Utf16)
        .unwrap_or_else(|e| panic!("{e}"));
    edit(&mut editor, vec![Edit::insert(0, "x")]);
    editor.unsync(doc);
    edit(&mut editor, vec![Edit::insert(0, "y")]);
    assert_eq!(lsp_requests(&mut editor), []);
    let gone = closed(&mut editor);
    editor.unsync(gone);
}

#[test]
fn a_save_sends_pending_changes_then_did_save() {
    let mut editor = file_editor(N, "#[a|]#\n", "/w/a.rs");
    let doc = focused(&editor);
    editor
        .sync(doc, Encoding::Utf16)
        .unwrap_or_else(|e| panic!("{e}"));
    edit(&mut editor, vec![Edit::insert(0, "x")]);
    editor
        .mark_saved(doc, Revision::ROOT)
        .unwrap_or_else(|e| panic!("{e}"));
    let requests = lsp_requests(&mut editor);
    assert!(
        matches!(requests.as_slice(), [Request::DidChange { .. }, Request::DidSave { document }] if *document == doc),
        "{requests:?}"
    );
    let mut plain = file_editor(N, "#[a|]#\n", "/w/a.txt");
    let doc = focused(&plain);
    plain
        .mark_saved(doc, Revision::ROOT)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(lsp_requests(&mut plain), []);
}

#[test]
fn a_new_path_closes_and_asks_again() {
    let mut editor = file_editor(N, "#[a|]#\n", "/w/a.rs");
    let doc = focused(&editor);
    editor
        .sync(doc, Encoding::Utf16)
        .unwrap_or_else(|e| panic!("{e}"));
    editor
        .set_diagnostics(doc, vec![diagnostic(0, 1, Severity::Error, "e")])
        .unwrap_or_else(|e| panic!("{e}"));
    editor
        .set_path(doc, PathBuf::from("/w/b.rs"))
        .unwrap_or_else(|e| panic!("{e}"));
    let requests = lsp_requests(&mut editor);
    assert!(
        matches!(
            requests.as_slice(),
            [Request::DidClose { document }, Request::LanguageServer { path, .. }]
                if *document == doc && path == Path::new("/w/b.rs")
        ),
        "{requests:?}"
    );
    let document = editor.document(doc).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(document.diagnostics(), []);
    edit(&mut editor, vec![Edit::insert(0, "x")]);
    assert_eq!(lsp_requests(&mut editor), []);
    editor
        .set_path(doc, PathBuf::from("/w/b.txt"))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        lsp_requests(&mut editor),
        [Request::DidClose { document: doc }]
    );
    assert!(editor.document(doc).is_ok_and(|d| !d.has_language_server()));
}

#[test]
fn closing_tells_the_server() {
    let mut editor = file_editor(N, "#[a|]#\n", "/w/a.rs");
    let doc = focused(&editor);
    lsp_requests(&mut editor);
    let other = editor.open_document(Rope::new(), None);
    editor.open_view(other).unwrap_or_else(|e| panic!("{e}"));
    editor.close_document(doc).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        lsp_requests(&mut editor),
        [Request::DidClose { document: doc }]
    );
}

#[test]
fn a_document_replaced_in_its_view_stays_open_until_closed() {
    let mut editor = file_editor(N, "#[a|]#\n", "/w/a.rs");
    let doc = focused(&editor);
    lsp_requests(&mut editor);
    let other = editor.open_file(
        PathBuf::from("/w/b.txt"),
        querion_editor::FileText::new(Rope::new()),
        Place::Focused,
    );
    assert_eq!(lsp_requests(&mut editor), []);
    editor
        .show_document(doc)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .run_typed("bc", std::time::Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(focused(&editor), other);
    assert_eq!(
        lsp_requests(&mut editor),
        [Request::DidClose { document: doc }]
    );
}

#[test]
fn languages_without_the_server_close_it() {
    let mut editor = file_editor(N, "#[a|]#\n", "/w/a.rs");
    let doc = focused(&editor);
    lsp_requests(&mut editor);
    let user = Languages::parse(
        "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\n",
        Path::new("languages.toml"),
        &["rust"],
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    editor.set_languages(Languages::builtin().merged(&user));
    assert_eq!(
        lsp_requests(&mut editor),
        [Request::DidClose { document: doc }]
    );
}

#[test]
fn diagnostics_follow_edits_and_are_cut_to_the_text() {
    let mut editor = file_editor(N, "#[a|]#bc def\n", "/w/a.rs");
    let doc = focused(&editor);
    editor
        .set_diagnostics(
            doc,
            vec![
                diagnostic(4, 7, Severity::Warning, "w"),
                diagnostic(0, 2, Severity::Error, "e"),
                diagnostic(20, 30, Severity::Hint, "h"),
            ],
        )
        .unwrap_or_else(|e| panic!("{e}"));
    edit(&mut editor, vec![Edit::insert(3, "XX")]);
    let document = editor.document(doc).unwrap_or_else(|e| panic!("{e}"));
    let ranges: Vec<(usize, usize)> = document
        .diagnostics()
        .iter()
        .map(|d| (d.start, d.end))
        .collect();
    assert_eq!(ranges, [(0, 2), (6, 9), (10, 10)]);
    let gone = closed(&mut editor);
    assert_eq!(
        editor.set_diagnostics(gone, Vec::new()),
        Err(EditorError::UnknownDocument(gone))
    );
}

#[test]
fn the_most_severe_diagnostic_under_the_cursor() {
    let mut editor = file_editor(N, "a#[b|]#cd\n", "/w/a.rs");
    let doc = focused(&editor);
    assert_eq!(editor.diagnostic_at_cursor(), None);
    editor
        .set_diagnostics(
            doc,
            vec![
                diagnostic(0, 3, Severity::Warning, "w"),
                diagnostic(1, 2, Severity::Error, "e"),
                diagnostic(2, 3, Severity::Error, "later"),
            ],
        )
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        editor.diagnostic_at_cursor().map(|d| d.message.as_str()),
        Some("e")
    );
    keys(&mut editor, "l l");
    assert_eq!(editor.diagnostic_at_cursor(), None);
}

#[test]
fn goto_diagnostic_selects_and_wraps() {
    let mut editor = file_editor(N, "#[a|]#bc\ndef\nghi\n", "/w/a.rs");
    let doc = focused(&editor);
    assert_eq!(try_keys(&mut editor, "] d"), Ok(()));
    assert_eq!(editor.message(), Some("no diagnostics"));
    editor
        .set_diagnostics(
            doc,
            vec![
                diagnostic(1, 3, Severity::Error, "e"),
                diagnostic(5, 5, Severity::Warning, "w"),
                diagnostic(9, 10, Severity::Hint, "h"),
            ],
        )
        .unwrap_or_else(|e| panic!("{e}"));
    keys(&mut editor, "] d");
    assert_eq!(state(&editor), "a#[bc|]#\ndef\nghi\n");
    keys(&mut editor, "] d");
    assert_eq!(state(&editor), "abc\nd#[e|]#f\nghi\n");
    keys(&mut editor, "] d");
    assert_eq!(state(&editor), "abc\ndef\ng#[h|]#i\n");
    keys(&mut editor, "] d");
    assert_eq!(state(&editor), "a#[bc|]#\ndef\nghi\n");
    keys(&mut editor, "[ d");
    assert_eq!(state(&editor), "abc\ndef\ng#[h|]#i\n");
    keys(&mut editor, "[ d");
    assert_eq!(state(&editor), "abc\nd#[e|]#f\nghi\n");
    keys(&mut editor, "] d");
    keys(&mut editor, "2 [ d");
    assert_eq!(state(&editor), "a#[bc|]#\ndef\nghi\n");
}

fn open_requests(editor: &mut Editor) -> Vec<String> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::OpenUrl { url } => Some(url),
            _ => None,
        })
        .collect()
}

#[test]
fn open_diagnostic_docs_opens_web_links_only() {
    let mut editor = file_editor(N, "a#[b|]#cd\nef\n", "/w/a.rs");
    let doc = focused(&editor);
    open_requests(&mut editor);
    keys(&mut editor, "space K");
    assert_eq!(editor.message(), Some("no diagnostic here"));
    assert_eq!(open_requests(&mut editor), Vec::<String>::new());
    let with = |start, end, severity, docs: Option<&str>| Diagnostic {
        docs: docs.map(str::to_owned),
        ..diagnostic(start, end, severity, "m")
    };
    editor
        .set_diagnostics(
            doc,
            vec![
                with(0, 1, Severity::Hint, Some("https://line")),
                with(1, 2, Severity::Error, Some("https://x.dev/E1")),
                with(1, 3, Severity::Warning, Some("file:///etc/passwd")),
                with(5, 6, Severity::Error, None),
            ],
        )
        .unwrap_or_else(|e| panic!("{e}"));
    keys(&mut editor, "space K");
    assert_eq!(editor.message(), Some("opening https://x.dev/E1"));
    assert_eq!(open_requests(&mut editor), ["https://x.dev/E1"]);
    keys(&mut editor, "l");
    keys(&mut editor, "space K");
    assert_eq!(editor.message(), Some("not a web link: file:///etc/passwd"));
    assert_eq!(open_requests(&mut editor), Vec::<String>::new());
    keys(&mut editor, "l");
    keys(&mut editor, "space K");
    assert_eq!(editor.message(), Some("opening https://line"));
    assert_eq!(open_requests(&mut editor), ["https://line"]);
    keys(&mut editor, "j");
    keys(&mut editor, "space K");
    assert_eq!(editor.message(), Some("this diagnostic has no docs link"));
    assert_eq!(open_requests(&mut editor), Vec::<String>::new());
}

#[test]
fn copy_diagnostic_copies_the_most_severe_under_the_cursor() {
    let mut editor = file_editor(N, "a#[b|]#cd\n", "/w/a.rs");
    let doc = focused(&editor);
    keys(&mut editor, "space D");
    assert_eq!(editor.message(), Some("no diagnostic here"));
    assert_eq!(editor.registers().get('+'), None);
    editor
        .set_diagnostics(
            doc,
            vec![
                diagnostic(0, 3, Severity::Warning, "unused"),
                Diagnostic {
                    source: Some("rustc".to_owned()),
                    code: Some("E0308".to_owned()),
                    ..diagnostic(1, 2, Severity::Error, "mismatched types\nexpected u32")
                },
            ],
        )
        .unwrap_or_else(|e| panic!("{e}"));
    let copied = |editor: &Editor| -> Vec<String> {
        editor
            .registers()
            .get('+')
            .unwrap_or_default()
            .iter()
            .map(ToString::to_string)
            .collect()
    };
    keys(&mut editor, "space D");
    assert_eq!(editor.message(), Some("copied diagnostic"));
    assert_eq!(
        copied(&editor),
        ["mismatched types\nexpected u32 (rustc E0308)"]
    );
    keys(&mut editor, "l");
    keys(&mut editor, "space D");
    assert_eq!(copied(&editor), ["unused"]);
}

#[test]
fn lsp_restart_needs_a_server() {
    let mut editor = file_editor(N, "#[a|]#\n", "/w/a.rs");
    let doc = focused(&editor);
    lsp_requests(&mut editor);
    editor
        .run_typed("lsp-restart", Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        lsp_requests(&mut editor),
        [Request::RestartLanguageServer { document: doc }]
    );
    let mut plain = file_editor(N, "#[a|]#\n", "/w/a.txt");
    assert_eq!(
        plain.run_typed("lsp-restart", Instant::now()),
        Err(EditorError::NoLanguageServer)
    );
}
