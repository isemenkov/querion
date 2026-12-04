//! The line diff of the git signs on generated Rust-like text of 1 MiB
//! and 256 MiB (the whole-file limit): one changed line, every tenth
//! line changed and every 37th removed, and no change; one changed
//! line, then 10 lines on a run of 300 equal lines with one removed,
//! whose hunk slides past the trimmed edge; and the changed words of 1000
//! line pairs with a few words changed each.

#![allow(clippy::expect_used)]

use std::fmt::Write as _;
use std::hint::black_box;
use std::sync::LazyLock;
use std::time::Instant;

use divan::Bencher;
use querion_core::Rope;
use querion_core::diff::{DIFF_DEADLINE, lines, words};

const MIB: usize = 1024 * 1024;

struct Texts {
    base: Rope,
    one: Rope,
    many: Rope,
    run: Rope,
    slid: Rope,
}

static SMALL: LazyLock<Texts> = LazyLock::new(|| texts(MIB));
static LARGE: LazyLock<Texts> = LazyLock::new(|| texts(256 * MIB));
static LINE_PAIRS: LazyLock<Vec<(String, String)>> = LazyLock::new(|| line_pairs(1000));

fn main() {
    divan::main();
}

fn texts(size: usize) -> Texts {
    let mut base = String::with_capacity(size);
    let mut many = String::with_capacity(size);
    let mut n = 0u64;
    loop {
        let line = format!("    let value_{n:010} = compute({n});\n");
        if base.len() + line.len() > size {
            break;
        }
        base.push_str(&line);
        if n.is_multiple_of(10) {
            writeln!(many, "    let other_{n:010} = changed({n});").expect("write to a string");
        } else if !n.is_multiple_of(37) {
            many.push_str(&line);
        }
        n += 1;
    }
    let mut one = base.clone();
    let middle = base[..base.len() / 2].rfind('\n').map_or(0, |at| at + 5);
    one.replace_range(middle..=middle, "X");
    let mut run = one.clone();
    let mut slid = base.clone();
    let after = base[middle..]
        .match_indices('\n')
        .nth(10)
        .map_or(base.len(), |(at, _)| middle + at + 1);
    run.insert_str(after, &"    a\n".repeat(300));
    slid.insert_str(after, &"    a\n".repeat(299));
    Texts {
        base: Rope::from_str(&base),
        one: Rope::from_str(&one),
        many: Rope::from_str(&many),
        run: Rope::from_str(&run),
        slid: Rope::from_str(&slid),
    }
}

fn line_pairs(count: u64) -> Vec<(String, String)> {
    (0..count)
        .map(|n| {
            let old = format!(
                "        let value_{n} = compute(first_{n}, second, third.field_{n}) + offset * {n};"
            );
            let new = format!(
                "        let value_{n} = compute(first_{n}, other, third.name_{n}) - offset * {n};"
            );
            (old, new)
        })
        .collect()
}

fn run(bencher: Bencher, texts: &'static LazyLock<Texts>, pick: fn(&Texts) -> &Rope) {
    let texts = &**texts;
    bencher.bench(|| black_box(lines(&texts.base, pick(texts))));
}

fn slide(bencher: Bencher, texts: &'static LazyLock<Texts>) {
    let texts = &**texts;
    bencher.bench(|| black_box(lines(&texts.run, &texts.slid)));
}

#[divan::bench]
fn one_change_1mib(bencher: Bencher) {
    run(bencher, &SMALL, |texts| &texts.one);
}

#[divan::bench]
fn many_changes_1mib(bencher: Bencher) {
    run(bencher, &SMALL, |texts| &texts.many);
}

#[divan::bench]
fn same_1mib(bencher: Bencher) {
    run(bencher, &SMALL, |texts| &texts.base);
}

#[divan::bench]
fn slide_past_edge_1mib(bencher: Bencher) {
    slide(bencher, &SMALL);
}

#[divan::bench(sample_count = 3, sample_size = 1)]
fn one_change_256mib(bencher: Bencher) {
    run(bencher, &LARGE, |texts| &texts.one);
}

#[divan::bench(sample_count = 3, sample_size = 1)]
fn many_changes_256mib(bencher: Bencher) {
    run(bencher, &LARGE, |texts| &texts.many);
}

#[divan::bench(sample_count = 3, sample_size = 1)]
fn same_256mib(bencher: Bencher) {
    run(bencher, &LARGE, |texts| &texts.base);
}

#[divan::bench(sample_count = 3, sample_size = 1)]
fn slide_past_edge_256mib(bencher: Bencher) {
    slide(bencher, &LARGE);
}

#[divan::bench]
fn words_1000_lines(bencher: Bencher) {
    let pairs = &*LINE_PAIRS;
    bencher.bench(|| {
        let deadline = Instant::now() + DIFF_DEADLINE;
        for (old, new) in pairs {
            black_box(words(old, new, deadline));
        }
    });
}
