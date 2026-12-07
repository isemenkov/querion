use std::collections::BTreeMap;
use std::ops::Index;
use std::path::Path;

use querion_core::{ChangeSet, RopeSlice};

use crate::cursor;
use crate::document::{Document, DocumentId};
use crate::jump::{Spot, Where};
use crate::view::{View, ViewId};

/// The open documents and the views on them, with the counters their ids
/// and orders come from.
#[derive(Debug)]
pub(crate) struct Store {
    documents: BTreeMap<DocumentId, Document>,
    views: BTreeMap<ViewId, View>,
    next_document: u32,
    next_view: u32,
    /// Raised each time a view gets focus.
    focus_count: u64,
    /// Given to the document shown next, so the buffer picker lists the
    /// most recently shown first.
    next_shown: u64,
}

impl Store {
    /// One document with one view on it, focused once.
    pub(crate) fn new(document: Document, view: View) -> Self {
        Self {
            documents: BTreeMap::from([(DocumentId(0), document)]),
            views: BTreeMap::from([(
                ViewId(0),
                View {
                    focused_at: 1,
                    ..view
                },
            )]),
            next_document: 1,
            next_view: 1,
            focus_count: 1,
            next_shown: 1,
        }
    }

    pub(crate) fn document(&self, id: DocumentId) -> Option<&Document> {
        self.documents.get(&id)
    }

    pub(crate) fn document_mut(&mut self, id: DocumentId) -> Option<&mut Document> {
        self.documents.get_mut(&id)
    }

    pub(crate) fn view(&self, id: ViewId) -> Option<&View> {
        self.views.get(&id)
    }

    pub(crate) fn view_mut(&mut self, id: ViewId) -> Option<&mut View> {
        self.views.get_mut(&id)
    }

    pub(crate) fn has_document(&self, id: DocumentId) -> bool {
        self.documents.contains_key(&id)
    }

    pub(crate) fn has_view(&self, id: ViewId) -> bool {
        self.views.contains_key(&id)
    }

    /// In id order.
    pub(crate) fn documents(&self) -> impl Iterator<Item = (DocumentId, &Document)> {
        self.documents.iter().map(|(&id, doc)| (id, doc))
    }

    pub(crate) fn documents_mut(&mut self) -> impl Iterator<Item = (DocumentId, &mut Document)> {
        self.documents.iter_mut().map(|(&id, doc)| (id, doc))
    }

    /// In id order.
    pub(crate) fn views(&self) -> impl Iterator<Item = (ViewId, &View)> {
        self.views.iter().map(|(&id, view)| (id, view))
    }

    pub(crate) fn views_mut(&mut self) -> impl Iterator<Item = (ViewId, &mut View)> {
        self.views.iter_mut().map(|(&id, view)| (id, view))
    }

    pub(crate) fn document_ids(&self) -> Vec<DocumentId> {
        self.documents.keys().copied().collect()
    }

    pub(crate) fn view_ids(&self) -> Vec<ViewId> {
        self.views.keys().copied().collect()
    }

    /// The views showing the document, in id order.
    pub(crate) fn views_of(&self, document: DocumentId) -> impl Iterator<Item = (ViewId, &View)> {
        self.views()
            .filter(move |(_, view)| view.document == document)
    }

    /// Whether a view shows the document.
    pub(crate) fn is_shown(&self, document: DocumentId) -> bool {
        self.views.values().any(|view| view.document == document)
    }

    pub(crate) fn add_document(&mut self, document: Document) -> DocumentId {
        let id = DocumentId(self.next_document);
        self.next_document += 1;
        self.documents.insert(id, document);
        id
    }

    pub(crate) fn remove_document(&mut self, id: DocumentId) -> Option<Document> {
        self.documents.remove(&id)
    }

    pub(crate) fn add_view(&mut self, view: View) -> ViewId {
        let id = self.next_view_id();
        self.views.insert(id, view);
        id
    }

    pub(crate) fn remove_view(&mut self, id: ViewId) -> Option<View> {
        self.views.remove(&id)
    }

    /// An id no view has had, for `insert_view`.
    pub(crate) const fn next_view_id(&mut self) -> ViewId {
        let id = ViewId(self.next_view);
        self.next_view += 1;
        id
    }

    /// Drops every view.
    pub(crate) fn clear_views(&mut self) {
        self.views.clear();
    }

