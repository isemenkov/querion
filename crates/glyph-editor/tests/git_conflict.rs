use std::path::{Path, PathBuf};
use std::time::Instant;

use glyph_config::{Experiments, Key, KeyCode, Modifiers};
use glyph_core::Rope;
use glyph_editor::{
    Editor, GIT, GitHead, GitOperation, KeyPress, Mode, OperationOutcome, OperationStep,
    PromptKind, Repo, Request, StageFile, StatusAt,
};

use crate::common::{parse, run, state};

const N: Mode = Mode::Normal;
const PATH: &str = "/r/a.txt";

const TWO: &str = "a\n<<<<<<< HEAD\no1\no2\n=======\nt\n>>>>>>> feature\nb\n";
const DIFF3: &str = "<<<<<<< HEAD\no\n||||||| base\nbase\n=======\nt\n>>>>>>> x\n";

fn repo() -> Repo {
    Repo {
        root: PathBuf::from("/r"),
        git_dir: PathBuf::from("/r/.git"),
        common_dir: PathBuf::from("/r/.git"),
    }
}

/// `marked` as the file at `PATH` in a repository, with `git` on and
/// the file reported unmerged when `unmerged`.
fn conflict_editor(marked: &str, unmerged: bool) -> Editor {
    let (text, selection) = parse(marked);
    let mut editor = Editor::with_builtin_commands();
    let mut experiments = Experiments::default();
    assert!(experiments.set(GIT, true));
    editor.set_experiments(experiments);
    editor.set_directories(PathBuf::from("/r"), PathBuf::from("/r"));
    let doc = editor.open_document(Rope::from_str(&text), Some(PathBuf::from(PATH)));
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_mode(N);
    assert!(editor.set_git_repo(doc, Path::new(PATH), Some(repo())));
    assert!(editor.set_git_head(doc, 1, Some(GitHead::Branch("main".into()))));
    let path = unmerged.then(|| PathBuf::from("a.txt"));
    assert!(editor.set_git_merge(doc, 1, Some(GitOperation::Merge), path));
    editor
}

fn case(before: &str, command: &str, after: &str) -> Editor {
    let mut editor = conflict_editor(before, true);
    run(&mut editor, command, 1, Instant::now());
    assert_eq!(state(&editor), after, "{command} on {before:?}");
    editor
}

fn press(editor: &mut Editor, c: char) {
    let press = KeyPress {
        key: Key::new(KeyCode::Char(c), Modifiers::NONE),
        fallback: None,
        text: Some(c.to_string()),
    };
    editor
        .key(&press, Instant::now())
        .unwrap_or_else(|err| panic!("{c}: {err}"));
}

fn operations(editor: &mut Editor) -> Vec<(OperationStep, StatusAt)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitOperation { step, at, .. } => Some((step, at)),
            _ => None,
        })
        .collect()
}

