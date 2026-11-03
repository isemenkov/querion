use std::fmt;

use glyph_core::Selection;

use crate::document::DocumentId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ViewId(pub(crate) u32);

impl fmt::Display for ViewId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// One document shown with its own selection and scroll position.
#[derive(Debug, Clone)]
pub struct View {
    pub(crate) document: DocumentId,
    pub(crate) selection: Selection,
    pub(crate) top: usize,
    pub(crate) height: usize,
}

impl View {
    pub(crate) fn new(document: DocumentId) -> Self {
        Self {
            document,
            selection: Selection::point(0),
            top: 0,
            height: 0,
        }
    }

    #[must_use]
    pub const fn document(&self) -> DocumentId {
        self.document
    }

    #[must_use]
    pub const fn selection(&self) -> &Selection {
        &self.selection
    }

    /// The first visible line.
    #[must_use]
    pub const fn top(&self) -> usize {
        self.top
    }

    /// Visible lines; 0 until the UI sets it.
    #[must_use]
    pub const fn height(&self) -> usize {
        self.height
    }
}
