//! How often and how lately files were looked at, as zoxide weighs
//! directories, to put them first in the file picker.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::path_text;

/// Paths kept at most.
pub const FRECENCY_LEN: usize = 2000;
/// Past this sum of counts every count is aged.
const AGING_SUM: f64 = 10_000.0;
const AGING: f64 = 0.9;
/// The most a score adds to a match: one matched char in `nucleo`.
pub const FRECENCY_BONUS: u32 = 16;

const HOUR: u64 = 60 * 60;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;

/// One path's visits: how many, and the last one in Unix seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Visit {
    #[serde(with = "path_text::serde")]
    pub path: PathBuf,
    pub count: f64,
    pub last: u64,
}

/// What a count weighs `age` seconds after its last visit.
#[must_use]
pub fn weight(age: u64) -> f64 {
    match age {
        age if age < HOUR => 4.0,
        age if age < DAY => 2.0,
        age if age < WEEK => 1.0,
        _ => 0.25,
    }
}

/// What a score adds to the matcher's: `round(4 ln(1 + score))`, at most
/// `FRECENCY_BONUS`.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn bonus(score: f64) -> u32 {
    let bonus = (4.0 * score.max(0.0).ln_1p()).round();
    (bonus as u32).min(FRECENCY_BONUS)
}

/// Both lists' visits as one: the counts of a path added, its newer time
/// kept; then aged when the counts sum past 10 000 (each times 0.9, those
/// under 1 dropped) and cut to the `FRECENCY_LEN` best scored at the newest
/// time, in path order.
#[must_use]
pub fn merge(file: &[Visit], run: &[Visit]) -> Vec<Visit> {
    let mut all: BTreeMap<&Path, (f64, u64)> = BTreeMap::new();
    for visit in file.iter().chain(run) {
        if !visit.count.is_finite() || visit.count <= 0.0 {
            continue;
        }
        let entry = all.entry(&visit.path).or_default();
        entry.0 += visit.count;
        entry.1 = entry.1.max(visit.last);
    }
    let mut visits: Vec<Visit> = all
        .into_iter()
        .map(|(path, (count, last))| Visit {
            path: path.to_path_buf(),
            count,
            last,
        })
        .collect();
    age(&mut visits);
    if visits.len() > FRECENCY_LEN {
        let now = visits.iter().map(|visit| visit.last).max().unwrap_or(0);
        visits.sort_by(|a, b| {
            score(b, now)
                .total_cmp(&score(a, now))
                .then_with(|| a.path.cmp(&b.path))
        });
        visits.truncate(FRECENCY_LEN);
        visits.sort_by(|a, b| a.path.cmp(&b.path));
    }
    visits
}

fn age(visits: &mut Vec<Visit>) {
    let sum: f64 = visits.iter().map(|visit| visit.count).sum();
    if sum > AGING_SUM {
        for visit in visits.iter_mut() {
            visit.count *= AGING;
        }
        visits.retain(|visit| visit.count >= 1.0);
    }
}

fn score(visit: &Visit, now: u64) -> f64 {
    visit.count * weight(now.saturating_sub(visit.last))
}

/// The visits known: those read at start with this run's added, and this
/// run's alone, for the merge.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Frecency {
    known: BTreeMap<PathBuf, (f64, u64)>,
    own: BTreeMap<PathBuf, (f64, u64)>,
}

impl Frecency {
    pub(crate) fn seed(&mut self, visits: Vec<Visit>) {
        self.known = visits
            .into_iter()
            .filter(|visit| visit.count.is_finite() && visit.count > 0.0)
            .map(|visit| (visit.path, (visit.count, visit.last)))
            .collect();
        for (path, &(count, last)) in &self.own {
            let entry = self.known.entry(path.clone()).or_default();
            entry.0 += count;
            entry.1 = entry.1.max(last);
        }
    }

    /// A visit of `path` at `now`, Unix seconds; nothing when it was
    /// visited in the same second. The counts age first when the visit
    /// takes their sum past 10 000.
    pub(crate) fn visit(&mut self, path: &Path, now: u64) {
        if self
            .known
            .get(path)
            .is_some_and(|&(count, last)| count > 0.0 && last >= now)
        {
            return;
        }
        let sum: f64 = self.known.values().map(|(count, _)| count).sum();
        if sum + 1.0 > AGING_SUM {
            for (count, _) in self.known.values_mut() {
                *count *= AGING;
            }
            self.known.retain(|_, (count, _)| *count >= 1.0);
        }
        for map in [&mut self.known, &mut self.own] {
            let entry = map.entry(path.to_path_buf()).or_default();
            entry.0 += 1.0;
            entry.1 = entry.1.max(now);
        }
    }

    /// The path's count weighed by the age of its last visit; 0 unknown.
    pub(crate) fn score(&self, path: &Path, now: u64) -> f64 {
        self.known.get(path).map_or(0.0, |&(count, last)| {
            count * weight(now.saturating_sub(last))
        })
    }

    /// This run's visits.
    pub(crate) fn own(&self) -> Vec<Visit> {
        self.own
            .iter()
            .map(|(path, &(count, last))| Visit {
                path: path.clone(),
                count,
                last,
            })
            .collect()
    }
}

