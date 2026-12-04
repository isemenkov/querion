use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_core::position::Encoding;
use querion_core::{ChangeSet, Edit, Rope, Selection, Transaction};
use querion_editor::symbols::{SymbolNode, SymbolSource};
use querion_editor::{
    Axis, BreadcrumbPart, Breadcrumbs, DocumentId, Editor, Encoding as FileEncoding, FileIcon,
    FileText, Invocation, Mode, Place, ReadOnly, Request, SYMBOLS_DEBOUNCE, ServerFeatures,
};

use crate::explorer::{answer, explorer};

const ROOT: &str = "/home/u/p";
const PATH: &str = "/home/u/p/src/a.rs";
const SOURCE: &str = "mod a {\n    struct S {\n        f: u8,\n    }\n    impl S {\n        fn new() -> Self {\n            S { f: 0 }\n        }\n    }\n}\nfn main() {}\n";

/// The char of the first `needle` in `SOURCE`.
fn at(needle: &str) -> usize {
    SOURCE.find(needle).unwrap_or_else(|| panic!("no {needle}"))
}

/// An editor with the breadcrumbs on showing `SOURCE` at `PATH`, its
/// tree parsed, the cursor at `cursor`; the requests asked so far taken.
fn editor(cursor: usize) -> (Editor, DocumentId) {
    let mut editor = Editor::with_builtin_commands();
    editor.set_directories(PathBuf::from(ROOT), PathBuf::from(ROOT));
    editor.set_home(Some(PathBuf::from("/home/u")));
    editor.set_picker_room(10, None);
    editor.set_breadcrumbs(true);
    let doc = editor.open_document(Rope::from_str(SOURCE), Some(PathBuf::from(PATH)));
    editor
        .show_document(doc)
        .unwrap_or_else(|err| panic!("{err}"));
    let view = editor.focused();
    editor
        .set_view_size(view, 30, 80)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(view, Selection::point(cursor))
        .unwrap_or_else(|err| panic!("{err}"));
    (editor, doc)
}

/// Parses the trees asked for; the symbols requests asked meanwhile.
fn asks(editor: &mut Editor) -> Vec<Request> {
    let mut kept = Vec::new();
    for request in editor.take_requests() {
        match request {
            Request::Parse {
                document,
                version,
                grammar,
                text,
                old,
            } => {
                let tree = querion_syntax::parse(grammar, &text, old.as_ref())
                    .unwrap_or_else(|| panic!("no tree"));
                assert!(editor.parse_result(document, version, tree, None).is_ok());
            }
            request @ (Request::DocumentSymbols { .. } | Request::SyntaxSymbols { .. }) => {
                kept.push(request);
            }
            _ => {}
        }
    }
    kept
}

/// The one symbols request asked for, after any parse.
fn ask(editor: &mut Editor) -> Request {
    let mut asked = asks(editor);
    if asked.is_empty() {
        asked = asks(editor);
    }
    let [request] = <[Request; 1]>::try_from(asked).unwrap_or_else(|asked| panic!("{asked:?}"));
    request
}

fn answer_tree(editor: &mut Editor, request: Request) -> bool {
    let Request::SyntaxSymbols {
        seq,
        grammar,
        tree,
        text,
        ..
    } = request
    else {
        panic!("no syntax request: {request:?}");
    };
    editor.syntax_symbols_result(seq, querion_syntax::symbols(grammar, &tree, &text))
}

fn seq_of(request: &Request) -> u64 {
    match request {
        Request::DocumentSymbols { seq, .. } | Request::SyntaxSymbols { seq, .. } => *seq,
        _ => panic!("no symbols request: {request:?}"),
    }
}

/// The server's symbols for `SOURCE`: `a` holding `S` and `new`, `main`.
fn server_nodes() -> Vec<SymbolNode> {
    let node = |name: &str, kind, start: usize, end: usize, children| SymbolNode {
        name: name.to_owned(),
        kind,
        detail: None,
        deprecated: false,
        range: (start, end),
        selection: (start, start + 1),
        children,
    };
    vec![
        node(
            "a",
            2,
            0,
            at("fn main"),
            vec![
                node("S", 23, at("    struct"), at("    impl"), vec![]),
                node("new", 6, at("        fn new"), at("    }\n}"), vec![]),
            ],
        ),
        node("main", 12, at("fn main"), SOURCE.len(), vec![]),
    ]
}

