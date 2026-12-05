use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::common::keys;
use crate::picker::{editor, listed, open};
use querion_core::Rope;
use querion_editor::{
    Editor, Grammar, PREVIEW_PARSE_BYTES, PickerId, PreviewBody, PreviewFile, Request, Syntax,
};

/// The preview reads asked for, as `(picker, generation, path, grammar)`.
fn previews(editor: &mut Editor) -> Vec<(PickerId, u64, PathBuf, Option<Grammar>)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Preview {
                picker,
                generation,
                path,
                grammar,
            } => Some((picker, generation, path, grammar)),
            _ => None,
        })
        .collect()
}

fn text(body: &str) -> PreviewFile {
    PreviewFile::Text {
        text: Rope::from_str(body),
        syntax: None,
    }
}

/// The preview's title and its text lines from the top, or its message.
fn shown(editor: &Editor) -> Option<(String, String)> {
    let pane = editor.picker_preview()?;
    let body = match pane.body {
        PreviewBody::Text { text, top, .. } => text.slice(text.line_to_char(top)..).to_string(),
        PreviewBody::Plain(text) => text,
        PreviewBody::Message(message) => format!("! {message}"),
        PreviewBody::Loading => "…".to_owned(),
    };
    Some((pane.title, body))
}

fn roomy() -> Editor {
    let mut editor = editor();
    editor.set_languages(querion_config::Languages::builtin());
    editor.set_picker_room(10, Some(9));
    editor
}

#[test]
fn an_open_document_previews_its_unsaved_text_and_the_spot_range() {
    let mut editor = roomy();
    open(&mut editor, "/w/a.sql", "one\ntwo\nthree\n");
    keys(&mut editor, "j i X esc");
    keys(&mut editor, "space b");
    assert_eq!(
        shown(&editor),
        Some(("a.sql:2".to_owned(), "one\nXtwo\nthree\n".to_owned()))
    );
    assert_eq!(previews(&mut editor), []);
    keys(&mut editor, "esc g e space j");
    let pane = editor
        .picker_preview()
        .unwrap_or_else(|| panic!("no preview"));
    let PreviewBody::Text { line, range, .. } = pane.body else {
        panic!("{:?}", pane.body);
    };
    assert_eq!((line, range), (1, Some(5..6)));
}

#[test]
fn a_closed_file_is_asked_once_and_kept() {
    let mut editor = roomy();
    let picker = listed(&mut editor, &["a.sql", "b.txt"], true);
    let asked = previews(&mut editor);
    assert_eq!(
        asked,
        [(picker, 1, PathBuf::from("/w/a.sql"), Some(Grammar::Sql))]
    );
    assert_eq!(shown(&editor), Some(("a.sql:1".to_owned(), "…".to_owned())));
    assert_eq!(previews(&mut editor), []);
    keys(&mut editor, "down");
    let asked = previews(&mut editor);
    assert_eq!(asked, [(picker, 2, PathBuf::from("/w/b.txt"), None)]);
    assert!(!editor.preview_result(picker, 1, PathBuf::from("/w/a.sql"), text("old")));
    assert!(editor.preview_result(picker, 2, PathBuf::from("/w/b.txt"), text("bee\n")));
    assert_eq!(
        shown(&editor),
        Some(("b.txt:1".to_owned(), "bee\n".to_owned()))
    );
    keys(&mut editor, "up");
    let asked = previews(&mut editor);
    assert_eq!(asked.len(), 1);
    assert!(editor.preview_result(picker, asked[0].1, PathBuf::from("/w/a.sql"), text("fn a")));
    keys(&mut editor, "down");
    assert_eq!(previews(&mut editor), []);
    assert_eq!(
        shown(&editor),
        Some(("b.txt:1".to_owned(), "bee\n".to_owned()))
    );
    keys(&mut editor, "up");
    assert_eq!(previews(&mut editor), []);
    let message = PreviewFile::Message("binary file".to_owned());
    keys(&mut editor, "esc");
    let picker = listed(&mut editor, &["bin"], true);
    let asked = previews(&mut editor);
    assert!(editor.preview_result(picker, asked[0].1, PathBuf::from("/w/bin"), message));
    assert_eq!(
        shown(&editor),
        Some(("bin:1".to_owned(), "! binary file".to_owned()))
    );
}

#[test]
fn an_answer_for_a_closed_picker_is_dropped() {
    let mut editor = roomy();
    let picker = listed(&mut editor, &["a.sql"], true);
    let asked = previews(&mut editor);
    keys(&mut editor, "esc");
    assert!(!editor.preview_result(picker, asked[0].1, PathBuf::from("/w/a.sql"), text("x")));
}

#[test]
fn the_preview_scroll_resets_on_a_new_selection() {
    let mut editor = roomy();
    let body: String = (0..40).fold(String::new(), |mut body, n| {
        let _ = writeln!(body, "line {n}");
        body
    });
    open(&mut editor, "/w/a.sql", &body);
    open(&mut editor, "/w/b.sql", &body);
    keys(&mut editor, "space b");
    let top = |editor: &Editor| match editor.picker_preview().map(|pane| pane.body) {
        Some(PreviewBody::Text { top, .. }) => top,
        _ => usize::MAX,
    };
    assert_eq!(top(&editor), 0);
    keys(&mut editor, "S-down S-down");
    assert_eq!(top(&editor), 2);
    keys(&mut editor, "S-pagedown");
    assert_eq!(top(&editor), 11);
    keys(&mut editor, "S-pageup S-up S-up S-up S-up");
    assert_eq!(top(&editor), 0);
    keys(&mut editor, "S-down down");
    assert_eq!(top(&editor), 0);
    keys(&mut editor, "up");
    assert_eq!(top(&editor), 1);
}

