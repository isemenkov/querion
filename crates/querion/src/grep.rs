//! Project grep: the files the file picker lists searched in parallel
//! with ripgrep's searcher, the matches sent back in batches.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use grep_matcher::{LineTerminator, Matcher};
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};
use ignore::{WalkBuilder, WalkState};
use log::debug;
use querion_core::Rope;
use querion_editor::{GREP_CAP, GrepAnswer, GrepMatch, GrepOptions, PickerId};

use crate::file::BOM;

/// Matches sent at most in one batch.
const BATCH: usize = 512;
const BATCH_TIME: Duration = Duration::from_millis(50);
/// Files up to this size are read whole, so a match knows its char in the
/// file; larger ones are read in a stream and give their line only.
const WHOLE_FILE: u64 = 64 * 1024 * 1024;
/// Walker threads at most.
const MAX_THREADS: usize = 8;

/// One search the editor asked for.
#[derive(Debug, Clone)]
pub(crate) struct GrepJob {
    pub(crate) picker: PickerId,
    pub(crate) search: u64,
    pub(crate) root: PathBuf,
    pub(crate) pattern: String,
    pub(crate) options: GrepOptions,
    /// Modified documents' text by path, searched in place of the file.
    pub(crate) documents: HashMap<PathBuf, Rope>,
    pub(crate) cap: usize,
    /// Whether git's global excludes file applies; off in tests.
    pub(crate) global: bool,
}

/// An answer for the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Grepped {
    pub(crate) picker: PickerId,
    pub(crate) search: u64,
    pub(crate) answer: GrepAnswer,
}

/// The matches found and not sent yet, shared by the walker's threads.
#[derive(Debug)]
struct Outgoing {
    matches: Vec<GrepMatch>,
    sent: Instant,
}

impl GrepJob {
    pub(crate) fn new(
        picker: PickerId,
        search: u64,
        root: PathBuf,
        pattern: String,
        options: GrepOptions,
        documents: Vec<(PathBuf, Rope)>,
    ) -> Self {
        Self {
            picker,
            search,
            root,
            pattern,
            options,
            documents: documents.into_iter().collect(),
            cap: GREP_CAP,
            global: true,
        }
    }

    const fn answer(&self, answer: GrepAnswer) -> Grepped {
        Grepped {
            picker: self.picker,
            search: self.search,
            answer,
        }
    }

    pub(crate) fn failed(&self, message: String) -> Grepped {
        self.answer(GrepAnswer::Failed(message))
    }

    /// The matcher for the pattern: literal unless `regex`, smart case
    /// unless `case`, whole words when `word`; for files whose lines end
    /// in `\r\n` when `crlf`, so `$` matches before them.
    fn matcher(&self, crlf: bool) -> Result<RegexMatcher, String> {
        let mut builder = RegexMatcherBuilder::new();
        builder
            .case_smart(!self.options.case)
            .word(self.options.word)
            .fixed_strings(!self.options.regex);
        if crlf {
            builder.crlf(true);
        } else {
            builder.line_terminator(Some(b'\n'));
        }
        builder
            .build(&self.pattern)
            .map_err(|err| regex_error(&err.to_string()))
    }

