//! A result grid of 30 columns: a 200-row page appended at 100 000 rows,
//! read as the helper sends it, and a 4K frame over the grid there, at
//! its top and scrolled sideways to its last column.

#![allow(clippy::expect_used)]

use std::time::Instant;

use divan::{Bencher, black_box};
use querion_config::{Key, KeyCode, Modifiers};
use querion_db_protocol::{Cell, Class, Column, FromHelper, RunId};
use querion_editor::{Editor, Invocation, KeyPress};
use querion_render::{TextSettings, TextSystem};
use querion_ui::{Compositor, FrameInput, Minibuffer, Panes, TabBar, Theme, Viewport};

const ROWS: usize = 100_000;
const PAGE: usize = 200;
const COLUMNS: usize = 30;
const RUN: RunId = RunId(1);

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

/// A grid of `ROWS` rows read, more waiting.
fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    editor
        .run("database_open", Invocation::new(Instant::now()))
        .expect("prompt");
    type_text(&mut editor, "shop.db");
    editor
        .run("database_statement", Invocation::new(Instant::now()))
        .expect("prompt");
    type_text(&mut editor, "select * from t");
    editor.take_requests();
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
