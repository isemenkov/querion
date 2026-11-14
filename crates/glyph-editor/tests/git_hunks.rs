use std::path::{Path, PathBuf};
use std::time::Instant;

use glyph_config::Experiments;
use glyph_core::{ChangeSet, Edit, Rope, Selection, Transaction};
use glyph_editor::{
    Base, Changes, Editor, EditorError, GIT_DIFF, Invocation, Mode, ObjectId, Repo, Side,
};

use crate::common::{parse, run, state};

const N: Mode = Mode::Normal;
const S: Mode = Mode::Select;
const PATH: &str = "/r/a.rs";

const HEAD: &str = "a\nb\nc\nd\ne\nf\ng\n";
const TEXT: &str = "a\nB\nc\nd\nf\ng\nx\n";

fn oid(digit: char) -> ObjectId {
    let hex: String = std::iter::repeat_n(digit, 40).collect();
    ObjectId::parse(&hex).unwrap_or_else(|| panic!("{hex}"))
}

pub(crate) fn base(head: &str, index: &str) -> Base {
    let index_oid = if head == index { oid('1') } else { oid('2') };
    Base {
        head: Some(Side {
            oid: oid('1'),
            text: Some(Rope::from_str(head)),
        }),
        index: Some(Side {
            oid: index_oid,
            text: Some(Rope::from_str(index)),
        }),
    }
}

pub(crate) fn git_on() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let mut experiments = Experiments::default();
    assert!(experiments.set(GIT_DIFF, true));
    editor.set_experiments(experiments);
    editor
}

/// The changes of the focused document against `head` and `index`, as
/// a finished diff gives them.
pub(crate) fn diffed(editor: &mut Editor, head: &str, index: &str) {
    let doc = editor.focused_view().document();
    let base = base(head, index);
    let document = editor.document(doc).unwrap_or_else(|err| panic!("{err}"));
    let (version, generation) = (document.version(), document.git_base_generation());
    let changes = Changes::compute(&base, document.text(), version);
    assert!(editor.set_git_changes(doc, version, generation, changes));
}

/// `marked` as the file at `PATH` in `mode`, its base `head` and
/// `index`, diffed.
pub(crate) fn hunk_editor(mode: Mode, head: &str, index: &str, marked: &str) -> Editor {
    let (text, selection) = parse(marked);
    let mut editor = git_on();
    let doc = editor.open_document(Rope::from_str(&text), Some(PathBuf::from(PATH)));
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_mode(mode);
    let repo = Repo {
        root: PathBuf::from("/r"),
        git_dir: PathBuf::from("/r/.git"),
        common_dir: PathBuf::from("/r/.git"),
    };
    assert!(editor.set_git_repo(doc, Path::new(PATH), Some(repo)));
    assert!(editor.set_git_base(doc, 1, Some(base(head, index))));
    diffed(&mut editor, head, index);
    editor
}

fn case_n(mode: Mode, before: &str, command: &str, count: usize, after: &str) -> Editor {
    let mut editor = hunk_editor(mode, HEAD, HEAD, before);
    run(&mut editor, command, count, Instant::now());
    assert_eq!(state(&editor), after, "{command} x{count} on {before:?}");
    editor
}

fn message(editor: &Editor) -> Option<&str> {
    editor.message()
}

#[test]
fn next_and_prev_go_to_hunk_starts_with_counts_and_no_wrap() {
    let next = "exp_git_diff_next_hunk";
    let prev = "exp_git_diff_prev_hunk";
    case_n(
        N,
        "#[a|]#\nB\nc\nd\nf\ng\nx\n",
        next,
        1,
        "a\n#[B|]#\nc\nd\nf\ng\nx\n",
    );
    case_n(
        N,
        "#[a|]#\nB\nc\nd\nf\ng\nx\n",
        next,
        2,
        "a\nB\nc\nd\n#[f|]#\ng\nx\n",
    );
    case_n(
        N,
        "#[a|]#\nB\nc\nd\nf\ng\nx\n",
        next,
        9,
        "a\nB\nc\nd\nf\ng\n#[x|]#\n",
    );
    case_n(
        N,
        "a\nB\nc\nd\nf\ng\n#[x|]#\n",
        prev,
        1,
        "a\nB\nc\nd\n#[f|]#\ng\nx\n",
    );
    case_n(
        N,
        "a\nB\nc\nd\nf\ng\n#[x|]#\n",
        prev,
        5,
        "a\n#[B|]#\nc\nd\nf\ng\nx\n",
    );
    case_n(
        N,
        "a\nB\nc\nd\nf\ng\nx#[\n|]#",
        prev,
        1,
        "a\nB\nc\nd\nf\ng\n#[x|]#\n",
    );
    let at_end = case_n(
        N,
        "a\nB\nc\nd\nf\ng\n#[x|]#\n",
        next,
        1,
        "a\nB\nc\nd\nf\ng\n#[x|]#\n",
    );
    assert_eq!(message(&at_end), Some("no next change"));
    let at_start = case_n(
        N,
        "#[a|]#\nB\nc\nd\nf\ng\nx\n",
        prev,
        1,
        "#[a|]#\nB\nc\nd\nf\ng\nx\n",
    );
    assert_eq!(message(&at_start), Some("no previous change"));
}

