use std::path::PathBuf;
use std::time::Instant;

use crate::common::{setup, taken};
use glyph_config::keymap::{self, KeymapFile};
use glyph_config::{Key, KeyCode, Modifiers};
use glyph_core::{Revision, Rope};
use glyph_editor::{
    Axis, DocumentId, Editor, EditorError, FileText, HISTORY_LEN, KeyPress, Keymap, Mode, Place,
    Prompt, PromptKind, ReadOnly, Request,
};

fn with_keymap(mut editor: Editor) -> Editor {
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor
}

fn scratch(marked: &str) -> Editor {
    with_keymap(setup(Mode::Normal, marked))
}

fn opened(path: &str, text: &str) -> (Editor, DocumentId) {
    let mut editor = with_keymap(Editor::with_builtin_commands());
    let doc = editor.open_file(
        PathBuf::from(path),
        FileText::new(Rope::from_str(text)),
        Place::Focused,
    );
    (editor, doc)
}

fn send(editor: &mut Editor, press: &KeyPress) -> Result<(), EditorError> {
    editor.key(press, Instant::now())
}

fn key(editor: &mut Editor, text: &str) {
    let key = Key::parse(text).unwrap_or_else(|err| panic!("{err}"));
    send(editor, &KeyPress::new(key)).unwrap_or_else(|err| panic!("{text}: {err}"));
}

fn type_text(editor: &mut Editor, text: &str) {
    for c in text.chars() {
        let press = KeyPress {
            key: Key::new(KeyCode::Char(c), Modifiers::NONE),
            fallback: None,
            text: Some(c.to_string()),
        };
        send(editor, &press).unwrap_or_else(|err| panic!("{c}: {err}"));
    }
}

fn colon(editor: &mut Editor) {
    type_text(editor, ":");
    assert_eq!(
        editor.prompt().map(|p| p.kind().clone()),
        Some(PromptKind::Command)
    );
}

fn input(editor: &Editor) -> (String, usize) {
    editor.prompt().map_or_else(
        || panic!("no prompt"),
        |p| (p.input().to_owned(), p.cursor()),
    )
}

fn line(editor: &mut Editor, text: &str) -> Result<(), EditorError> {
    colon(editor);
    type_text(editor, text);
    let ret = KeyPress::new(Key::new(KeyCode::Enter, Modifiers::NONE));
    send(editor, &ret)
}

fn typed(editor: &mut Editor, text: &str) {
    line(editor, text).unwrap_or_else(|err| panic!("{text}: {err}"));
    assert!(editor.prompt().is_none());
}

fn ask_quit(editor: &mut Editor) {
    line(editor, "q").unwrap_or_else(|err| panic!("q: {err}"));
}

fn edit(editor: &mut Editor, text: &str) {
    editor.set_mode(Mode::Insert);
    assert_eq!(editor.insert_text(text, Instant::now()), Ok(true));
    editor.set_mode(Mode::Normal);
}

fn save(document: DocumentId, path: &str, text: &str, force: bool, rename: bool) -> Request {
    Request::Save {
        document,
        version: 1,
        revision: Revision::new(1),
        path: PathBuf::from(path),
        text: Rope::from_str(text),
        force,
        rename,
    }
}

#[test]
fn colon_opens_the_prompt_and_clears_the_message() {
    let mut editor = scratch("#[a|]#");
    editor.set_message("saved");
    colon(&mut editor);
    assert_eq!(editor.prompt().map(Prompt::label), Some(":"));
    assert_eq!(input(&editor), (String::new(), 0));
    assert_eq!(editor.message(), None);
    assert_eq!(editor.mode(), Mode::Normal);
}

#[test]
fn editing_keeps_clusters_whole() {
    let mut editor = scratch("#[a|]#");
    colon(&mut editor);
    type_text(&mut editor, "ae\u{301}x");
    key(&mut editor, "backspace");
    assert_eq!(input(&editor), ("ae\u{301}".to_owned(), 3));
    key(&mut editor, "backspace");
    assert_eq!(input(&editor), ("a".to_owned(), 1));
    type_text(&mut editor, "\u{1f469}\u{200d}\u{1f4bb}b");
    assert_eq!(input(&editor).1, 5);
    key(&mut editor, "left");
    key(&mut editor, "left");
    assert_eq!(input(&editor).1, 1);
    key(&mut editor, "right");
    assert_eq!(input(&editor).1, 4);
    key(&mut editor, "left");
    key(&mut editor, "del");
    assert_eq!(input(&editor), ("ab".to_owned(), 1));
    key(&mut editor, "end");
    assert_eq!(input(&editor).1, 2);
    key(&mut editor, "home");
    assert_eq!(input(&editor).1, 0);
    key(&mut editor, "C-e");
    assert_eq!(input(&editor).1, 2);
    key(&mut editor, "C-a");
    assert_eq!(input(&editor).1, 0);
}

