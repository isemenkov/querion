#[allow(dead_code)]
mod common;

use std::path::PathBuf;
use std::time::Instant;

use common::{run, setup};
use glyph_config::keymap::{self, KeymapFile};
use glyph_config::{Key, KeyCode};
use glyph_core::{ChangeSet, Edit, Rope};
use glyph_editor::{
    Editor, EditorError, Encoding, FileText, KeyPress, Keymap, Mode, Place, PromptKind, ReadOnly,
    Request,
};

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

fn key(editor: &mut Editor, text: &str) {
    let key = Key::parse(text).unwrap_or_else(|err| panic!("{err}"));
    let press = KeyPress {
        key,
        fallback: None,
        text: match key.code {
            KeyCode::Char(c) if key.mods.is_empty() => Some(c.to_string()),
            _ => None,
        },
    };
    editor
        .key(&press, Instant::now())
        .unwrap_or_else(|err| panic!("{text}: {err}"));
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

fn kind(editor: &Editor) -> Option<PromptKind> {
    editor.prompt().map(|prompt| prompt.kind().clone())
}

fn replace_all(old: &str, new: &str) -> ChangeSet {
    let len = old.chars().count();
    ChangeSet::from_edits(len, [Edit::replace(0, len, new)]).unwrap_or_else(|err| panic!("{err}"))
}

fn text(editor: &Editor) -> String {
    editor.focused_document().text().to_string()
}

#[test]
fn the_offer_opens_the_prompt_with_the_names() {
    let mut editor = editor();
    editor.set_message("old");
    editor.offer_recovery(&names(&["a.txt", "b.txt", "[scratch]"]));
    assert_eq!(kind(&editor), Some(PromptKind::Recover));
    assert_eq!(
        editor.prompt().map(|prompt| prompt.label().to_owned()),
        Some(
            "3 unsaved documents from a crash: a.txt and 2 more. Restore? y/n, esc later"
                .to_owned()
        )
    );
    assert_eq!(editor.message(), None);
    editor.close_prompt();
    editor.offer_recovery(&names(&["a.txt"]));
    assert_eq!(
        editor.prompt().map(|prompt| prompt.label().to_owned()),
        Some("1 unsaved document from a crash: a.txt. Restore? y/n, esc later".to_owned())
    );
}

#[test]
fn the_offer_waits_behind_an_open_command_line() {
    let mut editor = editor();
    key(&mut editor, ":");
    key(&mut editor, "w");
    editor.offer_recovery(&names(&["a.txt"]));
    assert_eq!(kind(&editor), Some(PromptKind::Command));
    assert_eq!(
        editor.prompt().map(|p| p.input().to_owned()).as_deref(),
        Some("w")
    );
    key(&mut editor, "esc");
    assert_eq!(kind(&editor), Some(PromptKind::Recover));
}

#[test]
fn the_offer_waits_for_close_prompt() {
    let mut editor = editor();
    key(&mut editor, ":");
    editor.offer_recovery(&names(&["a.txt"]));
    editor.close_prompt();
    assert_eq!(kind(&editor), Some(PromptKind::Recover));
}

#[test]
fn an_empty_offer_says_nothing_to_recover() {
    let mut editor = editor();
    editor.offer_recovery(&[]);
    assert_eq!(kind(&editor), None);
    assert_eq!(editor.message(), Some("nothing to recover"));
}

#[test]
fn y_restores_n_discards_esc_keeps() {
    for (answer, requests) in [
        ("y", vec![Request::Recover { restore: true }]),
        ("n", vec![Request::Recover { restore: false }]),
        ("esc", vec![]),
        ("C-c", vec![]),
    ] {
        let mut editor = editor();
        editor.offer_recovery(&names(&["a.txt"]));
        key(&mut editor, answer);
        assert_eq!(kind(&editor), None, "{answer}");
        assert_eq!(editor.take_requests(), requests, "{answer}");
    }
}

#[test]
fn other_keys_leave_the_offer_open() {
    let mut editor = editor();
    let before = text(&editor);
    editor.offer_recovery(&names(&["a.txt"]));
    for other in ["x", "i", "Y", "C-y", "ret", ":"] {
        key(&mut editor, other);
        assert_eq!(kind(&editor), Some(PromptKind::Recover), "{other}");
    }
    assert_eq!(editor.take_requests(), []);
    assert_eq!(editor.mode(), Mode::Normal);
    assert_eq!(text(&editor), before);
}

#[test]
fn recover_asks_for_a_scan() {
    let mut editor = editor();
    assert_eq!(editor.run_typed("recover", Instant::now()), Ok(()));
    assert_eq!(editor.take_requests(), [Request::ScanRecovery]);
    assert_eq!(
        editor.run_typed("recover!", Instant::now()),
        Err(EditorError::UnknownCommand("recover!".to_owned()))
    );
    assert_eq!(
        editor.run_typed("recover a", Instant::now()),
        Err(EditorError::NoArgument("recover".to_owned()))
    );
    assert_eq!(editor.take_requests(), []);
}

#[test]
fn a_restored_document_reads_modified_with_the_base_one_undo_away() {
    let mut editor = editor();
    let path = PathBuf::from("/tmp/a.txt");
    let base = FileText::new(Rope::from_str("disk\n"));
    let id = editor
        .restore(
            Some(path.clone()),
            base,
            &replace_all("disk\n", "recovered\n"),
            Encoding::Utf8,
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.focused_view().document(), id);
    let doc = editor.focused_document();
    assert_eq!(doc.text(), "recovered\n");
    assert_eq!(doc.path(), Some(path.as_path()));
    assert!(doc.is_modified());
    assert_eq!(doc.version(), 1);
    assert_eq!(editor.documents().count(), 1);
    run(&mut editor, "undo", 1, Instant::now());
    assert_eq!(text(&editor), "disk\n");
    assert!(!editor.focused_document().is_modified());
}

#[test]
fn two_restores_on_one_path_are_two_undo_steps() {
    let mut editor = editor();
    let path = PathBuf::from("/tmp/a.txt");
    let first = editor
        .restore(
            Some(path.clone()),
            FileText::new(Rope::from_str("disk")),
            &replace_all("disk", "older"),
            Encoding::Utf8,
        )
        .unwrap_or_else(|err| panic!("{err}"));
    let second = editor
        .restore(
            Some(path),
            FileText::new(Rope::from_str("ignored")),
            &replace_all("older", "newer"),
            Encoding::Utf8,
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(first, second);
    assert_eq!(text(&editor), "newer");
    run(&mut editor, "undo", 1, Instant::now());
    assert_eq!(text(&editor), "older");
    run(&mut editor, "undo", 1, Instant::now());
    assert_eq!(text(&editor), "disk");
}

#[test]
fn a_restore_onto_an_open_document_maps_its_views() {
    let mut editor = editor();
    let path = PathBuf::from("/tmp/a.txt");
    let id = editor.open_file(
        path.clone(),
        FileText::new(Rope::from_str("ab")),
        Place::Focused,
    );
    let other = editor.open_document(Rope::from_str("x"), None);
    let view = editor
        .open_view(other)
        .unwrap_or_else(|err| panic!("{err}"));
    let changes =
        ChangeSet::from_edits(2, [Edit::insert(0, "new ")]).unwrap_or_else(|err| panic!("{err}"));
    let restored = editor
        .restore(
            Some(path),
            FileText::new(Rope::new()),
            &changes,
            Encoding::Utf8Bom,
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(restored, id);
    assert_eq!(editor.focused(), view);
    assert_eq!(editor.focused_view().document(), id);
    let doc = editor.focused_document();
    assert_eq!(doc.text(), "new ab");
    assert!(doc.is_modified());
    assert_eq!(doc.encoding(), Encoding::Utf8);
    let views = editor.views().filter(|(_, v)| v.document() == id).count();
    assert_eq!(views, 2);
}

#[test]
fn a_restore_without_a_path_is_a_new_document() {
    let mut editor = editor();
    let a = editor
        .restore(
            None,
            FileText::new(Rope::new()),
            &replace_all("", "one"),
            Encoding::Utf8,
        )
        .unwrap_or_else(|err| panic!("{err}"));
    let b = editor
        .restore(
            None,
            FileText::new(Rope::new()),
            &replace_all("", "two"),
            Encoding::Utf8,
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert_ne!(a, b);
    assert_eq!(
        editor.document(a).map(|d| d.text().to_string()),
        Ok("one".to_owned())
    );
    assert_eq!(text(&editor), "two");
    assert!(editor.focused_document().path().is_none());
    assert_eq!(editor.modified_documents(), [b, a]);
}

#[test]
fn a_restored_document_takes_the_encoding() {
    let mut editor = editor();
    editor
        .restore(
            Some(PathBuf::from("/tmp/bom.txt")),
            FileText::new(Rope::new()),
            &replace_all("", "x"),
            Encoding::Utf8Bom,
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.focused_document().encoding(), Encoding::Utf8Bom);
}

#[test]
fn restored_views_settle_in_the_mode() {
    let mut editor = setup(Mode::Normal, "#[a|]#");
    let path = PathBuf::from("/tmp/a.txt");
    let id = editor.open_file(
        path.clone(),
        FileText::new(Rope::from_str("ab")),
        Place::Focused,
    );
    let changes = replace_all("ab", "");
    editor
        .restore(
            Some(path),
            FileText::new(Rope::new()),
            &changes,
            Encoding::Utf8,
        )
        .unwrap_or_else(|err| panic!("{err}"));
    let view = editor.focused_view();
    assert_eq!(view.document(), id);
    assert!(view.selection().is_within(0));
    assert_eq!(editor.focused_document().text(), "");
}

#[test]
fn a_bad_restore_changes_nothing() {
    let mut editor = editor();
    let before = editor.documents().count();
    let result = editor.restore(
        Some(PathBuf::from("/tmp/a.txt")),
        FileText::new(Rope::from_str("abc")),
        &replace_all("a", "b"),
        Encoding::Utf8,
    );
    assert!(matches!(result, Err(EditorError::History(_))));
    assert_eq!(editor.documents().count(), before);
    assert!(editor.document_at(&PathBuf::from("/tmp/a.txt")).is_none());
}

#[test]
fn a_read_only_open_document_is_not_restored_over() {
    let mut editor = editor();
    let path = PathBuf::from("/tmp/bin");
    let file = FileText {
        text: Rope::from_str("a\0"),
        encoding: Encoding::Utf8,
        read_only: Some(ReadOnly::Binary),
    };
    editor.open_file(path.clone(), file, Place::Focused);
    let result = editor.restore(
        Some(path),
        FileText::new(Rope::new()),
        &replace_all("a\0", "x"),
        Encoding::Utf8,
    );
    assert_eq!(result, Err(EditorError::ReadOnly(ReadOnly::Binary)));
    assert_eq!(text(&editor), "a\0");
}
