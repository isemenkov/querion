#![allow(clippy::expect_used)]

use std::hint::black_box;
use std::path::PathBuf;

use divan::Bencher;
use glyph_core::Rope;
use glyph_editor::{Cell, CellStyle, Item, Items, PickerKind, RANK_CAP, Target, picker};
use glyph_syntax::{Grammar, Syntax, parse};

const FILES: usize = 100_000;
/// Rust source repeated to 1 MiB, the most a preview parses.
const SOURCE: &str = include_str!("../../glyph-editor/src/editor.rs");
const PREVIEW: usize = 1024 * 1024;

fn main() {
    divan::main();
}

fn path(n: usize) -> String {
    format!("crates/crate{}/src/module{}/file_{n}.rs", n % 97, n % 1009)
}

/// File rows: one matched cell each.
fn files() -> Items {
    (0..FILES)
        .map(|n| {
            Item::new(
                [Cell::matched(path(n))],
                Target::Path(PathBuf::from(path(n))),
            )
        })
        .collect()
}

/// Spot rows: the place and the line's text, both matched, so the
/// haystack joins them.
fn spots() -> Items {
    (0..FILES)
        .map(|n| {
            Item::new(
                [
                    Cell::matched(format!("{}:{}:1", path(n), n % 500)),
                    Cell::new("let value = compute(input);", CellStyle::Dim, true),
                ],
                Target::Path(PathBuf::from(path(n))),
            )
        })
        .collect()
}

fn kind() -> PickerKind {
    PickerKind::Files {
        root: PathBuf::from("/r"),
    }
}

#[divan::bench(args = ["file", "mod5fil"])]
fn rank_one_cell(bencher: Bencher, query: &str) {
    let items = files();
    bencher.bench(|| black_box(picker::rank(&items, query, &kind(), RANK_CAP)));
}

#[divan::bench(args = ["file", "mod5fil"])]
fn rank_two_cells(bencher: Bencher, query: &str) {
    let items = spots();
    bencher.bench(|| black_box(picker::rank(&items, query, &PickerKind::Jumps, RANK_CAP)));
}

/// What the preview job does with a 1 MiB Rust file once read: decode
/// and parse.
#[divan::bench]
fn preview_parse_1m(bencher: Bencher) {
    let mut text = String::new();
    while text.len() < PREVIEW {
        text.push_str(SOURCE);
    }
    let cut = (0..=PREVIEW)
        .rev()
        .find(|&n| text.is_char_boundary(n))
        .expect("a boundary");
    text.truncate(cut);
    let bytes = text.into_bytes();
    bencher.bench(|| {
        let text = std::str::from_utf8(&bytes).expect("UTF-8");
        let rope = Rope::from_str(text);
        let tree = parse(Grammar::Rust, &rope, None).expect("a tree");
        let mut syntax = Syntax::new(Grammar::Rust);
        syntax.set_tree(tree);
        black_box((rope, syntax))
    });
}