#[test]
fn clear_to_start_and_word_back() {
    let mut editor = scratch("#[a|]#");
    colon(&mut editor);
    type_text(&mut editor, "w one two");
    key(&mut editor, "C-w");
    assert_eq!(input(&editor), ("w one ".to_owned(), 6));
    key(&mut editor, "left");
    key(&mut editor, "left");
    key(&mut editor, "C-u");
    assert_eq!(input(&editor), ("e ".to_owned(), 0));
}

#[test]
fn backspace_on_an_empty_line_and_esc_cancel() {
    let mut editor = scratch("#[a|]#");
    colon(&mut editor);
    type_text(&mut editor, "q");
    key(&mut editor, "backspace");
    assert!(editor.prompt().is_some());
    key(&mut editor, "backspace");
    assert!(editor.prompt().is_none());
    colon(&mut editor);
    type_text(&mut editor, "q");
    key(&mut editor, "esc");
    assert!(editor.prompt().is_none());
    colon(&mut editor);
    key(&mut editor, "C-c");
    assert!(editor.prompt().is_none());
    assert_eq!(taken(&mut editor), []);
    assert_eq!(editor.history().count(), 0);
}

#[test]
fn input_method_text_goes_into_the_prompt() {
    let mut editor = scratch("#[a|]#");
    colon(&mut editor);
    assert_eq!(editor.insert_text("ö", Instant::now()), Ok(true));
    assert_eq!(editor.insert_text("", Instant::now()), Ok(false));
    assert_eq!(input(&editor), ("ö".to_owned(), 1));
    assert_eq!(editor.focused_document().text(), "a");
}

#[test]
fn keymap_bindings_do_not_run_while_the_prompt_is_open() {
    let mut editor = scratch("#[a|]#");
    edit(&mut editor, "x");
    let revision = editor.focused_document().history().current();
    colon(&mut editor);
    type_text(&mut editor, "u");
    key(&mut editor, "C-s");
    assert_eq!(input(&editor), ("u".to_owned(), 1));
    assert_eq!(editor.focused_document().history().current(), revision);
    assert_eq!(taken(&mut editor), []);
}

#[test]
fn control_keys_are_found_by_their_fallback() {
    let mut editor = scratch("#[a|]#");
    colon(&mut editor);
    type_text(&mut editor, "a b");
    let press = KeyPress {
        key: Key::new(KeyCode::Char('ц'), Modifiers::CTRL),
        fallback: Some(Key::new(KeyCode::Char('w'), Modifiers::CTRL)),
        text: Some("ц".to_owned()),
    };
    assert_eq!(send(&mut editor, &press), Ok(()));
    assert_eq!(input(&editor), ("a ".to_owned(), 2));
}

#[test]
fn history_recalls_accepted_lines() {
    let mut editor = scratch("#[a|]#");
    for text in ["log", "undo", "undo", "redo"] {
        typed(&mut editor, text);
    }
    assert_eq!(
        editor.history().collect::<Vec<_>>(),
        ["log", "undo", "redo"]
    );
    colon(&mut editor);
    key(&mut editor, "up");
    assert_eq!(input(&editor), ("redo".to_owned(), 4));
    key(&mut editor, "up");
    key(&mut editor, "up");
    assert_eq!(input(&editor).0, "log");
    key(&mut editor, "up");
    assert_eq!(input(&editor).0, "log");
    key(&mut editor, "down");
    assert_eq!(input(&editor).0, "undo");
    key(&mut editor, "down");
    key(&mut editor, "down");
    assert_eq!(input(&editor), (String::new(), 0));
    key(&mut editor, "esc");
    colon(&mut editor);
    type_text(&mut editor, "u");
    key(&mut editor, "up");
    assert_eq!(input(&editor).0, "undo");
    key(&mut editor, "up");
    assert_eq!(input(&editor).0, "undo");
    key(&mut editor, "down");
    assert_eq!(input(&editor).0, "u");
}

