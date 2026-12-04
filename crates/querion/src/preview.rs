//! The preview of a closed file for the picker, read and parsed on a
//! worker.

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use querion_core::Rope;
use querion_editor::{
    Grammar, LanguageNames, PREVIEW_BYTES, PickerId, PreviewFile, Syntax, wants_colors,
};

use crate::file::{BOM, HEAD};
use crate::git::Runner;
use crate::remote::Backend;

/// One preview the editor asked for.
#[derive(Debug, Clone)]
pub(crate) struct PreviewJob {
    pub(crate) picker: PickerId,
    pub(crate) generation: u64,
    pub(crate) path: PathBuf,
    pub(crate) work: PreviewWork,
    /// What the languages injected into a parsed text are called.
    pub(crate) names: LanguageNames,
    pub(crate) backend: Backend,
    pub(crate) root: PathBuf,
}

#[derive(Debug, Clone)]
pub(crate) enum PreviewWork {
    /// Read the file, then parse it with the grammar when it wants colors.
    Read(Option<Grammar>),
    /// Parse the kept text of the file.
    Colors(Grammar, Rope),
    /// List the directory, hidden and ignored entries too when set.
    List { hidden: bool },
    /// Read the file's diff in the repository at `root`, `old` the path
    /// before a rename.
    Diff {
        runner: Runner,
        root: PathBuf,
        old: Option<PathBuf>,
        staged: bool,
    },
    /// Read the file of the repository at `root` as `blob` holds it,
    /// then parse it with the grammar when it wants colors.
    Commit {
        runner: Runner,
        root: PathBuf,
        blob: Option<querion_editor::ObjectId>,
        grammar: Option<Grammar>,
    },
}

#[derive(Debug)]
pub(crate) struct PreviewDone {
    pub(crate) picker: PickerId,
    pub(crate) generation: u64,
    pub(crate) path: PathBuf,
    pub(crate) answer: PreviewAnswer,
    /// No other answer follows for the job.
    pub(crate) last: bool,
}

#[derive(Debug)]
pub(crate) enum PreviewAnswer {
    File(PreviewFile),
    /// The parse, `None` when stopped or failed.
    Colors(Option<Syntax>),
}

impl PreviewJob {
    /// A job whose parse resolves injected languages by grammar names
    /// until `names` is set.
    pub(crate) fn new(picker: PickerId, generation: u64, path: PathBuf, work: PreviewWork) -> Self {
        Self {
            picker,
            generation,
            root: path.clone(),
            path,
            work,
            names: LanguageNames::default(),
            backend: Backend::Local,
        }
    }

    /// The same job reading from `backend`; a listing's ignore files are
    /// read from `root` down.
    pub(crate) fn within(self, backend: Backend, root: PathBuf) -> Self {
        Self {
            backend,
            root,
            ..self
        }
    }

    /// Reads the file and hands its text to `send` when a parse follows,
    /// then parses until `stop` says true; the last answer is returned.
    pub(crate) fn run(
        self,
        send: impl FnOnce(PreviewDone),
        stop: impl FnMut() -> bool,
    ) -> PreviewDone {
        let (grammar, text) = match &self.work {
            PreviewWork::Read(grammar) | PreviewWork::Commit { grammar, .. } => {
                let file = match &self.work {
                    PreviewWork::Commit {
                        runner, root, blob, ..
                    } => {
                        let rel = self.path.strip_prefix(root).unwrap_or(&self.path);
                        crate::git_commit_files::preview(runner, root, rel, blob.as_ref())
                    }
                    _ => read_in(&self.backend, &self.path),
                };
                let text = match (&file, *grammar) {
                    (PreviewFile::Text { text, .. }, Some(grammar))
                        if wants_colors(text, Some(grammar)) =>
                    {
                        (grammar, text.clone())
                    }
                    _ => return self.answer(PreviewAnswer::File(file), true),
                };
                send(self.answer(PreviewAnswer::File(file), false));
                text
            }
            PreviewWork::Colors(grammar, text) => (*grammar, text.clone()),
            PreviewWork::List { hidden } => {
                let listing =
                    crate::list_dir::listing(&self.backend, &self.root, &self.path, *hidden);
                return self.answer(PreviewAnswer::File(listing), true);
            }
            PreviewWork::Diff {
                runner,
                root,
                old,
                staged,
            } => {
                let file = diff(runner, root, &self.path, old.as_deref(), *staged);
                return self.answer(PreviewAnswer::File(file), true);
            }
        };
        let syntax = colors(grammar, &text, &self.names, stop);
        self.answer(PreviewAnswer::Colors(syntax), true)
    }

