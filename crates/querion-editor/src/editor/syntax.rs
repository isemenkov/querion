use std::ops;
use std::sync::Arc;

use querion_syntax::{Span, Tree};

use super::render_cache::HighlightKey;
use crate::document::DocumentId;
use crate::request::Request;
use crate::view::ViewId;

use super::Editor;

impl Editor {
    /// The answer to `Request::Parse`; dropped unless the document is
    /// still at `version` with the grammar it was asked for. `changed`
    /// holds the byte ranges whose syntax differs from the request's old
    /// tree, whose kept highlights are dropped; `None` drops all. `Ok`
    /// when taken, with the tree it replaced; `Err` with the tree when
    /// dropped. Freeing a big tree takes hundreds of microseconds, so the
    /// caller frees them off the frame.
    ///
    /// # Errors
    ///
    /// The tree, when the document moved on or lost its syntax.
    pub fn parse_result(
        &mut self,
        document: DocumentId,
        version: u64,
        tree: Tree,
        changed: Option<Vec<ops::Range<usize>>>,
    ) -> Result<Option<Tree>, Tree> {
        if !self.is_current(document, version) {
            return Err(tree);
        }
        let Some(doc) = self.store.document_mut(document) else {
            return Err(tree);
        };
        let Some(syntax) = doc.syntax.as_mut() else {
            return Err(tree);
        };
        let replaced = syntax.set_tree(tree);
        let line_spans = doc.line_spans.get_mut();
        match changed {
            Some(changed) => line_spans.drop_bytes(&doc.rope, &changed),
            None => line_spans.clear(),
        }
        Ok(replaced)
    }

    /// The highlights of the view's document over `lines`, sorted, in
    /// bytes of the text; lines over `HIGHLIGHT_LINE_LIMIT` bytes have
    /// none. Empty without syntax. Each view's last answer is kept and
    /// given again while document, version, tree and lines stay the same;
    /// answers of closed views are dropped when an answer is kept. The
    /// answer is built from the document's highlights per line, querying
    /// the lines it lacks; it keeps the lines within a screen of what its
    /// views asked for last.
    #[must_use]
    pub fn highlights(&self, view: ViewId, lines: ops::Range<usize>) -> Arc<[Span]> {
        let Some((document, doc)) = self.store.view(view).and_then(|view| {
            self.store
                .document(view.document)
                .map(|doc| (view.document, doc))
        }) else {
            return Arc::new([]);
        };
        let Some(syntax) = &doc.syntax else {
            return Arc::new([]);
        };
        let key = HighlightKey {
            document,
            version: doc.version,
            tree: syntax.tree().map(Tree::id),
            lines,
        };
        if let Some(spans) = self.render.highlights(view, &key) {
            return spans;
        }
        let lines = key.lines.clone();
        let mut line_spans = doc.line_spans.borrow_mut();
        let spans: Arc<[Span]> = if syntax.tree().is_some() {
            line_spans.fill(syntax, &doc.rope, lines.clone());
            line_spans.collect(&doc.rope, lines.clone()).into()
        } else {
            Arc::new([])
        };
        let kept = self
            .render
            .keep_highlights(view, key, Arc::clone(&spans), |id| self.store.has_view(*id));
        line_spans.keep(&kept);
        spans
    }

    /// Asks for a parse of every document whose tree is behind its text,
    /// unless asked at this version already.
    pub(super) fn queue_parses(&mut self) {
        for (document, doc) in self.store.documents_mut() {
            let Some(syntax) = &doc.syntax else {
                continue;
            };
            if !syntax.needs_parse() || doc.parse_asked == Some(doc.version) {
                continue;
            }
            doc.parse_asked = Some(doc.version);
            self.requests.push(Request::Parse {
                document,
                version: doc.version,
                grammar: syntax.grammar(),
                text: doc.rope.clone(),
                old: syntax.tree().cloned(),
            });
        }
    }
}
