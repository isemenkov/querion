use std::num::NonZeroUsize;
use std::ops;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use querion_config::Languages;
use querion_core::{ChangeSet, Edit, HistoryError, Range, Revision, Rope, Selection, Transaction};
use querion_syntax::{Grammar, Span, Tree};

use crate::command::{Command, Context, Handler, Invocation, Scope};
use crate::document::{Document, DocumentId, FileText};
use crate::error::EditorError;
use crate::layout::{Axis, Direction};
use crate::mode::Mode;
use crate::request::{Place, Request};
use crate::rows::{Block, BlockSource, RowMap, Top, ViewRows};
use crate::view::{View, ViewId};

use std::time::Duration;

use querion_syntax::{HIGHLIGHT_LINE_LIMIT, Syntax};

use super::*;

/// `querion_syntax::highlights` over the lines, skipping lines over
/// `HIGHLIGHT_LINE_LIMIT` bytes.
fn highlight_lines(syntax: &Syntax, text: &Rope, lines: ops::Range<usize>) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut run: Option<ops::Range<usize>> = None;
    for line in lines.start..lines.end.min(text.len_lines()) {
        let (start, end) = (text.line_to_byte(line), text.line_to_byte(line + 1));
        if end - start > HIGHLIGHT_LINE_LIMIT {
            if let Some(bytes) = run.take() {
                spans.extend(querion_syntax::highlights(syntax, text, bytes));
            }
            continue;
        }
        run = Some(run.map_or(start..end, |bytes| bytes.start..end));
    }
    if let Some(bytes) = run {
        spans.extend(querion_syntax::highlights(syntax, text, bytes));
    }
    spans
}

const STEP: Duration = Duration::from_millis(10);

fn insert(len: usize, at: usize, text: &str) -> Transaction {
    let changes = ChangeSet::from_edits(len, [Edit::insert(at, text)]);
    Transaction::new(changes.unwrap_or_else(|err| panic!("{err}")))
}

fn two_views(text: &str) -> (Editor, DocumentId, ViewId, ViewId) {
    let mut editor = Editor::new();
    let doc = editor.open_document(Rope::from_str(text), None);
    let a = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    let b = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.focus(a), Ok(()));
    (editor, doc, a, b)
}

fn text(editor: &Editor, doc: DocumentId) -> String {
    editor
        .document(doc)
        .map_or_default(|d| d.text().to_string())
}

fn selection(editor: &Editor, view: ViewId) -> Selection {
    editor
        .view(view)
        .map_or_else(|err| panic!("{err}"), |v| v.selection().clone())
}

fn version(editor: &Editor, doc: DocumentId) -> u64 {
    editor.document(doc).map_or(u64::MAX, Document::version)
}

fn revisions(editor: &Editor, doc: DocumentId) -> usize {
    editor
        .document(doc)
        .map_or(0, |d| d.history().revision_count())
}

fn type_x(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let tx = Transaction::change_by_selection(ctx.text().len_chars(), ctx.selection(), |r| {
        Edit::insert(r.head, "x")
    })?;
    ctx.apply(&tx)
}

fn leave_insert(ctx: &mut Context<'_>) {
    ctx.set_mode(Mode::Normal);
}

fn fail(_: &mut Context<'_>) -> Result<(), EditorError> {
    Err(EditorError::LastView)
}

fn record(ctx: &mut Context<'_>) {
    let count = ctx.count();
    let register = ctx.register().unwrap_or('-');
    let now = ctx.now();
    ctx.request(Request::Open {
        path: PathBuf::from(format!("{count}{register}{now:?}")),
        place: Place::Focused,
    });
}

fn save(ctx: &mut Context<'_>) {
    let request = Request::Save {
        document: ctx.view().document(),
        version: ctx.document().version(),
        revision: ctx.document().history().current(),
        path: PathBuf::from("out.txt"),
        text: ctx.text().clone(),
        force: false,
        rename: false,
    };
    ctx.request(request);
    ctx.request(Request::Quit { force: false });
}

fn editor_with_commands() -> Editor {
    let mut editor = Editor::new();
    for (name, run) in [
        ("type_x", Handler::Fallible(type_x)),
        ("leave_insert", Handler::Plain(leave_insert)),
        ("fail", Handler::Fallible(fail)),
        ("record", Handler::Plain(record)),
        ("save", Handler::Plain(save)),
    ] {
        let command = Command {
            name,
            doc: "Test command.",
            run,
            scope: Scope::Text,
        };
        assert_eq!(editor.register(command), Ok(()));
    }
    editor
}

#[test]
fn starts_with_a_focused_scratch_view() {
    let mut editor = Editor::default();
    assert_eq!(editor.documents().count(), 1);
    assert_eq!(editor.views().count(), 1);
    let doc = editor.focused_document();
    assert_eq!(doc.text().len_chars(), 0);
    assert!(doc.path().is_none());
    assert_eq!(editor.focused_view().selection(), &Selection::point(0));
    assert_eq!(editor.mode(), Mode::Normal);
    assert!(editor.registry().is_empty());
    assert_eq!(editor.take_requests(), Vec::new());
}

#[test]
fn ids_are_not_reused() {
    let mut editor = Editor::new();
    let first = editor.open_document(Rope::new(), None);
    let view = editor
        .open_view(first)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.close_document(first), Ok(()));
    let second = editor.open_document(Rope::new(), None);
    let other = editor
        .open_view(second)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_ne!(first, second);
    assert_ne!(view, other);
    assert!(second > first && other > view);
}

#[test]
fn open_view_focuses_it_with_a_cursor_at_zero() {
    let mut editor = Editor::new();
    let doc = editor.open_document(Rope::from_str("abc"), Some(PathBuf::from("a")));
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.focused(), view);
    assert_eq!(editor.focused_view().document(), doc);
    assert_eq!(selection(&editor, view), Selection::point(0));
    assert!(editor.focused_document().whole_file_features());
}