    /// Whether the editor gets a text answer before the colors.
    pub(crate) const fn reads(&self) -> bool {
        matches!(
            self.work,
            PreviewWork::Read(_)
                | PreviewWork::List { .. }
                | PreviewWork::Diff { .. }
                | PreviewWork::Commit { .. }
        )
    }

    pub(crate) fn answer(&self, answer: PreviewAnswer, last: bool) -> PreviewDone {
        PreviewDone {
            picker: self.picker,
            generation: self.generation,
            path: self.path.clone(),
            answer,
            last,
        }
    }
}

fn colors(
    grammar: Grammar,
    text: &Rope,
    names: &LanguageNames,
    mut stop: impl FnMut() -> bool,
) -> Option<Syntax> {
    if stop() {
        return None;
    }
    let tree = querion_syntax::parse_until_with(grammar, text, names, stop)?;
    let mut syntax = Syntax::new(grammar);
    syntax.set_tree(tree);
    Some(syntax)
}

/// The changes of `path`, staged or of the work tree, as `git diff`
/// shows them; a message when there are none, they are over
/// `PREVIEW_BYTES` or git fails.
pub(crate) fn diff(
    runner: &Runner,
    root: &Path,
    path: &Path,
    old: Option<&Path>,
    staged: bool,
) -> PreviewFile {
    let rel = |path: &Path| path.strip_prefix(root).unwrap_or(path).to_path_buf();
    let paths: Vec<PathBuf> = std::iter::once(path).chain(old).map(rel).collect();
    let args = querion_git::diff_args(staged, paths.iter().map(PathBuf::as_path));
    match runner.run(root, &args, None, PREVIEW_BYTES) {
        Ok(out) if out.len() > PREVIEW_BYTES => {
            PreviewFile::Message("diff too large to preview".to_owned())
        }
        Ok(out) if out.is_empty() => PreviewFile::Message("no changes".to_owned()),
        Ok(out) => PreviewFile::Text {
            text: Rope::from_str(&String::from_utf8_lossy(&out)),
            syntax: None,
        },
        Err(err) => PreviewFile::Message(format!(
            "cannot read the diff: {}",
            crate::git::message(&err.into())
        )),
    }
}

/// The file's text as `open` reads it (without its byte order mark,
/// invalid UTF-8 decoded lossily); a message for a binary file (a NUL in
/// its head), one over `PREVIEW_BYTES` or one that cannot be read.
pub(crate) fn read(path: &Path) -> PreviewFile {
    match bytes(path) {
        Ok(Some(bytes)) => decode(&bytes),
        Ok(None) => PreviewFile::Message("file too large to preview".to_owned()),
        Err(err) => PreviewFile::Message(format!("cannot read the file: {err}")),
    }
}

/// As `read`, from `backend`.
pub(crate) fn read_in(backend: &Backend, path: &Path) -> PreviewFile {
    let Some(remote) = backend.remote() else {
        return read(path);
    };
    let bytes = remote.client.session().and_then(|session| {
        let attrs = crate::remote::files::stat(&session, path)?;
        if !attrs.is_regular() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        if attrs.size.unwrap_or(0) > PREVIEW_BYTES as u64 {
            return Ok(None);
        }
        let (bytes, _) = crate::remote::files::read_bytes(&session, path)?;
        Ok((bytes.len() <= PREVIEW_BYTES).then_some(bytes))
    });
    match bytes {
        Ok(Some(bytes)) => decode(&bytes),
        Ok(None) => PreviewFile::Message("file too large to preview".to_owned()),
        Err(err) => PreviewFile::Message(format!("cannot read the file: {err}")),
    }
}