/// `visits` less `written`: the counts not yet written of each path, the
/// time as `visits` has it.
#[must_use]
pub fn unwritten(visits: &[Visit], written: &[Visit]) -> Vec<Visit> {
    visits
        .iter()
        .filter_map(|visit| {
            let done = written
                .iter()
                .find(|old| old.path == visit.path)
                .map_or(0.0, |old| old.count);
            let count = visit.count - done;
            (count > 0.0).then(|| Visit {
                count,
                ..visit.clone()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn visit(path: &str, count: f64, last: u64) -> Visit {
        Visit {
            path: PathBuf::from(path),
            count,
            last,
        }
    }

    #[test]
    fn ages_weigh_by_bucket() {
        assert_eq!(weight(0), 4.0);
        assert_eq!(weight(HOUR - 1), 4.0);
        assert_eq!(weight(HOUR), 2.0);
        assert_eq!(weight(DAY), 1.0);
        assert_eq!(weight(WEEK - 1), 1.0);
        assert_eq!(weight(WEEK), 0.25);
    }

    #[test]
    fn the_bonus_grows_slowly_and_stops_at_one_char() {
        assert_eq!(bonus(0.0), 0);
        assert_eq!(bonus(-3.0), 0);
        assert_eq!(bonus(1.0), 3);
        assert_eq!(bonus(4.0), 6);
        assert_eq!(bonus(53.0), 16);
        assert_eq!(bonus(1e9), FRECENCY_BONUS);
    }

    #[test]
    fn visits_count_once_a_second_and_score_by_age() {
        let mut frecency = Frecency::default();
        let a = Path::new("/a");
        frecency.visit(a, 100);
        frecency.visit(a, 100);
        assert_eq!(frecency.score(a, 100), 4.0);
        frecency.visit(a, 101);
        assert_eq!(frecency.score(a, 101 + DAY), 2.0);
        assert_eq!(frecency.score(Path::new("/b"), 0), 0.0);
        assert_eq!(frecency.own(), [visit("/a", 2.0, 101)]);
    }

    #[test]
    fn a_seed_keeps_this_runs_visits() {
        let mut frecency = Frecency::default();
        frecency.visit(Path::new("/a"), 50);
        frecency.seed(vec![
            visit("/a", 3.0, 10),
            visit("/b", 1.0, 70),
            visit("/c", f64::NAN, 1),
        ]);
        assert_eq!(frecency.score(Path::new("/a"), 50), 16.0);
        assert_eq!(frecency.score(Path::new("/b"), 70), 4.0);
        assert_eq!(frecency.score(Path::new("/c"), 1), 0.0);
        assert_eq!(frecency.own(), [visit("/a", 1.0, 50)]);
    }

    #[test]
    fn a_merge_adds_counts_and_keeps_the_newer_time() {
        let merged = merge(
            &[visit("/a", 2.0, 10), visit("/b", 1.0, 30)],
            &[
                visit("/a", 1.0, 20),
                visit("/c", 1.0, 5),
                visit("/d", 0.0, 9),
            ],
        );
        assert_eq!(
            merged,
            [
                visit("/a", 3.0, 20),
                visit("/b", 1.0, 30),
                visit("/c", 1.0, 5)
            ]
        );
    }

    #[test]
    fn a_big_sum_ages_the_counts() {
        let merged = merge(&[visit("/a", 10_000.0, 1), visit("/b", 1.0, 1)], &[]);
        assert_eq!(merged, [visit("/a", 9000.0, 1)]);
        let mut frecency = Frecency::default();
        frecency.seed(vec![visit("/a", 10_000.0, 1), visit("/b", 1.05, 1)]);
        frecency.visit(Path::new("/c"), 2);
        assert_eq!(frecency.score(Path::new("/b"), 2), 0.0);
        assert_eq!(frecency.score(Path::new("/c"), 2), 4.0);
        assert_eq!(frecency.score(Path::new("/a"), 2), 36_000.0);
    }

    #[test]
    fn the_best_paths_stay_past_the_cap() {
        let many: Vec<Visit> = (0..FRECENCY_LEN + 5)
            .map(|n| visit(&format!("/p{n:05}"), 1.0, 0))
            .chain([visit("/zz", 2.0, 0)])
            .collect();
        let merged = merge(&many, &[]);
        assert_eq!(merged.len(), FRECENCY_LEN);
        assert!(merged.iter().any(|visit| visit.path == Path::new("/zz")));
        assert!(
            !merged
                .iter()
                .any(|visit| visit.path == Path::new("/p02004"))
        );
    }

    #[test]
    fn written_visits_are_not_counted_twice() {
        let all = [visit("/a", 3.0, 9), visit("/b", 1.0, 4)];
        let written = [visit("/a", 2.0, 5), visit("/b", 1.0, 4)];
        assert_eq!(unwritten(&all, &written), [visit("/a", 1.0, 9)]);
        assert_eq!(unwritten(&all, &[]), all);
    }

    proptest! {
        #[test]
        fn the_bonus_never_passes_one_char(score in 0.0f64..1e12) {
            prop_assert!(bonus(score) <= FRECENCY_BONUS);
        }
    }
}
