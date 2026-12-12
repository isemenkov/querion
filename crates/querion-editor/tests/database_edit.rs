use std::path::{Path, PathBuf};
use std::time::Instant;

use proptest::prelude::*;
use querion_config::{Key, KeyCode, Modifiers, keymap};
use querion_db_protocol::{
    Apply, Cell, Change, Class, Column, Datum, Error, FromHelper, Origin, ReadBack, RunId,
    SessionId, Set, Transaction, Value,
};
use querion_editor::database_grid::RowState;
use querion_editor::{
    DocumentId, DropThen, Editor, Invocation, KeyPress, Keymap, PromptKind, Request,
};

const RUN: RunId = RunId(1);
const SESSION: SessionId = SessionId(1);

fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let user = keymap::parse("", Path::new("keymap.toml")).unwrap_or_else(|err| panic!("{err:?}"));
    let keymap = Keymap::resolve(&keymap::defaults(), &user, editor.registry())
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_keymap(keymap);
    editor.set_working_dir(PathBuf::from("/w"));
    editor.take_requests();
    editor
}

fn run(editor: &mut Editor, name: &str) {
    editor
        .run(name, Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{name}: {err}"));
}

fn key(editor: &mut Editor, text: &str) {
    for part in text.split(' ') {
        let key = Key::parse(part).unwrap_or_else(|err| panic!("{err}"));
        editor
            .key(&KeyPress::new(key), Instant::now())
            .unwrap_or_else(|err| panic!("{text}: {err}"));
    }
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

fn text(value: &str) -> Cell {
    Cell::text(value.as_bytes())
}

fn origin(table: &str, column: &str, key: bool, key_size: u16) -> Origin {
    Origin {
        schema: "main".to_owned(),
        table: table.to_owned(),
        column: column.to_owned(),
        key,
        key_size,
    }
}

fn people_columns() -> Vec<Column> {
    vec![
        Column::new(
            "id",
            "INTEGER",
            Class::Number,
            Some(origin("t", "id", true, 1)),
        ),
        Column::new(
            "name",
            "TEXT",
            Class::Text,
            Some(origin("t", "name", false, 1)),
        ),
        Column::new(
            "note",
            "TEXT",
            Class::Text,
            Some(origin("t", "note", false, 1)),
        ),
    ]
}

/// A result of `columns` and `rows` of a SQLite file, its session open.
fn shown(columns: Vec<Column>, rows: Vec<Vec<Cell>>) -> (Editor, DocumentId) {
    let mut editor = editor();
    run(&mut editor, "database_open");
    type_text(&mut editor, "shop.db");
    key(&mut editor, "ret");
    editor.database_message(FromHelper::Opened {
        session: SESSION,
        server: "SQLite 3".to_owned(),
    });
    run(&mut editor, "database_statement");
    type_text(&mut editor, "select * from t");
    key(&mut editor, "ret");
    editor.take_requests();
    editor.database_message(FromHelper::Columns { run: RUN, columns });
    editor.database_message(FromHelper::Rows {
        run: RUN,
        rows,
        more: false,
    });
    editor.database_message(FromHelper::Done {
        run: RUN,
        affected: None,
        elapsed_us: 1,
    });
    let document = editor.focused_view().document();
    (editor, document)
}

fn people() -> (Editor, DocumentId) {
    shown(
        people_columns(),
        vec![
            vec![text("1"), text("ann"), Cell::Null],
            vec![text("2"), text("bob"), text("x")],
            vec![text("3"), text("cy"), text("")],
        ],
    )
}

fn lines(editor: &Editor) -> Vec<String> {
    editor
        .focused_document()
        .text()
        .to_string()
        .lines()
        .map(|line| line.trim_end().to_owned())
        .collect()
}

fn message(editor: &Editor) -> String {
    editor.message().unwrap_or_default().to_owned()
}

fn state(editor: &Editor, row: usize) -> RowState {
    let document = editor.focused_view().document();
    editor
        .database_grid(document)
        .map_or(RowState::Read, |grid| grid.row_state(row))
}

/// Puts the cursor on `row`, `column` of the focused grid.
fn at(editor: &mut Editor, row: usize, column: usize) {
    run(editor, "goto_file_start");
    for _ in 0..row {
        run(editor, "database_cell_down");
    }
    for _ in 0..column {
        run(editor, "database_cell_next");
    }
}

fn prompt_label(editor: &Editor) -> Option<String> {
    editor.prompt().map(|prompt| prompt.label().to_owned())
}

/// Sets the cell under the cursor to `value` in the value prompt.
fn edit(editor: &mut Editor, value: &str) {
    run(editor, "database_cell_edit");
    key(editor, "C-u");
    type_text(editor, value);
    key(editor, "ret");
}

/// The requests of `kind`.
fn requests(editor: &mut Editor) -> Vec<Request> {
    editor.take_requests()
}

fn applied(requests: &[Request]) -> Option<(SessionId, RunId, Apply)> {
    requests.iter().find_map(|request| match request {
        Request::DatabaseApply {
            session,
            run,
            apply,
        } => Some((*session, *run, (**apply).clone())),
        _ => None,
    })
}

fn datum(value: &str) -> Datum {
    Datum(value.to_owned())
}

#[test]
fn a_cell_is_edited_in_a_prompt_and_waits() {
    let (mut editor, document) = people();
    at(&mut editor, 1, 1);
    run(&mut editor, "database_cell_edit");
    assert_eq!(prompt_label(&editor).as_deref(), Some("name: "));
    assert_eq!(
        editor.prompt().map(querion_editor::Prompt::input),
        Some("bob")
    );
    key(&mut editor, "C-u");
    type_text(&mut editor, "bo'b");
    key(&mut editor, "ret");
    assert_eq!(state(&editor, 1), RowState::Changed);
    assert!(editor.grid_has_changes(document));
    assert_eq!(lines(&editor)[1], "   2 │ bo'b │ x");
    let grid = editor
        .database_grid(document)
        .unwrap_or_else(|| panic!("no grid"));
    let changed: Vec<(usize, usize)> = grid
        .changed_cells(1)
        .into_iter()
        .map(|span| (span.start, span.end))
        .collect();
    assert_eq!(changed, [(7, 11)]);
    assert!(
        requests(&mut editor)
            .iter()
            .all(|request| !matches!(request, Request::DatabaseApply { .. }))
    );
    edit(&mut editor, "bob");
    assert_eq!(state(&editor, 1), RowState::Read);
    assert!(!editor.grid_has_changes(document));
}

#[test]
fn null_and_default_are_set_on_every_selected_cell() {
    let (mut editor, _) = people();
    at(&mut editor, 0, 1);
    run(&mut editor, "database_cell_null");
    assert_eq!(lines(&editor)[0], "   1 │ NULL │ NULL");
    assert_eq!(state(&editor, 0), RowState::Changed);
    run(&mut editor, "database_cell_default");
    assert_eq!(
        message(&editor),
        "SQLite cannot set a value to its default in an update"
    );
    run(&mut editor, "database_row_add");
    assert_eq!(lines(&editor)[1], "DEF… │ DEF… │ DEF…");
    assert_eq!(state(&editor, 1), RowState::Added);
}

#[test]
fn rows_are_added_copied_deleted_and_reverted() {
    let (mut editor, document) = people();
    at(&mut editor, 1, 1);
    run(&mut editor, "database_row_copy");
    assert_eq!(state(&editor, 2), RowState::Added);
    assert!(
        lines(&editor)[2].ends_with("bob  │ x"),
        "{:?}",
        lines(&editor)
    );
    assert!(lines(&editor)[2].starts_with("DEF"), "{:?}", lines(&editor));
    at(&mut editor, 0, 0);
    run(&mut editor, "database_row_delete");
    assert_eq!(state(&editor, 0), RowState::Deleted);
    run(&mut editor, "database_row_delete");
    assert_eq!(state(&editor, 0), RowState::Read);
    run(&mut editor, "database_row_delete");
    at(&mut editor, 2, 0);
    run(&mut editor, "database_row_delete");
    assert_eq!(lines(&editor).len(), 3, "the added row went");
    run(&mut editor, "database_row_add");
    assert_eq!(lines(&editor).len(), 4);
    run(&mut editor, "database_revert_all");
    assert_eq!(lines(&editor).len(), 3);
    assert!(!editor.grid_has_changes(document));
    assert_eq!(state(&editor, 0), RowState::Read);
    run(&mut editor, "database_revert");
    assert_eq!(message(&editor), "the grid has no changes");
}

#[test]
fn grids_that_cannot_change_say_why() {
    let cases = [
        (
            vec![Column::new("n", "", Class::Number, None)],
            "n is computed",
        ),
        (
            vec![
                Column::new("id", "", Class::Number, Some(origin("t", "id", true, 1))),
                Column::new("x", "", Class::Text, Some(origin("u", "x", false, 0))),
            ],
            "columns of two tables",
        ),
        (
            vec![Column::new(
                "name",
                "",
                Class::Text,
                Some(origin("t", "name", false, 0)),
            )],
            "the result has no key of main.t",
        ),
        (
            vec![
                Column::new("a", "", Class::Number, Some(origin("t", "a", true, 2))),
                Column::new("c", "", Class::Text, Some(origin("t", "c", false, 2))),
            ],
            "the result has no key of main.t",
        ),
    ];
    for (columns, said) in cases {
        let width = columns.len();
        let (mut editor, document) = shown(columns, vec![vec![text("1"); width]]);
        run(&mut editor, "database_cell_null");
        assert_eq!(message(&editor), said);
        assert!(!editor.grid_has_changes(document));
    }
}

#[test]
fn a_composite_key_and_a_column_shown_twice_are_edited() {
    let columns = vec![
        Column::new("a", "", Class::Number, Some(origin("t", "a", true, 2))),
        Column::new("b", "", Class::Number, Some(origin("t", "b", true, 2))),
        Column::new("v", "", Class::Text, Some(origin("t", "v", false, 2))),
        Column::new("v", "", Class::Text, Some(origin("t", "v", false, 2))),
    ];
    let (mut editor, _) = shown(
        columns,
        vec![vec![text("1"), text("2"), text("x"), text("x")]],
    );
    at(&mut editor, 0, 2);
    edit(&mut editor, "y");
    assert_eq!(lines(&editor)[0], "  1 │   2 │ y   │ y");
    run(&mut editor, "database_changes");
    let review = requests(&mut editor)
        .into_iter()
        .find_map(|request| match request {
            Request::DatabaseReview { apply, .. } => Some(apply),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no review"));
    assert_eq!(review.columns.len(), 3);
    assert_eq!(
        review.changes,
        [Change::Update {
            key: vec![datum("1"), datum("2")],
            set: vec![Set {
                column: 2,
                old: Some(datum("x")),
                new: Value::Text(datum("y")),
            }],
        }]
    );
}

#[test]
fn cut_and_binary_cells_are_not_edited() {
    let (mut editor, _) = shown(
        people_columns(),
        vec![vec![
            text("1"),
            Cell::Text {
                text: "ab".to_owned(),
                full: Some(70_000),
            },
            Cell::bytes(&[1]),
        ]],
    );
    at(&mut editor, 0, 1);
    run(&mut editor, "database_cell_edit");
    assert_eq!(message(&editor), "name is cut; it cannot be edited");
    at(&mut editor, 0, 2);
    run(&mut editor, "database_cell_null");
    assert_eq!(message(&editor), "note is binary; it cannot be edited");
}

#[test]
fn the_review_shows_what_the_helper_builds() {
    let (mut editor, _) = people();
    at(&mut editor, 0, 2);
    edit(&mut editor, "n");
    at(&mut editor, 2, 0);
    run(&mut editor, "database_row_delete");
    run(&mut editor, "database_row_add");
    at(&mut editor, 3, 1);
    edit(&mut editor, "dee");
    run(&mut editor, "database_changes");
    let (run_id, apply) = requests(&mut editor)
        .into_iter()
        .find_map(|request| match request {
            Request::DatabaseReview { run, apply, .. } => Some((run, apply)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no review"));
    assert!(!apply.inside);
    assert_eq!(
        apply.changes,
        [
            Change::Update {
                key: vec![datum("1")],
                set: vec![Set {
                    column: 2,
                    old: None,
                    new: Value::Text(datum("n")),
                }],
            },
            Change::Delete {
                key: vec![datum("3")]
            },
            Change::Insert {
                values: vec![(1, Value::Text(datum("dee")))]
            },
        ]
    );
    editor.database_message(FromHelper::Review {
        run: run_id,
        sql: "DELETE FROM \"main\".\"t\";".to_owned(),
    });
    assert_eq!(editor.focused_document().name(), "changes: main.t");
    assert_eq!(
        editor.focused_document().text().to_string(),
        "DELETE FROM \"main\".\"t\";"
    );
}

#[test]
fn a_submit_asks_then_applies_in_a_session_of_its_own() {
    let (mut editor, document) = people();
    at(&mut editor, 1, 2);
    edit(&mut editor, "new");
    run(&mut editor, "database_submit");
    assert_eq!(
        prompt_label(&editor).as_deref(),
        Some("apply and commit 1 update to main.t? y/n")
    );
    key(&mut editor, "n");
    assert!(applied(&requests(&mut editor)).is_none());
    run(&mut editor, "database_submit");
    key(&mut editor, "y");
    let sent = requests(&mut editor);
    let (session, run_id, apply) = applied(&sent).unwrap_or_else(|| panic!("{sent:?}"));
    assert_ne!(session, SESSION);
    assert!(sent.iter().any(|request| matches!(
        request,
        Request::DatabaseOpen { session: opened, .. } if *opened == session
    )));
    run(&mut editor, "database_cell_null");
    assert_eq!(message(&editor), "the changes are being applied");
    editor.database_message(FromHelper::Applied {
        run: run_id,
        rows: vec![ReadBack {
            change: 0,
            cells: vec![text("2"), text("bob"), text("NEW")],
        }],
    });
    assert!(!editor.grid_has_changes(document));
    assert_eq!(lines(&editor)[1], "   2 │ bob  │ NEW");
    assert_eq!(message(&editor), "applied 1 update to main.t");
    assert!(
        requests(&mut editor)
            .iter()
            .any(|request| *request == Request::DatabaseClose { session })
    );
    assert_eq!(apply.table.name, "t");
}

#[test]
fn deleted_rows_go_once_applied() {
    let (mut editor, document) = people();
    at(&mut editor, 1, 0);
    run(&mut editor, "database_row_delete");
    run(&mut editor, "database_submit");
    key(&mut editor, "y");
    let (_, run_id, _) = applied(&requests(&mut editor)).unwrap_or_else(|| panic!("no apply"));
    editor.database_message(FromHelper::Applied {
        run: run_id,
        rows: Vec::new(),
    });
    assert_eq!(lines(&editor).len(), 2);
    assert!(!editor.grid_has_changes(document));
    assert_eq!(editor.grid_rows_label(document).as_deref(), Some("2 rows"));
}

#[test]
fn a_failed_submit_keeps_the_changes_and_points_at_the_row() {
    let (mut editor, document) = people();
    at(&mut editor, 0, 2);
    edit(&mut editor, "a");
    at(&mut editor, 2, 2);
    edit(&mut editor, "c");
    run(&mut editor, "database_submit");
    key(&mut editor, "y");
    let (_, run_id, _) = applied(&requests(&mut editor)).unwrap_or_else(|| panic!("no apply"));
    editor.database_message(FromHelper::NotApplied {
        run: run_id,
        change: Some(1),
        error: Error::new("row changed or deleted on the server since it was read"),
    });
    assert!(editor.grid_has_changes(document));
    assert_eq!(
        message(&editor),
        "2 updates not applied to main.t: row changed or deleted on the server since it was \
         read (row 3)"
    );
    let text = editor.focused_document().text().slice(..);
    let cursor = editor.focused_view().selection().primary().head;
    assert_eq!(text.char_to_line(cursor), 2);
}

#[test]
fn inside_an_open_transaction_the_grids_session_is_used() {
    let (mut editor, _) = people();
    editor.database_message(FromHelper::State {
        session: SESSION,
        transaction: Transaction::Open,
        commit: querion_db_protocol::Commit::Manual,
    });
    at(&mut editor, 0, 1);
    edit(&mut editor, "x");
    run(&mut editor, "database_submit");
    assert_eq!(
        prompt_label(&editor).as_deref(),
        Some("apply 1 update to main.t in the open transaction, not committed yet? y/n")
    );
    key(&mut editor, "y");
    let (session, run_id, apply) =
        applied(&requests(&mut editor)).unwrap_or_else(|| panic!("no apply"));
    assert_eq!(session, SESSION);
    assert!(apply.inside);
    editor.database_message(FromHelper::Applied {
        run: run_id,
        rows: Vec::new(),
    });
    assert_eq!(
        message(&editor),
        "applied 1 update to main.t; not committed yet"
    );
    assert!(
        requests(&mut editor)
            .iter()
            .all(|request| !matches!(request, Request::DatabaseClose { .. }))
    );
}

#[test]
fn closing_or_quitting_with_changes_asks_first() {
    let (mut editor, document) = people();
    at(&mut editor, 0, 1);
    edit(&mut editor, "x");
    run(&mut editor, "buffer_close");
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::DropChanges(DropThen::Close(document)))
    );
    key(&mut editor, "n");
    assert_eq!(editor.focused_view().document(), document);
    editor
        .run_typed("quit-all", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        prompt_label(&editor).as_deref(),
        Some("changes to main.t not submitted; drop them? y/n")
    );
    key(&mut editor, "esc");
    assert!(
        requests(&mut editor)
            .iter()
            .all(|request| !matches!(request, Request::Quit { .. }))
    );
    run(&mut editor, "buffer_close");
    key(&mut editor, "y");
    assert_ne!(editor.focused_view().document(), document);
    assert!(editor.database_grid(document).is_none());
}

#[test]
fn a_lost_helper_keeps_the_changes() {
    let (mut editor, document) = people();
    at(&mut editor, 0, 1);
    edit(&mut editor, "x");
    run(&mut editor, "database_submit");
    key(&mut editor, "y");
    editor.database_ended("the database helper stopped");
    assert!(editor.grid_has_changes(document));
    assert_eq!(
        message(&editor),
        "main.t: the helper ended before the changes were confirmed: the database helper stopped"
    );
}

#[test]
fn a_value_of_several_lines_is_set_by_write() {
    let (mut editor, document) = shown(
        people_columns(),
        vec![vec![text("1"), text("a\nb"), Cell::Null]],
    );
    at(&mut editor, 0, 1);
    run(&mut editor, "database_cell_edit");
    let scratch = editor.focused_view().document();
    assert_ne!(scratch, document);
    assert_eq!(editor.focused_document().text().to_string(), "a\nb");
    key(&mut editor, "i");
    type_text(&mut editor, "z");
    key(&mut editor, "esc");
    editor
        .run_typed("write", Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(message(&editor), "set name");
    assert!(!editor.focused_document().is_modified());
    let grid = editor
        .database_grid(document)
        .unwrap_or_else(|| panic!("no grid"));
    assert_eq!(grid.value(0, 1), Ok(Some("za\nb".to_owned())));
    assert_eq!(grid.row_state(0), RowState::Changed);
}

/// The focused grid's text and the cells of each row against the same
/// grid laid out whole.
fn assert_laid_out_as_whole(editor: &Editor, document: DocumentId, after: &str) {
    let grid = editor
        .database_grid(document)
        .unwrap_or_else(|| panic!("no grid"));
    let mut whole = grid.clone();
    let text = whole.text();
    let shown = editor
        .document(document)
        .unwrap_or_else(|err| panic!("{err}"))
        .text()
        .to_string();
    assert_eq!(shown, text, "{after}");
    for row in 0..grid.len() {
        for column in 0..=grid.columns().len() {
            assert_eq!(
                grid.cell_span(row, column),
                whole.cell_span(row, column),
                "{after}: row {row}, column {column}"
            );
        }
    }
}

/// Selects the cells from `row`, `column` down `down` rows.
fn select_cells(editor: &mut Editor, row: usize, column: usize, down: usize) {
    let document = editor.focused_view().document();
    let Some(grid) = editor.database_grid(document) else {
        return;
    };
    if grid.is_empty() {
        return;
    }
    let row = row % grid.len();
    let last = (row + down).min(grid.len() - 1);
    let rope = editor.focused_document().text();
    let at = |row: usize| {
        rope.line_to_char(row) + grid.cell_span(row, column).map_or(0, |span| span.start)
    };
    let range = if down == 0 {
        querion_core::Range::point(at(row))
    } else {
        querion_core::Range::new(at(row), at(last) + 1)
    };
    let selection =
        querion_core::Selection::new(vec![range], 0).unwrap_or_else(|err| panic!("{err:?}"));
    let view = editor.focused();
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
}

/// Submits the grid's changes and applies them, each row read back as
/// `back`.
fn submit_all(editor: &mut Editor, back: &[Cell]) {
    run(editor, "database_submit");
    if editor.prompt().is_none() {
        return;
    }
    key(editor, "y");
    let sent = requests(editor);
    let Some((_, run_id, apply)) = applied(&sent) else {
        return;
    };
    let rows = apply
        .changes
        .iter()
        .enumerate()
        .filter(|(_, change)| !matches!(change, Change::Delete { .. }))
        .map(|(change, _)| ReadBack {
            change: u32::try_from(change).unwrap_or(u32::MAX),
            cells: vec![text(&change.to_string()), back[0].clone(), back[1].clone()],
        })
        .collect();
    editor.database_message(FromHelper::Applied { run: run_id, rows });
}

/// Sets the cell under the cursor to `value`, in the prompt or, for a
/// value of several lines, in its document, then shows the grid again.
fn edit_any(editor: &mut Editor, grid: DocumentId, value: &str) {
    run(editor, "database_cell_edit");
    if editor.prompt().is_some() {
        key(editor, "C-u");
        type_text(editor, value);
        key(editor, "ret");
    } else if editor.focused_view().document() != grid {
        key(editor, "i");
        type_text(editor, value);
        key(editor, "esc");
        editor
            .run_typed("write", Instant::now())
            .unwrap_or_else(|err| panic!("{err}"));
        editor
            .show_document(grid)
            .unwrap_or_else(|err| panic!("{err}"));
    }
}

#[derive(Debug, Clone)]
enum GridOp {
    Select(usize, usize, usize),
    Edit(String),
    Null,
    Default,
    Add,
    Copy,
    Delete,
    Revert,
    RevertAll,
    Submit(Cell, Cell),
    Widen,
    Narrow,
    Fit,
    Page(Vec<Vec<Cell>>),
}

fn grid_cell() -> impl Strategy<Value = Cell> {
    prop_oneof![
        Just(Cell::Null),
        "[a-zжЖé日\u{301}🦀 \t\r\n]{0,14}".prop_map(|text| Cell::Text { text, full: None }),
        "[a-zж日]{0,6}".prop_map(|text| Cell::Text {
            text,
            full: Some(100_000),
        }),
        prop::collection::vec(any::<u8>(), 0..20).prop_map(|head| Cell::Bytes { head, full: None }),
    ]
}

fn grid_row() -> impl Strategy<Value = Vec<Cell>> {
    (0_u32..1000, grid_cell(), grid_cell())
        .prop_map(|(id, name, note)| vec![text(&id.to_string()), name, note])
}

fn grid_op() -> impl Strategy<Value = GridOp> {
    prop_oneof![
        3 => (0_usize..64, 0_usize..3, 0_usize..4)
            .prop_map(|(row, column, down)| GridOp::Select(row, column, down)),
        2 => "[a-z ж日é\u{301}]{0,10}".prop_map(GridOp::Edit),
        1 => Just(GridOp::Null),
        1 => Just(GridOp::Default),
        1 => Just(GridOp::Add),
        1 => Just(GridOp::Copy),
        1 => Just(GridOp::Delete),
        1 => Just(GridOp::Revert),
        1 => Just(GridOp::RevertAll),
        1 => (grid_cell(), grid_cell()).prop_map(|(name, note)| GridOp::Submit(name, note)),
        1 => Just(GridOp::Widen),
        1 => Just(GridOp::Narrow),
        1 => Just(GridOp::Fit),
        1 => prop::collection::vec(grid_row(), 0..4).prop_map(GridOp::Page),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]
    #[test]
    fn a_grid_changed_line_by_line_equals_it_laid_out_whole(
        rows in prop::collection::vec(grid_row(), 0..48),
        ops in prop::collection::vec(grid_op(), 1..24),
    ) {
        let mut editor = editor();
        run(&mut editor, "database_open");
        type_text(&mut editor, "shop.db");
        key(&mut editor, "ret");
        editor.database_message(FromHelper::Opened {
            session: SESSION,
            server: "SQLite 3".to_owned(),
        });
        run(&mut editor, "database_statement");
        type_text(&mut editor, "select * from t");
        key(&mut editor, "ret");
        editor.take_requests();
        editor.database_message(FromHelper::Columns {
            run: RUN,
            columns: people_columns(),
        });
        editor.database_message(FromHelper::Rows { run: RUN, rows, more: true });
        let document = editor.focused_view().document();
        assert_laid_out_as_whole(&editor, document, "first page");
        for op in ops {
            match &op {
                GridOp::Select(row, column, down) => select_cells(&mut editor, *row, *column, *down),
                GridOp::Edit(value) => edit_any(&mut editor, document, value),
                GridOp::Null => run(&mut editor, "database_cell_null"),
                GridOp::Default => run(&mut editor, "database_cell_default"),
                GridOp::Add => run(&mut editor, "database_row_add"),
                GridOp::Copy => run(&mut editor, "database_row_copy"),
                GridOp::Delete => run(&mut editor, "database_row_delete"),
                GridOp::Revert => run(&mut editor, "database_revert"),
                GridOp::RevertAll => run(&mut editor, "database_revert_all"),
                GridOp::Submit(name, note) => submit_all(&mut editor, &[name.clone(), note.clone()]),
                GridOp::Widen => run(&mut editor, "database_column_widen"),
                GridOp::Narrow => run(&mut editor, "database_column_narrow"),
                GridOp::Fit => run(&mut editor, "database_column_fit"),
                GridOp::Page(rows) => editor.database_message(FromHelper::Rows {
                    run: RUN,
                    rows: rows.clone(),
                    more: true,
                }),
            }
            assert_laid_out_as_whole(&editor, document, &format!("{op:?}"));
        }
    }
}

#[test]
fn rows_added_and_removed_at_the_edges_keep_the_text_whole() {
    let (mut editor, document) = shown(people_columns(), Vec::new());
    assert_eq!(editor.focused_document().text().to_string(), "");
    run(&mut editor, "database_row_add");
    assert_laid_out_as_whole(&editor, document, "a row in an empty grid");
    assert_eq!(lines(&editor).len(), 1);
    run(&mut editor, "database_row_delete");
    assert_laid_out_as_whole(&editor, document, "the only row gone");
    assert_eq!(editor.focused_document().text().to_string(), "");

    let (mut editor, document) = people();
    for what in ["first", "last"] {
        let len = editor
            .database_grid(document)
            .map_or(0, querion_editor::database_grid::Grid::len);
        let row = if what == "first" { 0 } else { len - 1 };
        select_cells(&mut editor, row, 1, 0);
        run(&mut editor, "database_row_copy");
        assert_laid_out_as_whole(&editor, document, &format!("added after the {what}"));
        assert!(!editor.focused_document().text().to_string().ends_with('\n'));
    }
    select_cells(&mut editor, 0, 0, 0);
    run(&mut editor, "database_row_add");
    run(&mut editor, "database_row_delete");
    assert_laid_out_as_whole(&editor, document, "added below the first and gone");
    let last = editor
        .database_grid(document)
        .map_or(0, querion_editor::database_grid::Grid::len)
        - 1;
    select_cells(&mut editor, last, 0, 0);
    run(&mut editor, "database_row_delete");
    assert_laid_out_as_whole(&editor, document, "the last row gone");
    assert_eq!(lines(&editor).len(), 4);
    assert!(!editor.focused_document().text().to_string().ends_with('\n'));
}
