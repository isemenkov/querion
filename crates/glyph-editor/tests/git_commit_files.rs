use std::path::{Path, PathBuf};
use std::time::Instant;

use glyph_config::{KeyCode, KeySequence};
use glyph_core::{Rope, Selection};
use glyph_editor::{
    Base, Changes, Commit, CommitFile, CommitText, Editor, EditorError, Grammar, HunkKind,
    Invocation, KeyPress, LogBatch, LogRow, LogStart, ObjectId, PickerKind, PreviewBody,
    PreviewFile, ReadOnly, Ref, RefKind, RefsState, Repo, Request, SharedGraph, Side,
};
use glyph_git::{ChangedFile, FileChange, FileSide, Order};

use crate::picker::rows;

fn on() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    editor.set_directories(PathBuf::from("/r"), PathBuf::from("/r"));
    editor
}

fn repo() -> Repo {
    Repo {
        root: PathBuf::from("/r"),
        git_dir: PathBuf::from("/r/.git"),
        common_dir: PathBuf::from("/r/.git"),
    }
}

fn id(n: usize) -> ObjectId {
    ObjectId::parse(&format!("{n:040x}")).unwrap_or_else(|| panic!("{n}"))
}

fn short(n: usize) -> String {
    id(n).as_str()[..7].to_owned()
}

fn run(editor: &mut Editor, name: &str) -> Result<(), EditorError> {
    editor.run(name, Invocation::new(Instant::now()))
}

fn type_keys(editor: &mut Editor, typed: &str) {
    let sequence = KeySequence::parse(typed).unwrap_or_else(|err| panic!("{err}"));
    for key in sequence.keys() {
        let text = match key.code {
            KeyCode::Char(c) if key.mods.is_empty() => Some(c.to_string()),
            _ => None,
        };
        let press = KeyPress {
            key: *key,
            fallback: None,
            text,
        };
        editor
            .key(&press, Instant::now())
            .unwrap_or_else(|err| panic!("{typed}: {err}"));
    }
}

/// A log of commit 2 ("Fix it", parent 1) over the root commit 1.
fn log() -> Editor {
    let mut editor = on();
    run(&mut editor, "git_log").unwrap_or_else(|err| panic!("{err}"));
    let (load, graph): (u64, SharedGraph) = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitLogLoad {
                load,
                start: LogStart::Discover { .. },
                order: Order::Topo,
                graph,
                ..
            } => Some((load, graph)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no load"));
    let commits = vec![
        Commit {
            id: id(2),
            parents: vec![id(1)],
            refs: vec![Ref {
                kind: RefKind::Head,
                name: "main".into(),
            }],
            author: "Ann".into(),
            time: 0,
            subject: "Fix it".into(),
        },
        Commit {
            id: id(1),
            parents: Vec::new(),
            refs: Vec::new(),
            author: "Ann".into(),
            time: 0,
            subject: "Root".into(),
        },
    ];
    let laid = {
        let mut graph = graph.lock();
        let mut laid = graph.push(&commits);
        laid.extend(graph.finish());
        laid
    };
    let rows = commits
        .into_iter()
        .zip(laid)
        .map(|(commit, graph)| LogRow { commit, graph })
        .collect();
    assert!(editor.git_log_batch(
        load,
        LogBatch {
            repo: Some(repo()),
            refs: Some(RefsState::default()),
            rows,
            done: true,
        },
    ));
    editor.take_requests();
    editor
}

fn blob(n: usize) -> FileSide {
    FileSide { blob: Some(id(n)) }
}

fn changed(change: FileChange, path: &str) -> ChangedFile {
    ChangedFile {
        change,
        path: PathBuf::from(path),
        old: None,
        new: (change != FileChange::Deleted).then(|| blob(20)),
        before: (change != FileChange::Added).then(|| blob(10)),
        added: Some(1),
        deleted: Some(1),
    }
}

fn files() -> Vec<ChangedFile> {
    vec![
        changed(FileChange::Modified, "src/a.rs"),
        changed(FileChange::Added, "new.rs"),
        changed(FileChange::Deleted, "gone.txt"),
    ]
}

/// Runs `git_log_files` on the row under the cursor; its request's
/// sequence, commit and parent.
fn listed(editor: &mut Editor) -> (u64, ObjectId, Option<ObjectId>) {
    run(editor, "git_log_files").unwrap_or_else(|err| panic!("{err}"));
    let asked: Vec<Request> = editor.take_requests();
    let found = asked.iter().find_map(|request| match request {
        Request::GitCommitFiles {
            seq,
            root,
            id,
            parent,
        } => {
            assert_eq!(root, Path::new("/r"));
            Some((*seq, id.clone(), parent.clone()))
        }
        _ => None,
    });
    found.unwrap_or_else(|| panic!("{asked:?}"))
}

fn picked(editor: &mut Editor) -> (u64, CommitFile) {
    let (seq, ..) = listed(editor);
    assert!(editor.git_commit_files(seq, Ok(files())));
    type_keys(editor, "ret");
    opening(editor).unwrap_or_else(|| panic!("no file asked"))
}

fn opening(editor: &mut Editor) -> Option<(u64, CommitFile)> {
    editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitCommitFile { seq, file } => Some((seq, *file)),
            _ => None,
        })
}