#[test]
fn conflicts_are_parsed_only_for_unmerged_files_and_follow_edits() {
    let editor = conflict_editor(&format!("#[|]#{TWO}"), false);
    let doc = editor.focused_view().document();
    assert_eq!(editor.git_conflicts(doc).len(), 0);
    let mut editor = conflict_editor(&format!("#[|]#{TWO}"), true);
    assert_eq!(editor.git_conflicts(doc).len(), 1);
    assert_eq!(editor.git_conflicts(doc)[0].labels.theirs, "feature");
    let serial = editor
        .document(doc)
        .unwrap_or_else(|err| panic!("{err}"))
        .git_conflicts_serial();
    editor.set_mode(Mode::Insert);
    editor
        .insert_text("x\n", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
    assert_eq!(editor.git_conflicts(doc)[0].whole, 2..8);
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert!(document.git_conflicts_serial() > serial);
    assert!(editor.set_git_merge(doc, 2, None, None));
    assert_eq!(editor.git_conflicts(doc).len(), 0);
    assert!(!editor.set_git_merge(doc, 2, None, Some(PathBuf::from("a.txt"))));
}

#[test]
fn the_status_line_label_needs_git() {
    let mut editor = conflict_editor(&format!("#[|]#{TWO}"), true);
    let doc = editor.focused_view().document();
    assert_eq!(editor.git_operation_label(doc).as_deref(), Some("MERGING"));
    editor.set_experiments(Experiments::default());
    assert_eq!(editor.git_operation_label(doc), None);
    assert_eq!(editor.git_conflicts(doc).len(), 0);
}

#[test]
fn each_side_is_taken() {
    let before = "a\n<<<<<<< HEAD\no#[|1]#\no2\n=======\nt\n>>>>>>> feature\nb\n";
    case(before, "exp_git_conflict_ours", "a\n#[o1\no2\n|]#b\n");
    case(before, "exp_git_conflict_theirs", "a\n#[t\n|]#b\n");
    case(before, "exp_git_conflict_both", "a\n#[o1\no2\nt\n|]#b\n");
    case(
        before,
        "exp_git_conflict_both_reverse",
        "a\n#[t\no1\no2\n|]#b\n",
    );
    let editor = case(before, "exp_git_conflict_base", before);
    assert_eq!(editor.message(), Some("no base in this conflict"));
    let editor = case(
        &format!("#[|]#{DIFF3}"),
        "exp_git_conflict_base",
        "#[base\n|]#",
    );
    assert_eq!(editor.message(), Some("resolved 1 conflict, 0 left"));
}

#[test]
fn an_empty_side_leaves_a_cursor() {
    let before = "a\n#[<|]#<<<<<< HEAD\n=======\nt\n>>>>>>> x\nb\n";
    case(before, "exp_git_conflict_ours", "a\n#[b|]#\n");
}

#[test]
fn several_conflicts_resolve_in_one_undo_step() {
    let text = "#[<|]#<<<<<< a\n1\n=======\n2\n>>>>>>> b\nmid\n#(<|)#<<<<<< a\n3\n=======\n4\n>>>>>>> b\nend\n<<<<<<< a\n5\n=======\n6\n>>>>>>> b\n";
    let mut editor = case(
        text,
        "exp_git_conflict_theirs",
        "#[2\n|]#mid\n#(4\n|)#end\n<<<<<<< a\n5\n=======\n6\n>>>>>>> b\n",
    );
    assert_eq!(editor.message(), Some("resolved 2 conflicts, 1 left"));
    run(&mut editor, "undo", 1, Instant::now());
    let (plain, _) = parse(text);
    assert_eq!(editor.focused_document().text().to_string(), plain);
}

#[test]
fn outside_a_conflict_or_an_unmerged_file_nothing_changes() {
    let editor = case(
        &format!("#[|a]#{}", &TWO[1..]),
        "exp_git_conflict_ours",
        &format!("#[|a]#{}", &TWO[1..]),
    );
    assert_eq!(editor.message(), Some("no conflict here"));
    let mut editor = conflict_editor(&format!("#[|]#{TWO}"), false);
    run(&mut editor, "exp_git_conflict_ours", 1, Instant::now());
    assert_eq!(editor.message(), Some("no conflicts"));
    assert_eq!(editor.focused_document().text().to_string(), TWO);
}

#[test]
fn next_and_prev_go_between_conflicts() {
    let text = "x\n<<<<<<< a\n=======\n>>>>>>> b\ny\n<<<<<<< a\n=======\n>>>>>>> b\n";
    let mut editor = conflict_editor(&format!("#[|x]#{}", &text[1..]), true);
    run(&mut editor, "exp_git_conflict_next", 1, Instant::now());
    assert_eq!(
        state(&editor),
        "x\n#[<|]#<<<<<< a\n=======\n>>>>>>> b\ny\n<<<<<<< a\n=======\n>>>>>>> b\n"
    );
    run(&mut editor, "exp_git_conflict_next", 1, Instant::now());
    run(&mut editor, "exp_git_conflict_next", 1, Instant::now());
    assert_eq!(editor.message(), Some("no next conflict"));
    run(&mut editor, "exp_git_conflict_prev", 2, Instant::now());
    assert!(state(&editor).starts_with("x\n#[<|]#"));
    run(&mut editor, "jump_backward", 1, Instant::now());
    assert!(state(&editor).contains("y\n#[<|]#"));
}

#[test]
fn a_save_without_markers_stages_the_file() {
    let mut editor = conflict_editor("#[|]#a\n", true);
    let doc = editor.focused_view().document();
    editor.take_requests();
    editor.conflict_saved(doc);
    let staged: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitStageFiles {
                repo,
                head,
                unstage,
                files,
                resolve,
            } => Some((repo, head, unstage, files, resolve)),
            _ => None,
        })
        .collect();
    assert_eq!(
        staged,
        [(
            repo(),
            true,
            false,
            vec![StageFile {
                path: PathBuf::from("a.txt"),
                old: None,
                text: None,
            }],
            Some("a.txt".to_owned())
        )]
    );
    editor.git_files_staged(false, Some("a.txt"), &glyph_editor::StageOutcome::default());
    assert_eq!(editor.message(), Some("a.txt resolved"));
}

