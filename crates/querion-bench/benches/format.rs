//! A formatter's output diffed against a large file.

use divan::{Bencher, black_box};
use querion_core::diff::diff;

fn main() {
    divan::main();
}

/// 10 000 lines of code-like text, and the same with every hundredth
/// line changed as a formatter would.
fn texts() -> (String, String) {
    let mut old = String::new();
    for n in 0..10_000 {
        old.push_str("    let value_");
        old.push_str(&n.to_string());
        old.push_str(" = compute( ");
        old.push_str(&n.to_string());
        old.push_str(",a ,b );\n");
    }
    let new: String = old
        .lines()
        .enumerate()
        .map(|(n, line)| {
            if n % 100 == 0 {
                format!(
                    "{}\n",
                    line.replace("( ", "(").replace(",a ,b )", ", a, b)")
                )
            } else {
                format!("{line}\n")
            }
        })
        .collect();
    (old, new)
}

#[divan::bench]
fn diff_10000_lines_100_changed(bencher: Bencher) {
    let (old, new) = texts();
    bencher.bench(|| diff(black_box(&old), black_box(&new)));
}
