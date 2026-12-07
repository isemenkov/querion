use std::cell::RefCell;
use std::collections::HashMap;
use std::ops;
use std::sync::Arc;

use querion_syntax::Span;

use crate::document::DocumentId;
use crate::view::ViewId;
use crate::wrap::Measure;

/// What the highlights a view was given were built from.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HighlightKey {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    /// The id, not a copy: the last copy of a replaced tree is freed
    /// where the parse answer is taken.
    pub(crate) tree: Option<u64>,
    pub(crate) lines: ops::Range<usize>,
}

/// The highlights a view was given last, for the frames that draw the
/// same lines of the same text and tree again.
#[derive(Debug)]
struct Highlighted {
    key: HighlightKey,
    spans: Arc<[Span]>,
}

/// What drawing reuses between frames: highlights, and the counters and
/// measure wrapped rows are matched by.
#[derive(Debug, Default)]
pub(crate) struct RenderCache {
    highlighted: RefCell<HashMap<ViewId, Highlighted>>,
    /// Raised each time a view's blocks change.
    blocks_generation: u64,
    /// How the binary's fonts measure text, raised in generation on
    /// every new one.
    measure: Option<(Measure, u64)>,
}

impl RenderCache {
    /// The view's last highlights when they were built from `key`.
    pub(crate) fn highlights(&self, view: ViewId, key: &HighlightKey) -> Option<Arc<[Span]>> {
        self.highlighted
            .borrow()
            .get(&view)
            .filter(|last| last.key == *key)
            .map(|last| Arc::clone(&last.spans))
    }

    /// Keeps `spans` as the view's last highlights, dropping those of
    /// views no longer `live`. The lines within a screen of what each
    /// view of the document asked for last.
    pub(crate) fn keep_highlights(
        &self,
        view: ViewId,
        key: HighlightKey,
        spans: Arc<[Span]>,
        live: impl Fn(&ViewId) -> bool,
    ) -> Vec<ops::Range<usize>> {
        let document = key.document;
        let mut highlighted = self.highlighted.borrow_mut();
        highlighted.retain(|id, _| live(id));
        highlighted.insert(view, Highlighted { key, spans });
        highlighted
            .values()
            .filter(|last| last.key.document == document)
            .map(|last| {
                let lines = &last.key.lines;
                let screen = lines.len();
                lines.start.saturating_sub(screen)..lines.end.saturating_add(screen)
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn highlighted_views(&self) -> Vec<ViewId> {
        let mut views: Vec<ViewId> = self.highlighted.borrow().keys().copied().collect();
        views.sort_unstable();
        views
    }

    pub(crate) const fn next_blocks_generation(&mut self) -> u64 {
        self.blocks_generation += 1;
        self.blocks_generation
    }

    pub(crate) fn measure(&self) -> Option<(&Measure, u64)> {
        self.measure
            .as_ref()
            .map(|(measure, generation)| (measure, *generation))
    }

    pub(crate) fn set_measure(&mut self, measure: Measure) {
        let generation = self.measure.as_ref().map_or(1, |(_, at)| at + 1);
        self.measure = Some((measure, generation));
    }
}
