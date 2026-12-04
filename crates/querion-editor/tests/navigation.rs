use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use querion_config::{Key, KeyCode, KeymapFile, Languages, keymap};
use querion_core::position::{Encoding, LineCol};
use querion_core::{ChangeSet, Edit, Rope, Selection, Transaction};
use querion_editor::{
    ActionRow, Cell, CellStyle, Diagnostic, DocumentId, Editor, FORMAT_SAVE_WAIT, FileEdit,
    FileText, FormatSource, GotoKind, KeyPress, Keymap, Location, LspEdit, Mode, PickerKind, Place,
    Prepared, PromptKind, Request, ServerFeatures, Severity, Where, WorkspaceEdit,
};

fn features() -> ServerFeatures {
    ServerFeatures {
        definition: true,
        declaration: true,
        type_definition: true,
        implementation: true,
        references: true,
        rename: Some(true),
        code_action: true,
        formatting: true,
        range_formatting: true,
        ..ServerFeatures::default()
    }
}

const A: &str = "/w/a.rs";

/// An editor with the default keys and `languages`, showing `text` at
/// `/w/a.rs` with the cursor at `cursor`, synced in UTF-16 and served
/// with `features`.
fn served_with(
    text: &str,
    cursor: usize,
    features: Option<ServerFeatures>,
    languages: Option<Languages>,
) -> (Editor, DocumentId) {
    let mut editor = Editor::with_builtin_commands();
    let keys = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    editor.set_keymap(keys);
    editor.set_directories(PathBuf::from("/w"), PathBuf::from("/w"));
    if let Some(languages) = languages {
        editor.set_languages(languages);
    }
    let doc = editor.open_document(Rope::from_str(text), Some(PathBuf::from(A)));
    editor
        .show_document(doc)
        .unwrap_or_else(|err| panic!("{err}"));
    if let Some(features) = features {
        serve(&mut editor, doc, features);
    }
    editor
        .set_selection(editor.focused(), Selection::point(cursor))
        .unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
    (editor, doc)
}

fn served(text: &str, cursor: usize) -> (Editor, DocumentId) {
    served_with(text, cursor, Some(features()), None)
}

fn serve(editor: &mut Editor, doc: DocumentId, features: ServerFeatures) {
    editor
        .sync(doc, Encoding::Utf16)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_server_features(doc, features)
        .unwrap_or_else(|err| panic!("{err}"));
}

fn press(key: &str) -> KeyPress {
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

fn keys(editor: &mut Editor, keys: &str) {
    for key in keys.split(' ') {
        editor
            .key(&press(key), Instant::now())
            .unwrap_or_else(|err| panic!("{key}: {err}"));
    }
}

fn typed(editor: &mut Editor, text: &str) {
    for c in text.chars() {
        keys(editor, &c.to_string());
    }
}

fn text_of(editor: &Editor, doc: DocumentId) -> String {
    editor
        .document(doc)
        .map_or_default(|doc| doc.text().to_string())
}

fn primary(editor: &Editor) -> (usize, usize) {
    let range = editor.focused_view().selection().primary();
    (range.from(), range.to())
}

fn message(editor: &Editor) -> Option<&str> {
    editor.message()
}

/// The seq and kind of the one go-to request made since the last call.
fn goto_asked(editor: &mut Editor) -> (u64, GotoKind, LineCol) {
    let asked: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Goto {
                seq,
                kind,
                position,
                ..
            } => Some((seq, kind, position)),
            _ => None,
        })
        .collect();
    match asked.as_slice() {
        [one] => *one,
        _ => panic!("{asked:?}"),
    }
}

fn located(editor: &Editor, path: &str, start: usize, end: usize) -> Location {
    let doc = editor.document_at(Path::new(path));
    let text = doc
        .and_then(|id| editor.document(id).ok())
        .map_or_default(|doc| doc.text().clone());
    Location::in_text(PathBuf::from(path), doc, text.slice(..), start, end)
}

fn picker_labels(editor: &Editor) -> Vec<String> {
    let Some(picker) = editor.picker() else {
        return Vec::new();
    };
    (0..)
        .map_while(|n| picker.row(n).map(|(item, _)| item.label()))
        .collect()
}

const TEXT: &str = "fn alpha() {}\nfn beta() { alpha(); }\n";

#[test]
fn one_definition_in_the_document_jumps_there() {
    let (mut editor, _) = served(TEXT, 26);
    keys(&mut editor, "g d");
    let (seq, kind, position) = goto_asked(&mut editor);
    assert_eq!(
        (kind, position),
        (GotoKind::Definition, LineCol::new(1, 12))
    );
    let location = located(&editor, A, 3, 8);
    assert!(editor.goto_result(seq, Ok(vec![location]), Instant::now()));
    assert_eq!(primary(&editor).0, 3);
    let jumps = editor.focused_view().jumps().entries();
    assert_eq!(jumps.len(), 1);
    assert_eq!(jumps[0].selection().primary().head, 26);
    keys(&mut editor, "C-o");
    assert_eq!(primary(&editor), (26, 27));
}

#[test]
fn in_select_mode_the_definition_is_selected() {
    let (mut editor, _) = served(TEXT, 26);
    keys(&mut editor, "v g y");
    assert_eq!(editor.mode(), Mode::Select);
    let (seq, kind, _) = goto_asked(&mut editor);
    assert_eq!(kind, GotoKind::TypeDefinition);
    let location = located(&editor, A, 3, 8);
    editor.goto_result(seq, Ok(vec![location]), Instant::now());
    assert_eq!(primary(&editor), (3, 8));
}

#[test]
fn a_definition_in_another_open_document_shows_it() {
    let (mut editor, a) = served(TEXT, 26);
    let b = editor.open_document(
        Rope::from_str("pub fn gamma() {}\n"),
        Some(PathBuf::from("/w/b.rs")),
    );
    editor.take_requests();
    keys(&mut editor, "g i");
    let (seq, kind, _) = goto_asked(&mut editor);
    assert_eq!(kind, GotoKind::Implementation);
    let location = located(&editor, "/w/b.rs", 7, 12);
    editor.goto_result(seq, Ok(vec![location]), Instant::now());
    assert_eq!(editor.focused_view().document(), b);
    assert_eq!(primary(&editor).0, 7);
    keys(&mut editor, "C-o");
    assert_eq!(editor.focused_view().document(), a);
}