fn head(text: &str) -> Base {
    Base {
        head: Some(Side {
            oid: id(10),
            text: Some(Rope::from_str(text)),
        }),
        index: None,
    }
}

#[test]
fn outside_the_log_it_says_so() {
    let mut editor = on();
    run(&mut editor, "git_log_files").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.message(), Some("not in the git log"));
    assert!(
        !editor
            .take_requests()
            .iter()
            .any(|request| matches!(request, Request::GitCommitFiles { .. }))
    );
}

#[test]
fn the_files_of_the_commit_open_a_picker_titled_by_it() {
    let mut editor = log();
    let (seq, commit, parent) = listed(&mut editor);
    assert_eq!((commit, parent), (id(2), Some(id(1))));
    assert!(!editor.git_commit_files(seq + 1, Ok(files())), "not asked");
    assert!(editor.git_commit_files(seq, Ok(files())));
    let title = format!("{} Fix it", short(2));
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::CommitFiles {
            root: PathBuf::from("/r"),
            id: id(2),
            title: title.clone(),
        })
    );
    assert_eq!(
        editor
            .picker()
            .and_then(glyph_editor::Picker::title)
            .map(|parts| parts[0].text.clone()),
        Some(title)
    );
    assert_eq!(
        rows(&editor),
        [
            "M  +1 −1  src/a.rs",
            "A  +1 −1  new.rs",
            "D  +1 −1  gone.txt"
        ]
    );
    assert!(!editor.git_commit_files(seq, Ok(files())), "taken once");
}

#[test]
fn a_root_commit_has_no_parent_and_none_changed_says_so() {
    let mut editor = log();
    let view = editor.focused();
    let text = editor.focused_document().text().clone();
    editor
        .set_selection(view, Selection::point(text.line_to_char(1)))
        .unwrap_or_else(|err| panic!("{err}"));
    let (seq, commit, parent) = listed(&mut editor);
    assert_eq!((commit, parent), (id(1), None));
    assert!(editor.git_commit_files(seq, Ok(Vec::new())));
    assert_eq!(editor.message(), Some("no changed files"));
    assert!(editor.picker().is_none());
    let (seq, ..) = listed(&mut editor);
    assert!(editor.git_commit_files(seq, Err("git diff-tree failed: bad".into())));
    assert_eq!(editor.message(), Some("git diff-tree failed: bad"));
}

#[test]
fn a_file_opens_read_only_with_its_changes_against_the_parent() {
    let mut editor = log();
    let (seq, file) = picked(&mut editor);
    assert_eq!(file.shown_path(), Path::new("src/a.rs"));
    assert!(editor.picker().is_none());
    let read = CommitText {
        text: Some(Rope::from_str("fn a() {}\nfn b() {}\n")),
        base: Some(head("fn a() {}\n")),
    };
    assert!(editor.git_commit_file(seq, &file, Ok(read.clone())));
    assert!(!editor.git_commit_file(seq, &file, Ok(read)), "taken once");
    let doc = editor.focused_view().document();
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(document.name(), format!("src/a.rs @ {}", short(2)));
    assert_eq!(document.path(), None);
    assert!(document.is_generated());
    assert_eq!(document.read_only(), Some(ReadOnly::Generated));
    assert_eq!(document.language(), Some("rust"));
    assert_eq!(
        document.syntax().map(glyph_editor::Syntax::grammar),
        Some(Grammar::Rust)
    );
    assert!(!document.has_language_server());
    let base = document.git_base().cloned();
    assert_eq!(base, Some(head("fn a() {}\n")));
    let diff = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitDiff {
                document,
                version,
                generation,
                base,
                text,
            } => Some((document, version, generation, base, text)),
            _ => None,
        });
    let (document, version, generation, base, text) =
        diff.unwrap_or_else(|| panic!("no diff asked"));
    assert_eq!(document, doc);
    let changes = Changes::compute(&base, &text, version);
    assert!(editor.set_git_changes(doc, version, generation, changes));
    let kinds: Vec<HunkKind> = editor
        .document(doc)
        .ok()
        .and_then(glyph_editor::Document::git_changes)
        .map_or_default(|changes| changes.hunks.iter().map(|hunk| hunk.kind).collect());
    assert_eq!(kinds, [HunkKind::Added]);
    run(&mut editor, "git_diff_toggle").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.message(), Some("changes shown"));
    assert!(!editor.set_git_base(doc, u64::MAX, None), "no refresh");
    assert_eq!(
        editor
            .document(doc)
            .ok()
            .and_then(|doc| doc.git_base().cloned()),
        Some(head("fn a() {}\n"))
    );
    for name in [
        "delete_selection",
        "git_stage_hunk",
        "git_unstage_hunk",
        "git_revert_hunk",
    ] {
        assert!(
            matches!(
                run(&mut editor, name),
                Err(EditorError::ReadOnly(ReadOnly::Generated))
            ),
            "{name}"
        );
    }
    assert!(
        !editor
            .take_requests()
            .iter()
            .any(|request| matches!(request, Request::GitWriteIndex { .. }))
    );
    assert!(editor.session().is_none(), "kept out of sessions");
    assert_eq!(editor.modified_documents(), []);
}

