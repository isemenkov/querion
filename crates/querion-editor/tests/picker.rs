use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Instant;

use crate::common::{keys, taken};
use querion_config::keymap::{self, KeymapFile};
use querion_config::{Key, KeyCode, Languages, Modifiers};
use querion_core::Rope;
use querion_editor::{
    Axis, CommandEntry, DocumentId, Editor, FileText, Item, KeyPress, Keymap, Mode, Picker,
    PickerId, PickerKind, Place, ProjectAt, ProjectOpen, PromptKind, RANK_CAP, Ranked, ReadOnly,
    RecentProjects, Request, Run, Target, picker, typed_commands,
};

pub(crate) const ROOT: &str = "/w";

pub(crate) fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_directories(PathBuf::from(ROOT), PathBuf::from(ROOT));
    editor.set_languages(Languages::default());
    editor
}

pub(crate) fn open(editor: &mut Editor, path: &str, text: &str) -> DocumentId {
    editor.open_file(
        PathBuf::from(path),
        FileText::new(Rope::from_str(text)),
        Place::Focused,
    )
}

/// `space f` and the `ListFiles` it asks for.
pub(crate) fn file_picker(editor: &mut Editor) -> PickerId {
    keys(editor, "space f");
    let requests = taken(editor);
    let [Request::ListFiles { picker, root }] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    assert_eq!(root, &PathBuf::from(ROOT));
    *picker
}

pub(crate) fn listed(editor: &mut Editor, labels: &[&str], done: bool) -> PickerId {
    let picker = file_picker(editor);
    let labels = labels.iter().map(|label| (*label).to_owned()).collect();
    assert!(editor.picker_items(picker, labels, done));
    picker
}

pub(crate) fn type_text(editor: &mut Editor, text: &str) {
    for c in text.chars() {
        let press = KeyPress {
            key: Key::new(KeyCode::Char(c), Modifiers::NONE),
            fallback: None,
            text: Some(c.to_string()),
        };
        editor
            .key(&press, Instant::now())
            .unwrap_or_else(|err| panic!("{c}: {err}"));
    }
}

/// The rankings asked for, as `(picker, generation, query, items)`.
pub(crate) fn rankings(editor: &mut Editor) -> Vec<(PickerId, u64, String, Ranked)> {
    taken(editor)
        .into_iter()
        .filter_map(|request| match request {
            Request::RankPicker {
                picker,
                generation,
                query,
                kind,
                items,
                narrow,
            } => {
                let ranked = picker::rank_after(&items, &query, &kind, RANK_CAP, narrow.as_ref());
                Some((picker, generation, query, ranked))
            }
            _ => None,
        })
        .collect()
}

/// Answers every ranking asked for, in order.
pub(crate) fn answer(editor: &mut Editor) {
    for (picker, generation, _, ranked) in rankings(editor) {
        editor.picker_ranked(picker, generation, ranked);
    }
}

/// A command's name, else every cell shown.
pub(crate) fn name(item: &Item) -> String {
    match item.target {
        Target::Command(_) => item.cells[0].text.to_string(),
        _ => item.label(),
    }
}

pub(crate) fn rows(editor: &Editor) -> Vec<String> {
    let Some(picker) = editor.picker() else {
        return Vec::new();
    };
    (0..picker.len())
        .filter_map(|n| picker.row(n))
        .map(|(item, _)| name(item))
        .collect()
}

pub(crate) fn selected(editor: &Editor) -> Option<String> {
    let picker = editor.picker()?;
    let (item, _) = picker.row(picker.selected()?)?;
    Some(name(item))
}

#[test]
fn space_f_lists_the_root_and_batches_show_in_order() {
    let mut editor = editor();
    let picker = listed(&mut editor, &["b.rs", "a.rs"], false);
    let open = editor
        .picker()
        .map(|p| (p.id(), p.kind().clone(), p.walking()));
    assert_eq!(
        open,
        Some((
            picker,
            PickerKind::Files {
                root: PathBuf::from(ROOT)
            },
            true
        ))
    );
    assert!(editor.picker_items(picker, vec!["src/c.rs".to_owned()], true));
    assert_eq!(rows(&editor), ["b.rs", "a.rs", "src/c.rs"]);
    assert_eq!(taken(&mut editor), []);
    let p = editor.picker().unwrap_or_else(|| panic!("closed"));
    assert!(!p.walking() && !p.is_stale());
    assert_eq!((p.matched(), p.items().len()), (3, 3));
    let target = p.items().get(2).map(|item| item.target.clone());
    assert_eq!(
        target,
        Some(querion_editor::Target::Path(PathBuf::from("/w/src/c.rs")))
    );
}