#[test]
fn closing_the_focused_view_focuses_the_one_taking_its_space() {
    let (mut editor, doc, a, b) = two_views("abc");
    assert_eq!(editor.close_view(a), Ok(()));
    assert_eq!(editor.focused(), ViewId(0));
    assert_eq!(editor.layout().leaves(), [ViewId(0), b]);
    assert!(editor.view(a).is_err());
    assert!(editor.document(doc).is_ok());
}

#[test]
#[allow(clippy::many_single_char_names)]
fn never_focused_neighbors_go_by_overlap_then_topmost() {
    let mut editor = Editor::new();
    let a = editor.focused();
    let split = |editor: &mut Editor, axis| {
        editor
            .split_view(axis)
            .unwrap_or_else(|err| panic!("{err}"))
    };
    let x = split(&mut editor, Axis::Vertical);
    let y = split(&mut editor, Axis::Horizontal);
    let z = split(&mut editor, Axis::Horizontal);
    assert_eq!(editor.focus(a), Ok(()));
    let b = split(&mut editor, Axis::Horizontal);
    assert_eq!(editor.layout().leaves(), [a, b, x, y, z]);
    let forget = |editor: &mut Editor| {
        for id in [x, y, z] {
            if let Some(view) = editor.store.view_mut(id) {
                view.focused_at = 0;
            }
        }
    };
    forget(&mut editor);
    assert_eq!(editor.focus(a), Ok(()));
    editor.focus_direction(Direction::Right);
    assert_eq!(editor.focused(), x);
    forget(&mut editor);
    assert_eq!(editor.focus(b), Ok(()));
    editor.focus_direction(Direction::Right);
    assert_eq!(editor.focused(), z);
    assert_eq!(editor.close_view(y), Ok(()));
    assert_eq!(editor.close_view(b), Ok(()));
    forget(&mut editor);
    assert_eq!(editor.focus(a), Ok(()));
    editor.focus_direction(Direction::Right);
    assert_eq!(editor.focused(), x);
}

#[test]
fn closing_another_view_keeps_focus() {
    let (mut editor, _, a, b) = two_views("abc");
    assert_eq!(editor.close_view(b), Ok(()));
    assert_eq!(editor.focused(), a);
}

#[test]
fn the_last_view_cannot_be_closed() {
    let mut editor = Editor::new();
    let view = editor.focused();
    let doc = editor.focused_view().document();
    assert_eq!(editor.close_view(view), Err(EditorError::LastView));
    assert_eq!(editor.close_document(doc), Err(EditorError::LastView));
    assert_eq!(editor.views().count(), 1);
    assert_eq!(editor.documents().count(), 1);
    assert_eq!(editor.focused(), view);
}

#[test]
fn close_document_removes_its_views() {
    let (mut editor, doc, a, b) = two_views("abc");
    let scratch = ViewId(0);
    assert_eq!(editor.close_document(doc), Ok(()));
    assert!(editor.document(doc).is_err());
    assert!(editor.view(a).is_err() && editor.view(b).is_err());
    assert_eq!(editor.focused(), scratch);
}

#[test]
fn a_document_without_views_stays_open() {
    let mut editor = Editor::new();
    let doc = editor.open_document(Rope::from_str("abc"), None);
    assert_eq!(editor.document(doc).map(Document::version), Ok(0));
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.close_view(view), Ok(()));
    assert!(editor.document(doc).is_ok());
    assert_eq!(editor.documents().count(), 2);
}

#[test]
fn unknown_ids_are_errors() {
    let mut editor = Editor::new();
    let doc = DocumentId(7);
    let view = ViewId(7);
    let now = Instant::now();
    let unknown_doc = Err(EditorError::UnknownDocument(doc));
    let unknown_view = EditorError::UnknownView(view);
    assert_eq!(editor.document(doc).map(|_| ()), unknown_doc);
    assert_eq!(editor.open_view(doc).map(|_| ()), unknown_doc);
    assert_eq!(editor.close_document(doc), unknown_doc);
    assert_eq!(editor.view(view).map(|_| ()), Err(unknown_view.clone()));
    assert_eq!(editor.close_view(view), Err(unknown_view.clone()));
    assert_eq!(editor.focus(view), Err(unknown_view.clone()));
    assert_eq!(
        editor.apply(view, &insert(0, 0, "a"), now),
        Err(unknown_view.clone())
    );
    assert_eq!(editor.undo(view), Err(unknown_view.clone()));
    assert_eq!(editor.redo(view), Err(unknown_view.clone()));
    assert_eq!(
        editor.set_selection(view, Selection::point(0)),
        Err(unknown_view)
    );
}

#[test]
fn apply_maps_other_views() {
    let (mut editor, doc, a, b) = two_views("abcd");
    assert_eq!(editor.set_selection(b, Selection::point(3)), Ok(()));
    assert_eq!(editor.set_selection(a, Selection::point(1)), Ok(()));
    assert_eq!(editor.apply(a, &insert(4, 0, "xy"), Instant::now()), Ok(()));
    assert_eq!(text(&editor, doc), "xyabcd");
    assert_eq!(selection(&editor, a), Selection::point(3));
    assert_eq!(selection(&editor, b), Selection::point(5));
    assert_eq!(version(&editor, doc), 1);
}

#[test]
fn apply_uses_the_transaction_selection() {
    let (mut editor, doc, a, b) = two_views("abcd");
    assert_eq!(editor.set_selection(b, Selection::point(4)), Ok(()));
    let tx = insert(4, 2, "x").with_selection(Selection::single(0, 5));
    assert_eq!(editor.apply(a, &tx, Instant::now()), Ok(()));
    assert_eq!(text(&editor, doc), "abxcd");
    assert_eq!(selection(&editor, a), Selection::single(0, 5));
    assert_eq!(selection(&editor, b), Selection::point(5));
}

#[test]
fn identity_change_keeps_the_version() {
    let (mut editor, doc, a, _) = two_views("abcd");
    let tx = Transaction::new(ChangeSet::identity(4)).with_selection(Selection::point(2));
    assert_eq!(editor.apply(a, &tx, Instant::now()), Ok(()));
    assert_eq!(version(&editor, doc), 0);
    assert_eq!(selection(&editor, a), Selection::point(2));
    assert_eq!(revisions(&editor, doc), 1);
}