#[test]
fn history_keeps_the_newest_lines() {
    let mut editor = scratch("#[a|]#");
    for n in 0..=HISTORY_LEN {
        let _ = line(&mut editor, &format!("x{n}"));
    }
    let history: Vec<&str> = editor.history().collect();
    assert_eq!(history.len(), HISTORY_LEN);
    assert_eq!(history.first(), Some(&"x1"));
    assert_eq!(history.last(), Some(&format!("x{HISTORY_LEN}").as_str()));
}

#[test]
fn registry_commands_run_from_the_line() {
    let mut editor = scratch("#[a|]#");
    edit(&mut editor, "x");
    typed(&mut editor, "undo");
    assert_eq!(editor.focused_document().text(), "a");
    assert_eq!(
        line(&mut editor, "undo!"),
        Err(EditorError::UnknownCommand("undo!".to_owned()))
    );
    assert_eq!(
        line(&mut editor, "undo 2"),
        Err(EditorError::NoArgument("undo".to_owned()))
    );
    assert_eq!(
        line(&mut editor, "nope"),
        Err(EditorError::UnknownCommand("nope".to_owned()))
    );
    assert_eq!(
        line(&mut editor, "q now"),
        Err(EditorError::NoArgument("q".to_owned()))
    );
    assert_eq!(
        line(&mut editor, "open"),
        Err(EditorError::MissingArgument {
            command: "open".to_owned(),
            what: "path"
        })
    );
    assert_eq!(
        line(&mut editor, "log!"),
        Err(EditorError::UnknownCommand("log!".to_owned()))
    );
    assert_eq!(line(&mut editor, "   "), Ok(()));
    assert!(editor.prompt().is_none());
    assert_eq!(taken(&mut editor), []);
}

#[test]
fn tab_completes_the_common_prefix_then_cycles() {
    let mut editor = scratch("#[a|]#");
    colon(&mut editor);
    type_text(&mut editor, "goto_li");
    key(&mut editor, "tab");
    assert_eq!(input(&editor), ("goto_line".to_owned(), 9));
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "goto_line");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "goto_line_end");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "goto_line_start");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "goto_line");
    key(&mut editor, "S-tab");
    assert_eq!(input(&editor).0, "goto_line_start");
    key(&mut editor, "C-u");
    type_text(&mut editor, "write");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "write");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "write-all");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "write-quit");
    key(&mut editor, "C-u");
    type_text(&mut editor, "wr");
    key(&mut editor, "S-tab");
    assert_eq!(input(&editor).0, "write");
    key(&mut editor, "S-tab");
    assert_eq!(input(&editor).0, "write-quit");
}

#[test]
fn completion_lists_typed_and_registered_commands() {
    let mut editor = scratch("#[a|]#");
    colon(&mut editor);
    type_text(&mut editor, "got");
    key(&mut editor, "tab");
    assert_eq!(input(&editor), ("goto".to_owned(), 4));
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "goto");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "goto_declaration");
}

#[test]
fn tab_without_a_match_does_nothing() {
    let mut editor = scratch("#[a|]#");
    colon(&mut editor);
    type_text(&mut editor, "zz");
    key(&mut editor, "tab");
    assert_eq!(input(&editor), ("zz".to_owned(), 2));
    key(&mut editor, "C-u");
    type_text(&mut editor, "w a");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "w a");
    key(&mut editor, "C-u");
    type_text(&mut editor, "u");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "undo");
}

#[test]
fn tab_after_theme_completes_theme_names() {
    let mut editor = scratch("#[a|]#");
    editor.set_theme_names(vec![
        "catppuccin-latte".to_owned(),
        "catppuccin-mocha".to_owned(),
        "nord".to_owned(),
    ]);
    colon(&mut editor);
    type_text(&mut editor, "theme  ca");
    key(&mut editor, "tab");
    assert_eq!(input(&editor), ("theme  catppuccin-".to_owned(), 18));
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "theme  catppuccin-latte");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "theme  catppuccin-mocha");
    key(&mut editor, "S-tab");
    assert_eq!(input(&editor).0, "theme  catppuccin-latte");
    key(&mut editor, "C-u");
    type_text(&mut editor, "theme ");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "theme catppuccin-latte");
    key(&mut editor, "C-u");
    type_text(&mut editor, "theme x");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "theme x");
    key(&mut editor, "C-u");
    type_text(&mut editor, "theme nord x");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "theme nord x");
    key(&mut editor, "C-u");
    type_text(&mut editor, "write n");
    key(&mut editor, "tab");
    assert_eq!(input(&editor).0, "write n");
}