#[test]
fn next_moves_each_selection_and_extends_in_select_mode() {
    let next = "exp_git_diff_next_hunk";
    case_n(
        N,
        "#[a|]#\nB\nc\n#(d|)#\nf\ng\nx\n",
        next,
        1,
        "a\n#[B|]#\nc\nd\n#(f|)#\ng\nx\n",
    );
    case_n(
        N,
        "a\nB\nc\nd\n#[f|]#\ng\n#(x|)#\n",
        next,
        1,
        "a\nB\nc\nd\nf\ng\n#[x|]#\n",
    );
    case_n(
        S,
        "#[a|]#\nB\nc\nd\nf\ng\nx\n",
        next,
        1,
        "#[a\nB|]#\nc\nd\nf\ng\nx\n",
    );
}

#[test]
fn first_and_last_go_to_the_outer_hunks() {
    case_n(
        N,
        "a\nB\nc\n#[d|]#\nf\ng\nx\n",
        "exp_git_diff_first_hunk",
        1,
        "a\n#[B|]#\nc\nd\nf\ng\nx\n",
    );
    case_n(
        N,
        "a\nB\nc\n#[d|]#\nf\ng\nx\n",
        "exp_git_diff_last_hunk",
        1,
        "a\nB\nc\nd\nf\ng\n#[x|]#\n",
    );
    let mut none = hunk_editor(N, "a\n", "a\n", "#[a|]#\n");
    run(&mut none, "exp_git_diff_first_hunk", 1, Instant::now());
    assert_eq!(message(&none), Some("no changes"));
}

#[test]
fn a_hunk_move_is_a_jump() {
    let mut editor = case_n(
        N,
        "#[a|]#\nB\nc\nd\nf\ng\nx\n",
        "exp_git_diff_last_hunk",
        1,
        "a\nB\nc\nd\nf\ng\n#[x|]#\n",
    );
    run(&mut editor, "jump_backward", 1, Instant::now());
    assert_eq!(state(&editor), "#[a|]#\nB\nc\nd\nf\ng\nx\n");
}

#[test]
fn a_deletion_starts_on_the_line_after_or_the_last_line_at_the_end() {
    let mut editor = hunk_editor(N, "a\nb\nc\n", "a\nb\nc\n", "#[a|]#\nb\n");
    run(&mut editor, "exp_git_diff_next_hunk", 1, Instant::now());
    assert_eq!(state(&editor), "a\n#[b|]#\n");
}

#[test]
fn select_takes_the_whole_lines_of_each_hunk_touched() {
    let select = "exp_git_diff_select_hunk";
    case_n(
        N,
        "a\n#[B|]#\nc\nd\nf\ng\nx\n",
        select,
        1,
        "a\n#[B\n|]#c\nd\nf\ng\nx\n",
    );
    case_n(
        N,
        "#[a\nB\nc\nd\nf\ng\nx\n|]#",
        select,
        1,
        "a\n#[B\n|]#c\nd\nf\ng\n#(x\n|)#",
    );
    case_n(
        N,
        "a\nB\nc\n#(d|)#\nf\ng\n#[x|]#\n",
        select,
        1,
        "a\nB\nc\n#(d|)#\nf\ng\n#[x\n|]#",
    );
    let deletion = case_n(
        N,
        "a\nB\nc\nd\n#[f|]#\ng\nx\n",
        select,
        1,
        "a\nB\nc\nd\n#[f|]#\ng\nx\n",
    );
    assert_eq!(message(&deletion), None);
    let nothing = case_n(
        N,
        "a\nB\n#[c|]#\nd\nf\ng\nx\n",
        select,
        1,
        "a\nB\n#[c|]#\nd\nf\ng\nx\n",
    );
    assert_eq!(message(&nothing), Some("no change here"));
    let mut last_line = hunk_editor(N, "a\nb", "a\nb", "a\n#[c|]#");
    run(&mut last_line, select, 1, Instant::now());
    assert_eq!(state(&last_line), "a\n#[c|]#");
}

