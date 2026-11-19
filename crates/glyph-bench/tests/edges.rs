#![allow(clippy::expect_used)]

#[allow(dead_code)]
#[path = "../benches/research/edges.rs"]
mod edges;

use std::fmt::Write as _;
use std::path::PathBuf;

use edges::{Candidate, Doc, Edges, Lines};
use glyph_core::{ChangeSet, Edit, Rope};
use glyph_editor::{Editor, MAX_GAP, Request, Top};
use glyph_syntax::{Grammar, Syntax};

/// (a) first, as the others are held to it.
const CANDIDATES: [Candidate; 4] = [
    Candidate::Now,
    Candidate::Mapped,
    Candidate::Indents,
    Candidate::TreeKept,
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % (n.max(1) as u64)).unwrap_or(0)
    }
}

/// About `lines` lines of braces, `end` and colon blocks up to four
/// deep, with blank lines and `} else {` among them, often back at the top.
fn program(rng: &mut Rng, lines: usize) -> String {
    let mut out = String::new();
    let mut open: Vec<&str> = Vec::new();
    for _ in 0..lines {
        let pad = "    ".repeat(open.len());
        let roll = rng.below(20);
        if roll < 4 && open.len() < 4 {
            let (head, close) = [
                ("fn f() {", "}"),
                ("do", "end"),
                ("block:", ""),
                ("if a {", "}"),
            ][rng.below(4)];
            let _ = writeln!(out, "{pad}{head}");
            open.push(close);
        } else if roll < 9 && !open.is_empty() {
            let close = open.pop().unwrap_or_default();
            let pad = "    ".repeat(open.len());
            if close == "}" && rng.below(3) == 0 {
                let _ = writeln!(out, "{pad}}} else {{");
                open.push("}");
            } else if !close.is_empty() {
                let _ = writeln!(out, "{pad}{close}");
            }
        } else if roll < 10 {
            out.push('\n');
        } else {
            let _ = writeln!(out, "{pad}call(1, 2);");
        }
    }
    while let Some(close) = open.pop() {
        if !close.is_empty() {
            let _ = writeln!(out, "{}{close}", "    ".repeat(open.len()));
        }
    }
    out
}

fn paste(rng: &mut Rng) -> String {
    (0..10)
        .map(|_| {
            let pad = " ".repeat(rng.below(5) * 2);
            match rng.below(4) {
                0 => format!("{pad}if b {{\n"),
                1 => format!("{pad}}}\n"),
                2 => "\n".to_owned(),
                _ => format!("{pad}call(3);\n"),
            }
        })
        .collect()
}

fn random_edit(rng: &mut Rng, text: &Rope) -> Edit {
    let line = rng.below(text.len_lines());
    let start = text.line_to_char(line);
    let body = text.line(line).chars().take_while(|&c| c != '\n').count();
    let end = start + body;
    let next = (end + 1).min(text.len_chars());
    match rng.below(9) {
        0 => Edit::insert(end, "x"),
        1 if body > 0 => Edit::delete(end - 1, end),
        2 => Edit::insert(end, "\n"),
        3 => Edit::insert(start, paste(rng)),
        4 if next > start => Edit::delete(start, next),
        5 => Edit::insert(start, "  "),
        6 if text.char(start.min(text.len_chars().saturating_sub(1))) == ' ' && body > 0 => {
            Edit::delete(start, start + 1)
        }
        7 => Edit::insert(start, "}\n"),
        8 => Edit::insert(end, " {"),
        _ => Edit::insert(end, ";"),
    }
}

fn rust() -> Grammar {
    Grammar::from_name("rust").expect("rust")
}

fn doc(text: &str, tree: bool) -> Doc {
    let text = Rope::from_str(text);
    let syntax = tree.then(|| {
        let mut syntax = Syntax::new(rust());
        syntax.set_tree(glyph_syntax::parse(rust(), &text, None).expect("a tree"));
        syntax
    });
    Doc {
        text,
        syntax,
        tab_width: 4,
    }
}

/// Applies `edit` to `doc`, its tree edited as the editor edits it.
fn apply(doc: &mut Doc, edit: &Edit) -> (Rope, Lines) {
    let before = doc.text.clone();
    let changes = ChangeSet::from_edits(before.len_chars(), [edit.clone()]).expect("an edit");
    if let Some(syntax) = &mut doc.syntax {
        syntax.edit(&glyph_syntax::input_edits(&changes, &before));
    }
    changes.apply(&mut doc.text).expect("applied");
    let lines = Lines::of(edit, &before);
    (before, lines)
}

fn reparse(doc: &mut Doc) -> Vec<std::ops::Range<usize>> {
    let Some(syntax) = &mut doc.syntax else {
        return Vec::new();
    };
    let old = syntax.tree().cloned().expect("a tree");
    let new = glyph_syntax::parse(rust(), &doc.text, Some(&old)).expect("a tree");
    let changed = glyph_syntax::changed_bytes(&old, &new);
    syntax.set_tree(new);
    changed
}

