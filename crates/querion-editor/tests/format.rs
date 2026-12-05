use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use querion_config::{Key, KeyCode, KeymapFile, Languages, keymap};
use querion_core::{ChangeSet, Rope, Selection};
use querion_editor::{
    DocumentId, Editor, FORMAT_SAVE_WAIT, FormatSource, KeyPress, Keymap, Request,
};

const A: &str = "/w/a.sql";

fn languages(entry: &str) -> Languages {
    let user = Languages::parse(
        &format!(
            "[[language]]\nname = \"sql\"\ngrammar = \"sql\"\nfile-types = [\"sql\"]\n{entry}"
        ),
        Path::new("languages.toml"),
        &["sql"],
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    Languages::builtin().merged(&user)
}

const FORMATTER: &str = "formatter = { command = \"pg_format\", args = [\"%{path}\"] }\n";

/// An editor with the default keys and `languages`, showing `text` at
/// `/w/a.sql` with the cursor at the start.
fn editor_with(text: &str, languages: Languages) -> (Editor, DocumentId) {
    let mut editor = Editor::with_builtin_commands();
    let keys = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    editor.set_keymap(keys);
    editor.set_directories(PathBuf::from("/w"), PathBuf::from("/w"));
    editor.set_languages(languages);
    let doc = editor.open_document(Rope::from_str(text), Some(PathBuf::from(A)));
    editor
        .show_document(doc)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(editor.focused(), Selection::point(0))
        .unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
    (editor, doc)
}

fn formatted(text: &str) -> (Editor, DocumentId) {
    editor_with(text, languages(FORMATTER))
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

fn format_request(requests: Vec<Request>) -> Option<(DocumentId, u64, String, FormatSource)> {
    requests.into_iter().find_map(|request| match request {
        Request::Format {
            document,
            seq,
            text,
            source,
            ..
        } => Some((document, seq, text.to_string(), source)),
        _ => None,
    })
}

fn format_asked(editor: &mut Editor) -> (DocumentId, u64, String, FormatSource) {
    format_request(editor.take_requests()).unwrap_or_else(|| panic!("no format"))
}

fn change_of(old: &str, new: &str) -> ChangeSet {
    querion_core::diff::diff(old, new)
}

#[test]
fn write_all_saves_modified_documents_with_a_file() {
    let (mut editor, a) = formatted("select 1;\n");
    let b = editor.open_document(Rope::from_str("b\n"), Some(PathBuf::from("/w/b.sql")));
    let scratch = editor.open_document(Rope::from_str(""), None);
    for doc in [a, b, scratch] {
        editor.show_document(doc).ok();
        keys(&mut editor, "i");
        typed(&mut editor, "s");
        keys(&mut editor, "esc");
    }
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
    assert_eq!(editor.message(), Some("1 document not saved: [scratch]"));
    editor
        .run_typed("write-all!", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(
        saves(&editor.take_requests())
            .iter()
            .all(|(_, _, force)| *force)
    );
}

#[test]
fn format_runs_the_formatter_and_applies_the_change_as_one_step() {
    let (mut editor, a) = formatted("select 1 ;\n");
    editor
        .run_typed("format", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let (document, seq, text, source) = format_asked(&mut editor);
    assert_eq!(document, a);
    assert_eq!(text, "select 1 ;\n");
    assert_eq!(
        source,
        FormatSource::External {
            command: "pg_format".to_owned(),
            args: vec![A.to_owned()],
            dir: PathBuf::from("/w"),
        }
    );
    assert!(editor.format_result(a, seq, Ok(change_of(&text, "SELECT 1;\n")), Instant::now()));
    assert_eq!(text_of(&editor, a), "SELECT 1;\n");
    let view = editor.focused();
    assert_eq!(editor.undo(view), Ok(true));
    assert_eq!(text_of(&editor, a), "select 1 ;\n");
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
    editor
        .set_selection(editor.focused(), Selection::point(0))
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "i");
    typed(&mut editor, "z");
    keys(&mut editor, "esc");
    editor.format_result(a, seq, Ok(change_of(&text, "y\n")), Instant::now());
    assert_eq!(
        editor.message(),
        Some("not formatted: the document changed")
    );
    assert_eq!(text_of(&editor, a), "zSELECT 1;\n");
    editor.run_typed("format", Instant::now()).ok();
    let (_, seq, _, _) = format_asked(&mut editor);
    editor.format_result(a, seq, Err("pg_format failed: bad".into()), Instant::now());
    assert_eq!(editor.message(), Some("pg_format failed: bad"));
}

#[test]
fn without_a_formatter_format_says_so() {
    let (mut editor, _) = editor_with("select 1;\n", languages(""));
    editor.run_typed("format", Instant::now()).ok();
    assert_eq!(editor.message(), Some("no formatter for this file"));
    let mut editor = Editor::with_builtin_commands();
    editor.set_languages(languages(FORMATTER));
    editor.run_typed("format", Instant::now()).ok();
    assert_eq!(editor.message(), Some("no formatter for this file"));
}

#[test]
fn format_on_save_holds_the_save_until_the_format_lands() {
    let (mut editor, a) = formatted("select 1 ;\n");
    editor.set_auto_format(true);
    keys(&mut editor, "C-s");
    let requests = editor.take_requests();
    assert_eq!(saves(&requests), []);
    let (_, seq, text, _) = format_request(requests).unwrap_or_else(|| panic!("no format"));
    editor.format_result(a, seq, Ok(change_of(&text, "SELECT 1;\n")), Instant::now());
    assert_eq!(
        saves(&editor.take_requests()),
        [(a, "SELECT 1;\n".to_owned(), false)]
    );
    keys(&mut editor, "C-s");
    let (_, seq, _, _) = format_asked(&mut editor);
    editor.format_result(a, seq, Err("pg_format failed: bad".into()), Instant::now());
    assert_eq!(
        saves(&editor.take_requests()),
        [(a, "SELECT 1;\n".to_owned(), false)]
    );
    assert_eq!(editor.message(), Some("pg_format failed: bad"));
    keys(&mut editor, "C-s");
    let (_, seq, text, _) = format_asked(&mut editor);
    keys(&mut editor, "i");
    typed(&mut editor, "x");
    keys(&mut editor, "esc");
    editor.take_requests();
    editor.format_result(a, seq, Ok(change_of(&text, "q\n")), Instant::now());
    assert_eq!(
        saves(&editor.take_requests()),
        [(a, "SELECT 1;\n".to_owned(), false)]
    );
    assert_eq!(
        editor.message(),
        Some("not formatted: the document changed")
    );
}

#[test]
fn a_save_gives_up_on_formatting_after_the_wait() {
    let (mut editor, a) = formatted("select 1 ;\n");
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
        [(a, "select 1 ;\n".to_owned(), false)]
    );
    assert_eq!(
        editor.message(),
        Some("not formatted: the formatter did not answer in time")
    );
    assert!(!editor.format_result(a, seq, Ok(change_of("select 1 ;\n", "x\n")), now));
    assert_eq!(text_of(&editor, a), "select 1 ;\n");
}

#[test]
fn quitting_with_save_waits_for_held_saves() {
    let (mut editor, a) = formatted("select 1 ;\n");
    editor.set_auto_format(true);
    keys(&mut editor, "i");
    typed(&mut editor, "x");
    keys(&mut editor, "esc");
    editor.take_requests();
    editor.run_typed("quit-all", Instant::now()).ok();
    keys(&mut editor, "y");
    let requests = editor.take_requests();
    assert!(!requests.iter().any(|r| matches!(r, Request::Quit { .. })));
    let (_, seq, text, _) = format_request(requests).unwrap_or_else(|| panic!("no format"));
    editor.format_result(a, seq, Ok(change_of(&text, "xSELECT 1;\n")), Instant::now());
    let requests = editor.take_requests();
    assert_eq!(saves(&requests), [(a, "xSELECT 1;\n".to_owned(), false)]);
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
        let (mut editor, _) = editor_with("select 1;\n", languages(&format!("{FORMATTER}{entry}")));
        editor.set_auto_format(global);
        keys(&mut editor, "C-s");
        let requests = editor.take_requests();
        let formatted = requests.iter().any(|r| matches!(r, Request::Format { .. }));
        assert_eq!(formatted, formats, "{entry:?} {global}");
        assert_eq!(saves(&requests).is_empty(), formats, "{entry:?} {global}");
    }
    let (mut editor, _) = editor_with("select 1;\n", languages(""));
    editor.set_auto_format(true);
    keys(&mut editor, "C-s");
    assert_eq!(saves(&editor.take_requests()).len(), 1);
}
