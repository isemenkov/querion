use std::path::{Path, PathBuf};
use std::time::Instant;

use glyph_config::Experiments;
use glyph_core::{ChangeSet, Edit, Rope, Transaction};
use glyph_editor::{
    Base, DocumentId, Editor, FileText, GIT_DIFF, ObjectId, Place, Repo, Request, Side,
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
