use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_config::Languages;
use querion_core::{ChangeSet, Edit, Rope, Transaction};
use querion_editor::{
    Block, ChangesBase, DiffMark, DocumentId, Editor, FileText, Mode, Place, Repo, Request, Role,
    RoleSpan, Stage, VirtualRow,
};
use querion_git::{EntryKind, Status};

use crate::common::{keys, run};
use crate::git_hunks::{base, diffed, git_on, hunk_editor};
use crate::git_status::{entry, open_asked, opened, picker_select};

const HEAD: &str = "a\nb\nc\nd\ne\nf\ng\n";

fn toggle(editor: &mut Editor) {
    run(editor, "git_diff_toggle", 1, Instant::now());
}

fn shown(head: &str, text: &str) -> Editor {
    let mut editor = hunk_editor(
        Mode::Normal,
        head,
        head,
        &format!("#[{}|]#{}", &text[..1], &text[1..]),
    );
    toggle(&mut editor);
    assert_eq!(editor.message(), Some("changes shown"));
    editor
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

fn rows(editor: &Editor) -> Vec<VirtualRow> {
    editor
        .blocks(editor.focused())
        .unwrap_or_else(|err| panic!("{err}"))
        .iter()
        .flat_map(|block: &Block| block.rows.clone())
        .collect()
}

fn texts(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
}

#[test]
fn old_lines_show_above_changes_and_deletions_and_not_for_additions() {
    let editor = shown(HEAD, "a\nB\nc\nd\nf\ng\nx\n");
    assert_eq!(blocks(&editor), [(1, texts(&["b"])), (4, texts(&["e"]))]);
    let start = shown(HEAD, "b\nc\nd\ne\nf\ng\n");
    assert_eq!(blocks(&start), [(0, texts(&["a"]))]);
    let end = shown(HEAD, "a\nb\nc\nd\ne\n");
    assert_eq!(blocks(&end), [(5, texts(&["f", "g"]))]);
    let added = shown(HEAD, "a\nb\nx\ny\nc\nd\ne\nf\ng\n");
    assert_eq!(blocks(&added), []);
}

#[test]
fn old_rows_have_the_old_background_without_their_line_break() {
    let editor = shown("a\r\nb\r\n", "a\r\nB\r\n");
    let [row] = rows(&editor)
        .try_into()
        .unwrap_or_else(|rows| panic!("{rows:?}"));
    assert_eq!(row.text, "b");
    assert_eq!(
        row.background,
        Some(Role::Diff {
            mark: DiffMark::Old,
            staged: false
        })
    );
}

#[test]
fn toggling_again_hides_the_changes() {
    let mut editor = shown(HEAD, "a\nB\nc\nd\ne\nf\ng\n");
    assert_eq!(blocks(&editor).len(), 1);
    toggle(&mut editor);
    assert_eq!(editor.message(), Some("changes hidden"));
    assert_eq!(blocks(&editor), []);
    assert!(!editor.focused_view().changes_shown());
}

#[test]
fn a_file_without_changes_model_says_so() {
    let mut editor = git_on();
    toggle(&mut editor);
    assert_eq!(editor.message(), Some("not a git file"));
    assert!(!editor.focused_view().changes_shown());
}

#[test]
fn a_view_opened_on_the_document_does_not_show_them() {
    let mut editor = shown(HEAD, "a\nB\nc\nd\ne\nf\ng\n");
    let document = editor.focused_view().document();
    let other = editor
        .open_view(document)
        .unwrap_or_else(|err| panic!("{err}"));
    let _ = editor.take_requests();
    assert!(
        !editor
            .view(other)
            .is_ok_and(querion_editor::View::changes_shown)
    );
    assert_eq!(editor.blocks(other).map(<[Block]>::len), Ok(0));
}

#[test]
fn changed_words_are_marked_on_paired_lines() {
    let editor = shown("let a = one;\nb\n", "let a = two;\nb\n");
    let [row] = rows(&editor)
        .try_into()
        .unwrap_or_else(|rows| panic!("{rows:?}"));
    assert_eq!(
        row.marks,
        [RoleSpan {
            bytes: 8..12,
            role: Role::Diff {
                mark: DiffMark::OldWord,
                staged: false
            }
        }]
    );
    let changes = editor.focused_document().git_changes().cloned();
    let words = changes.and_then(|changes| changes.hunks[0].words.clone());
    let new: Option<Vec<Vec<(usize, usize)>>> = words.map(|words| {
        words
            .new
            .iter()
            .map(|runs| runs.iter().map(|run| (run.start, run.end)).collect())
            .collect()
    });
    assert_eq!(new, Some(vec![vec![(8, 12)]]));
}

#[test]
fn unequal_hunks_and_hunks_over_the_limit_get_no_marks() {
    let unequal = shown("a\nb\nc\n", "a\nB\n");
    assert!(rows(&unequal).iter().all(|row| row.marks.is_empty()));
    let lines = |prefix: &str, n: usize| -> String {
        (0..n).fold(String::new(), |mut text, i| {
            let _ = writeln!(text, "{prefix}{i}");
            text
        })
    };
    let limit = querion_editor::WORD_DIFF_LINES;
    let at = shown(&lines("x", limit), &lines("y", limit));
    assert!(rows(&at).iter().all(|row| !row.marks.is_empty()));
    let over = shown(&lines("x", limit + 1), &lines("y", limit + 1));
    assert_eq!(rows(&over).len(), limit + 1);
    assert!(rows(&over).iter().all(|row| row.marks.is_empty()));
}

#[test]
fn staged_hunks_draw_at_half_strength() {
    let text = "a\nB\nc\n";
    let mut editor = hunk_editor(Mode::Normal, "a\nb\nc\n", text, "#[|a]#\nB\nc\n");
    toggle(&mut editor);
    let [row] = rows(&editor)
        .try_into()
        .unwrap_or_else(|rows| panic!("{rows:?}"));
    assert_eq!(
        row.background,
        Some(Role::Diff {
            mark: DiffMark::Old,
            staged: true
        })
    );
    let stage = editor
        .focused_document()
        .git_changes()
        .map(|changes| changes.hunks[0].stage);
    assert_eq!(stage, Some(Stage::Staged));
}

#[test]
fn typing_in_a_shown_hunk_keeps_its_block_and_drops_its_marks_until_the_next_diff() {
    let head = "let a = one;\nb\nc\n";
    let mut editor = shown(head, "let a = two;\nb\nc\n");
    assert_ne!(rows(&editor)[0].marks.len(), 0);
    let view = editor.focused();
    let changes = ChangeSet::from_edits(17, vec![Edit::insert(11, "2".to_owned())])
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let _ = editor.take_requests();
    assert_eq!(blocks(&editor), [(0, texts(&["let a = one;"]))]);
    assert_eq!(rows(&editor)[0].marks, []);
    diffed(&mut editor, head, head);
    let _ = editor.take_requests();
    assert_eq!(blocks(&editor), [(0, texts(&["let a = one;"]))]);
    assert_ne!(rows(&editor)[0].marks.len(), 0);
}

#[test]
fn lines_inserted_above_a_shown_hunk_move_its_block() {
    let mut editor = shown(HEAD, "a\nb\nc\nd\nE\nf\ng\n");
    assert_eq!(blocks(&editor), [(4, texts(&["e"]))]);
    let view = editor.focused();
    let changes = ChangeSet::from_edits(14, vec![Edit::insert(0, "x\ny\n".to_owned())])
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    let _ = editor.take_requests();
    assert_eq!(blocks(&editor), [(6, texts(&["e"]))]);
}

#[test]
fn old_rows_are_highlighted_once_the_head_text_is_parsed() {
    let head = "fn a() {}\nlet b = 1;\n";
    let mut editor = shown(head, "fn a() {}\nlet b = 2;\n");
    assert_eq!(rows(&editor)[0].spans, []);
    let parses: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::ParseBase {
                document,
                side: ChangesBase::Head,
                generation,
                grammar,
                text,
            } => Some((document, generation, grammar, text)),
            _ => None,
        })
        .collect();
    let [(document, generation, grammar, text)] = parses.as_slice() else {
        panic!("{parses:?}");
    };
    assert_eq!(text, &Rope::from_str(head));
    let tree = querion_syntax::parse(*grammar, text, None).unwrap_or_else(|| panic!("no tree"));
    let (document, generation, grammar) = (*document, *generation, *grammar);
    assert!(!editor.base_parse_result(
        document,
        ChangesBase::Head,
        generation + 1,
        grammar,
        tree.clone()
    ));
    assert!(!editor.base_parse_result(
        document,
        ChangesBase::Index,
        generation,
        grammar,
        tree.clone()
    ));
    assert!(editor.base_parse_result(document, ChangesBase::Head, generation, grammar, tree));
    let again = editor.take_requests();
    assert!(
        !again
            .iter()
            .any(|request| matches!(request, Request::ParseBase { .. }))
    );
    let row = &rows(&editor)[0];
    assert_eq!(row.text, "let b = 1;");
    assert!(
        row.spans
            .iter()
            .any(|span| matches!(span.role, Role::Syntax(name) if name.starts_with("keyword"))),
        "{:?}",
        row.spans
    );
}