#[test]
fn a_definition_in_a_closed_file_opens_it_and_lands_there() {
    let (mut editor, _) = served(TEXT, 26);
    keys(&mut editor, "g D");
    let (seq, kind, _) = goto_asked(&mut editor);
    assert_eq!(kind, GotoKind::Declaration);
    let file = Rope::from_str("mod x;\npub fn alpha() {}\n");
    let location = Location::in_text(PathBuf::from("/w/c.rs"), None, file.slice(..), 14, 19);
    editor.goto_result(seq, Ok(vec![location]), Instant::now());
    let opens: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter(|request| matches!(request, Request::Open { .. }))
        .collect();
    assert_eq!(
        opens,
        [Request::Open {
            path: PathBuf::from("/w/c.rs"),
            place: Place::Focused
        }]
    );
    let c = editor.open_file(
        PathBuf::from("/w/c.rs"),
        FileText::new(file),
        Place::Focused,
    );
    assert_eq!(editor.focused_view().document(), c);
    assert_eq!(primary(&editor).0, 14);
}

#[test]
fn a_line_past_the_end_of_a_closed_file_lands_on_its_last_line() {
    let (mut editor, _) = served(TEXT, 26);
    keys(&mut editor, "g d");
    let (seq, _, _) = goto_asked(&mut editor);
    editor.goto_result(
        seq,
        Ok(vec![Location::line_only(PathBuf::from("/w/c.rs"), 41)]),
        Instant::now(),
    );
    editor.open_file(
        PathBuf::from("/w/c.rs"),
        FileText::new(Rope::from_str("a\nbb\ncc")),
        Place::Focused,
    );
    assert_eq!(primary(&editor).0, 5);
}

#[test]
fn several_definitions_open_a_picker() {
    let (mut editor, _) = served(TEXT, 26);
    keys(&mut editor, "g d");
    let (seq, _, _) = goto_asked(&mut editor);
    let far = Rope::from_str("x\n  pub fn alpha() {}  \n");
    let locations = vec![
        located(&editor, A, 3, 8),
        Location::in_text(PathBuf::from("/w/src/c.rs"), None, far.slice(..), 11, 16),
        Location::line_only(PathBuf::from("/w/big.rs"), 41),
    ];
    editor.goto_result(seq, Ok(locations), Instant::now());
    assert_eq!(
        picker_labels(&editor),
        [
            "a.rs:1:4  fn alpha() {}",
            "src/c.rs:2:10  pub fn alpha() {}",
            "big.rs:42"
        ]
    );
    keys(&mut editor, "down down ret");
    let opens: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter(|request| matches!(request, Request::Open { .. }))
        .collect();
    assert_eq!(opens.len(), 1);
    let big = Rope::from_str(&"line\n".repeat(50));
    let id = editor.open_file(
        PathBuf::from("/w/big.rs"),
        FileText::new(big.clone()),
        Place::Focused,
    );
    assert_eq!(editor.focused_view().document(), id);
    assert_eq!(primary(&editor).0, big.line_to_char(41));
}

#[test]
fn nothing_found_and_no_feature_are_said() {
    let (mut editor, _) = served(TEXT, 26);
    keys(&mut editor, "g d");
    let (seq, _, _) = goto_asked(&mut editor);
    editor.goto_result(seq, Ok(Vec::new()), Instant::now());
    assert_eq!(message(&editor), Some("no definition found"));
    keys(&mut editor, "g r");
    let (seq, kind, _) = goto_asked(&mut editor);
    assert_eq!(kind, GotoKind::References);
    editor.goto_result(seq, Ok(Vec::new()), Instant::now());
    assert_eq!(message(&editor), Some("no references found"));
    keys(&mut editor, "g y");
    let (seq, _, _) = goto_asked(&mut editor);
    editor.goto_result(
        seq,
        Err("rust-analyzer is still loading".into()),
        Instant::now(),
    );
    assert_eq!(message(&editor), Some("rust-analyzer is still loading"));
    let partial = ServerFeatures {
        declaration: false,
        ..features()
    };
    let (mut editor, _) = served_with(TEXT, 26, Some(partial), None);
    keys(&mut editor, "g D");
    assert_eq!(
        message(&editor),
        Some("the language server has no declaration")
    );
    let (mut editor, _) = served_with(TEXT, 26, None, None);
    keys(&mut editor, "g d");
    assert_eq!(message(&editor), Some("no language server for this file"));
    assert_eq!(editor.take_requests(), []);
}