#[test]
fn failed_apply_changes_nothing() {
    let (mut editor, doc, a, _) = two_views("abcd");
    let tx = insert(4, 0, "x").with_selection(Selection::point(9));
    assert!(matches!(
        editor.apply(a, &tx, Instant::now()),
        Err(EditorError::History(HistoryError::Change(_)))
    ));
    assert_eq!(text(&editor, doc), "abcd");
    assert_eq!(version(&editor, doc), 0);
    assert_eq!(selection(&editor, a), Selection::point(0));
}

#[test]
fn undo_and_redo_restore_and_map() {
    let (mut editor, doc, a, b) = two_views("abcd");
    let now = Instant::now();
    assert_eq!(editor.set_selection(a, Selection::point(2)), Ok(()));
    assert_eq!(editor.set_selection(b, Selection::point(4)), Ok(()));
    let tx = insert(4, 2, "xyz").with_selection(Selection::point(5));
    assert_eq!(editor.apply(a, &tx, now), Ok(()));
    assert_eq!(selection(&editor, b), Selection::point(7));

    assert_eq!(editor.undo(a), Ok(true));
    assert_eq!(text(&editor, doc), "abcd");
    assert_eq!(selection(&editor, a), Selection::point(2));
    assert_eq!(selection(&editor, b), Selection::point(4));
    assert_eq!(version(&editor, doc), 2);
    assert_eq!(editor.undo(a), Ok(false));
    assert_eq!(version(&editor, doc), 2);

    assert_eq!(editor.redo(a), Ok(true));
    assert_eq!(text(&editor, doc), "abxyzcd");
    assert_eq!(selection(&editor, a), Selection::point(5));
    assert_eq!(selection(&editor, b), Selection::point(7));
    assert_eq!(version(&editor, doc), 3);
    assert_eq!(editor.redo(a), Ok(false));
    assert_eq!(version(&editor, doc), 3);
}

#[test]
fn undo_from_another_view_moves_that_view() {
    let (mut editor, doc, a, b) = two_views("ab");
    let tx = insert(2, 0, "x").with_selection(Selection::point(1));
    assert_eq!(editor.apply(a, &tx, Instant::now()), Ok(()));
    assert_eq!(editor.set_selection(b, Selection::point(3)), Ok(()));
    assert_eq!(editor.undo(b), Ok(true));
    assert_eq!(text(&editor, doc), "ab");
    assert_eq!(selection(&editor, b), Selection::point(0));
    assert_eq!(selection(&editor, a), Selection::point(0));
}

#[test]
fn set_selection_checks_bounds_and_records_nothing() {
    let (mut editor, doc, a, _) = two_views("ab");
    assert_eq!(
        editor.set_selection(a, Selection::point(3)),
        Err(EditorError::SelectionOutOfBounds { len: 2 })
    );
    assert_eq!(selection(&editor, a), Selection::point(0));
    let now = Instant::now();
    let tx = insert(2, 0, "x").with_selection(Selection::point(1));
    assert_eq!(editor.apply(a, &tx, now), Ok(()));
    assert_eq!(editor.set_selection(a, Selection::point(3)), Ok(()));
    assert_eq!(revisions(&editor, doc), 2);
    assert_eq!(editor.apply(a, &insert(3, 3, "y"), now + STEP), Ok(()));
    assert_eq!(revisions(&editor, doc), 3);
}

#[test]
fn mode_change_seals() {
    let (mut editor, doc, a, _) = two_views("");
    let now = Instant::now();
    let tx = insert(0, 0, "x").with_selection(Selection::point(1));
    assert_eq!(editor.apply(a, &tx, now), Ok(()));
    editor.set_mode(Mode::Insert);
    assert_eq!(editor.mode(), Mode::Insert);
    assert_eq!(editor.apply(a, &insert(1, 1, "y"), now + STEP), Ok(()));
    assert_eq!(revisions(&editor, doc), 3);
}

#[test]
fn same_mode_does_not_seal() {
    let (mut editor, doc, a, _) = two_views("");
    let now = Instant::now();
    let tx = insert(0, 0, "x").with_selection(Selection::point(1));
    assert_eq!(editor.apply(a, &tx, now), Ok(()));
    editor.set_mode(Mode::Normal);
    assert_eq!(editor.apply(a, &insert(1, 1, "y"), now + STEP), Ok(()));
    assert_eq!(revisions(&editor, doc), 2);
}

#[test]
fn focus_change_seals_the_document_losing_focus() {
    let (mut editor, doc, a, b) = two_views("");
    let now = Instant::now();
    let tx = insert(0, 0, "x").with_selection(Selection::point(1));
    assert_eq!(editor.apply(a, &tx, now), Ok(()));
    assert_eq!(editor.focus(a), Ok(()));
    assert_eq!(editor.apply(a, &insert(1, 1, "y"), now + STEP), Ok(()));
    assert_eq!(revisions(&editor, doc), 2);
    assert_eq!(editor.focus(b), Ok(()));
    assert_eq!(editor.focus(a), Ok(()));
    assert_eq!(editor.apply(a, &insert(2, 2, "z"), now + STEP * 2), Ok(()));
    assert_eq!(revisions(&editor, doc), 3);
}

#[test]
fn closing_the_focused_view_seals() {
    let (mut editor, doc, a, b) = two_views("");
    let now = Instant::now();
    let tx = insert(0, 0, "x").with_selection(Selection::point(1));
    assert_eq!(editor.apply(a, &tx, now), Ok(()));
    assert_eq!(editor.close_view(a), Ok(()));
    assert_eq!(editor.set_selection(b, Selection::point(1)), Ok(()));
    assert_eq!(editor.apply(b, &insert(1, 1, "y"), now + STEP), Ok(()));
    assert_eq!(revisions(&editor, doc), 3);
}

#[test]
fn unknown_command_is_an_error() {
    let mut editor = Editor::new();
    assert_eq!(
        editor.run("nope", Invocation::new(Instant::now())),
        Err(EditorError::UnknownCommand("nope".into()))
    );
}

