use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use glyph_config::Experiments;
use glyph_core::{ChangeSet, Edit, Rope, Transaction};
use glyph_editor::{
    Base, Changes, DIFF_DEBOUNCE, DocumentId, Editor, FileText, GIT_DIFF, HunkKind, ObjectId,
    Place, Repo, Request, Side, Stage,
};

fn on() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let mut experiments = Experiments::default();
    assert!(experiments.set(GIT_DIFF, true));
    editor.set_experiments(experiments);
    editor
}

fn git_requests(editor: &mut Editor) -> Vec<String> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitRepo { document, path } => {
                Some(format!("repo {document} {}", path.display()))
            }
            Request::GitForget { document } => Some(format!("forget {document}")),
            _ => None,
        })
        .collect()
}

fn repo(root: &str) -> Repo {
    Repo {
        root: PathBuf::from(root),
        git_dir: Path::new(root).join(".git"),
        common_dir: Path::new(root).join(".git"),
    }
}

fn oid(digit: char) -> ObjectId {
    let hex: String = std::iter::repeat_n(digit, 40).collect();
    ObjectId::parse(&hex).unwrap_or_else(|| panic!("{hex}"))
}

fn base(head: &str, index: &str) -> Base {
    Base {
        head: Some(Side {
            oid: oid('1'),
            text: Some(Rope::from_str(head)),
        }),
        index: Some(Side {
            oid: oid('2'),
            text: Some(Rope::from_str(index)),
        }),
    }
}

fn opened(editor: &mut Editor, path: &str) -> DocumentId {
    editor.open_document(Rope::from_str("a\n"), Some(PathBuf::from(path)))
}

#[test]
fn with_the_experiment_off_nothing_is_asked_or_stored() {
    let mut editor = Editor::with_builtin_commands();
    let doc = opened(&mut editor, "/r/a.rs");
    editor
        .set_path(doc, PathBuf::from("/r/b.rs"))
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.close_document(doc).is_ok());
    assert_eq!(git_requests(&mut editor), Vec::<String>::new());
    let doc = opened(&mut editor, "/r/a.rs");
    assert!(!editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/r"))));
    assert!(!editor.set_git_base(doc, 1, Some(base("a\n", "a\n"))));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!((document.git_repo(), document.git_base()), (None, None));
}

#[test]
fn opening_a_file_asks_for_its_repository() {
    let mut editor = on();
    let doc = opened(&mut editor, "/r/a.rs");
    let file = editor.open_file(
        PathBuf::from("/r/b.rs"),
        FileText::new(Rope::from_str("b\n")),
        Place::Focused,
    );
    editor.open_document(Rope::new(), None);
    assert_eq!(
        git_requests(&mut editor),
        [
            format!("repo {doc} /r/a.rs"),
            format!("repo {file} /r/b.rs")
        ]
    );
}

#[test]
fn the_base_is_stored_and_its_generation_raised() {
    let mut editor = on();
    let doc = opened(&mut editor, "/r/a.rs");
    assert!(editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/r"))));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(document.git_repo(), Some(&repo("/r")));
    assert_eq!(document.git_base_generation(), 0);
    assert!(editor.set_git_base(doc, 1, Some(base("h\n", "i\n"))));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    let stored = document.git_base().unwrap_or_else(|| panic!("no base"));
    assert_eq!(
        stored.head_text().map(Rope::to_string),
        Some("h\n".to_owned())
    );
    assert_eq!(
        stored
            .index_text()
            .map(|(text, oid)| (text.to_string(), oid.clone())),
        Some(("i\n".to_owned(), oid('2')))
    );
    assert_eq!(document.git_base_generation(), 1);
    assert!(editor.set_git_base(doc, 2, Some(base("h\n", "i\n"))));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(document.git_base_generation(), 1);
    assert!(editor.set_git_base(doc, 3, None));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        (document.git_base(), document.git_base_generation()),
        (None, 2)
    );
}

