//! 4K compositor frames of highlighted SQL as a cursor blink redraws
//! them: one view against two side by side at different lines, one
//! cursor against 10 000 spread over the document or kept off screen,
//! a 4 KiB first line drawn from its start against scrolled 2000 px
//! into it, one wheel notch over a 100 000-line file of long lines
//! with soft wrap off against on.

#![allow(clippy::expect_used)]

use std::path::PathBuf;
use std::time::Instant;

use divan::{Bencher, black_box};
use querion_core::{Range, Rope, Selection};
use querion_editor::{ActivityId, Axis, Editor, LOADER_SECONDS, Measure, Request};
use querion_render::{TextSettings, TextSystem};
use querion_ui::{Compositor, FrameInput, Minibuffer, Panes, TabBar, Theme, Viewport};

const SOURCE: &str = "CREATE TABLE IF NOT EXISTS orders (
    id bigint PRIMARY KEY,
    customer varchar(80) NOT NULL,
    total numeric(10, 2) DEFAULT 0,
    created timestamp
);
INSERT INTO orders (id, customer, total, created) VALUES (42, 'O''Brien', 19.95, '2026-11-27');
SELECT o.customer, sum(o.total) AS spent
  FROM orders AS o
 WHERE o.created >= '2026-01-01' AND o.total > 10
 GROUP BY o.customer
 ORDER BY spent DESC
 LIMIT 20;
UPDATE orders SET total = total * 1.1 WHERE customer LIKE 'A%';
DELETE FROM orders WHERE created < '2020-01-01';
";
const DOCUMENT_LINES: usize = 20_000;
const SECOND_TOP: usize = 2_000;
const OFF_SCREEN: usize = 1_000;
const LONG_LINE: usize = 4096;
const SCROLLED: f32 = 2000.0;
const WRAPPED_LINES: usize = 100_000;
const WRAPPED_LINE: &str = "lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua ut enim ad minim veniam quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur";
const NOTCH: isize = 3;

fn main() {
    divan::main();
}

fn document() -> String {
    let mut text = String::new();
    while text.lines().count() < DOCUMENT_LINES {
        text.push_str(SOURCE);
    }
    text
}

/// An SQL document open and parsed in the only view.
fn editor() -> Editor {
    editor_of(&document())
}

fn editor_of(text: &str) -> Editor {
    editor_at(text, "/p/q.sql")
}

fn editor_at(text: &str, path: &str) -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let empty = editor.focused_view().document();
    let document = editor.open_document(Rope::from_str(text), Some(PathBuf::from(path)));
    editor.open_view(document).expect("a view");
    editor.close_document(empty).expect("closed scratch");
    for request in editor.take_requests() {
        if let Request::Parse {
            document,
            version,
            grammar,
            text,
            old,
        } = request
        {
            let tree = querion_syntax::parse(grammar, &text, old.as_ref()).expect("a tree");
            let changed = old
                .as_ref()
                .map(|old| querion_syntax::changed_bytes(old, &tree));
            assert!(
                editor
                    .parse_result(document, version, tree, changed)
                    .is_ok(),
                "parse taken"
            );
        }
    }
    editor
}

fn text_system() -> TextSystem {
    TextSystem::bundled_only(TextSettings {
        family: "JetBrains Mono".to_owned(),
        font_size: 14.0,
        line_height: 20.0,
        tab_width: 4,
        ligatures: true,
    })
}

fn compositor() -> Compositor {
    let mut compositor = Compositor::new(Theme::default());
    compositor.push(Box::new(TabBar::new()));
    compositor.push(Box::new(Panes::new()));
    compositor.push(Box::new(Minibuffer::new()));
    compositor
}

const INPUT: FrameInput = FrameInput {
    size: (3840.0, 2160.0),
    cursor_visible: true,
    spinner: 0,
    scale: 1.0,
};

fn bench_frames(bencher: Bencher, mut editor: Editor) {
    let mut text = text_system();
    let mut compositor = compositor();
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
        black_box(compositor.frame(&editor, &mut text, INPUT))
    });
}

/// One view, then two side by side, the second at another line.
#[divan::bench(args = [1, 2])]
fn split_4k(bencher: Bencher, views: usize) {
    let mut editor = editor();
    if views == 2 {
        let second = editor.split_view(Axis::Vertical).expect("a split");
        editor.scroll_view_to(second, SECOND_TOP).expect("scrolled");
    }
    bench_frames(bencher, editor);
}

