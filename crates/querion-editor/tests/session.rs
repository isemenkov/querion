use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use crate::common::keys;
use querion_config::keymap::{self, KeymapFile};
use querion_core::{Range, Rope, Selection};
use querion_editor::{
    Axis, DocumentId, Editor, FileText, History, Keymap, Place, ReadOnly, Request, SESSION_VERSION,
    SavedLayout, SavedSelection, SavedSpot, SavedView, SavedWindow, Where, Workspace, hex,
};

const A: &str = "/p/a.txt";
const B: &str = "/p/b.txt";

fn text(lines: usize) -> String {
    (0..lines).fold(String::new(), |mut text, n| {
        text.push_str("line ");
        text.push_str(&n.to_string());
        text.push('\n');
        text
    })
}

fn file(text: &str) -> FileText {
    FileText::new(Rope::from_str(text))
}

fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let keymap = Keymap::resolve(
        &keymap::defaults(),
        &KeymapFile::default(),
        editor.registry(),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_directories(PathBuf::from("/p"), PathBuf::from("/p"));
    editor
}

fn open(editor: &mut Editor, path: &str, text: &str) -> DocumentId {
    editor.open_file(PathBuf::from(path), file(text), Place::Focused)
}

fn select(editor: &mut Editor, selection: Selection) {
    let view = editor.focused();
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
}

fn size_all(editor: &mut Editor, rows: usize) {
    let views: Vec<_> = editor.views().map(|(id, _)| id).collect();
    for view in views {
        editor
            .set_view_size(view, rows, 80)
            .unwrap_or_else(|err| panic!("{err}"));
    }
}

/// The restored-open paths among the queued requests, in order.
fn restored_opens(editor: &mut Editor) -> Vec<PathBuf> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Open {
                path,
                place: Place::Restored,
            } => Some(path),
            _ => None,
        })
        .collect()
}

fn opens(editor: &mut Editor) -> Vec<(PathBuf, Place)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Open { path, place } => Some((path, place)),
            _ => None,
        })
        .collect()
}

fn answer(editor: &mut Editor, path: &str, text: &str) {
    editor.open_file(PathBuf::from(path), file(text), Place::Restored);
}

fn restore(workspace: Workspace) -> (Editor, Vec<PathBuf>) {
    let mut editor = editor();
    editor.take_requests();
    editor.restore_session(workspace);
    let opens = restored_opens(&mut editor);
    (editor, opens)
}

fn session(editor: &Editor) -> Workspace {
    editor.session().unwrap_or_else(|| panic!("no workspace"))
}

fn selection(ranges: &[(usize, usize)], primary: usize) -> Selection {
    let ranges = ranges.iter().map(|&(a, h)| Range::new(a, h)).collect();
    Selection::new(ranges, primary).unwrap_or_else(|err| panic!("{err}"))
}

fn saved(selection: &Selection) -> SavedSelection {
    SavedSelection::from(selection)
}

fn view(path: &str, selection: &Selection) -> SavedView {
    SavedView {
        path: PathBuf::from(path),
        selection: saved(selection),
        top: 0,
        jumps: Vec::new(),
        jump_position: 0,
    }
}

fn workspace(layout: SavedLayout, focused: usize) -> Workspace {
    Workspace {
        version: SESSION_VERSION,
        root: PathBuf::from("/p"),
        windows: vec![SavedWindow {
            layout,
            focused,
            docks: querion_editor::SavedDocks::default(),
            focus_panel: None,
        }],
        active: 0,
        marks: BTreeMap::new(),
    }
}

fn split(axis: querion_editor::SavedAxis, children: Vec<SavedLayout>) -> SavedLayout {
    SavedLayout::Split { axis, children }
}

fn path_of(editor: &Editor, document: DocumentId) -> Option<PathBuf> {
    editor
        .document(document)
        .ok()
        .and_then(|doc| doc.path().map(Path::to_path_buf))
}

/// A, then B split right of it, then A again split below B; jumps, a
/// mark, several ranges and scrolled views.
fn worked_editor() -> Editor {
    let mut editor = editor();
    open(&mut editor, A, &text(60));
    size_all(&mut editor, 10);
    keys(&mut editor, "g e");
    keys(&mut editor, "M a");
    select(&mut editor, selection(&[(14, 10), (30, 33)], 1));
    editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    open(&mut editor, B, &text(40));
    size_all(&mut editor, 10);
    keys(&mut editor, "g e");
    keys(&mut editor, "M b");
    editor
        .split_view(Axis::Horizontal)
        .unwrap_or_else(|err| panic!("{err}"));
    size_all(&mut editor, 10);
    keys(&mut editor, "g g");
    let b = editor.focused_view().document();
    let a = editor
        .views()
        .find(|(_, view)| view.document() != b)
        .map_or_else(|| panic!("no view on a"), |(id, _)| id);
    editor.focus(a).unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
    editor
}