    /// Adds a view under an id from `next_view_id`.
    pub(crate) fn insert_view(&mut self, id: ViewId, view: View) {
        self.views.insert(id, view);
    }

    /// Turns the spots on the document into spots on `path` at their
    /// line and column in `text`; without a path they go.
    pub(crate) fn close_spots(&mut self, id: DocumentId, path: Option<&Path>, text: RopeSlice<'_>) {
        for view in self.views.values_mut() {
            view.jumps.retain_map(|spot| spot.close(id, path, text));
        }
    }

    /// Points the spots on the document's path at it again.
    pub(crate) fn reopen_spots(&mut self, id: DocumentId) {
        let Self {
            documents, views, ..
        } = self;
        let Some(doc) = documents.get(&id) else {
            return;
        };
        let Some(path) = doc.path() else {
            return;
        };
        let text = doc.rope.slice(..);
        for spot in views.values_mut().flat_map(|view| view.jumps.spots_mut()) {
            spot.reopen(path, id, text);
        }
    }

    /// Moves the spots on the document through `changes` to its text.
    pub(crate) fn map_spots(&mut self, document: DocumentId, changes: &ChangeSet) {
        if changes.is_identity() {
            return;
        }
        if let Some((selection, _)) = self
            .documents
            .get_mut(&document)
            .and_then(|doc| doc.left.as_mut())
        {
            *selection = selection.map(changes);
        }
        for spot in self
            .views
            .values_mut()
            .flat_map(|view| view.jumps.spots_mut())
        {
            spot.map(document, changes);
        }
    }

    pub(crate) fn push_spot(&mut self, view: ViewId, spot: Spot) {
        let Self {
            views, documents, ..
        } = self;
        if let Some(v) = views.get_mut(&view) {
            v.jumps.push(spot, |a, b| same_place(documents, a, b));
        }
    }

    /// The spot `count` back in the view's jump list, which moves there.
    pub(crate) fn jump_back(&mut self, view: ViewId, count: usize) -> Option<Spot> {
        let Self {
            views, documents, ..
        } = self;
        let v = views.get_mut(&view)?;
        let present = Spot {
            at: Where::Open(v.document),
            selection: v.selection.clone(),
        };
        v.jumps
            .back(present, count, |a, b| same_place(documents, a, b))
    }

    /// The spot `count` forward in the view's jump list, which moves there.
    pub(crate) fn jump_ahead(&mut self, view: ViewId, count: usize) -> Option<Spot> {
        let Self {
            views, documents, ..
        } = self;
        let v = views.get_mut(&view)?;
        let present = Spot {
            at: Where::Open(v.document),
            selection: v.selection.clone(),
        };
        v.jumps
            .forward(&present, count, |a, b| same_place(documents, a, b))
    }

    /// Marks the document the most recently shown.
    pub(crate) fn mark_shown(&mut self, id: DocumentId) {
        if let Some(doc) = self.documents.get_mut(&id) {
            doc.shown = self.next_shown;
            self.next_shown += 1;
        }
    }

    /// Marks the view the most recently focused.
    pub(crate) fn stamp_focus(&mut self, id: ViewId) {
        self.focus_count += 1;
        if let Some(view) = self.views.get_mut(&id) {
            view.focused_at = self.focus_count;
        }
    }
}

/// Whether two spots are on the same document with their primary
/// cursors on the same line.
fn same_place(documents: &BTreeMap<DocumentId, Document>, a: &Spot, b: &Spot) -> bool {
    let line = |spot: &Spot| match &spot.at {
        Where::Open(id) => documents.get(id).map(|doc| {
            let text = doc.rope.slice(..);
            cursor::line_of(
                text,
                cursor::cursor_position(text, spot.selection.primary()),
            )
        }),
        Where::Closed { line, .. } => Some(*line),
    };
    let same_document = match (&a.at, &b.at) {
        (Where::Open(x), Where::Open(y)) => x == y,
        (Where::Closed { path: x, .. }, Where::Closed { path: y, .. }) => x == y,
        _ => false,
    };
    same_document && line(a) == line(b)
}

impl Index<DocumentId> for Store {
    type Output = Document;

    fn index(&self, id: DocumentId) -> &Document {
        &self.documents[&id]
    }
}

impl Index<ViewId> for Store {
    type Output = View;

    fn index(&self, id: ViewId) -> &View {
        &self.views[&id]
    }
}