#[test]
fn without_the_preview_nothing_is_read() {
    let mut editor = roomy();
    editor.set_picker_preview(false);
    listed(&mut editor, &["a.sql"], true);
    assert_eq!(previews(&mut editor), []);
    assert!(editor.picker_preview().is_none());
    keys(&mut editor, "A-p");
    assert_eq!(previews(&mut editor).len(), 1);
    keys(&mut editor, "A-p");
    assert!(editor.picker_preview().is_none());
    let mut narrow = crate::picker::editor();
    narrow.set_picker_room(10, None);
    listed(&mut narrow, &["a.sql"], true);
    assert_eq!(previews(&mut narrow), []);
}

#[test]
fn the_palette_previews_the_doc_and_connections_none() {
    let mut editor = roomy();
    keys(&mut editor, "space ?");
    crate::picker::type_text(&mut editor, "command_palette");
    crate::picker::answer(&mut editor);
    assert_eq!(
        shown(&editor),
        Some((
            "command_palette".to_owned(),
            "Open the command palette.\n\nkeys: space ?".to_owned()
        ))
    );
    keys(&mut editor, "esc space q c");
    assert!(editor.picker_preview().is_none());
    assert!(!editor.picker_shows_preview());
}

/// The colors asked for, as `(picker, generation, path, text)`.
fn colors_asked(requests: &[Request]) -> Vec<(PickerId, u64, PathBuf, String)> {
    requests
        .iter()
        .filter_map(|request| match request {
            Request::PreviewColors {
                picker,
                generation,
                path,
                grammar: Grammar::Sql,
                text,
            } => Some((*picker, *generation, path.clone(), text.to_string())),
            _ => None,
        })
        .collect()
}

fn colored(editor: &Editor) -> Option<bool> {
    match editor.picker_preview()?.body {
        PreviewBody::Text { syntax, .. } => Some(syntax.is_some()),
        _ => None,
    }
}

fn sql() -> Syntax {
    Syntax::new(Grammar::Sql)
}

#[test]
fn plain_text_shows_at_once_and_its_colors_follow() {
    let mut editor = roomy();
    let picker = listed(&mut editor, &["a.sql", "b.sql"], true);
    let a = PathBuf::from("/w/a.sql");
    let asked = previews(&mut editor);
    assert!(editor.preview_result(picker, asked[0].1, a.clone(), text("fn a")));
    assert_eq!(colored(&editor), Some(false));
    assert!(!editor.preview_colors(picker, asked[0].1 - 1, &a, Some(sql())));
    assert!(!editor.preview_colors(picker, asked[0].1, Path::new("/w/b.sql"), Some(sql())));
    assert!(editor.preview_colors(picker, asked[0].1, &a, Some(sql())));
    assert_eq!(colored(&editor), Some(true));
    assert!(!editor.preview_colors(picker, asked[0].1, &a, Some(sql())));
    keys(&mut editor, "down up");
    let requests = editor.take_requests();
    assert_eq!(colors_asked(&requests), []);
}

#[test]
fn a_stopped_parse_is_asked_again_on_coming_back() {
    let mut editor = roomy();
    let picker = listed(&mut editor, &["a.sql", "b.txt"], true);
    let a = PathBuf::from("/w/a.sql");
    let asked = previews(&mut editor);
    assert!(editor.preview_result(picker, asked[0].1, a.clone(), text("fn a")));
    keys(&mut editor, "down");
    let b = previews(&mut editor);
    assert!(!editor.preview_colors(picker, asked[0].1, &a, None));
    assert!(editor.preview_result(picker, b[0].1, PathBuf::from("/w/b.txt"), text("bee")));
    keys(&mut editor, "up");
    let again = colors_asked(&editor.take_requests());
    assert_eq!(again, [(picker, b[0].1 + 1, a.clone(), "fn a".to_owned())]);
    assert_eq!(colored(&editor), Some(false));
    keys(&mut editor, "down up");
    assert_eq!(colors_asked(&editor.take_requests()), []);
    assert!(editor.preview_colors(picker, again[0].1, &a, Some(sql())));
    assert_eq!(colored(&editor), Some(true));
}

#[test]
fn files_without_colors_never_ask_for_them() {
    let mut editor = roomy();
    let picker = listed(&mut editor, &["a.sql", "b.txt", "bin.sql"], true);
    let big = "x".repeat(PREVIEW_PARSE_BYTES + 1);
    let mut answers = vec![
        text(&big),
        text("bee"),
        PreviewFile::Message("binary file".to_owned()),
    ];
    let paths = ["/w/a.sql", "/w/b.txt", "/w/bin.sql"];
    for path in paths {
        let asked = previews(&mut editor);
        let file = answers.remove(0);
        assert!(editor.preview_result(picker, asked[0].1, PathBuf::from(path), file));
        assert!(!editor.preview_colors(picker, asked[0].1, Path::new(path), Some(sql())));
        keys(&mut editor, "down");
    }
    keys(&mut editor, "up up up");
    assert_eq!(colors_asked(&editor.take_requests()), []);
}

#[test]
fn closing_the_picker_drops_the_colors_asked() {
    let mut editor = roomy();
    let picker = listed(&mut editor, &["a.sql"], true);
    let a = PathBuf::from("/w/a.sql");
    let asked = previews(&mut editor);
    assert!(editor.preview_result(picker, asked[0].1, a.clone(), text("fn a")));
    keys(&mut editor, "esc");
    assert!(!editor.preview_colors(picker, asked[0].1, &a, Some(sql())));
    assert!(editor.picker_preview().is_none());
}