#[test]
fn theme_and_config_reload_ask_the_binary() {
    let mut editor = scratch("#[a|]#");
    editor.set_theme_name("catppuccin-mocha");
    assert_eq!(line(&mut editor, "theme"), Ok(()));
    assert_eq!(editor.message(), Some("theme catppuccin-mocha"));
    assert_eq!(taken(&mut editor), []);
    assert_eq!(line(&mut editor, "theme nord"), Ok(()));
    assert_eq!(
        taken(&mut editor),
        [Request::SetTheme {
            name: "nord".to_owned()
        }]
    );
    assert_eq!(line(&mut editor, "config-reload"), Ok(()));
    assert_eq!(taken(&mut editor), [Request::ReloadConfig]);
    assert_eq!(
        line(&mut editor, "config-reload x"),
        Err(EditorError::NoArgument("config-reload".to_owned()))
    );
}

#[test]
fn open_queues_the_path_as_typed() {
    let mut editor = scratch("#[a|]#");
    typed(&mut editor, "o  dir/my file.txt");
    assert_eq!(
        taken(&mut editor),
        [Request::Open {
            path: PathBuf::from("dir/my file.txt"),
            place: Place::Focused,
        }]
    );
    typed(&mut editor, "open ~/b");
    assert_eq!(
        taken(&mut editor),
        [Request::Open {
            path: PathBuf::from("~/b"),
            place: Place::Focused,
        }]
    );
}

#[test]
fn open_of_an_open_path_shows_that_document() {
    let (mut editor, a) = opened("/tmp/a.txt", "a");
    edit(&mut editor, "x");
    let b = editor.open_file(
        PathBuf::from("/tmp/b.txt"),
        FileText::new(Rope::new()),
        Place::Focused,
    );
    assert_eq!(editor.focused_view().document(), b);
    typed(&mut editor, "o /tmp/a.txt");
    assert_eq!(taken(&mut editor), []);
    assert_eq!(editor.focused_view().document(), a);
    assert!(editor.document(b).is_ok());
    assert_eq!(
        editor.document_at(PathBuf::from("/tmp/a.txt").as_path()),
        Some(a)
    );
    assert_eq!(editor.show_document(a), Ok(()));
    assert_eq!(editor.focused_view().document(), a);
}

#[test]
fn write_saves_forces_and_saves_as() {
    let (mut editor, doc) = opened("/tmp/a.txt", "a");
    edit(&mut editor, "x");
    typed(&mut editor, "w");
    typed(&mut editor, "write!");
    typed(&mut editor, "w ../new.txt");
    typed(&mut editor, "w! /tmp/c.txt");
    assert_eq!(
        taken(&mut editor),
        [
            save(doc, "/tmp/a.txt", "xa", false, false),
            save(doc, "/tmp/a.txt", "xa", true, false),
            save(doc, "../new.txt", "xa", false, true),
            save(doc, "/tmp/c.txt", "xa", true, true),
        ]
    );
}

#[test]
fn write_refuses_read_only_and_needs_a_path_for_a_scratch() {
    let mut editor = with_keymap(Editor::with_builtin_commands());
    let file = FileText {
        read_only: Some(ReadOnly::Binary),
        ..FileText::new(Rope::from_str("a"))
    };
    editor.open_file(PathBuf::from("/tmp/bin"), file, Place::Focused);
    assert_eq!(
        line(&mut editor, "w /tmp/other"),
        Err(EditorError::ReadOnly(ReadOnly::Binary))
    );
    let mut editor = scratch("#[a|]#");
    assert_eq!(line(&mut editor, "w"), Err(EditorError::NoPath));
    let doc = editor.focused_view().document();
    typed(&mut editor, "w a.txt");
    assert_eq!(
        taken(&mut editor),
        [Request::Save {
            document: doc,
            version: 0,
            revision: Revision::ROOT,
            path: PathBuf::from("a.txt"),
            text: Rope::from_str("a"),
            force: false,
            rename: true,
        }]
    );
}

