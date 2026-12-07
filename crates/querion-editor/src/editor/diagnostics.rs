use crate::cursor;
use crate::diagnostic::{self, Diagnostic};
use crate::document::DocumentId;
use crate::error::EditorError;
use crate::inline_diagnostics::InlineDiagnostics;

use super::Editor;

impl Editor {
    /// Replaces the document's diagnostics, their ranges cut to the
    /// text, and gives its views their inline rows again.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn set_diagnostics(
        &mut self,
        document: DocumentId,
        mut items: Vec<Diagnostic>,
    ) -> Result<(), EditorError> {
        self.document(document)?;
        let stamp = self.diagnostics.next_serial();
        let doc = self.document_mut(document)?;
        diagnostic::settle(&mut items, doc.rope.len_chars());
        doc.diagnostics = items;
        doc.diagnostics_stamp = stamp;
        self.sync_diagnostic_blocks();
        Ok(())
    }

    /// Replaces the diagnostics one source gave, as `set_diagnostics`
    /// does, keeping the other sources' ones.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn set_source_diagnostics(
        &mut self,
        document: DocumentId,
        server: usize,
        items: Vec<Diagnostic>,
    ) -> Result<(), EditorError> {
        let doc = self.document_mut(document)?;
        let mut kept: Vec<Diagnostic> = doc
            .diagnostics
            .iter()
            .filter(|item| item.server != server)
            .cloned()
            .collect();
        kept.extend(items.into_iter().map(|item| Diagnostic { server, ..item }));
        self.set_diagnostics(document, kept)
    }

    /// The most severe diagnostic under the focused view's primary
    /// cursor.
    #[must_use]
    pub fn diagnostic_at_cursor(&self) -> Option<&Diagnostic> {
        let view = self.focused_view();
        let doc = self.store.document(view.document)?;
        let pos = cursor::cursor_position(doc.rope.slice(..), view.selection.primary());
        let end = doc.diagnostics.partition_point(|item| item.start <= pos);
        doc.diagnostics[..end]
            .iter()
            .filter(|item| item.covers(pos))
            .min_by_key(|item| item.severity)
    }
}

/// How diagnostics show, and the counter their sets are stamped with.
#[derive(Debug)]
pub(crate) struct DiagnosticsState {
    /// Raised whenever a document's diagnostics are set; each document
    /// keeps the value of its last set.
    serial: u64,
    inline: InlineDiagnostics,
    /// Whether diagnostics show inside the text this run.
    shown: bool,
}

impl Default for DiagnosticsState {
    fn default() -> Self {
        Self {
            serial: 0,
            inline: InlineDiagnostics::default(),
            shown: true,
        }
    }
}

impl DiagnosticsState {
    pub(crate) const fn next_serial(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    pub(crate) const fn inline(&self) -> InlineDiagnostics {
        self.inline
    }

    pub(crate) const fn set_inline(&mut self, inline: InlineDiagnostics) {
        self.inline = inline;
    }

    pub(crate) const fn shown(&self) -> bool {
        self.shown
    }

    pub(crate) const fn set_shown(&mut self, shown: bool) {
        self.shown = shown;
    }
}
