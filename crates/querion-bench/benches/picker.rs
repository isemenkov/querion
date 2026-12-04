#![allow(clippy::expect_used)]

mod preview;

use std::cmp::Reverse;
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use divan::Bencher;
use divan::counter::BytesCount;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use preview::{INPUTS, frame, input};
use querion_core::Rope;
use querion_editor::{
    Cell, CellChar, CellStyle, Item, Items, PickerKind, RANK_CAP, Ranked, Row, Target, picker,
};
use querion_syntax::{Syntax, highlights, parse, parse_until};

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
    file_rows(FILES)
}

fn file_rows(count: usize) -> Items {
    (0..count)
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
    spot_rows(FILES)
}

fn spot_rows(count: usize) -> Items {
    (0..count)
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

const ROW_COUNTS: [usize; 3] = [10_000, 100_000, 1_000_000];
/// A query typed char by char, each prefix ranked as one key.
const TYPED: &str = "mod5fil";
const GAP: &str = "  ";

static ROWS: Mutex<Option<(usize, usize, Items)>> = Mutex::new(None);

/// `count` rows of `cells` matched cells, kept for the next bench.
fn rows(cells: usize, count: usize) -> Items {
    let mut slot = ROWS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((held_cells, held_count, items)) = slot.as_ref()
        && (*held_cells, *held_count) == (cells, count)
    {
        return items.clone();
    }
    *slot = None;
    let items = if cells == 1 {
        file_rows(count)
    } else {
        spot_rows(count)
    };
    *slot = Some((cells, count, items.clone()));
    items
}

fn kind_of(cells: usize) -> PickerKind {
    if cells == 1 {
        kind()
    } else {
        PickerKind::Jumps
    }
}

fn config_of(cells: usize) -> Config {
    if cells == 1 {
        Config::DEFAULT.match_paths()
    } else {
        Config::DEFAULT
    }
}

fn prefixes() -> impl Iterator<Item = &'static str> {
    (1..=TYPED.len()).map(|end| &TYPED[..end])
}

/// A bench-only copy of the ranker's haystack.
#[derive(Debug, Default)]
struct Hay {
    text: String,
    chars: Vec<char>,
}

impl Hay {
    fn of<'a>(&'a mut self, item: &'a Item) -> Utf32Str<'a> {
        let mut matched = item.cells.iter().filter(|cell| cell.matched);
        let text: &str = match (matched.next(), matched.next()) {
            (None, _) => "",
            (Some(only), None) => &only.text,
            (Some(first), Some(second)) => {
                self.text.clear();
                self.text.push_str(&first.text);
                for cell in std::iter::once(second).chain(matched) {
                    self.text.push_str(GAP);
                    self.text.push_str(&cell.text);
                }
                &self.text
            }
        };
        if text.is_ascii() {
            return Utf32Str::Ascii(text.as_bytes());
        }
        self.chars.clear();
        self.chars.extend(text.chars());
        Utf32Str::Unicode(&self.chars)
    }
}

type Scored = (Reverse<u32>, usize, usize);

fn score(items: &[&Item], ids: &[usize], pattern: &Pattern, config: &Config) -> Vec<Scored> {
    let mut matcher = Matcher::new(config.clone());
    let mut hay = Hay::default();
    ids.iter()
        .filter_map(|&n| {
            let item = items[n];
            let text = hay.of(item);
            let score = pattern.score(text, &mut matcher)?;
            Some((Reverse(score.saturating_add(item.bonus)), text.len(), n))
        })
        .collect()
}

/// `ids` scored on `threads` threads in equal chunks, in id order.
fn score_on(
    items: &[&Item],
    ids: &[usize],
    pattern: &Pattern,
    config: &Config,
    threads: usize,
) -> Vec<Scored> {
    if threads <= 1 || ids.len() < 2 * threads {
        return score(items, ids, pattern, config);
    }
    let chunk = ids.len().div_ceil(threads);
    thread::scope(|scope| {
        let handles: Vec<_> = ids
            .chunks(chunk)
            .map(|part| scope.spawn(move || score(items, part, pattern, config)))
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("a scoring thread"))
            .collect()
    })
}

