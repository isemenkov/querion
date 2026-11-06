use std::fmt;

use glyph_core::Selection;

use crate::document::DocumentId;
use crate::jump::JumpList;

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
    pub(crate) width: usize,
    /// The editor's focus count when the view last got focus; 0 before.
    pub(crate) focused_at: u64,
    /// The selection a vertical motion left and the grapheme column each
    /// of its ranges wants, kept while the selection stays that one.
    pub(crate) sticky: Option<(Selection, Vec<usize>)>,
    /// The selection the last expand left and the selections the expands
    /// before it replaced, oldest first, kept while the selection stays
    /// that one and the text does not change.
    pub(crate) expansions: Option<(Selection, Vec<Selection>)>,
    pub(crate) jumps: JumpList,
}

impl View {
    pub(crate) fn new(document: DocumentId) -> Self {
        Self {
            document,
            selection: Selection::point(0),
            top: 0,
            height: 0,
            width: 0,
            focused_at: 0,
            sticky: None,
            expansions: None,
            jumps: JumpList::default(),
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

    /// The wanted grapheme column per range, when the selection is the
    /// one the last vertical motion left.
    pub(crate) fn sticky_columns(&self) -> Option<&[usize]> {
        self.sticky
            .as_ref()
            .filter(|(selection, _)| *selection == self.selection)
            .map(|(_, columns)| columns.as_slice())
    }

    /// The selections the expands up to the current selection replaced,
    /// oldest first, when the selection is the one the last of them left.
    pub(crate) fn expansions(&self) -> Option<&[Selection]> {
        self.expansions
            .as_ref()
            .filter(|(selection, _)| *selection == self.selection)
            .map(|(_, before)| before.as_slice())
    }

    /// The places this view jumped from.
    #[must_use]
    pub const fn jumps(&self) -> &JumpList {
        &self.jumps
    }

    /// Visible lines; 0 until the UI sets it.
    #[must_use]
    pub const fn height(&self) -> usize {
        self.height
    }

    /// Text columns; 0 until the UI sets it.
    #[must_use]
    pub const fn width(&self) -> usize {
        self.width
    }
}