#[test]
fn one_ranking_per_generation_and_stale_answers_are_dropped() {
    let mut editor = editor();
    let picker = listed(&mut editor, &["ab", "b", "abc"], true);
    type_text(&mut editor, "a");
    type_text(&mut editor, "b");
    let asked = rankings(&mut editor);
    let queries: Vec<(u64, &str)> = asked.iter().map(|(_, g, q, _)| (*g, q.as_str())).collect();
    assert_eq!(queries, [(2, "ab")]);
    assert_eq!(rankings(&mut editor).len(), 0);
    assert_eq!(rows(&editor), ["ab", "b", "abc"]);
    assert!(
        editor
            .picker()
            .is_some_and(querion_editor::Picker::is_stale)
    );
    let (_, generation, _, ranked) = asked[0].clone();
    assert!(!editor.picker_ranked(picker, generation + 1, ranked.clone()));
    assert!(editor.picker_ranked(picker, generation, ranked.clone()));
    assert_eq!(rows(&editor), ["ab", "abc"]);
    assert!(!editor.picker_ranked(picker, generation, ranked));
    type_text(&mut editor, "c");
    let asked = rankings(&mut editor);
    assert_eq!(asked.len(), 1);
    assert_eq!(rows(&editor), ["ab", "abc"]);
    let items = editor.picker().map_or_default(|p| p.items().clone());
    let older = picker::rank(&items, "a", &PickerKind::Buffers, RANK_CAP);
    assert!(!editor.picker_ranked(picker, 1, older));
    answer_with(&mut editor, asked);
    assert_eq!(rows(&editor), ["abc"]);
    keys(&mut editor, "esc");
    let id = file_picker(&mut editor);
    assert_ne!(id, picker);
    type_text(&mut editor, "a");
    let late = picker::rank(
        &querion_editor::Items::default(),
        "a",
        &PickerKind::Buffers,
        1,
    );
    assert!(!editor.picker_ranked(picker, 9, late));
}

fn answer_with(editor: &mut Editor, asked: Vec<(PickerId, u64, String, Ranked)>) {
    for (picker, generation, _, ranked) in asked {
        assert!(editor.picker_ranked(picker, generation, ranked));
    }
}

#[test]
fn items_arriving_with_a_query_are_ranked_again() {
    let mut editor = editor();
    let picker = listed(&mut editor, &["main.rs"], false);
    type_text(&mut editor, "m");
    answer(&mut editor);
    assert!(editor.picker_items(picker, vec!["src/mod.rs".to_owned(), "x".to_owned()], true));
    assert_eq!(rows(&editor), ["main.rs"]);
    assert_eq!(
        editor.picker().map(|p| (p.matched(), p.items().len())),
        Some((1, 3))
    );
    answer(&mut editor);
    assert_eq!(rows(&editor), ["main.rs", "src/mod.rs"]);
}

#[test]
fn the_selection_moves_wraps_and_stays_on_its_item() {
    let mut editor = editor();
    listed(&mut editor, &["a1", "b", "a2", "a3", "a4"], true);
    editor.set_picker_room(2, None);
    keys(&mut editor, "up");
    assert_eq!(selected(&editor).as_deref(), Some("a4"));
    keys(&mut editor, "down");
    assert_eq!(selected(&editor).as_deref(), Some("a1"));
    keys(&mut editor, "pagedown");
    assert_eq!(selected(&editor).as_deref(), Some("a2"));
    assert_eq!(editor.picker().map(querion_editor::Picker::scroll), Some(1));
    keys(&mut editor, "pageup");
    assert_eq!(selected(&editor).as_deref(), Some("a1"));
    keys(&mut editor, "C-n C-n C-n");
    assert_eq!(selected(&editor).as_deref(), Some("a3"));
    type_text(&mut editor, "a");
    answer(&mut editor);
    assert_eq!(rows(&editor), ["a1", "a2", "a3", "a4"]);
    assert_eq!(selected(&editor).as_deref(), Some("a3"));
    type_text(&mut editor, "4");
    answer(&mut editor);
    assert_eq!(selected(&editor).as_deref(), Some("a4"));
    keys(&mut editor, "backspace backspace");
    assert_eq!(selected(&editor).as_deref(), Some("a4"));
    type_text(&mut editor, "b");
    answer(&mut editor);
    assert_eq!(selected(&editor).as_deref(), Some("b"));
}

#[test]
fn ret_opens_a_file_or_shows_it_when_open() {
    let mut editor = editor();
    let a = open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, "i x esc");
    listed(&mut editor, &["b.rs", "a.rs"], true);
    keys(&mut editor, "ret");
    assert!(editor.picker().is_none());
    assert_eq!(
        taken(&mut editor),
        [Request::Open {
            path: PathBuf::from("/w/b.rs"),
            place: Place::Focused,
        }]
    );
    let b = open(&mut editor, "/w/b.rs", "b\n");
    listed(&mut editor, &["b.rs", "a.rs"], true);
    keys(&mut editor, "down ret");
    assert_eq!(editor.focused_view().document(), a);
    assert_eq!(taken(&mut editor), []);
    assert!(editor.document(b).is_ok());
}

#[test]
fn ret_without_a_row_does_nothing() {
    let mut editor = editor();
    listed(&mut editor, &[], true);
    keys(&mut editor, "ret");
    assert!(editor.picker().is_some());
    assert_eq!(taken(&mut editor), []);
}