#[test]
fn an_edit_keeps_the_base() {
    let mut editor = on();
    let doc = opened(&mut editor, "/r/a.rs");
    assert!(editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/r"))));
    assert!(editor.set_git_base(doc, 1, Some(base("a\n", "a\n"))));
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    let changes =
        ChangeSet::from_edits(2, vec![Edit::insert(0, "x")]).unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(document.text().to_string(), "xa\n");
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(document.git_base(), Some(&base("a\n", "a\n")));
    assert_eq!(document.git_base_generation(), 1);
}

#[test]
fn an_older_refresh_is_dropped() {
    let mut editor = on();
    let doc = opened(&mut editor, "/r/a.rs");
    assert!(editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/r"))));
    assert!(editor.set_git_base(doc, 5, Some(base("new\n", "new\n"))));
    assert!(!editor.set_git_base(doc, 4, Some(base("old\n", "old\n"))));
    assert!(!editor.set_git_base(doc, 5, Some(base("old\n", "old\n"))));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(document.git_base(), Some(&base("new\n", "new\n")));
}

#[test]
fn results_for_a_closed_document_are_dropped() {
    let mut editor = on();
    let doc = opened(&mut editor, "/r/a.rs");
    assert!(editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/r"))));
    git_requests(&mut editor);
    assert!(editor.close_document(doc).is_ok());
    assert_eq!(git_requests(&mut editor), [format!("forget {doc}")]);
    assert!(!editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/r"))));
    assert!(!editor.set_git_base(doc, 1, Some(base("a\n", "a\n"))));
}

#[test]
fn a_new_path_asks_again_and_drops_the_old_answers() {
    let mut editor = on();
    let doc = opened(&mut editor, "/r/a.rs");
    assert!(editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/r"))));
    assert!(editor.set_git_base(doc, 1, Some(base("a\n", "a\n"))));
    git_requests(&mut editor);
    editor
        .set_path(doc, PathBuf::from("/s/a.rs"))
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(git_requests(&mut editor), [format!("repo {doc} /s/a.rs")]);
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!((document.git_repo(), document.git_base()), (None, None));
    assert_eq!(document.git_base_generation(), 2);
    assert!(!editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/r"))));
    assert!(!editor.set_git_base(doc, 2, Some(base("a\n", "a\n"))));
    assert!(editor.set_git_repo(doc, Path::new("/s/a.rs"), None));
    assert!(!editor.set_git_base(doc, 3, Some(base("a\n", "a\n"))));
    editor
        .set_path(doc, PathBuf::from("/s/a.rs"))
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(git_requests(&mut editor), Vec::<String>::new());
}

#[test]
fn another_repository_drops_the_base() {
    let mut editor = on();
    let doc = opened(&mut editor, "/r/a.rs");
    assert!(editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/r"))));
    assert!(editor.set_git_base(doc, 1, Some(base("a\n", "a\n"))));
    assert!(editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/r"))));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert!(document.git_base().is_some());
    assert!(editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/q"))));
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(document.git_repo(), Some(&repo("/q")));
    assert_eq!(document.git_base(), None);
}

#[test]
fn a_document_too_large_for_whole_file_features_is_not_asked_for() {
    let mut editor = on();
    let mut big = Rope::from_str(&"ab\n".repeat(1 << 18));
    while big.len_bytes() <= glyph_editor::WHOLE_FILE_LIMIT {
        big.append(big.clone());
    }
    editor.open_document(big, Some(PathBuf::from("/r/big")));
    assert_eq!(git_requests(&mut editor), Vec::<String>::new());
}

/// The `GitDiff` requests as (document, version, generation, text).
fn diff_requests(editor: &mut Editor) -> Vec<(DocumentId, u64, u64, Base, Rope)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitDiff {
                document,
                version,
                generation,
                base,
                text,
            } => Some((document, version, generation, base, text)),
            _ => None,
        })
        .collect()
}

fn with_base(editor: &mut Editor, text: &str, head: &str, index: &str) -> DocumentId {
    let doc = editor.open_document(Rope::from_str(text), Some(PathBuf::from("/r/a.rs")));
    assert!(editor.set_git_repo(doc, Path::new("/r/a.rs"), Some(repo("/r"))));
    assert!(editor.set_git_base(doc, 1, Some(base(head, index))));
    doc
}

fn answer(editor: &mut Editor) -> bool {
    let requests = diff_requests(editor);
    let [(document, version, generation, base, text)] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    let changes = Changes::compute(base, text, *version);
    editor.set_git_changes(*document, *version, *generation, changes)
}

fn hunks(editor: &Editor, doc: DocumentId) -> Vec<(std::ops::Range<usize>, HunkKind, Stage)> {
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    document
        .git_changes()
        .map(|changes| {
            changes
                .hunks
                .iter()
                .map(|hunk| (hunk.current.clone(), hunk.kind, hunk.stage))
                .collect()
        })
        .unwrap_or_default()
}

fn type_at(editor: &mut Editor, doc: DocumentId, at: usize, text: &str) {
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    let len = editor
        .document(doc)
        .unwrap_or_else(|err| panic!("{err}"))
        .text()
        .len_chars();
    let changes = ChangeSet::from_edits(len, vec![Edit::insert(at, text)])
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
}

#[test]
fn a_base_asks_for_the_diff_at_once_and_the_answer_is_kept() {
    let mut editor = on();
    let doc = with_base(
        &mut editor,
        "a
B
c
",
        "a
b
c
",
        "a
B
c
",
    );
    assert!(answer(&mut editor));
    assert_eq!(
        hunks(&editor, doc),
        [(1..2, HunkKind::Changed, Stage::Staged)]
    );
    assert_eq!(diff_requests(&mut editor).len(), 0);
    assert_eq!(editor.deadline(), None);
}

#[test]
fn an_edit_moves_the_hunks_at_once_and_asks_after_the_pause() {
    let mut editor = on();
    let doc = with_base(
        &mut editor,
        "a
b
C
",
        "a
b
c
",
        "a
b
c
",
    );
    assert!(answer(&mut editor));
    type_at(
        &mut editor,
        doc,
        0,
        "x
",
    );
    assert_eq!(
        hunks(&editor, doc),
        [
            (0..1, HunkKind::Added, Stage::Unstaged),
            (3..4, HunkKind::Changed, Stage::Unstaged)
        ]
    );
    let before = Instant::now();
    assert_eq!(diff_requests(&mut editor).len(), 0);
    let due = editor.deadline().unwrap_or_else(|| panic!("no deadline"));
    assert!(due >= before + DIFF_DEBOUNCE);
    type_at(&mut editor, doc, 0, "y");
    assert_eq!(diff_requests(&mut editor).len(), 0);
    assert!(editor.deadline().is_some_and(|later| later >= due));
    editor.tick(Instant::now());
    assert_eq!(diff_requests(&mut editor).len(), 0);
    editor.tick(Instant::now() + DIFF_DEBOUNCE + Duration::from_millis(1));
    assert!(answer(&mut editor));
    assert_eq!(
        hunks(&editor, doc),
        [
            (0..1, HunkKind::Added, Stage::Unstaged),
            (3..4, HunkKind::Changed, Stage::Unstaged)
        ]
    );
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        document.git_changes().map(|changes| changes.version),
        Some(document.version())
    );
    assert_eq!(editor.deadline(), None);
}

#[test]
fn stale_diffs_are_dropped_by_version_and_base() {
    let mut editor = on();
    let doc = with_base(
        &mut editor,
        "a
",
        "b
",
        "b
",
    );
    let requests = diff_requests(&mut editor);
    let [(_, version, generation, base, text)] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    type_at(&mut editor, doc, 0, "x");
    let changes = Changes::compute(base, text, *version);
    assert!(!editor.set_git_changes(doc, *version, *generation, changes.clone()));
    let now = editor
        .document(doc)
        .unwrap_or_else(|err| panic!("{err}"))
        .version();
    assert!(!editor.set_git_changes(doc, now, *generation + 1, changes.clone()));
    let serial = |editor: &Editor| {
        editor
            .document(doc)
            .unwrap_or_else(|err| panic!("{err}"))
            .git_changes_serial()
    };
    let before = serial(&editor);
    assert!(editor.set_git_changes(doc, now, *generation, changes));
    assert_eq!(serial(&editor), before + 1);
    assert!(editor.set_git_base(
        doc,
        2,
        Some(base_of(
            "c
"
        ))
    ));
    let requests = diff_requests(&mut editor);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].2, generation + 1);
    assert!(!editor.set_git_changes(doc, now, *generation, None));
    assert!(editor.set_git_base(doc, 3, None));
    assert_eq!(hunks(&editor, doc), []);
    assert_eq!(serial(&editor), before + 2);
    assert_eq!(diff_requests(&mut editor).len(), 0);
}

fn base_of(text: &str) -> Base {
    base(text, text)
}
