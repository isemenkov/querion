use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use querion_core::{Revision, Selection};

use crate::document::DocumentId;
use crate::git_diff::{ChangesBase, ChangesKey};
use crate::inline_diagnostics::DiagnosticsKey;
use crate::jump::JumpList;
use crate::mode::Mode;
use crate::rows::{RowMap, Top};
use crate::wrap::WrapCache;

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
    /// As `sticky` while lines wrap: the x each range wants on its row,
    /// in logical pixels from the row's start.
    pub(crate) sticky_x: Option<(Selection, Vec<f32>)>,
    /// The selection the last expand left and the selections the expands
    /// before it replaced, oldest first, kept while the selection stays
    /// that one and the text does not change.
    pub(crate) expansions: Option<(Selection, Vec<Selection>)>,
    /// The document, revision, selection and mode the last text move
    /// left; the next move joins its undo step while all are still those.
    pub(crate) move_run: Option<(DocumentId, Revision, Selection, Mode)>,
    pub(crate) jumps: JumpList,
    /// The documents whose changes the view shows inline when it shows
    /// them, and what against.
    pub(crate) changes_shown: BTreeMap<DocumentId, ChangesBase>,
    /// What the view's change blocks were last built from.
    pub(crate) changes_key: Option<ChangesKey>,
    /// What the view's diagnostics rows were last built from.
    pub(crate) diagnostics_key: Option<DiagnosticsKey>,
    /// The lines with diagnostics rows under them, sorted.
    pub(crate) diagnostic_lines: Vec<usize>,
    /// Logical pixels of text scrolled off the left edge.
    pub(crate) left: f32,
    /// Whether the next `Editor::follow_x` moves `left` to the primary
    /// cursor.
    pub(crate) follow: bool,
    /// What the last `Editor::follow_x` measured.
    pub(crate) measured: FollowX,
    /// The text area's width in logical pixels; 0 until the UI sets it.
    pub(crate) text_width: f32,
    pub(crate) wraps: WrapCache,
}

/// A view's text as the UI drew it, in logical pixels, for
/// `Editor::follow_x`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FollowX {
    /// The primary cursor's left and right edge on its line, from the
    /// line's start; `None` when its line is not drawn.
    pub cursor: Option<(f32, f32)>,
    /// The text area.
    pub width: f32,
    /// The widest drawn line.
    pub widest: f32,
    pub cell: f32,
}

/// Cells kept between the primary cursor and the text area's side edges.
pub(crate) const H_SCROLL_OFF: f32 = 3.0;

impl FollowX {
    /// The most `left` the wheel and the scrollbar scroll to: the widest
    /// line and one cell after it at the right edge.
    #[must_use]
    pub fn max_left(&self) -> f32 {
        (self.widest + self.cell - self.width).max(0.0)
    }

    /// `left` moved as little as it can so the cursor lies inside the
    /// area with the scroll-off on both sides, less in narrow areas, its
    /// left edge first when it is wider than the area; never below 0.
    #[must_use]
    pub fn followed(&self, left: f32) -> f32 {
        let Some((a, b)) = self.cursor else {
            return left;
        };
        let (start, end) = (a.min(b), a.max(b));
        let room = (self.width - (end - start)).max(0.0) / 2.0;
        let off = (H_SCROLL_OFF * self.cell).min(room);
        let mut left = left;
        if end + off > left + self.width {
            left = end + off - self.width;
        }
        if start - off < left {
            left = start - off;
        }
        left.max(0.0)
    }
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
            sticky_x: None,
            expansions: None,
            move_run: None,
            jumps: JumpList::default(),
            changes_shown: BTreeMap::new(),
            changes_key: None,
            diagnostics_key: None,
            diagnostic_lines: Vec::new(),
            left: 0.0,
            follow: true,
            measured: FollowX::default(),
            text_width: 0.0,
            wraps: WrapCache::default(),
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

    /// The wanted x per range, when the selection is the one the last
    /// vertical motion over wrapped rows left.
    pub(crate) fn sticky_xs(&self) -> Option<&[f32]> {
        self.sticky_x
            .as_ref()
            .filter(|(selection, _)| *selection == self.selection)
            .map(|(_, xs)| xs.as_slice())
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
    pub fn changes_shown(&self) -> bool {
        self.changes_shown.contains_key(&self.document)
    }

    /// What the view shows its document's changes inline against, while
    /// it shows them.
    #[must_use]
    pub fn changes_base(&self) -> Option<ChangesBase> {
        self.changes_shown.get(&self.document).copied()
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

    /// Logical pixels of text scrolled off the left edge.
    #[must_use]
    pub const fn left(&self) -> f32 {
        self.left
    }

    /// The text area's width in logical pixels; 0 until the UI sets it.
    #[must_use]
    pub const fn text_width(&self) -> f32 {
        self.text_width
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn at(cursor: (f32, f32), width: f32) -> FollowX {
        FollowX {
            cursor: Some(cursor),
            width,
            widest: 2000.0,
            cell: 10.0,
        }
    }

    #[test]
    fn following_moves_the_least_with_the_scroll_off() {
        assert_eq!(at((500.0, 510.0), 200.0).followed(0.0), 340.0);
        assert_eq!(at((300.0, 310.0), 200.0).followed(340.0), 270.0);
        assert_eq!(at((400.0, 410.0), 200.0).followed(340.0), 340.0);
        assert_eq!(at((150.0, 160.0), 200.0).followed(0.0), 0.0);
        assert_eq!(at((20.0, 30.0), 200.0).followed(340.0), 0.0);
        assert_eq!(at((0.0, 10.0), 200.0).followed(340.0), 0.0);
    }

    #[test]
    fn narrow_areas_shrink_the_scroll_off() {
        assert_eq!(at((500.0, 510.0), 30.0).followed(0.0), 490.0);
        assert_eq!(at((500.0, 510.0), 10.0).followed(0.0), 500.0);
        assert_eq!(at((500.0, 530.0), 10.0).followed(0.0), 500.0);
    }

    #[test]
    fn right_to_left_spans_follow_by_their_edges() {
        assert_eq!(at((510.0, 500.0), 200.0).followed(0.0), 340.0);
    }

    #[test]
    fn nothing_moves_without_a_drawn_cursor() {
        let measured = FollowX {
            cursor: None,
            ..at((0.0, 0.0), 200.0)
        };
        assert_eq!(measured.followed(123.0), 123.0);
    }

    #[test]
    fn the_wheel_stops_a_cell_past_the_widest_line() {
        assert_eq!(at((0.0, 0.0), 200.0).max_left(), 1810.0);
        let fits = FollowX {
            widest: 100.0,
            ..at((0.0, 0.0), 200.0)
        };
        assert_eq!(fits.max_left(), 0.0);
    }

    proptest! {
        #[test]
        fn a_followed_cursor_lies_inside_the_area(
            start in 0.0_f32..5000.0,
            len in 0.0_f32..40.0,
            width in 0.0_f32..800.0,
            left in 0.0_f32..5000.0,
        ) {
            let measured = at((start, start + len), width);
            let after = measured.followed(left);
            prop_assert!(after >= 0.0);
            if len <= width {
                prop_assert!(start >= after - 0.01);
                prop_assert!(start + len <= after + width + 0.01);
            } else {
                prop_assert!((after - start).abs() < 0.01);
            }
        }
    }
}