#[test]
fn a_restored_session_comes_back_the_same_once_its_files_open() {
    let before = worked_editor();
    let saved = session(&before);
    assert_eq!(saved.marks.len(), 2);
    let (mut after, opens) = restore(saved.clone());
    assert_eq!(opens, [PathBuf::from(A), PathBuf::from(B)]);
    answer(&mut after, B, &text(40));
    answer(&mut after, A, &text(60));
    assert!(!after.is_restoring());
    assert_eq!(session(&after), saved);
    assert_eq!(after.documents().count(), 2);
    let leaves = after.layout().leaves();
    assert_eq!(leaves.len(), 3);
    assert_eq!(
        path_of(&after, after.focused_view().document()),
        Some(PathBuf::from(A))
    );
    assert_eq!(
        after.focused_view().selection(),
        &selection(&[(14, 10), (30, 33)], 1)
    );
    assert_eq!(after.message(), None);
}

#[test]
fn views_wait_on_an_empty_scratch_and_keep_the_saved_layout() {
    let ws = workspace(
        split(
            querion_editor::SavedAxis::Vertical,
            vec![
                SavedLayout::View(view(A, &Selection::point(3))),
                SavedLayout::View(view(A, &Selection::point(8))),
                SavedLayout::View(view(B, &Selection::point(1))),
            ],
        ),
        1,
    );
    let (mut editor, opens) = restore(ws);
    assert_eq!(opens, [PathBuf::from(A), PathBuf::from(B)]);
    assert!(editor.is_restoring());
    assert_eq!(editor.documents().count(), 1);
    assert_eq!(editor.focused_document().text().len_chars(), 0);
    let leaves = editor.layout().leaves();
    assert_eq!(editor.focused(), leaves[1]);
    answer(&mut editor, A, "0123456789\n");
    assert_eq!(editor.focused(), leaves[1]);
    assert_eq!(editor.focused_view().selection(), &Selection::single(8, 9));
    assert_eq!(editor.focused_view().jumps().entries(), []);
    let first = editor.view(leaves[0]).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(first.selection(), &Selection::single(3, 4));
    assert_eq!(first.document(), editor.focused_view().document());
    assert_eq!(editor.documents().count(), 2);
    answer(&mut editor, B, "xyz\n");
    assert_eq!(editor.documents().count(), 2);
    assert!(editor.documents().all(|(_, doc)| doc.path().is_some()));
}

#[test]
fn a_waiting_view_says_after_the_delay_which_file_it_waits_for() {
    let ws = workspace(
        split(
            querion_editor::SavedAxis::Vertical,
            vec![
                SavedLayout::View(view(A, &Selection::point(3))),
                SavedLayout::View(view(B, &Selection::point(1))),
            ],
        ),
        0,
    );
    let (mut editor, _) = restore(ws);
    let leaves = editor.layout().leaves();
    let start = std::time::Instant::now();
    editor.tick_activities(start);
    assert!(!editor.view_loading(leaves[0]));
    assert!(editor.tick_activities(start + querion_editor::LOADER_DELAY));
    assert!(editor.view_loading(leaves[0]) && editor.view_loading(leaves[1]));
    assert_eq!(editor.waiting_name(leaves[0]).as_deref(), Some("a.txt"));
    assert_eq!(editor.waiting_name(leaves[1]).as_deref(), Some("b.txt"));
    answer(&mut editor, A, "a\n");
    assert!(editor.tick_activities(start + querion_editor::LOADER_DELAY * 2));
    assert!(!editor.view_loading(leaves[0]) && editor.view_loading(leaves[1]));
    assert_eq!(editor.waiting_name(leaves[0]), None);
}