fn served(editor: &mut Editor, doc: DocumentId, symbols: bool) {
    editor
        .sync(doc, Encoding::Utf16)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_server_features(
            doc,
            ServerFeatures {
                document_symbols: symbols,
                hover: true,
                ..ServerFeatures::default()
            },
        )
        .unwrap_or_else(|err| panic!("{err}"));
}

fn crumbs(editor: &Editor) -> Breadcrumbs {
    editor
        .breadcrumbs(editor.focused())
        .unwrap_or_else(|| panic!("no breadcrumbs"))
}

fn chain(editor: &Editor) -> Vec<String> {
    crumbs(editor)
        .symbols
        .into_iter()
        .map(|crumb| crumb.name)
        .collect()
}

fn insert(editor: &mut Editor, doc: DocumentId, pos: usize, text: &str) {
    let view = editor.focused();
    let len = editor.document(doc).map_or(0, |doc| doc.text().len_chars());
    let changes = ChangeSet::from_edits(len, [Edit::insert(pos, text.to_owned())])
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
}

fn outline(editor: &mut Editor) {
    editor
        .run("symbol_picker", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
}

/// Asks for what is due once the pause after the last edit passed.
fn pause(editor: &mut Editor) {
    editor.tick(Instant::now() + SYMBOLS_DEBOUNCE);
}

fn move_to(editor: &mut Editor, pos: usize) {
    let view = editor.focused();
    editor
        .set_selection(view, Selection::point(pos))
        .unwrap_or_else(|err| panic!("{err}"));
}

#[test]
fn a_shown_document_asks_its_tree_once() {
    let (mut editor, _) = editor(at("f: u8"));
    let request = ask(&mut editor);
    assert!(matches!(request, Request::SyntaxSymbols { .. }));
    assert_eq!(asks(&mut editor).len(), 0);
    assert!(answer_tree(&mut editor, request));
    assert_eq!(chain(&editor), ["a", "S", "f"]);
    assert_eq!(asks(&mut editor).len(), 0);
    pause(&mut editor);
    assert_eq!(asks(&mut editor).len(), 0);
}

#[test]
fn nothing_is_asked_with_the_breadcrumbs_off_or_for_a_hidden_document() {
    let (mut editor, doc) = editor(0);
    editor.set_breadcrumbs(false);
    assert_eq!(asks(&mut editor).len(), 0);
    assert_eq!(asks(&mut editor).len(), 0);
    let hidden = editor.open_document(
        Rope::from_str("fn b() {}\n"),
        Some(PathBuf::from("/home/u/p/b.rs")),
    );
    editor.set_breadcrumbs(true);
    let request = ask(&mut editor);
    assert!(matches!(
        request,
        Request::SyntaxSymbols { document, .. } if document == doc
    ));
    assert_ne!(hidden, doc);
}

#[test]
fn edits_ask_again_once_typing_pauses() {
    let (mut editor, doc) = editor(at("f: u8"));
    let request = ask(&mut editor);
    answer_tree(&mut editor, request);
    let start = Instant::now();
    insert(&mut editor, doc, at("f: u8"), "g: u8, ");
    assert_eq!(asks(&mut editor).len(), 0);
    assert!(
        editor
            .deadline()
            .is_some_and(|due| due <= Instant::now() + SYMBOLS_DEBOUNCE)
    );
    editor.tick(start);
    assert_eq!(asks(&mut editor).len(), 0);
    pause(&mut editor);
    let request = ask(&mut editor);
    assert!(answer_tree(&mut editor, request));
    move_to(&mut editor, at("f: u8") + 1);
    assert_eq!(chain(&editor), ["a", "S", "g"]);
    pause(&mut editor);
    assert_eq!(asks(&mut editor).len(), 0);
}

#[test]
fn one_request_is_out_and_a_newer_text_asks_when_it_lands() {
    let (mut editor, doc) = editor(at("f: u8"));
    let first = ask(&mut editor);
    answer_tree(&mut editor, first);
    insert(&mut editor, doc, 0, "// one\n");
    asks(&mut editor);
    pause(&mut editor);
    let old = ask(&mut editor);
    insert(&mut editor, doc, 0, "// two\n");
    assert_eq!(asks(&mut editor).len(), 0);
    pause(&mut editor);
    assert_eq!(asks(&mut editor).len(), 0);
    assert!(answer_tree(&mut editor, old));
    assert_eq!(chain(&editor), ["a", "S", "f"]);
    let again = ask(&mut editor);
    assert!(answer_tree(&mut editor, again));
    assert_eq!(chain(&editor), ["a", "S", "f"]);
}

#[test]
fn the_ranges_follow_every_edit_before_the_answer() {
    let (mut editor, doc) = editor(at("f: u8"));
    let request = ask(&mut editor);
    answer_tree(&mut editor, request);
    let top = "// top\n".len();
    insert(&mut editor, doc, 0, "// top\n");
    move_to(&mut editor, at("f: u8") + top);
    assert_eq!(chain(&editor), ["a", "S", "f"]);
    move_to(&mut editor, 2);
    assert_eq!(chain(&editor), Vec::<String>::new());
    insert(&mut editor, doc, at("fn new") + top, "x");
    move_to(&mut editor, at("fn new") + top);
    assert_eq!(chain(&editor), ["a", "impl S"]);
    move_to(&mut editor, at("fn new") + top + 1);
    assert_eq!(chain(&editor), ["a", "impl S", "new"]);
    let view = editor.focused();
    let len = editor.document(doc).map_or(0, |doc| doc.text().len_chars());
    let (from, to) = (at("struct S") + top, at("    impl") + top);
    let changes =
        ChangeSet::from_edits(len, [Edit::delete(from, to)]).unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    move_to(&mut editor, from);
    assert_eq!(chain(&editor), ["a"]);
    move_to(&mut editor, from + 4);
    assert_eq!(chain(&editor), ["a", "impl S"]);
}

#[test]
fn the_server_answers_and_an_empty_or_failed_answer_asks_the_tree() {
    let (mut editor, doc) = editor(at("f: u8"));
    let tree = ask(&mut editor);
    served(&mut editor, doc, true);
    assert!(!answer_tree(&mut editor, tree));
    let request = ask(&mut editor);
    assert!(matches!(request, Request::DocumentSymbols { .. }));
    assert!(editor.document_symbols_result(seq_of(&request), Ok(Vec::new())));
    let fallback = ask(&mut editor);
    assert!(matches!(fallback, Request::SyntaxSymbols { .. }));
    assert!(answer_tree(&mut editor, fallback));
    assert_eq!(chain(&editor), ["a", "S", "f"]);
    insert(&mut editor, doc, 0, "// x\n");
    asks(&mut editor);
    pause(&mut editor);
    let request = ask(&mut editor);
    assert!(matches!(request, Request::DocumentSymbols { .. }));
    assert!(editor.document_symbols_result(seq_of(&request), Err("broken".into())));
    let fallback = ask(&mut editor);
    assert!(answer_tree(&mut editor, fallback));
    assert_eq!(chain(&editor), ["a", "S", "f"]);
}

#[test]
fn a_server_answer_to_the_trees_ask_is_dropped() {
    let (mut editor, _) = editor(at("f: u8"));
    let request = ask(&mut editor);
    assert!(matches!(request, Request::SyntaxSymbols { .. }));
    assert!(!editor.document_symbols_result(seq_of(&request), Ok(server_nodes())));
    assert_eq!(chain(&editor), Vec::<String>::new());
    assert!(answer_tree(&mut editor, request));
    assert_eq!(chain(&editor), ["a", "S", "f"]);
}

#[test]
fn the_setting_reads_back() {
    let (mut editor, _) = editor(0);
    assert!(editor.breadcrumbs_on());
    editor.set_breadcrumbs(false);
    assert!(!editor.breadcrumbs_on());
}

#[test]
fn a_server_answer_replaces_the_trees() {
    let (mut editor, doc) = editor(at("fn new"));
    served(&mut editor, doc, true);
    let request = ask(&mut editor);
    assert!(editor.document_symbols_result(seq_of(&request), Ok(server_nodes())));
    assert_eq!(chain(&editor), ["a", "new"]);
    assert_eq!(crumbs(&editor).symbols[1].kind, 6);
}

#[test]
fn an_empty_tree_answer_empties_the_chain() {
    let (mut editor, _) = editor(at("f: u8"));
    let request = ask(&mut editor);
    let Request::SyntaxSymbols { seq, .. } = request else {
        panic!("{request:?}");
    };
    assert!(editor.syntax_symbols_result(seq, Vec::new()));
    assert_eq!(chain(&editor), Vec::<String>::new());
}

#[test]
fn answers_for_a_closed_document_or_an_unknown_ask_are_dropped() {
    let (mut editor, doc) = editor(0);
    let request = ask(&mut editor);
    let other = editor.open_document(Rope::from_str("x\n"), None);
    editor
        .show_document(other)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .close_document(doc)
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(!answer_tree(&mut editor, request));
    assert!(!editor.document_symbols_result(9999, Ok(server_nodes())));
}

#[test]
fn every_view_has_its_own_chain_and_windows_share_the_symbols() {
    let (mut editor, _) = editor(at("f: u8"));
    let request = ask(&mut editor);
    answer_tree(&mut editor, request);
    let first = editor.focused();
    editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    let second = editor.focused();
    move_to(&mut editor, at("fn main") + 3);
    let names = |view| -> Vec<String> {
        editor
            .breadcrumbs(view)
            .map_or_default(|crumbs| crumbs.symbols.into_iter().map(|crumb| crumb.name).collect())
    };
    assert_eq!(names(first), ["a", "S", "f"]);
    assert_eq!(names(second), ["main"]);
    let window = editor.new_window();
    editor
        .activate(window)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(asks(&mut editor).len(), 0);
    assert_eq!(chain(&editor), ["main"]);
}

#[test]
fn the_outline_opens_from_fresh_symbols_and_feeds_them() {
    let (mut editor, doc) = editor(at("f: u8"));
    let request = ask(&mut editor);
    answer_tree(&mut editor, request);
    outline(&mut editor);
    assert_eq!(asks(&mut editor).len(), 0);
    let shown = editor.picker().and_then(|picker| {
        picker
            .outline()
            .map(|outline| (outline.len(), outline.source()))
    });
    assert_eq!(shown, Some((6, Some(SymbolSource::Syntax))));
    editor.close_picker();
    insert(&mut editor, doc, 0, "// x\n");
    asks(&mut editor);
    outline(&mut editor);
    let request = ask(&mut editor);
    assert!(answer_tree(&mut editor, request));
    editor.close_picker();
    assert_eq!(asks(&mut editor).len(), 0);
    pause(&mut editor);
    assert_eq!(asks(&mut editor).len(), 0);
    served(&mut editor, doc, true);
    asks(&mut editor);
    outline(&mut editor);
    let request = ask(&mut editor);
    assert!(matches!(request, Request::DocumentSymbols { .. }));
}

#[test]
fn the_path_starts_at_the_root_home_or_slash_with_its_marks() {
    let (mut editor, doc) = editor(0);
    let shown = crumbs(&editor);
    let dirs: Vec<&str> = shown.dirs.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(dirs, ["src"]);
    assert_eq!(shown.dirs[0].1, Path::new("/home/u/p/src"));
    assert_eq!(shown.file, "a.rs");
    assert_eq!(shown.icon, Some(FileIcon::Rust));
    assert!(!shown.modified && !shown.read_only);
    insert(&mut editor, doc, 0, "x");
    assert!(crumbs(&editor).modified);
    let home = editor.open_document(Rope::new(), Some(PathBuf::from("/home/u/.config/g.toml")));
    editor
        .show_document(home)
        .unwrap_or_else(|err| panic!("{err}"));
    let dirs: Vec<String> = crumbs(&editor)
        .dirs
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(dirs, ["~", ".config"]);
    let file = FileText {
        text: Rope::from_str("x"),
        encoding: FileEncoding::Utf8,
        read_only: Some(ReadOnly::Binary),
    };
    editor.open_file(PathBuf::from("/etc/hosts"), file, Place::Focused);
    let shown = crumbs(&editor);
    let dirs: Vec<&str> = shown.dirs.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(dirs, ["/", "etc"]);
    assert!(shown.read_only);
    assert_eq!(shown.icon, Some(FileIcon::File));
    let scratch = editor.open_document(Rope::new(), None);
    editor
        .show_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    let shown = crumbs(&editor);
    assert_eq!(
        (shown.dirs.len(), shown.file.as_str(), shown.icon),
        (0, "[scratch]", None)
    );
}

#[test]
fn a_symbol_click_opens_the_outline_on_it() {
    let (mut editor, _) = editor(at("f: u8"));
    let request = ask(&mut editor);
    answer_tree(&mut editor, request);
    let view = editor.focused();
    assert_eq!(
        editor.click_breadcrumb(view, BreadcrumbPart::Symbol(1), Instant::now()),
        Ok(true)
    );
    let picker = editor.picker().unwrap_or_else(|| panic!("no outline"));
    let selected = picker
        .selected_item()
        .map(|item| item.cells[3].text.to_string());
    assert_eq!(selected.as_deref(), Some("S"));
    assert_eq!(
        editor.click_breadcrumb(view, BreadcrumbPart::Symbol(0), Instant::now()),
        Ok(false)
    );
}

#[test]
fn a_click_in_insert_mode_leaves_it_and_focuses_the_view() {
    let (mut editor, _) = editor(at("f: u8"));
    let request = ask(&mut editor);
    answer_tree(&mut editor, request);
    let first = editor.focused();
    editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_mode(Mode::Insert);
    assert_eq!(
        editor.click_breadcrumb(first, BreadcrumbPart::Symbol(2), Instant::now()),
        Ok(true)
    );
    assert_eq!(editor.mode(), Mode::Normal);
    assert_eq!(editor.focused(), first);
    let selected = editor
        .picker()
        .and_then(|picker| picker.selected_item())
        .map(|item| item.cells[3].text.to_string());
    assert_eq!(selected.as_deref(), Some("f"));
}

#[test]
fn file_and_directory_clicks_open_the_explorer_on_the_next_part() {
    let (mut editor, _) = editor(0);
    let view = editor.focused();
    assert_eq!(
        editor.click_breadcrumb(view, BreadcrumbPart::File, Instant::now()),
        Ok(true)
    );
    assert_eq!(
        answer(&mut editor, &["a.rs", "b.rs"]),
        Path::new("/home/u/p/src")
    );
    assert_eq!(
        explorer(&editor)
            .selected_path()
            .map(|(path, _)| path.to_path_buf()),
        Some(PathBuf::from(PATH))
    );
    editor.close_explorer();
    let deep = editor.open_document(Rope::new(), Some(PathBuf::from("/home/u/p/src/ui/x/b.rs")));
    editor
        .show_document(deep)
        .unwrap_or_else(|err| panic!("{err}"));
    asks(&mut editor);
    let view = editor.focused();
    assert_eq!(
        editor.click_breadcrumb(view, BreadcrumbPart::Dir(1), Instant::now()),
        Ok(true)
    );
    assert_eq!(
        answer(&mut editor, &["w/", "x/"]),
        Path::new("/home/u/p/src/ui")
    );
    assert_eq!(
        explorer(&editor)
            .selected_path()
            .map(|(path, _)| path.to_path_buf()),
        Some(PathBuf::from("/home/u/p/src/ui/x"))
    );
    editor.close_explorer();
    assert_eq!(
        editor.click_breadcrumb(view, BreadcrumbPart::Dir(2), Instant::now()),
        Ok(true)
    );
    assert_eq!(
        answer(&mut editor, &["a.rs", "b.rs"]),
        Path::new("/home/u/p/src/ui/x")
    );
    assert_eq!(
        explorer(&editor)
            .selected_path()
            .map(|(path, _)| path.to_path_buf()),
        Some(PathBuf::from("/home/u/p/src/ui/x/b.rs"))
    );
}