/// The best `RANK_CAP` of `scored` with their match indices, as the
/// ranker orders them.
fn finish(items: &[&Item], mut scored: Vec<Scored>, pattern: &Pattern, config: &Config) -> Ranked {
    let total = scored.len();
    if RANK_CAP < scored.len() {
        scored.select_nth_unstable(RANK_CAP - 1);
        scored.truncate(RANK_CAP);
    }
    scored.sort_unstable();
    let mut matcher = Matcher::new(config.clone());
    let mut hay = Hay::default();
    let mut indices = Vec::new();
    let rows = scored
        .into_iter()
        .map(|(_, _, n)| {
            let item = items[n];
            indices.clear();
            pattern.indices(hay.of(item), &mut matcher, &mut indices);
            indices.sort_unstable();
            indices.dedup();
            Row {
                item: n,
                indices: cell_chars(item, &indices),
            }
        })
        .collect();
    Ranked {
        rows,
        total,
        ..Ranked::default()
    }
}

fn cell_chars(item: &Item, indices: &[u32]) -> Vec<CellChar> {
    let mut out = Vec::with_capacity(indices.len());
    let mut indices = indices.iter().map(|&n| n as usize).peekable();
    let mut start = 0;
    for (cell, matched) in item
        .cells
        .iter()
        .enumerate()
        .filter(|(_, cell)| cell.matched)
    {
        let len = matched.chars();
        while let Some(&n) = indices.peek() {
            if n >= start + len {
                break;
            }
            indices.next();
            if let Some(index) = n.checked_sub(start) {
                out.push(CellChar { cell, index });
            }
        }
        start += len + GAP.len();
    }
    out
}

/// One ranker of the candidates: narrowing keeps the last query's
/// matches and scores only those when the query extends it.
struct Ranker<'a> {
    items: Vec<&'a Item>,
    config: Config,
    narrow: bool,
    threads: usize,
    last: Option<(String, Vec<usize>)>,
}

impl<'a> Ranker<'a> {
    fn new(items: &'a Items, cells: usize, narrow: bool, threads: usize) -> Self {
        Self {
            items: items.iter().collect(),
            config: config_of(cells),
            narrow,
            threads,
            last: None,
        }
    }

    fn rank(&mut self, query: &str) -> Ranked {
        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
        let all: Vec<usize>;
        let ids: &[usize] = match &self.last {
            Some((last, matched)) if self.narrow && query.starts_with(last.as_str()) => matched,
            _ => {
                all = (0..self.items.len()).collect();
                &all
            }
        };
        let scored = score_on(&self.items, ids, &pattern, &self.config, self.threads);
        if self.narrow {
            let mut matched: Vec<usize> = scored.iter().map(|&(_, _, n)| n).collect();
            matched.sort_unstable();
            self.last = Some((query.to_owned(), matched));
        }
        finish(&self.items, scored, &pattern, &self.config)
    }
}

fn threads() -> usize {
    thread::available_parallelism().map_or(1, usize::from)
}

/// R2: the typed query's keys ranked by one candidate, each checked
/// against `picker::rank` first; the bench time is all seven keys.
fn typed(bencher: Bencher, cells: usize, count: usize, narrow: bool, threads: usize) {
    let items = rows(cells, count);
    let kind = kind_of(cells);
    let mut check = Ranker::new(&items, cells, narrow, threads);
    let mut per_key = Vec::new();
    for query in prefixes() {
        let start = Instant::now();
        let ranked = check.rank(query);
        per_key.push(start.elapsed());
        let shipped = picker::rank(&items, query, &kind, RANK_CAP);
        assert_eq!(
            (ranked.rows, ranked.total),
            (shipped.rows, shipped.total),
            "{query}"
        );
    }
    let keys: Vec<String> = per_key
        .iter()
        .map(|time| format!("{:.2}", time.as_secs_f64() * 1e3))
        .collect();
    eprintln!(
        "typed cells {cells} rows {count} narrow {narrow} threads {threads}: per key ms {}",
        keys.join(" ")
    );
    bencher.bench_local(|| {
        let mut ranker = Ranker::new(&items, cells, narrow, threads);
        for query in prefixes() {
            black_box(ranker.rank(query));
        }
    });
}