#[test]
fn quit_with_nothing_modified_quits() {
    let (mut editor, _) = opened("/tmp/a.txt", "a");
    typed(&mut editor, "q");
    typed(&mut editor, "quit!");
    assert_eq!(
        taken(&mut editor),
        [
            Request::Quit { force: false },
            Request::Quit { force: true }
        ]
    );
    assert_eq!(editor.modified_documents(), []);
}

#[test]
fn quit_with_changes_asks_and_y_saves_all() {
    let (mut editor, a) = opened("/tmp/a.txt", "a");
    edit(&mut editor, "x");
    let b = editor.open_file(
        PathBuf::from("/tmp/b.txt"),
        FileText::new(Rope::new()),
        Place::Focused,
    );
    edit(&mut editor, "y");
    assert_eq!(editor.modified_documents(), [b, a]);
    ask_quit(&mut editor);
    let prompt = editor.prompt().unwrap_or_else(|| panic!("no question"));
    assert_eq!(prompt.kind(), &PromptKind::Quit { save: true });
    assert_eq!(
        prompt.label(),
        "b.txt and 1 more unsaved. Save all and quit? y/n"
    );
    assert_eq!(taken(&mut editor), []);
    type_text(&mut editor, "x");
    assert!(editor.prompt().is_some());
    assert_eq!(editor.insert_text("y", Instant::now()), Ok(false));
    type_text(&mut editor, "y");
    assert!(editor.prompt().is_none());
    assert_eq!(
        taken(&mut editor),
        [
            save(b, "/tmp/b.txt", "y", false, false),
            save(a, "/tmp/a.txt", "xa", false, false),
            Request::Quit { force: false },
        ]
    );
}

#[test]
fn n_quits_without_saving_and_esc_cancels() {
    let (mut editor, _) = opened("/tmp/a.txt", "a");
    edit(&mut editor, "x");
    ask_quit(&mut editor);
    assert_eq!(
        editor.prompt().map(Prompt::label),
        Some("a.txt unsaved. Save all and quit? y/n")
    );
    key(&mut editor, "esc");
    assert!(editor.prompt().is_none());
    assert_eq!(taken(&mut editor), []);
    ask_quit(&mut editor);
    key(&mut editor, "C-c");
    assert!(editor.prompt().is_none());
    ask_quit(&mut editor);
    let press = KeyPress {
        key: Key::new(KeyCode::Char('т'), Modifiers::NONE),
        fallback: Some(Key::new(KeyCode::Char('n'), Modifiers::NONE)),
        text: Some("т".to_owned()),
    };
    assert_eq!(send(&mut editor, &press), Ok(()));
    assert_eq!(taken(&mut editor), [Request::Quit { force: true }]);
}

#[test]
fn a_modified_scratch_offers_no_save() {
    let mut editor = scratch("#[a|]#");
    edit(&mut editor, "x");
    line(&mut editor, "qa").unwrap_or_else(|err| panic!("qa: {err}"));
    let prompt = editor.prompt().unwrap_or_else(|| panic!("no question"));
    assert_eq!(prompt.kind(), &PromptKind::Quit { save: false });
    assert_eq!(
        prompt.label(),
        "[scratch] cannot be saved (no file). Quit without saving? n/esc"
    );
    type_text(&mut editor, "y");
    assert!(editor.prompt().is_some());
    type_text(&mut editor, "n");
    assert_eq!(taken(&mut editor), [Request::Quit { force: true }]);
}

#[test]
fn a_document_hidden_by_open_is_counted() {
    let (mut editor, a) = opened("/tmp/a.txt", "a");
    edit(&mut editor, "x");
    let b = editor.open_file(
        PathBuf::from("/tmp/b.txt"),
        FileText::new(Rope::new()),
        Place::Focused,
    );
    assert_eq!(editor.focused_view().document(), b);
    assert_eq!(editor.modified_documents(), [a]);
    ask_quit(&mut editor);
    assert_eq!(
        editor.prompt().map(Prompt::label),
        Some("a.txt unsaved. Save all and quit? y/n")
    );
}

