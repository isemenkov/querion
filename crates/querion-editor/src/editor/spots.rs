use querion_core::{ChangeSet, Selection, Transaction};

use crate::document::DocumentId;
use crate::error::EditorError;
use crate::jump::{self, Spot, Where};
use crate::request::Place;
use crate::view::ViewId;

use super::{Editor, PendingJump};

impl Editor {
    /// The focused view's document and selection.
    pub(crate) fn focused_spot(&self) -> Spot {
        let view = self.focused_view();
        Spot {
            at: Where::Open(view.document),
            selection: view.selection.clone(),
        }
    }

    /// Adds the view's present spot to its jump list.
    pub(crate) fn push_jump(&mut self, view: ViewId) {
        let Some(v) = self.store.view(view) else {
            return;
        };
        let spot = Spot {
            at: Where::Open(v.document),
            selection: v.selection.clone(),
        };
        self.store.push_spot(view, spot);
    }

    /// Shows the spot in the focused view without adding to its jump
    /// list. A spot in a closed document opens it; the selection lands
    /// once it is shown in this view.
    ///
    /// # Errors
    ///
    /// As `open_path`; opening the file may still fail in the binary,
    /// which leaves the view as it is.
    pub(crate) fn go_to_spot(&mut self, spot: Spot) -> Result<(), EditorError> {
        let id = match &spot.at {
            Where::Open(id) if self.store.has_document(*id) => *id,
            Where::Open(_) => return Ok(()),
            Where::Closed { path, line, .. } => {
                if let Some(id) = self.document_at(path) {
                    id
                } else {
                    let line = (spot.selection == Selection::point(0)).then_some(*line);
                    let path = path.clone();
                    if !self.restoring.contains(&path) {
                        self.open_path(path.clone(), Place::Focused)?;
                    }
                    self.window.pending_jump = Some(PendingJump {
                        view: self.window.focused,
                        path,
                        selection: spot.selection,
                        line,
                    });
                    return Ok(());
                }
            }
        };
        if self.focused_view().document != id {
            self.show(id, false);
        }
        self.land_spot(self.window.focused, &spot.selection);
        Ok(())
    }

    /// Gives the view `selection` fitted to its text and the mode.
    pub(crate) fn land_spot(&mut self, view: ViewId, selection: &Selection) {
        let Some(v) = self.store.view(view) else {
            return;
        };
        let Some(doc) = self.store.document(v.document) else {
            return;
        };
        let fitted = jump::fit(doc.rope.slice(..), selection, self.window.mode);
        if let Some(v) = self.store.view_mut(view) {
            v.selection = fitted;
        }
        self.scroll_to_cursor(view);
    }

    pub(super) fn land_step(
        &mut self,
        view: ViewId,
        document: DocumentId,
        tx: Option<Transaction>,
    ) -> bool {
        let Some(tx) = tx else {
            return false;
        };
        self.close_popups();
        let after = tx
            .selection()
            .cloned()
            .unwrap_or_else(|| self.store[view].selection.map(tx.changes()));
        self.land(view, document, tx.changes(), after);
        true
    }

    /// After `changes` went into the document's rope: gives `view` its
    /// selection and scrolls it to its cursor, maps the other views on the
    /// document and keeps their top line, raises the version.
    pub(crate) fn land(
        &mut self,
        view: ViewId,
        document: DocumentId,
        changes: &ChangeSet,
        after: Selection,
    ) {
        self.popups_land(view, document, changes);
        let last = self
            .store
            .document(document)
            .map_or(0, |doc| doc.rope.len_lines() - 1);
        for (id, v) in self.store.views_mut() {
            if v.document != document {
                continue;
            }
            v.expansions = None;
            if id != view {
                v.selection = v.selection.map(changes);
                v.top = v.top.min_line(last);
            }
        }
        if let Some(v) = self.store.view_mut(view) {
            v.selection = after;
        }
        self.store.map_spots(document, changes);
        self.scroll_to_cursor(view);
        if !changes.is_identity()
            && let Some(doc) = self.store.document_mut(document)
        {
            let version = doc.version;
            doc.version += 1;
            for window in std::iter::once(&mut self.window) {
                if let Some(hits) = window
                    .hits
                    .as_mut()
                    .filter(|hits| hits.document == document && hits.version == version)
                {
                    hits.push(changes);
                    hits.version = version + 1;
                    hits.provisional = true;
                    hits.serial = self.search.next_hits_serial();
                }
            }
        }
    }
}