#[test]
fn answers_after_the_user_moved_on_are_dropped() {
    let (mut editor, _) = served(TEXT, 26);
    keys(&mut editor, "g d");
    let (seq, _, _) = goto_asked(&mut editor);
    keys(&mut editor, "l");
    assert!(!editor.goto_result(seq, Ok(vec![located(&editor, A, 3, 8)]), Instant::now()));
    assert_eq!(primary(&editor).0, 27);
    keys(&mut editor, "g d");
    let (seq, _, _) = goto_asked(&mut editor);
    let len = editor.focused_document().text().len_chars();
    let view = editor.focused();
    editor
        .apply(
            view,
            &Transaction::new(
                ChangeSet::from_edits(len, [Edit::insert(0, "//\n")])
                    .unwrap_or_else(|e| panic!("{e}")),
            ),
            Instant::now(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
    editor.set_selection(view, Selection::point(29)).ok();
    assert!(!editor.goto_result(seq, Ok(vec![located(&editor, A, 3, 8)]), Instant::now()));
    keys(&mut editor, "g d");
    let (seq, _, _) = goto_asked(&mut editor);
    keys(&mut editor, "C-w v");
    assert!(!editor.goto_result(seq, Ok(vec![located(&editor, A, 3, 8)]), Instant::now()));
}

#[test]
fn a_newer_request_supersedes_the_older() {
    let (mut editor, _) = served(TEXT, 26);
    keys(&mut editor, "g d");
    let (first, _, _) = goto_asked(&mut editor);
    keys(&mut editor, "g r");
    let (second, _, _) = goto_asked(&mut editor);
    assert!(!editor.goto_result(first, Ok(vec![located(&editor, A, 3, 8)]), Instant::now()));
    assert!(editor.goto_result(second, Ok(vec![located(&editor, A, 3, 8)]), Instant::now()));
    assert_eq!(picker_labels(&editor), ["a.rs:1:4  fn alpha() {}"]);
}

fn lsp_edit(start: (usize, usize), end: (usize, usize), text: &str) -> LspEdit {
    LspEdit {
        start: LineCol::new(start.0, start.1),
        end: LineCol::new(end.0, end.1),
        text: text.to_owned(),
    }
}

fn file_edit(path: &str, edits: Vec<LspEdit>) -> FileEdit {
    FileEdit {
        path: PathBuf::from(path),
        edits,
    }
}

fn workspace(token: u64, files: Vec<FileEdit>) -> WorkspaceEdit {
    WorkspaceEdit {
        token: Some(token),
        encoding: Encoding::Utf16,
        files,
    }
}

fn done(editor: &mut Editor) -> Vec<(u64, Result<(), String>)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::EditDone { token, result } => Some((token, result)),
            _ => None,
        })
        .collect()
}

fn hidden_opens(requests: &[Request]) -> Vec<PathBuf> {
    requests
        .iter()
        .filter_map(|request| match request {
            Request::Open {
                path,
                place: Place::Hidden,
            } => Some(path.clone()),
            _ => None,
        })
        .collect()
}

/// `alpha` renamed to `omega` in a.rs (focused), b.rs (open in no view)
/// and c.rs (closed).
fn rename_everywhere() -> WorkspaceEdit {
    workspace(
        7,
        vec![
            file_edit(
                A,
                vec![
                    lsp_edit((0, 3), (0, 8), "omega"),
                    lsp_edit((1, 12), (1, 17), "omega"),
                ],
            ),
            file_edit("/w/b.rs", vec![lsp_edit((0, 4), (0, 9), "omega")]),
            file_edit("/w/c.rs", vec![lsp_edit((1, 0), (1, 5), "omega")]),
        ],
    )
}

#[test]
fn an_edit_opens_closed_files_in_the_background_and_applies_everywhere() {
    let (mut editor, a) = served(TEXT, 26);
    let b = editor.open_document(
        Rope::from_str("use alpha;\n"),
        Some(PathBuf::from("/w/b.rs")),
    );
    editor.take_requests();
    editor.apply_edit(rename_everywhere());
    let requests = editor.take_requests();
    assert_eq!(hidden_opens(&requests), [PathBuf::from("/w/c.rs")]);
    assert_eq!(text_of(&editor, a), TEXT);
    let c = editor.open_file(
        PathBuf::from("/w/c.rs"),
        FileText::new(Rope::from_str("//\nalpha();\n")),
        Place::Hidden,
    );
    assert_eq!(editor.focused_view().document(), a);
    assert_eq!(
        text_of(&editor, a),
        "fn omega() {}\nfn beta() { omega(); }\n"
    );
    assert_eq!(text_of(&editor, b), "use omega;\n");
    assert_eq!(text_of(&editor, c), "//\nomega();\n");
    assert_eq!(message(&editor), Some("changed 3 files, 3 unsaved"));
    assert_eq!(done(&mut editor), [(7, Ok(()))]);
    assert_eq!(primary(&editor).0, 31);
    assert!(editor.modified_documents().contains(&c));
    let view = editor.focused();
    assert_eq!(editor.undo(view), Ok(true));
    assert_eq!(text_of(&editor, a), TEXT);
    assert_eq!(text_of(&editor, b), "use omega;\n");
}

#[test]
fn an_edit_of_the_focused_document_alone_says_nothing() {
    let (mut editor, a) = served(TEXT, 0);
    editor.apply_edit(workspace(
        1,
        vec![file_edit(A, vec![lsp_edit((0, 0), (0, 0), "// x\n")])],
    ));
    assert_eq!(text_of(&editor, a), format!("// x\n{TEXT}"));
    assert_eq!(message(&editor), None);
    assert_eq!(done(&mut editor), [(1, Ok(()))]);
}

#[test]
fn edits_follow_the_server_encoding_and_keep_inserts_in_order() {
    let (mut editor, a) = served("é😀x\n", 0);
    editor.apply_edit(workspace(
        2,
        vec![file_edit(
            A,
            vec![
                lsp_edit((0, 3), (0, 4), "y"),
                lsp_edit((0, 0), (0, 0), "1"),
                lsp_edit((0, 0), (0, 0), "2"),
            ],
        )],
    ));
    assert_eq!(text_of(&editor, a), "12é😀y\n");
}