#[test]
fn esc_and_ctrl_c_close_and_later_answers_are_dropped() {
    for close in ["esc", "C-c"] {
        let mut editor = editor();
        let picker = listed(&mut editor, &["a"], false);
        type_text(&mut editor, "a");
        let asked = rankings(&mut editor);
        keys(&mut editor, close);
        assert!(editor.picker().is_none(), "{close}");
        assert!(!editor.picker_items(picker, vec!["b".to_owned()], true));
        assert!(!editor.picker_error(picker, "gone"));
        for (picker, generation, _, ranked) in asked {
            assert!(!editor.picker_ranked(picker, generation, ranked));
        }
        assert!(editor.message().is_none());
        assert_eq!(editor.mode(), Mode::Normal);
    }
}

#[test]
fn the_query_takes_line_editing_and_input_method_text() {
    let mut editor = editor();
    listed(&mut editor, &[], true);
    type_text(&mut editor, "ab cd");
    keys(&mut editor, "C-w left backspace");
    assert!(
        editor
            .insert_text("\u{e9}", Instant::now())
            .unwrap_or_else(|err| panic!("{err}"))
    );
    assert!(
        !editor
            .insert_text("\n", Instant::now())
            .unwrap_or_else(|err| panic!("{err}"))
    );
    let query = editor.picker().map(|p| (p.query().to_owned(), p.cursor()));
    assert_eq!(query, Some(("a\u{e9} ".to_owned(), 2)));
    keys(&mut editor, "C-a del C-e C-u");
    assert_eq!(editor.picker().map(querion_editor::Picker::query), Some(""));
}

#[test]
fn keymap_bindings_do_not_run_while_open() {
    let mut editor = editor();
    let doc = open(&mut editor, "/w/a.rs", "abc\n");
    listed(&mut editor, &["x"], true);
    type_text(&mut editor, "dx%:");
    keys(&mut editor, "space b");
    assert_eq!(
        editor
            .picker()
            .map(|p| (p.kind().clone(), p.query().to_owned())),
        Some((
            PickerKind::Files {
                root: PathBuf::from(ROOT)
            },
            "dx%: b".to_owned()
        ))
    );
    assert!(editor.prompt().is_none());
    assert_eq!(
        editor.document(doc).map(|d| d.text().to_string()).ok(),
        Some("abc\n".to_owned())
    );
}

#[test]
fn space_b_lists_the_most_recently_shown_first() {
    let mut editor = editor();
    let scratch = editor.open_document(Rope::from_str(""), None);
    let a = open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, "i x esc");
    open(&mut editor, "/w/src/b.rs", "b\n");
    keys(&mut editor, "i x esc");
    open(&mut editor, "/elsewhere/c.rs", "c\n");
    keys(&mut editor, "space b");
    assert_eq!(taken(&mut editor), []);
    assert_eq!(
        rows(&editor),
        ["/elsewhere/c.rs", "src/b.rs  [+]", "a.rs  [+]", "[scratch]"]
    );
    keys(&mut editor, "down down ret");
    assert_eq!(editor.focused_view().document(), a);
    keys(&mut editor, "space b");
    assert_eq!(
        rows(&editor),
        ["a.rs  [+]", "/elsewhere/c.rs", "src/b.rs  [+]", "[scratch]"]
    );
    keys(&mut editor, "esc");
    keys(&mut editor, "space b");
    keys(&mut editor, "up");
    editor
        .close_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "ret");
    assert_eq!(editor.message(), Some("buffer closed"));
    assert!(editor.picker().is_none());
    assert_eq!(editor.focused_view().document(), a);
}

#[test]
fn a_listing_error_is_reported_and_stops_the_walk() {
    let mut editor = editor();
    let picker = listed(&mut editor, &["a"], false);
    assert!(editor.picker_error(picker, "permission denied"));
    assert_eq!(
        editor.message(),
        Some("cannot list files: permission denied")
    );
    let p = editor.picker().unwrap_or_else(|| panic!("closed"));
    assert!(!p.walking());
    assert_eq!(p.items().len(), 1);
}