#[test]
fn a_shorter_file_clamps_and_fits_the_selection() {
    let ws = workspace(
        SavedLayout::View(SavedView {
            top: 50,
            ..view(A, &Selection::single(40, 90))
        }),
        0,
    );
    let (mut editor, _) = restore(ws.clone());
    answer(&mut editor, A, "ab\ncd\n");
    assert_eq!(editor.focused_view().selection(), &Selection::single(6, 6));
    assert!(editor.focused_view().top() <= 2);
    let (mut editor, _) = restore(workspace(
        SavedLayout::View(view(A, &Selection::single(2, 3))),
        0,
    ));
    answer(&mut editor, A, "ae\u{301}x\r\ny");
    assert_eq!(editor.focused_view().selection(), &Selection::single(1, 3));
    let (mut editor, _) = restore(workspace(
        SavedLayout::View(view(A, &Selection::point(5))),
        0,
    ));
    answer(&mut editor, A, "ae\u{301}x\r\ny");
    assert_eq!(editor.focused_view().selection(), &Selection::single(3, 4));
}

#[test]
fn a_binary_file_restored_as_its_dump_clamps_the_selection() {
    let (mut editor, _) = restore(workspace(
        SavedLayout::View(SavedView {
            top: 50,
            ..view(A, &Selection::single(400, 900))
        }),
        0,
    ));
    let dump = FileText {
        read_only: Some(ReadOnly::Hex),
        ..FileText::new(hex::dump(b"a\0b"))
    };
    let end = dump.text.len_chars();
    editor.open_file(PathBuf::from(A), dump, Place::Restored);
    assert_eq!(editor.focused_document().read_only(), Some(ReadOnly::Hex));
    assert_eq!(
        editor.focused_view().selection(),
        &Selection::single(end, end)
    );
    assert!(editor.focused_view().top() <= 1);
}

#[test]
fn a_file_that_fails_closes_its_views_and_is_counted() {
    let ws = workspace(
        split(
            querion_editor::SavedAxis::Horizontal,
            vec![
                SavedLayout::View(view(A, &Selection::point(0))),
                SavedLayout::View(view(B, &Selection::point(0))),
                SavedLayout::View(view(B, &Selection::point(0))),
            ],
        ),
        2,
    );
    let (mut editor, _) = restore(ws.clone());
    editor.restore_failed(Path::new(B));
    assert_eq!(editor.layout().leaves().len(), 1);
    assert_eq!(editor.message(), None);
    answer(&mut editor, A, "a\n");
    assert_eq!(
        editor.message(),
        Some("1 file from the last session could not be opened")
    );
    assert_eq!(editor.documents().count(), 1);
    let (mut editor, _) = restore(ws);
    editor.restore_failed(Path::new(A));
    editor.restore_failed(Path::new(B));
    assert_eq!(editor.layout().leaves().len(), 1);
    assert_eq!(editor.focused_document().text().len_chars(), 0);
    assert!(editor.dashboard().is_some());
    assert!(editor.focused_document().path().is_none());
    assert_eq!(editor.documents().count(), 1);
    assert_eq!(
        editor.message(),
        Some("2 files from the last session could not be opened")
    );
    assert!(editor.session().is_none());
}

#[test]
fn a_view_left_before_its_file_arrives_is_not_taken_over() {
    let ws = workspace(
        split(
            querion_editor::SavedAxis::Vertical,
            vec![
                SavedLayout::View(view(A, &Selection::point(0))),
                SavedLayout::View(view(B, &Selection::point(0))),
            ],
        ),
        0,
    );
    let (mut editor, _) = restore(ws);
    open(&mut editor, "/p/c.txt", "c\n");
    answer(&mut editor, A, "a\n");
    assert_eq!(
        path_of(&editor, editor.focused_view().document()),
        Some(PathBuf::from("/p/c.txt"))
    );
    assert!(editor.document_at(Path::new(A)).is_none());
    answer(&mut editor, B, "b\n");
    assert!(editor.document_at(Path::new(B)).is_some());
}

fn spot(path: &str, at: usize, line: usize) -> SavedSpot {
    SavedSpot {
        path: PathBuf::from(path),
        selection: saved(&Selection::single(at, at + 1)),
        line,
        column: 0,
    }
}

#[test]
fn jumps_and_marks_reopen_their_files() {
    let mut ws = workspace(
        SavedLayout::View(SavedView {
            jumps: vec![spot(B, 7, 1)],
            jump_position: 1,
            ..view(A, &Selection::single(0, 1))
        }),
        0,
    );
    ws.marks.insert('a', spot(B, 14, 2));
    let (mut editor, _) = restore(ws);
    answer(&mut editor, A, "a\n");
    keys(&mut editor, "C-o");
    assert_eq!(opens(&mut editor), [(PathBuf::from(B), Place::Focused)]);
    editor.open_file(PathBuf::from(B), file(&text(5)), Place::Focused);
    assert_eq!(editor.focused_view().selection(), &Selection::single(7, 8));
    keys(&mut editor, "g g");
    keys(&mut editor, "' a");
    assert_eq!(
        editor.focused_view().selection(),
        &Selection::single(14, 15)
    );
}

