#[path = "../benches/walk/mod.rs"]
mod walk;

use walk::{Candidate, File, replay, summary};

const MIB: usize = 1024 * 1024;

fn small() -> File {
    File {
        bytes: 1024,
        decode: 0.1,
        parse: 1.0,
        frame: 0.1,
    }
}

fn big() -> File {
    File {
        bytes: MIB,
        decode: 2.0,
        parse: 200.0,
        frame: 0.5,
    }
}

fn walk() -> Vec<File> {
    let mut files = vec![big()];
    files.extend([small(); 5]);
    files
}

#[test]
fn one_slow_file_delays_the_next_stops_under_the_cap_and_not_under_cancel() {
    let files = walk();
    let (capped, _) = replay(&files, 33.0, Candidate::Cap { cap: MIB });
    let (cancelled, _) = replay(
        &files,
        33.0,
        Candidate::Cancel {
            cap: MIB,
            latency: 0.5,
        },
    );
    assert!(capped[1].first > 150.0, "{:?}", capped[1]);
    assert!(cancelled[1].first < 2.0, "{:?}", cancelled[1]);
    assert!((capped[0].first - 202.5).abs() < 1e-9);
    assert_eq!(capped[5].colored, Some(capped[5].first));
}

#[test]
fn plain_first_shows_text_at_once_and_colors_only_where_the_walk_stops() {
    let files = walk();
    let (waits, seen) = replay(&files, 33.0, Candidate::PlainFirst { cap: MIB });
    assert!((waits[0].first - 2.0).abs() < 1e-9);
    assert!(waits[0].colored.is_some_and(|at| (at - 202.5).abs() < 1e-9));
    assert!(waits[1].first > 150.0);
    assert!(seen[0]);
}

#[test]
fn a_budget_gives_up_the_slow_parse_and_a_lower_cap_skips_it() {
    let files = walk();
    let (budget, _) = replay(
        &files,
        33.0,
        Candidate::Budget {
            cap: MIB,
            budget: 50.0,
        },
    );
    assert!((budget[0].first - 52.0).abs() < 1e-9);
    assert_eq!(budget[0].colored, None);
    let (low, seen) = replay(&files, 33.0, Candidate::Cap { cap: MIB / 4 });
    assert!((low[0].first - 2.0).abs() < 1e-9);
    let sum = summary(&low, &seen, 50.0);
    assert!((sum.fast - 100.0).abs() < 1e-9);
    assert!((sum.colored - 100.0 * 5.0 / 6.0).abs() < 1e-9);
    assert!((sum.seen - 100.0).abs() < 1e-9);
    assert!((sum.worst - 2.0).abs() < 1e-9);
}

#[test]
fn plain_first_with_cancel_shows_text_at_once_and_does_not_queue() {
    let files = walk();
    let (waits, seen) = replay(
        &files,
        33.0,
        Candidate::PlainFirstCancel {
            cap: MIB,
            latency: 0.5,
        },
    );
    assert!((waits[0].first - 2.0).abs() < 1e-9);
    assert!(waits[0].colored.is_some_and(|at| (at - 202.5).abs() < 1e-9));
    assert!(waits[1].first < 2.0, "{:?}", waits[1]);
    assert!(waits[1].colored.is_some_and(|at| at < 2.0));
    assert!(seen.iter().all(|&seen| seen));
}
