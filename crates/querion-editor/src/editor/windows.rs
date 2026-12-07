use std::sync::Arc;

use querion_core::grapheme::{snap_to_grapheme_next, snap_to_grapheme_prev};

use crate::commands;
use crate::cursor;
use crate::document::DocumentId;
use crate::error::EditorError;
use crate::layout::{Axis, Direction};
use crate::mode::Mode;
use crate::view::{FollowX, View, ViewId};

use super::{Editor, MIN_SPLIT_COLUMNS, MIN_SPLIT_ROWS, Scroll, scrolled_top};

impl Editor {
    /// Adds a view with a cursor at 0 right of the focused one and
    /// focuses it.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn open_view(&mut self, document: DocumentId) -> Result<ViewId, EditorError> {
        self.document(document)?;
        let id = self.insert_view(View::new(document), Axis::Vertical);
        self.focus(id)?;
        Ok(id)
    }

    /// A new view of the focused document right of (`Vertical`) or below
    /// (`Horizontal`) the focused view, with its selection, top line and
    /// size; it gets focus.
    ///
    /// # Errors
    ///
    /// `NoRoom` when the focused view's size is known and a half would be
    /// under 2 rows or 10 columns. Nothing changes then.
    pub fn split_view(&mut self, axis: Axis) -> Result<ViewId, EditorError> {
        self.room(self.window.focused, axis)?;
        let old = self.focused_view();
        let view = View {
            selection: old.selection.clone(),
            top: old.top,
            rows: Arc::clone(&old.rows),
            height: old.height,
            width: old.width,
            jumps: old.jumps.clone(),
            ..View::new(old.document)
        };
        let id = self.insert_view(view, axis);
        self.focus(id)?;
        Ok(id)
    }

    /// A new view on `document` below `from`, in this window, focus left
    /// where it is; `None` without room or without `from`.
    pub(crate) fn split_below(&mut self, from: ViewId, document: DocumentId) -> Option<ViewId> {
        if !self.window.layout.leaves().contains(&from)
            || self.room(from, Axis::Horizontal).is_err()
        {
            return None;
        }
        let id = self.store.add_view(View::new(document));
        if !self.window.layout.split(from, id, Axis::Horizontal) {
            self.store.remove_view(id);
            return None;
        }
        self.store.mark_shown(document);
        self.settle_view(id);
        Some(id)
    }

    /// Shows `document` in `view`, which keeps or loses focus as it had.
    pub(crate) fn show_in(&mut self, view: ViewId, document: DocumentId) {
        if self.store.view(view).is_none_or(|v| v.document == document) {
            return;
        }
        let landing = self.landing(view, document);
        self.put(view, document, landing);
        self.store.mark_shown(document);
        self.settle_view(view);
        self.scroll_to_cursor(view);
    }

    /// Whether `view` splits along `axis` into halves big enough to read;
    /// a size of 0, not set yet, always does.
    pub(crate) fn room(&self, view: ViewId, axis: Axis) -> Result<(), EditorError> {
        let Some(view) = self.store.view(view) else {
            return Ok(());
        };
        let (size, least) = match axis {
            Axis::Horizontal => (view.height, MIN_SPLIT_ROWS),
            Axis::Vertical => (view.width, MIN_SPLIT_COLUMNS),
        };
        if size != 0 && size / 2 < least {
            return Err(EditorError::NoRoom);
        }
        Ok(())
    }

    /// Adds `view` to the views and the layout, next to the focused one.
    pub(super) fn insert_view(&mut self, view: View, axis: Axis) -> ViewId {
        let id = self.store.add_view(view);
        let split = self.window.layout.split(self.window.focused, id, axis);
        debug_assert!(
            split,
            "focused view {} not in the layout",
            self.window.focused
        );
        id
    }

    /// Removes the view from the views and the layout; when it had focus
    /// the view taking its space gets it, its cursors settled into the
    /// mode. A pattern prompt's preview of it is dropped.
    pub(crate) fn remove_view(&mut self, id: ViewId) {
        let Some(heir) = self.window.layout.remove(id) else {
            return;
        };
        if let Some(view) = self.store.remove_view(id)
            && let Some(doc) = self.store.document_mut(view.document)
        {
            doc.left = Some((view.selection, view.top.line));
        }
        self.restoring.forget(id);
        if self
            .window
            .preview
            .as_ref()
            .is_some_and(|preview| preview.view == id)
        {
            self.window.preview = None;
        }
        if self
            .window
            .pending_jump
            .as_ref()
            .is_some_and(|pending| pending.view == id)
        {
            self.window.pending_jump = None;
        }
        if id == self.window.focused {
            self.window.focused = heir;
            self.stamp_focus();
            self.settle_view(heir);
            self.window.pending.clear();
        }
    }

    pub(crate) fn stamp_focus(&mut self) {
        self.store.stamp_focus(self.window.focused);
    }

    /// Closing the focused view focuses the view that takes its space.
    /// The document stays open.
    ///
    /// # Errors
    ///
    /// `UnknownView`; `LastView` for the only view. Nothing changes then.
    pub fn close_view(&mut self, id: ViewId) -> Result<(), EditorError> {
        self.view(id)?;
        if self.window_of_view(id) != Some(self.window.id) {
            return Err(EditorError::UnknownView(id));
        }
        if self.window_view_count() == 1 {
            return Err(EditorError::LastView);
        }
        if id == self.window.focused {
            self.seal_focused();
        }
        self.remove_view(id);
        Ok(())
    }

    /// Closes every view but the focused one.
    pub fn close_other_views(&mut self) {
        let others: Vec<ViewId> = self
            .window
            .layout
            .leaves()
            .into_iter()
            .filter(|&id| id != self.window.focused)
            .collect();
        for id in others {
            self.remove_view(id);
        }
    }

    /// Removes the document and every view on it, one after the other as
    /// `close_view` does.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`; `LastView` if no view on another document would
    /// remain. Nothing changes then.
    pub fn close_document(&mut self, id: DocumentId) -> Result<(), EditorError> {
        self.document(id)?;
        let (on, others): (Vec<ViewId>, Vec<ViewId>) = self
            .window
            .layout
            .leaves()
            .into_iter()
            .partition(|&view| self.store[view].document == id);
        if others.is_empty() {
            return Err(EditorError::LastView);
        }
        for view in on {
            self.remove_view(view);
        }
        self.remove_document(id);
        Ok(())
    }

    /// Seals the history of the document shown in the view losing focus.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn focus(&mut self, id: ViewId) -> Result<(), EditorError> {
        self.view(id)?;
        if self.window.panel_focus.take().is_some() {
            self.window.pending.clear();
        }
        if id != self.window.focused {
            self.seal_focused();
            self.window.focused = id;
            self.stamp_focus();
            self.window.pending.clear();
        }
        Ok(())
    }

    /// Focuses the view next to the focused one towards `direction`: of
    /// those touching it there, the one focused last, else the one
    /// sharing the longest edge with it, the topmost or leftmost on a tie.
    /// Nothing without one.
    pub fn focus_direction(&mut self, direction: Direction) {
        if let Some(panel) = self.window.panel_focus {
            self.panel_direction(panel, direction);
            return;
        }
        let mut best: Option<(ViewId, u64, u32)> = None;
        for (id, overlap) in self
            .window
            .layout
            .candidates(self.window.focused, direction)
        {
            let at = self.store.view(id).map_or(0, |view| view.focused_at);
            let better = best.is_none_or(|(_, best_at, best_overlap)| {
                at > best_at || (at == best_at && at == 0 && overlap > best_overlap)
            });
            if better {
                best = Some((id, at, overlap));
            }
        }
        if let Some((id, _, _)) = best {
            self.focus(id).ok();
            self.settle_view(id);
        } else if let Some(panel) = self.dock_towards(direction) {
            self.focus_panel(panel);
        }
    }

    /// Focuses the view after the focused one in layout order, wrapping;
    /// from a panel, the last focused view.
    pub fn focus_next(&mut self) {
        if self.window.panel_focus.is_some() {
            self.leave_panel();
            return;
        }
        if let Some(id) = self.window.layout.next(self.window.focused) {
            self.focus(id).ok();
            self.settle_view(id);
        }
    }

    /// Changing the mode seals the focused document's history and drops
    /// the pending keys.
    pub fn set_mode(&mut self, mode: Mode) {
        if mode != self.window.mode {
            self.seal_focused();
            let view = self.window.focused;
            if let Some(v) = self.store.view_mut(view) {
                v.move_run = None;
            }
            self.window.mode = mode;
            self.window.pending.clear();
        }
    }

    /// Sets how many lines and text columns the view shows and scrolls it
    /// to its cursor if the lines changed.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn set_view_size(
        &mut self,
        view: ViewId,
        rows: usize,
        columns: usize,
    ) -> Result<(), EditorError> {
        let v = self
            .store
            .view_mut(view)
            .ok_or(EditorError::UnknownView(view))?;
        let resized = v.width != columns;
        if resized {
            v.width = columns;
            v.follow = true;
        }
        if v.height != rows {
            v.height = rows;
            self.scroll_to_cursor(view);
        }
        if resized {
            self.sync_view_diagnostics(view);
        }
        Ok(())
    }

    /// Sets the width of the view's text area in logical pixels, which
    /// lines wrap at; a new width keeps the cursor's line on screen.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn set_view_width(&mut self, view: ViewId, width: f32) -> Result<(), EditorError> {
        let v = self
            .store
            .view_mut(view)
            .ok_or(EditorError::UnknownView(view))?;
        let width = if width.is_finite() {
            width.max(0.0)
        } else {
            0.0
        };
        if v.text_width.to_bits() == width.to_bits() {
            return Ok(());
        }
        v.text_width = width;
        if self.wraps(view) {
            self.sync_view_diagnostics(view);
            self.scroll_to_cursor(view);
        }
        Ok(())
    }

    /// Puts the view's cursors back into the model of the mode.
    pub(crate) fn settle_view(&mut self, id: ViewId) {
        let Some(view) = self.store.view(id) else {
            return;
        };
        let Some(doc) = self.store.document(view.document) else {
            return;
        };
        let snap = match self.window.mode {
            Mode::Normal | Mode::Select => snap_to_grapheme_prev,
            Mode::Insert => snap_to_grapheme_next,
        };
        let settled = commands::settle(doc.rope.slice(..), &view.selection, self.window.mode, snap);
        if let Some(selection) = settled
            && let Some(view) = self.store.view_mut(id)
        {
            view.selection = selection;
        }
    }

    /// The focused view's ranges fitted to normal mode, for a system
    /// paste that left select mode and pasted nothing.
    pub(super) fn fit_focused(&mut self) {
        if self.window.mode != Mode::Normal {
            return;
        }
        let Some(view) = self.store.view(self.window.focused) else {
            return;
        };
        let Some(doc) = self.store.document(view.document) else {
            return;
        };
        if let Some(selection) = commands::fitted(doc.rope.slice(..), &view.selection)
            && let Some(view) = self.store.view_mut(self.window.focused)
        {
            view.selection = selection;
        }
    }

    pub(crate) fn seal_focused(&mut self) {
        let document = self.focused_view().document;
        if let Some(doc) = self.store.document_mut(document) {
            doc.history.seal();
        }
    }

    pub(crate) fn scroll_to_cursor(&mut self, view: ViewId) {
        self.scroll_to_cursor_keeping(view, true);
    }

    /// As `scroll_to_cursor`; `block` keeps the block above the cursor's
    /// line on screen with it when it fits.
    pub(crate) fn scroll_to_cursor_keeping(&mut self, view: ViewId, block: bool) {
        let Some(v) = self.store.view(view) else {
            return;
        };
        let Some(doc) = self.store.document(v.document) else {
            return;
        };
        let at = Scroll {
            top: v.top,
            height: v.height,
            block,
        };
        let Some(layout) = self.layout_of(v) else {
            return;
        };
        let top = scrolled_top(doc.rope.slice(..), &v.selection, &layout, at);
        if let Some(v) = self.store.view_mut(view) {
            v.top = top;
            v.follow = true;
        }
    }

    /// Takes what the UI drew of the view: with the cursor followed since
    /// the last call, moves `left` to it as `FollowX::followed` does. The
    /// wheel and the scrollbar scroll within what it measured. False when
    /// `left` stayed.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn follow_x(&mut self, view: ViewId, measured: FollowX) -> Result<bool, EditorError> {
        let wraps = self.wraps(view);
        let v = self
            .store
            .view_mut(view)
            .ok_or(EditorError::UnknownView(view))?;
        v.measured = measured;
        if wraps {
            v.follow = false;
            let moved = v.left != 0.0;
            v.left = 0.0;
            return Ok(moved);
        }
        if !std::mem::take(&mut v.follow) {
            return Ok(false);
        }
        let left = measured.followed(v.left);
        let moved = left.to_bits() != v.left.to_bits();
        v.left = left;
        Ok(moved)
    }

    /// Whether the row of `v`'s primary cursor is on screen.
    pub(super) fn cursor_line_shown(&self, v: &View) -> bool {
        let Some(doc) = self.store.document(v.document) else {
            return false;
        };
        let text = doc.rope.slice(..);
        self.layout_of(v).is_some_and(|layout| {
            let row = layout.row_of_pos(cursor::cursor_position(text, v.selection.primary()));
            let top = layout.clamp(v.top);
            v.height > 0 && top <= row && row <= layout.bottom(top, v.height)
        })
    }
}