#[test]
fn normal_mode_commands_are_sealed_after() {
    let mut editor = editor_with_commands();
    let doc = editor.focused_view().document();
    let now = Instant::now();
    assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
    assert_eq!(editor.run("type_x", Invocation::new(now + STEP)), Ok(()));
    assert_eq!(text(&editor, doc), "xx");
    assert_eq!(revisions(&editor, doc), 3);
}

#[test]
fn insert_mode_commands_merge() {
    let mut editor = editor_with_commands();
    let doc = editor.focused_view().document();
    let now = Instant::now();
    editor.set_mode(Mode::Insert);
    assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
    assert_eq!(editor.run("type_x", Invocation::new(now + STEP)), Ok(()));
    assert_eq!(revisions(&editor, doc), 2);
    assert_eq!(editor.run("leave_insert", Invocation::new(now)), Ok(()));
    assert_eq!(editor.mode(), Mode::Normal);
    editor.set_mode(Mode::Insert);
    assert_eq!(
        editor.run("type_x", Invocation::new(now + STEP * 2)),
        Ok(())
    );
    assert_eq!(text(&editor, doc), "xxx");
    assert_eq!(revisions(&editor, doc), 3);
}

#[test]
fn leaving_insert_mode_seals() {
    let mut editor = editor_with_commands();
    let doc = editor.focused_view().document();
    let now = Instant::now();
    editor.window.mode = Mode::Insert;
    assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
    assert_eq!(editor.run("leave_insert", Invocation::new(now)), Ok(()));
    editor.window.mode = Mode::Insert;
    assert_eq!(editor.run("type_x", Invocation::new(now + STEP)), Ok(()));
    assert_eq!(revisions(&editor, doc), 3);
}

#[test]
fn a_failing_command_is_sealed_and_returns_its_error() {
    let mut editor = editor_with_commands();
    let doc = editor.focused_view().document();
    let now = Instant::now();
    editor.window.mode = Mode::Insert;
    assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
    editor.window.mode = Mode::Normal;
    assert_eq!(
        editor.run("fail", Invocation::new(now)),
        Err(EditorError::LastView)
    );
    let view = editor.focused();
    assert_eq!(editor.set_selection(view, Selection::point(1)), Ok(()));
    assert_eq!(editor.apply(view, &insert(1, 1, "y"), now + STEP), Ok(()));
    assert_eq!(revisions(&editor, doc), 3);
}

#[test]
fn context_carries_the_invocation() {
    let mut editor = editor_with_commands();
    let then = Instant::now() + Duration::from_secs(5);
    assert_eq!(editor.run("record", Invocation::new(then)), Ok(()));
    let invocation = Invocation {
        count: NonZeroUsize::new(3),
        register: Some('a'),
        char: None,
        second_char: None,
        now: then,
    };
    assert_eq!(editor.run("record", invocation), Ok(()));
    let paths: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::Open { path, .. } => path.to_str().map(str::to_owned),
            _ => None,
        })
        .collect();
    assert_eq!(paths, [format!("1-{then:?}"), format!("3a{then:?}")]);
}

#[test]
fn context_reads_the_focused_view() {
    fn check(ctx: &mut Context<'_>) -> Result<(), EditorError> {
        assert_eq!(ctx.view_id(), ctx.editor().focused());
        assert_eq!(ctx.mode(), Mode::Normal);
        assert_eq!(ctx.count_given(), None);
        assert_eq!(ctx.text(), "ab");
        assert_eq!(ctx.selection(), &Selection::point(0));
        ctx.set_selection(Selection::single(0, 2))?;
        assert!(ctx.set_selection(Selection::point(5)).is_err());
        assert!(!ctx.undo()?);
        assert!(!ctx.redo()?);
        Ok(())
    }
    let mut editor = Editor::new();
    let doc = editor.open_document(Rope::from_str("ab"), None);
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    let command = Command {
        name: "check",
        doc: "Checks the context.",
        run: Handler::Fallible(check),
        scope: Scope::Text,
    };
    assert_eq!(editor.register(command), Ok(()));
    assert_eq!(editor.run("check", Invocation::new(Instant::now())), Ok(()));
    assert_eq!(selection(&editor, view), Selection::single(0, 2));
}

#[test]
fn context_undo_and_redo_act_on_the_focused_view() {
    fn undo(ctx: &mut Context<'_>) -> Result<(), EditorError> {
        assert!(ctx.undo()?);
        Ok(())
    }
    fn redo(ctx: &mut Context<'_>) -> Result<(), EditorError> {
        assert!(ctx.redo()?);
        Ok(())
    }
    let mut editor = editor_with_commands();
    for (name, run) in [
        ("undo", Handler::Fallible(undo)),
        ("redo", Handler::Fallible(redo)),
    ] {
        let command = Command {
            name,
            doc: "Test command.",
            run,
            scope: Scope::Text,
        };
        assert_eq!(editor.register(command), Ok(()));
    }
    let doc = editor.focused_view().document();
    let now = Instant::now();
    assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
    assert_eq!(editor.run("undo", Invocation::new(now)), Ok(()));
    assert_eq!(text(&editor, doc), "");
    assert_eq!(editor.run("redo", Invocation::new(now)), Ok(()));
    assert_eq!(text(&editor, doc), "x");
}

#[test]
fn requests_are_taken_in_order() {
    let mut editor = editor_with_commands();
    let doc = editor.focused_view().document();
    let now = Instant::now();
    assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
    assert_eq!(editor.run("save", Invocation::new(now)), Ok(()));
    let requests = editor.take_requests();
    assert_eq!(
        requests,
        [
            Request::Save {
                document: doc,
                version: 1,
                revision: Revision::new(1),
                path: PathBuf::from("out.txt"),
                text: Rope::from_str("x"),
                force: false,
                rename: false,
            },
            Request::Quit { force: false },
        ]
    );
    assert_eq!(editor.take_requests(), Vec::new());
}