    /// Searches the files under the root the file picker lists, on up to
    /// `MAX_THREADS` threads: modified documents in their text, files with
    /// a NUL byte skipped. Batches go to `deliver` every `BATCH` matches
    /// or `BATCH_TIME`; the rest is returned. Stops at the cap, or early
    /// when `stop` is set.
    pub(crate) fn run(&self, stop: &AtomicBool, deliver: impl Fn(Grepped) + Sync) -> Grepped {
        let (lf, crlf) = match self
            .matcher(false)
            .and_then(|lf| Ok((lf, self.matcher(true)?)))
        {
            Ok(matchers) => matchers,
            Err(message) => return self.failed(message),
        };
        if let Err(err) = fs::read_dir(&self.root) {
            return self.failed(format!("cannot search {}: {err}", self.root.display()));
        }
        let threads = thread::available_parallelism()
            .map_or(1, NonZeroUsize::get)
            .min(MAX_THREADS);
        let walker = WalkBuilder::new(&self.root)
            .standard_filters(true)
            .git_global(self.global)
            .follow_links(false)
            .threads(threads)
            .build_parallel();
        let found = AtomicUsize::new(0);
        let capped = AtomicBool::new(false);
        let outgoing = Mutex::new(Outgoing {
            matches: Vec::new(),
            sent: Instant::now(),
        });
        walker.run(|| {
            let mut engines = Engines {
                lf: Engine::new(lf.clone(), false),
                crlf: Engine::new(crlf.clone(), true),
            };
            let found = &found;
            let capped = &capped;
            let outgoing = &outgoing;
            let deliver = &deliver;
            Box::new(move |entry| {
                if stop.load(Ordering::Relaxed) || capped.load(Ordering::Relaxed) {
                    return WalkState::Quit;
                }
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(err) => {
                        debug!("grep: {err}");
                        return WalkState::Continue;
                    }
                };
                let is_file = entry.file_type().is_some_and(|kind| {
                    kind.is_file() || (kind.is_symlink() && entry.path().is_file())
                });
                if !is_file {
                    return WalkState::Continue;
                }
                let mut rows = self.search_file(&mut engines, entry.path());
                if rows.is_empty() {
                    return WalkState::Continue;
                }
                let before = found.fetch_add(rows.len(), Ordering::Relaxed);
                let left = self.cap.saturating_sub(before);
                if rows.len() >= left {
                    rows.truncate(left);
                    capped.store(true, Ordering::Relaxed);
                }
                let mut out = outgoing.lock().unwrap_or_else(PoisonError::into_inner);
                out.matches.extend(rows);
                if out.matches.len() >= BATCH || out.sent.elapsed() >= BATCH_TIME {
                    let batch = std::mem::take(&mut out.matches);
                    out.sent = Instant::now();
                    drop(out);
                    deliver(self.answer(GrepAnswer::Matches {
                        matches: batch,
                        done: false,
                        capped: false,
                    }));
                }
                if capped.load(Ordering::Relaxed) {
                    WalkState::Quit
                } else {
                    WalkState::Continue
                }
            })
        });
        let rest = outgoing
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
            .matches;
        let rest = if stop.load(Ordering::Relaxed) {
            Vec::new()
        } else {
            rest
        };
        self.answer(GrepAnswer::Matches {
            matches: rest,
            done: true,
            capped: capped.load(Ordering::Relaxed),
        })
    }

    /// The matches in one file, or in its modified document's text; none
    /// for a binary or unreadable file.
    fn search_file(&self, engines: &mut Engines, path: &Path) -> Vec<GrepMatch> {
        if let Some(text) = self.documents.get(path) {
            let bytes = text.to_string().into_bytes();
            return engines.of(&bytes).search(path, &bytes, self.cap);
        }
        let large = fs::metadata(path).is_ok_and(|meta| meta.len() > WHOLE_FILE);
        if large {
            let engine = &mut engines.lf;
            engine
                .searcher
                .set_binary_detection(BinaryDetection::quit(0));
            let mut sink = Collect::new(&engine.matcher, path, None, self.cap);
            if let Err(err) = engine
                .searcher
                .search_path(&engine.matcher, path, &mut sink)
            {
                debug!("grep: {}: {err}", path.display());
            }
            engine
                .searcher
                .set_binary_detection(BinaryDetection::none());
            return if sink.binary { Vec::new() } else { sink.out };
        }
        match fs::read(path) {
            Ok(bytes) => {
                let bytes = bytes.strip_prefix(BOM).unwrap_or(&bytes);
                if bytes.contains(&0) {
                    return Vec::new();
                }
                engines.of(bytes).search(path, bytes, self.cap)
            }
            Err(err) => {
                debug!("grep: {}: {err}", path.display());
                Vec::new()
            }
        }
    }
}

/// The last line of a regex error, which names what is wrong.
fn regex_error(message: &str) -> String {
    message
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(message)
        .trim_start_matches("error: ")
        .to_owned()
}

/// A searcher and its matcher, for files of one line ending.
struct Engine {
    searcher: Searcher,
    matcher: RegexMatcher,
}

impl Engine {
    fn new(matcher: RegexMatcher, crlf: bool) -> Self {
        let mut builder = SearcherBuilder::new();
        builder.line_number(true).bom_sniffing(false);
        if crlf {
            builder.line_terminator(LineTerminator::crlf());
        }
        Self {
            searcher: builder.build(),
            matcher,
        }
    }

    /// The matches in `bytes`, the whole text of `path`.
    fn search(&mut self, path: &Path, bytes: &[u8], cap: usize) -> Vec<GrepMatch> {
        let mut sink = Collect::new(&self.matcher, path, Some(bytes), cap);
        if let Err(err) = self.searcher.search_slice(&self.matcher, bytes, &mut sink) {
            debug!("grep: {}: {err}", path.display());
        }
        sink.out
    }
}

