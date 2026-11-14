use std::fmt;
use std::sync::Arc;

use glyph_core::Selection;

use crate::document::DocumentId;
use crate::git_diff::ChangesKey;
use crate::jump::JumpList;
use crate::rows::{RowMap, Top};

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
    pub(crate) top: Top,
    pub(crate) rows: Arc<RowMap>,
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
    /// Whether the view shows its document's changes inline.
    pub(crate) changes_shown: bool,
    /// What the view's change blocks were last built from.
    pub(crate) changes_key: Option<ChangesKey>,
}

impl View {
    pub(crate) fn new(document: DocumentId) -> Self {
        Self {
            document,
            selection: Selection::point(0),
            top: Top::default(),
            rows: Arc::default(),
            height: 0,
            width: 0,
            focused_at: 0,
            sticky: None,
            expansions: None,
            jumps: JumpList::default(),
            changes_shown: false,
            changes_key: None,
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

    /// The first visible line; rows of the block above it may show
    /// before it.
    #[must_use]
    pub const fn top(&self) -> usize {
        self.top.line
    }

    /// Where the first shown row is.
    #[must_use]
    pub const fn anchor(&self) -> Top {
        self.top
    }

    /// The view's blocks and the rows they make.
    #[must_use]
    pub fn rows(&self) -> &RowMap {
        &self.rows
    }

    /// The first shown row for a text of `lines` lines.
    #[must_use]
    pub fn top_row(&self, lines: usize) -> usize {
        self.rows.top_row(self.top, lines)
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

    /// Whether the view shows its document's changes inline.
    #[must_use]
    pub const fn changes_shown(&self) -> bool {
        self.changes_shown
    }

    /// Visible rows; 0 until the UI sets it.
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
