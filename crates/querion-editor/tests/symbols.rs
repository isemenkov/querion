use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use querion_config::keymap::{self, KeymapFile};
use querion_config::{KeyCode, KeySequence, Modifiers};
use querion_core::position::Encoding;
use querion_core::{ChangeSet, Edit, Rope, Selection, Transaction};
use querion_editor::symbols::{SymbolNode, SymbolSource, WORKSPACE_PAUSE, WorkspaceSymbolRow};
use querion_editor::{
    DocumentId, Editor, EditorError, KeyPress, Keymap, Location, Mode, PickerKind, PreviewBody,
    Request, ServerFeatures, Where,
};

use crate::common::parse_trees;

/// Runs the parses asked for; the other requests asked meanwhile.
fn parse_keeping(editor: &mut Editor) -> Vec<Request> {
    let mut kept = Vec::new();
    for request in editor.take_requests() {
        if let Request::Parse {
            document,
            version,
            grammar,
            text,
            old,
        } = request
        {
            let tree = querion_syntax::parse(grammar, &text, old.as_ref())
                .unwrap_or_else(|| panic!("no tree"));
            assert!(editor.parse_result(document, version, tree, None).is_ok());
        } else {
            kept.push(request);
        }
    }
    kept
}

fn symbols_in(requests: Vec<Request>) -> Option<Request> {
    requests.into_iter().find(|request| {
        matches!(
            request,
            Request::DocumentSymbols { .. }
                | Request::SyntaxSymbols { .. }
                | Request::WorkspaceSymbols { .. }
        )
    })
}

const PATH: &str = "/w/a.rs";
const KEYS: &str = "[select]\n\"space s\" = \"symbol_picker\"\n";

fn source() -> String {
    let mut text = String::from(
        "mod a {\n    struct S {\n        f: u8,\n    }\n    impl S {\n        fn new() -> Self {\n            S { f: 0 }\n        }\n        fn run(&self) {}\n    }\n}\n",
    );
    for n in 0..60 {
        let _ = writeln!(text, "// filler {n}");
    }
    text.push_str("fn main() {}\n");
    text
}

/// An editor with `text` at `path`, its keys bound,
/// the view 30 rows tall with the cursor at `cursor`, every parse done.
fn editor_at(text: &str, path: &str, cursor: usize) -> (Editor, DocumentId) {
    let mut editor = Editor::with_builtin_commands();
    let user: KeymapFile =
        keymap::parse(KEYS, Path::new("/c/keymap.toml")).unwrap_or_else(|err| panic!("{err:?}"));
    let keys = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|errors| panic!("{errors:?}"));
    editor.set_keymap(keys);
    editor.set_directories(PathBuf::from("/w"), PathBuf::from("/w"));
    let doc = editor.open_document(Rope::from_str(text), Some(PathBuf::from(path)));
    editor
        .show_document(doc)
        .unwrap_or_else(|err| panic!("{err}"));
    let view = editor.focused();
    editor
        .set_view_size(view, 30, 80)
        .unwrap_or_else(|err| panic!("{err}"));
    parse_trees(&mut editor);
    editor
        .set_selection(view, Selection::point(cursor))
        .unwrap_or_else(|err| panic!("{err}"));
    (editor, doc)
}

fn editor(cursor: usize) -> (Editor, DocumentId) {
    editor_at(&source(), PATH, cursor)
}

fn served(editor: &mut Editor, doc: DocumentId, features: ServerFeatures) {
    editor
        .sync(doc, Encoding::Utf16)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_server_features(doc, features)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
}

fn symbol_features() -> ServerFeatures {
    ServerFeatures {
        document_symbols: true,
        workspace_symbols: true,
        ..ServerFeatures::default()
    }
}

