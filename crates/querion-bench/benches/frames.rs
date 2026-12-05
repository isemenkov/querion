//! 4K compositor frames of highlighted SQL as a cursor blink redraws
//! them: one view against two side by side at different lines, one
//! cursor against 10 000 spread over the document or kept off screen,
//! a 4 KiB first line drawn from its start against scrolled 2000 px
//! into it, one wheel notch over a 100 000-line file of long lines
//! with soft wrap off against on, and a JSON file nested six deep with
//! code blocks off against on, drawn as is and after a typed key in the
//! middle of 100 000 lines. Then code block edges across one edit (a
//! char typed, a backspace, a line break, 10 lines pasted) in that JSON
//! and in the same blocks as plain text, at 1 000, 20 000 and 200 000
//! lines: the editor's key, the key with a frame, and with a tree the
//! key with its new tree and a frame.

#![allow(clippy::expect_used)]

use std::path::PathBuf;
use std::time::Instant;

use divan::{Bencher, black_box};
use querion_core::{ChangeSet, Edit, Range, Rope, Selection, Transaction};
use querion_editor::{
    ActivityId, Axis, Editor, Invocation, LOADER_SECONDS, Measure, Mode, Request,
};
use querion_render::{TextSettings, TextSystem};
use querion_syntax::Tree;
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
const NESTED_LINES: usize = 100_000;
const NESTED_HEAD: &str =
    "    {\n      \"a\": {\n        \"b\": [\n          {\n            \"c\": [\n";
const NESTED_LINE: &str = "              [1, 2],\n";
const NESTED_TAIL: &str =
    "              0\n            ]\n          }\n        ]\n      }\n    },\n";
const NESTED_BODY: usize = 30;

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

/// About `lines` lines of JSON in one array, six blocks deep on every
/// screen.
fn nested(lines: usize) -> String {
    let mut text = String::from("[\n");
    let chunk = format!(
        "{NESTED_HEAD}{}{NESTED_TAIL}",
        NESTED_LINE.repeat(NESTED_BODY)
    );
    let per_chunk = chunk.lines().count();
    for _ in 0..lines / per_chunk {
        text.push_str(&chunk);
    }
    text.push_str("    null\n]\n");
    text
}

/// A screen of the nested JSON file with code blocks off, then on.
#[divan::bench(args = [false, true])]
fn code_blocks_4k(bencher: Bencher, on: bool) {
    let mut editor = editor_of(&nested(DOCUMENT_LINES));
    editor.set_code_blocks(on);
    let view = editor.focused();
    let middle = editor
        .focused_document()
        .text()
        .line_to_char(SECOND_TOP + 3);
    editor
        .set_selection(view, Selection::single(middle, middle + 1))
        .expect("moved");
    bench_frames(bencher, editor);
}

