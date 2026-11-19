//! 4K compositor frames of highlighted Rust as a cursor blink redraws
//! them: one view against two side by side at different lines, one
//! cursor against 10 000 spread over the document or kept off screen,
//! a 4 KiB first line drawn from its start against scrolled 2000 px
//! into it, one wheel notch over a 100 000-line file of long lines
//! with soft wrap off against on, and a Rust file nested six deep with
//! code blocks off against on, drawn as is and after a typed key in the
//! middle of 100 000 lines. Then code block edges across one edit (a
//! char typed, a backspace, a line break, 10 lines pasted) in that Rust
//! and in the same blocks as plain text, at 1 000, 20 000 and 200 000
//! lines: the editor's key and frame, and change 163's candidates for
//! keeping the edges, key, frame and new tree apart.

#![allow(clippy::expect_used)]

#[allow(dead_code)]
#[path = "research/edges.rs"]
mod edges;

use std::path::PathBuf;
use std::time::Instant;

use divan::{Bencher, black_box};
use glyph_core::{ChangeSet, Edit, Range, Rope, Selection, Transaction};
use glyph_editor::{Axis, Editor, Invocation, Measure, Mode, Request};
use glyph_render::{TextSettings, TextSystem};
use glyph_ui::{Compositor, FrameInput, Minibuffer, Panes, TabBar, Theme, Viewport};

const SOURCE: &str = include_str!("../../glyph-editor/src/editor.rs");
const DOCUMENT_LINES: usize = 20_000;
const SECOND_TOP: usize = 2_000;
const OFF_SCREEN: usize = 1_000;
const LONG_LINE: usize = 4096;
const SCROLLED: f32 = 2000.0;
const WRAPPED_LINES: usize = 100_000;
const WRAPPED_LINE: &str = "lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua ut enim ad minim veniam quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur";
const NOTCH: isize = 3;
const NESTED_LINES: usize = 100_000;
const NESTED_HEAD: &str = "    impl S {\n        fn f(&self) {\n            if self.a {\n                match self.b {\n                    _ => {\n";
const NESTED_LINE: &str = "                        call(1, 2);\n";
const NESTED_TAIL: &str =
    "                    }\n                }\n            }\n        }\n    }\n";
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

/// A Rust document open and parsed in the only view.
fn editor() -> Editor {
    editor_of(&document())
}