/// One view without and with the loader in the minibuffer.
#[divan::bench(args = [false, true])]
fn loader_4k(bencher: Bencher, shown: bool) {
    let mut editor = editor();
    if shown {
        let start = Instant::now();
        editor
            .activities_mut()
            .start(ActivityId(1), "opening main.rs on box".to_owned(), start);
        editor.tick_activities(start + LOADER_SECONDS);
    }
    bench_frames(bencher, editor);
}

/// One cursor on the first line, then 10 000 spread evenly over the
/// document with the primary one on the first line: about 50 on screen.
#[divan::bench(args = [1, 10_000])]
fn cursors_4k(bencher: Bencher, cursors: usize) {
    bench_frames(bencher, with_cursors(cursors, 0));
}

/// The primary cursor on the first line and 9 999 more spread below
/// the screen.
#[divan::bench]
fn cursors_off_screen_4k(bencher: Bencher) {
    bench_frames(bencher, with_cursors(10_000, OFF_SCREEN));
}

/// A 4 KiB line of SQL over the document, the view at its start, then
/// scrolled 2000 px into it.
#[divan::bench(args = [false, true])]
fn long_line_4k(bencher: Bencher, scrolled: bool) {
    let line: String = "SELECT value FROM calls WHERE id = 1; "
        .chars()
        .cycle()
        .take(LONG_LINE)
        .collect();
    let mut editor = editor_of(&format!("{line}\n{}", document()));
    let mut text = text_system();
    let mut compositor = compositor();
    let view = editor.focused();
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
    compositor.shape(&editor, &mut text, INPUT);
    for (view, measured) in compositor.follows(&editor, &text) {
        editor.follow_x(view, measured).expect("followed");
    }
    if scrolled {
        assert!(editor.scroll_view_x_to(view, SCROLLED).expect("scrolled"));
    }
    bencher.bench_local(|| {
        compositor.shape(&editor, &mut text, INPUT);
        for (view, measured) in compositor.follows(&editor, &text) {
            editor.follow_x(view, measured).expect("followed");
        }
        black_box(compositor.render(&editor, &text))
    });
}

/// One wheel notch down then one up over 100 000 lines of about 330
/// chars of prose from the middle of the file, a frame after each, with
/// soft wrap off, then on.
#[divan::bench(args = [false, true])]
fn wheel_wrapped_4k(bencher: Bencher, wrap: bool) {
    let mut editor = Editor::with_builtin_commands();
    let empty = editor.focused_view().document();
    let line = format!("{WRAPPED_LINE}\n");
    let document = editor.open_document(Rope::from_str(&line.repeat(WRAPPED_LINES)), None);
    editor.open_view(document).expect("a view");
    editor.close_document(empty).expect("closed scratch");
    let mut text = text_system();
    let advances = std::sync::Arc::new(text.advances());
    let (tab, cell) = (advances.tab(), advances.cell());
    editor.set_measure(Measure::new(move |g| advances.advance(g), tab, cell));
    editor.set_soft_wrap(wrap);
    let mut compositor = compositor();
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
    let view = editor.focused();
    let middle = editor
        .focused_document()
        .text()
        .line_to_char(WRAPPED_LINES / 2);
    editor
        .set_selection(view, Selection::single(middle, middle + 1))
        .expect("moved");
    black_box(compositor.frame(&editor, &mut text, INPUT));
    let mut down = true;
    bencher.bench_local(|| {
        let notch = if down { NOTCH } else { -NOTCH };
        down = !down;
        assert!(editor.scroll_view(view, notch).expect("scrolled"));
        black_box(compositor.frame(&editor, &mut text, INPUT))
    });
}

/// `cursors` one-char ranges, the first on the first line and the others
/// spread evenly from line `from` to the end.
fn with_cursors(cursors: usize, from: usize) -> Editor {
    let mut editor = editor();
    let view = editor.focused();
    let text = editor.focused_document().text().clone();
    let lines = text.len_lines() - 1 - from;
    let ranges: Vec<Range> = (0..cursors)
        .map(|n| {
            let line = if n == 0 {
                0
            } else {
                from + n * lines / cursors
            };
            let start = text.line_to_char(line);
            Range::new(start, start + 1)
        })
        .collect();
    editor
        .set_selection(view, Selection::new(ranges, 0).expect("a selection"))
        .expect("selection");
    editor
}