#[test]
fn revert_restores_unstaged_lines_in_one_undo_step() {
    let revert = "exp_git_diff_revert_hunk";
    let mut one = case_n(
        N,
        "a\n#[B|]#\nc\nd\nf\ng\nx\n",
        revert,
        1,
        "a\n#[b\n|]#c\nd\nf\ng\nx\n",
    );
    assert_eq!(message(&one), Some("reverted 1 change"));
    run(&mut one, "undo", 1, Instant::now());
    assert_eq!(one.focused_document().text().to_string(), TEXT);
    case_n(
        N,
        "a\nB\nc\nd\n#[f|]#\ng\nx\n",
        revert,
        1,
        "a\nB\nc\nd\n#[e\n|]#f\ng\nx\n",
    );
    case_n(
        N,
        "a\nB\nc\nd\nf\ng\n#[x|]#\n",
        revert,
        1,
        "a\nB\nc\nd\nf\ng\n#[|]#",
    );
    let mut all = case_n(
        N,
        "#[a\nB\nc\nd\nf\ng\nx\n|]#",
        revert,
        1,
        "a\n#[b\n|]#c\nd\n#(e\n|)#f\ng\n#(|)#",
    );
    assert_eq!(message(&all), Some("reverted 3 changes"));
    assert_eq!(all.focused_document().text().to_string(), HEAD);
    run(&mut all, "undo", 1, Instant::now());
    assert_eq!(all.focused_document().text().to_string(), TEXT);
    let nothing = case_n(
        N,
        "a\nB\n#[c|]#\nd\nf\ng\nx\n",
        revert,
        1,
        "a\nB\n#[c|]#\nd\nf\ng\nx\n",
    );
    assert_eq!(message(&nothing), Some("no change here"));
}

#[test]
fn revert_takes_head_for_a_staged_hunk_and_the_index_for_unstaged_lines() {
    let revert = "exp_git_diff_revert_hunk";
    let mut staged = hunk_editor(N, "a\nb\nc\n", "a\nB\nc\n", "a\n#[B|]#\nc\n");
    run(&mut staged, revert, 1, Instant::now());
    assert_eq!(state(&staged), "a\n#[b\n|]#c\n");
    let mut partly = hunk_editor(N, "a\nb\nc\n", "a\nB\nc\n", "a\n#[B|]#\nC\n");
    run(&mut partly, revert, 1, Instant::now());
    assert_eq!(state(&partly), "a\nB\n#[c\n|]#");
}

#[test]
fn revert_takes_the_index_for_an_edit_the_diffs_align_differently() {
    let index = "a\na\nb\na\n";
    let mut editor = hunk_editor(N, "a\na\nb\na\nc\n", index, "b\na\nb\n#[b|]#\na\n");
    run(&mut editor, "exp_git_diff_revert_hunk", 1, Instant::now());
    assert_eq!(editor.focused_document().text().to_string(), index);
}

#[test]
fn revert_after_an_edit_uses_the_moved_hunks() {
    let mut editor = hunk_editor(N, "a\nb\nc\n", "a\nb\nc\n", "#[a|]#\nB\nc\n");
    let view = editor.focused();
    let changes = ChangeSet::from_edits(6, vec![Edit::insert(0, "x\n")])
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .set_selection(view, Selection::single(4, 5))
        .unwrap_or_else(|err| panic!("{err}"));
    run(&mut editor, "exp_git_diff_revert_hunk", 1, Instant::now());
    assert_eq!(state(&editor), "x\na\n#[b\n|]#c\n");
}

#[test]
fn without_a_diff_or_with_the_experiment_off_nothing_moves() {
    let mut plain = git_on();
    let doc = plain.open_document(Rope::from_str("a\n"), Some(PathBuf::from(PATH)));
    plain.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    for command in [
        "exp_git_diff_next_hunk",
        "exp_git_diff_select_hunk",
        "exp_git_diff_revert_hunk",
    ] {
        run(&mut plain, command, 1, Instant::now());
        assert_eq!(message(&plain), Some("not a git file"), "{command}");
    }
    let mut off = Editor::with_builtin_commands();
    let doc = off.open_document(Rope::from_str("a\n"), None);
    off.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        off.run("exp_git_diff_next_hunk", Invocation::new(Instant::now())),
        Err(EditorError::ExperimentOff(GIT_DIFF.to_owned()))
    );
}
