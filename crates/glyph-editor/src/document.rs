use std::fmt;
use std::path::{Path, PathBuf};

use glyph_core::{History, Rope};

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

/// Text and its undo history. The text changes only through `Editor`, which
/// keeps history, version and views in step.
#[derive(Debug, Clone)]
pub struct Document {
    pub(crate) rope: Rope,
    pub(crate) history: History,
    path: Option<PathBuf>,
    pub(crate) version: u64,
    whole_file: bool,
}

impl Document {
    pub(crate) fn new(rope: Rope, path: Option<PathBuf>) -> Self {
        Self {
            history: History::new(rope.len_chars()),
            whole_file: fits_whole_file(rope.len_bytes()),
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
    }
}