#[test]
fn a_bad_edit_refuses_everything_and_closes_what_it_opened() {
    let (mut editor, a) = served(TEXT, 26);
    editor.apply_edit(workspace(
        3,
        vec![
            file_edit("/w/c.rs", vec![lsp_edit((0, 0), (0, 0), "x")]),
            file_edit(
                A,
                vec![lsp_edit((0, 0), (0, 5), "a"), lsp_edit((0, 3), (0, 4), "b")],
            ),
        ],
    ));
    editor.take_requests();
    let c = editor.open_file(
        PathBuf::from("/w/c.rs"),
        FileText::new(Rope::from_str("c\n")),
        Place::Hidden,
    );
    assert_eq!(text_of(&editor, a), TEXT);
    assert_eq!(
        message(&editor),
        Some("the server sent overlapping edits for a.rs")
    );
    assert!(editor.document(c).is_err());
    assert_eq!(
        done(&mut editor),
        [(
            3,
            Err("the server sent overlapping edits for a.rs".to_owned())
        )]
    );
    editor.apply_edit(workspace(
        4,
        vec![
            file_edit(A, vec![lsp_edit((0, 0), (0, 0), "x")]),
            file_edit("/w/gone.rs", vec![lsp_edit((0, 0), (0, 0), "x")]),
        ],
    ));
    editor.take_requests();
    assert!(editor.hidden_open_failed(Path::new("/w/gone.rs"), "permission denied"));
    assert_eq!(text_of(&editor, a), TEXT);
    assert_eq!(
        message(&editor),
        Some("cannot open gone.rs: permission denied")
    );
    assert!(!editor.hidden_open_failed(Path::new("/w/gone.rs"), "again"));
    let read_only = FileText {
        read_only: Some(querion_editor::ReadOnly::Binary),
        ..FileText::new(Rope::from_str("bin\n"))
    };
    editor.apply_edit(workspace(
        5,
        vec![
            file_edit(A, vec![lsp_edit((0, 0), (0, 0), "x")]),
            file_edit("/w/bin.rs", vec![lsp_edit((0, 0), (0, 0), "x")]),
        ],
    ));
    let bin = editor.open_file(PathBuf::from("/w/bin.rs"), read_only, Place::Hidden);
    assert_eq!(text_of(&editor, a), TEXT);
    assert!(editor.document(bin).is_err());
    assert!(message(&editor).is_some_and(|m| m.starts_with("bin.rs is read-only")));
}

#[test]
fn one_edit_waits_at_a_time() {
    let (mut editor, a) = served(TEXT, 26);
    editor.apply_edit(rename_everywhere());
    editor.take_requests();
    editor.apply_edit(workspace(
        9,
        vec![file_edit(A, vec![lsp_edit((0, 0), (0, 0), "x")])],
    ));
    assert_eq!(message(&editor), Some("another edit is being applied"));
    assert_eq!(
        done(&mut editor),
        [(9, Err("another edit is being applied".to_owned()))]
    );
    assert_eq!(text_of(&editor, a), TEXT);
}

#[test]
fn other_views_marks_and_diagnostics_follow_an_edit() {
    let (mut editor, a) = served(TEXT, 26);
    keys(&mut editor, "M a");
    keys(&mut editor, "C-w v");
    let other = editor.focused();
    editor.set_selection(other, Selection::point(20)).ok();
    keys(&mut editor, "C-w w");
    editor
        .set_diagnostics(
            a,
            vec![Diagnostic {
                start: 26,
                end: 31,
                severity: Severity::Error,
                message: "m".to_owned(),
                source: None,
                code: None,
                docs: None,
                server: 0,
            }],
        )
        .ok();
    editor.apply_edit(workspace(
        1,
        vec![file_edit(A, vec![lsp_edit((0, 0), (0, 0), "////\n")])],
    ));
    let view = editor
        .view(other)
        .map(|view| view.selection().primary().head);
    assert_eq!(view, Ok(25));
    assert_eq!(editor.marks_on(a, 0..5), [(2, 'a')]);
    let diagnostics = editor.document(a).map(|doc| doc.diagnostics()[0].start);
    assert_eq!(diagnostics, Ok(31));
}

#[test]
fn rename_prepares_prompts_and_sends_the_name() {
    let (mut editor, a) = served(TEXT, 27);
    keys(&mut editor, "space r");
    let asked: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::PrepareRename { seq, position, .. } => Some((seq, position)),
            _ => None,
        })
        .collect();
    let [(seq, position)] = asked[..] else {
        panic!("{asked:?}");
    };
    assert_eq!(position, LineCol::new(1, 13));
    assert!(editor.prepare_rename_result(
        seq,
        Ok(Some(Prepared::Range {
            start: 26,
            end: 31,
            placeholder: None
        }))
    ));
    let prompt = editor
        .prompt()
        .map(|p| (p.kind().clone(), p.label().to_owned(), p.input().to_owned()));
    assert_eq!(
        prompt,
        Some((
            PromptKind::Rename,
            "rename to: ".to_owned(),
            "alpha".to_owned()
        ))
    );
    keys(
        &mut editor,
        "backspace backspace backspace backspace backspace",
    );
    typed(&mut editor, "omega");
    keys(&mut editor, "ret");
    let renames: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Rename {
                seq: asked,
                new_name,
                position,
                ..
            } => Some((asked, new_name, position)),
            _ => None,
        })
        .collect();
    assert_eq!(renames, [(seq, "omega".to_owned(), LineCol::new(1, 13))]);
    let edit = WorkspaceEdit {
        token: None,
        ..workspace(
            0,
            vec![file_edit(A, vec![lsp_edit((1, 12), (1, 17), "omega")])],
        )
    };
    assert!(editor.rename_result(seq, Ok(Some(edit))));
    assert_eq!(
        text_of(&editor, a),
        "fn alpha() {}\nfn beta() { omega(); }\n"
    );
    assert!(!editor.rename_result(seq, Ok(None)));
}

fn prepared(editor: &mut Editor) -> u64 {
    keys(editor, "space r");
    editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::PrepareRename { seq, .. } => Some(seq),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no prepare"))
}

#[test]
fn rename_takes_the_placeholder_or_the_word_and_says_why_not() {
    let (mut editor, _) = served(TEXT, 27);
    let seq = prepared(&mut editor);
    editor.prepare_rename_result(
        seq,
        Ok(Some(Prepared::Range {
            start: 26,
            end: 31,
            placeholder: Some("alpha_fn".to_owned()),
        })),
    );
    assert_eq!(
        editor.prompt().map(|p| p.input().to_owned()),
        Some("alpha_fn".to_owned())
    );
    keys(&mut editor, "esc");
    let seq = prepared(&mut editor);
    editor.prepare_rename_result(seq, Ok(Some(Prepared::Default)));
    assert_eq!(
        editor.prompt().map(|p| p.input().to_owned()),
        Some("alpha".to_owned())
    );
    keys(&mut editor, "ret");
    assert!(
        editor
            .take_requests()
            .iter()
            .all(|r| !matches!(r, Request::Rename { .. }))
    );
    let seq = prepared(&mut editor);
    editor.prepare_rename_result(seq, Ok(None));
    assert_eq!(message(&editor), Some("cannot rename here"));
    let seq = prepared(&mut editor);
    editor.prepare_rename_result(seq, Err("No references found at position".into()));
    assert_eq!(message(&editor), Some("No references found at position"));
    let seq = prepared(&mut editor);
    keys(&mut editor, "l");
    assert!(!editor.prepare_rename_result(seq, Ok(Some(Prepared::Default))));
    assert!(editor.prompt().is_none());
}