#[test]
fn multi_range_edit_maps_other_views() {
    let (mut editor, doc, a, b) = two_views("abcd");
    let sel = Selection::new(vec![Range::point(1), Range::point(3)], 0)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.set_selection(a, sel), Ok(()));
    assert_eq!(editor.set_selection(b, Selection::single(2, 4)), Ok(()));
    let tx =
        Transaction::change_by_selection(4, &selection(&editor, a), |r| Edit::insert(r.head, "é"))
            .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.apply(a, &tx, Instant::now()), Ok(()));
    assert_eq!(text(&editor, doc), "aébcéd");
    assert_eq!(selection(&editor, b), Selection::single(3, 6));
}

fn lines(n: usize) -> Rope {
    let mut text = "x\n".repeat(n - 1);
    text.push('x');
    Rope::from_str(&text)
}

fn top_for(n: usize, line: usize, top: usize, height: usize) -> usize {
    let at = Scroll {
        top: Top::line(top),
        height,
        block: true,
    };
    scrolled_with(n, line, &RowMap::default(), at).line
}

fn scrolled_with(n: usize, line: usize, rows: &RowMap, at: Scroll) -> Top {
    let rope = lines(n);
    let text = rope.slice(..);
    let pos = text.line_to_char(line);
    let layout = ViewRows::new(rows, text, None);
    scrolled_top(text, &Selection::single(pos, pos + 1), &layout, at)
}

fn block_rows(blocks: &[(usize, usize)]) -> RowMap {
    let blocks = blocks
        .iter()
        .map(|&(line, n)| Block {
            line,
            rows: vec![crate::rows::VirtualRow::default(); n],
        })
        .collect();
    RowMap::default().with(BlockSource::Test, blocks, 1)
}

fn row_for(rows: &RowMap, line: usize, top: usize, height: usize, block: bool) -> usize {
    let at = Scroll {
        top: rows.top_at(top, 100),
        height,
        block,
    };
    rows.top_row(scrolled_with(100, line, rows, at), 100)
}

#[test]
fn blocks_count_as_rows_of_the_scroll_off() {
    let rows = block_rows(&[(10, 4)]);
    assert_eq!(rows.row_of(10, 100), 14);
    assert_eq!(row_for(&rows, 9, 0, 20, true), 0);
    assert_eq!(row_for(&rows, 30, 0, 20, true), 18);
    assert_eq!(row_for(&rows, 11, 14, 20, false), 12);
    assert_eq!(row_for(&rows, 11, 30, 20, true), 12);
}

#[test]
fn the_block_above_the_cursor_line_shows_with_it() {
    let rows = block_rows(&[(10, 4)]);
    assert_eq!(row_for(&rows, 10, 20, 20, true), 10);
    assert_eq!(row_for(&rows, 10, 20, 20, false), 11);
    assert_eq!(row_for(&rows, 10, 0, 20, true), 0);
    let tall = block_rows(&[(10, 30)]);
    assert_eq!(row_for(&tall, 10, 50, 20, true), 37);
    assert_eq!(row_for(&tall, 10, 0, 20, true), 24);
}

#[test]
fn a_top_inside_a_block_keeps_its_place() {
    let rows = block_rows(&[(10, 4)]);
    let at = Scroll {
        top: Top { line: 10, skip: 2 },
        height: 20,
        block: true,
    };
    assert_eq!(scrolled_with(100, 15, &rows, at), Top { line: 10, skip: 2 });
}

#[test]
fn cursor_inside_keeps_the_top() {
    assert_eq!(top_for(100, 10, 5, 20), 5);
    assert_eq!(top_for(100, 8, 5, 20), 5);
    assert_eq!(top_for(100, 21, 5, 20), 5);
}

#[test]
fn cursor_below_scrolls_down_with_scroll_off() {
    assert_eq!(top_for(100, 22, 5, 20), 6);
    assert_eq!(top_for(100, 50, 5, 20), 34);
}

#[test]
fn cursor_above_scrolls_up_with_scroll_off() {
    assert_eq!(top_for(100, 7, 5, 20), 4);
    assert_eq!(top_for(100, 0, 5, 20), 0);
    assert_eq!(top_for(100, 2, 50, 20), 0);
}

#[test]
fn last_line_needs_no_scroll_off_below() {
    assert_eq!(top_for(100, 99, 0, 20), 80);
    assert_eq!(top_for(100, 98, 0, 20), 80);
    assert_eq!(top_for(100, 96, 0, 20), 80);
    assert_eq!(top_for(100, 95, 0, 20), 79);
}

#[test]
fn short_views_shrink_the_scroll_off() {
    assert_eq!(top_for(100, 10, 0, 1), 10);
    assert_eq!(top_for(100, 10, 20, 1), 10);
    assert_eq!(top_for(100, 10, 0, 2), 9);
    assert_eq!(top_for(100, 10, 9, 2), 9);
    assert_eq!(top_for(100, 10, 0, 3), 9);
    assert_eq!(top_for(100, 10, 0, 7), 7);
    assert_eq!(top_for(100, 10, 10, 7), 7);
    assert_eq!(top_for(100, 10, 0, 4), 8);
}

#[test]
fn zero_height_only_clamps_the_top() {
    assert_eq!(top_for(100, 50, 3, 0), 3);
    assert_eq!(top_for(10, 0, 30, 0), 9);
}

#[test]
fn set_view_size_scrolls_and_rejects_unknown_views() {
    let mut editor = Editor::new();
    let doc = editor.open_document(lines(100), None);
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.focused_view().height(), 0);
    let at = editor.focused_document().text().line_to_char(50);
    assert_eq!(editor.set_selection(view, Selection::point(at)), Ok(()));
    assert_eq!(editor.focused_view().top(), 0);
    assert_eq!(editor.set_view_size(view, 20, 0), Ok(()));
    assert_eq!(editor.focused_view().height(), 20);
    assert_eq!(editor.focused_view().top(), 34);
    assert_eq!(
        editor.set_view_size(ViewId(9), 5, 0),
        Err(EditorError::UnknownView(ViewId(9)))
    );
}