const OTHER: &str = "/r/b.rs";

/// Opens `text` at `OTHER` in the focused view, its base `head`, diffed.
fn go_to_modified(editor: &mut Editor, head: &str, text: &str) -> DocumentId {
    let doc = editor.open_file(
        PathBuf::from(OTHER),
        FileText::new(Rope::from_str(text)),
        Place::Focused,
    );
    let repo = Repo {
        root: PathBuf::from("/r"),
        git_dir: PathBuf::from("/r/.git"),
        common_dir: PathBuf::from("/r/.git"),
    };
    assert!(editor.set_git_repo(doc, Path::new(OTHER), Some(repo)));
    assert!(editor.set_git_base(doc, 1, Some(base(head, head))));
    diffed(editor, head, head);
    let _ = editor.take_requests();
    doc
}

fn jump_back(editor: &mut Editor) {
    run(editor, "jump_backward", 1, Instant::now());
    let _ = editor.take_requests();
}

#[test]
fn the_changes_show_again_after_going_to_another_file_and_back() {
    let mut editor = shown(HEAD, "a\nB\nc\nd\ne\nf\ng\n");
    let first = editor.focused_view().document();
    go_to_modified(&mut editor, HEAD, "a\nb\nC\nd\ne\nf\ng\n");
    jump_back(&mut editor);
    assert_eq!(editor.focused_view().document(), first);
    assert!(editor.focused_view().changes_shown());
    assert_eq!(blocks(&editor), [(1, texts(&["b"]))]);
}