fn editor_of(text: &str) -> Editor {
    editor_at(text, "/p/src/editor.rs")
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
            let tree = glyph_syntax::parse(grammar, &text, old.as_ref()).expect("a tree");
            let changed = old
                .as_ref()
                .map(|old| glyph_syntax::changed_bytes(old, &tree));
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

/// A 4 KiB line of Rust over the document, the view at its start, then
/// scrolled 2000 px into it.
#[divan::bench(args = [false, true])]
fn long_line_4k(bencher: Bencher, scrolled: bool) {
    let line: String = "let value = call(1, \"two\"); "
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

/// About `lines` lines of Rust in one module, six blocks deep on every
/// screen.
fn nested(lines: usize) -> String {
    let mut text = String::from("mod m {\n");
    let chunk = format!(
        "{NESTED_HEAD}{}{NESTED_TAIL}",
        NESTED_LINE.repeat(NESTED_BODY)
    );
    let per_chunk = chunk.lines().count();
    for _ in 0..lines / per_chunk {
        text.push_str(&chunk);
    }
    text.push_str("}\n");
    text
}

/// A screen of the nested Rust file with code blocks off, then on.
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
    "rust/char/1k",
    "rust/char/20k",
    "rust/char/200k",
    "rust/backspace/1k",
    "rust/backspace/20k",
    "rust/backspace/200k",
    "rust/newline/1k",
    "rust/newline/20k",
    "rust/newline/200k",
    "rust/paste/1k",
    "rust/paste/20k",
    "rust/paste/200k",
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

const RUST_CASES: [&str; 12] = [
    "rust/char/1k",
    "rust/char/20k",
    "rust/char/200k",
    "rust/backspace/1k",
    "rust/backspace/20k",
    "rust/backspace/200k",
    "rust/newline/1k",
    "rust/newline/20k",
    "rust/newline/200k",
    "rust/paste/1k",
    "rust/paste/20k",
    "rust/paste/200k",
];

const PLAIN_CASES: [&str; 12] = [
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

/// Rows a 4K view shows, as the model walks them.
const SCREEN: usize = 100;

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
        let tree = parts.next() == Some("rust");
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

    /// The nested Rust, or its blocks dedented out of the module as
    /// plain text, so lines at indent zero come every block.
    fn text(self) -> String {
        let rust = nested(self.lines);
        if self.tree {
            return rust;
        }
        let mut plain = String::with_capacity(rust.len());
        for line in rust
            .lines()
            .filter(|line| *line != "mod m {" && *line != "}")
        {
            plain.push_str(line.strip_prefix("    ").unwrap_or(line));
            plain.push('\n');
        }
        plain
    }

    const fn path(self) -> &'static str {
        if self.tree {
            "/p/src/nested.rs"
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
            Kind::Backspace => (Edit::delete(end - 1, end), Edit::insert(end - 1, ";")),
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

/// One editor key and its reverse of `case`, with a 4K frame after
/// each when `frames`.
fn code_blocks_edit(bencher: Bencher, case: &str, frames: bool) {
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
    let at = forward.to;
    editor
        .set_selection(view, Selection::point(at))
        .expect("moved");
    black_box(compositor.frame(&editor, &mut text, INPUT));
    let apply = |editor: &mut Editor, edit: &Edit| {
        let len = editor.focused_document().text().len_chars();
        let changes = ChangeSet::from_edits(len, [edit.clone()]).expect("an edit");
        editor
            .apply(view, &Transaction::new(changes), Instant::now())
            .expect("applied");
        let _ = editor.take_requests();
    };
    bencher.bench_local(|| {
        apply(&mut editor, &forward);
        if frames {
            black_box(compositor.frame(&editor, &mut text, INPUT));
        }
        apply(&mut editor, &back);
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

thread_local! {
    static BASES: std::cell::RefCell<Vec<((bool, usize), edges::Doc)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The document of `case` with its tree, parsed once per size.
fn base(case: EditCase) -> edges::Doc {
    BASES.with_borrow_mut(|bases| {
        if let Some((_, doc)) = bases
            .iter()
            .find(|(key, _)| *key == (case.tree, case.lines))
        {
            return doc.clone();
        }
        let text = Rope::from_str(&case.text());
        let syntax = case.tree.then(|| {
            let grammar = glyph_syntax::Grammar::from_name("rust").expect("rust");
            let mut syntax = glyph_syntax::Syntax::new(grammar);
            syntax.set_tree(glyph_syntax::parse(grammar, &text, None).expect("a tree"));
            syntax
        });
        let doc = edges::Doc {
            text,
            syntax,
            tab_width: 4,
        };
        bases.push(((case.tree, case.lines), doc.clone()));
        doc
    })
}

/// One document's edges under a candidate with a 4K screen around the
/// call line nearest the middle.
#[derive(Clone)]
struct Edging {
    doc: edges::Doc,
    edges: edges::Edges,
    edit: Edit,
    top: usize,
}

impl Edging {
    fn new(case: &str, candidate: edges::Candidate) -> Self {
        let case = EditCase::parse(case);
        let doc = base(case);
        let (edit, _) = case.edits(&doc.text);
        let top = middle_call(&doc.text) - SCREEN / 2;
        let mut edging = Self {
            doc,
            edges: edges::Edges::new(candidate),
            edit,
            top,
        };
        edging.frame();
        edging
    }

    /// The edit with the tree edited, then the follow's walk over the
    /// screen.
    fn key(&mut self) {
        let before = self.doc.text.clone();
        let changes =
            ChangeSet::from_edits(before.len_chars(), [self.edit.clone()]).expect("an edit");
        if let Some(syntax) = &mut self.doc.syntax {
            syntax.edit(&glyph_syntax::input_edits(&changes, &before));
        }
        changes.apply(&mut self.doc.text).expect("applied");
        let lines = edges::Lines::of(&self.edit, &before);
        self.edges.edited(&before, &self.doc, lines);
        for line in self.top..self.top + SCREEN {
            black_box(self.edges.at(&self.doc, line));
        }
    }

    /// The blocks a frame tints and the gaps of its rows.
    fn frame(&mut self) {
        black_box(
            self.edges
                .blocks(&self.doc, self.top - 1..self.top + SCREEN),
        );
        for line in self.top..self.top + SCREEN {
            black_box(self.edges.at(&self.doc, line));
        }
    }

    /// The tree parsed after the key and the bytes it changed.
    fn parsed(&self) -> (glyph_syntax::Tree, Vec<std::ops::Range<usize>>) {
        let syntax = self.doc.syntax.as_ref().expect("a grammar");
        let old = syntax.tree().expect("a tree");
        let grammar = syntax.grammar();
        let new = glyph_syntax::parse(grammar, &self.doc.text, Some(old)).expect("a tree");
        let changed = glyph_syntax::changed_bytes(old, &new);
        (new, changed)
    }
}

fn edges_key(bencher: Bencher, case: &str, candidate: edges::Candidate) {
    let edging = Edging::new(case, candidate);
    bencher
        .with_inputs(|| edging.clone())
        .bench_local_values(|mut edging| {
            edging.key();
            edging
        });
}

fn edges_frame(bencher: Bencher, case: &str, candidate: edges::Candidate) {
    let mut edging = Edging::new(case, candidate);
    edging.key();
    bencher
        .with_inputs(|| edging.clone())
        .bench_local_values(|mut edging| {
            edging.frame();
            edging
        });
}

fn edges_parse(bencher: Bencher, case: &str, candidate: edges::Candidate) {
    let mut edging = Edging::new(case, candidate);
    edging.key();
    edging.frame();
    let (tree, changed) = edging.parsed();
    bencher
        .with_inputs(|| (edging.clone(), tree.clone()))
        .bench_local_values(|(mut edging, tree)| {
            if let Some(syntax) = &mut edging.doc.syntax {
                syntax.set_tree(tree);
            }
            edging.edges.reparsed(&edging.doc, &changed);
            edging.frame();
            edging
        });
}

/// (a) The edit drops every chunk; the follow rebuilds the screen's.
#[divan::bench(args = EDIT_CASES)]
fn edges_a_key(bencher: Bencher, case: &str) {
    edges_key(bencher, case, edges::Candidate::Now);
}

/// (b) Chunks mapped through the edit, those it may change rebuilt.
#[divan::bench(args = EDIT_CASES)]
fn edges_b_key(bencher: Bencher, case: &str) {
    edges_key(bencher, case, edges::Candidate::Mapped);
}

/// (c) As (b), each line's indent kept; differs from (b) without a
/// tree only.
#[divan::bench(args = PLAIN_CASES)]
fn edges_c_key(bencher: Bencher, case: &str) {
    edges_key(bencher, case, edges::Candidate::Indents);
}

/// (d) As (b), the edited chunk kept stale until the new tree; differs
/// from (a) with a tree only.
#[divan::bench(args = RUST_CASES)]
fn edges_d_key(bencher: Bencher, case: &str) {
    edges_key(bencher, case, edges::Candidate::TreeKept);
}

/// The frame after (a)'s key.
#[divan::bench(args = EDIT_CASES)]
fn edges_a_frame(bencher: Bencher, case: &str) {
    edges_frame(bencher, case, edges::Candidate::Now);
}

#[divan::bench(args = EDIT_CASES)]
fn edges_b_frame(bencher: Bencher, case: &str) {
    edges_frame(bencher, case, edges::Candidate::Mapped);
}

#[divan::bench(args = PLAIN_CASES)]
fn edges_c_frame(bencher: Bencher, case: &str) {
    edges_frame(bencher, case, edges::Candidate::Indents);
}

#[divan::bench(args = RUST_CASES)]
fn edges_d_frame(bencher: Bencher, case: &str) {
    edges_frame(bencher, case, edges::Candidate::TreeKept);
}

/// The new tree after the key and its frame: the chunks it changed
/// dropped, then the frame.
#[divan::bench(args = RUST_CASES)]
fn edges_a_parse(bencher: Bencher, case: &str) {
    edges_parse(bencher, case, edges::Candidate::Now);
}

#[divan::bench(args = RUST_CASES)]
fn edges_b_parse(bencher: Bencher, case: &str) {
    edges_parse(bencher, case, edges::Candidate::Mapped);
}

#[divan::bench(args = RUST_CASES)]
fn edges_d_parse(bencher: Bencher, case: &str) {
    edges_parse(bencher, case, edges::Candidate::TreeKept);
}
