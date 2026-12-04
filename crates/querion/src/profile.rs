use std::fmt::Write as _;
use std::time::Duration;

const FRAMES: usize = 1024;
const JOBS: usize = 256;

/// The time one presented frame spent in each phase of `redraw`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameSample {
    /// From the key that caused the frame to the frame's start.
    pub(crate) key_wait: Option<Duration>,
    /// Viewports and the compositor's frame.
    pub(crate) layout: Duration,
    pub(crate) prepare: Duration,
    /// Render, submit and present.
    pub(crate) draw: Duration,
    pub(crate) key_to_present: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobKind {
    Fonts,
    Open,
    Save,
    Check,
    Paste,
    RecoveryWrite,
    RecoveryScan,
    RecoveryRestore,
    SessionWrite,
    Find,
    Words,
    ListFiles,
    Grep,
    ListDir,
    Rank,
    Preview,
    Parse,
    Symbols,
    FileOps,
    Git,
    GitStatus,
    GitLog,
    GitCommit,
    GitReword,
    GitBranch,
    GitSync,
    GitOperation,
    Logo,
    Config,
}

impl JobKind {
    const ALL: [Self; 29] = [
        Self::Fonts,
        Self::Open,
        Self::Save,
        Self::Check,
        Self::Paste,
        Self::RecoveryWrite,
        Self::RecoveryScan,
        Self::RecoveryRestore,
        Self::SessionWrite,
        Self::Find,
        Self::Words,
        Self::ListFiles,
        Self::Grep,
        Self::ListDir,
        Self::Rank,
        Self::Preview,
        Self::Parse,
        Self::Symbols,
        Self::FileOps,
        Self::Git,
        Self::GitStatus,
        Self::GitLog,
        Self::GitCommit,
        Self::GitReword,
        Self::GitBranch,
        Self::GitSync,
        Self::GitOperation,
        Self::Logo,
        Self::Config,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Fonts => "fonts",
            Self::Open => "open",
            Self::Save => "save",
            Self::Check => "disk check",
            Self::Paste => "paste",
            Self::RecoveryWrite => "recovery write",
            Self::RecoveryScan => "recovery scan",
            Self::RecoveryRestore => "recovery restore",
            Self::SessionWrite => "session write",
            Self::Find => "search",
            Self::Words => "word index",
            Self::ListFiles => "file list",
            Self::Grep => "grep",
            Self::ListDir => "directory list",
            Self::Rank => "picker rank",
            Self::Preview => "preview",
            Self::Parse => "parse",
            Self::Symbols => "outline",
            Self::FileOps => "file operations",
            Self::Git => "git",
            Self::GitStatus => "git status",
            Self::GitLog => "git log",
            Self::GitCommit => "git commit",
            Self::GitReword => "git reword",
            Self::GitBranch => "git branch",
            Self::GitSync => "git sync",
            Self::GitOperation => "git operation",
            Self::Logo => "logo",
            Self::Config => "config read",
        }
    }
}

/// The newest `capacity` values; it allocates once, up front.
#[derive(Debug)]
struct Ring<T> {
    items: Vec<T>,
    next: usize,
    capacity: usize,
}

impl<T: Copy> Ring<T> {
    fn new(capacity: usize) -> Self {
        Self {
            items: Vec::with_capacity(capacity),
            next: 0,
            capacity,
        }
    }

    fn push(&mut self, value: T) {
        if self.items.len() < self.capacity {
            self.items.push(value);
        } else {
            self.items[self.next] = value;
        }
        self.next = (self.next + 1) % self.capacity;
    }

    fn clear(&mut self) {
        self.items.clear();
        self.next = 0;
    }

    fn values(&self) -> &[T] {
        &self.items
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Summary {
    pub(crate) p50: Duration,
    pub(crate) p99: Duration,
    pub(crate) max: Duration,
    pub(crate) count: usize,
}

/// Nearest-rank percentiles; `None` for no values.
pub(crate) fn summary(mut values: Vec<Duration>) -> Option<Summary> {
    values.sort_unstable();
    let rank = |percent: usize| values[(values.len() * percent).div_ceil(100) - 1];
    let max = *values.last()?;
    Some(Summary {
        p50: rank(50),
        p99: rank(99),
        max,
        count: values.len(),
    })
}

/// What `:profile` shows: one status line and a table for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) status: String,
    pub(crate) table: String,
}

/// Frame phase and background job timings of the session.
#[derive(Debug)]
pub(crate) struct Profile {
    frames: Ring<FrameSample>,
    jobs: Ring<(JobKind, Duration)>,
    first_frame: Option<Duration>,
}

impl Profile {
    pub(crate) fn new() -> Self {
        Self::with_capacity(FRAMES, JOBS)
    }

