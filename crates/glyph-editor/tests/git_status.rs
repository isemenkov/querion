use std::path::{Path, PathBuf};
use std::time::Instant;

use glyph_config::Experiments;
use glyph_core::Rope;
use glyph_editor::{
    Editor, EditorError, FileText, GIT, GIT_DIFF, Invocation, Place, PreviewBody, PreviewFile,
    Repo, Request, StageFile, StageOutcome, StatusAt, Target,
};
use glyph_git::{EntryKind, Status, StatusEntry};

use crate::common::keys;
use crate::picker::{ROOT, editor, rows};

fn on(diff: bool) -> Editor {
    let mut editor = editor();
    let mut experiments = Experiments::default();
    assert!(experiments.set(GIT, true));
    assert!(experiments.set(GIT_DIFF, diff));
    editor.set_experiments(experiments);
    editor
}

fn repo() -> Repo {
    Repo {
        root: PathBuf::from(ROOT),
        git_dir: PathBuf::from("/w/.git"),
        common_dir: PathBuf::from("/w/.git"),
    }
}

fn entry(kind: EntryKind, letters: &str, path: &str) -> StatusEntry {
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

/// Runs `exp_git_status` and answers it with `status`.
fn opened(editor: &mut Editor, status: Status) {
    editor
        .run("exp_git_status", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let (seq, at, glob) = one_read(editor);
    assert_eq!(glob, None);
    assert_eq!(at.dir, PathBuf::from(ROOT));
    assert!(editor.git_status_result(seq, Ok(Some((repo(), status)))));
}

#[test]
fn commands_are_absent_with_the_experiment_off() {
    let mut editor = editor();
    assert_eq!(
        editor.run("exp_git_status", Invocation::new(Instant::now())),
        Err(EditorError::ExperimentOff(GIT.to_owned()))
    );
    for line in ["exp_git_add *.md", "exp_git_unstage *.md"] {
        assert_eq!(
            editor.run_typed(line, Instant::now()),
            Err(EditorError::ExperimentOff(GIT.to_owned())),
            "{line}"
        );
    }
    assert_eq!(reads(&mut editor), Vec::new());
}

#[test]
fn rows_go_conflicted_staged_unstaged_untracked_with_the_hints() {
    let mut editor = on(false);
    opened(&mut editor, status());
    assert_eq!(
        rows(&editor),
        [
            "U  U  both.rs",
            "M  a.rs",
            "R  old.rs → new.rs",
            "D  gone.rs",
            "M  src/b.rs",
            "?  ?  notes.md",
        ]
    );
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!(
        picker.kind().hints(),
        "ret open  C-v/C-s split  tab mark  A-s stage  A-u unstage  A-p preview"
    );
}

#[test]
fn a_clean_tree_or_no_repository_opens_no_picker_and_old_answers_are_dropped() {
    let mut editor = on(false);
    editor
        .run("exp_git_status", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let first = reads(&mut editor)[0].0;
    editor
        .run("exp_git_status", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let second = reads(&mut editor)[0].0;
    assert!(!editor.git_status_result(first, Ok(Some((repo(), status())))));
    assert!(editor.git_status_result(second, Ok(Some((repo(), Status::default())))));
    assert!(editor.picker().is_none());
    assert_eq!(editor.message(), Some("no changes"));
    editor
        .run("exp_git_status", Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
    let seq = reads(&mut editor)[0].0;
    assert!(editor.git_status_result(seq, Ok(None)));
    assert_eq!(editor.message(), Some("not a git repository"));
}

#[test]
fn ret_opens_marked_rows_as_tabs_and_a_deleted_file_says_so() {
    let mut editor = on(false);
    opened(&mut editor, status());
    keys(&mut editor, "down down down");
    keys(&mut editor, "ret");
    assert_eq!(editor.message(), Some("deleted in the work tree"));
    assert!(editor.picker().is_some());
    keys(&mut editor, "up up tab tab tab");
    keys(&mut editor, "ret");
    let opens: Vec<(PathBuf, Place)> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Open { path, place } => Some((path, place)),
            _ => None,
        })
        .collect();
    assert_eq!(
        opens,
        [
            (PathBuf::from("/w/a.rs"), Place::Focused),
            (PathBuf::from("/w/new.rs"), Place::Tab),
        ]
    );
    assert!(editor.picker().is_none());
    assert_eq!(editor.message(), Some("deleted in the work tree"));
}

#[test]
fn a_s_and_a_u_send_the_selected_or_marked_files() {
    let mut editor = on(false);
    opened(&mut editor, status());
    keys(&mut editor, "down A-s");
    assert_eq!(writes(&mut editor), [(true, false, vec![file("a.rs")])]);
    assert!(editor.picker().is_some());
    keys(&mut editor, "A-a A-s");
    let staged: Vec<PathBuf> = writes(&mut editor)
        .into_iter()
        .flat_map(|(_, _, files)| files)
        .map(|file| file.path)
        .collect();
    assert_eq!(
        staged,
        [
            "both.rs", "a.rs", "new.rs", "gone.rs", "src/b.rs", "notes.md"
        ]
        .map(PathBuf::from)
    );
    keys(&mut editor, "A-u");
    let mut renamed = file("new.rs");
    renamed.old = Some(PathBuf::from("old.rs"));
    assert_eq!(
        writes(&mut editor),
        [(true, true, vec![file("a.rs"), renamed])]
    );
    keys(&mut editor, "A-a up A-u");
    assert_eq!(writes(&mut editor), Vec::new());
    assert_eq!(editor.message(), Some("cannot unstage a conflicted file"));
}

#[test]
fn an_open_modified_document_stages_its_shown_text() {
    let mut editor = on(false);
    editor.open_file(
        PathBuf::from("/w/src/b.rs"),
        FileText::new(Rope::from_str("disk\n")),
        Place::Focused,
    );
    keys(&mut editor, "i x esc");
    editor.take_requests();
    opened(&mut editor, status());
    keys(&mut editor, "down down down down A-s");
    let files = writes(&mut editor).remove(0).2;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, PathBuf::from("src/b.rs"));
    assert_eq!(files[0].text.as_deref(), Some(&b"xdisk\n"[..]));
}

#[test]
fn a_write_says_how_it_went_and_reads_the_status_again_keeping_marks() {
    let mut editor = on(false);
    opened(&mut editor, status());
    keys(&mut editor, "down tab tab");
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
        rows(&editor)[1..4],
        ["M  a.rs", "R  old.rs → new.rs", "M  src/b.rs"]
    );
    assert_eq!(
        editor.picker().map(glyph_editor::Picker::marked_count),
        Some(2)
    );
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
fn the_preview_is_the_staged_or_work_tree_diff_or_the_untracked_file() {
    let mut editor = on(false);
    opened(&mut editor, status());
    editor.set_picker_room(10, Some(9));
    assert_eq!(
        diff_asked(&mut editor).map(|(_, path, _, staged)| (path, staged)),
        Some((PathBuf::from("/w/both.rs"), false))
    );
    keys(&mut editor, "down");
    editor.set_picker_room(10, Some(9));
    let (generation, path, _, staged) =
        diff_asked(&mut editor).unwrap_or_else(|| panic!("no diff asked"));
    assert_eq!((path.as_path(), staged), (Path::new("/w/a.rs"), true));
    let picker = editor.picker().map(glyph_editor::Picker::id);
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
    assert_eq!(
        diff_asked(&mut editor).map(|(_, path, old, staged)| (path, old, staged)),
        Some((
            PathBuf::from("/w/new.rs"),
            Some(PathBuf::from("/w/old.rs")),
            true
        ))
    );
    keys(&mut editor, "down down down");
    editor.set_picker_room(10, Some(9));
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
fn space_dot_reads_the_status_again_and_keeps_query_and_marks() {
    let mut editor = on(false);
    opened(&mut editor, status());
    keys(&mut editor, "down tab esc");
    keys(&mut editor, "space .");
    let (seq, at, glob) = one_read(&mut editor);
    assert_eq!(glob, None);
    assert_eq!(at.dir, PathBuf::from(ROOT));
    assert_eq!(rows(&editor).len(), 6);
    let mut after = status();
    after.entries.remove(3);
    assert!(editor.git_status_result(seq, Ok(Some((repo(), after)))));
    assert_eq!(rows(&editor).len(), 5);
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!(picker.marked_count(), 1);
    assert!(picker.is_marked(1));
    assert_eq!(
        picker.selected_item().map(|item| &item.target),
        Some(&Target::Path(PathBuf::from("/w/new.rs")))
    );
}

#[test]
fn opening_with_git_diff_on_shows_the_changes_in_the_view() {
    let mut editor = on(true);
    opened(&mut editor, status());
    keys(&mut editor, "down ret");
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
fn glob_commands_read_the_matching_files_then_write_them() {
    let mut editor = on(false);
    editor
        .run_typed("exp_git_add **/*.md", Instant::now())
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
        .run_typed("exp_git_unstage **/*.md", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let seq = reads(&mut editor)[0].0;
    assert!(editor.git_status_result(seq, Ok(Some((repo(), matched)))));
    assert_eq!(writes(&mut editor), [(false, true, vec![file("b.md")])]);
    editor
        .run_typed("exp_git_unstage docs/*", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let seq = reads(&mut editor)[0].0;
    let untracked = Status {
        head: true,
        entries: vec![entry(EntryKind::Untracked, "??", "docs/a.md")],
    };
    assert!(editor.git_status_result(seq, Ok(Some((repo(), untracked)))));
    assert_eq!(editor.message(), Some("no staged file matches docs/*"));
    editor
        .run_typed("exp_git_add *.txt", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let seq = reads(&mut editor)[0].0;
    assert!(editor.git_status_result(seq, Ok(Some((repo(), Status::default())))));
    assert_eq!(editor.message(), Some("no changed file matches *.txt"));
    assert!(editor.picker().is_none());
    assert_eq!(
        editor.run_typed("exp_git_add", Instant::now()),
        Err(EditorError::MissingArgument {
            command: "exp_git_add".to_owned(),
            what: "glob"
        })
    );
}
