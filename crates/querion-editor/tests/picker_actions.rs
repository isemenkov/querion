use std::path::PathBuf;

use crate::common::{keys, taken};
use crate::picker::{answer, editor, listed, open, rows, selected, type_text};
use querion_editor::{Editor, History, Place, Request, SESSION_VERSION};

fn opens(editor: &mut Editor) -> Vec<(PathBuf, Place)> {
    taken(editor)
        .into_iter()
        .filter_map(|request| match request {
            Request::Open { path, place } => Some((path, place)),
            _ => None,
        })
        .collect()
}

fn marked(editor: &Editor) -> usize {
    editor
        .picker()
        .map_or(0, querion_editor::Picker::marked_count)
}

#[test]
fn tab_marks_and_moves_and_a_a_marks_every_row_both_ways() {
    let mut editor = editor();
    listed(&mut editor, &["a.rs", "b.rs", "c.rs"], true);
    keys(&mut editor, "tab");
    assert_eq!(
        (marked(&editor), selected(&editor).as_deref()),
        (1, Some("b.rs"))
    );
    keys(&mut editor, "S-tab");
    assert_eq!(
        (marked(&editor), selected(&editor).as_deref()),
        (2, Some("a.rs"))
    );
    keys(&mut editor, "tab");
    assert_eq!(marked(&editor), 1);
    keys(&mut editor, "A-a");
    assert_eq!(marked(&editor), 3);
    keys(&mut editor, "A-a");
    assert_eq!(marked(&editor), 0);
    keys(&mut editor, "esc space ?");
    keys(&mut editor, "tab");
    assert_eq!(marked(&editor), 0);
    assert_eq!(
        editor.picker().and_then(querion_editor::Picker::selected),
        Some(1)
    );
}

#[test]
fn ret_with_marked_files_opens_the_selected_in_view_and_the_rest_as_tabs() {
    let mut editor = editor();
    listed(&mut editor, &["a.rs", "b.rs", "c.rs", "d.rs"], true);
    keys(&mut editor, "A-a down down ret");
    assert!(editor.picker().is_none());
    assert_eq!(
        opens(&mut editor),
        [
            (PathBuf::from("/w/c.rs"), Place::Focused),
            (PathBuf::from("/w/a.rs"), Place::Tab),
            (PathBuf::from("/w/b.rs"), Place::Tab),
            (PathBuf::from("/w/d.rs"), Place::Tab),
        ]
    );
    listed(&mut editor, &["a.rs", "b.rs", "c.rs"], true);
    keys(&mut editor, "down tab tab ret");
    assert_eq!(
        opens(&mut editor),
        [
            (PathBuf::from("/w/b.rs"), Place::Focused),
            (PathBuf::from("/w/c.rs"), Place::Tab),
        ]
    );
}

#[test]
fn a_tab_opens_its_file_in_no_view() {
    let mut editor = editor();
    let before = editor.focused_view().document();
    let id = editor.open_file(
        PathBuf::from("/w/t.rs"),
        querion_editor::FileText::new(querion_core::Rope::from_str("t")),
        Place::Tab,
    );
    assert_eq!(editor.focused_view().document(), before);
    assert!(editor.tabs().contains(&id));
}

#[test]
fn splits_stop_where_there_is_no_room_and_the_rest_are_tabs() {
    let mut editor = editor();
    let view = editor.focused();
    editor
        .set_view_size(view, 40, 50)
        .unwrap_or_else(|err| panic!("{err}"));
    listed(&mut editor, &["a.rs", "b.rs", "c.rs", "d.rs", "e.rs"], true);
    keys(&mut editor, "A-a C-v");
    assert_eq!(
        editor.message(),
        Some("no room for 3 more splits; opened as tabs")
    );
    let places: Vec<Place> = opens(&mut editor)
        .into_iter()
        .map(|(_, place)| place)
        .collect();
    let split = Place::Split {
        from: view,
        axis: querion_editor::Axis::Vertical,
    };
    assert_eq!(places, [split, split, Place::Tab, Place::Tab, Place::Tab]);
}

#[test]
fn a_d_closes_unmodified_buffers_and_keeps_the_modified() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "a\n");
    keys(&mut editor, "i x esc");
    open(&mut editor, "/w/b.rs", "b\n");
    open(&mut editor, "/w/c.rs", "c\n");
    keys(&mut editor, "space b");
    assert_eq!(rows(&editor), ["c.rs", "b.rs", "a.rs  [+]"]);
    keys(&mut editor, "down tab tab A-d");
    assert_eq!(editor.message(), Some("1 buffer has unsaved changes"));
    assert!(editor.picker().is_some());
    assert_eq!(rows(&editor), ["c.rs", "a.rs  [+]"]);
    assert_eq!(selected(&editor).as_deref(), Some("c.rs"));
    assert_eq!(marked(&editor), 1);
    keys(&mut editor, "A-w");
    let saves: Vec<PathBuf> = taken(&mut editor)
        .into_iter()
        .filter_map(|request| match request {
            Request::Save { path, .. } => Some(path),
            _ => None,
        })
        .collect();
    assert_eq!(saves, [PathBuf::from("/w/a.rs")]);
    keys(&mut editor, "A-a A-a up A-d");
    assert_eq!(editor.message(), Some("1 buffer has unsaved changes"));
}

#[test]
fn queries_are_kept_per_kind_and_browsed_with_their_prefix() {
    let mut editor = editor();
    editor.seed_history(History {
        version: SESSION_VERSION,
        picker: [(
            "files".to_owned(),
            vec!["main".to_owned(), "lib".to_owned()],
        )]
        .into(),
        ..History::default()
    });
    listed(&mut editor, &["main.rs", "lib.rs", "mod.rs"], true);
    type_text(&mut editor, "mo");
    answer(&mut editor);
    keys(&mut editor, "ret");
    taken(&mut editor);
    listed(&mut editor, &["main.rs"], true);
    keys(&mut editor, "C-up");
    assert_eq!(
        editor.picker().map(querion_editor::Picker::query),
        Some("mo")
    );
    keys(&mut editor, "C-up");
    assert_eq!(
        editor.picker().map(querion_editor::Picker::query),
        Some("lib")
    );
    keys(&mut editor, "C-down C-down");
    assert_eq!(editor.picker().map(querion_editor::Picker::query), Some(""));
    type_text(&mut editor, "m");
    keys(&mut editor, "C-up");
    assert_eq!(
        editor.picker().map(querion_editor::Picker::query),
        Some("mo")
    );
    keys(&mut editor, "C-up");
    assert_eq!(
        editor.picker().map(querion_editor::Picker::query),
        Some("main")
    );
    keys(&mut editor, "esc space b C-up");
    assert_eq!(editor.picker().map(querion_editor::Picker::query), Some(""));
    assert_eq!(
        editor.history_state().history.picker.get("files"),
        Some(&vec!["main".to_owned(), "lib".to_owned(), "mo".to_owned()])
    );
}