#[test]
fn a_modified_file_gone_to_keeps_its_changes_hidden() {
    let mut editor = shown(HEAD, "a\nB\nc\nd\ne\nf\ng\n");
    go_to_modified(&mut editor, HEAD, "a\nb\nC\nd\ne\nf\ng\n");
    assert!(!editor.focused_view().changes_shown());
    assert_eq!(blocks(&editor), []);
}

#[test]
fn toggling_in_another_file_leaves_the_first_files_setting() {
    let mut editor = shown(HEAD, "a\nB\nc\nd\ne\nf\ng\n");
    go_to_modified(&mut editor, HEAD, "a\nb\nC\nd\ne\nf\ng\n");
    toggle(&mut editor);
    assert_eq!(blocks(&editor), [(2, texts(&["c"]))]);
    toggle(&mut editor);
    assert_eq!(editor.message(), Some("changes hidden"));
    jump_back(&mut editor);
    assert!(editor.focused_view().changes_shown());
    assert_eq!(blocks(&editor), [(1, texts(&["b"]))]);
}

#[test]
fn a_file_closed_and_opened_again_starts_with_its_changes_hidden() {
    let mut editor = shown(HEAD, "a\nB\nc\nd\ne\nf\ng\n");
    let first = editor.focused_view().document();
    let path = editor
        .document(first)
        .ok()
        .and_then(|doc| doc.path().map(Path::to_path_buf))
        .unwrap_or_else(|| panic!("no path"));
    go_to_modified(&mut editor, HEAD, "a\nb\nC\nd\ne\nf\ng\n");
    editor
        .close_document(first)
        .unwrap_or_else(|err| panic!("{err}"));
    let again = editor.open_file(
        path,
        FileText::new(Rope::from_str("a\nB\nc\nd\ne\nf\ng\n")),
        Place::Focused,
    );
    assert_ne!(again, first);
    assert!(!editor.focused_view().changes_shown());
}

