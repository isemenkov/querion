use std::path::PathBuf;
use std::time::Instant;

use glyph_config::{Experiments, Key, KeyCode, Modifiers};
use glyph_editor::{
    BranchOutcome, Editor, EditorError, GIT, GitHead, Invocation, KeyPress, ObjectId, PickerKind,
    PromptKind, RefEntry, RefKind, RefsMode, Repo, Request, StatusAt, SwitchRef, SyncCommand,
};

use crate::picker::{ROOT, editor, open, rows};

const A: &str = "5abd101ad1b642c3e35bd7cb9c93649d01c4b65d";

fn on() -> Editor {
    let mut editor = editor();
    let mut experiments = Experiments::default();
    assert!(experiments.set(GIT, true));
    editor.set_experiments(experiments);
    editor
}

fn run(editor: &mut Editor, name: &str) -> Result<(), EditorError> {
    editor.run(name, Invocation::new(Instant::now()))
}

fn key(editor: &mut Editor, text: &str) {
    let key = Key::parse(text).unwrap_or_else(|err| panic!("{err}"));
    editor
        .key(&KeyPress::new(key), Instant::now())
        .unwrap_or_else(|err| panic!("{text}: {err}"));
}

fn type_text(editor: &mut Editor, text: &str) {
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

fn entry(kind: RefKind, name: &str, current: bool, date: i64) -> RefEntry {
    RefEntry {
        kind,
        name: name.to_owned(),
        target: ObjectId::parse(A).unwrap_or_else(|| panic!("{A}")),
        current,
        track: None,
        date,
    }
}

fn refs() -> BranchOutcome {
    BranchOutcome::Refs {
        root: PathBuf::from("/r"),
        refs: vec![
            entry(RefKind::Local, "main", true, 9),
            entry(RefKind::Local, "dev", false, 5),
            entry(RefKind::Remote, "origin/feature/x", false, 7),
            entry(RefKind::Tag, "v1", false, 1),
        ],
    }
}

/// Runs `exp_git_switch` and gives the refs read it asked for.
fn asked(editor: &mut Editor) -> (u64, StatusAt, Vec<PathBuf>) {
    run(editor, "exp_git_switch").unwrap_or_else(|err| panic!("{err}"));
    let found: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitSwitchRefs { seq, at, modified } => Some((seq, at, modified)),
            _ => None,
        })
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    found.into_iter().next().unwrap_or_else(|| panic!("none"))
}

fn switches(editor: &mut Editor) -> Vec<Request> {
    editor
        .take_requests()
        .into_iter()
        .filter(|request| {
            matches!(
                request,
                Request::GitSwitch { .. }
                    | Request::GitSwitchRefs { .. }
                    | Request::GitBranchCreate { .. }
            )
        })
        .collect()
}

#[test]
fn commands_are_off_without_the_experiment() {
    let mut editor = editor();
    for name in ["exp_git_switch", "exp_git_branch_create"] {
        assert_eq!(
            run(&mut editor, name),
            Err(EditorError::ExperimentOff(GIT.to_owned()))
        );
    }
}

#[test]
fn switch_asks_with_the_modified_files_and_lists_the_other_refs() {
    let mut editor = on();
    let doc = open(&mut editor, "/w/a.txt", "a\n");
    key(&mut editor, "i");
    type_text(&mut editor, "x");
    key(&mut editor, "esc");
    let (seq, at, modified) = asked(&mut editor);
    assert_eq!(
        at,
        StatusAt {
            path: Some(PathBuf::from("/w/a.txt")),
            dir: PathBuf::from(ROOT),
        }
    );
    assert_eq!(modified, [PathBuf::from("/w/a.txt")]);
    assert!(editor.document(doc).is_ok());
    assert!(editor.git_switch_refs(seq, refs()));
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::Refs {
            mode: RefsMode::Switch {
                root: PathBuf::from("/r"),
            },
        })
    );
    assert_eq!(
        rows(&editor),
        ["remote  origin/feature/x", "branch  dev", "tag  v1"]
    );
    assert_eq!(
        editor.picker().map(|picker| picker.kind().hints()),
        Some("ret switch".to_owned())
    );
    key(&mut editor, "down");
    key(&mut editor, "ret");
    assert_eq!(editor.picker().map(|picker| picker.kind().clone()), None);
    assert_eq!(
        switches(&mut editor),
        [Request::GitSwitch {
            root: PathBuf::from("/r"),
            to: SwitchRef {
                kind: RefKind::Local,
                name: "dev".to_owned(),
            },
            modified: vec![PathBuf::from("/w/a.txt")],
        }]
    );
    assert_eq!(editor.message(), Some("switching to dev…"));
}

