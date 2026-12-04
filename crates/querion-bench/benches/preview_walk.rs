//! Measures the preview's costs per input and prints, as Markdown tables,
//! what stopping a parse costs and gives and how each candidate answers a
//! walk down a picker list.

#![allow(clippy::expect_used)]

mod preview;
mod walk;

use std::hint::black_box;
use std::time::{Duration, Instant};

use preview::{INPUTS, frame, input};
use querion_core::Rope;
use querion_syntax::{Grammar, Syntax, highlights, parse, parse_until};
use walk::{Candidate, File, replay, summary};

const RUNS: usize = 7;
const MIB: usize = 1024 * 1024;
/// Key repeat with `down` held: 30 a second.
const STEP: f64 = 1000.0 / 30.0;
const FAST: f64 = 50.0;
const BUDGETS: [f64; 3] = [25.0, 50.0, 100.0];
const WALK: usize = 120;
/// The surveyed projects' shares: about 5 % of sources over 64 KiB,
/// under 1 % over 256 KiB.
const SURVEY: [&str; WALK] = {
    let mut sizes = ["16k"; WALK];
    let mut row = 9;
    while row < WALK {
        sizes[row] = "64k";
        row += 20;
    }
    sizes[WALK / 2] = "1m";
    sizes
};
/// The sizes of each walk, cycled: one big file among small ones, half
/// and whole MiB runs, and the survey's mix of sizes.
const MIXES: [(&str, &[&str]); 5] = [
    (
        "1 MiB among 16 KiB (1 in 8)",
        &["1m", "16k", "16k", "16k", "16k", "16k", "16k", "16k"],
    ),
    (
        "256 KiB among 16 KiB (1 in 4)",
        &["256k", "16k", "16k", "16k"],
    ),
    ("all 512 KiB", &["512k"]),
    ("all 1 MiB", &["1m"]),
    ("survey: 1 in 20 at 64 KiB, one 1 MiB", &SURVEY),
];

#[derive(Debug, Clone, Copy)]
struct Cost {
    name: &'static str,
    grammar: Grammar,
    bytes: usize,
    decode: f64,
    parse: f64,
    frame: f64,
}