#[test]
fn rename_without_prepare_prompts_at_once_and_reports_errors() {
    let features = ServerFeatures {
        rename: Some(false),
        ..features()
    };
    let (mut editor, a) = served_with(TEXT, 27, Some(features), None);
    keys(&mut editor, "space r");
    assert_eq!(
        editor.prompt().map(|p| p.input().to_owned()),
        Some("alpha".to_owned())
    );
    keys(&mut editor, "backspace");
    keys(&mut editor, "backspace backspace backspace backspace");
    keys(&mut editor, "ret");
    assert!(
        editor
            .take_requests()
            .iter()
            .all(|r| !matches!(r, Request::Rename { .. }))
    );
    keys(&mut editor, "space r");
    typed(&mut editor, "2");
    keys(&mut editor, "ret");
    let seq = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::Rename { seq, new_name, .. } => Some((seq, new_name)),
            _ => None,
        });
    let Some((seq, name)) = seq else {
        panic!("no rename");
    };
    assert_eq!(name, "alpha2");
    editor.rename_result(seq, Err("invalid name `alpha2`".into()));
    assert_eq!(message(&editor), Some("invalid name `alpha2`"));
    keys(&mut editor, "space r ret");
    keys(&mut editor, "space r");
    typed(&mut editor, "x");
    keys(&mut editor, "ret");
    let seq = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::Rename { seq, .. } => Some(seq),
            _ => None,
        })
        .unwrap_or_default();
    let view = editor.focused();
    let len = editor.focused_document().text().len_chars();
    editor
        .apply(
            view,
            &Transaction::new(
                ChangeSet::from_edits(len, [Edit::insert(0, " ")])
                    .unwrap_or_else(|e| panic!("{e}")),
            ),
            Instant::now(),
        )
        .ok();
    let edit = workspace(
        0,
        vec![file_edit(A, vec![lsp_edit((1, 12), (1, 17), "alphax")])],
    );
    editor.rename_result(seq, Ok(Some(edit)));
    assert_eq!(message(&editor), Some("not applied: the document changed"));
    assert_eq!(text_of(&editor, a), format!(" {TEXT}"));
    let (mut bare, _) = served_with(TEXT, 27, Some(ServerFeatures::default()), None);
    keys(&mut bare, "space r");
    assert_eq!(message(&bare), Some("the language server has no rename"));
}

fn action_asked(editor: &mut Editor) -> (u64, LineCol, LineCol) {
    editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::CodeActions {
                seq, start, end, ..
            } => Some((seq, start, end)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no code action request"))
}

fn row(title: &str, preferred: bool, disabled: Option<&str>) -> ActionRow {
    ActionRow {
        title: title.to_owned(),
        preferred,
        disabled: disabled.map(str::to_owned),
    }
}

#[test]
fn code_actions_list_preferred_first_and_run_the_chosen_one() {
    let (mut editor, a) = served(TEXT, 26);
    keys(&mut editor, "e");
    keys(&mut editor, "space a");
    let (seq, start, end) = action_asked(&mut editor);
    assert_eq!((start, end), (LineCol::new(1, 12), LineCol::new(1, 17)));
    let rows = vec![
        row("Extract", false, Some("select an expression")),
        row("Inline", false, None),
        row("Import `HashMap`", true, None),
    ];
    assert!(editor.code_actions_result(seq, Ok(rows)));
    assert_eq!(
        picker_labels(&editor),
        [
            "Import `HashMap`",
            "Extract  disabled: select an expression",
            "Inline"
        ]
    );
    keys(&mut editor, "down ret");
    assert_eq!(message(&editor), Some("select an expression"));
    assert!(editor.picker().is_none());
    let (seq, _, _) = {
        keys(&mut editor, "space a");
        action_asked(&mut editor)
    };
    editor.code_actions_result(
        seq,
        Ok(vec![row("Inline", false, None), row("Import", true, None)]),
    );
    keys(&mut editor, "ret");
    let chosen: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::ChooseAction { seq, index, .. } => Some((seq, index)),
            _ => None,
        })
        .collect();
    assert_eq!(chosen, [(seq, 1)]);
    let edit = workspace(
        11,
        vec![file_edit(A, vec![lsp_edit((0, 0), (0, 0), "use x;\n")])],
    );
    assert!(editor.action_edit(seq, Ok(edit)));
    assert_eq!(text_of(&editor, a), format!("use x;\n{TEXT}"));
    assert_eq!(done(&mut editor), [(11, Ok(()))]);
    let edit = workspace(
        12,
        vec![file_edit(A, vec![lsp_edit((0, 0), (0, 0), "use y;\n")])],
    );
    editor.action_edit(seq, Ok(edit));
    assert_eq!(message(&editor), Some("not applied: the document changed"));
    assert_eq!(
        done(&mut editor),
        [(12, Err("not applied: the document changed".to_owned()))]
    );
}

#[test]
fn no_code_actions_and_stale_lists_are_said_or_dropped() {
    let (mut editor, _) = served(TEXT, 26);
    keys(&mut editor, "space a");
    let (seq, _, _) = action_asked(&mut editor);
    editor.code_actions_result(seq, Ok(Vec::new()));
    assert_eq!(message(&editor), Some("no code actions here"));
    keys(&mut editor, "space a");
    let (seq, _, _) = action_asked(&mut editor);
    keys(&mut editor, "l");
    assert!(!editor.code_actions_result(seq, Ok(vec![row("Inline", false, None)])));
    assert!(editor.picker().is_none());
    let (mut bare, _) = served_with(TEXT, 26, Some(ServerFeatures::default()), None);
    keys(&mut bare, "space a");
    assert_eq!(
        message(&bare),
        Some("the language server has no code actions")
    );
}