/// A char typed then deleted in the middle of 100 000 nested lines, a
/// frame after each, with code blocks off, then on: each key edits the
/// tree, so the blocks are looked up again.
#[divan::bench(args = [false, true])]
fn code_blocks_key_4k(bencher: Bencher, on: bool) {
    let mut editor = editor_of(&nested(NESTED_LINES));
    editor.set_code_blocks(on);
    let mut text = text_system();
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
    let document = editor.focused_document().text();
    let line = document.len_lines() / 2;
    let middle = document.line_to_char(line) + document.line(line).len_chars() - 1;
    editor
        .set_selection(view, Selection::point(middle))
        .expect("moved");
    editor.set_mode(Mode::Insert);
    black_box(compositor.frame(&editor, &mut text, INPUT));
    let mut typed = false;
    bencher.bench_local(|| {
        if typed {
            editor
                .run("delete_char_backward", Invocation::new(Instant::now()))
                .expect("deleted");
        } else {
            editor.insert_text("x", Instant::now()).expect("typed");
        }
        typed = !typed;
        let _ = editor.take_requests();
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

const EDIT_CASES: [&str; 24] = [
    "json/char/1k",
    "json/char/20k",
    "json/char/200k",
    "json/backspace/1k",
    "json/backspace/20k",
    "json/backspace/200k",
    "json/newline/1k",
    "json/newline/20k",
    "json/newline/200k",
    "json/paste/1k",
    "json/paste/20k",
    "json/paste/200k",
    "plain/char/1k",
    "plain/char/20k",
    "plain/char/200k",
    "plain/backspace/1k",
    "plain/backspace/20k",
    "plain/backspace/200k",
    "plain/newline/1k",
    "plain/newline/20k",
    "plain/newline/200k",
    "plain/paste/1k",
    "plain/paste/20k",
    "plain/paste/200k",
];

const TREE_CASES: [&str; 12] = [
    "json/char/1k",
    "json/char/20k",
    "json/char/200k",
    "json/backspace/1k",
    "json/backspace/20k",
    "json/backspace/200k",
    "json/newline/1k",
    "json/newline/20k",
    "json/newline/200k",
    "json/paste/1k",
    "json/paste/20k",
    "json/paste/200k",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Char,
    Backspace,
    Newline,
    Paste,
}

#[derive(Debug, Clone, Copy)]
struct EditCase {
    tree: bool,
    kind: Kind,
    lines: usize,
}

impl EditCase {
    fn parse(case: &str) -> Self {
        let mut parts = case.split('/');
        let tree = parts.next() == Some("json");
        let kind = match parts.next() {
            Some("char") => Kind::Char,
            Some("backspace") => Kind::Backspace,
            Some("newline") => Kind::Newline,
            _ => Kind::Paste,
        };
        let lines = match parts.next() {
            Some("1k") => 1_000,
            Some("20k") => 20_000,
            _ => 200_000,
        };
        Self { tree, kind, lines }
    }

    /// The nested JSON, or its blocks dedented out of the array as
    /// plain text, so lines at indent zero come every block.
    fn text(self) -> String {
        let json = nested(self.lines);
        if self.tree {
            return json;
        }
        let mut plain = String::with_capacity(json.len());
        for line in json
            .lines()
            .filter(|line| !matches!(*line, "[" | "]" | "    null"))
        {
            plain.push_str(line.strip_prefix("    ").unwrap_or(line));
            plain.push('\n');
        }
        plain
    }

    const fn path(self) -> &'static str {
        if self.tree {
            "/p/nested.json"
        } else {
            "/p/nested.txt"
        }
    }

    /// The edit at the call line nearest the middle and the one taking
    /// it back.
    fn edits(self, text: &Rope) -> (Edit, Edit) {
        let line = middle_call(text);
        let end = text.line_to_char(line + 1) - 1;
        let paste = NESTED_LINE.repeat(10);
        match self.kind {
            Kind::Char => (Edit::insert(end, "x"), Edit::delete(end, end + 1)),
            Kind::Backspace => (Edit::delete(end - 1, end), Edit::insert(end - 1, ",")),
            Kind::Newline => (Edit::insert(end, "\n"), Edit::delete(end, end + 1)),
            Kind::Paste => {
                let at = end + 1;
                let len = paste.chars().count();
                (Edit::insert(at, paste), Edit::delete(at, at + len))
            }
        }
    }
}

fn middle_call(text: &Rope) -> usize {
    (text.len_lines() / 2..text.len_lines())
        .find(|&line| text.line(line).to_string().trim() == NESTED_LINE.trim())
        .expect("a call line")
}

/// An editor on `case`'s document with a 4K view, its cursor at the
/// edit, one frame drawn; the edit and the one taking it back.
fn edit_setup(case: &str) -> (Editor, TextSystem, Compositor, Edit, Edit) {
    let case = EditCase::parse(case);
    let mut editor = editor_at(&case.text(), case.path());
    let mut text = text_system();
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
    let document = editor.focused_document().text().clone();
    let (forward, back) = case.edits(&document);
    editor
        .set_selection(view, Selection::point(forward.to))
        .expect("moved");
    black_box(compositor.frame(&editor, &mut text, INPUT));
    (editor, text, compositor, forward, back)
}

/// `edit` through `Editor::apply`, the parse it asks for left out.
fn apply_edit(editor: &mut Editor, edit: &Edit) {
    let view = editor.focused();
    let len = editor.focused_document().text().len_chars();
    let changes = ChangeSet::from_edits(len, [edit.clone()]).expect("an edit");
    editor
        .apply(view, &Transaction::new(changes), Instant::now())
        .expect("applied");
    let _ = editor.take_requests();
}

/// One editor key and its reverse of `case`, with a 4K frame after
/// each when `frames`.
fn code_blocks_edit(bencher: Bencher, case: &str, frames: bool) {
    let (mut editor, mut text, mut compositor, forward, back) = edit_setup(case);
    bencher.bench_local(|| {
        apply_edit(&mut editor, &forward);
        if frames {
            black_box(compositor.frame(&editor, &mut text, INPUT));
        }
        apply_edit(&mut editor, &back);
        if frames {
            black_box(compositor.frame(&editor, &mut text, INPUT));
        }
    });
}

/// The editor's key and its reverse, with no frame: the follow builds
/// the edges the keys drop.
#[divan::bench(args = EDIT_CASES, sample_count = 30)]
fn code_blocks_edit_key(bencher: Bencher, case: &str) {
    code_blocks_edit(bencher, case, false);
}

/// The editor's key and its reverse, a 4K frame after each.
#[divan::bench(args = EDIT_CASES, sample_count = 30)]
fn code_blocks_edit_frame(bencher: Bencher, case: &str) {
    code_blocks_edit(bencher, case, true);
}

/// `edit` through `Editor::apply` and the tree the parse it asks for
/// gives, with the bytes that tree changed.
fn parsed_after(editor: &mut Editor, edit: &Edit) -> (Tree, Vec<std::ops::Range<usize>>) {
    let view = editor.focused();
    let len = editor.focused_document().text().len_chars();
    let edits = ChangeSet::from_edits(len, [edit.clone()]).expect("an edit");
    editor
        .apply(view, &Transaction::new(edits), Instant::now())
        .expect("applied");
    let (document, version, grammar, text, old) = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::Parse {
                document,
                version,
                grammar,
                text,
                old,
            } => Some((document, version, grammar, text, old)),
            _ => None,
        })
        .expect("a parse");
    let old = old.expect("an old tree");
    let tree = querion_syntax::parse(grammar, &text, Some(&old)).expect("a tree");
    let changed = querion_syntax::changed_bytes(&old, &tree);
    let _ = editor.parse_result(document, version, tree.clone(), Some(changed.clone()));
    (tree, changed)
}