fn press(editor: &mut Editor, keys: &str) -> Result<(), EditorError> {
    let seq = KeySequence::parse(keys).unwrap_or_else(|err| panic!("{err}"));
    let now = Instant::now();
    for &key in seq.keys() {
        let text = match key.code {
            KeyCode::Char(c) if key.mods.is_empty() || key.mods == Modifiers::SHIFT => {
                Some(c.to_string())
            }
            _ => None,
        };
        editor.key(
            &KeyPress {
                key,
                fallback: None,
                text,
            },
            now,
        )?;
    }
    Ok(())
}

fn keys(editor: &mut Editor, keys: &str) {
    press(editor, keys).unwrap_or_else(|err| panic!("{keys}: {err}"));
}

/// The char of the `n`th `needle` in `text`.
fn at(text: &str, needle: &str, n: usize) -> usize {
    let byte = text
        .match_indices(needle)
        .nth(n)
        .map_or_else(|| panic!("no {needle}"), |(byte, _)| byte);
    text[..byte].chars().count()
}

/// What a language server would answer for `source()`.
fn server_nodes(text: &str) -> Vec<SymbolNode> {
    let node = |name: &str, kind, start: usize, end: usize, children| SymbolNode {
        name: name.to_owned(),
        kind,
        detail: None,
        deprecated: false,
        range: (start, end),
        selection: (at(text, name, 0), at(text, name, 0) + name.chars().count()),
        children,
    };
    let new = at(text, "fn new", 0);
    let run = at(text, "fn run", 0);
    let main = at(text, "fn main", 0);
    vec![
        node(
            "a",
            2,
            0,
            at(text, "}\n// filler 0", 0) + 1,
            vec![
                node(
                    "S",
                    23,
                    at(text, "struct", 0),
                    at(text, "    }\n    impl", 0) + 5,
                    vec![],
                ),
                node(
                    "impl S",
                    19,
                    at(text, "impl", 0),
                    at(text, "    }\n}", 0) + 5,
                    vec![
                        node(
                            "new",
                            12,
                            new,
                            at(text, "        }\n        fn run", 0) + 9,
                            vec![],
                        ),
                        node("run", 6, run, run + 16, vec![]),
                    ],
                ),
            ],
        ),
        node("main", 12, main, main + 12, vec![]),
    ]
}

/// The one symbols request among those asked since the last call.
fn symbol_request(editor: &mut Editor) -> Option<Request> {
    let requests = editor.take_requests();
    symbols_in(requests)
}

/// Answers a `SyntaxSymbols` request from the tree it carries.
fn answer_syntax(editor: &mut Editor, request: Option<Request>) -> bool {
    let Some(Request::SyntaxSymbols {
        seq,
        grammar,
        tree,
        text,
        ..
    }) = request
    else {
        panic!("no syntax request: {request:?}");
    };
    editor.syntax_symbols_result(seq, querion_syntax::symbols(grammar, &tree, &text))
}

fn answer_server(editor: &mut Editor, request: Option<&Request>) -> bool {
    let Some(&Request::DocumentSymbols { seq, .. }) = request else {
        panic!("no document symbols request: {request:?}");
    };
    editor.document_symbols_result(seq, Ok(server_nodes(&source())))
}

fn selected_name(editor: &Editor) -> Option<String> {
    let item = editor.picker()?.selected_item()?;
    Some(item.cells[3].text.to_string())
}

fn names(editor: &Editor) -> Vec<String> {
    editor.picker().map_or_default(|picker| {
        (0..picker.len())
            .filter_map(|n| {
                picker
                    .row(n)
                    .map(|(item, _)| item.cells[3].text.to_string())
            })
            .collect()
    })
}

fn primary(editor: &Editor) -> (usize, usize) {
    let range = editor.focused_view().selection().primary();
    (range.from(), range.to())
}

#[test]
fn a_file_without_a_server_or_a_grammar_has_no_symbols() {
    let (mut editor, _) = editor_at("plain words\n", "/w/notes.txt", 0);
    keys(&mut editor, "space s");
    assert!(editor.picker().is_none());
    assert_eq!(editor.message(), Some("no symbols for this file"));
    keys(&mut editor, "space S");
    assert!(editor.picker().is_none());
    assert_eq!(editor.message(), Some("no language server for this file"));
}