fn saves(requests: &[Request]) -> Vec<(DocumentId, String, bool)> {
    requests
        .iter()
        .filter_map(|request| match request {
            Request::Save {
                document,
                text,
                force,
                ..
            } => Some((*document, text.to_string(), *force)),
            _ => None,
        })
        .collect()
}

#[test]
fn write_all_saves_modified_documents_with_a_file() {
    let (mut editor, a) = served(TEXT, 0);
    let b = editor.open_document(Rope::from_str("b\n"), Some(PathBuf::from("/w/b.rs")));
    let scratch = editor.open_document(Rope::from_str(""), None);
    editor.apply_edit(workspace(
        1,
        vec![
            file_edit(A, vec![lsp_edit((0, 0), (0, 0), "a")]),
            file_edit("/w/b.rs", vec![lsp_edit((0, 0), (0, 0), "b")]),
        ],
    ));
    editor.show_document(scratch).ok();
    keys(&mut editor, "i");
    typed(&mut editor, "s");
    keys(&mut editor, "esc");
    editor.take_requests();
    editor
        .run_typed("wa", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let saved = saves(&editor.take_requests());
    let mut saved_ids: Vec<DocumentId> = saved.iter().map(|(id, _, _)| *id).collect();
    saved_ids.sort();
    let mut expected = vec![a, b];
    expected.sort();
    assert_eq!(saved_ids, expected);
    assert!(saved.iter().all(|(_, _, force)| !force));
    assert_eq!(message(&editor), Some("1 document not saved: [scratch]"));
    editor
        .run_typed("write-all!", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(
        saves(&editor.take_requests())
            .iter()
            .all(|(_, _, force)| *force)
    );
}

fn format_asked(editor: &mut Editor) -> (DocumentId, u64, String, FormatSource) {
    let asked: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Format {
                document,
                seq,
                text,
                source,
                ..
            } => Some((document, seq, text.to_string(), source)),
            _ => None,
        })
        .collect();
    match asked.as_slice() {
        [one] => one.clone(),
        _ => panic!("{asked:?}"),
    }
}

fn change_of(old: &str, new: &str) -> ChangeSet {
    querion_core::diff::diff(old, new)
}

