#![allow(clippy::expect_used)]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::hint::black_box;

use divan::Bencher;
use querion_core::Rope;
use querion_editor::Editor;
use querion_editor::symbols::{Outline, SymbolNode};
use querion_syntax::{Grammar, parse, symbols};

const LINES: usize = 10_000;
const SYMBOLS: usize = 5_000;

fn main() {
    divan::main();
}

/// A JSON object of nested records, one key per line, to `LINES` lines.
fn json_lines() -> Rope {
    let mut text = String::from("{\n");
    let mut n = 0;
    while text.lines().count() < LINES {
        let _ = write!(
            text,
            "  \"record_{n}\": {{\n    \"id\": {n},\n    \"name\": \"r{n}\",\n    \"tags\": [\"a\", \"b\"],\n    \"owner\": {{\n      \"id\": 7,\n      \"active\": true\n    }}\n  }},\n"
        );
        n += 1;
    }
    text.push_str("  \"last\": null\n}\n");
    Rope::from_str(&text)
}

/// The Tree-sitter outline of a 10 000-line JSON file, its tree parsed
/// before.
#[divan::bench(sample_count = 20)]
fn syntax_outline(bencher: Bencher) {
    let rope = json_lines();
    let tree = parse(Grammar::Json, &rope, None).expect("a tree");
    bencher.bench(|| symbols(Grammar::Json, black_box(&tree), black_box(&rope)));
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
        outline.set_symbols(black_box(nodes.clone()), text.slice(..), 1);
        outline.refresh("");
        outline.items()
    });
}

/// One query over 5 000 symbols: ranked, ancestors kept, drawn as rows.
#[divan::bench(sample_count = 50, args = ["r", "task_7", "@fn 42"])]
fn outline_query(bencher: Bencher, query: &str) {
    let (nodes, text) = nodes();
    let mut outline = outline();
    outline.set_symbols(nodes, text.slice(..), 1);
    bencher.bench_local(|| {
        outline.refresh(black_box(query));
        outline.items()
    });
}