#[test]
fn the_servers_symbols_show_once_they_land() {
    let (mut editor, doc) = editor(at(&source(), "S {", 0));
    served(&mut editor, doc, symbol_features());
    keys(&mut editor, "space s");
    let picker = editor.picker();
    assert_eq!(
        picker.map(|picker| picker.kind().clone()),
        Some(PickerKind::Symbols { document: doc })
    );
    assert!(picker.is_some_and(|picker| picker.is_stale() && picker.is_empty()));
    let request = symbol_request(&mut editor);
    assert!(answer_server(&mut editor, request.as_ref()));
    let picker = editor.picker();
    assert!(picker.is_some_and(|picker| !picker.is_stale()));
    assert_eq!(
        picker.and_then(|picker| picker.outline()?.source()),
        Some(SymbolSource::Lsp)
    );
    assert_eq!(names(&editor), ["a", "S", "impl S", "new", "run", "main"]);
    assert_eq!(selected_name(&editor).as_deref(), Some("S"));
}

#[test]
fn the_tree_answers_without_a_server_that_lists_symbols() {
    let (mut editor, doc) = editor(0);
    keys(&mut editor, "space s");
    let request = symbol_request(&mut editor);
    assert!(answer_syntax(&mut editor, request));
    assert_eq!(
        editor
            .picker()
            .and_then(|picker| picker.outline()?.source()),
        Some(SymbolSource::Syntax)
    );
    assert_eq!(
        names(&editor),
        ["a", "S", "f", "impl S", "new", "run", "main"]
    );
    editor.close_picker();
    served(
        &mut editor,
        doc,
        ServerFeatures {
            hover: true,
            ..ServerFeatures::default()
        },
    );
    keys(&mut editor, "space s");
    assert!(symbol_request(&mut editor).is_none());
    assert_eq!(names(&editor).len(), 7);
    editor.close_picker();
    edit_top(&mut editor, doc);
    keys(&mut editor, "space s");
    assert!(matches!(
        symbol_request(&mut editor),
        Some(Request::SyntaxSymbols { .. })
    ));
}

/// Inserts a comment line at the top of `doc` in the focused view.
fn edit_top(editor: &mut Editor, doc: DocumentId) {
    let view = editor.focused();
    let len = editor.document(doc).map_or(0, |doc| doc.text().len_chars());
    let changes = ChangeSet::from_edits(len, [Edit::insert(0, "// top\n".to_owned())])
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
}

#[test]
fn a_failing_server_hands_over_to_the_tree() {
    let (mut editor, doc) = editor(0);
    served(&mut editor, doc, symbol_features());
    keys(&mut editor, "space s");
    let Some(Request::DocumentSymbols { seq, .. }) = symbol_request(&mut editor) else {
        panic!("no request");
    };
    assert!(editor.document_symbols_result(seq, Err("broken".into())));
    assert!(!editor.document_symbols_result(seq, Ok(Vec::new())));
    let request = symbol_request(&mut editor);
    assert!(answer_syntax(&mut editor, request));
    assert_eq!(names(&editor).len(), 7);
}

#[test]
fn answers_for_a_closed_outline_or_an_older_text_are_dropped() {
    let (mut editor, _) = editor(0);
    keys(&mut editor, "space s");
    let request = symbol_request(&mut editor);
    editor.close_picker();
    assert!(!answer_syntax(&mut editor, request));
    keys(&mut editor, "space s");
    let request = symbol_request(&mut editor);
    let view = editor.focused();
    let changes = ChangeSet::from_edits(
        source().chars().count(),
        [Edit::insert(0, "// top\n".to_owned())],
    )
    .unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let again = symbols_in(parse_keeping(&mut editor));
    assert!(!answer_syntax(&mut editor, request));
    assert!(
        editor
            .picker()
            .is_some_and(querion_editor::Picker::is_stale)
    );
    assert!(answer_syntax(&mut editor, again));
    assert_eq!(names(&editor).len(), 7);
}