/// One thread's engines: for files whose first line ends in `\n` and
/// for those whose first ends in `\r\n`, as a document's line ending is
/// told.
struct Engines {
    lf: Engine,
    crlf: Engine,
}

impl Engines {
    fn of(&mut self, bytes: &[u8]) -> &mut Engine {
        let crlf = bytes
            .iter()
            .position(|&byte| byte == b'\n')
            .is_some_and(|at| at > 0 && bytes[at - 1] == b'\r');
        if crlf { &mut self.crlf } else { &mut self.lf }
    }
}

/// Chars in `bytes`: every byte that does not continue a UTF-8 sequence.
fn chars_in(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&byte| byte & 0xC0 != 0x80).count()
}

/// One file's matches, a row per match.
struct Collect<'a> {
    matcher: &'a RegexMatcher,
    path: &'a Path,
    /// The whole file, when read whole.
    bytes: Option<&'a [u8]>,
    /// The byte the chars were counted up to and their count.
    counted: (usize, usize),
    cap: usize,
    out: Vec<GrepMatch>,
    binary: bool,
}

impl<'a> Collect<'a> {
    const fn new(
        matcher: &'a RegexMatcher,
        path: &'a Path,
        bytes: Option<&'a [u8]>,
        cap: usize,
    ) -> Self {
        Self {
            matcher,
            path,
            bytes,
            counted: (0, 0),
            cap,
            out: Vec::new(),
            binary: false,
        }
    }

    /// The char at byte `at` of the whole file.
    fn char_at(&mut self, at: usize) -> Option<usize> {
        let bytes = self.bytes?;
        let (from, count) = self.counted;
        let at = at.min(bytes.len()).max(from);
        let count = count + chars_in(&bytes[from..at]);
        self.counted = (at, count);
        Some(count)
    }
}

