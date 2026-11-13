//! Replays moving down a picker list while the preview worker answers one
//! selection at a time, the newest waiting one first, as `Latest` does.
//! Times are in milliseconds.

/// What one file's preview costs on the worker and on the first frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct File {
    pub(crate) bytes: usize,
    pub(crate) decode: f64,
    pub(crate) parse: f64,
    pub(crate) frame: f64,
}

/// How the worker answers a selection; files over `cap` bytes are never
/// parsed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Candidate {
    /// Decode and parse, one answer.
    Cap { cap: usize },
    /// The plain text first, then the parse unless a newer selection
    /// came meanwhile.
    PlainFirst { cap: usize },
    /// One answer; a newer selection stops the parse `latency` after it
    /// comes.
    Cancel { cap: usize, latency: f64 },
    /// The plain text first, then the parse, stopped `latency` after a
    /// newer selection comes.
    PlainFirstCancel { cap: usize, latency: f64 },
    /// One answer; a parse past `budget` is given up for plain text.
    Budget { cap: usize, budget: f64 },
}

impl Candidate {
    const fn cap(self) -> usize {
        match self {
            Self::Cap { cap }
            | Self::PlainFirst { cap }
            | Self::Cancel { cap, .. }
            | Self::PlainFirstCancel { cap, .. }
            | Self::Budget { cap, .. } => cap,
        }
    }
}

/// A preview drawn for selection `index` at `at`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shown {
    index: usize,
    at: f64,
    colored: bool,
}

/// One selection's preview when the walk stops on it: how long until
/// some preview shows and until colors show, if they ever do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Wait {
    pub(crate) first: f64,
    pub(crate) colored: Option<f64>,
}

/// The walk over `files`, one selection every `step`: for each
/// selection the wait had the walk stopped there, and whether its
/// preview showed before the next selection came.
#[must_use]
pub(crate) fn replay(files: &[File], step: f64, candidate: Candidate) -> (Vec<Wait>, Vec<bool>) {
    let times = selection_times(files.len(), step);
    let waits = (0..files.len())
        .map(|stop| {
            let shown = run(&files[..=stop], &times[..=stop], candidate);
            let mine = shown.iter().filter(|shown| shown.index == stop);
            let first = mine
                .clone()
                .map(|shown| shown.at)
                .fold(f64::INFINITY, f64::min);
            let colored = mine
                .filter(|shown| shown.colored)
                .map(|shown| shown.at - times[stop])
                .next();
            Wait {
                first: first - times[stop],
                colored,
            }
        })
        .collect();
    let shown = run(files, &times, candidate);
    let seen = (0..files.len())
        .map(|index| {
            let next = times.get(index + 1).copied().unwrap_or(f64::INFINITY);
            shown
                .iter()
                .any(|shown| shown.index == index && shown.at < next)
        })
        .collect();
    (waits, seen)
}

fn selection_times(count: usize, step: f64) -> Vec<f64> {
    let mut times = Vec::with_capacity(count);
    let mut at = 0.0;
    for _ in 0..count {
        times.push(at);
        at += step;
    }
    times
}

/// The previews the worker draws for the selections made at `times`.
fn run(files: &[File], times: &[f64], candidate: Candidate) -> Vec<Shown> {
    let mut shown = Vec::new();
    let mut free = 0.0_f64;
    let mut started: Option<usize> = None;
    loop {
        let next = started.map_or(0, |index| index + 1);
        if next >= files.len() {
            break;
        }
        let start = free.max(times[next]);
        let index = times
            .iter()
            .rposition(|&at| at <= start)
            .unwrap_or(next)
            .max(next);
        started = Some(index);
        let job = Job {
            index,
            file: files[index],
            start,
            newer: times.get(index + 1).copied(),
        };
        free = job.answer(candidate, &mut shown);
    }
    shown
}

/// One selection the worker starts on at `start`; `newer` is when the
/// next selection comes, if one does.
#[derive(Debug, Clone, Copy)]
struct Job {
    index: usize,
    file: File,
    start: f64,
    newer: Option<f64>,
}

impl Job {
    /// Draws the job's previews into `shown`; returns when the worker is
    /// free again.
    fn answer(self, candidate: Candidate, shown: &mut Vec<Shown>) -> f64 {
        let parse = self.file.bytes <= candidate.cap();
        let decoded = self.start + self.file.decode;
        let done = decoded + self.file.parse;
        let mut show = |at: f64, colored: bool| {
            shown.push(Shown {
                index: self.index,
                at,
                colored,
            });
        };
        let colored = |show: &mut dyn FnMut(f64, bool)| {
            show(done + self.file.frame, true);
            done
        };
        let cancelled = self.newer.filter(|&newer| newer < done);
        match candidate {
            Candidate::Cap { .. } if parse => colored(&mut show),
            Candidate::PlainFirst { .. } | Candidate::PlainFirstCancel { .. } => {
                show(decoded, false);
                match (candidate, cancelled) {
                    _ if !parse => decoded,
                    (Candidate::PlainFirst { .. }, _)
                        if self.newer.is_some_and(|newer| newer <= decoded) =>
                    {
                        decoded
                    }
                    (Candidate::PlainFirstCancel { latency, .. }, Some(newer)) => {
                        newer.max(decoded) + latency
                    }
                    _ => colored(&mut show),
                }
            }
            Candidate::Cancel { latency, .. } if parse => match cancelled {
                Some(newer) => newer.max(decoded) + latency,
                None => colored(&mut show),
            },
            Candidate::Budget { budget, .. } if parse => {
                if self.file.parse <= budget {
                    colored(&mut show)
                } else {
                    show(decoded + budget, false);
                    decoded + budget
                }
            }
            _ => {
                show(decoded, false);
                decoded
            }
        }
    }
}

/// The walk's numbers for one candidate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Summary {
    /// Stops whose first preview shows within `fast` ms, in percent.
    pub(crate) fast: f64,
    pub(crate) worst: f64,
    /// Stops that get colors, in percent, and the longest wait for them.
    pub(crate) colored: f64,
    pub(crate) worst_colored: f64,
    /// Selections whose preview showed before the next one, in percent.
    pub(crate) seen: f64,
}

#[must_use]
pub(crate) fn summary(waits: &[Wait], seen: &[bool], fast: f64) -> Summary {
    let share = |count: usize, of: usize| {
        let (count, of) = (as_f64(count), as_f64(of.max(1)));
        100.0 * count / of
    };
    let colored: Vec<f64> = waits.iter().filter_map(|wait| wait.colored).collect();
    Summary {
        fast: share(
            waits.iter().filter(|wait| wait.first <= fast).count(),
            waits.len(),
        ),
        worst: waits.iter().map(|wait| wait.first).fold(0.0, f64::max),
        colored: share(colored.len(), waits.len()),
        worst_colored: colored.iter().copied().fold(0.0, f64::max),
        seen: share(seen.iter().filter(|&&seen| seen).count(), seen.len()),
    }
}

fn as_f64(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}
