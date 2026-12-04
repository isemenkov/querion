#![allow(clippy::expect_used)]

use std::collections::BTreeSet;
use std::hint::black_box;

use divan::Bencher;
use querion_core::Rope;
use querion_editor::Editor;
use querion_editor::symbols::{Outline, SymbolNode, SymbolSource};
use querion_syntax::{Grammar, parse, symbols};

/// Valid Rust, repeated to `LINES` lines.
const SOURCE: &str = include_str!("../../querion-editor/src/editor.rs");
const LINES: usize = 10_000;
const SYMBOLS: usize = 5_000;

fn main() {
    divan::main();
}

fn rust_lines() -> Rope {
    let mut rope = Rope::new();
    while rope.len_lines() < LINES {
        rope.insert(rope.len_chars(), SOURCE);
    }
    rope
}

/// The Tree-sitter outline of a 10 000-line Rust file, its tree parsed
/// before.
#[divan::bench(sample_count = 20)]
fn syntax_outline(bencher: Bencher) {
    let rope = rust_lines();
    let tree = parse(Grammar::Rust, &rope, None).expect("a tree");
    bencher.bench(|| symbols(Grammar::Rust, black_box(&tree), black_box(&rope)));
}

/// 100 modules of 49 functions each, one symbol per line.
fn nodes() -> (Vec<SymbolNode>, Rope) {
    let mut line = 0;
    let mut node = |name: String, kind: u32, children: Vec<SymbolNode>| {
        let at = line * 4;
        line += 1;
        SymbolNode {
            name,
            kind,
            detail: Some("fn(&mut self, name: &str) -> Result<()>".to_owned()),
            deprecated: false,
            range: (at, at + 3),
            selection: (at, at + 1),
            children,
        }
    };
    let modules = SYMBOLS / 50;
    let nodes = (0..modules)
        .map(|m| {
            let children = (0..49)
                .map(|f| node(format!("run_task_{m}_{f}"), 12, Vec::new()))
                .collect();
            node(format!("module_{m}"), 2, children)
        })
        .collect();
    (nodes, Rope::from_str(&"abc\n".repeat(SYMBOLS + 1)))
}

fn outline() -> Outline {
    Outline::new(Editor::new().focused_view().document(), BTreeSet::new())
}

/// 5 000 symbols flattened and drawn as rows.
#[divan::bench(sample_count = 50)]
fn outline_rows(bencher: Bencher) {
    let (nodes, text) = nodes();
    bencher.bench_local(|| {
        let mut outline = outline();
        outline.set_symbols(
            black_box(nodes.clone()),
            SymbolSource::Lsp,
            text.slice(..),
            1,
        );
        outline.refresh("");
        outline.items()
    });
}

/// One query over 5 000 symbols: ranked, ancestors kept, drawn as rows.
#[divan::bench(sample_count = 50, args = ["r", "task_7", "@fn 42"])]
fn outline_query(bencher: Bencher, query: &str) {
    let (nodes, text) = nodes();
    let mut outline = outline();
    outline.set_symbols(nodes, SymbolSource::Lsp, text.slice(..), 1);
    bencher.bench_local(|| {
        outline.refresh(black_box(query));
        outline.items()
    });
}
