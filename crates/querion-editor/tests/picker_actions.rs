use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::common::{keys, taken};
use crate::picker::{answer, editor, listed, open, rows, selected, type_text};
use querion_editor::{
    Editor, History, PickerKind, Place, ProjectAt, RecentProjects, Request, SESSION_VERSION, Visit,
};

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
fn a_d_removes_jumps_and_deletes_marks() {
    let mut editor = editor();
    open(&mut editor, "/w/a.rs", "zero\none\ntwo\nthree\n");
    keys(&mut editor, "g e g g 2 G");
    keys(&mut editor, "space j");
    let before = rows(&editor);
    assert!(before.len() >= 2, "{before:?}");
    keys(&mut editor, "A-d");
    assert_eq!(rows(&editor), before[1..]);
    keys(&mut editor, "esc");
    assert_eq!(
        editor.focused_view().jumps().entries().len(),
        before.len() - 1
    );
    keys(&mut editor, "M a g e M b space '");
    assert_eq!(rows(&editor).len(), 2);
    keys(&mut editor, "tab tab A-d");
    assert_eq!(rows(&editor), Vec::<String>::new());
    keys(&mut editor, "esc");
    assert!(
        editor
            .run("goto_mark", {
                let mut invocation = querion_editor::Invocation::new(std::time::Instant::now());
                invocation.char = Some('a');
                invocation
            })
            .is_err()
    );
}

#[test]
fn a_forgotten_project_is_gone_from_the_next_list() {
    let mut editor = editor();
    let mut projects = RecentProjects::default();
    projects.touch(ProjectAt::local(PathBuf::from("/p1")), 1);
    projects.touch(ProjectAt::local(PathBuf::from("/p2")), 2);
    editor.seed_projects(&projects, BTreeSet::new());
    keys(&mut editor, "space o");
    assert_eq!(rows(&editor), ["/p2", "/p1"]);
    keys(&mut editor, "A-d");
    assert_eq!(rows(&editor), ["/p1"]);
    keys(&mut editor, "esc space o");
    assert_eq!(rows(&editor), ["/p1"]);
    assert!(
        editor
            .projects_state()
            .forgotten
            .contains_key(&ProjectAt::local(PathBuf::from("/p2")))
    );
}

#[test]
fn nothing_to_resume_says_so() {
    let mut editor = editor();
    keys(&mut editor, "space .");
    assert_eq!(editor.message(), Some("nothing to resume"));
    assert!(editor.picker().is_none());
}

#[test]
fn space_dot_resumes_a_buffer_picker_with_its_query_selection_and_marks() {
    let mut editor = editor();
    open(&mut editor, "/w/ab.rs", "a\n");
    open(&mut editor, "/w/abc.rs", "b\n");
    open(&mut editor, "/w/x.rs", "c\n");
    keys(&mut editor, "space b");
    type_text(&mut editor, "ab");
    answer(&mut editor);
    keys(&mut editor, "tab esc");
    assert!(editor.picker().is_none());
    keys(&mut editor, "space .");
    answer(&mut editor);
    let picker = editor.picker().unwrap_or_else(|| panic!("not resumed"));
    assert_eq!(picker.kind(), &PickerKind::Buffers);
    assert_eq!(picker.query(), "ab");
    assert_eq!(picker.marked_count(), 1);
    assert_eq!(rows(&editor).len(), 2);
    assert_eq!(picker.selected(), Some(1));
}

#[test]
fn a_resumed_file_picker_lists_the_files_again() {
    let mut editor = editor();
    listed(&mut editor, &["a.rs", "b.rs", "c.rs"], true);
    keys(&mut editor, "tab esc space .");
    let requests = taken(&mut editor);
    let Some(picker) = requests.iter().find_map(|request| match request {
        Request::ListFiles { picker, .. } => Some(*picker),
        _ => None,
    }) else {
        panic!("{requests:?}");
    };
    assert_eq!(rows(&editor), ["a.rs", "b.rs", "c.rs"]);
    let relisted = ["c.rs", "b.rs", "a.rs"].map(str::to_owned).to_vec();
    assert!(editor.picker_items(picker, relisted, true));
    assert_eq!(rows(&editor), ["c.rs", "b.rs", "a.rs"]);
    assert_eq!(marked(&editor), 1);
    assert_eq!(selected(&editor).as_deref(), Some("b.rs"));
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

static NOW: AtomicU64 = AtomicU64::new(1_000_000_000);

fn clock() -> u64 {
    NOW.load(Ordering::Relaxed)
}

fn visit(path: &str, count: f64, last: u64) -> Visit {
    Visit {
        path: PathBuf::from(path),
        count,
        last,
    }
}

fn frecent() -> Editor {
    let mut editor = editor();
    editor.set_wall_clock(clock);
    let now = clock();
    editor.seed_history(History {
        version: SESSION_VERSION,
        frecency: vec![
            visit("/w/src/old.rs", 9.0, now - 30 * 24 * 3600),
            visit("/w/src/hot.rs", 3.0, now - 60),
            visit("/w/src/lid.rs", 20.0, now - 60),
            visit("/w/b.rs", 5.0, now - 60),
            visit("/w/smxaxixn.rs", 500.0, now - 60),
        ],
        ..History::default()
    });
    editor
}

#[test]
fn an_empty_query_lists_recent_files_first_and_the_current_one_last() {
    let mut editor = frecent();
    open(&mut editor, "/w/b.rs", "b\n");
    let labels = [
        "a.rs",
        "b.rs",
        "src/old.rs",
        "src/hot.rs",
        "src/lid.rs",
        "z.rs",
    ];
    listed(&mut editor, &labels, true);
    assert_eq!(
        rows(&editor),
        [
            "src/lid.rs",
            "src/hot.rs",
            "src/old.rs",
            "a.rs",
            "z.rs",
            "b.rs"
        ]
    );
}

#[test]
fn frecency_decides_close_matches_but_not_clearly_better_ones() {
    let mut editor = frecent();
    listed(
        &mut editor,
        &["src/lib.rs", "src/lid.rs", "x/l_i_b.rs"],
        true,
    );
    type_text(&mut editor, "li");
    answer(&mut editor);
    assert_eq!(rows(&editor)[0], "src/lid.rs");
    keys(&mut editor, "esc");
    listed(&mut editor, &["smxaxixn.rs", "main.rs"], true);
    type_text(&mut editor, "main");
    answer(&mut editor);
    assert_eq!(rows(&editor), ["main.rs", "smxaxixn.rs"]);
}

#[test]
fn showing_a_file_counts_a_visit() {
    let mut editor = editor();
    editor.set_wall_clock(clock);
    open(&mut editor, "/w/a.rs", "a\n");
    taken(&mut editor);
    open(&mut editor, "/w/b.rs", "b\n");
    taken(&mut editor);
    let visits = editor.history_state().history.frecency;
    let paths: Vec<&Path> = visits.iter().map(|visit| visit.path.as_path()).collect();
    assert_eq!(paths, [Path::new("/w/a.rs"), Path::new("/w/b.rs")]);
    assert!(
        visits
            .iter()
            .all(|visit| (visit.count - 1.0).abs() < f64::EPSILON)
    );
}