    fn with_capacity(frames: usize, jobs: usize) -> Self {
        Self {
            frames: Ring::new(frames),
            jobs: Ring::new(jobs),
            first_frame: None,
        }
    }

    pub(crate) fn frame(&mut self, sample: FrameSample) {
        self.frames.push(sample);
    }

    pub(crate) fn job(&mut self, kind: JobKind, took: Duration) {
        self.jobs.push((kind, took));
    }

    pub(crate) fn first_frame(&mut self, took: Duration) {
        self.first_frame = Some(took);
    }

    pub(crate) const fn first_frame_shown(&self) -> bool {
        self.first_frame.is_some()
    }

    /// Summarizes the samples since the last report and clears them; the
    /// startup time stays.
    pub(crate) fn report(&mut self, build: &str) -> Report {
        let frames = self.frames.values();
        let column = |field: fn(&FrameSample) -> Option<Duration>| -> Vec<Duration> {
            frames.iter().filter_map(field).collect()
        };
        let key_to_present = summary(column(|s| s.key_to_present));
        let status = match (frames.len(), key_to_present) {
            (0, _) => format!("no frames drawn since the last report ({build} build)"),
            (count, None) => format!("{count} frames, none after a key ({build} build)"),
            (count, Some(s)) => format!(
                "key to present p50 {} µs, p99 {} µs, {count} frames ({build} build)",
                s.p50.as_micros(),
                s.p99.as_micros()
            ),
        };
        let mut table = format!(
            "profile of {} frames, {build} build\n  {:<22}{:>10}{:>10}{:>10}{:>9}\n",
            frames.len(),
            "phase (µs)",
            "p50",
            "p99",
            "max",
            "samples"
        );
        let rows: [(&str, Option<Summary>); 5] = [
            ("key to frame start", summary(column(|s| s.key_wait))),
            ("layout", summary(column(|s| Some(s.layout)))),
            ("prepare", summary(column(|s| Some(s.prepare)))),
            ("draw and present", summary(column(|s| Some(s.draw)))),
            ("key to present", key_to_present),
        ];
        for (name, summary) in rows {
            row(&mut table, name, summary);
        }
        for kind in JobKind::ALL {
            let times = self
                .jobs
                .values()
                .iter()
                .filter(|(job, _)| *job == kind)
                .map(|(_, took)| *took)
                .collect();
            if let Some(summary) = summary(times) {
                row(&mut table, kind.name(), Some(summary));
            }
        }
        match self.first_frame {
            Some(took) => {
                let _ = write!(table, "  startup to first frame {} µs", took.as_micros());
            }
            None => table.push_str("  no frame shown yet"),
        }
        self.frames.clear();
        self.jobs.clear();
        Report { status, table }
    }
}

fn row(out: &mut String, name: &str, summary: Option<Summary>) {
    let _ = match summary {
        Some(s) => writeln!(
            out,
            "  {name:<22}{:>10}{:>10}{:>10}{:>9}",
            s.p50.as_micros(),
            s.p99.as_micros(),
            s.max.as_micros(),
            s.count
        ),
        None => writeln!(out, "  {name:<22}{:>39}", "none"),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(values: &[u64]) -> Vec<Duration> {
        values.iter().copied().map(Duration::from_millis).collect()
    }

    fn sample(ms: u64, key: Option<u64>) -> FrameSample {
        FrameSample {
            key_wait: key.map(|_| Duration::from_micros(10)),
            layout: Duration::from_millis(ms),
            prepare: Duration::from_millis(ms * 2),
            draw: Duration::from_millis(ms * 3),
            key_to_present: key.map(Duration::from_millis),
        }
    }

    #[test]
    fn no_values_have_no_summary() {
        assert_eq!(summary(Vec::new()), None);
    }

    #[test]
    fn one_value_is_every_percentile() {
        let s = summary(ms(&[7])).unwrap_or_else(|| panic!("a summary"));
        assert_eq!(
            (s.p50, s.p99, s.max, s.count),
            (ms(&[7])[0], ms(&[7])[0], ms(&[7])[0], 1)
        );
    }

    #[test]
    fn percentiles_use_the_nearest_rank() {
        let even = summary(ms(&[4, 1, 3, 2])).unwrap_or_else(|| panic!("a summary"));
        assert_eq!(
            (even.p50, even.p99, even.max, even.count),
            (
                Duration::from_millis(2),
                Duration::from_millis(4),
                Duration::from_millis(4),
                4
            )
        );
        let odd = summary(ms(&[5, 1, 4, 2, 3])).unwrap_or_else(|| panic!("a summary"));
        assert_eq!(odd.p50, Duration::from_millis(3));
        let hundred: Vec<u64> = (1..=100).rev().collect();
        let s = summary(ms(&hundred)).unwrap_or_else(|| panic!("a summary"));
        assert_eq!(
            (s.p50, s.p99, s.max),
            (
                Duration::from_millis(50),
                Duration::from_millis(99),
                Duration::from_millis(100)
            )
        );
        let two_hundred: Vec<u64> = (1..=200).collect();
        let s = summary(ms(&two_hundred)).unwrap_or_else(|| panic!("a summary"));
        assert_eq!(
            (s.p50, s.p99),
            (Duration::from_millis(100), Duration::from_millis(198))
        );
    }

    #[test]
    fn a_full_ring_keeps_the_newest_values() {
        let mut ring = Ring::new(FRAMES);
        for n in 0..1100 {
            ring.push(n);
        }
        assert_eq!(ring.values().len(), FRAMES);
        assert_eq!(ring.values().iter().min(), Some(&76));
        assert_eq!(ring.values().iter().max(), Some(&1099));
        assert_eq!(ring.items.capacity(), FRAMES);
        ring.clear();
        assert_eq!(ring.values(), [0_i32; 0]);
        ring.push(5);
        ring.push(6);
        assert_eq!(ring.values(), [5, 6]);
    }

    #[test]
    fn a_report_with_no_frames_says_so() {
        let mut profile = Profile::new();
        let report = profile.report("debug");
        assert_eq!(
            report.status,
            "no frames drawn since the last report (debug build)"
        );
        assert!(
            report
                .table
                .starts_with("profile of 0 frames, debug build\n")
        );
        assert!(report.table.contains("  layout  "));
        assert!(report.table.ends_with("  no frame shown yet"));
    }

    #[test]
    fn a_report_without_keys_counts_the_frames() {
        let mut profile = Profile::new();
        profile.frame(sample(1, None));
        profile.frame(sample(2, None));
        let report = profile.report("release");
        assert_eq!(report.status, "2 frames, none after a key (release build)");
        assert!(
            report
                .table
                .contains(&format!("  {:<22}{:>39}\n", "key to present", "none"))
        );
        assert!(report.table.contains(&format!(
            "  {:<22}{:>10}{:>10}{:>10}{:>9}\n",
            "layout", 1000, 2000, 2000, 2
        )));
    }

    #[test]
    fn a_report_summarizes_keys_and_jobs_then_clears() {
        let mut profile = Profile::with_capacity(8, 8);
        profile.first_frame(Duration::from_micros(1500));
        for key in [3, 1, 2] {
            profile.frame(sample(1, Some(key)));
        }
        profile.frame(sample(1, None));
        profile.job(JobKind::Save, Duration::from_micros(40));
        profile.job(JobKind::Open, Duration::from_micros(30));
        profile.job(JobKind::Save, Duration::from_micros(20));
        let report = profile.report("release");
        assert_eq!(
            report.status,
            "key to present p50 2000 µs, p99 3000 µs, 4 frames (release build)"
        );
        assert!(report.table.contains(&format!(
            "  {:<22}{:>10}{:>10}{:>10}{:>9}\n",
            "key to present", 2000, 3000, 3000, 3
        )));
        assert!(report.table.contains(&format!(
            "  {:<22}{:>10}{:>10}{:>10}{:>9}\n",
            "key to frame start", 10, 10, 10, 3
        )));
        assert!(report.table.contains(&format!(
            "  {:<22}{:>10}{:>10}{:>10}{:>9}\n",
            "draw and present", 3000, 3000, 3000, 4
        )));
        let open = report
            .table
            .find("  open ")
            .unwrap_or_else(|| panic!("open row"));
        let save = report
            .table
            .find("  save ")
            .unwrap_or_else(|| panic!("save row"));
        assert!(open < save);
        assert!(report.table.contains(&format!(
            "  {:<22}{:>10}{:>10}{:>10}{:>9}\n",
            "save", 20, 40, 40, 2
        )));
        assert!(!report.table.contains("fonts"));
        assert!(report.table.ends_with("  startup to first frame 1500 µs"));
        let again = profile.report("release");
        assert_eq!(
            again.status,
            "no frames drawn since the last report (release build)"
        );
        assert!(!again.table.contains("save"));
        assert!(again.table.ends_with("  startup to first frame 1500 µs"));
    }
}
