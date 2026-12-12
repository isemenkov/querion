//! A result grid of 30 columns: a 200-row page appended at 100 000 rows,
//! read as the helper sends it, a 4K frame over the grid there, at its
//! top and scrolled sideways to its last column, and changes of the rows
//! of a table's grid of that size.

#![allow(clippy::expect_used)]

use std::time::Instant;

use divan::{Bencher, black_box};
use querion_config::{Key, KeyCode, Modifiers};
use querion_core::{Range, Selection};
use querion_db_protocol::{Cell, Class, Column, FromHelper, Origin, RunId, SessionId};
use querion_editor::{Editor, Invocation, KeyPress};
use querion_render::{TextSettings, TextSystem};
use querion_ui::{Compositor, FrameInput, Minibuffer, Panes, TabBar, Theme, Viewport};

const ROWS: usize = 100_000;
const PAGE: usize = 200;
const COLUMNS: usize = 30;
const RUN: RunId = RunId(1);
const SESSION: SessionId = SessionId(1);
/// Rows `rows_1000` changes.
const CHANGED: usize = 1_000;

fn main() {
    divan::main();
}

fn columns() -> Vec<Column> {
    (0..COLUMNS)
        .map(|n| {
            let class = if n % 3 == 0 {
                Class::Number
            } else {
                Class::Text
            };
            Column::new(&format!("column_{n}"), "", class, None)
        })
        .collect()
}

/// The columns of a table whose key is its first column.
fn table_columns() -> Vec<Column> {
    columns()
        .into_iter()
        .enumerate()
        .map(|(n, column)| {
            let origin = Origin {
                schema: "main".to_owned(),
                table: "t".to_owned(),
                column: column.name.clone(),
                key: n == 0,
                key_size: 1,
            };
            Column::new(&column.name, "", column.class, Some(origin))
        })
        .collect()
}

/// Rows whose first column is a key and holds no `NULL`.
fn table_rows() -> Vec<Vec<Cell>> {
    let mut rows = rows(0, ROWS);
    for (n, row) in rows.iter_mut().enumerate() {
        row[0] = Cell::text(n.to_string().as_bytes());
    }
    rows
}

fn rows(from: usize, count: usize) -> Vec<Vec<Cell>> {
    (from..from + count)
        .map(|row| {
            (0..COLUMNS)
                .map(|n| match (row + n) % 7 {
                    0 => Cell::Null,
                    1 => Cell::text("日本語のテキスト".as_bytes()),
                    _ if n % 3 == 0 => Cell::text((row * n).to_string().as_bytes()),
                    _ => Cell::text(format!("value {row} of {n}").as_bytes()),
                })
                .collect()
        })
        .collect()
}

fn type_text(editor: &mut Editor, text: &str) {
    for c in text.chars() {
        let press = KeyPress {
            key: Key::new(KeyCode::Char(c), Modifiers::NONE),
            fallback: None,
            text: Some(c.to_string()),
        };
        editor.key(&press, Instant::now()).expect("typed");
    }
    let ret = KeyPress::new(Key::new(KeyCode::Enter, Modifiers::NONE));
    editor.key(&ret, Instant::now()).expect("entered");
}

fn statement(editor: &mut Editor) {
    editor
        .run("database_open", Invocation::new(Instant::now()))
        .expect("prompt");
    type_text(editor, "shop.db");
    editor
        .run("database_statement", Invocation::new(Instant::now()))
        .expect("prompt");
    type_text(editor, "select * from t");
    editor.take_requests();
}

/// A grid of `ROWS` rows read, more waiting.
fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    statement(&mut editor);
    editor.database_message(FromHelper::Columns {
        run: RUN,
        columns: columns(),
    });
    editor.database_message(FromHelper::Rows {
        run: RUN,
        rows: rows(0, ROWS),
        more: true,
    });
    editor
}