#[test]
fn moving_leaves_the_view_alone_and_the_preview_shows_the_symbol() {
    let (mut editor, doc) = editor(0);
    let before = primary(&editor);
    let jumps = editor.focused_view().jumps().entries().len();
    keys(&mut editor, "space s");
    let request = symbol_request(&mut editor);
    answer_syntax(&mut editor, request);
    keys(&mut editor, "C-p");
    editor.take_requests();
    assert_eq!(selected_name(&editor).as_deref(), Some("main"));
    assert_eq!(primary(&editor), before);
    assert_eq!(editor.focused_view().top(), 0);
    assert_eq!(editor.focused_view().jumps().entries().len(), jumps);
    assert!(editor.picker_shows_preview());
    let pane = editor
        .picker_preview()
        .unwrap_or_else(|| panic!("no preview"));
    assert_eq!(pane.title, "a.rs:72");
    let main = at(&source(), "main", 0);
    let PreviewBody::Text {
        text, line, range, ..
    } = pane.body
    else {
        panic!("no text preview");
    };
    assert_eq!(
        Some(text),
        editor
            .document(doc)
            .ok()
            .map(querion_editor::Document::text)
    );
    assert_eq!(line, 71);
    assert_eq!(range, Some(main..main + 4));
    keys(&mut editor, "esc");
    assert!(editor.picker().is_none());
    assert_eq!(primary(&editor), before);
    assert_eq!(editor.focused_view().top(), 0);
    assert_eq!(editor.focused_view().jumps().entries().len(), jumps);
}

#[test]
fn a_p_turns_the_outlines_preview_off_and_on() {
    let (mut editor, _) = editor(0);
    keys(&mut editor, "space s");
    let request = symbol_request(&mut editor);
    answer_syntax(&mut editor, request);
    keys(&mut editor, "A-p");
    assert!(!editor.picker_shows_preview());
    assert!(editor.picker_preview().is_none());
    keys(&mut editor, "A-p");
    assert!(editor.picker_shows_preview());
    assert!(editor.picker_preview().is_some());
}

#[test]
fn ret_selects_the_symbol_and_pushes_one_jump_back() {
    let (mut editor, _) = editor(0);
    let before = primary(&editor);
    let jumps = editor.focused_view().jumps().entries().len();
    keys(&mut editor, "space s");
    let request = symbol_request(&mut editor);
    answer_syntax(&mut editor, request);
    keys(&mut editor, "m a i n ret");
    assert!(editor.picker().is_none());
    let main = at(&source(), "main", 0);
    assert_eq!(primary(&editor), (main, main + 4));
    assert_eq!(editor.focused_view().jumps().entries().len(), jumps + 1);
    keys(&mut editor, "C-o");
    assert_eq!(primary(&editor).0, before.0);
    assert_eq!(editor.focused_view().top(), 0);
}

#[test]
fn a_split_puts_the_view_back_and_opens_the_symbol_beside_it() {
    let (mut editor, _) = editor(0);
    let before = primary(&editor);
    let first = editor.focused();
    keys(&mut editor, "space s");
    let request = symbol_request(&mut editor);
    answer_syntax(&mut editor, request);
    keys(&mut editor, "C-p C-v");
    assert!(editor.picker().is_none());
    assert_ne!(editor.focused(), first);
    let main = at(&source(), "main", 0);
    assert_eq!(primary(&editor), (main, main + 4));
    let old = editor
        .view(first)
        .map(|view| view.selection().primary())
        .map(|range| (range.from(), range.to()));
    assert_eq!(old, Ok(before));
}