#[test]
fn a_save_with_markers_left_says_how_many() {
    let mut editor = conflict_editor(&format!("#[|]#{TWO}{TWO}"), true);
    let doc = editor.focused_view().document();
    editor.take_requests();
    editor.conflict_saved(doc);
    assert_eq!(editor.message(), Some("a.txt: 2 conflicts left"));
    assert!(
        !editor
            .take_requests()
            .iter()
            .any(|request| matches!(request, Request::GitStageFiles { .. }))
    );
    let mut merged = conflict_editor("#[|]#a\n", false);
    let doc = merged.focused_view().document();
    merged.take_requests();
    merged.conflict_saved(doc);
    assert_eq!(merged.take_requests().len(), 0);
}

#[test]
fn continue_commits_through_the_message_document() {
    let mut editor = conflict_editor("#[|]#a\n", true);
    run(&mut editor, "exp_git_continue", 1, Instant::now());
    let asked = operations(&mut editor);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, OperationStep::Continue);
    assert_eq!(asked[0].1.path.as_deref(), Some(Path::new(PATH)));
    editor.git_operation_done(OperationOutcome::Commit);
    assert!(
        editor
            .take_requests()
            .iter()
            .any(|request| matches!(request, Request::GitCommitMessage { amend: false, .. }))
    );
    editor.git_operation_done(OperationOutcome::Conflicted(PathBuf::from("b.txt")));
    assert_eq!(editor.message(), Some("resolve conflicts first: b.txt"));
    editor.git_operation_done(OperationOutcome::RebaseStopped(2));
    assert_eq!(editor.message(), Some("rebase stopped: 2 conflicted files"));
}

#[test]
fn abort_asks_first() {
    let mut editor = conflict_editor("#[|]#a\n", true);
    run(&mut editor, "exp_git_abort", 1, Instant::now());
    let asked = operations(&mut editor);
    assert_eq!(asked[0].0, OperationStep::CheckAbort);
    editor.git_operation_done(OperationOutcome::AskAbort {
        root: PathBuf::from("/r"),
        operation: GitOperation::Rebase { step: Some((1, 2)) },
    });
    let prompt = editor.prompt().map(|prompt| prompt.kind().clone());
    assert_eq!(prompt, Some(PromptKind::GitAbort));
    assert_eq!(
        editor.prompt().map(glyph_editor::Prompt::label),
        Some("abort the rebase? (y/n)")
    );
    press(&mut editor, 'n');
    assert!(editor.prompt().is_none());
    assert_eq!(editor.message(), Some("not aborted"));
    assert_eq!(operations(&mut editor).len(), 0);
    editor.git_operation_done(OperationOutcome::AskAbort {
        root: PathBuf::from("/r"),
        operation: GitOperation::Merge,
    });
    press(&mut editor, 'y');
    let asked = operations(&mut editor);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, OperationStep::Abort);
    assert_eq!(
        asked[0].1,
        StatusAt {
            path: None,
            dir: PathBuf::from("/r")
        }
    );
    editor.git_operation_done(OperationOutcome::Aborted(GitOperation::Merge));
    assert_eq!(editor.message(), Some("merge aborted"));
    editor.git_operation_done(OperationOutcome::Unsaved);
    assert_eq!(editor.message(), Some("save or close modified files first"));
}

#[test]
fn the_commands_need_the_experiment() {
    let mut editor = conflict_editor(&format!("#[|]#{TWO}"), true);
    editor.set_experiments(Experiments::default());
    assert!(
        editor
            .run(
                "exp_git_conflict_ours",
                glyph_editor::Invocation::new(Instant::now())
            )
            .is_err()
    );
}