#[test]
fn edits_scroll_their_view_and_clamp_the_others() {
    let (mut editor, doc, a, b) = two_views(&lines(100).to_string());
    for view in [a, b] {
        assert_eq!(editor.set_view_size(view, 10, 0), Ok(()));
    }
    let end = editor.focused_document().text().len_chars();
    assert_eq!(editor.set_selection(b, Selection::point(end)), Ok(()));
    assert_eq!(editor.view(b).map(View::top), Ok(90));
    let start = editor.document(doc).map_or(0, |d| d.text().line_to_char(5));
    let changes = ChangeSet::from_edits(end, [Edit::delete(start, end)]);
    let tx = Transaction::new(changes.unwrap_or_else(|err| panic!("{err}")))
        .with_selection(Selection::point(start));
    assert_eq!(editor.apply(a, &tx, Instant::now()), Ok(()));
    assert_eq!(editor.view(a).map(View::top), Ok(0));
    assert_eq!(editor.view(b).map(View::top), Ok(5));
}

#[test]
fn a_fresh_document_is_current_at_version_zero() {
    let mut editor = Editor::new();
    let doc = editor.open_document(Rope::from_str("abc"), None);
    assert!(editor.is_current(doc, 0));
    assert!(!editor.is_current(doc, 1));
}

#[test]
fn an_edit_makes_the_old_version_stale() {
    let (mut editor, doc, a, _) = two_views("abc");
    assert_eq!(editor.apply(a, &insert(3, 0, "x"), Instant::now()), Ok(()));
    let new = version(&editor, doc);
    assert_ne!(new, 0);
    assert!(!editor.is_current(doc, 0));
    assert!(editor.is_current(doc, new));
}

#[test]
fn undo_moves_the_version_on() {
    let (mut editor, doc, a, _) = two_views("abc");
    assert_eq!(editor.apply(a, &insert(3, 0, "x"), Instant::now()), Ok(()));
    let edited = version(&editor, doc);
    assert_eq!(editor.undo(a), Ok(true));
    let undone = version(&editor, doc);
    assert!(!editor.is_current(doc, edited));
    assert!(editor.is_current(doc, undone));
}

#[test]
fn a_closed_document_is_never_current() {
    let (mut editor, doc, _, _) = two_views("abc");
    assert_eq!(editor.close_document(doc), Ok(()));
    assert!(!editor.is_current(doc, 0));
}

#[test]
fn undo_scrolls_back_to_the_change() {
    let (mut editor, doc, a, _) = two_views(&lines(100).to_string());
    assert_eq!(editor.set_view_size(a, 10, 0), Ok(()));
    let len = editor.document(doc).map_or(0, |d| d.text().len_chars());
    assert_eq!(editor.set_selection(a, Selection::point(len)), Ok(()));
    assert_eq!(
        editor.apply(a, &insert(len, len, "y"), Instant::now()),
        Ok(())
    );
    assert_eq!(editor.set_selection(a, Selection::point(0)), Ok(()));
    assert_eq!(editor.view(a).map(View::top), Ok(0));
    assert_eq!(editor.undo(a), Ok(true));
    assert_eq!(editor.view(a).map(View::top), Ok(90));
}

fn parses(editor: &mut Editor) -> Vec<(DocumentId, u64, Grammar, Rope, Option<Tree>)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Parse {
                document,
                version,
                grammar,
                text,
                old,
            } => Some((document, version, grammar, text, old)),
            _ => None,
        })
        .collect()
}

/// Runs the one parse asked for and gives the editor the answer.
fn parse_now(editor: &mut Editor) -> bool {
    let asked = parses(editor);
    let [(document, version, grammar, text, old)] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    let tree = querion_syntax::parse(*grammar, text, old.as_ref());
    let tree = tree.unwrap_or_else(|| panic!("no tree"));
    let changed = old
        .as_ref()
        .map(|old| querion_syntax::changed_bytes(old, &tree));
    editor
        .parse_result(*document, *version, tree, changed)
        .is_ok()
}

fn grammar(editor: &Editor, doc: DocumentId) -> Option<Grammar> {
    editor
        .document(doc)
        .ok()
        .and_then(Document::syntax)
        .map(Syntax::grammar)
}

fn needs_parse(editor: &Editor, doc: DocumentId) -> bool {
    editor
        .document(doc)
        .ok()
        .and_then(Document::syntax)
        .is_some_and(Syntax::needs_parse)
}

fn sql_view(text: &str) -> (Editor, DocumentId, ViewId) {
    let mut editor = Editor::new();
    let doc = editor.open_document(Rope::from_str(text), Some(PathBuf::from("/a/main.sql")));
    let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
    (editor, doc, view)
}

#[test]
fn documents_take_a_grammar_from_their_path() {
    let mut editor = Editor::new();
    let sql = editor.open_document(Rope::new(), Some(PathBuf::from("a.sql")));
    let text = editor.open_document(Rope::new(), Some(PathBuf::from("a.txt")));
    let scratch = editor.open_document(Rope::new(), None);
    assert_eq!(grammar(&editor, sql), Some(Grammar::Sql));
    assert_eq!(grammar(&editor, text), None);
    assert_eq!(grammar(&editor, scratch), None);
    let file = editor.open_file(
        PathBuf::from("/x/Cargo.lock"),
        FileText::new(Rope::new()),
        Place::Focused,
    );
    assert_eq!(grammar(&editor, file), Some(Grammar::Toml));
    assert_eq!(editor.set_path(text, PathBuf::from("b.json")), Ok(()));
    assert_eq!(grammar(&editor, text), Some(Grammar::Json));
    editor.set_languages(Languages::default());
    assert_eq!(grammar(&editor, sql), None);
    editor.set_languages(Languages::builtin());
    assert_eq!(grammar(&editor, sql), Some(Grammar::Sql));
}

#[test]
fn every_builtin_language_has_a_compiled_in_grammar() {
    let mut grammars: Vec<Option<Grammar>> = Languages::builtin()
        .iter()
        .map(|language| Grammar::from_name(&language.grammar))
        .collect();
    grammars.sort_unstable();
    grammars.dedup();
    let files: Vec<Option<Grammar>> = querion_syntax::GRAMMARS.into_iter().map(Some).collect();
    assert_eq!(grammars, files);
}