#[test]
fn pickers_do_not_open_in_insert_mode() {
    let mut editor = editor();
    editor.set_mode(Mode::Insert);
    editor
        .run(
            "file_picker",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .run(
            "buffer_picker",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.picker().is_none());
    assert!(
        !taken(&mut editor)
            .iter()
            .any(|request| matches!(request, Request::ListFiles { .. }))
    );
}

#[test]
fn pickers_open_in_select_mode_and_replace_a_prompt() {
    let mut editor = editor();
    keys(&mut editor, "v space b");
    assert_eq!(editor.mode(), Mode::Select);
    assert!(editor.picker().is_some());
    keys(&mut editor, "esc :");
    assert!(editor.prompt().is_some());
    editor
        .run(
            "buffer_picker",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.prompt().is_none());
    assert!(editor.picker().is_some());
    keys(&mut editor, "esc");
    editor
        .run(
            "command_mode",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.picker().is_none());
}

#[test]
fn the_recovery_offer_waits_for_the_picker() {
    let mut editor = editor();
    keys(&mut editor, "space b");
    editor.offer_recovery(&["a.rs".to_owned()]);
    assert!(editor.prompt().is_none());
    keys(&mut editor, "esc");
    assert!(editor.prompt().is_some());
}

fn command_rows(editor: &Editor) -> Vec<(String, String)> {
    let Some(picker) = editor.picker() else {
        return Vec::new();
    };
    picker
        .items()
        .iter()
        .map(|item| match &item.target {
            Target::Command(entry) => (name(item), entry.keys.clone()),
            other => panic!("{other:?}"),
        })
        .collect()
}

fn keys_of(editor: &Editor, label: &str) -> String {
    command_rows(editor)
        .into_iter()
        .find(|(name, _)| name == label)
        .map_or_else(|| panic!("no {label}"), |(_, keys)| keys)
}

/// Types `query` into the open palette, ranks it, checks `query` is the
/// best row and presses `ret`.
fn choose(editor: &mut Editor, query: &str) -> Result<(), querion_editor::EditorError> {
    type_text(editor, query);
    answer(editor);
    assert_eq!(selected(editor).as_deref(), Some(query));
    crate::common::try_keys(editor, "ret")
}

fn pick(editor: &mut Editor, query: &str) {
    keys(editor, "space ?");
    choose(editor, query).unwrap_or_else(|err| panic!("{query}: {err}"));
}

#[test]
fn space_question_lists_every_command_then_every_typed_one() {
    let mut editor = editor();
    keys(&mut editor, "space ?");
    let labels: Vec<String> = command_rows(&editor).into_iter().map(|(l, _)| l).collect();
    let registered: Vec<String> = editor
        .registry()
        .iter()
        .map(|command| command.name.to_owned())
        .filter(|name| !name.starts_with(querion_config::EXPERIMENTAL_PREFIX))
        .collect();
    let typed: Vec<String> = typed_commands()
        .iter()
        .map(|command| format!(":{}", command.name))
        .collect();
    assert_eq!(labels.len(), registered.len() + typed.len());
    assert_eq!(labels[..registered.len()], registered[..]);
    assert_eq!(labels[registered.len()..], typed[..]);
    assert!(labels.contains(&"write".to_owned()) && labels.contains(&":write".to_owned()));
    let entry = editor
        .picker()
        .and_then(|p| {
            p.items()
                .iter()
                .find(|item| name(item) == "command_palette")
        })
        .map(|item| item.target.clone());
    assert_eq!(
        entry,
        Some(Target::Command(CommandEntry {
            run: Run::Registered("command_palette"),
            keys: "space ?".to_owned(),
            doc: "Open the command palette.",
        }))
    );
    assert_eq!(
        editor.picker().map(|p| p.kind().clone()),
        Some(PickerKind::Commands {
            count: None,
            register: None
        })
    );
    assert_eq!(taken(&mut editor), []);
}

#[test]
fn keys_are_every_binding_in_the_mode_in_key_order() {
    let mut editor = editor();
    keys(&mut editor, "space ?");
    assert_eq!(keys_of(&editor, "file_picker"), "space f");
    assert_eq!(keys_of(&editor, "move_line_down"), "j, down");
    assert_eq!(keys_of(&editor, "expand_selection"), "A-o, A-up");
    assert_eq!(keys_of(&editor, "normal_mode"), "esc");
    assert_eq!(keys_of(&editor, "insert_newline"), "");
    assert_eq!(keys_of(&editor, ":write"), ":w");
    assert_eq!(keys_of(&editor, ":log"), "");
    keys(&mut editor, "esc v space ?");
    assert_eq!(keys_of(&editor, "normal_mode"), "v, esc");
    assert_eq!(keys_of(&editor, "select_mode"), "");
    assert_eq!(keys_of(&editor, "file_picker"), "space f");
    let user = keymap::parse(
        "[normal]\n\"space f\" = \"buffer_picker\"\n",
        std::path::Path::new("keymap.toml"),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    let keymap = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"));
    keys(&mut editor, "esc esc");
    editor.set_keymap(keymap);
    keys(&mut editor, "space ?");
    assert_eq!(keys_of(&editor, "file_picker"), "");
    assert_eq!(keys_of(&editor, "buffer_picker"), "space b, space f");
}

#[test]
fn typing_narrows_the_palette_on_names() {
    let mut editor = editor();
    keys(&mut editor, "space ?");
    type_text(&mut editor, "palette");
    let asked = rankings(&mut editor);
    assert_eq!(asked.len(), 1);
    answer_with(&mut editor, asked);
    assert_eq!(rows(&editor), ["command_palette"]);
    keys(&mut editor, "C-u");
    type_text(&mut editor, "Open");
    answer(&mut editor);
    assert_eq!(rows(&editor), Vec::<String>::new());
}

#[test]
fn ret_runs_the_command_and_closes_the_palette() {
    let mut editor = editor();
    let doc = open(&mut editor, "/w/a.rs", "abc\n");
    pick(&mut editor, "select_all");
    assert!(editor.picker().is_none());
    assert_eq!(crate::common::state(&editor), "#[abc\n|]#");
    pick(&mut editor, "insert_mode");
    assert_eq!(editor.mode(), Mode::Insert);
    keys(&mut editor, "esc");
    pick(&mut editor, "delete_selection");
    pick(&mut editor, "undo");
    assert_eq!(
        editor.document(doc).map(|d| d.text().to_string()).ok(),
        Some("abc\n".to_owned())
    );
}

#[test]
fn a_command_waiting_for_a_char_takes_the_next_key() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "abcxd\n");
    pick(&mut editor, "find_next_char");
    assert!(editor.picker().is_none());
    keys(&mut editor, "x");
    assert_eq!(crate::common::state(&editor), "#[abcx|]#d\n");
}