impl Sink for Collect<'_> {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, found: &SinkMatch<'_>) -> Result<bool, io::Error> {
        let line_bytes = found.bytes();
        let content = line_bytes
            .strip_suffix(b"\n")
            .map_or(line_bytes, |line| line.strip_suffix(b"\r").unwrap_or(line));
        let line = found.line_number().map_or(0, |n| {
            usize::try_from(n.saturating_sub(1)).unwrap_or(usize::MAX)
        });
        let offset = usize::try_from(found.absolute_byte_offset()).unwrap_or(usize::MAX);
        let mut ranges = Vec::new();
        let searched = self.matcher.find_iter(content, |m| {
            if !m.is_empty() || ranges.is_empty() {
                ranges.push(m.start()..m.end());
            }
            true
        });
        if searched.is_err() {
            return Ok(true);
        }
        if ranges.len() > 1 {
            ranges.retain(|range| !range.is_empty());
        }
        let text = String::from_utf8_lossy(content).into_owned();
        for range in ranges {
            let start = chars_in(&content[..range.start]);
            let end = start + chars_in(&content[range.clone()]);
            let at = self.char_at(offset.saturating_add(range.start));
            self.out.push(GrepMatch {
                path: self.path.to_path_buf(),
                line,
                text: text.clone(),
                range: start..end,
                start: at,
            });
            if self.out.len() >= self.cap {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn binary_data(&mut self, _: &Searcher, _: u64) -> Result<bool, io::Error> {
        self.binary = true;
        self.out.clear();
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::test_dir::TestDir;

    fn write(dir: &Path, path: &str, text: &[u8]) {
        let path = dir.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|err| panic!("{err}"));
        }
        fs::write(path, text).unwrap_or_else(|err| panic!("{err}"));
    }

    fn tree() -> TestDir {
        let dir = TestDir::new("grep");
        let root = dir.path();
        fs::create_dir(root.join(".git")).unwrap_or_else(|err| panic!("{err}"));
        write(root, ".gitignore", b"*.log\n");
        write(root, "a.rs", b"fn rank() {}\nlet x = rank(1);\nRank\n");
        write(root, "b.txt", b"call (rank) here\nfrank\n");
        write(root, "skip.log", b"rank\n");
        write(root, ".hidden", b"rank\n");
        write(root, "bin.dat", b"rank\0rank\n");
        write(root, "crlf.txt", b"one rank\r\ntwo\r\n");
        write(root, "bom.txt", b"\xEF\xBB\xBFrank first\n");
        dir
    }

    fn job(root: &Path, pattern: &str, options: GrepOptions) -> GrepJob {
        GrepJob {
            global: false,
            ..GrepJob::new(
                picker(),
                1,
                root.to_path_buf(),
                pattern.to_owned(),
                options,
                Vec::new(),
            )
        }
    }

    /// Every match as `<file>:<line>:<start>-<end>`, sorted, and whether
    /// the search stopped at the cap.
    fn found(job: &GrepJob) -> (BTreeSet<String>, bool, Vec<GrepMatch>) {
        let batches = Mutex::new(Vec::new());
        let last = job.run(&AtomicBool::new(false), |batch| {
            batches
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(batch);
        });
        let mut all = Vec::new();
        for batch in batches.into_inner().unwrap_or_else(PoisonError::into_inner) {
            let GrepAnswer::Matches {
                matches,
                done: false,
                ..
            } = batch.answer
            else {
                panic!("{batch:?}");
            };
            all.extend(matches);
        }
        let GrepAnswer::Matches {
            matches,
            done: true,
            capped,
        } = last.answer
        else {
            panic!("{last:?}");
        };
        all.extend(matches);
        let names = all
            .iter()
            .map(|m| {
                let name = m.path.strip_prefix(&job.root).unwrap_or(&m.path).display();
                format!("{name}:{}:{}-{}", m.line + 1, m.range.start, m.range.end)
            })
            .collect();
        (names, capped, all)
    }

    fn names(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn literal_text_with_regex_chars_and_smart_case() {
        let dir = tree();
        let (got, capped, _) = found(&job(dir.path(), "(rank)", GrepOptions::default()));
        assert_eq!(got, names(&["b.txt:1:5-11"]));
        assert!(!capped);
        let (got, ..) = found(&job(dir.path(), "rank", GrepOptions::default()));
        assert_eq!(
            got,
            names(&[
                "a.rs:1:3-7",
                "a.rs:2:8-12",
                "a.rs:3:0-4",
                "b.txt:1:6-10",
                "b.txt:2:1-5",
                "crlf.txt:1:4-8",
                "bom.txt:1:0-4",
            ])
        );
        let (got, ..) = found(&job(dir.path(), "Rank", GrepOptions::default()));
        assert_eq!(got, names(&["a.rs:3:0-4"]));
    }

    #[test]
    fn regex_case_and_word_options() {
        let dir = tree();
        let regex = GrepOptions {
            regex: true,
            ..GrepOptions::default()
        };
        let (got, ..) = found(&job(dir.path(), "^r.nk", regex));
        assert_eq!(got, names(&["a.rs:3:0-4", "bom.txt:1:0-4"]));
        let (got, ..) = found(&job(dir.path(), "rank$", regex));
        assert_eq!(got, names(&["a.rs:3:0-4", "b.txt:2:1-5", "crlf.txt:1:4-8"]));
        let case = GrepOptions {
            case: true,
            ..GrepOptions::default()
        };
        let (got, ..) = found(&job(dir.path(), "rank", case));
        assert!(!got.contains("a.rs:3:0-4"));
        let word = GrepOptions {
            word: true,
            ..GrepOptions::default()
        };
        let (got, ..) = found(&job(dir.path(), "rank", word));
        assert!(!got.contains("b.txt:2:1-5"));
        assert!(got.contains("b.txt:1:6-10"));
        let failed = job(dir.path(), "(", regex).run(&AtomicBool::new(false), |_| {});
        assert!(matches!(failed.answer, GrepAnswer::Failed(_)), "{failed:?}");
    }

    #[test]
    fn matches_know_their_char_in_the_file() {
        let dir = tree();
        let (_, _, all) = found(&job(dir.path(), "rank", GrepOptions::default()));
        let place = |file: &str, line: usize| {
            all.iter()
                .find(|m| m.path.ends_with(file) && m.line == line)
                .map(|m| (m.text.clone(), m.start))
        };
        assert_eq!(
            place("a.rs", 1),
            Some(("let x = rank(1);".to_owned(), Some(21)))
        );
        assert_eq!(
            place("bom.txt", 0),
            Some(("rank first".to_owned(), Some(0)))
        );
        assert_eq!(place("crlf.txt", 0), Some(("one rank".to_owned(), Some(4))));
    }

    #[test]
    fn a_modified_document_is_searched_in_its_text() {
        let dir = tree();
        let mut job = job(dir.path(), "rank", GrepOptions::default());
        job.documents
            .insert(dir.path().join("a.rs"), Rope::from_str("é rank\n"));
        let (got, _, all) = found(&job);
        assert!(got.contains("a.rs:1:2-6"));
        assert!(!got.contains("a.rs:2:8-12"));
        let edited = all.iter().find(|m| m.path.ends_with("a.rs"));
        assert_eq!(edited.map(|m| m.start), Some(Some(2)));
    }

    #[test]
    fn the_cap_stops_the_search() {
        let dir = TestDir::new("grep-cap");
        for n in 0..20 {
            write(dir.path(), &format!("f{n}.txt"), b"x\nx\nx\n");
        }
        let mut capped_job = job(dir.path(), "x", GrepOptions::default());
        capped_job.cap = 10;
        let (got, capped, _) = found(&capped_job);
        assert_eq!((got.len(), capped), (10, true));
    }

    #[test]
    fn a_stopped_search_sends_nothing_more() {
        let dir = tree();
        let stop = AtomicBool::new(true);
        let last = job(dir.path(), "rank", GrepOptions::default()).run(&stop, |_| {
            panic!("no batch after a stop");
        });
        assert_eq!(
            last.answer,
            GrepAnswer::Matches {
                matches: Vec::new(),
                done: true,
                capped: false
            }
        );
    }

    #[test]
    fn errors_name_the_problem() {
        assert_eq!(
            regex_error("regex parse error:\n    (\n    ^\nerror: unclosed group"),
            "unclosed group"
        );
    }

    fn picker() -> PickerId {
        super::tests_picker()
    }
}

#[cfg(test)]
mod timings {
    use std::fmt::Write as _;

    use super::*;
    use crate::test_dir::TestDir;

    /// Time to the first batch and to the end of `job`, in milliseconds,
    /// and the matches found; the best of `runs`.
    fn timed(job: &GrepJob, runs: usize) -> (f64, f64, usize) {
        let mut best = (f64::MAX, f64::MAX, 0);
        for _ in 0..runs {
            let start = Instant::now();
            let first = Mutex::new(None);
            let count = AtomicUsize::new(0);
            let last = job.run(&AtomicBool::new(false), |batch| {
                first
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_or_insert_with(|| start.elapsed());
                if let GrepAnswer::Matches { matches, .. } = batch.answer {
                    count.fetch_add(matches.len(), Ordering::Relaxed);
                }
            });
            let total = start.elapsed();
            if let GrepAnswer::Matches { matches, .. } = last.answer {
                count.fetch_add(matches.len(), Ordering::Relaxed);
            }
            let first = first
                .into_inner()
                .unwrap_or_else(PoisonError::into_inner)
                .unwrap_or(total);
            let ms = |d: Duration| d.as_secs_f64() * 1000.0;
            if ms(total) < best.1 {
                best = (ms(first), ms(total), count.load(Ordering::Relaxed));
            }
        }
        best
    }

    fn generated(files: usize) -> TestDir {
        let dir = TestDir::new("grep-timing");
        let mut text = String::new();
        for line in 0..40 {
            let _ = writeln!(
                text,
                "fn item_{line}(value: usize) -> usize {{ value + {line} }}"
            );
        }
        for n in 0..files {
            let path = dir.path().join(format!(
                "crate{}/src/module{}/file_{n}.rs",
                n % 97,
                n % 1009
            ));
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap_or_else(|err| panic!("{err}"));
            }
            let body = if n % 100 == 0 {
                format!("{text}fn rank_{n}() {{}}\n")
            } else {
                text.clone()
            };
            fs::write(path, body).unwrap_or_else(|err| panic!("{err}"));
        }
        dir
    }

    fn job(root: &Path, pattern: &str) -> GrepJob {
        GrepJob {
            picker: super::tests_picker(),
            search: 1,
            root: root.to_path_buf(),
            pattern: pattern.to_owned(),
            options: GrepOptions::default(),
            documents: HashMap::new(),
            cap: GREP_CAP,
            global: false,
        }
    }

    #[test]
    #[ignore = "timings, run by hand"]
    fn grep_timings() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let tree = generated(100_000);
        for (name, root) in [
            ("repository", repo.as_path()),
            ("100 000 files", tree.path()),
        ] {
            for pattern in ["fn rank", "value"] {
                let (first, total, found) = timed(&job(root, pattern), 3);
                eprintln!("| {name} | `{pattern}` | {first:.1} | {total:.1} | {found} |");
            }
        }
    }
}

#[cfg(test)]
fn tests_picker() -> PickerId {
    let mut editor = querion_editor::Editor::with_builtin_commands();
    editor
        .run(
            "global_search",
            querion_editor::Invocation::new(Instant::now()),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            querion_editor::Request::CancelGrep { picker } => Some(picker),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no CancelGrep"))
}