fn editor(text: &str, path: &str) -> Editor {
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
            assert!(
                editor.parse_result(document, version, tree, None).is_ok(),
                "parse taken"
            );
        }
    }
    editor
}

/// The gap `ViewRows::gap` makes of `at`'s answer on a line without
/// virtual rows.
fn gap((ends, siblings, starts): (usize, bool, usize)) -> (usize, usize, usize) {
    let ends = ends.min(MAX_GAP - starts.min(1));
    let starts = starts.min(MAX_GAP - ends);
    (
        ends,
        usize::from(siblings && ends > 0 && starts > 0),
        starts,
    )
}

#[test]
fn edges_as_now_match_the_editor() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let text = program(&mut rng, 700);
    for (tree, path) in [(true, "/p/a.rs"), (false, "/p/a.txt")] {
        let editor = editor(&text, path);
        let view = editor.focused();
        let rows = editor.view_rows(view).expect("rows");
        let doc = doc(&text, tree);
        let mut edges = Edges::new(Candidate::Now);
        for line in 0..doc.text.len_lines() {
            assert_eq!(
                gap(edges.at(&doc, line)),
                rows.gap(Top::line(line)),
                "line {line}, tree {tree}"
            );
        }
        for start in (0..doc.text.len_lines()).step_by(37) {
            let window = start..start + 60;
            let shown: Vec<_> = editor
                .code_blocks(view, window.clone())
                .blocks
                .iter()
                .map(|block| (block.lines.clone(), block.depth, block.indent))
                .collect();
            assert_eq!(
                edges.blocks(&doc, window),
                shown,
                "from {start}, tree {tree}"
            );
        }
    }
}

type Expected = (Vec<(usize, bool, usize)>, Vec<Vec<edges::Block>>);

/// Every line's edges and some windows' blocks, built afresh.
fn fresh(doc: &Doc) -> Expected {
    let mut fresh = Edges::new(Candidate::Now);
    let lines = (0..doc.text.len_lines())
        .map(|line| fresh.at(doc, line))
        .collect();
    let blocks = (0..doc.text.len_lines())
        .step_by(29)
        .map(|start| fresh.blocks(doc, start..start + 50))
        .collect();
    (lines, blocks)
}

fn assert_fresh(edges: &mut Edges, doc: &Doc, expected: &Expected, at: &str) {
    for (line, want) in expected.0.iter().enumerate() {
        assert_eq!(edges.at(doc, line), *want, "line {line}, {at}");
    }
    for (start, want) in (0..doc.text.len_lines()).step_by(29).zip(&expected.1) {
        assert_eq!(
            &edges.blocks(doc, start..start + 50),
            want,
            "from {start}, {at}"
        );
    }
}

/// The lines a screen around `line` and one far from it read.
fn touch(edges: &mut Edges, doc: &Doc, line: usize, far: usize) {
    let len = doc.text.len_lines();
    for at in line.saturating_sub(50).min(len)..(line + 50).min(len) {
        edges.at(doc, at);
    }
    for at in far.min(len)..(far + 50).min(len) {
        edges.at(doc, at);
    }
    edges.blocks(doc, line.saturating_sub(50)..line + 50);
}

fn edit_walk(tree: bool, seed: u64) {
    let mut rng = Rng(seed);
    let text = program(&mut rng, 300);
    let mut doc = doc(&text, tree);
    let mut all: Vec<Edges> = CANDIDATES.iter().map(|&c| Edges::new(c)).collect();
    for edges in &mut all {
        touch(edges, &doc, 150, 0);
    }
    let mut pending = 0;
    for step in 0..100 {
        let edit = random_edit(&mut rng, &doc.text);
        let (before, lines) = apply(&mut doc, &edit);
        let far = rng.below(doc.text.len_lines());
        for edges in &mut all {
            edges.edited(&before, &doc, lines);
            touch(edges, &doc, lines.start, far);
        }
        let expected = fresh(&doc);
        for (edges, candidate) in all.iter_mut().zip(CANDIDATES).skip(1) {
            if candidate != Candidate::TreeKept || !tree {
                let at = format!("{candidate:?} after edit {step} {edit:?}");
                assert_fresh(edges, &doc, &expected, &at);
            }
        }
        pending += 1;
        if tree && (pending >= 3 || rng.below(2) == 0) {
            pending = 0;
            let changed = reparse(&mut doc);
            let expected = fresh(&doc);
            for (edges, candidate) in all.iter_mut().zip(CANDIDATES).skip(1) {
                edges.reparsed(&doc, &changed);
                let at = format!("{candidate:?} after parse {step}");
                assert_fresh(edges, &doc, &expected, &at);
            }
        }
    }
}

#[test]
fn kept_edges_match_fresh_ones_with_a_tree() {
    for seed in 1u64..=3 {
        edit_walk(true, seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
    }
}

#[test]
fn kept_edges_match_fresh_ones_by_indentation() {
    for seed in 1u64..=3 {
        edit_walk(false, seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
    }
}
