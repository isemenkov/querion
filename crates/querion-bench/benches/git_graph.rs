//! The commit graph layout of a generated history of a million commits:
//! a trunk with feature branches merged back, a few at a time, and some
//! long-lived ones.

#![allow(clippy::expect_used)]

use std::fs;
use std::hint::black_box;
use std::sync::LazyLock;

use divan::Bencher;
use querion_git::{Commit, Cut, Graph, ObjectId, Ref, RefKind, Row, Segment};

const COMMITS: usize = 1_000_000;
const BATCH: usize = 2_000;
const MIB: f64 = 1_048_576.0;

static HISTORY: LazyLock<(Vec<ObjectId>, Vec<Commit>)> = LazyLock::new(|| history(COMMITS));

fn main() {
    let before = resident();
    let (chain, commits) = &*HISTORY;
    let generated = resident();
    let (graph, rows) = lay_out(chain, commits);
    let after = resident();
    let row_bytes: usize = rows
        .iter()
        .map(|row| {
            size_of::<Row>()
                + row.segments.capacity() * size_of::<Segment>()
                + row.cuts.capacity() * size_of::<Cut>()
        })
        .sum();
    let segments: usize = rows.iter().map(|row| row.segments.len()).sum();
    let widest = rows.iter().map(|row| row.lane).max().unwrap_or(0);
    println!(
        "{} commits: history {:.1} MiB, rows {:.1} MiB ({segments} segments, lanes up to {}), rows and graph resident {:.1} MiB",
        rows.len(),
        mib(generated.saturating_sub(before)),
        mib(row_bytes),
        widest + 1,
        mib(after.saturating_sub(generated)),
    );
    black_box(graph);
    divan::main();
}

fn lay_out(chain: &[ObjectId], commits: &[Commit]) -> (Graph, Vec<Row>) {
    let mut graph = Graph::new(chain.iter().cloned());
    let mut rows = Vec::with_capacity(commits.len());
    for batch in commits.chunks(BATCH) {
        rows.extend(graph.push(batch));
    }
    rows.extend(graph.finish());
    (graph, rows)
}

#[divan::bench(sample_count = 3, sample_size = 1)]
fn layout_1m(bencher: Bencher) {
    let (chain, commits) = &*HISTORY;
    bencher.bench(|| lay_out(chain, commits));
}

#[divan::bench(sample_count = 10)]
fn batch_of_2000(bencher: Bencher) {
    let (chain, commits) = &*HISTORY;
    let middle = COMMITS / 2;
    bencher
        .with_inputs(|| {
            let mut graph = Graph::new(chain.iter().cloned());
            for batch in commits[..middle].chunks(BATCH) {
                black_box(graph.push(batch));
            }
            graph
        })
        .bench_local_refs(|graph| graph.push(&commits[middle..middle + BATCH]));
}

#[divan::bench(sample_count = 10)]
fn ancestors_of_the_first_row(bencher: Bencher) {
    let (chain, commits) = &*HISTORY;
    let (graph, _) = lay_out(chain, commits);
    bencher.bench_local(|| graph.ancestors(0));
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).expect("31 bits fit") % n
    }
}

struct Branch {
    tip: usize,
    left: usize,
    name: usize,
}

/// Commits newest first and the first-parent chain of the trunk's tip.
fn history(count: usize) -> (Vec<ObjectId>, Vec<Commit>) {
    let mut random = Random(7);
    let mut parents: Vec<Vec<usize>> = Vec::with_capacity(count);
    let mut trunk_flags = Vec::with_capacity(count);
    let mut trunk: Option<usize> = None;
    let mut branches: Vec<Branch> = Vec::new();
    let mut names = 0;
    while parents.len() < count {
        let next = parents.len();
        let roll = random.below(100);
        if roll < 8 && branches.len() < 8 {
            let left = if random.below(50) == 0 {
                2_000 + random.below(8_000)
            } else {
                1 + random.below(20)
            };
            names += 1;
            branches.push(Branch {
                tip: usize::MAX,
                left,
                name: names,
            });
            continue;
        }
        if roll < 60 && !branches.is_empty() {
            let at = random.below(branches.len());
            let branch = &mut branches[at];
            let base = if branch.tip == usize::MAX {
                trunk
            } else {
                Some(branch.tip)
            };
            parents.push(base.into_iter().collect());
            trunk_flags.push(false);
            branch.tip = next;
            branch.left = branch.left.saturating_sub(1);
            if branch.left == 0 {
                let done = branches.swap_remove(at);
                parents.push(trunk.into_iter().chain([done.tip]).collect());
                trunk_flags.push(true);
                trunk = Some(next + 1);
            }
            continue;
        }
        parents.push(trunk.into_iter().collect());
        trunk_flags.push(true);
        trunk = Some(next);
    }
    parents.truncate(count);
    let id = |n: usize| ObjectId::parse(&format!("{n:040x}")).expect("hex id");
    let tips: Vec<(usize, usize)> = branches
        .iter()
        .filter(|branch| branch.tip < count)
        .map(|branch| (branch.tip, branch.name))
        .collect();
    let head = trunk.filter(|&tip| tip < count);
    let commits = (0..count)
        .rev()
        .map(|n| {
            let mut refs = Vec::new();
            if Some(n) == head {
                refs.push(Ref {
                    kind: RefKind::Head,
                    name: "main".into(),
                });
            }
            for &(_, name) in tips.iter().filter(|(tip, _)| *tip == n) {
                refs.push(Ref {
                    kind: RefKind::Local,
                    name: format!("feature-{name}"),
                });
            }
            Commit {
                id: id(n),
                parents: parents[n].iter().map(|&p| id(p)).collect(),
                refs,
                author: "A. Author".into(),
                time: i64::try_from(n).expect("fits"),
                subject: format!("Commit {n}"),
            }
        })
        .collect();
    let mut chain = Vec::new();
    let mut at = head;
    while let Some(n) = at {
        debug_assert!(trunk_flags[n]);
        chain.push(id(n));
        at = parents[n].first().copied();
    }
    (chain, commits)
}

fn resident() -> usize {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("VmRSS:"))
                .and_then(|kib| kib.trim().trim_end_matches(" kB").parse::<usize>().ok())
        })
        .map_or(0, |kib| kib * 1024)
}

#[allow(clippy::cast_precision_loss)]
fn mib(bytes: usize) -> f64 {
    bytes as f64 / MIB
}
