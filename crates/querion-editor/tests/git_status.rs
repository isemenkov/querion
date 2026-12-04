use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_core::Rope;
use querion_editor::{
    Base, ChangeGroup, Changes, ChangesBase, Editor, EditorError, FileText, Invocation, ObjectId,
    Place, PreviewBody, PreviewFile, Repo, Request, Side, StageFile, StageOutcome, StatusAt,
    Target,
};
use querion_git::{EntryKind, Status, StatusEntry};

use crate::common::{keys, run};
use crate::picker::{ROOT, editor, type_text};

fn repo() -> Repo {
    Repo {
        root: PathBuf::from(ROOT),
        git_dir: PathBuf::from("/w/.git"),
        common_dir: PathBuf::from("/w/.git"),
    }
}

pub(crate) fn entry(kind: EntryKind, letters: &str, path: &str) -> StatusEntry {
    let letter = |c: char| (c != '.').then_some(c);
    let mut chars = letters.chars();
    let (x, y) = (chars.next().unwrap_or('.'), chars.next().unwrap_or('.'));
    StatusEntry {
        kind,
        index: letter(x),
        worktree: letter(y),
        path: PathBuf::from(path),
        old: None,
    }
}

fn status() -> Status {
    let mut renamed = entry(EntryKind::Renamed, "R.", "new.rs");
    renamed.old = Some(PathBuf::from("old.rs"));
    Status {
        head: true,
        entries: vec![
            entry(EntryKind::Changed, ".M", "src/b.rs"),
            entry(EntryKind::Changed, "M.", "a.rs"),
            renamed,
            entry(EntryKind::Untracked, "??", "notes.md"),
            entry(EntryKind::Changed, ".D", "gone.rs"),
            entry(EntryKind::Conflicted, "UU", "both.rs"),
        ],
    }
}

/// The status reads asked for, as `(seq, at, glob)`.
fn reads(editor: &mut Editor) -> Vec<(u64, StatusAt, Option<String>)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitStatus { seq, at, glob } => Some((seq, at, glob)),
            _ => None,
        })
        .collect()
}

fn one_read(editor: &mut Editor) -> (u64, StatusAt, Option<String>) {
    let mut asked = reads(editor);
    assert_eq!(asked.len(), 1, "{asked:?}");
    asked.remove(0)
}

fn writes(editor: &mut Editor) -> Vec<(bool, bool, Vec<StageFile>)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitStageFiles {
                repo: written,
                head,
                unstage,
                files,
                resolve,
            } => {
                assert_eq!(written, repo());
                assert_eq!(resolve, None);
                Some((head, unstage, files))
            }
            _ => None,
        })
        .collect()
}

fn file(path: &str) -> StageFile {
    StageFile {
        path: PathBuf::from(path),
        old: None,
        text: None,
    }
}

