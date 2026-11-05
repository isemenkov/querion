#![allow(clippy::expect_used)]

use std::hint::black_box;
use std::sync::{Arc, Mutex, PoisonError};

use divan::Bencher;
use divan::counter::BytesCount;
use glyph_core::{ChangeSet, Edit, Rope};
use glyph_syntax::{Grammar, HIGHLIGHT_LINE_LIMIT, Syntax, Tree, highlights, input_edits, parse};

/// Rust source repeated to the input sizes; every copy is valid Rust.
const SOURCE: &str = include_str!("../../glyph-editor/src/editor.rs");
const INPUTS: [&str; 2] = ["rust_1m", "rust_100m"];
const VISIBLE_LINES: usize = 200;

fn main() {
    divan::main();
}

fn target_bytes(name: &str) -> usize {
    match name {
        "rust_1m" => 1_000_000,
        "rust_100m" => 100_000_000,
        _ => panic!("unknown input {name}"),
    }
}

type Parsed = (String, Arc<Rope>, Arc<Tree>);

static SLOT: Mutex<Option<Parsed>> = Mutex::new(None);

/// The input's text and its first parse, kept for the next bench on it.
fn parsed(name: &str) -> (Arc<Rope>, Arc<Tree>) {
    let mut slot = SLOT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((held, rope, tree)) = slot.as_ref()
        && held == name
    {
        return (Arc::clone(rope), Arc::clone(tree));
    }
    *slot = None;
    let rope = Arc::new(rope_of(name));
    let tree = parse(Grammar::Rust, &rope, None).expect("a tree");
    assert!(!tree.has_error(), "{name}: parse errors");
    let tree = Arc::new(tree);
    *slot = Some((name.to_owned(), Arc::clone(&rope), Arc::clone(&tree)));
    (rope, tree)
}

fn rope_of(name: &str) -> Rope {
    let target = target_bytes(name);
    let mut rope = Rope::new();
    while rope.len_bytes() < target {
        rope.insert(rope.len_chars(), SOURCE);
    }
    rope
}

/// One `x` typed into the identifier on the middle line.
fn one_char(rope: &Rope) -> ChangeSet {
    let middle = rope.len_lines() / 2;
    let line = (middle..rope.len_lines())
        .find(|&line| rope.line(line).to_string().contains("let "))
        .expect("a let line");
    let at = rope.line_to_char(line) + rope.line(line).to_string().find("let ").expect("let") + 4;
    ChangeSet::from_edits(rope.len_chars(), [Edit::insert(at, "x")]).expect("an edit")
}

#[divan::bench(args = INPUTS, sample_count = 5, sample_size = 1)]
fn first_parse(bencher: Bencher, input: &str) {
    let rope = rope_of(input);
    bencher
        .counter(BytesCount::new(rope.len_bytes()))
        .bench(|| parse(Grammar::Rust, black_box(&rope), None));
}

#[divan::bench(args = INPUTS, sample_count = 20, sample_size = 1)]
fn reparse_after_one_char(bencher: Bencher, input: &str) {
    let (rope, tree) = parsed(input);
    let changes = one_char(&rope);
    let mut after = (*rope).clone();
    changes.apply(&mut after).expect("applies");
    let edits = input_edits(&changes, &rope);
    bencher
        .with_inputs(|| {
            let mut syntax = Syntax::new(Grammar::Rust);
            syntax.set_tree((*tree).clone());
            syntax.edit(&edits);
            syntax
        })
        .bench_values(|syntax| parse(Grammar::Rust, black_box(&after), syntax.tree()));
}

#[divan::bench(args = INPUTS, sample_count = 20, sample_size = 1)]
fn input_edits_one_char(bencher: Bencher, input: &str) {
    let (rope, _) = parsed(input);
    let changes = one_char(&rope);
    bencher.bench(|| input_edits(black_box(&changes), &rope));
}

#[divan::bench(args = INPUTS)]
fn highlight_visible_lines(bencher: Bencher, input: &str) {
    let (rope, tree) = parsed(input);
    let mut syntax = Syntax::new(Grammar::Rust);
    syntax.set_tree((*tree).clone());
    let top = rope.len_lines() / 2;
    let bytes = rope.line_to_byte(top)..rope.line_to_byte(top + VISIBLE_LINES);
    bencher
        .counter(BytesCount::new(bytes.len()))
        .bench(|| highlights(&syntax, &rope, black_box(bytes.clone())));
}

#[divan::bench(args = [1024, 4096, HIGHLIGHT_LINE_LIMIT, 65536])]
fn highlight_one_long_line(bencher: Bencher, bytes: usize) {
    let line: String = "let a = f(b, \"c\", 1);".repeat(bytes / 21 + 1)[..bytes].to_owned();
    let source = format!("fn main() {{ {line} }}\n");
    let rope = Rope::from_str(&source);
    let mut syntax = Syntax::new(Grammar::Rust);
    syntax.set_tree(parse(Grammar::Rust, &rope, None).expect("a tree"));
    bencher
        .counter(BytesCount::new(source.len()))
        .bench(|| highlights(&syntax, &rope, 0..source.len()));
}