/// At most `PREVIEW_BYTES` of a regular file; `None` past them.
fn bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    if meta.len() > PREVIEW_BYTES as u64 {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(PREVIEW_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() <= PREVIEW_BYTES).then_some(bytes))
}

fn decode(bytes: &[u8]) -> PreviewFile {
    if bytes[..bytes.len().min(HEAD)].contains(&0) {
        return PreviewFile::Message("binary file".to_owned());
    }
    let body = bytes.strip_prefix(BOM).unwrap_or(bytes);
    let text = match std::str::from_utf8(body) {
        Ok(text) => Rope::from_str(text),
        Err(_) => Rope::from_str(&String::from_utf8_lossy(body)),
    };
    PreviewFile::Text { text, syntax: None }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use querion_editor::{Editor, Invocation, PREVIEW_PARSE_BYTES, Request};

    use super::*;
    use crate::test_dir::TestDir;

    fn preview(dir: &TestDir, name: &str, bytes: &[u8]) -> PreviewFile {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap_or_else(|err| panic!("{err}"));
        read(&path)
    }

    fn text(file: &PreviewFile) -> Option<(String, bool)> {
        match file {
            PreviewFile::Text { text, syntax } => Some((text.to_string(), syntax.is_some())),
            PreviewFile::Message(_) | PreviewFile::Listing(_) => None,
        }
    }

    fn message(file: &PreviewFile) -> Option<&str> {
        match file {
            PreviewFile::Message(message) => Some(message),
            PreviewFile::Text { .. } | PreviewFile::Listing(_) => None,
        }
    }

    fn picker() -> PickerId {
        let mut editor = Editor::with_builtin_commands();
        editor
            .run("file_picker", Invocation::new(Instant::now()))
            .unwrap_or_else(|err| panic!("{err}"));
        editor
            .take_requests()
            .into_iter()
            .find_map(|request| match request {
                Request::ListFiles { picker, .. } => Some(picker),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no ListFiles"))
    }

    fn job(path: PathBuf, work: PreviewWork) -> PreviewJob {
        PreviewJob::new(picker(), 4, path, work)
    }

    /// The answers of `job` in order, as `(text and parsed, or colored;
    /// last)`.
    fn answers(job: PreviewJob, stop: impl FnMut() -> bool) -> Vec<(String, bool)> {
        let mut sent = Vec::new();
        let done = job.run(|first| sent.push(first), stop);
        sent.push(done);
        sent.into_iter()
            .map(|done| {
                assert_eq!(done.generation, 4);
                let what = match done.answer {
                    PreviewAnswer::File(file) => match text(&file) {
                        Some((text, parsed)) => format!("text {text:?} {parsed}"),
                        None => "message".to_owned(),
                    },
                    PreviewAnswer::Colors(syntax) => format!("colors {}", syntax.is_some()),
                };
                (what, done.last)
            })
            .collect()
    }

    fn rust(len: usize) -> Vec<u8> {
        let mut bytes = b"fn a() { let b = [1, 2, 3]; }\n".repeat(len / 30 + 1);
        bytes.truncate(len);
        bytes
    }

    #[test]
    fn text_loses_its_bom() {
        let dir = TestDir::new("preview");
        let rust = preview(&dir, "a.rs", b"\xEF\xBB\xBFfn main() {}\n");
        assert_eq!(text(&rust), Some(("fn main() {}\n".to_owned(), false)));
    }

    #[test]
    fn invalid_utf8_is_lossy() {
        let dir = TestDir::new("preview");
        let file = preview(&dir, "bad.txt", b"a\xFFb");
        assert_eq!(text(&file), Some(("a\u{fffd}b".to_owned(), false)));
    }

    #[test]
    fn a_nul_in_the_head_is_binary_and_past_it_text() {
        let dir = TestDir::new("preview");
        let file = preview(&dir, "bin", b"ab\0cd");
        assert_eq!(message(&file), Some("binary file"));
        let mut late = vec![b'a'; HEAD];
        late.push(0);
        let file = preview(&dir, "late", &late);
        assert!(text(&file).is_some());
    }

    #[test]
    fn over_the_cap_is_a_message() {
        let dir = TestDir::new("preview");
        let big = vec![b'a'; PREVIEW_BYTES + 1];
        let file = preview(&dir, "big.txt", &big);
        assert_eq!(message(&file), Some("file too large to preview"));
    }

    #[test]
    fn a_missing_file_or_directory_says_why() {
        let dir = TestDir::new("preview");
        let gone = read(&dir.path().join("gone"));
        assert!(message(&gone).is_some_and(|m| m.starts_with("cannot read the file: ")));
        let not_file = read(dir.path());
        assert_eq!(
            message(&not_file),
            Some("cannot read the file: not a regular file")
        );
    }

    #[test]
    fn a_file_with_colors_answers_its_text_then_its_tree() {
        let dir = TestDir::new("preview");
        let path = dir.path().join("a.rs");
        fs::write(&path, b"fn main() {}\n").unwrap_or_else(|err| panic!("{err}"));
        let work = PreviewWork::Read(Some(Grammar::Rust));
        assert_eq!(
            answers(job(path, work), || false),
            [
                ("text \"fn main() {}\\n\" false".to_owned(), false),
                ("colors true".to_owned(), true),
            ]
        );
    }

    #[test]
    fn a_file_without_colors_answers_once() {
        let dir = TestDir::new("preview");
        let plain = dir.path().join("a.txt");
        fs::write(&plain, b"x\n").unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            answers(job(plain, PreviewWork::Read(None)), || false),
            [("text \"x\\n\" false".to_owned(), true)]
        );
        let big = dir.path().join("big.rs");
        fs::write(&big, rust(PREVIEW_PARSE_BYTES + 1)).unwrap_or_else(|err| panic!("{err}"));
        let work = PreviewWork::Read(Some(Grammar::Rust));
        let got = answers(job(big, work), || panic!("no parse"));
        assert_eq!(got.len(), 1);
        assert!(got[0].1);
        let binary = dir.path().join("bin.rs");
        fs::write(&binary, b"\0").unwrap_or_else(|err| panic!("{err}"));
        let work = PreviewWork::Read(Some(Grammar::Rust));
        assert_eq!(
            answers(job(binary, work), || panic!("no parse")),
            [("message".to_owned(), true)]
        );
    }

    #[test]
    fn a_raised_stop_ends_the_parse_early() {
        let text =
            Rope::from_str(&String::from_utf8(rust(PREVIEW_PARSE_BYTES)).unwrap_or_default());
        let started = Instant::now();
        let whole = colors(Grammar::Rust, &text, &LanguageNames::default(), || false);
        let parse = started.elapsed();
        assert!(whole.is_some());
        let mut asked = 0;
        let started = Instant::now();
        let stopped = colors(Grammar::Rust, &text, &LanguageNames::default(), || {
            asked += 1;
            asked > 2
        });
        assert!(stopped.is_none());
        assert!(
            started.elapsed() < parse / 2 + Duration::from_millis(5),
            "{parse:?}"
        );
        let dir = TestDir::new("preview");
        let path = dir.path().join("a.rs");
        fs::write(&path, b"fn main() {}\n").unwrap_or_else(|err| panic!("{err}"));
        let work = PreviewWork::Read(Some(Grammar::Rust));
        let got = answers(job(path, work), || true);
        assert_eq!(
            got,
            [
                ("text \"fn main() {}\\n\" false".to_owned(), false),
                ("colors false".to_owned(), true),
            ]
        );
    }

    #[test]
    fn a_colors_job_parses_the_text_it_was_given() {
        let dir = TestDir::new("preview");
        let work = PreviewWork::Colors(Grammar::Rust, Rope::from_str("fn main() {}\n"));
        let job = job(dir.path().join("gone.rs"), work);
        assert!(!job.reads());
        assert_eq!(answers(job, || false), [("colors true".to_owned(), true)]);
    }
}