#[test]
fn opening_one_already_open_focuses_it() {
    let mut editor = log();
    let (seq, file) = picked(&mut editor);
    let read = CommitText {
        text: Some(Rope::from_str("a\n")),
        base: Some(head("b\n")),
    };
    assert!(editor.git_commit_file(seq, &file, Ok(read)));
    let doc = editor.focused_view().document();
    let scratch = editor.open_document(Rope::from("x"), None);
    editor
        .show_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    run(&mut editor, "picker_resume").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(rows(&editor).len(), 3, "resumed over the same files");
    type_keys(&mut editor, "ret");
    assert_eq!(opening(&mut editor), None);
    assert_eq!(editor.focused_view().document(), doc);
}

#[test]
fn an_added_file_is_all_added_and_a_deleted_one_shows_the_parent() {
    let mut editor = log();
    let (seq, ..) = listed(&mut editor);
    assert!(editor.git_commit_files(seq, Ok(files())));
    type_keys(&mut editor, "down ret");
    let (seq, file) = opening(&mut editor).unwrap_or_else(|| panic!("no file asked"));
    assert_eq!(file.file.change, FileChange::Added);
    let read = CommitText {
        text: Some(Rope::from_str("x\ny\n")),
        base: Some(Base::default()),
    };
    assert!(editor.git_commit_file(seq, &file, Ok(read)));
    let doc = editor.focused_view().document();
    let diff = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitDiff { base, text, .. } => Some(Changes::compute(&base, &text, 0)),
            _ => None,
        });
    let hunks = diff.flatten().map(|changes| changes.hunks);
    assert_eq!(
        hunks.map(|hunks| hunks.iter().map(|h| (h.kind, h.current.clone())).collect()),
        Some(vec![(HunkKind::Added, 0..2)])
    );
    assert_eq!(
        editor.document(doc).map(glyph_editor::Document::name).ok(),
        Some(format!("new.rs @ {}", short(2)))
    );
    run(&mut editor, "picker_resume").unwrap_or_else(|err| panic!("{err}"));
    type_keys(&mut editor, "down ret");
    let (seq, file) = opening(&mut editor).unwrap_or_else(|| panic!("no file asked"));
    assert_eq!(file.shown_at(), Some(&id(1)));
    let read = CommitText {
        text: Some(Rope::from_str("old\n")),
        base: None,
    };
    assert!(editor.git_commit_file(seq, &file, Ok(read)));
    let document = editor.focused_document();
    assert_eq!(document.name(), format!("gone.txt @ {}", short(1)));
    assert_eq!(document.git_base(), None);
}

#[test]
fn a_file_that_is_not_text_opens_nothing() {
    let mut editor = log();
    let (seq, file) = picked(&mut editor);
    let before = editor.focused_view().document();
    let read = CommitText {
        text: None,
        base: None,
    };
    assert!(editor.git_commit_file(seq, &file, Ok(read)));
    assert_eq!(
        editor.message().map(str::to_owned),
        Some(format!("src/a.rs is not text at {}", short(2)))
    );
    assert_eq!(editor.focused_view().document(), before);
}

#[test]
fn the_preview_reads_the_version_that_opens() {
    let mut editor = log();
    let (seq, ..) = listed(&mut editor);
    assert!(editor.git_commit_files(seq, Ok(files())));
    editor.set_picker_room(10, Some(9));
    let asked = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::PreviewCommit {
                picker,
                generation,
                root,
                path,
                blob,
                grammar,
            } => Some((picker, generation, root, path, blob, grammar)),
            _ => None,
        });
    let (picker, generation, root, path, blob, grammar) =
        asked.unwrap_or_else(|| panic!("no preview asked"));
    assert_eq!(
        (root, path.clone(), blob, grammar),
        (
            PathBuf::from("/r"),
            PathBuf::from("/r/src/a.rs"),
            Some(id(20)),
            Some(Grammar::Rust)
        )
    );
    let text = PreviewFile::Text {
        text: Rope::from_str("fn a() {}\n"),
        syntax: None,
    };
    assert!(editor.preview_result(picker, generation, path, text));
    let pane = editor
        .picker_preview()
        .unwrap_or_else(|| panic!("no preview"));
    assert_eq!(pane.title, format!("src/a.rs @ {}", short(2)));
    assert!(matches!(pane.body, PreviewBody::Text { line: 0, .. }));
    type_keys(&mut editor, "down down");
    editor.set_picker_room(10, Some(9));
    let deleted = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::PreviewCommit { path, blob, .. } => Some((path, blob)),
            _ => None,
        });
    assert_eq!(
        deleted,
        Some((PathBuf::from("/r/gone.txt"), Some(id(10)))),
        "a deleted file previews the parent's version"
    );
    assert_eq!(
        editor.picker_preview().map(|pane| pane.title),
        Some(format!("gone.txt @ {}", short(1)))
    );
}