#[test]
fn one_parse_per_version_and_stale_answers_are_dropped() {
    let (mut editor, doc, view) = sql_view("select a;\n");
    let asked = parses(&mut editor);
    assert_eq!(asked.len(), 1);
    assert_eq!((asked[0].0, asked[0].1, asked[0].2), (doc, 0, Grammar::Sql));
    assert!(asked[0].4.is_none());
    assert_eq!(parses(&mut editor).len(), 0);
    let tree = querion_syntax::parse(Grammar::Sql, &asked[0].3, None);
    let tree = tree.unwrap_or_else(|| panic!("no tree"));
    assert_eq!(
        editor.apply(view, &insert(10, 0, "x"), Instant::now()),
        Ok(())
    );
    assert!(editor.parse_result(doc, 0, tree, None).is_err());
    assert!(needs_parse(&editor, doc));
    assert!(parse_now(&mut editor));
    assert!(!needs_parse(&editor, doc));
    assert_eq!(parses(&mut editor).len(), 0);
}

#[test]
fn edits_move_the_tree_and_the_next_parse_reuses_it() {
    let (mut editor, doc, view) = sql_view("select a;\n");
    assert!(parse_now(&mut editor));
    let parsed = editor
        .document(doc)
        .ok()
        .and_then(Document::syntax)
        .and_then(|syntax| syntax.tree().cloned());
    assert_eq!(
        editor.apply(view, &insert(10, 9, "\nselect b;"), Instant::now()),
        Ok(())
    );
    let asked = parses(&mut editor);
    let [(_, 1, _, text, Some(old))] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert_ne!(Some(old), parsed.as_ref());
    let reused = querion_syntax::parse(Grammar::Sql, text, Some(old)).map(|tree| tree.to_sexp());
    let fresh = querion_syntax::parse(Grammar::Sql, text, None).map(|tree| tree.to_sexp());
    assert_eq!(reused, fresh);
}

#[test]
fn undo_and_redo_edit_the_tree() {
    let (mut editor, doc, view) = sql_view("select a;\n");
    assert!(parse_now(&mut editor));
    assert_eq!(
        editor.apply(view, &insert(10, 7, "bc"), Instant::now()),
        Ok(())
    );
    assert!(parse_now(&mut editor));
    assert_eq!(editor.undo(view), Ok(true));
    assert!(needs_parse(&editor, doc));
    assert!(parse_now(&mut editor));
    assert_eq!(editor.redo(view), Ok(true));
    assert!(needs_parse(&editor, doc));
    assert!(parse_now(&mut editor));
    let names: Vec<&str> = editor
        .highlights(view, 0..1)
        .iter()
        .map(|span| span.highlight.name())
        .collect();
    assert_eq!(names, ["keyword", "property", "punctuation.delimiter"]);
    assert_eq!(text(&editor, doc), "select bca;\n");
}

#[test]
fn highlights_are_kept_until_text_tree_or_lines_change() {
    let (mut editor, _, view) = sql_view("select a;\nselect b;\n");
    let unparsed = editor.highlights(view, 0..2);
    assert_eq!(unparsed.len(), 0);
    assert!(parse_now(&mut editor));
    let first = editor.highlights(view, 0..2);
    assert_ne!(first.len(), 0);
    assert!(Arc::ptr_eq(&first, &editor.highlights(view, 0..2)));
    let one_line = editor.highlights(view, 0..1);
    assert!(!Arc::ptr_eq(&first, &one_line));
    assert!(one_line.len() < first.len());
    assert_eq!(
        editor.apply(view, &insert(20, 0, "x"), Instant::now()),
        Ok(())
    );
    let edited = editor.highlights(view, 0..1);
    assert!(!Arc::ptr_eq(&one_line, &edited));
    assert_eq!(edited[0].bytes, 1..7);
    assert!(parse_now(&mut editor));
    let reparsed = editor.highlights(view, 0..1);
    assert!(!Arc::ptr_eq(&edited, &reparsed));
    assert_eq!(reparsed[0].highlight.name(), "punctuation.delimiter");
}

#[test]
fn each_view_keeps_its_own_highlights_until_it_closes() {
    let (mut editor, _, first) = sql_view("select a;\nselect b;\nselect c;\n");
    assert!(parse_now(&mut editor));
    let second = editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    let top = editor.highlights(first, 0..1);
    let below = editor.highlights(second, 1..3);
    assert!(Arc::ptr_eq(&top, &editor.highlights(first, 0..1)));
    assert!(Arc::ptr_eq(&below, &editor.highlights(second, 1..3)));
    assert_eq!(editor.close_view(second), Ok(()));
    assert!(editor.render.highlighted_views().contains(&second));
    let again = editor.highlights(first, 0..2);
    assert!(!Arc::ptr_eq(&top, &again));
    assert_eq!(editor.render.highlighted_views(), [first]);
}

fn edit(editor: &Editor, doc: DocumentId, edit: Edit) -> Transaction {
    let len = editor.document(doc).map_or(0, |doc| doc.text().len_chars());
    let changes = ChangeSet::from_edits(len, [edit]);
    Transaction::new(changes.unwrap_or_else(|err| panic!("{err}")))
}

fn line_start(editor: &Editor, doc: DocumentId, line: usize) -> usize {
    editor
        .document(doc)
        .map_or(0, |doc| doc.text().line_to_char(line))
}

fn queried(editor: &Editor, doc: DocumentId) -> usize {
    editor.store[doc].line_spans.borrow().queried
}

fn cached(editor: &Editor, doc: DocumentId) -> Vec<usize> {
    editor.store[doc].line_spans.borrow().cached()
}

