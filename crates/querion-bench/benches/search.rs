#![allow(clippy::expect_used)]

#[allow(dead_code)]
mod common;

use std::hint::black_box;
use std::sync::{Arc, Mutex, PoisonError};

use common::{Input, check, generate};
use divan::Bencher;
use divan::counter::BytesCount;
use querion_core::Rope;
use querion_core::search::{Query, find_all, find_next, find_prev};
use querion_editor::{HIT_CAP, WHOLE_FILE_LIMIT};

const INPUTS: [&str; 2] = ["multi_1m", "multi_100m"];
const MISS: &str = "no such text here";
const COMMON: &str = "fn";

fn main() {
    divan::main();
}

static SLOT: Mutex<Option<(Input, Arc<Rope>)>> = Mutex::new(None);

fn rope(name: &str) -> Arc<Rope> {
    let input = Input::from_name(name).expect("a known input");
    let mut slot = SLOT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, rope)) = slot.as_ref().filter(|(held, _)| *held == input) {
        return Arc::clone(rope);
    }
    *slot = None;
    let generated = generate(input);
    let rope = Rope::from_str(&generated.text);
    check(input, &generated, &rope);
    let rope = Arc::new(rope);
    *slot = Some((input, Arc::clone(&rope)));
    rope
}

fn query(pattern: &str) -> Query {
    Query::new(pattern).expect("the bench patterns compile")
}

#[divan::bench(args = INPUTS)]
fn next_miss(bencher: Bencher, input: &str) {
    let rope = rope(input);
    let q = query(MISS);
    bencher
        .counter(BytesCount::new(rope.len_bytes()))
        .bench(|| find_next(black_box(rope.slice(..)), &q, 0, WHOLE_FILE_LIMIT));
}

#[divan::bench(args = INPUTS)]
fn prev_miss(bencher: Bencher, input: &str) {
    let rope = rope(input);
    let q = query(MISS);
    let end = rope.len_chars();
    bencher
        .counter(BytesCount::new(rope.len_bytes()))
        .bench(|| find_prev(black_box(rope.slice(..)), &q, end, WHOLE_FILE_LIMIT));
}

#[divan::bench(args = INPUTS)]
fn all_common(bencher: Bencher, input: &str) {
    let rope = rope(input);
    let q = query(COMMON);
    bencher
        .counter(BytesCount::new(rope.len_bytes()))
        .bench(|| find_all(black_box(rope.slice(..)), &q, usize::MAX, HIT_CAP));
}

#[divan::bench(args = INPUTS)]
fn all_miss(bencher: Bencher, input: &str) {
    let rope = rope(input);
    let q = query(MISS);
    bencher
        .counter(BytesCount::new(rope.len_bytes()))
        .bench(|| find_all(black_box(rope.slice(..)), &q, usize::MAX, HIT_CAP));
}
