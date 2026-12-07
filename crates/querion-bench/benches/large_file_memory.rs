#![allow(clippy::expect_used)]

#[allow(dead_code)]
mod common;

use std::env;
use std::fs;
use std::process::Command;
use std::time::{Duration, Instant};

use common::{Input, check, generate};
use querion_core::{Edit, History, Rope, Selection, Transaction};
use querion_render::convert;

const CHILD_INPUT: &str = "QUERION_BENCH_MEMORY_INPUT";
const CHILD_HISTORY: &str = "QUERION_BENCH_MEMORY_HISTORY";
const REVISIONS: usize = 10_000;
const KIB: usize = 1024;
const MIB: f64 = 1_048_576.0;

#[derive(Debug, Clone, Copy)]
struct Measured {
    input: usize,
    rope: usize,
    peak: Option<usize>,
    edits: usize,
}

// Each measurement runs in its own process, so memory freed by one run and
// reused by the next does not hide part of the next one's growth. The edit
// loop runs once with history and once without; the difference is the
// history alone, without the rope's own growth from the same edits.
fn main() {
    if let Ok(name) = env::var(CHILD_INPUT) {
        let input = Input::from_name(&name).expect("the parent passes a known input");
        let with_history = env::var(CHILD_HISTORY).is_ok_and(|value| value == "1");
        let m = measure(input, with_history);
        let peak = m
            .peak
            .map_or_else(|| "-".to_owned(), |peak| peak.to_string());
        println!("{} {} {peak} {}", m.input, m.rope, m.edits);
        return;
    }
    let filters: Vec<String> = env::args()
        .skip(1)
        .filter(|arg| !arg.starts_with('-'))
        .collect();
    println!(
        "{:<12} {:>10} {:>10} {:>11} {:>10} {:>11} {:>14}",
        "input", "input MiB", "rope MiB", "rope/input", "peak MiB", "peak/input", "history B/rev"
    );
    for input in Input::ALL.into_iter().filter(|input| input.is_multi_line()) {
        if !filters.is_empty() && !filters.iter().any(|f| input.name().contains(f.as_str())) {
            continue;
        }
        let with = child(input, true);
        let without = child(input, false);
        let history = with.edits.saturating_sub(without.edits) / REVISIONS;
        let peak = with.peak.map_or_else(
            || format!("{:>10} {:>11}", "n/a", "n/a"),
            |peak| format!("{:>10.1} {:>11.2}", mib(peak), ratio(peak, with.input)),
        );
        println!(
            "{:<12} {:>10.1} {:>10.1} {:>11.2} {peak} {history:>14}",
            input.name(),
            mib(with.input),
            mib(with.rope),
            ratio(with.rope, with.input),
        );
    }
}

fn child(input: Input, with_history: bool) -> Measured {
    let exe = env::current_exe().expect("the bench knows its own path");
    let output = Command::new(exe)
        .env(CHILD_INPUT, input.name())
        .env(CHILD_HISTORY, if with_history { "1" } else { "0" })
        .output()
        .expect("the bench can run itself");
    assert!(
        output.status.success(),
        "{}: {}\n{}",
        input.name(),
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("the child prints numbers");
    let fields: Vec<&str> = stdout.split_whitespace().collect();
    let number = |i: usize| fields.get(i).and_then(|field| field.parse::<usize>().ok());
    Measured {
        input: number(0).expect("input bytes"),
        rope: number(1).expect("rope bytes"),
        peak: number(2),
        edits: number(3).expect("edit bytes"),
    }
}

fn measure(input: Input, with_history: bool) -> Measured {
    let base = status_bytes("VmRSS");
    let generated = generate(input);
    let with_text = status_bytes("VmRSS");
    let peak_reset = reset_peak();
    let rope = Rope::from_reader(generated.text.as_bytes()).expect("valid UTF-8");
    let peak = peak_reset.then(|| status_bytes("VmHWM").saturating_sub(base));
    let with_rope = status_bytes("VmRSS");
    check(input, &generated, &rope);
    Measured {
        input: generated.text.len(),
        rope: with_rope.saturating_sub(with_text),
        peak,
        edits: edit_bytes(rope, with_history),
    }
}

fn edit_bytes(mut rope: Rope, with_history: bool) -> usize {
    let len = rope.len_chars();
    let mut history = History::with_pause(len, Duration::ZERO);
    let now = Instant::now();
    let before = status_bytes("VmRSS");
    for i in 0..REVISIONS {
        let selection = Selection::point(i * len / REVISIONS + i);
        let tx = Transaction::change_by_selection(rope.len_chars(), &selection, |range| {
            Edit::insert(range.head, "x")
        })
        .expect("inserts at a cursor are valid edits");
        if with_history {
            history.seal();
            history
                .apply(&tx, &selection, &mut rope, now)
                .expect("the rope is the history's text");
        } else {
            tx.apply(&mut rope).expect("the edit fits the rope");
        }
    }
    if with_history {
        assert_eq!(history.revision_count(), REVISIONS + 1);
    }
    status_bytes("VmRSS").saturating_sub(before)
}

fn status_bytes(field: &str) -> usize {
    let status = fs::read_to_string("/proc/self/status").expect("Linux has /proc/self/status");
    status
        .lines()
        .find_map(|line| line.strip_prefix(field)?.strip_prefix(':'))
        .and_then(|value| {
            value
                .trim()
                .strip_suffix("kB")?
                .trim()
                .parse::<usize>()
                .ok()
        })
        .map(|kib| kib * KIB)
        .expect("the field is in /proc/self/status")
}

// Writing 5 to clear_refs resets VmHWM (Linux 4.0+, soft-dirty support).
fn reset_peak() -> bool {
    fs::write("/proc/self/clear_refs", "5").is_ok()
}

fn mib(bytes: usize) -> f64 {
    convert::f64_from_usize(bytes) / MIB
}

fn ratio(part: usize, whole: usize) -> f64 {
    convert::f64_from_usize(part) / convert::f64_from_usize(whole)
}
