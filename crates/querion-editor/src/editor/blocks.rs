use std::sync::Arc;

use crate::error::EditorError;
use crate::rows::{Block, BlockSource, ViewRows, Wrap};
use crate::view::{View, ViewId};
use crate::wrap::Measure;

use super::Editor;

impl Editor {
    /// How text is measured for wrapping, as the binary's fonts lay it
    /// out; a new one rewraps every view.
    pub fn set_measure(&mut self, measure: Measure) {
        self.render.set_measure(measure);
        if self.settings.soft_wrap() {
            self.rewrap();
        }
    }

    /// Every view's rows again after its wraps changed, its cursor's
    /// line on screen.
    pub(super) fn rewrap(&mut self) {
        let ids: Vec<ViewId> = self.store.view_ids();
        for view in ids {
            if let Some(v) = self.store.view_mut(view) {
                v.left = 0.0;
                v.follow = true;
            }
            self.sync_view_diagnostics(view);
            self.scroll_to_cursor(view);
        }
    }

    /// How `v` wraps its lines, when it does.
    pub(crate) fn wrap_of<'a>(&'a self, v: &'a View) -> Option<Wrap<'a>> {
        let (measure, generation) = self.render.measure()?;
        let log = self.database.grids.contains_key(&v.document);
        (self.settings.soft_wrap() && !log && v.text_width > 0.0).then_some(Wrap {
            measure,
            generation,
            width: v.text_width,
            cache: &v.wraps,
        })
    }

    /// The rows `v` shows of its document.
    pub(crate) fn layout_of<'a>(&'a self, v: &'a View) -> Option<ViewRows<'a>> {
        let doc = self.store.document(v.document)?;
        Some(ViewRows::new(&v.rows, doc.rope.slice(..), self.wrap_of(v)))
    }

    /// The rows the view shows of its document.
    ///
    /// # Errors
    ///
    /// `UnknownView`, `UnknownDocument`.
    pub fn view_rows(&self, view: ViewId) -> Result<ViewRows<'_>, EditorError> {
        let v = self.view(view)?;
        self.layout_of(v)
            .ok_or(EditorError::UnknownDocument(v.document))
    }

    /// Whether the view wraps its lines.
    #[must_use]
    pub fn wraps(&self, view: ViewId) -> bool {
        self.store
            .view(view)
            .is_some_and(|v| self.wrap_of(v).is_some())
    }

    /// Replaces the blocks `source` gave the view. The first shown row
    /// stays where it was in its block, at the line itself when that
    /// block is gone; a cursor line on screen stays on screen.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn set_blocks(
        &mut self,
        view: ViewId,
        source: BlockSource,
        mut blocks: Vec<Block>,
    ) -> Result<(), EditorError> {
        blocks.sort_by_key(|block| block.line);
        let generation = self.render.next_blocks_generation();
        let v = self
            .store
            .view(view)
            .ok_or(EditorError::UnknownView(view))?;
        let Some(doc) = self.store.document(v.document) else {
            return Ok(());
        };
        let lines = doc.rope.len_lines();
        let shown = self.cursor_line_shown(v);
        let rows = Arc::new(v.rows.with(source, blocks, generation));
        let v = self
            .store
            .view_mut(view)
            .ok_or(EditorError::UnknownView(view))?;
        let line = v.top.line;
        let old = v.rows.block_len(line, lines);
        let new = rows.block_len(line, lines);
        v.top.skip = if v.top.skip >= old {
            new + (v.top.skip - old)
        } else {
            v.top.skip.min(new)
        };
        v.rows = rows;
        let follow = v.follow;
        if shown {
            self.scroll_to_cursor_keeping(view, false);
            if let Some(v) = self.store.view_mut(view) {
                v.follow = follow;
            }
        }
        Ok(())
    }

    /// The view's blocks of every source, merged per line in line order.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn blocks(&self, view: ViewId) -> Result<&[Block], EditorError> {
        Ok(self.view(view)?.rows.blocks())
    }
}