#[test]
fn the_count_and_register_go_to_the_chosen_command() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\nb\nc\nd\ne\n");
    keys(&mut editor, "3 space ?");
    assert_eq!(
        editor.picker().map(|p| p.kind().clone()),
        Some(PickerKind::Commands {
            count: NonZeroUsize::new(3),
            register: None
        })
    );
    choose(&mut editor, "move_line_down").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(crate::common::state(&editor), "a\nb\nc\n#[d|]#\ne\n");
    pick(&mut editor, "move_line_down");
    assert_eq!(crate::common::state(&editor), "a\nb\nc\nd\n#[e|]#\n");
    keys(&mut editor, "\" a space ?");
    choose(&mut editor, "yank").unwrap_or_else(|err| panic!("{err}"));
    let yanked = editor
        .registers()
        .get('a')
        .map(|texts| texts[0].to_string());
    assert_eq!(yanked.as_deref(), Some("e"));
}

#[test]
fn typed_commands_run_at_once_or_open_the_line_for_their_argument() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, "i x esc");
    pick(&mut editor, ":write");
    assert!(matches!(
        taken(&mut editor).as_slice(),
        [Request::Save { .. }]
    ));
    keys(&mut editor, "space ?");
    assert_eq!(
        choose(&mut editor, ":lsp-restart"),
        Err(querion_editor::EditorError::NoLanguageServer)
    );
    assert!(editor.picker().is_none());
    assert_eq!(editor.history().count(), 0);
    pick(&mut editor, ":open");
    let prompt = editor
        .prompt()
        .map(|p| (p.kind().clone(), p.input().to_owned(), p.cursor()));
    assert_eq!(prompt, Some((PromptKind::Command, "open ".to_owned(), 5)));
    type_text(&mut editor, "b.rs");
    keys(&mut editor, "ret");
    assert_eq!(
        taken(&mut editor),
        [Request::Open {
            path: PathBuf::from("b.rs"),
            place: Place::Focused,
        }]
    );
    assert_eq!(editor.history().collect::<Vec<_>>(), ["open b.rs"]);
}

#[test]
fn commands_opening_a_prompt_or_picker_open_it() {
    let mut editor = editor();
    pick(&mut editor, "command_mode");
    assert_eq!(
        editor.prompt().map(|p| p.kind().clone()),
        Some(PromptKind::Command)
    );
    keys(&mut editor, "esc");
    pick(&mut editor, "file_picker");
    assert!(matches!(
        editor.picker().map(|p| p.kind().clone()),
        Some(PickerKind::Files { .. })
    ));
    assert!(matches!(
        taken(&mut editor).as_slice(),
        [Request::ListFiles { .. }]
    ));
    keys(&mut editor, "esc");
    pick(&mut editor, "command_palette");
    let p = editor.picker().unwrap_or_else(|| panic!("closed"));
    assert!(matches!(p.kind(), PickerKind::Commands { .. }));
    assert_eq!(p.query(), "");
}

#[test]
fn a_failing_command_returns_its_error_and_closes_the_palette() {
    let mut editor = editor();
    editor.open_file(
        PathBuf::from("/w/a.bin"),
        FileText {
            read_only: Some(ReadOnly::Binary),
            ..FileText::new(Rope::from_str("ab\n"))
        },
        Place::Focused,
    );
    keys(&mut editor, "space ?");
    assert_eq!(
        choose(&mut editor, "delete_selection"),
        Err(querion_editor::EditorError::ReadOnly(ReadOnly::Binary))
    );
    assert!(editor.picker().is_none());
}

#[test]
fn esc_closes_the_palette_and_insert_mode_does_not_open_it() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, "space ? esc");
    assert!(editor.picker().is_none());
    assert_eq!(crate::common::state(&editor), "#[a|]#\n");
    editor.set_mode(Mode::Insert);
    editor
        .run(
            "command_palette",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.picker().is_none());
}