/// The editor's key, the new tree it asks for given back and a 4K
/// frame, then the same for its reverse. The trees are parsed once
/// beforehand, as parses run off the frame, and the ones they replace
/// are freed outside the timing.
#[divan::bench(args = TREE_CASES, sample_count = 30)]
fn code_blocks_edit_parse(bencher: Bencher, case: &str) {
    let (mut editor, mut text, mut compositor, forward, back) = edit_setup(case);
    let (forward_tree, forward_changed) = parsed_after(&mut editor, &forward);
    let (back_tree, back_changed) = parsed_after(&mut editor, &back);
    black_box(compositor.frame(&editor, &mut text, INPUT));
    let reparse = |editor: &mut Editor, tree: Tree, changed: &[std::ops::Range<usize>]| {
        let document = editor.focused_view().document();
        let version = editor.focused_document().version();
        editor
            .parse_result(document, version, tree, Some(changed.to_vec()))
            .expect("taken")
    };
    bencher
        .with_inputs(|| (forward_tree.clone(), back_tree.clone()))
        .bench_local_values(|(forward_tree, back_tree)| {
            apply_edit(&mut editor, &forward);
            let first = reparse(&mut editor, forward_tree, &forward_changed);
            black_box(compositor.frame(&editor, &mut text, INPUT));
            apply_edit(&mut editor, &back);
            let second = reparse(&mut editor, back_tree, &back_changed);
            black_box(compositor.frame(&editor, &mut text, INPUT));
            (first, second)
        });
}
