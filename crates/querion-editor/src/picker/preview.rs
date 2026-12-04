use std::collections::VecDeque;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use querion_core::Rope;
use querion_syntax::{Grammar, Span, Syntax};

use crate::document::DocumentId;
use crate::git::ObjectId;

/// Bytes of a closed file read at most for a preview.
pub const PREVIEW_BYTES: usize = 8 * 1024 * 1024;
/// Bytes of a closed file parsed at most for its preview's colors.
pub const PREVIEW_PARSE_BYTES: usize = 1024 * 1024;
/// Closed files whose previews are kept.
pub const PREVIEW_CACHE: usize = 16;

/// Whether a closed file's preview text gets colors: it has a grammar and
/// is at most `PREVIEW_PARSE_BYTES`.
#[must_use]
pub fn wants_colors(text: &Rope, grammar: Option<Grammar>) -> bool {
    grammar.is_some() && text.len_bytes() <= PREVIEW_PARSE_BYTES
}

/// What the preview of a row shows: its line placed a third from the top,
/// `range` (chars of the text) marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preview {
    /// An open document, from its text.
    Document {
        id: DocumentId,
        line: usize,
        range: Option<Range<usize>>,
    },
    /// A closed file, read on a worker; `range` (chars of the text) is
    /// marked when it is on `line`.
    File {
        path: PathBuf,
        line: usize,
        range: Option<Range<usize>>,
    },
    Text {
        title: String,
        text: String,
    },
    /// A directory's entries, listed on a worker.
    Dir {
        path: PathBuf,
    },
    /// The changes of the file at `path` in the repository at `root`,
    /// read on a worker: the staged ones when `staged`, else those of the
    /// work tree; `old` is the path before a rename.
    Diff {
        root: PathBuf,
        path: PathBuf,
        old: Option<PathBuf>,
        staged: bool,
    },
    /// The file `path` (absolute) as it is in commit `at` of the
    /// repository at `root`, `blob` its object, read on a worker.
    Commit {
        root: PathBuf,
        path: PathBuf,
        at: ObjectId,
        blob: Option<ObjectId>,
    },
}

/// Which preview of a path the cache keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kept {
    File,
    /// Its staged changes, or those of the work tree.
    Diff {
        staged: bool,
    },
    /// The file as it is in a commit.
    Commit(ObjectId),
}

/// A closed file as read for its preview.
#[derive(Debug, Clone)]
pub enum PreviewFile {
    /// The text, with its syntax once parsed.
    Text { text: Rope, syntax: Option<Syntax> },
    /// Why there is no text to show.
    Message(String),
    /// A directory's entries, one per line.
    Listing(String),
}

/// The newest previews of closed files, by path and which preview of it;
/// the oldest go past `PREVIEW_CACHE`.
#[derive(Debug, Clone, Default)]
pub(crate) struct Cache {
    entries: VecDeque<(PathBuf, Kept, Arc<PreviewFile>)>,
}

impl Cache {
    /// The preview `which` of `path`.
    pub(crate) fn get(&self, path: &Path, which: &Kept) -> Option<&Arc<PreviewFile>> {
        self.entries
            .iter()
            .find(|(kept, kind, _)| kept == path && kind == which)
            .map(|(_, _, file)| file)
    }

    /// Makes the preview `which` of `path` the newest.
    pub(crate) fn touch(&mut self, path: &Path, which: &Kept) {
        if let Some(n) = self
            .entries
            .iter()
            .position(|(kept, kind, _)| kept == path && kind == which)
            && let Some(entry) = self.entries.remove(n)
        {
            self.entries.push_front(entry);
        }
    }

    pub(crate) fn put(&mut self, path: PathBuf, which: Kept, file: PreviewFile) {
        self.entries
            .retain(|(kept, kind, _)| *kept != path || *kind != which);
        self.entries.push_front((path, which, Arc::new(file)));
        self.entries.truncate(PREVIEW_CACHE);
    }

    /// Gives the kept text `which` of `path` its syntax; false when there
    /// is none.
    pub(crate) fn color(&mut self, path: &Path, which: &Kept, syntax: Syntax) -> bool {
        let Some((_, _, file)) = self
            .entries
            .iter_mut()
            .find(|(kept, kind, _)| kept == path && kind == which)
        else {
            return false;
        };
        match Arc::make_mut(file) {
            PreviewFile::Text { syntax: slot, .. } => {
                *slot = Some(syntax);
                true
            }
            PreviewFile::Message(_) | PreviewFile::Listing(_) => false,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}

/// The preview pane as drawn: a title row, then the body.
#[derive(Debug, Clone)]
pub struct PreviewPane<'a> {
    pub title: String,
    pub body: PreviewBody<'a>,
}

#[derive(Debug, Clone)]
pub enum PreviewBody<'a> {
    /// Lines from `top`; `line` is the row's line and `range` its chars.
    /// A `diff` is drawn by its lines' first chars, without line numbers;
    /// `line` is its first hunk.
    Text {
        text: &'a Rope,
        syntax: Option<&'a Syntax>,
        top: usize,
        line: usize,
        range: Option<Range<usize>>,
        diff: bool,
    },
    Plain(String),
    Message(&'a str),
    /// A closed file still being read.
    Loading,
}

impl PreviewBody<'_> {
    /// The syntax highlights of `lines`, none for lines too long to
    /// highlight.
    #[must_use]
    pub fn highlights(&self, lines: Range<usize>) -> Vec<Span> {
        match self {
            Self::Text {
                text,
                syntax: Some(syntax),
                ..
            } => crate::editor::highlight_lines(syntax, text, lines),
            Self::Text { syntax: None, .. } | Self::Plain(_) | Self::Message(_) | Self::Loading => {
                Vec::new()
            }
        }
    }
}