#[test]
fn split_keys_open_a_file_row_in_a_new_view() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    let from = editor.focused();
    for (key, axis) in [("C-v", Axis::Vertical), ("C-s", Axis::Horizontal)] {
        listed(&mut editor, &["b.rs"], true);
        keys(&mut editor, key);
        assert!(editor.picker().is_none());
        assert_eq!(
            taken(&mut editor),
            [Request::Open {
                path: PathBuf::from("/w/b.rs"),
                place: Place::Split { from, axis },
            }]
        );
        assert_eq!(editor.views().count(), 1);
    }
}

#[test]
fn split_keys_show_a_buffer_row_in_a_new_view_at_once() {
    let mut editor = editor();
    let a = open(&mut editor, "/w/a.rs", "a\n");
    let b = editor.open_document(Rope::from_str("b\n"), Some(PathBuf::from("/w/b.rs")));
    let first = editor.focused();
    keys(&mut editor, "space b");
    assert_eq!(rows(&editor), ["a.rs", "b.rs"]);
    keys(&mut editor, "down C-s");
    assert!(editor.picker().is_none());
    let second = editor.focused();
    assert_ne!(second, first);
    assert_eq!(editor.layout().leaves(), [first, second]);
    assert_eq!(editor.focused_view().document(), b);
    assert_eq!(
        editor.view(first).map(querion_editor::View::document),
        Ok(a)
    );
    assert_eq!(taken(&mut editor), []);
}

#[test]
fn split_keys_without_a_row_or_on_a_command_change_nothing() {
    let mut editor = editor();
    listed(&mut editor, &[], true);
    keys(&mut editor, "C-v");
    assert!(editor.picker().is_some());
    assert_eq!(editor.views().count(), 1);
    keys(&mut editor, "esc space ?");
    keys(&mut editor, "C-v");
    assert!(editor.picker().is_some());
    assert_eq!(editor.views().count(), 1);
}

fn cursor_line(editor: &Editor) -> usize {
    let text = editor.focused_document().text().slice(..);
    let primary = editor.focused_view().selection().primary();
    text.char_to_line(querion_editor::cursor_position(text, primary))
}

#[test]
fn space_j_lists_the_jumps_newest_first() {
    let mut editor = editor();
    keys(&mut editor, "space j");
    assert!(editor.picker().is_some());
    assert_eq!(rows(&editor), Vec::<String>::new());
    keys(&mut editor, "esc i h i esc");
    let a = open(&mut editor, "/w/a.rs", "zero\n  one\ntwo\n");
    keys(&mut editor, "2 G");
    open(&mut editor, "/w/b.rs", "b\n");
    editor
        .close_document(a)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "space j");
    assert_eq!(rows(&editor), ["a.rs:2:1", "a.rs:1:1", "[scratch]:1:2  hi"]);
    assert_eq!(editor.picker().map(Picker::kind), Some(&PickerKind::Jumps));
    keys(&mut editor, "ret");
    assert!(editor.picker().is_none());
    assert_eq!(
        taken(&mut editor),
        [Request::Open {
            path: PathBuf::from("/w/a.rs"),
            place: Place::Focused,
        }]
    );
    open(&mut editor, "/w/a.rs", "zero\n  one\ntwo\n");
    assert_eq!(cursor_line(&editor), 1);
    keys(&mut editor, "space j");
    assert_eq!(rows(&editor)[0], "b.rs:1:1  b");
}

#[test]
fn space_quote_lists_the_marks_in_letter_order() {
    let mut editor = editor();
    let a = open(&mut editor, "/w/a.rs", "zero\n\tone\ntwo\nthree\n");
    keys(&mut editor, "2 G M b g e M C g g l M a");
    keys(&mut editor, "space '");
    assert_eq!(
        rows(&editor),
        [
            "a  a.rs:1:2  zero",
            "b  a.rs:2:1  one",
            "C  a.rs:4:1  three"
        ]
    );
    assert_eq!(editor.picker().map(Picker::kind), Some(&PickerKind::Marks));
    keys(&mut editor, "down ret");
    assert_eq!(cursor_line(&editor), 1);
    keys(&mut editor, "C-o");
    assert_eq!(cursor_line(&editor), 0);
    let first = editor.focused();
    keys(&mut editor, "space ' down down C-v");
    assert_eq!(editor.views().count(), 2);
    assert_ne!(editor.focused(), first);
    assert_eq!(editor.focused_view().document(), a);
    assert_eq!(cursor_line(&editor), 3);
    keys(&mut editor, "C-o");
    assert_eq!(cursor_line(&editor), 0);
    editor.focus(first).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(cursor_line(&editor), 0);
}