#[test]
fn only_the_newest_read_opens_the_picker() {
    let mut editor = on();
    let (first, _, _) = asked(&mut editor);
    let (second, _, _) = asked(&mut editor);
    assert!(!editor.git_switch_refs(first, refs()));
    assert!(editor.picker().is_none());
    assert!(editor.git_switch_refs(second, refs()));
    assert!(editor.picker().is_some());
}

#[test]
fn refusals_and_outcomes_say_what_happened() {
    let mut editor = on();
    let (seq, _, _) = asked(&mut editor);
    assert!(editor.git_switch_refs(seq, BranchOutcome::Unsaved));
    assert!(editor.picker().is_none());
    assert_eq!(editor.message(), Some("save or close modified files first"));
    let only = BranchOutcome::Refs {
        root: PathBuf::from("/r"),
        refs: vec![entry(RefKind::Local, "main", true, 1)],
    };
    let (seq, _, _) = asked(&mut editor);
    assert!(editor.git_switch_refs(seq, only));
    assert!(editor.picker().is_none());
    assert_eq!(editor.message(), Some("no other branch or tag"));
    for (outcome, message) in [
        (BranchOutcome::Switched("dev".into()), "switched to dev"),
        (
            BranchOutcome::Created("topic".into()),
            "created and switched to topic",
        ),
        (BranchOutcome::NotRepo, "not a git repository"),
        (BranchOutcome::Busy(SyncCommand::Pull), "pull is running"),
        (BranchOutcome::Invalid, "not a valid branch name"),
        (BranchOutcome::Exists("main".into()), "branch main exists"),
        (
            BranchOutcome::SwitchFailed("Your local changes would be overwritten".into()),
            "cannot switch: Your local changes would be overwritten",
        ),
    ] {
        editor.git_branch_done(outcome);
        assert_eq!(editor.message(), Some(message));
    }
}

#[test]
fn the_switch_picker_resumes_over_refs_read_again() {
    let mut editor = on();
    let (seq, _, _) = asked(&mut editor);
    assert!(editor.git_switch_refs(seq, refs()));
    key(&mut editor, "esc");
    run(&mut editor, "picker_resume").unwrap_or_else(|err| panic!("{err}"));
    let asked: Vec<Request> = switches(&mut editor);
    let [Request::GitSwitchRefs { seq, at, .. }] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert_eq!(at.dir, PathBuf::from("/r"));
    assert!(editor.picker().is_some_and(glyph_editor::Picker::walking));
    assert!(editor.git_switch_refs(*seq, refs()));
    assert_eq!(rows(&editor).len(), 3);
}

#[test]
fn create_asks_for_a_name_in_a_plain_prompt() {
    let mut editor = on();
    run(&mut editor, "exp_git_branch_create").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::Branch)
    );
    assert_eq!(
        editor.prompt().map(glyph_editor::Prompt::label),
        Some("new branch: ")
    );
    type_text(&mut editor, " topic/new ");
    key(&mut editor, "ret");
    assert_eq!(editor.prompt(), None);
    assert_eq!(
        switches(&mut editor),
        [Request::GitBranchCreate {
            at: StatusAt {
                path: None,
                dir: PathBuf::from(ROOT),
            },
            name: "topic/new".to_owned(),
        }]
    );
    run(&mut editor, "exp_git_branch_create").unwrap_or_else(|err| panic!("{err}"));
    key(&mut editor, "ret");
    assert_eq!(switches(&mut editor), []);
    assert_eq!(editor.history().count(), 0);
}

#[test]
fn the_head_shows_with_git_on_and_goes_with_the_repository() {
    let mut editor = on();
    let doc = open(&mut editor, "/w/a.txt", "a\n");
    assert_eq!(editor.git_head_label(doc), None);
    let repo = Repo {
        root: "/w".into(),
        git_dir: "/w/.git".into(),
        common_dir: "/w/.git".into(),
    };
    let path = PathBuf::from("/w/a.txt");
    assert!(!editor.set_git_head(doc, 1, Some(GitHead::Branch("main".into()))));
    let asked = editor
        .take_requests()
        .into_iter()
        .any(|request| matches!(request, Request::GitRepo { .. }));
    assert!(asked, "git on alone asks for the repository");
    assert!(editor.set_git_repo(doc, &path, Some(repo)));
    assert!(editor.set_git_head(doc, 2, Some(GitHead::Branch("main".into()))));
    assert_eq!(editor.git_head_label(doc), Some("main".to_owned()));
    assert!(!editor.set_git_head(doc, 1, Some(GitHead::Detached("1a2b3c4".into()))));
    assert!(editor.set_git_head(doc, 3, Some(GitHead::Detached("1a2b3c4".into()))));
    assert_eq!(editor.git_head_label(doc), Some("(1a2b3c4)".to_owned()));
    assert!(editor.set_git_repo(doc, &path, None));
    assert_eq!(editor.git_head_label(doc), None);
    editor.set_experiments(Experiments::default());
    assert_eq!(editor.git_head_label(doc), None);
}