/// A table's grid of `ROWS` rows, all read, the cursor on column 1 of
/// the middle row; `CHANGED` rows from there selected with `block`.
fn table_editor(block: bool) -> Editor {
    let mut editor = Editor::with_builtin_commands();
    statement(&mut editor);
    editor.database_message(FromHelper::Opened {
        session: SESSION,
        server: "SQLite 3".to_owned(),
    });
    editor.database_message(FromHelper::Columns {
        run: RUN,
        columns: table_columns(),
    });
    editor.database_message(FromHelper::Rows {
        run: RUN,
        rows: table_rows(),
        more: false,
    });
    editor.database_message(FromHelper::Done {
        run: RUN,
        affected: None,
        elapsed_us: 1,
    });
    let view = editor.focused();
    let document = editor.focused_view().document();
    let rope = editor.document(document).expect("grid").text();
    let grid = editor.database_grid(document).expect("grid");
    let at = |row: usize, column: usize| {
        rope.line_to_char(row) + grid.cell_span(row, column).expect("cell").start
    };
    let row = ROWS / 2;
    let range = if block {
        Range::new(at(row, 1), at(row + CHANGED - 1, 1) + 1)
    } else {
        Range::point(at(row, 1))
    };
    let selection = Selection::new(vec![range], 0).expect("selection");
    editor.set_selection(view, selection).expect("selected");
    editor
}

/// A command run on a table's grid of `ROWS` rows.
fn change(bencher: Bencher, command: &'static str, block: bool) {
    bencher
        .with_inputs(|| table_editor(block))
        .bench_local_values(|mut editor| {
            editor
                .run(command, Invocation::new(Instant::now()))
                .expect(command);
            editor
        });
}

/// One cell set to `NULL`, a row added, a row deleted, `CHANGED` rows
/// set to `NULL`, a column widened.
#[divan::bench(
    sample_count = 10,
    sample_size = 1,
    args = ["cell_null", "row_add", "row_delete", "rows_1000", "column_widen"],
)]
fn change_at_100k(bencher: Bencher, what: &str) {
    match what {
        "cell_null" => change(bencher, "database_cell_null", false),
        "row_add" => change(bencher, "database_row_add", false),
        "row_delete" => change(bencher, "database_row_delete", false),
        "rows_1000" => change(bencher, "database_cell_null", true),
        _ => change(bencher, "database_column_widen", false),
    }
}

#[divan::bench(sample_count = 10, sample_size = 1)]
fn page_at_100k(bencher: Bencher) {
    bencher
        .with_inputs(|| (editor(), rows(ROWS, PAGE)))
        .bench_local_values(|(mut editor, page)| {
            editor.database_message(FromHelper::Rows {
                run: RUN,
                rows: page,
                more: true,
            });
            black_box(editor.take_requests());
            editor
        });
}

const INPUT: FrameInput = FrameInput {
    size: (3840.0, 2160.0),
    cursor_visible: true,
    spinner: 0,
    scale: 1.0,
};

/// Frames at the grid's top, then with the cursor in its last column.
#[divan::bench(args = [false, true])]
fn frame_4k(bencher: Bencher, sideways: bool) {
    let mut editor = editor();
    let mut text = TextSystem::bundled_only(TextSettings {
        family: "JetBrains Mono".to_owned(),
        font_size: 14.0,
        line_height: 20.0,
        tab_width: 4,
        ligatures: true,
    });
    let mut compositor = Compositor::new(Theme::default());
    compositor.push(Box::new(TabBar::new()));
    compositor.push(Box::new(Panes::new()));
    compositor.push(Box::new(Minibuffer::new()));
    if sideways {
        let mut invocation = Invocation::new(Instant::now());
        invocation.count = std::num::NonZeroUsize::new(COLUMNS - 1);
        editor
            .run("database_cell_next", invocation)
            .expect("last column");
    }
    bencher.bench_local(|| {
        for Viewport {
            view,
            rows,
            columns,
            width,
        } in compositor.viewports(&editor, &text, INPUT)
        {
            editor
                .set_view_size(view, rows, columns)
                .expect("view size");
            editor.set_view_width(view, width).expect("view width");
        }
        let frame = compositor.frame(&editor, &mut text, INPUT);
        for (view, measured) in compositor.follows(&editor, &text) {
            editor.follow_x(view, measured).expect("followed");
        }
        black_box(frame)
    });
}