#[test]
fn fold_keys_fold_a_leaf_parent_all_and_nothing_while_searching() {
    let (mut editor, _) = editor(0);
    keys(&mut editor, "space s");
    let request = symbol_request(&mut editor);
    answer_syntax(&mut editor, request);
    keys(&mut editor, "down down A-h");
    assert_eq!(selected_name(&editor).as_deref(), Some("S"));
    assert_eq!(names(&editor), ["a", "S", "impl S", "new", "run", "main"]);
    keys(&mut editor, "A-l");
    assert_eq!(names(&editor).len(), 7);
    keys(&mut editor, "A-H");
    assert_eq!(names(&editor), ["a", "main"]);
    keys(&mut editor, "A-L");
    assert_eq!(names(&editor).len(), 7);
    keys(&mut editor, "r u n A-H");
    assert_eq!(names(&editor), ["a", "impl S", "run"]);
}

#[test]
fn folds_stay_with_the_document_and_resume_selects_by_name() {
    let (mut editor, _) = editor(0);
    keys(&mut editor, "space s");
    let request = symbol_request(&mut editor);
    answer_syntax(&mut editor, request);
    keys(&mut editor, "down A-h down down");
    assert_eq!(selected_name(&editor).as_deref(), Some("new"));
    keys(&mut editor, "esc space .");
    assert!(symbol_request(&mut editor).is_none());
    assert_eq!(names(&editor), ["a", "S", "impl S", "new", "run", "main"]);
    assert_eq!(selected_name(&editor).as_deref(), Some("new"));
}

#[test]
fn a_change_while_open_asks_again_and_keeps_the_selection() {
    let (mut editor, doc) = editor(0);
    keys(&mut editor, "space s");
    let request = symbol_request(&mut editor);
    answer_syntax(&mut editor, request);
    keys(&mut editor, "down down down down");
    assert_eq!(selected_name(&editor).as_deref(), Some("new"));
    let view = editor.focused();
    let len = editor.document(doc).map_or(0, |doc| doc.text().len_chars());
    let changes = ChangeSet::from_edits(len, [Edit::insert(0, "// top\n".to_owned())])
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let request = symbols_in(parse_keeping(&mut editor));
    assert!(answer_syntax(&mut editor, request));
    assert_eq!(selected_name(&editor).as_deref(), Some("new"));
    let new = at(&source(), "new", 0) + "// top\n".len();
    let range = editor.picker_preview().and_then(|pane| match pane.body {
        PreviewBody::Text { range, .. } => range,
        _ => None,
    });
    assert_eq!(range, Some(new..new + 3));
}

#[test]
fn select_mode_keeps_the_symbols_name_selected() {
    let (mut editor, _) = editor(0);
    editor.set_mode(Mode::Select);
    keys(&mut editor, "space s");
    let request = symbol_request(&mut editor);
    answer_syntax(&mut editor, request);
    keys(&mut editor, "C-p ret");
    let main = at(&source(), "main", 0);
    assert_eq!(primary(&editor), (main, main + 4));
}

#[test]
fn insert_mode_opens_nothing() {
    let (mut editor, _) = editor(0);
    editor.set_mode(Mode::Insert);
    editor
        .run(
            "symbol_picker",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.picker().is_none());
}

fn workspace_row(
    name: &str,
    path: &str,
    line: usize,
    document: Option<DocumentId>,
) -> WorkspaceSymbolRow {
    WorkspaceSymbolRow {
        name: name.to_owned(),
        kind: 12,
        deprecated: false,
        container: Some("a".to_owned()),
        location: Location {
            path: PathBuf::from(path),
            document,
            range: None,
            line,
            column: 0,
            text: None,
        },
    }
}