type Step = (&'static str, Box<dyn Fn(&Editor) -> Edit>);

fn numbered_selects(count: usize) -> String {
    (0..count)
        .map(|n| format!("select a{n};\n"))
        .collect::<Vec<_>>()
        .concat()
}

fn assert_fresh(editor: &Editor, doc: DocumentId, view: ViewId, step: &str) {
    let document = &editor.store[doc];
    let Some(syntax) = document.syntax() else {
        panic!("no syntax");
    };
    let expected = highlight_lines(syntax, document.text(), 0..40);
    assert_eq!(&*editor.highlights(view, 0..40), &expected[..], "{step}");
}

#[test]
fn kept_line_highlights_match_a_fresh_query_through_edits_and_parses() {
    let source =
        "-- Doc.\nselect a,\n    'x\ny',\n    /* c */ 1\nfrom t;\n\ncreate table s (x int);\n";
    let (mut editor, doc, view) = sql_view(source);
    assert!(parse_now(&mut editor));
    assert_fresh(&editor, doc, view, "parsed");
    let steps: Vec<Step> = vec![
        (
            "typed char",
            Box::new(move |e| Edit::insert(line_start(e, doc, 1) + 4, "b")),
        ),
        (
            "new line",
            Box::new(move |e| Edit::insert(line_start(e, doc, 2), "\n")),
        ),
        (
            "joined lines",
            Box::new(move |e| Edit::delete(line_start(e, doc, 3) - 1, line_start(e, doc, 3))),
        ),
        (
            "multi-line delete",
            Box::new(move |e| Edit::delete(line_start(e, doc, 4) + 2, line_start(e, doc, 7) + 3)),
        ),
        (
            "opened comment",
            Box::new(move |e| Edit::insert(line_start(e, doc, 1), "/*")),
        ),
        (
            "opened string",
            Box::new(move |e| Edit::insert(line_start(e, doc, 0), "'")),
        ),
    ];
    for (step, make) in &steps {
        let tx = edit(&editor, doc, make(&editor));
        assert_eq!(editor.apply(view, &tx, Instant::now()), Ok(()), "{step}");
        assert_fresh(&editor, doc, view, step);
        assert!(parse_now(&mut editor), "{step}");
        assert_fresh(&editor, doc, view, &format!("{step}, parsed"));
    }
    while editor.undo(view) == Ok(true) {
        assert_fresh(&editor, doc, view, "undo");
        assert!(parse_now(&mut editor));
        assert_fresh(&editor, doc, view, "undo, parsed");
    }
    assert_eq!(text(&editor, doc), source);
    while editor.redo(view) == Ok(true) {
        assert_fresh(&editor, doc, view, "redo");
    }
    assert!(parse_now(&mut editor));
    assert_fresh(&editor, doc, view, "redo, parsed");
}

#[test]
fn a_typed_char_queries_its_line_only() {
    let source = numbered_selects(50);
    let (mut editor, doc, view) = sql_view(&source);
    assert!(parse_now(&mut editor));
    let _ = editor.highlights(view, 0..50);
    let before = queried(&editor, doc);
    let tx = edit(
        &editor,
        doc,
        Edit::insert(line_start(&editor, doc, 10) + 7, "x"),
    );
    assert_eq!(editor.apply(view, &tx, Instant::now()), Ok(()));
    let _ = editor.highlights(view, 0..50);
    assert_eq!(queried(&editor, doc), before + 1);
    assert!(parse_now(&mut editor));
    assert_fresh(&editor, doc, view, "parsed");
    assert!(queried(&editor, doc) <= before + 2);
}

#[test]
fn split_views_far_apart_keep_their_lines() {
    let source = numbered_selects(300);
    let (mut editor, doc, first) = sql_view(&source);
    assert!(parse_now(&mut editor));
    let second = editor
        .split_view(Axis::Vertical)
        .unwrap_or_else(|err| panic!("{err}"));
    let _ = editor.highlights(first, 0..20);
    let _ = editor.highlights(second, 250..270);
    let before = queried(&editor, doc);
    assert_eq!(before, 40);
    let tx = edit(
        &editor,
        doc,
        Edit::insert(line_start(&editor, doc, 5) + 7, "x"),
    );
    assert_eq!(editor.apply(first, &tx, Instant::now()), Ok(()));
    let _ = editor.highlights(first, 0..20);
    let _ = editor.highlights(second, 250..270);
    assert_eq!(queried(&editor, doc), before + 1);
    let _ = editor.highlights(first, 100..120);
    let kept = cached(&editor, doc);
    assert!(
        kept.iter()
            .all(|line| (80..140).contains(line) || (230..290).contains(line)),
        "{kept:?}"
    );
    assert!(kept.contains(&250) && kept.contains(&100));
}

#[test]
fn a_grammar_change_starts_the_highlights_over() {
    let (mut editor, doc, view) = sql_view("a = 1\n");
    assert!(parse_now(&mut editor));
    let _ = editor.highlights(view, 0..2);
    assert_ne!(cached(&editor, doc), Vec::<usize>::new());
    assert_eq!(editor.set_path(doc, PathBuf::from("/a/x.toml")), Ok(()));
    assert_eq!(cached(&editor, doc), Vec::<usize>::new());
}

#[test]
fn writing_to_a_new_path_switches_the_grammar() {
    let (mut editor, doc, _) = sql_view("a = 1\n");
    assert!(parse_now(&mut editor));
    assert_eq!(editor.set_path(doc, PathBuf::from("/a/x.toml")), Ok(()));
    assert_eq!(grammar(&editor, doc), Some(Grammar::Toml));
    let asked = parses(&mut editor);
    let [(_, 0, Grammar::Toml, _, None)] = asked.as_slice() else {
        panic!("{asked:?}");
    };
}

#[test]
fn highlights_skip_long_lines_and_lines_past_the_end() {
    let long = format!("-- {}\n", "x".repeat(HIGHLIGHT_LINE_LIMIT));
    let (mut editor, _, view) = sql_view(&format!("select a;\n{long}-- c\n"));
    assert_eq!(editor.highlights(view, 0..3).len(), 0);
    assert!(parse_now(&mut editor));
    let spans: Vec<(usize, &str)> = editor
        .highlights(view, 0..9)
        .iter()
        .map(|span| (span.bytes.start, span.highlight.name()))
        .collect();
    let third = 10 + long.len();
    assert_eq!(
        spans,
        [
            (0, "keyword"),
            (7, "property"),
            (8, "punctuation.delimiter"),
            (third, "comment"),
        ]
    );
    assert_eq!(editor.highlights(ViewId(99), 0..3).len(), 0);
}