#[test]
fn commands_run_from_the_palette_come_first_newest_first() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "abc\n");
    keys(&mut editor, "space ?");
    let plain = rows(&editor);
    keys(&mut editor, "esc");
    pick(&mut editor, "select_all");
    pick(&mut editor, "collapse_selection");
    pick(&mut editor, "select_all");
    keys(&mut editor, "space ?");
    let shown = rows(&editor);
    assert_eq!(shown[..2], ["select_all", "collapse_selection"]);
    assert_eq!(shown.len(), plain.len());
    let rest: Vec<&String> = plain
        .iter()
        .filter(|label| !["select_all", "collapse_selection"].contains(&label.as_str()))
        .collect();
    assert_eq!(shown[2..].iter().collect::<Vec<_>>(), rest);
    assert_eq!(selected(&editor).as_deref(), Some("select_all"));
    assert_eq!(
        editor.history_state().history.palette,
        ["select_all", "collapse_selection"]
    );
    keys(&mut editor, "down");
    assert_eq!(selected(&editor).as_deref(), Some("collapse_selection"));
    type_text(&mut editor, "select");
    answer(&mut editor);
    let mut fresh = self::editor();
    keys(&mut fresh, "space ?");
    type_text(&mut fresh, "select");
    answer(&mut fresh);
    assert_eq!(rows(&editor), rows(&fresh));
}

#[test]
fn recent_commands_come_from_the_history() {
    let mut editor = editor();
    editor.seed_history(querion_editor::History {
        version: querion_editor::SESSION_VERSION,
        palette: vec![
            ":write".to_owned(),
            "no_such_command".to_owned(),
            "undo".to_owned(),
            ":write".to_owned(),
        ],
        ..querion_editor::History::default()
    });
    keys(&mut editor, "space ?");
    let shown = rows(&editor);
    assert_eq!(shown[..2], [":write", "undo"]);
    assert_eq!(shown.iter().filter(|label| *label == ":write").count(), 1);
}

fn seeded(hidden: &[&str]) -> Editor {
    let mut editor = editor();
    let mut projects = RecentProjects::default();
    for (n, root) in ["/old", "/home/u", "/w", "/gone", "/home/u/code/x"]
        .into_iter()
        .enumerate()
    {
        projects.touch(ProjectAt::local(PathBuf::from(root)), n as u64);
    }
    editor.seed_projects(
        &projects,
        hidden
            .iter()
            .map(|root| ProjectAt::local(PathBuf::from(root)))
            .collect::<BTreeSet<_>>(),
    );
    editor.set_home(Some(PathBuf::from("/home/u")));
    editor
}

#[test]
fn space_o_lists_the_recent_projects_newest_first() {
    let mut editor = seeded(&["/gone"]);
    keys(&mut editor, "space o");
    assert_eq!(
        editor.picker().map(Picker::kind),
        Some(&PickerKind::Projects)
    );
    assert_eq!(rows(&editor), ["~/code/x", "~", "/old"]);
    keys(&mut editor, "down ret");
    assert!(editor.picker().is_none());
    assert_eq!(
        taken(&mut editor),
        [Request::OpenProject {
            project: ProjectAt::local(PathBuf::from("/home/u")),
            how: ProjectOpen::Switch,
        }]
    );
}

#[test]
fn c_o_in_the_project_picker_opens_a_new_window() {
    let mut editor = seeded(&["/gone"]);
    keys(&mut editor, "space o down C-o");
    assert!(editor.picker().is_none());
    assert_eq!(
        taken(&mut editor),
        [Request::OpenProject {
            project: ProjectAt::local(PathBuf::from("/home/u")),
            how: ProjectOpen::NewWindow,
        }]
    );
}

#[test]
fn a_project_opened_again_comes_back_first_and_shown() {
    let mut editor = seeded(&["/gone"]);
    editor.touch_project(ProjectAt::local(PathBuf::from("/gone")), 1);
    keys(&mut editor, "space o");
    assert_eq!(rows(&editor), ["/gone", "~/code/x", "~", "/old"]);
}

#[test]
fn a_project_does_not_open_in_a_split() {
    let mut editor = seeded(&[]);
    keys(&mut editor, "space o C-v");
    assert_eq!(editor.views().count(), 1);
    assert_eq!(taken(&mut editor), []);
}

#[test]
fn a_gone_project_is_told_and_leaves_the_list() {
    let mut editor = seeded(&[]);
    editor.project_gone(&ProjectAt::local(PathBuf::from("/home/u/code/x")));
    assert_eq!(editor.message(), Some("~/code/x no longer exists"));
    keys(&mut editor, "esc space o");
    assert_eq!(rows(&editor), ["/gone", "~", "/old"]);
    let state = editor.projects_state();
    assert_eq!(
        state.forgotten.keys().collect::<Vec<_>>(),
        [&ProjectAt::local(PathBuf::from("/home/u/code/x"))]
    );
}

fn kind_name(editor: &Editor) -> &'static str {
    editor
        .picker()
        .map_or("none", |picker| picker.kind().name())
}

