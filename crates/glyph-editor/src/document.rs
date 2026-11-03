use std::fmt;
use std::path::{Path, PathBuf};

use glyph_core::{History, Rope, RopeSlice};

/// Documents larger than this many bytes get no whole-file features
/// (highlighting, LSP).
pub const WHOLE_FILE_LIMIT: usize = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocumentId(pub(crate) u32);

impl fmt::Display for DocumentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
}

impl LineEnding {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
        }
    }
}

/// Text and its undo history. The text changes only through `Editor`, which
/// keeps history, version and views in step.
#[derive(Debug, Clone)]
pub struct Document {
    pub(crate) rope: Rope,
    pub(crate) history: History,
    path: Option<PathBuf>,
    pub(crate) version: u64,
    whole_file: bool,
    line_ending: LineEnding,
}

impl Document {
    pub(crate) fn new(rope: Rope, path: Option<PathBuf>) -> Self {
        Self {
            history: History::new(rope.len_chars()),
            whole_file: fits_whole_file(rope.len_bytes()),
            line_ending: detect_line_ending(rope.slice(..)),
            rope,
            path,
            version: 0,
        }
    }

    #[must_use]
    pub const fn text(&self) -> &Rope {
        &self.rope
    }

    #[must_use]
    pub const fn history(&self) -> &History {
        &self.history
    }

    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Raised by every change to the text, starting at 0.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Set on open from the size then; editing does not change it.
    #[must_use]
    pub const fn whole_file_features(&self) -> bool {
        self.whole_file
    }

    /// From the first line break on open, `Lf` without one; editing does
    /// not change it.
    #[must_use]
    pub const fn line_ending(&self) -> LineEnding {
        self.line_ending
    }
}

fn detect_line_ending(text: RopeSlice<'_>) -> LineEnding {
    if text.len_lines() < 2 {
        return LineEnding::Lf;
    }
    let end = text.line_to_char(1);
    if end >= 2 && text.char(end - 2) == '\r' && text.char(end - 1) == '\n' {
        LineEnding::Crlf
    } else {
        LineEnding::Lf
    }
}

const fn fits_whole_file(len_bytes: usize) -> bool {
    len_bytes <= WHOLE_FILE_LIMIT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_file_limit_is_inclusive() {
        assert!(fits_whole_file(0));
        assert!(fits_whole_file(WHOLE_FILE_LIMIT));
        assert!(!fits_whole_file(WHOLE_FILE_LIMIT + 1));
    }

    #[test]
    fn new_document_starts_at_version_zero() {
        let doc = Document::new(Rope::from_str("abc"), Some(PathBuf::from("a.txt")));
        assert_eq!(doc.text(), "abc");
        assert_eq!(doc.version(), 0);
        assert_eq!(doc.path(), Some(Path::new("a.txt")));
        assert!(doc.whole_file_features());
        assert!(doc.history().at_root());
        assert_eq!(doc.line_ending(), LineEnding::Lf);
    }

    #[test]
    fn line_ending_comes_from_the_first_break() {
        for (text, expected) in [
            ("", LineEnding::Lf),
            ("abc", LineEnding::Lf),
            ("a\nb\n", LineEnding::Lf),
            ("a\r\nb\r\n", LineEnding::Crlf),
            ("\r\n", LineEnding::Crlf),
            ("a\r\nb\nc\n", LineEnding::Crlf),
            ("a\nb\r\n", LineEnding::Lf),
            ("a\rb\r\n", LineEnding::Lf),
        ] {
            let doc = Document::new(Rope::from_str(text), None);
            assert_eq!(doc.line_ending(), expected, "{text:?}");
        }
        assert_eq!(LineEnding::Lf.name(), "LF");
        assert_eq!(LineEnding::Crlf.name(), "CRLF");
    }
}