#[test]
fn write_quit_saves_then_quits() {
    let (mut editor, doc) = opened("/tmp/a.txt", "a");
    edit(&mut editor, "x");
    typed(&mut editor, "wq");
    typed(&mut editor, "wq!");
    assert_eq!(
        taken(&mut editor),
        [
            save(doc, "/tmp/a.txt", "xa", false, false),
            Request::Quit { force: false },
            save(doc, "/tmp/a.txt", "xa", true, false),
            Request::Quit { force: true },
        ]
    );
    let mut editor = scratch("#[a|]#");
    assert_eq!(line(&mut editor, "wq"), Err(EditorError::NoPath));
    assert_eq!(taken(&mut editor), []);
}

#[test]
fn log_asks_for_the_log_file() {
    let mut editor = scratch("#[a|]#");
    typed(&mut editor, "log");
    assert_eq!(taken(&mut editor), [Request::OpenLog]);
}

#[test]
fn profile_asks_for_the_timings_report() {
    let mut editor = scratch("#[a|]#");
    typed(&mut editor, "profile");
    assert_eq!(taken(&mut editor), [Request::ProfileReport]);
}

#[test]
fn every_typed_command_has_a_doc_and_unique_names() {
    let mut names: Vec<&str> = glyph_editor::typed_commands()
        .iter()
        .flat_map(|c| std::iter::once(c.name).chain(c.aliases.iter().copied()))
        .collect();
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count);
    assert!(
        glyph_editor::typed_commands()
            .iter()
            .all(|c| !c.doc.is_empty())
    );
}

#[test]
fn split_lines_split_at_once_or_queue_the_file() {
    let (mut editor, doc) = opened("/tmp/a.txt", "a");
    let first = editor.focused();
    typed(&mut editor, "vs");
    let second = editor.focused();
    typed(&mut editor, "hs");
    let third = editor.focused();
    assert_eq!(editor.layout().leaves(), [first, second, third]);
    assert!(editor.views().all(|(_, view)| view.document() == doc));
    typed(&mut editor, "vsplit /tmp/b.txt");
    typed(&mut editor, "hsplit ~/c");
    assert_eq!(
        taken(&mut editor),
        [
            Request::Open {
                path: PathBuf::from("/tmp/b.txt"),
                place: Place::Split {
                    from: third,
                    axis: Axis::Vertical
                },
            },
            Request::Open {
                path: PathBuf::from("~/c"),
                place: Place::Split {
                    from: third,
                    axis: Axis::Horizontal
                },
            },
        ]
    );
    assert_eq!(editor.views().count(), 3);
    typed(&mut editor, "vs /tmp/a.txt");
    assert_eq!(editor.views().count(), 4);
    assert_eq!(taken(&mut editor), []);
}

#[test]
fn quit_closes_the_view_while_others_remain() {
    let (mut editor, doc) = opened("/tmp/a.txt", "a");
    let first = editor.focused();
    typed(&mut editor, "vs");
    typed(&mut editor, "vs");
    edit(&mut editor, "x");
    typed(&mut editor, "q");
    typed(&mut editor, "q!");
    assert_eq!(editor.layout().leaves(), [first]);
    assert_eq!(editor.focused(), first);
    assert!(editor.document(doc).is_ok());
    assert_eq!(taken(&mut editor), []);
    ask_quit(&mut editor);
    assert_eq!(
        editor.prompt().map(Prompt::label),
        Some("a.txt unsaved. Save all and quit? y/n")
    );
}

#[test]
fn quit_all_quits_whatever_the_views() {
    let (mut editor, _) = opened("/tmp/a.txt", "a");
    typed(&mut editor, "vs");
    typed(&mut editor, "qa");
    typed(&mut editor, "quit-all!");
    assert_eq!(
        taken(&mut editor),
        [
            Request::Quit { force: false },
            Request::Quit { force: true }
        ]
    );
    assert_eq!(editor.views().count(), 2);
    edit(&mut editor, "x");
    line(&mut editor, "qa").unwrap_or_else(|err| panic!("qa: {err}"));
    assert!(matches!(
        editor.prompt().map(Prompt::kind),
        Some(PromptKind::Quit { save: true })
    ));
}

#[test]
fn write_quit_with_two_views_saves_and_closes_the_view() {
    let (mut editor, doc) = opened("/tmp/a.txt", "a");
    let first = editor.focused();
    typed(&mut editor, "vs");
    edit(&mut editor, "x");
    typed(&mut editor, "wq");
    assert_eq!(
        taken(&mut editor),
        [save(doc, "/tmp/a.txt", "xa", false, false)]
    );
    assert_eq!(editor.layout().leaves(), [first]);
}