fn title_text(editor: &Editor) -> Option<String> {
    let parts = editor.picker()?.title()?;
    Some(
        parts
            .iter()
            .map(|part| part.text.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

#[test]
fn a_prefix_switches_the_file_picker_and_deleting_it_switches_back() {
    let mut editor = editor();
    listed(&mut editor, &["a.rs"], true);
    type_text(&mut editor, ">sav");
    assert_eq!(kind_name(&editor), "commands");
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!(picker.query(), "sav");
    assert_eq!(picker.prefix(), Some(querion_editor::Prefix::Commands));
    assert_eq!(title_text(&editor).as_deref(), Some("Commands"));
    keys(&mut editor, "home backspace");
    assert_eq!(kind_name(&editor), "files");
    assert_eq!(editor.picker().map(Picker::query), Some("sav"));
    assert!(
        taken(&mut editor)
            .iter()
            .any(|request| matches!(request, Request::ListFiles { .. }))
    );
    keys(&mut editor, "end C-u");
    type_text(&mut editor, "/fn");
    assert_eq!(kind_name(&editor), "grep");
    assert_eq!(editor.picker().map(Picker::query), Some("fn"));
    assert_eq!(title_text(&editor).as_deref(), Some("Grep .* Aa ab"));
    keys(&mut editor, "backspace backspace backspace");
    assert_eq!(kind_name(&editor), "files");
    assert_eq!(editor.picker().map(Picker::query), Some(""));
}

#[test]
fn an_escaped_prefix_char_finds_a_file_named_with_it() {
    let mut editor = editor();
    listed(&mut editor, &["a.rs", ">x.rs"], true);
    type_text(&mut editor, "\\>x");
    assert_eq!(kind_name(&editor), "files");
    answer(&mut editor);
    assert_eq!(rows(&editor), [">x.rs"]);
    keys(&mut editor, "C-u");
    type_text(&mut editor, "@x");
    assert_eq!(kind_name(&editor), "files");
}

#[test]
fn colon_goes_to_a_line_and_pushes_a_jump() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "one\ntwo\nthree\nfour\n");
    listed(&mut editor, &["a.rs"], true);
    type_text(&mut editor, ":");
    assert_eq!(kind_name(&editor), "line");
    assert_eq!(title_text(&editor).as_deref(), Some("Go to line"));
    assert_eq!(
        editor.picker().and_then(Picker::note),
        Some("line 1 of 4, type a line number")
    );
    type_text(&mut editor, "x");
    assert_eq!(
        editor.picker().and_then(Picker::note),
        Some("not a line number")
    );
    keys(&mut editor, "backspace");
    type_text(&mut editor, "3:2");
    assert_eq!(rows(&editor), ["go to line 3, column 2"]);
    keys(&mut editor, "C-u");
    type_text(&mut editor, "99");
    assert_eq!(rows(&editor), ["go to line 4"]);
    keys(&mut editor, "C-u");
    type_text(&mut editor, "3");
    let jumps = editor.focused_view().jumps().entries().len();
    keys(&mut editor, "ret");
    assert!(editor.picker().is_none());
    assert_eq!(cursor_line(&editor), 2);
    assert_eq!(editor.focused_view().jumps().entries().len(), jumps + 1);
}

#[test]
fn question_mark_lists_the_prefixes_and_ret_types_one() {
    let mut editor = editor();
    listed(&mut editor, &["a.rs"], true);
    type_text(&mut editor, "?");
    assert_eq!(kind_name(&editor), "prefixes");
    assert_eq!(
        rows(&editor),
        [
            ">  Commands  Run a command",
            "/  Grep  Search the text of the project's files",
            ":  Go to line  Go to a line of the focused file",
            "@  Outline  Go to a symbol of the focused file",
            "#  Workspace symbols  Search the symbols of the workspace",
            "?  Prefixes  List the prefixes",
        ]
    );
    keys(&mut editor, "down ret");
    assert_eq!(kind_name(&editor), "grep");
    assert_eq!(
        editor.picker().and_then(Picker::prefix),
        Some(querion_editor::Prefix::Grep)
    );
}

#[test]
fn field_filters_match_one_column() {
    let mut editor = editor();
    keys(&mut editor, "space ?");
    type_text(&mut editor, "%doc:'register");
    answer(&mut editor);
    let found = rows(&editor);
    assert!(found.contains(&"yank".to_owned()), "{found:?}");
    assert!(!found.contains(&"undo".to_owned()), "{found:?}");
    keys(&mut editor, "esc");
    listed(
        &mut editor,
        &["src/a.rs", "tests/a.rs", "src/test_b.rs", "b.rs"],
        true,
    );
    type_text(&mut editor, "%path:src");
    answer(&mut editor);
    assert_eq!(rows(&editor), ["src/a.rs", "src/test_b.rs"]);
    keys(&mut editor, "C-u");
    type_text(&mut editor, "rs !%path:test");
    answer(&mut editor);
    assert_eq!(rows(&editor), ["b.rs", "src/a.rs"]);
    keys(&mut editor, "C-u");
    type_text(&mut editor, "%foo:x");
    answer(&mut editor);
    assert_eq!(rows(&editor), Vec::<String>::new());
    assert_eq!(
        picker::unknown_column(
            "%foo:x",
            PickerKind::Files {
                root: PathBuf::from(ROOT)
            }
            .columns()
        )
        .as_deref(),
        Some("unknown column %foo, columns: path")
    );
}