#[test]
fn a_jump_to_a_file_still_being_restored_waits_for_it() {
    let mut ws = workspace(
        split(
            querion_editor::SavedAxis::Vertical,
            vec![
                SavedLayout::View(SavedView {
                    jumps: vec![spot(B, 7, 1)],
                    jump_position: 1,
                    ..view(A, &Selection::single(0, 1))
                }),
                SavedLayout::View(view(B, &Selection::point(0))),
            ],
        ),
        0,
    );
    ws.marks.insert('a', spot(B, 14, 2));
    let (mut editor, _) = restore(ws);
    answer(&mut editor, A, "a\n");
    keys(&mut editor, "C-o");
    assert_eq!(opens(&mut editor), []);
    answer(&mut editor, B, &text(5));
    assert_eq!(
        path_of(&editor, editor.focused_view().document()),
        Some(PathBuf::from(B))
    );
    assert_eq!(editor.focused_view().selection(), &Selection::single(7, 8));
    assert_eq!(
        editor
            .documents()
            .filter(|(_, doc)| doc.path() == Some(Path::new(B)))
            .count(),
        1
    );
    assert!(matches!(
        editor.focused_view().jumps().entries()[0].at(),
        Where::Open(_)
    ));
}

#[test]
fn scratch_views_are_left_out_and_their_splits_collapse() {
    let mut editor = editor();
    assert!(editor.session().is_none());
    open(&mut editor, A, "a\n");
    editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .split_view(Axis::Horizontal)
        .unwrap_or_else(|err| panic!("{err}"));
    let scratch = editor.open_document(Rope::from_str("s"), None);
    editor
        .show_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "M a");
    let ws = session(&editor);
    assert!(ws.marks.is_empty());
    assert_eq!(ws.windows[0].focused, 0);
    assert_eq!(
        ws.windows[0].layout,
        split(
            querion_editor::SavedAxis::Vertical,
            vec![
                SavedLayout::View(view(A, &Selection::single(0, 1))),
                SavedLayout::View(view(A, &Selection::single(0, 1))),
            ]
        )
    );
}

#[test]
fn a_non_utf8_path_is_kept_exactly() {
    let mut editor = editor();
    let path = PathBuf::from(OsString::from_vec(b"/p/\xff.txt".to_vec()));
    editor.open_file(path.clone(), file("x\n"), Place::Focused);
    let ws = session(&editor);
    let SavedLayout::View(saved) = &ws.windows[0].layout else {
        panic!("not one view");
    };
    assert_eq!(saved.path, path);
}

#[test]
fn closed_spots_are_kept_and_scratch_ones_dropped() {
    let mut editor = editor();
    let b = open(&mut editor, B, &text(10));
    keys(&mut editor, "g e");
    let a = open(&mut editor, A, &text(10));
    keys(&mut editor, "g e");
    let scratch = editor.open_document(Rope::from_str("s\ns\n"), None);
    editor
        .show_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    for document in [a, b] {
        editor
            .close_document(document)
            .unwrap_or_else(|err| panic!("{err}"));
    }
    keys(&mut editor, "g e");
    editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    open(&mut editor, "/p/c.txt", "c\n");
    let jumps = editor.focused_view().jumps();
    assert_eq!((jumps.entries().len(), jumps.position()), (6, 6));
    assert!(matches!(jumps.entries()[0].at(), Where::Closed { .. }));
    let ws = session(&editor);
    let SavedLayout::View(saved) = &ws.windows[0].layout else {
        panic!("not one view");
    };
    let paths: Vec<&Path> = saved.jumps.iter().map(|spot| spot.path.as_path()).collect();
    assert_eq!(
        paths,
        [Path::new(B), Path::new(B), Path::new(A), Path::new(A)]
    );
    assert_eq!(saved.jump_position, 4);
    assert_eq!(saved.jumps[0].line, 0);
    assert_eq!(saved.jumps[1].line, saved.jumps[3].line);
    assert!(saved.jumps[3].line > 0);
}

