#![allow(clippy::expect_used)]

mod preview;

use std::hint::black_box;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use divan::Bencher;
use divan::counter::BytesCount;
use glyph_core::Rope;
use glyph_editor::{Cell, CellStyle, Item, Items, PickerKind, RANK_CAP, Target, picker};
use glyph_syntax::{Syntax, highlights, parse, parse_until};
use preview::{INPUTS, frame, input};

const FILES: usize = 100_000;
/// Few samples: the largest inputs parse in a quarter second.
const PARSE_SAMPLES: u32 = 20;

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

/// The preview job's first step: the file's bytes checked as UTF-8.
#[divan::bench(args = INPUTS)]
fn preview_decode(bencher: Bencher, name: &str) {
    let (_, bytes) = input(name);
    bencher
        .counter(BytesCount::new(bytes.len()))
        .bench(|| black_box(std::str::from_utf8(&bytes).is_ok()));
}

#[divan::bench(args = INPUTS)]
fn preview_rope(bencher: Bencher, name: &str) {
    let (_, bytes) = input(name);
    let text = String::from_utf8(bytes).expect("UTF-8");
    bencher
        .counter(BytesCount::new(text.len()))
        .bench(|| black_box(Rope::from_str(&text)));
}

#[divan::bench(args = INPUTS, sample_count = PARSE_SAMPLES)]
fn preview_parse(bencher: Bencher, name: &str) {
    let (grammar, bytes) = input(name);
    let rope = Rope::from_str(std::str::from_utf8(&bytes).expect("UTF-8"));
    bencher
        .counter(BytesCount::new(bytes.len()))
        .bench(|| black_box(parse(grammar, &rope, None).expect("a tree")));
}

/// `parse_until` asked to stop when a newer preview generation comes,
/// which never happens here: the cost of the check.
#[divan::bench(args = INPUTS, sample_count = PARSE_SAMPLES)]
fn preview_parse_until_newer(bencher: Bencher, name: &str) {
    let (grammar, bytes) = input(name);
    let rope = Rope::from_str(std::str::from_utf8(&bytes).expect("UTF-8"));
    let latest = AtomicU64::new(1);
    bencher.counter(BytesCount::new(bytes.len())).bench(|| {
        black_box(
            parse_until(grammar, &rope, || latest.load(Ordering::Relaxed) != 1).expect("a tree"),
        )
    });
}

/// The highlights of the preview's first frame once the parse is in.
#[divan::bench(args = INPUTS)]
fn preview_first_frame(bencher: Bencher, name: &str) {
    let (grammar, bytes) = input(name);
    let rope = Rope::from_str(std::str::from_utf8(&bytes).expect("UTF-8"));
    let mut syntax = Syntax::new(grammar);
    syntax.set_tree(parse(grammar, &rope, None).expect("a tree"));
    let lines = frame(&rope);
    bencher.bench(|| black_box(highlights(&syntax, &rope, lines.clone())));
}