#[test]
fn format_asks_the_server_and_applies_the_change_as_one_step() {
    let (mut editor, a) = served("fn a(){\n}\n", 0);
    editor
        .run_typed("fmt", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let (document, seq, text, source) = format_asked(&mut editor);
    assert_eq!(document, a);
    assert_eq!(text, "fn a(){\n}\n");
    assert_eq!(
        source,
        FormatSource::Server {
            ranges: None,
            tab_size: 4,
            insert_spaces: true
        }
    );
    assert!(editor.format_result(a, seq, Ok(change_of(&text, "fn a() {}\n")), Instant::now()));
    assert_eq!(text_of(&editor, a), "fn a() {}\n");
    let view = editor.focused();
    assert_eq!(editor.undo(view), Ok(true));
    assert_eq!(text_of(&editor, a), "fn a(){\n}\n");
    keys(&mut editor, "U");
    editor.run_typed("format", Instant::now()).ok();
    let (_, seq, text, _) = format_asked(&mut editor);
    assert!(!editor.format_result(a, seq + 1, Ok(change_of(&text, "x\n")), Instant::now()));
    let before = editor.document(a).map(querion_editor::Document::version);
    assert!(editor.format_result(
        a,
        seq,
        Ok(ChangeSet::identity(text.chars().count())),
        Instant::now()
    ));
    assert_eq!(
        editor.document(a).map(querion_editor::Document::version),
        before
    );
    editor.run_typed("format", Instant::now()).ok();
    let (_, seq, text, _) = format_asked(&mut editor);
    keys(&mut editor, "i");
    typed(&mut editor, "z");
    keys(&mut editor, "esc");
    editor.format_result(a, seq, Ok(change_of(&text, "y\n")), Instant::now());
    assert_eq!(
        message(&editor),
        Some("not formatted: the document changed")
    );
    assert_eq!(text_of(&editor, a), "zfn a() {}\n");
    editor.run_typed("format", Instant::now()).ok();
    let (_, seq, _, _) = format_asked(&mut editor);
    editor.format_result(
        a,
        seq,
        Err("rustfmt failed: error[E0001]".into()),
        Instant::now(),
    );
    assert_eq!(message(&editor), Some("rustfmt failed: error[E0001]"));
}

#[test]
fn format_selections_sends_each_range() {
    let (mut editor, _) = served("a\nb\nc\n", 0);
    keys(&mut editor, "x C =");
    let (_, _, _, source) = format_asked(&mut editor);
    assert_eq!(
        source,
        FormatSource::Server {
            ranges: Some(vec![
                (LineCol::new(0, 0), LineCol::new(1, 0)),
                (LineCol::new(1, 0), LineCol::new(2, 0)),
            ]),
            tab_size: 4,
            insert_spaces: true
        }
    );
    let no_ranges = ServerFeatures {
        range_formatting: false,
        ..features()
    };
    let (mut editor, _) = served_with("a\n", 0, Some(no_ranges), None);
    keys(&mut editor, "=");
    assert_eq!(
        message(&editor),
        Some("the language server cannot format a range")
    );
    let (mut editor, _) = served_with("a\n", 0, None, None);
    keys(&mut editor, "=");
    assert_eq!(message(&editor), Some("no language server for this file"));
    editor.run_typed("format", Instant::now()).ok();
    assert_eq!(message(&editor), Some("no formatter for this file"));
}

fn languages(entry: &str) -> Languages {
    let user = Languages::parse(
        &format!(
            "[[language]]\nname = \"rust\"\ngrammar = \"rust\"\nfile-types = [\"rs\"]\n{entry}"
        ),
        Path::new("languages.toml"),
        &["rust"],
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    Languages::builtin().merged(&user)
}

#[test]
fn an_external_formatter_wins_and_gets_the_path() {
    let langs = languages(
        "formatter = { command = \"rustfmt\", args = [\"--emit\", \"stdout\", \"%{path}\"] }\n",
    );
    let (mut editor, _) = served_with("fn a(){}\n", 0, Some(features()), Some(langs));
    editor.run_typed("format", Instant::now()).ok();
    let (_, _, _, source) = format_asked(&mut editor);
    assert_eq!(
        source,
        FormatSource::External {
            command: "rustfmt".to_owned(),
            args: vec!["--emit".to_owned(), "stdout".to_owned(), A.to_owned()],
            dir: PathBuf::from("/w"),
        }
    );
    let langs = languages("formatter = { command = \"fmt\", args = [\"%{path}\"] }\n");
    let mut editor = Editor::with_builtin_commands();
    editor.set_languages(langs);
    editor.run_typed("format", Instant::now()).ok();
    assert_eq!(message(&editor), Some("no formatter for this file"));
}

#[test]
fn format_on_save_holds_the_save_until_the_format_lands() {
    let (mut editor, a) = served("fn a(){}\n", 0);
    editor.set_auto_format(true);
    keys(&mut editor, "C-s");
    let requests = editor.take_requests();
    assert_eq!(saves(&requests), []);
    let (_, seq, text, _) = requests
        .into_iter()
        .find_map(|request| match request {
            Request::Format {
                document,
                seq,
                text,
                source,
                ..
            } => Some((document, seq, text.to_string(), source)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no format"));
    editor.format_result(a, seq, Ok(change_of(&text, "fn a() {}\n")), Instant::now());
    assert_eq!(
        saves(&editor.take_requests()),
        [(a, "fn a() {}\n".to_owned(), false)]
    );
    keys(&mut editor, "C-s");
    let (_, seq, _, _) = format_asked(&mut editor);
    editor.format_result(a, seq, Err("rustfmt failed: bad".into()), Instant::now());
    assert_eq!(
        saves(&editor.take_requests()),
        [(a, "fn a() {}\n".to_owned(), false)]
    );
    assert_eq!(message(&editor), Some("rustfmt failed: bad"));
    keys(&mut editor, "C-s");
    let (_, seq, text, _) = format_asked(&mut editor);
    keys(&mut editor, "i");
    typed(&mut editor, "x");
    keys(&mut editor, "esc");
    editor.take_requests();
    editor.format_result(a, seq, Ok(change_of(&text, "q\n")), Instant::now());
    assert_eq!(
        saves(&editor.take_requests()),
        [(a, "fn a() {}\n".to_owned(), false)]
    );
    assert_eq!(
        message(&editor),
        Some("not formatted: the document changed")
    );
}

#[test]
fn a_save_gives_up_on_formatting_after_the_wait() {
    let (mut editor, a) = served("fn a(){}\n", 0);
    editor.set_auto_format(true);
    let now = Instant::now();
    editor.run_typed("w", now).ok();
    let (_, seq, _, _) = format_asked(&mut editor);
    assert!(
        editor
            .deadline()
            .is_some_and(|at| at <= now + FORMAT_SAVE_WAIT)
    );
    editor.tick(now + FORMAT_SAVE_WAIT.saturating_sub(Duration::from_millis(1)));
    assert_eq!(saves(&editor.take_requests()), []);
    editor.tick(now + FORMAT_SAVE_WAIT);
    assert_eq!(
        saves(&editor.take_requests()),
        [(a, "fn a(){}\n".to_owned(), false)]
    );
    assert_eq!(
        message(&editor),
        Some("not formatted: the formatter did not answer in time")
    );
    assert!(!editor.format_result(a, seq, Ok(change_of("fn a(){}\n", "x\n")), now));
    assert_eq!(text_of(&editor, a), "fn a(){}\n");
}

#[test]
fn quitting_with_save_waits_for_held_saves() {
    let (mut editor, a) = served("fn a(){}\n", 0);
    editor.set_auto_format(true);
    keys(&mut editor, "i");
    typed(&mut editor, "x");
    keys(&mut editor, "esc");
    editor.take_requests();
    editor.run_typed("quit-all", Instant::now()).ok();
    keys(&mut editor, "y");
    let requests = editor.take_requests();
    assert!(!requests.iter().any(|r| matches!(r, Request::Quit { .. })));
    let (_, seq, text, _) = requests
        .into_iter()
        .find_map(|request| match request {
            Request::Format {
                document,
                seq,
                text,
                source,
                ..
            } => Some((document, seq, text.to_string(), source)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no format"));
    editor.format_result(a, seq, Ok(change_of(&text, "xfn a() {}\n")), Instant::now());
    let requests = editor.take_requests();
    assert_eq!(saves(&requests), [(a, "xfn a() {}\n".to_owned(), false)]);
    let save = requests
        .iter()
        .position(|r| matches!(r, Request::Save { .. }));
    let quit = requests
        .iter()
        .position(|r| matches!(r, Request::Quit { force: false }));
    assert!(save < quit && save.is_some(), "{requests:?}");
}

#[test]
fn auto_format_of_the_language_wins_over_the_global_setting() {
    for (entry, global, formats) in [
        ("", false, false),
        ("", true, true),
        ("auto-format = false\n", true, false),
        ("auto-format = true\n", false, true),
    ] {
        let (mut editor, _) =
            served_with("fn a(){}\n", 0, Some(features()), Some(languages(entry)));
        editor.set_auto_format(global);
        keys(&mut editor, "C-s");
        let requests = editor.take_requests();
        let formatted = requests.iter().any(|r| matches!(r, Request::Format { .. }));
        assert_eq!(formatted, formats, "{entry:?} {global}");
        assert_eq!(saves(&requests).is_empty(), formats, "{entry:?} {global}");
    }
    let (mut editor, _) = served_with("fn a(){}\n", 0, None, None);
    editor.set_auto_format(true);
    keys(&mut editor, "C-s");
    assert_eq!(saves(&editor.take_requests()).len(), 1);
}

#[test]
fn closed_spots_of_locations_keep_their_path() {
    let (mut editor, _) = served(TEXT, 26);
    keys(&mut editor, "g r");
    let (seq, _, _) = goto_asked(&mut editor);
    editor.goto_result(
        seq,
        Ok(vec![Location::line_only(PathBuf::from("/w/z.rs"), 3)]),
        Instant::now(),
    );
    assert_eq!(picker_labels(&editor), ["z.rs:4"]);
    let target = editor
        .picker()
        .and_then(|picker| picker.row(0))
        .map(|(item, _)| item.target.clone());
    let Some(querion_editor::Target::Spot(spot)) = target else {
        panic!("{target:?}");
    };
    assert_eq!(
        spot.at(),
        &Where::Closed {
            path: PathBuf::from("/w/z.rs"),
            line: 3,
            column: 0
        }
    );
}

#[test]
fn resumed_locations_are_kept_and_code_actions_are_not_resumed() {
    let (mut editor, _) = served(TEXT, 26);
    keys(&mut editor, "g r");
    let (seq, _, _) = goto_asked(&mut editor);
    let locations = vec![located(&editor, A, 3, 8), located(&editor, A, 26, 31)];
    assert!(editor.goto_result(seq, Ok(locations), Instant::now()));
    let listed = picker_labels(&editor);
    assert_eq!(listed.len(), 2);
    keys(&mut editor, "down esc space .");
    assert_eq!(picker_labels(&editor), listed);
    let picker = editor.picker().unwrap_or_else(|| panic!("not resumed"));
    assert!(matches!(picker.kind(), PickerKind::Locations { .. }));
    assert_eq!(picker.selected(), Some(1));
    assert!(
        !editor
            .take_requests()
            .iter()
            .any(|request| matches!(request, Request::Goto { .. }))
    );
    keys(&mut editor, "esc space a");
    let (seq, _, _) = action_asked(&mut editor);
    assert!(editor.code_actions_result(seq, Ok(vec![row("Inline", false, None)])));
    keys(&mut editor, "esc space .");
    assert!(editor.picker().is_none());
    assert_eq!(message(&editor), Some("nothing to resume"));
}

/// Opens a Locations picker of a row per path, in order.
fn locations_of(editor: &mut Editor, paths: &[&str]) {
    let rows = paths
        .iter()
        .enumerate()
        .map(|(line, path)| {
            (
                vec![Cell::new(format!("{path}:{line}"), CellStyle::Normal, true)],
                Location {
                    path: PathBuf::from(path),
                    document: None,
                    range: None,
                    line,
                    column: 0,
                    text: None,
                },
            )
        })
        .collect();
    editor.open_locations("references", rows);
}

/// The selected row and the first row shown.
fn picker_spot(editor: &Editor) -> (Option<usize>, usize) {
    editor
        .picker()
        .map_or((None, 0), |picker| (picker.selected(), picker.scroll()))
}

#[test]
fn shift_alt_j_and_k_move_between_runs_of_one_file_in_locations() {
    let (mut editor, _) = served(TEXT, 0);
    locations_of(
        &mut editor,
        &[
            "/w/x.rs", "/w/x.rs", "/w/x.rs", "/w/y.rs", "/w/z.rs", "/w/z.rs",
        ],
    );
    keys(&mut editor, "down");
    let mut seen = Vec::new();
    for _ in 0..3 {
        keys(&mut editor, "A-J");
        seen.push(picker_spot(&editor).0);
    }
    assert_eq!(seen, [Some(3), Some(4), Some(0)]);
    keys(&mut editor, "up");
    assert_eq!(picker_spot(&editor).0, Some(5));
    keys(&mut editor, "A-K");
    assert_eq!(picker_spot(&editor).0, Some(3));
    keys(&mut editor, "A-K");
    assert_eq!(picker_spot(&editor).0, Some(0));
    keys(&mut editor, "A-K");
    assert_eq!(picker_spot(&editor).0, Some(4));
}

#[test]
fn a_file_move_puts_the_row_at_the_top_as_far_as_the_list_goes() {
    let (mut editor, _) = served(TEXT, 0);
    locations_of(
        &mut editor,
        &[
            "/w/x.rs", "/w/x.rs", "/w/x.rs", "/w/y.rs", "/w/z.rs", "/w/z.rs",
        ],
    );
    editor.set_picker_room(3, None);
    keys(&mut editor, "A-J");
    assert_eq!(picker_spot(&editor), (Some(3), 3));
    keys(&mut editor, "A-J");
    assert_eq!(picker_spot(&editor), (Some(4), 3));
    keys(&mut editor, "A-J");
    assert_eq!(picker_spot(&editor), (Some(0), 0));
}

#[test]
fn one_file_of_locations_does_not_move() {
    let (mut editor, _) = served(TEXT, 0);
    locations_of(&mut editor, &["/w/x.rs", "/w/x.rs", "/w/x.rs"]);
    keys(&mut editor, "down");
    keys(&mut editor, "A-J");
    assert_eq!(picker_spot(&editor).0, Some(1));
    keys(&mut editor, "A-K");
    assert_eq!(picker_spot(&editor).0, Some(1));
}

#[test]
fn places_from_the_binary_open_as_locations_with_their_cells() {
    let (mut editor, doc) = served(TEXT, 0);
    let place = |path: &str, line: usize| Location {
        path: PathBuf::from(path),
        document: None,
        range: None,
        line,
        column: 0,
        text: None,
    };
    let cells = |method: &str, uri: &str| {
        vec![
            Cell::new(method, CellStyle::Dim, true),
            Cell::new(uri, CellStyle::Normal, true),
        ]
    };
    editor.open_locations(
        "routes",
        vec![
            (cells("GET", "/"), place("/w/z.rs", 3)),
            (cells("POST", "/checkout"), place(A, 1)),
        ],
    );
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert!(matches!(
        picker.kind(),
        PickerKind::Locations { title: "routes" }
    ));
    assert_eq!(picker_labels(&editor), ["GET  /", "POST  /checkout"]);
    let target = editor
        .picker()
        .and_then(|picker| picker.row(1))
        .map(|(item, _)| item.target.clone());
    let Some(querion_editor::Target::Spot(spot)) = target else {
        panic!("{target:?}");
    };
    assert_eq!(spot.at(), &Where::Open(doc));
}