/// How a line of a diff preview is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLine {
    /// A header line before the first hunk, a hunk's `@@` line or a
    /// `\ No newline` note.
    Meta,
    Added,
    Deleted,
    Context,
}

/// The line of a diff that starts its first hunk, 0 without one.
#[must_use]
pub fn first_hunk(text: &Rope) -> usize {
    text.lines()
        .position(|line| line.chars().take(2).eq("@@".chars()))
        .unwrap_or(0)
}

/// How line `n` of a diff whose first hunk is at `first` is drawn.
#[must_use]
pub fn diff_line(text: &Rope, first: usize, n: usize) -> DiffLine {
    if n < first || n >= text.len_lines() {
        return DiffLine::Meta;
    }
    let line = text.line(n);
    match line.chars().next() {
        Some('+') => DiffLine::Added,
        Some('-') => DiffLine::Deleted,
        Some('@' | '\\') => DiffLine::Meta,
        _ => DiffLine::Context,
    }
}

/// The first line shown of a text of `len` lines with `line` a third from
/// the top of `rows`, moved by `scroll` and kept on a line of the text.
pub(crate) fn top(line: usize, rows: usize, scroll: isize, len: usize) -> usize {
    let base = line.saturating_sub(rows / 3);
    base.saturating_add_signed(scroll)
        .min(len.saturating_sub(1))
}

/// `scroll` limited so `top` stays on a line of the text.
pub(crate) fn clamp_scroll(line: usize, rows: usize, scroll: isize, len: usize) -> isize {
    let base = line.saturating_sub(rows / 3);
    let last = len.saturating_sub(1);
    let low = -isize::try_from(base).unwrap_or(isize::MAX);
    let high = isize::try_from(last.saturating_sub(base)).unwrap_or(isize::MAX);
    scroll.clamp(low, high.max(low))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(n: usize) -> PreviewFile {
        PreviewFile::Message(n.to_string())
    }

    fn message(cache: &Cache, path: &str) -> Option<String> {
        match cache
            .get(Path::new(path), &Kept::File)
            .map(|file| (**file).clone())
        {
            Some(PreviewFile::Message(message)) => Some(message),
            _ => None,
        }
    }

    #[test]
    fn the_cache_keeps_the_newest_sixteen() {
        let mut cache = Cache::default();
        for n in 0..PREVIEW_CACHE {
            cache.put(PathBuf::from(format!("/{n}")), Kept::File, text(n));
        }
        cache.touch(Path::new("/0"), &Kept::File);
        cache.put(PathBuf::from("/new"), Kept::File, text(99));
        assert_eq!(message(&cache, "/0").as_deref(), Some("0"));
        assert_eq!(message(&cache, "/1"), None);
        assert_eq!(message(&cache, "/new").as_deref(), Some("99"));
        cache.put(PathBuf::from("/new"), Kept::File, text(7));
        assert_eq!(message(&cache, "/new").as_deref(), Some("7"));
        cache.clear();
        assert_eq!(message(&cache, "/0"), None);
    }

    #[test]
    fn a_file_its_two_diffs_and_its_commits_are_kept_apart() {
        let commit = |hex: char| {
            Kept::Commit(ObjectId::parse(&hex.to_string().repeat(40)).unwrap_or_else(|| panic!()))
        };
        let which = [
            Kept::File,
            Kept::Diff { staged: true },
            Kept::Diff { staged: false },
            commit('a'),
            commit('b'),
        ];
        let mut cache = Cache::default();
        for (n, kind) in which.iter().enumerate() {
            cache.put(PathBuf::from("/a"), kind.clone(), text(n));
        }
        let kept = |kind: &Kept| match cache.get(Path::new("/a"), kind).map(AsRef::as_ref) {
            Some(PreviewFile::Message(message)) => message.clone(),
            _ => String::new(),
        };
        assert_eq!(which.each_ref().map(kept), ["0", "1", "2", "3", "4"]);
    }

    #[test]
    fn diff_lines_are_told_by_their_first_char() {
        let text = Rope::from_str(
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n same\n\\ No newline at end of file\n",
        );
        let first = first_hunk(&text);
        assert_eq!(first, 3);
        let lines: Vec<DiffLine> = (0..9).map(|n| diff_line(&text, first, n)).collect();
        assert_eq!(
            lines,
            [
                DiffLine::Meta,
                DiffLine::Meta,
                DiffLine::Meta,
                DiffLine::Meta,
                DiffLine::Deleted,
                DiffLine::Added,
                DiffLine::Context,
                DiffLine::Meta,
                DiffLine::Context,
            ]
        );
        assert_eq!(first_hunk(&Rope::from_str("Binary files differ\n")), 0);
    }

    #[test]
    fn the_line_sits_a_third_from_the_top() {
        assert_eq!(top(30, 30, 0, 100), 20);
        assert_eq!(top(5, 30, 0, 100), 0);
        assert_eq!(top(30, 30, 3, 100), 23);
        assert_eq!(top(30, 30, -50, 100), 0);
        assert_eq!(top(30, 30, 500, 100), 99);
        assert_eq!(clamp_scroll(30, 30, -50, 100), -20);
        assert_eq!(clamp_scroll(30, 30, 500, 100), 79);
        assert_eq!(clamp_scroll(0, 30, 5, 1), 0);
    }
}