fn main() {
    let costs: Vec<Cost> = INPUTS.iter().map(|&name| cost(name)).collect();
    print_costs(&costs);
    let latency = print_stops();
    print_budgets();
    print_walks(&costs, latency);
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn median(mut runs: Vec<f64>) -> f64 {
    runs.sort_by(f64::total_cmp);
    runs[runs.len() / 2]
}

fn timed<T>(work: impl FnOnce() -> T) -> (f64, T) {
    let start = Instant::now();
    let out = black_box(work());
    (ms(start.elapsed()), out)
}

fn rope_of(bytes: &[u8]) -> Rope {
    Rope::from_str(std::str::from_utf8(bytes).expect("UTF-8"))
}

fn cost(name: &'static str) -> Cost {
    let (grammar, bytes) = input(name);
    let decode = median((0..RUNS).map(|_| timed(|| rope_of(&bytes)).0).collect());
    let rope = rope_of(&bytes);
    let parse_ms = median(
        (0..RUNS)
            .map(|_| timed(|| parse(grammar, &rope, None).expect("a tree")).0)
            .collect(),
    );
    let mut syntax = Syntax::new(grammar);
    syntax.set_tree(parse(grammar, &rope, None).expect("a tree"));
    let lines = frame(&rope);
    let frame_ms = median(
        (0..RUNS)
            .map(|_| timed(|| highlights(&syntax, &rope, lines.clone())).0)
            .collect(),
    );
    Cost {
        name,
        grammar,
        bytes: bytes.len(),
        decode,
        parse: parse_ms,
        frame: frame_ms,
    }
}

fn print_costs(costs: &[Cost]) {
    println!("## Cost by size and grammar (ms, median of {RUNS})\n");
    println!("| Input | Bytes | Decode + rope | Parse | Parse share | First frame |");
    println!("|---|---:|---:|---:|---:|---:|");
    for cost in costs {
        let share = 100.0 * cost.parse / (cost.decode + cost.parse);
        println!(
            "| {} | {} | {:.2} | {:.1} | {share:.0} % | {:.2} |",
            cost.name, cost.bytes, cost.decode, cost.parse, cost.frame
        );
    }
    println!();
}

/// How often a parse asks whether to stop and how soon it ends once
/// told; returns the worst time from the stop to the return.
fn print_stops() -> f64 {
    println!("## Stopping a 1 MiB parse\n");
    println!("| Input | Checks | Mean gap (ms) | Longest gap (ms) | Stop to return (ms) |");
    println!("|---|---:|---:|---:|---:|");
    let mut worst = 0.0_f64;
    for name in ["rust_1m", "json_1m", "toml_1m"] {
        let (grammar, bytes) = input(name);
        let rope = rope_of(&bytes);
        let mut checks = 0_u32;
        let mut last = Instant::now();
        let mut longest = Duration::ZERO;
        let start = last;
        let tree = parse_until(grammar, &rope, || {
            let now = Instant::now();
            longest = longest.max(now - last);
            last = now;
            checks += 1;
            false
        });
        assert!(tree.is_some());
        let mean = ms(start.elapsed()) / f64::from(checks.max(1));
        let returns: Vec<f64> = (0..RUNS)
            .map(|_| {
                let deadline = Instant::now() + Duration::from_millis(30);
                let mut stopped = None;
                let tree = parse_until(grammar, &rope, || {
                    let now = Instant::now();
                    if now >= deadline {
                        stopped.get_or_insert(now);
                        return true;
                    }
                    false
                });
                assert!(tree.is_none());
                stopped.map_or(0.0, |at| ms(at.elapsed()))
            })
            .collect();
        let back = returns.iter().copied().fold(0.0, f64::max);
        worst = worst.max(ms(longest) + back);
        println!(
            "| {name} | {checks} | {mean:.4} | {:.3} | {back:.3} |",
            ms(longest)
        );
    }
    println!();
    worst
}

fn print_budgets() {
    println!("## Time budget: does the parse finish in time\n");
    println!("| Input | 25 ms | 50 ms | 100 ms |");
    println!("|---|---|---|---|");
    for name in INPUTS {
        let (grammar, bytes) = input(name);
        let rope = rope_of(&bytes);
        let cells: Vec<&str> = BUDGETS
            .iter()
            .map(|&budget| {
                let deadline = Instant::now() + Duration::from_secs_f64(budget / 1000.0);
                let tree = parse_until(grammar, &rope, || Instant::now() >= deadline);
                if tree.is_some() { "tree" } else { "plain" }
            })
            .collect();
        println!("| {name} | {} |", cells.join(" | "));
    }
    println!();
}

fn candidates(latency: f64) -> Vec<(String, Candidate)> {
    let mut all = vec![
        ("cap 1 MiB (now)".to_owned(), Candidate::Cap { cap: MIB }),
        ("cap 256 KiB".to_owned(), Candidate::Cap { cap: MIB / 4 }),
        ("plain first".to_owned(), Candidate::PlainFirst { cap: MIB }),
        ("cancel".to_owned(), Candidate::Cancel { cap: MIB, latency }),
    ];
    all.push((
        "plain first + cancel".to_owned(),
        Candidate::PlainFirstCancel { cap: MIB, latency },
    ));
    all.extend(BUDGETS.iter().map(|&budget| {
        (
            format!("budget {budget:.0} ms"),
            Candidate::Budget { cap: MIB, budget },
        )
    }));
    all
}

fn print_walks(costs: &[Cost], latency: f64) {
    for grammar in [Grammar::Rust, Grammar::Json, Grammar::Toml] {
        println!(
            "## Walk at 30 rows a second, {grammar} ({WALK} rows, cancel latency {latency:.2} ms)\n"
        );
        println!(
            "| Mix | Candidate | Stops within {FAST:.0} ms | Worst wait (ms) | Stops colored | Worst wait for colors (ms) | Seen while walking |"
        );
        println!("|---|---|---:|---:|---:|---:|---:|");
        for (mix, sizes) in MIXES {
            let files: Vec<File> = sizes
                .iter()
                .cycle()
                .take(WALK)
                .map(|size| {
                    let cost = costs
                        .iter()
                        .find(|cost| {
                            cost.grammar == grammar && cost.name.ends_with(&format!("_{size}"))
                        })
                        .expect("a measured input");
                    File {
                        bytes: cost.bytes,
                        decode: cost.decode,
                        parse: cost.parse,
                        frame: cost.frame,
                    }
                })
                .collect();
            for (name, candidate) in candidates(latency) {
                let (waits, seen) = replay(&files, STEP, candidate);
                let sum = summary(&waits, &seen, FAST);
                println!(
                    "| {mix} | {name} | {:.0} % | {:.0} | {:.0} % | {:.0} | {:.0} % |",
                    sum.fast, sum.worst, sum.colored, sum.worst_colored, sum.seen
                );
            }
        }
        println!();
    }
}