/// The picker's ranking as shipped: each key after the last one's.
#[divan::bench(args = ROW_COUNTS, consts = [1, 2], sample_count = 10)]
fn typed_a_now<const CELLS: usize>(bencher: Bencher, count: usize) {
    let items = rows(CELLS, count);
    let kind = kind_of(CELLS);
    let type_all = || {
        let mut shown: Option<Ranked> = None;
        let mut per_key = Vec::new();
        for query in prefixes() {
            let start = Instant::now();
            let ranked = picker::rank_after(
                &items,
                query,
                &kind,
                RANK_CAP,
                shown.as_ref().map(|r| &r.narrow),
            );
            per_key.push(start.elapsed());
            shown = Some(black_box(ranked));
        }
        per_key
    };
    let keys: Vec<String> = type_all()
        .iter()
        .map(|time| format!("{:.2}", time.as_secs_f64() * 1e3))
        .collect();
    eprintln!(
        "typed now cells {CELLS} rows {count}: per key ms {}",
        keys.join(" ")
    );
    bencher.bench_local(type_all);
}

/// R2 (b): narrowing on one thread.
#[divan::bench(args = ROW_COUNTS, consts = [1, 2], sample_count = 10)]
fn typed_b_narrow<const CELLS: usize>(bencher: Bencher, count: usize) {
    typed(bencher, CELLS, count, true, 1);
}

/// R2 (c): scoring split over every core, from scratch on each key.
#[divan::bench(args = ROW_COUNTS, consts = [1, 2], sample_count = 10)]
fn typed_c_threads<const CELLS: usize>(bencher: Bencher, count: usize) {
    typed(bencher, CELLS, count, false, threads());
}

/// R2 (c) on 4 and 8 threads, file rows, for the thread count.
#[divan::bench(args = ROW_COUNTS, consts = [4, 8], sample_count = 10)]
fn typed_c_fixed_threads<const THREADS: usize>(bencher: Bencher, count: usize) {
    typed(bencher, 1, count, false, THREADS);
}

/// R2 (b) and (c) together, what `nucleo`'s worker does.
#[divan::bench(args = ROW_COUNTS, consts = [1, 2], sample_count = 10)]
fn typed_bc_narrow_threads<const CELLS: usize>(bencher: Bencher, count: usize) {
    typed(bencher, CELLS, count, true, threads());
}

/// R2: the per-thread CPU of (c) against its wall time, one key on all
/// rows, for the CPU cost of splitting.
#[divan::bench(args = ROW_COUNTS, consts = [1, 2], sample_count = 10)]
fn score_cpu_split<const CELLS: usize>(bencher: Bencher, count: usize) {
    let items = rows(CELLS, count);
    let refs: Vec<&Item> = items.iter().collect();
    let ids: Vec<usize> = (0..refs.len()).collect();
    let config = config_of(CELLS);
    let pattern = Pattern::parse("m", CaseMatching::Smart, Normalization::Smart);
    let threads = threads();
    let chunk = ids.len().div_ceil(threads);
    let busy = Arc::new(Mutex::new(Duration::ZERO));
    let wall = Instant::now();
    thread::scope(|scope| {
        for part in ids.chunks(chunk) {
            let (refs, pattern, config, busy) = (&refs, &pattern, &config, Arc::clone(&busy));
            scope.spawn(move || {
                let start = Instant::now();
                black_box(score(refs, part, pattern, config));
                *busy.lock().unwrap_or_else(PoisonError::into_inner) += start.elapsed();
            });
        }
    });
    let wall = wall.elapsed();
    let alone = Instant::now();
    black_box(score(&refs, &ids, &pattern, &config));
    let alone = alone.elapsed();
    let busy = *busy.lock().unwrap_or_else(PoisonError::into_inner);
    eprintln!(
        "score 'm' cells {CELLS} rows {count}: one thread {:.2} ms; {threads} threads wall {:.2} ms, CPU {:.2} ms",
        alone.as_secs_f64() * 1e3,
        wall.as_secs_f64() * 1e3,
        busy.as_secs_f64() * 1e3
    );
    bencher.bench_local(|| score_on(&refs, &ids, &pattern, &config, threads));
}