/// Runs `git_status` and answers it with `status`.
pub(crate) fn opened(editor: &mut Editor, status: Status) {
    editor
        .run("git_status", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let (seq, at, glob) = one_read(editor);
    assert_eq!(glob, None);
    assert_eq!(at.dir, PathBuf::from(ROOT));
    assert!(editor.git_status_result(seq, Ok(Some((repo(), status)))));
    editor.set_picker_room(20, None);
}

/// Each row as its lead, name, folded mark and letter, `*` before the
/// selected one and `~` before a context row.
fn rows(editor: &Editor) -> Vec<String> {
    let Some(picker) = editor.picker() else {
        return Vec::new();
    };
    (0..picker.len())
        .filter_map(|n| {
            let (item, _) = picker.row(n)?;
            let mark = if picker.selected() == Some(n) {
                "*"
            } else if picker.is_context(n) {
                "~"
            } else {
                ""
            };
            let lead: String = item.cells[..=4].iter().map(|cell| cell.sketch()).collect();
            Some(
                format!("{mark}{lead} {}", item.cells[6].text)
                    .trim_end()
                    .to_owned(),
            )
        })
        .collect()
}

fn change(group: ChangeGroup, path: &str, dir: bool) -> Target {
    Target::Change {
        group,
        path: PathBuf::from(ROOT).join(path),
        dir,
    }
}

fn selected_target(editor: &Editor) -> Option<Target> {
    let picker = editor.picker()?;
    picker.selected_item().map(|item| item.target.clone())
}

fn staged_paths(editor: &mut Editor) -> Vec<Vec<PathBuf>> {
    writes(editor)
        .into_iter()
        .map(|(_, _, files)| files.into_iter().map(|file| file.path).collect())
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

#[test]
fn rows_are_a_tree_per_group_with_the_first_file_selected() {
    let mut editor = editor();
    opened(&mut editor, status());
    assert_eq!(
        rows(&editor),
        [
            "▾ Conflicts 1",
            "*└╴  both.rs UU",
            "▾ Staged 2",
            "├╴  a.rs M",
            "└╴  new.rs R",
            "▾ Changes 2",
            "├╴▾ src",
            "│ └╴  b.rs M",
            "└╴  gone.rs D",
            "▾ Untracked 1",
            "└╴  notes.md ?",
        ]
    );
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!(
        picker.row(4).map(|(item, _)| &*item.cells[5].text),
        Some("old.rs")
    );
    assert_eq!((picker.matched(), picker.total()), (6, 6));
    assert_eq!(
        picker.kind().hints(),
        "ret open  C-v/C-s split  tab mark  A-s stage  A-u unstage  A-h/A-l fold  A-H/A-L all  A-j/A-k group  A-J/A-K file  A-p preview"
    );
}

/// The selected row, the first row shown and the pinned header.
fn spot(editor: &Editor) -> (Option<usize>, usize, Option<usize>) {
    editor.picker().map_or((None, 0, None), |picker| {
        (picker.selected(), picker.scroll(), picker.pinned_header())
    })
}

#[test]
fn a_j_and_a_k_jump_between_group_headers_wrapping() {
    let mut editor = editor();
    opened(&mut editor, status());
    let mut seen = Vec::new();
    for _ in 0..4 {
        keys(&mut editor, "A-j");
        seen.push(spot(&editor).0);
    }
    assert_eq!(seen, [Some(2), Some(5), Some(9), Some(0)]);
    keys(&mut editor, "A-k");
    assert_eq!(spot(&editor).0, Some(9));
    picker_select(&mut editor, 7);
    keys(&mut editor, "A-k");
    assert_eq!(spot(&editor).0, Some(2));
    keys(&mut editor, "A-h A-j");
    assert_eq!(rows(&editor)[2], "▸ Staged 2 …");
    assert_eq!(spot(&editor).0, Some(3));
    assert!(
        editor
            .picker()
            .is_some_and(|picker| picker.is_group_header(3))
    );
}

#[test]
fn shift_alt_j_and_k_step_file_to_file_skipping_headers_and_folders() {
    let mut editor = editor();
    opened(&mut editor, status());
    let mut seen = Vec::new();
    for _ in 0..6 {
        keys(&mut editor, "A-J");
        seen.push(spot(&editor).0);
    }
    assert_eq!(
        seen,
        [Some(3), Some(4), Some(7), Some(8), Some(10), Some(1)]
    );
    keys(&mut editor, "A-K");
    assert_eq!(spot(&editor).0, Some(10));
    keys(&mut editor, "A-K");
    assert_eq!(spot(&editor).0, Some(8));
    picker_select(&mut editor, 5);
    keys(&mut editor, "A-J");
    assert_eq!(spot(&editor).0, Some(7));
    picker_select(&mut editor, 5);
    keys(&mut editor, "A-K");
    assert_eq!(spot(&editor).0, Some(4));
}

#[test]
fn a_file_step_skips_the_files_of_a_folded_folder() {
    let mut editor = editor();
    opened(&mut editor, status());
    picker_select(&mut editor, 6);
    keys(&mut editor, "A-h");
    assert_eq!(rows(&editor)[6], "*├╴▸ src …");
    picker_select(&mut editor, 4);
    keys(&mut editor, "A-J");
    assert_eq!(
        selected_target(&editor),
        Some(change(ChangeGroup::Changes, "gone.rs", false))
    );
}

#[test]
fn with_a_query_a_file_step_skips_context_rows() {
    let mut editor = editor();
    opened(&mut editor, status());
    type_text(&mut editor, "b.rs");
    assert!(rows(&editor).iter().any(|row| row.starts_with('~')));
    keys(&mut editor, "A-J");
    let first = selected_target(&editor);
    keys(&mut editor, "A-J");
    let second = selected_target(&editor);
    let mut seen = [first, second];
    seen.sort_by_key(|target| format!("{target:?}"));
    let mut wanted = [
        change(ChangeGroup::Conflicts, "both.rs", false),
        change(ChangeGroup::Changes, "src/b.rs", false),
    ]
    .map(Some);
    wanted.sort_by_key(|target| format!("{target:?}"));
    assert_eq!(seen, wanted);
}

#[test]
fn a_file_step_with_only_headers_shown_stays() {
    let mut editor = editor();
    opened(&mut editor, status());
    keys(&mut editor, "A-H");
    assert!(rows(&editor).iter().all(|row| row.contains('▸')));
    let before = spot(&editor);
    keys(&mut editor, "A-J");
    assert_eq!(spot(&editor), before);
    keys(&mut editor, "A-K");
    assert_eq!(spot(&editor), before);
}

#[test]
fn a_file_step_keeps_the_row_out_of_the_pinned_slot() {
    let mut editor = editor();
    opened(&mut editor, status());
    editor.set_picker_room(4, None);
    for _ in 0..12 {
        keys(&mut editor, "A-J");
        let (selected, scroll, pinned) = spot(&editor);
        assert!(selected.is_some_and(|row| row >= scroll && row < scroll + 4));
        assert!(pinned.is_none() || selected != Some(scroll));
    }
}

#[test]
fn a_jump_puts_the_header_at_the_top_as_far_as_the_list_goes() {
    let mut editor = editor();
    opened(&mut editor, status());
    editor.set_picker_room(4, None);
    keys(&mut editor, "A-j");
    assert_eq!(spot(&editor), (Some(2), 2, None));
    keys(&mut editor, "A-j");
    assert_eq!(spot(&editor), (Some(5), 5, None));
    keys(&mut editor, "A-j");
    assert_eq!(spot(&editor), (Some(9), 7, Some(5)));
}

#[test]
fn with_a_query_a_jump_lands_on_the_first_match_of_the_group() {
    let mut editor = editor();
    opened(&mut editor, status());
    type_text(&mut editor, "rs");
    assert!(!rows(&editor).iter().any(|row| row.contains("Untracked")));
    let mut seen = Vec::new();
    for _ in 0..3 {
        keys(&mut editor, "A-j");
        seen.push(selected_target(&editor));
    }
    seen.sort_by_key(|target| format!("{target:?}"));
    let mut wanted = [
        change(ChangeGroup::Conflicts, "both.rs", false),
        change(ChangeGroup::Staged, "a.rs", false),
        change(ChangeGroup::Changes, "src/b.rs", false),
    ]
    .map(Some);
    wanted.sort_by_key(|target| format!("{target:?}"));
    assert_eq!(seen, wanted);
}

#[test]
fn one_group_jumps_to_its_own_header() {
    let mut editor = editor();
    opened(
        &mut editor,
        Status {
            head: true,
            entries: vec![entry(EntryKind::Changed, ".M", "a.rs")],
        },
    );
    assert_eq!(spot(&editor).0, Some(1));
    keys(&mut editor, "A-j");
    assert_eq!(spot(&editor).0, Some(0));
    keys(&mut editor, "A-j A-k");
    assert_eq!(spot(&editor).0, Some(0));
}

#[test]
fn the_header_of_the_group_scrolled_into_is_pinned_and_takes_clicks() {
    let mut editor = editor();
    opened(&mut editor, status());
    editor.set_picker_room(4, None);
    assert_eq!(spot(&editor), (Some(1), 0, None));
    editor.scroll_picker(3);
    assert_eq!(spot(&editor), (Some(4), 3, Some(2)));
    editor.scroll_picker(2);
    assert_eq!(spot(&editor), (Some(5), 5, None));
    editor.scroll_picker(2);
    assert_eq!(spot(&editor), (Some(8), 7, Some(5)));
    assert_eq!(editor.picker().map(|picker| picker.row_in_slot(0)), Some(5));
    assert_eq!(editor.picker().map(|picker| picker.row_in_slot(2)), Some(9));
    editor
        .click_picker(0, 1, Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(spot(&editor), (Some(5), 5, None));
    editor.set_picker_room(1, None);
    editor.scroll_picker(1);
    assert_eq!(spot(&editor).2, None);
}

#[test]
fn the_selection_never_goes_under_the_pinned_header() {
    let mut editor = editor();
    opened(&mut editor, status());
    editor.set_picker_room(4, None);
    editor.scroll_picker(7);
    assert_eq!(spot(&editor), (Some(8), 7, Some(5)));
    let mut seen = Vec::new();
    for _ in 0..4 {
        keys(&mut editor, "up");
        seen.push(spot(&editor));
    }
    assert_eq!(
        seen,
        [
            (Some(7), 6, Some(5)),
            (Some(6), 5, None),
            (Some(5), 5, None),
            (Some(4), 3, Some(2)),
        ]
    );
    editor.scroll_picker(-10);
    picker_select(&mut editor, 1);
    keys(&mut editor, "pagedown");
    assert_eq!(spot(&editor), (Some(5), 2, None));
    keys(&mut editor, "pagedown");
    assert_eq!(spot(&editor), (Some(9), 6, Some(5)));
    keys(&mut editor, "pageup");
    assert_eq!(spot(&editor), (Some(5), 5, None));
    keys(&mut editor, "pageup");
    assert_eq!(spot(&editor), (Some(1), 0, None));
}

#[test]
fn a_selected_header_hints_its_group_actions_until_rows_are_marked() {
    let mut editor = editor();
    opened(&mut editor, status());
    let hints = |editor: &Editor| editor.picker().map(querion_editor::Picker::hints);
    let file_hints = "ret open  C-v/C-s split  tab mark  A-s stage  A-u unstage  A-h/A-l fold  A-H/A-L all  A-j/A-k group  A-J/A-K file  A-p preview";
    assert_eq!(hints(&editor).as_deref(), Some(file_hints));
    let mut seen = Vec::new();
    for _ in 0..4 {
        keys(&mut editor, "A-j");
        seen.push(hints(&editor).unwrap_or_default());
    }
    assert_eq!(
        seen,
        [
            "ret fold  A-u unstage all  A-j/A-k group  A-J/A-K file  A-p preview",
            "ret fold  A-s stage all  A-j/A-k group  A-J/A-K file  A-p preview",
            "ret fold  A-s stage all  A-j/A-k group  A-J/A-K file  A-p preview",
            "ret fold  A-s mark all resolved  A-j/A-k group  A-J/A-K file  A-p preview",
        ]
    );
    keys(&mut editor, "tab up");
    assert_eq!(spot(&editor).0, Some(0));
    assert_eq!(hints(&editor).as_deref(), Some(file_hints));
}

#[test]
fn a_clean_tree_or_no_repository_opens_no_picker_and_old_answers_are_dropped() {
    let mut editor = editor();
    editor
        .run("git_status", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let first = reads(&mut editor)[0].0;
    editor
        .run("git_status", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let second = reads(&mut editor)[0].0;
    assert!(!editor.git_status_result(first, Ok(Some((repo(), status())))));
    assert!(editor.git_status_result(second, Ok(Some((repo(), Status::default())))));
    assert!(editor.picker().is_none());
    assert_eq!(editor.message(), Some("no changes"));
    editor
        .run("git_status", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let seq = reads(&mut editor)[0].0;
    assert!(editor.git_status_result(seq, Ok(None)));
    assert_eq!(editor.message(), Some("not a git repository"));
}

fn diff_asked(editor: &mut Editor) -> Option<(u64, PathBuf, Option<PathBuf>, bool)> {
    editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::PreviewDiff {
                generation,
                root,
                path,
                old,
                staged,
                ..
            } => {
                assert_eq!(root, PathBuf::from(ROOT));
                Some((generation, path, old, staged))
            }
            _ => None,
        })
}

#[test]
fn ret_folds_a_folder_and_opens_files_and_marked_folders_as_tabs() {
    let mut editor = editor();
    opened(&mut editor, status());
    picker_select(&mut editor, 8);
    keys(&mut editor, "ret");
    assert_eq!(editor.message(), Some("deleted in the work tree"));
    assert!(editor.picker().is_some());
    keys(&mut editor, "up up ret");
    assert_eq!(rows(&editor)[6], "*├╴▸ src …");
    assert_eq!(rows(&editor).len(), 10);
    keys(&mut editor, "ret");
    assert_eq!(rows(&editor).len(), 11);
    picker_select(&mut editor, 3);
    keys(&mut editor, "tab down down tab");
    editor.take_requests();
    keys(&mut editor, "ret");
    assert_eq!(
        opens(&mut editor),
        [
            (PathBuf::from("/w/src/b.rs"), Place::Focused),
            (PathBuf::from("/w/a.rs"), Place::Tab),
        ]
    );
    assert!(editor.picker().is_none());
}

/// Selects row `n` of the open picker as a click does.
pub(crate) fn picker_select(editor: &mut Editor, n: usize) {
    let scroll = editor.picker().map_or(0, querion_editor::Picker::scroll);
    editor
        .click_picker(n - scroll, 1, Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
}

#[test]
fn a_s_and_a_u_send_the_files_of_rows_folders_and_headers_once() {
    let mut editor = editor();
    opened(&mut editor, status());
    picker_select(&mut editor, 3);
    keys(&mut editor, "A-s");
    assert_eq!(writes(&mut editor), [(true, false, vec![file("a.rs")])]);
    assert!(editor.picker().is_some());
    picker_select(&mut editor, 5);
    keys(&mut editor, "A-s");
    assert_eq!(
        staged_paths(&mut editor),
        [vec![PathBuf::from("src/b.rs"), PathBuf::from("gone.rs")]]
    );
    keys(&mut editor, "A-a A-s");
    assert_eq!(
        staged_paths(&mut editor),
        [[
            "both.rs", "a.rs", "new.rs", "src/b.rs", "gone.rs", "notes.md"
        ]
        .map(PathBuf::from)]
    );
    keys(&mut editor, "A-u");
    let mut renamed = file("new.rs");
    renamed.old = Some(PathBuf::from("old.rs"));
    assert_eq!(
        writes(&mut editor),
        [(true, true, vec![file("a.rs"), renamed.clone()])]
    );
    keys(&mut editor, "A-a");
    picker_select(&mut editor, 2);
    keys(&mut editor, "A-u");
    assert_eq!(
        writes(&mut editor),
        [(true, true, vec![file("a.rs"), renamed])]
    );
    picker_select(&mut editor, 1);
    keys(&mut editor, "A-u");
    assert_eq!(writes(&mut editor), Vec::new());
    assert_eq!(editor.message(), Some("cannot unstage a conflicted file"));
}

#[test]
fn a_file_staged_and_changed_has_a_row_in_each_group_with_its_diff() {
    let mut editor = editor();
    let both = Status {
        head: true,
        entries: vec![
            entry(EntryKind::Changed, "MM", "a.rs"),
            entry(EntryKind::Untracked, "??", "notes.md"),
        ],
    };
    opened(&mut editor, both);
    assert_eq!(
        rows(&editor),
        [
            "▾ Staged 1",
            "*└╴  a.rs M",
            "▾ Changes 1",
            "└╴  a.rs M",
            "▾ Untracked 1",
            "└╴  notes.md ?",
        ]
    );
    editor.set_picker_room(10, Some(9));
    let (generation, path, _, staged) =
        diff_asked(&mut editor).unwrap_or_else(|| panic!("no diff asked"));
    assert_eq!((path.as_path(), staged), (Path::new("/w/a.rs"), true));
    let picker = editor.picker().map(querion_editor::Picker::id);
    let picker = picker.unwrap_or_else(|| panic!("no picker"));
    let diff = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a\n+b\n";
    let text = PreviewFile::Text {
        text: Rope::from_str(diff),
        syntax: None,
    };
    assert!(editor.preview_result(picker, generation, path, text));
    let pane = editor
        .picker_preview()
        .unwrap_or_else(|| panic!("no preview"));
    assert_eq!(pane.title, "a.rs (staged)");
    assert!(matches!(
        pane.body,
        PreviewBody::Text {
            line: 3,
            diff: true,
            ..
        }
    ));
    keys(&mut editor, "down");
    editor.set_picker_room(10, Some(9));
    assert_eq!(diff_asked(&mut editor), None);
    assert!(editor.picker_preview().is_none());
    keys(&mut editor, "down");
    editor.set_picker_room(10, Some(9));
    assert_eq!(
        diff_asked(&mut editor).map(|(_, path, _, staged)| (path, staged)),
        Some((PathBuf::from("/w/a.rs"), false))
    );
    keys(&mut editor, "up up");
    editor.set_picker_room(10, Some(9));
    assert_eq!(diff_asked(&mut editor), None);
    assert_eq!(
        editor.picker_preview().map(|pane| pane.title),
        Some("a.rs (staged)".to_owned())
    );
    keys(&mut editor, "down down A-s");
    assert_eq!(writes(&mut editor), [(true, false, vec![file("a.rs")])]);
    keys(&mut editor, "tab up up tab A-u");
    assert_eq!(writes(&mut editor), [(true, true, vec![file("a.rs")])]);
}

#[test]
fn the_preview_is_the_staged_or_work_tree_diff_or_the_untracked_file() {
    let mut editor = editor();
    opened(&mut editor, status());
    editor.set_picker_room(12, Some(11));
    assert_eq!(
        diff_asked(&mut editor).map(|(_, path, _, staged)| (path, staged)),
        Some((PathBuf::from("/w/both.rs"), false))
    );
    picker_select(&mut editor, 4);
    editor.set_picker_room(12, Some(11));
    assert_eq!(
        diff_asked(&mut editor).map(|(_, path, old, staged)| (path, old, staged)),
        Some((
            PathBuf::from("/w/new.rs"),
            Some(PathBuf::from("/w/old.rs")),
            true
        ))
    );
    picker_select(&mut editor, 7);
    editor.set_picker_room(12, Some(11));
    assert_eq!(
        diff_asked(&mut editor).map(|(_, path, old, staged)| (path, old, staged)),
        Some((PathBuf::from("/w/src/b.rs"), None, false))
    );
    picker_select(&mut editor, 10);
    editor.set_picker_room(12, Some(11));
    let read = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::Preview { path, .. } => Some(path),
            _ => None,
        });
    assert_eq!(read, Some(PathBuf::from("/w/notes.md")));
}

#[test]
fn an_open_modified_document_stages_its_shown_text() {
    let mut editor = editor();
    editor.open_file(
        PathBuf::from("/w/src/b.rs"),
        FileText::new(Rope::from_str("disk\n")),
        Place::Focused,
    );
    keys(&mut editor, "i x esc");
    editor.take_requests();
    opened(&mut editor, status());
    picker_select(&mut editor, 7);
    keys(&mut editor, "A-s");
    let files = writes(&mut editor).remove(0).2;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, PathBuf::from("src/b.rs"));
    assert_eq!(files[0].text.as_deref(), Some(&b"xdisk\n"[..]));
}

#[test]
fn a_write_says_how_it_went_and_reads_the_status_again_keeping_marks_and_folds() {
    let mut editor = editor();
    opened(&mut editor, status());
    picker_select(&mut editor, 3);
    keys(&mut editor, "tab tab");
    picker_select(&mut editor, 9);
    keys(&mut editor, "A-h");
    picker_select(&mut editor, 6);
    editor.take_requests();
    editor.git_files_staged(
        false,
        None,
        &StageOutcome {
            done: 2,
            failed: Vec::new(),
        },
    );
    assert_eq!(editor.message(), Some("staged 2 files"));
    let (seq, at, glob) = one_read(&mut editor);
    assert_eq!(glob, None);
    assert_eq!(
        at,
        StatusAt {
            path: None,
            dir: PathBuf::from(ROOT)
        }
    );
    let mut after = status();
    after.entries[0] = entry(EntryKind::Changed, "M.", "src/b.rs");
    assert!(editor.git_status_result(seq, Ok(Some((repo(), after)))));
    assert_eq!(
        rows(&editor),
        [
            "▾ Conflicts 1",
            "└╴  both.rs UU",
            "▾ Staged 3",
            "├╴▾ src",
            "│ └╴  b.rs M",
            "├╴  a.rs M",
            "└╴  new.rs R",
            "*▾ Changes 1",
            "└╴  gone.rs D",
            "▸ Untracked 1 …",
        ]
    );
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!(picker.marked_count(), 2);
    assert!(picker.is_marked(5) && picker.is_marked(6));
    editor.git_files_staged(
        true,
        None,
        &StageOutcome {
            done: 0,
            failed: vec![(PathBuf::from("a.rs"), "fatal: no".to_owned())],
        },
    );
    assert_eq!(editor.message(), Some("cannot unstage a.rs: fatal: no"));
    editor.git_files_staged(
        false,
        None,
        &StageOutcome {
            done: 1,
            failed: Vec::new(),
        },
    );
    assert_eq!(editor.message(), Some("staged 1 file"));
}

#[test]
fn marks_folded_away_stay_and_count() {
    let mut editor = editor();
    opened(&mut editor, status());
    picker_select(&mut editor, 7);
    keys(&mut editor, "tab");
    picker_select(&mut editor, 6);
    keys(&mut editor, "A-h");
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!(picker.marked_count(), 1);
    keys(&mut editor, "A-s");
    assert_eq!(staged_paths(&mut editor), [vec![PathBuf::from("src/b.rs")]]);
    keys(&mut editor, "A-l");
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert!(picker.is_marked(7));
}

#[test]
fn a_query_shows_matching_files_under_dim_folders_and_headers() {
    let mut editor = editor();
    opened(&mut editor, status());
    type_text(&mut editor, "src");
    assert_eq!(rows(&editor), ["~▾ Changes 2", "~└╴▾ src", "*  └╴  b.rs M"]);
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!((picker.matched(), picker.total()), (1, 6));
    keys(&mut editor, "backspace backspace backspace");
    type_text(&mut editor, ".rs");
    assert_eq!(rows(&editor).len(), 9);
    picker_select(&mut editor, 3);
    keys(&mut editor, "down");
    assert_eq!(
        selected_target(&editor),
        Some(change(ChangeGroup::Staged, "new.rs", false))
    );
    keys(&mut editor, "down");
    assert_eq!(
        selected_target(&editor),
        Some(change(ChangeGroup::Changes, "src/b.rs", false))
    );
    keys(&mut editor, "A-h");
    assert_eq!(rows(&editor).len(), 9);
    keys(&mut editor, "A-a A-s");
    assert_eq!(
        staged_paths(&mut editor),
        [["both.rs", "a.rs", "new.rs", "src/b.rs", "gone.rs"].map(PathBuf::from)]
    );
}

#[test]
fn space_dot_reads_the_status_again_and_keeps_marks_and_folds_and_so_does_the_next_opening() {
    let mut editor = editor();
    opened(&mut editor, status());
    picker_select(&mut editor, 3);
    keys(&mut editor, "tab");
    picker_select(&mut editor, 6);
    keys(&mut editor, "A-h");
    picker_select(&mut editor, 4);
    keys(&mut editor, "esc space .");
    let (seq, at, glob) = one_read(&mut editor);
    assert_eq!(glob, None);
    assert_eq!(at.dir, PathBuf::from(ROOT));
    assert_eq!(rows(&editor).len(), 10);
    let mut after = status();
    after.entries.remove(3);
    assert!(editor.git_status_result(seq, Ok(Some((repo(), after)))));
    assert_eq!(rows(&editor).len(), 8);
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert!(!picker.is_stale());
    assert_eq!(picker.marked_count(), 1);
    assert!(picker.is_marked(3));
    assert_eq!(
        selected_target(&editor),
        Some(change(ChangeGroup::Staged, "new.rs", false))
    );
    keys(&mut editor, "esc");
    opened(&mut editor, status());
    assert_eq!(rows(&editor)[6], "├╴▸ src …");
}

#[test]
fn a_resumed_query_shows_its_matches_and_is_not_stale_once_read() {
    let mut editor = editor();
    opened(&mut editor, status());
    type_text(&mut editor, "src");
    keys(&mut editor, "esc space .");
    let (seq, _, _) = one_read(&mut editor);
    assert_eq!(rows(&editor), ["~▾ Changes 2", "~└╴▾ src", "*  └╴  b.rs M"]);
    assert!(editor.git_status_result(seq, Ok(Some((repo(), status())))));
    assert_eq!(rows(&editor).len(), 3);
    assert!(editor.picker().is_some_and(|picker| !picker.is_stale()));
}

#[test]
fn opening_shows_the_changes_in_the_view() {
    let mut editor = editor();
    opened(&mut editor, status());
    picker_select(&mut editor, 3);
    keys(&mut editor, "ret");
    editor.take_requests();
    assert!(!editor.focused_view().changes_shown());
    editor.open_file(
        PathBuf::from("/w/a.rs"),
        FileText::new(Rope::from_str("b\n")),
        Place::Focused,
    );
    assert!(editor.focused_view().changes_shown());
}

#[test]
fn the_changes_stay_shown_after_going_to_another_file_and_back() {
    let mut editor = editor();
    opened(&mut editor, status());
    picker_select(&mut editor, 3);
    keys(&mut editor, "ret");
    editor.take_requests();
    let first = editor.open_file(
        PathBuf::from("/w/a.rs"),
        FileText::new(Rope::from_str("b\n")),
        Place::Focused,
    );
    assert!(editor.focused_view().changes_shown());
    editor.open_file(
        PathBuf::from("/w/c.rs"),
        FileText::new(Rope::from_str("c\n")),
        Place::Focused,
    );
    assert!(!editor.focused_view().changes_shown());
    run(&mut editor, "jump_backward", 1, Instant::now());
    assert_eq!(editor.focused_view().document(), first);
    assert!(editor.focused_view().changes_shown());
}

/// Opens what the picker asked to open, each at its place, gives every
/// file a repository and the base `head` and `index`, diffed with
/// `text`; what each view shows the changes against, and the requests
/// after.
pub(crate) fn open_asked(
    editor: &mut Editor,
    head: Option<&str>,
    index: &str,
    text: &str,
) -> (Vec<Option<ChangesBase>>, Vec<Request>) {
    let side = |text: &str, digit: char| Side {
        oid: ObjectId::parse(&std::iter::repeat_n(digit, 40).collect::<String>())
            .unwrap_or_else(|| panic!("bad id")),
        text: Some(Rope::from_str(text)),
    };
    let base = Base {
        head: head.map(|head| side(head, '1')),
        index: Some(side(index, '2')),
    };
    let asked = opens(editor);
    assert_ne!(asked.len(), 0);
    let mut requests = Vec::new();
    let bases = asked
        .into_iter()
        .map(|(path, place)| {
            let doc = editor.open_file(path.clone(), FileText::new(Rope::from_str(text)), place);
            assert!(editor.set_git_repo(doc, &path, Some(repo())));
            assert!(editor.set_git_base(doc, 1, Some(base.clone())));
            let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
            let (version, generation) = (document.version(), document.git_base_generation());
            let changes = Changes::compute(&base, document.text(), version);
            assert!(editor.set_git_changes(doc, version, generation, changes));
            requests = editor.take_requests();
            editor.focused_view().changes_base()
        })
        .collect();
    (bases, requests)
}

/// The focused view's blocks as (line, row texts).
fn blocks(editor: &Editor) -> Vec<(usize, Vec<String>)> {
    editor
        .blocks(editor.focused())
        .unwrap_or_else(|err| panic!("{err}"))
        .iter()
        .map(|block| {
            (
                block.line,
                block.rows.iter().map(|row| row.text.clone()).collect(),
            )
        })
        .collect()
}

fn added_then_changed() -> Status {
    Status {
        head: true,
        entries: vec![entry(EntryKind::Changed, "AM", "a.rs")],
    }
}

#[test]
fn a_file_added_then_changed_opened_from_changes_shows_the_index_lines() {
    let mut editor = editor();
    opened(&mut editor, added_then_changed());
    assert_eq!(
        rows(&editor),
        ["▾ Staged 1", "*└╴  a.rs A", "▾ Changes 1", "└╴  a.rs M"]
    );
    picker_select(&mut editor, 3);
    keys(&mut editor, "ret");
    let (bases, _) = open_asked(&mut editor, None, "a\nb\nc\n", "a\nB\nc\n");
    assert_eq!(bases, [Some(ChangesBase::Index)]);
    assert_eq!(blocks(&editor), [(1, vec!["b".to_owned()])]);
}

#[test]
fn a_file_added_then_changed_opened_from_staged_shows_its_changes_against_head() {
    let mut editor = editor();
    opened(&mut editor, added_then_changed());
    picker_select(&mut editor, 1);
    keys(&mut editor, "ret");
    let (bases, _) = open_asked(&mut editor, None, "a\nb\nc\n", "a\nB\nc\n");
    assert_eq!(bases, [Some(ChangesBase::Head)]);
    assert_eq!(blocks(&editor), []);
}

#[test]
fn a_changes_folder_opened_in_splits_shows_every_file_against_the_index() {
    let mut editor = editor();
    let status = Status {
        head: true,
        entries: vec![
            entry(EntryKind::Changed, "MM", "src/b.rs"),
            entry(EntryKind::Changed, "MM", "src/c.rs"),
        ],
    };
    opened(&mut editor, status);
    picker_select(&mut editor, 5);
    assert_eq!(
        selected_target(&editor),
        Some(change(ChangeGroup::Changes, "src", true))
    );
    keys(&mut editor, "C-v");
    let (bases, _) = open_asked(&mut editor, Some("a\n"), "b\n", "c\n");
    assert_eq!(bases, [Some(ChangesBase::Index), Some(ChangesBase::Index)]);
    assert_eq!(blocks(&editor), [(0, vec!["b".to_owned()])]);
}

#[test]
fn glob_commands_read_the_matching_files_then_write_them() {
    let mut editor = editor();
    editor
        .run_typed("git-add **/*.md", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let (seq, _, glob) = one_read(&mut editor);
    assert_eq!(glob.as_deref(), Some("**/*.md"));
    let matched = Status {
        head: false,
        entries: vec![
            entry(EntryKind::Untracked, "??", "docs/a.md"),
            entry(EntryKind::Changed, "A.", "b.md"),
        ],
    };
    assert!(editor.git_status_result(seq, Ok(Some((repo(), matched.clone())))));
    assert_eq!(
        writes(&mut editor),
        [(false, false, vec![file("b.md"), file("docs/a.md")])]
    );
    editor
        .run_typed("git-unstage **/*.md", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let seq = reads(&mut editor)[0].0;
    assert!(editor.git_status_result(seq, Ok(Some((repo(), matched)))));
    assert_eq!(writes(&mut editor), [(false, true, vec![file("b.md")])]);
    editor
        .run_typed("git-unstage docs/*", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let seq = reads(&mut editor)[0].0;
    let untracked = Status {
        head: true,
        entries: vec![entry(EntryKind::Untracked, "??", "docs/a.md")],
    };
    assert!(editor.git_status_result(seq, Ok(Some((repo(), untracked)))));
    assert_eq!(editor.message(), Some("no staged file matches docs/*"));
    editor
        .run_typed("git-add *.txt", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let seq = reads(&mut editor)[0].0;
    assert!(editor.git_status_result(seq, Ok(Some((repo(), Status::default())))));
    assert_eq!(editor.message(), Some("no changed file matches *.txt"));
    assert!(editor.picker().is_none());
    assert_eq!(
        editor.run_typed("git-add", Instant::now()),
        Err(EditorError::MissingArgument {
            command: "git-add".to_owned(),
            what: "glob"
        })
    );
}

fn changed(paths: &[&str]) -> Status {
    Status {
        head: true,
        entries: paths
            .iter()
            .map(|path| entry(EntryKind::Changed, ".M", path))
            .collect(),
    }
}

const LONG: [&str; 9] = [
    "src/x.rs", "src/y.rs", "src/z.rs", "a0.rs", "a1.rs", "a2.rs", "a3.rs", "a4.rs", "a5.rs",
];

/// Runs `git_status` and answers it with `status` of the repository at
/// `root`, in a picker four rows high.
fn shown(editor: &mut Editor, root: &str, status: Status) {
    editor.set_picker_room(4, None);
    editor
        .run("git_status", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let (seq, _, _) = one_read(editor);
    let repo = Repo {
        root: PathBuf::from(root),
        git_dir: Path::new(root).join(".git"),
        common_dir: Path::new(root).join(".git"),
    };
    assert!(editor.git_status_result(seq, Ok(Some((repo, status)))));
}

/// The selected row, the first row shown and the selected target.
fn place(editor: &Editor) -> (Option<usize>, usize, Option<Target>) {
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    (picker.selected(), picker.scroll(), selected_target(editor))
}

fn at(row: usize, scroll: usize, path: &str) -> (Option<usize>, usize, Option<Target>) {
    (
        Some(row),
        scroll,
        Some(change(ChangeGroup::Changes, path, false)),
    )
}

#[test]
fn the_next_opening_keeps_the_row_and_its_place_however_the_picker_closed() {
    let mut editor = editor();
    shown(&mut editor, ROOT, changed(&LONG));
    assert_eq!(place(&editor), at(2, 0, "src/x.rs"));
    keys(&mut editor, "down down down down down down down up up");
    assert_eq!(place(&editor), at(7, 6, "a2.rs"));
    keys(&mut editor, "ret");
    assert_eq!(
        opens(&mut editor),
        [(PathBuf::from("/w/a2.rs"), Place::Focused)]
    );
    assert!(editor.picker().is_none());
    shown(&mut editor, ROOT, changed(&LONG));
    assert_eq!(place(&editor), at(7, 6, "a2.rs"));
    keys(&mut editor, "esc");
    shown(&mut editor, ROOT, changed(&LONG));
    assert_eq!(place(&editor), at(7, 6, "a2.rs"));
    editor
        .run("file_picker", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    keys(&mut editor, "esc");
    shown(&mut editor, ROOT, changed(&LONG));
    assert_eq!(place(&editor), at(7, 6, "a2.rs"));
    keys(&mut editor, "esc space .");
    one_read(&mut editor);
    assert_eq!(place(&editor), at(7, 6, "a2.rs"));
}

#[test]
fn the_kept_row_stays_on_its_screen_line_as_far_as_the_list_allows() {
    let mut editor = editor();
    shown(&mut editor, ROOT, changed(&LONG));
    keys(&mut editor, "down down down down down down down up up esc");
    let mut more = LONG.to_vec();
    more.extend(["src/v.rs", "src/w.rs"]);
    shown(&mut editor, ROOT, changed(&more));
    assert_eq!(place(&editor), at(9, 8, "a2.rs"));
    keys(&mut editor, "esc");
    shown(&mut editor, ROOT, changed(&LONG));
    assert_eq!(place(&editor), at(7, 6, "a2.rs"));
    keys(&mut editor, "up up");
    assert_eq!(place(&editor), at(5, 4, "a0.rs"));
    keys(&mut editor, "esc");
    shown(&mut editor, ROOT, changed(&LONG[..4]));
    assert_eq!(place(&editor), at(5, 2, "a0.rs"));
}

#[test]
fn a_kept_row_gone_selects_its_folder_else_its_header_else_the_first_file() {
    let mut editor = editor();
    shown(&mut editor, ROOT, changed(&LONG));
    keys(&mut editor, "down esc");
    shown(
        &mut editor,
        ROOT,
        changed(&["src/x.rs", "src/z.rs", "a0.rs"]),
    );
    assert_eq!(
        place(&editor),
        (Some(1), 0, Some(change(ChangeGroup::Changes, "src", true)))
    );
    keys(&mut editor, "esc");
    shown(&mut editor, ROOT, changed(&["a0.rs", "a1.rs"]));
    assert_eq!(
        place(&editor),
        (Some(0), 0, Some(change(ChangeGroup::Changes, "", true)))
    );
    keys(&mut editor, "esc");
    let untracked = Status {
        head: true,
        entries: vec![entry(EntryKind::Untracked, "??", "notes.md")],
    };
    shown(&mut editor, ROOT, untracked);
    assert_eq!(
        place(&editor),
        (
            Some(1),
            0,
            Some(change(ChangeGroup::Untracked, "notes.md", false))
        )
    );
}

#[test]
fn a_query_is_not_kept_and_a_row_folded_away_selects_its_folder() {
    let mut editor = editor();
    shown(&mut editor, ROOT, changed(&LONG));
    keys(&mut editor, "up A-h");
    type_text(&mut editor, "y.rs");
    assert_eq!(
        selected_target(&editor),
        Some(change(ChangeGroup::Changes, "src/y.rs", false))
    );
    keys(&mut editor, "esc");
    shown(&mut editor, ROOT, changed(&LONG));
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!(picker.query(), "");
    assert_eq!(
        place(&editor),
        (Some(1), 0, Some(change(ChangeGroup::Changes, "src", true)))
    );
    type_text(&mut editor, "a3");
    keys(&mut editor, "esc");
    shown(&mut editor, ROOT, changed(&LONG));
    assert_eq!(
        editor.picker().map(|picker| picker.query().to_owned()),
        Some(String::new())
    );
    assert_eq!(
        selected_target(&editor),
        Some(change(ChangeGroup::Changes, "a3.rs", false))
    );
}

#[test]
fn each_repository_root_keeps_its_own_row() {
    let mut editor = editor();
    shown(&mut editor, ROOT, changed(&LONG));
    keys(&mut editor, "down down down down down esc");
    shown(&mut editor, "/v", changed(&LONG));
    let first = Target::Change {
        group: ChangeGroup::Changes,
        path: PathBuf::from("/v/src/x.rs"),
        dir: false,
    };
    assert_eq!(place(&editor), (Some(2), 0, Some(first)));
    keys(&mut editor, "down esc");
    shown(&mut editor, ROOT, changed(&LONG));
    assert_eq!(place(&editor), at(7, 4, "a2.rs"));
    keys(&mut editor, "esc");
    shown(&mut editor, "/v", changed(&LONG));
    let kept = Target::Change {
        group: ChangeGroup::Changes,
        path: PathBuf::from("/v/src/y.rs"),
        dir: false,
    };
    assert_eq!(place(&editor), (Some(3), 0, Some(kept)));
}