#[test]
fn the_workspace_picker_asks_again_after_a_pause_and_drops_older_answers() {
    let (mut editor, doc) = editor(0);
    served(&mut editor, doc, symbol_features());
    keys(&mut editor, "space S");
    let Some(Request::WorkspaceSymbols {
        seq: first, query, ..
    }) = symbol_request(&mut editor)
    else {
        panic!("no workspace request");
    };
    assert_eq!(query, "");
    let now = Instant::now();
    keys(&mut editor, "r u");
    assert!(symbol_request(&mut editor).is_none());
    let due = editor.deadline();
    assert!(due.is_some_and(|due| due <= now + WORKSPACE_PAUSE + Duration::from_secs(1)));
    editor.tick(now + Duration::from_secs(1));
    let Some(Request::WorkspaceSymbols {
        seq: second, query, ..
    }) = symbol_request(&mut editor)
    else {
        panic!("no second request");
    };
    assert_eq!(query, "ru");
    assert!(
        editor.workspace_symbols_result(second, Ok(vec![workspace_row("run", "/w/b.rs", 4, None)]))
    );
    assert!(
        !editor.workspace_symbols_result(first, Ok(vec![workspace_row("old", "/w/c.rs", 1, None)]))
    );
    let picker = editor.picker();
    assert_eq!(picker.map(|picker| picker.items().len()), Some(1));
    assert!(picker.is_some_and(|picker| !picker.walking()));
    let cells: Vec<String> = picker
        .and_then(|picker| picker.items().get(0))
        .map_or_default(|item| {
            item.cells
                .iter()
                .map(|cell| cell.text.to_string())
                .collect()
        });
    assert_eq!(cells, ["fn ", "run", "a", "b.rs:5"]);
}

#[test]
fn ret_on_a_workspace_symbol_in_a_closed_file_opens_it() {
    let (mut editor, doc) = editor(0);
    served(&mut editor, doc, symbol_features());
    keys(&mut editor, "space S");
    let Some(Request::WorkspaceSymbols { seq, .. }) = symbol_request(&mut editor) else {
        panic!("no workspace request");
    };
    editor.workspace_symbols_result(seq, Ok(vec![workspace_row("run", "/w/b.rs", 4, None)]));
    let jumps = editor.focused_view().jumps().entries().len();
    keys(&mut editor, "ret");
    assert!(editor.picker().is_none());
    assert!(editor.take_requests().iter().any(
        |request| matches!(request, Request::Open { path, .. } if path == Path::new("/w/b.rs"))
    ));
    assert_eq!(editor.focused_view().jumps().entries().len(), jumps + 1);
    let spot = editor
        .focused_view()
        .jumps()
        .entries()
        .last()
        .map(|spot| spot.at().clone());
    assert_eq!(spot, Some(Where::Open(doc)));
}

#[test]
fn the_workspace_picker_needs_a_server_that_searches() {
    let (mut editor, doc) = editor(0);
    served(
        &mut editor,
        doc,
        ServerFeatures {
            document_symbols: true,
            ..ServerFeatures::default()
        },
    );
    keys(&mut editor, "space S");
    assert!(editor.picker().is_none());
    assert_eq!(
        editor.message(),
        Some("the language server has no workspace symbols")
    );
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

    #[test]
    fn cancelling_the_outline_leaves_the_selection_as_it_was(
        cursor in 0usize..400,
        moves in proptest::collection::vec(
            proptest::sample::select(vec![
                "down", "up", "C-n", "C-p", "pagedown", "pageup", "A-h", "A-l", "A-H", "A-L",
                "r", "n", "backspace", "@", "f",
            ]),
            0..12,
        ),
    ) {
        let (mut editor, _) = editor(cursor);
        let before = primary(&editor);
        let top = editor.focused_view().top();
        keys(&mut editor, "space s");
        let request = symbol_request(&mut editor);
        answer_syntax(&mut editor, request);
        for key in moves {
            keys(&mut editor, key);
            editor.take_requests();
        }
        keys(&mut editor, "esc");
        proptest::prop_assert!(editor.picker().is_none());
        proptest::prop_assert_eq!(primary(&editor), before);
        proptest::prop_assert_eq!(editor.focused_view().top(), top);
    }
}