/// `text` at `/w/a.rs` opened from its `Changes` row of the status
/// picker, its base `head` and `index`; and the requests after.
fn against_index(head: &str, index: &str, text: &str) -> (Editor, Vec<Request>) {
    let mut editor = crate::picker::editor();
    editor.set_languages(Languages::builtin());
    let status = Status {
        head: true,
        entries: vec![entry(EntryKind::Changed, "MM", "a.rs")],
    };
    opened(&mut editor, status);
    picker_select(&mut editor, 3);
    keys(&mut editor, "ret");
    let (bases, requests) = open_asked(&mut editor, Some(head), index, text);
    assert_eq!(bases, [Some(ChangesBase::Index)]);
    (editor, requests)
}

const INDEX: &str = "a\nB\nc\nd\ne\nf\ng\n";

#[test]
fn a_view_against_the_index_shows_the_index_lines_above_unstaged_hunks() {
    let (editor, _) = against_index(HEAD, INDEX, "a\nB\nc\nd\nE\nf\ng\n");
    assert_eq!(blocks(&editor), [(4, texts(&["e"]))]);
}

#[test]
fn toggling_a_view_against_the_index_hides_it_then_shows_it_against_head() {
    let (mut editor, _) = against_index(HEAD, INDEX, "a\nB\nc\nd\nE\nf\ng\n");
    toggle(&mut editor);
    assert_eq!(editor.message(), Some("changes hidden"));
    assert_eq!(editor.focused_view().changes_base(), None);
    assert_eq!(blocks(&editor), []);
    toggle(&mut editor);
    assert_eq!(editor.message(), Some("changes shown"));
    assert_eq!(
        editor.focused_view().changes_base(),
        Some(ChangesBase::Head)
    );
    assert_eq!(blocks(&editor), [(1, texts(&["b"])), (4, texts(&["e"]))]);
}

#[test]
fn two_views_of_one_document_on_different_bases_have_their_own_blocks() {
    let (mut editor, _) = against_index(HEAD, INDEX, "a\nB\nc\nd\nE\nf\ng\n");
    let index_view = editor.focused();
    let document = editor.focused_view().document();
    let head_view = editor
        .open_view(document)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .focus(head_view)
        .unwrap_or_else(|err| panic!("{err}"));
    toggle(&mut editor);
    let _ = editor.take_requests();
    let lines = |editor: &Editor, view| -> Vec<usize> {
        editor
            .blocks(view)
            .unwrap_or_else(|err| panic!("{err}"))
            .iter()
            .map(|block| block.line)
            .collect()
    };
    assert_eq!(lines(&editor, head_view), [1, 4]);
    assert_eq!(lines(&editor, index_view), [4]);
}

#[test]
fn the_index_text_is_parsed_once_and_highlights_its_old_rows() {
    let head = "fn a() {}\nlet b = 1;\nlet c = 1;\n";
    let index = "fn a() {}\nlet b = 2;\nlet c = 1;\n";
    let (mut editor, requests) = against_index(head, index, "fn a() {}\nlet b = 2;\nlet c = 3;\n");
    assert_eq!(rows(&editor)[0].text, "let c = 1;");
    assert_eq!(rows(&editor)[0].spans, []);
    let parses: Vec<_> = requests
        .into_iter()
        .filter_map(|request| match request {
            Request::ParseBase {
                document,
                side,
                generation,
                grammar,
                text,
            } => Some((document, side, generation, grammar, text)),
            _ => None,
        })
        .collect();
    let [(document, ChangesBase::Index, generation, grammar, text)] = parses.as_slice() else {
        panic!("{parses:?}");
    };
    assert_eq!(text, &Rope::from_str(index));
    let tree = querion_syntax::parse(*grammar, text, None).unwrap_or_else(|| panic!("no tree"));
    assert!(editor.base_parse_result(*document, ChangesBase::Index, *generation, *grammar, tree));
    let again = editor.take_requests();
    assert!(
        !again
            .iter()
            .any(|request| matches!(request, Request::ParseBase { .. }))
    );
    let row = &rows(&editor)[0];
    assert!(
        row.spans
            .iter()
            .any(|span| matches!(span.role, Role::Syntax(name) if name.starts_with("keyword"))),
        "{:?}",
        row.spans
    );
}