#[test]
fn the_history_seeds_prompts_and_registers() {
    let mut editor = editor();
    open(&mut editor, A, "abc\n");
    editor.seed_history(History {
        version: SESSION_VERSION,
        commands: vec!["first".to_owned(), "w".to_owned()],
        searches: vec!["abc".to_owned()],
        registers: BTreeMap::from([('a', vec!["X".to_owned()]), ('+', vec!["clip".to_owned()])]),
        palette: vec!["undo".to_owned()],
        ..History::default()
    });
    keys(&mut editor, ":");
    keys(&mut editor, "up");
    assert_eq!(
        editor.prompt().map(|p| p.input().to_owned()),
        Some("w".to_owned())
    );
    keys(&mut editor, "esc");
    keys(&mut editor, "\" a p");
    assert_eq!(editor.focused_document().text(), "aXbc\n");
    let state = editor.history_state();
    assert_eq!(state.history.commands, ["first", "w"]);
    assert_eq!(state.history.searches, ["abc"]);
    assert_eq!(state.history.palette, ["undo"]);
    assert_eq!(
        state.history.registers.get(&'a'),
        Some(&vec!["X".to_owned()])
    );
    assert!(!state.history.registers.contains_key(&'+'));
    assert!(state.set_registers.is_empty());
    keys(&mut editor, "y");
    let state = editor.history_state();
    assert!(state.set_registers.contains(&'"'));
    assert_eq!(
        state.history.registers.get(&'"'),
        Some(&vec!["X".to_owned()])
    );
}

#[test]
fn a_register_too_large_is_not_kept() {
    let mut editor = editor();
    let big = "x".repeat(querion_editor::REGISTER_CAP + 1);
    open(&mut editor, A, &big);
    keys(&mut editor, "%");
    keys(&mut editor, "\" b y");
    let state = editor.history_state();
    assert!(!state.history.registers.contains_key(&'b'));
    assert!(state.set_registers.contains(&'b'));
}

#[test]
fn every_window_comes_back_with_its_layout() {
    let mut editor = editor();
    open(&mut editor, A, "a\n");
    let second = editor.new_window();
    let third = editor.new_window();
    assert_eq!(editor.show_window(second), Ok(()));
    open(&mut editor, B, "b\n");
    editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.show_window(third), Ok(()));
    keys(&mut editor, "M a");
    let ws = session(&editor);
    assert_eq!(ws.windows.len(), 3);
    assert_eq!(ws.active, 2);
    assert!(ws.marks.contains_key(&'a'));
    assert!(matches!(ws.windows[1].layout, SavedLayout::Split { .. }));
    let mut restored = editor_restoring(ws.clone());
    assert_eq!(restored.windows().len(), 3);
    let active = restored.active_window();
    assert_eq!(restored.window_number(active), Some((3, 3)));
    let requests = restored.take_requests();
    let new_windows = requests
        .iter()
        .filter(|request| matches!(request, Request::NewWindow { .. }))
        .count();
    assert_eq!(new_windows, 2);
    let mut opens: Vec<&PathBuf> = requests
        .iter()
        .filter_map(|request| match request {
            Request::Open {
                path,
                place: Place::Restored,
            } => Some(path),
            _ => None,
        })
        .collect();
    opens.sort();
    assert_eq!(opens, [&PathBuf::from(A), &PathBuf::from(B)]);
    restored.open_file(PathBuf::from(A), file("a\n"), Place::Restored);
    restored.open_file(PathBuf::from(B), file("b\n"), Place::Restored);
    assert!(!restored.is_restoring());
    assert_eq!(restored.session(), Some(ws));
}

fn editor_restoring(ws: Workspace) -> Editor {
    let mut editor = editor();
    editor.restore_session(ws);
    editor
}

#[test]
fn a_closed_window_is_gone_from_the_next_write() {
    let mut editor = editor();
    open(&mut editor, A, "a\n");
    let second = editor.new_window();
    assert_eq!(session(&editor).windows.len(), 2);
    editor
        .close_window(second)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(session(&editor).windows.len(), 1);
}

#[test]
fn a_window_of_scratches_alone_is_left_out() {
    let mut editor = editor();
    open(&mut editor, A, "a\n");
    let second = editor.new_window();
    assert_eq!(editor.show_window(second), Ok(()));
    let scratch = editor.open_document(Rope::from_str("s"), None);
    editor
        .show_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    let ws = session(&editor);
    assert_eq!(ws.windows.len(), 1);
    assert_eq!(ws.active, 0);
}

#[test]
fn a_workspace_of_the_old_shape_is_not_read() {
    let old = r#"{"version":1,"root":"/p","layout":{"view":{"path":"/p/a.txt","selection":{"ranges":[[0,0]],"primary":0},"top":0,"jumps":[],"jump-position":0}},"focused":0,"marks":{}}"#;
    assert!(serde_json::from_str::<Workspace>(old).is_err());
}
