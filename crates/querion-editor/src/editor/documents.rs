use std::path::{Path, PathBuf};

use querion_core::{ChangeSet, Revision, Rope, Selection};
use querion_syntax::Grammar;

use crate::document::{Document, DocumentId, FileText, detect_line_ending};
use crate::error::EditorError;
use crate::indent::IndentUnit;
use crate::jump::{self, Where};
use crate::request::Place;
use crate::rows::Top;
use crate::view::{View, ViewId};

use super::Editor;

impl Editor {
    pub fn open_document(&mut self, rope: Rope, path: Option<PathBuf>) -> DocumentId {
        let id = self.store.add_document(Document::new(rope, path));
        self.pick_language(id);
        self.store.reopen_spots(id);
        id
    }

    /// Shows the file's text at `place`, cursor at 0. In the focused view
    /// the document shown there before stays open, unless it is a scratch
    /// without a path, unmodified and in no other view. A split without room leaves the document
    /// open in no view and says so in the message.
    ///
    /// A jump waiting for this path in the focused view lands its
    /// selection instead, and the document left is not added to the jump
    /// list. `Place::Restored` fills the views a restored session left
    /// waiting for the path.
    pub fn open_file(&mut self, path: PathBuf, file: FileText, place: Place) -> DocumentId {
        let focused = self.window.focused;
        let landing = self.window.pending_jump.take_if(|pending| {
            place == Place::Focused && pending.view == focused && pending.path == path
        });
        let console = self.console_opening(&path);
        let id = self
            .store
            .add_document(Document::from_file(file, Some(path)));
        self.pick_language(id);
        self.store.reopen_spots(id);
        if place == Place::Restored {
            self.fill_restored(id);
            return id;
        }
        if let Err(err) = self.show_at(id, place, landing.is_none()) {
            self.set_message(err.to_string());
        }
        if let Some(landing) = landing {
            let selection = landing.landing(self.store[id].rope.slice(..));
            self.land_spot(self.window.focused, &selection);
        }
        if console {
            self.console_opened(id);
        }
        id
    }

    /// `show_document` at `place`: in a new view split off `from` (the
    /// focused view once `from` is gone), which gets focus.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`; `NoRoom` for a split. Nothing changes then.
    pub fn show_document_at(&mut self, id: DocumentId, place: Place) -> Result<(), EditorError> {
        self.document(id)?;
        self.show_at(id, place, true)
    }

    pub(super) fn show_at(
        &mut self,
        id: DocumentId,
        place: Place,
        push: bool,
    ) -> Result<(), EditorError> {
        match place {
            Place::Focused => {
                if self.focused_view().document != id {
                    self.show(id, push);
                }
            }
            Place::Split { from, axis } => {
                let from = if self.store.has_view(from) {
                    from
                } else {
                    self.window.focused
                };
                self.room(from, axis)?;
                self.focus(from)?;
                self.split_view(axis)?;
                self.show(id, push);
            }
            Place::Restored => self.fill_restored(id),
            Place::Tab => {}
        }
        Ok(())
    }

    /// Shows an open document in the focused view where it was left, as
    /// `open_file` does. Nothing when it is shown there already.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn show_document(&mut self, id: DocumentId) -> Result<(), EditorError> {
        self.document(id)?;
        if self.focused_view().document != id {
            self.show(id, true);
        }
        Ok(())
    }

    /// The open document whose path is `path`, compared as written.
    #[must_use]
    pub fn document_at(&self, path: &Path) -> Option<DocumentId> {
        self.store
            .documents()
            .find(|(_, doc)| doc.path() == Some(path))
            .map(|(id, _)| id)
    }

    /// Gives the document a new path, after it was saved there.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn set_path(&mut self, document: DocumentId, path: PathBuf) -> Result<(), EditorError> {
        self.document_mut(document)?.path = Some(path);
        self.pick_language(document);
        self.store.reopen_spots(document);
        Ok(())
    }

    /// The grammar of the document's language.
    pub(crate) fn pick_language(&mut self, id: DocumentId) {
        let Some(doc) = self.store.document(id) else {
            return;
        };
        let language = doc
            .path()
            .and_then(|path| self.languages.language_for(path))
            .cloned();
        let grammar = language
            .as_ref()
            .and_then(|language| Grammar::from_name(&language.grammar));
        let name = language.map(|language| language.name);
        let Some(doc) = self.store.document_mut(id) else {
            return;
        };
        doc.set_grammar(grammar);
        doc.language = name;
    }

    /// Removes the document. Spots on it keep its path, or go with a
    /// document without one.
    pub(crate) fn remove_document(&mut self, id: DocumentId) {
        self.database_result_closed(id);
        let Some(doc) = self.store.remove_document(id) else {
            return;
        };
        self.store.close_spots(id, doc.path(), doc.rope.slice(..));
    }

    /// `show` without a jump, unless the focused view shows it already.
    pub(crate) fn show_restored(&mut self, id: DocumentId) {
        if self.focused_view().document != id {
            self.show(id, false);
        }
    }

    /// Modified documents, the focused one first, the rest in id order.
    #[must_use]
    pub fn modified_documents(&self) -> Vec<DocumentId> {
        let focused = self.focused_view().document;
        let mut modified: Vec<DocumentId> = self
            .store
            .documents()
            .filter(|(_, doc)| doc.is_modified())
            .map(|(id, _)| id)
            .collect();
        modified.sort_by_key(|&id| id != focused);
        modified
    }

    /// Shows the document in the focused view where it was left (see
    /// `landing`); with `push` the place left joins the view's jump list
    /// first. The document shown before stays open unless it has no path,
    /// is unmodified and no other view shows it.
    pub(super) fn show(&mut self, id: DocumentId, push: bool) {
        self.seal_focused();
        self.restoring.forget(self.window.focused);
        self.store.mark_shown(id);
        let focused = self.window.focused;
        let left = self.focused_spot();
        let landing = self.landing(focused, id);
        if push && (left.at != Where::Open(id) || left.selection != landing.0) {
            self.store.push_spot(focused, left);
        }
        if self
            .window
            .pending_jump
            .as_ref()
            .is_some_and(|pending| pending.view == focused)
        {
            self.window.pending_jump = None;
        }
        let previous = self.focused_view().document;
        self.put(focused, id, landing);
        self.window.pending.clear();
        let shown = self.store.is_shown(previous);
        if !shown
            && self.store.document(previous).is_some_and(|doc| {
                doc.path().is_none() && !doc.is_modified() && !doc.is_generated()
            })
        {
            self.remove_document(previous);
        }
        self.settle_view(focused);
        self.scroll_to_cursor(focused);
    }

    /// Where `id` opens in `view`: where the view is when it shows `id`
    /// already, else where the document was left, clamped to its text,
    /// else at 0.
    pub(super) fn landing(&self, view: ViewId, id: DocumentId) -> (Selection, Top) {
        if let Some(v) = self.store.view(view)
            && v.document == id
        {
            return (v.selection.clone(), v.top);
        }
        self.store
            .document(id)
            .and_then(|doc| {
                let (selection, top) = doc.left.as_ref()?;
                let text = doc.rope.slice(..);
                let top = (*top).min(text.len_lines().saturating_sub(1));
                Some((jump::clamp(text, selection), Top::line(top)))
            })
            .unwrap_or((Selection::point(0), Top::default()))
    }

    /// Shows `id` in `view` at `landing`, keeping the view's size, focus
    /// stamp, jump list and the documents it shows changes for; the
    /// document left keeps the view's place.
    pub(super) fn put(&mut self, view: ViewId, id: DocumentId, (selection, top): (Selection, Top)) {
        let Some(v) = self.store.view_mut(view) else {
            return;
        };
        let next = View {
            height: v.height,
            width: v.width,
            focused_at: v.focused_at,
            jumps: std::mem::take(&mut v.jumps),
            selection,
            top,
            ..View::new(id)
        };
        let replaced = std::mem::replace(v, next);
        if replaced.document != id
            && let Some(doc) = self.store.document_mut(replaced.document)
        {
            doc.left = Some((replaced.selection, replaced.top.line));
        }
    }

    /// The documents the tab bar lists, in open order: every open one
    /// but a document without a path, unmodified and in no view, which
    /// holds nothing to switch to.
    #[must_use]
    pub fn tabs(&self) -> Vec<DocumentId> {
        self.store
            .documents()
            .filter(|&(id, doc)| {
                doc.path().is_some()
                    || doc.is_generated()
                    || doc.is_modified()
                    || self.store.is_shown(id)
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// Shows the tab `count` after (`forward`) or before the focused
    /// view's in the focused view, wrapping; nothing with one tab.
    pub(crate) fn step_tab(&mut self, count: usize, forward: bool) {
        let tabs = self.tabs();
        let current = self.focused_view().document;
        let Some(at) = tabs.iter().position(|&id| id == current) else {
            return;
        };
        let step = count % tabs.len();
        let to = if forward {
            (at + step) % tabs.len()
        } else {
            (at + tabs.len() - step) % tabs.len()
        };
        if to != at {
            self.show(tabs[to], true);
        }
    }

    /// Closes the focused view's document as the user asked; every view
    /// showing it shows the most recently shown other tab instead, or a
    /// new scratch, which this window shows under the dashboard unless
    /// `dashboard-on-last-close` is off.
    ///
    /// # Errors
    ///
    /// `Unsaved` for a modified document without `force`; nothing
    /// changes then.
    pub(crate) fn close_buffer(&mut self, force: bool) -> Result<(), EditorError> {
        self.close_buffer_by_user(self.focused_view().document, force)
    }

    /// `close_buffer` for any open document.
    ///
    /// # Errors
    ///
    /// As `close_buffer`.
    pub(crate) fn close_buffer_by_user(
        &mut self,
        id: DocumentId,
        force: bool,
    ) -> Result<(), EditorError> {
        if !force && self.close_asks(id) {
            return Ok(());
        }
        if self.close_buffer_of(id, force)? {
            self.dashboard_after_last_close();
        }
        Ok(())
    }

    /// The dashboard after a user's close left only a new scratch, unless
    /// `dashboard-on-last-close` is off.
    pub(crate) fn dashboard_after_last_close(&mut self) {
        if self.settings.dashboard_on_last_close() {
            self.show_dashboard();
        }
    }

    /// Closes the document without the dashboard, for closes the user did
    /// not ask for. True when no other tab was left, so its views show a
    /// new scratch.
    ///
    /// # Errors
    ///
    /// As `close_buffer`.
    pub(crate) fn close_buffer_of(
        &mut self,
        id: DocumentId,
        force: bool,
    ) -> Result<bool, EditorError> {
        if !force && self.store.document(id).is_some_and(Document::is_modified) {
            return Err(EditorError::Unsaved);
        }
        let next = self
            .tabs()
            .into_iter()
            .filter(|&tab| tab != id)
            .max_by_key(|&tab| (self.store[tab].shown, std::cmp::Reverse(tab)));
        let to_scratch = next.is_none();
        let next = next.unwrap_or_else(|| self.open_document(Rope::new(), None));
        self.seal_focused();
        let on: Vec<ViewId> = self.store.views_of(id).map(|(view, _)| view).collect();
        for view in on {
            self.restoring.forget(view);
            for window in self.all_windows_mut() {
                window.pending_jump.take_if(|pending| pending.view == view);
            }
            let landing = self.landing(view, next);
            self.put(view, next, landing);
            self.store.mark_shown(next);
            self.settle_view(view);
            self.scroll_to_cursor(view);
        }
        self.window.pending.clear();
        self.remove_document(id);
        Ok(to_scratch)
    }

    /// Records that `revision` of the document is the text on disk now.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn mark_saved(
        &mut self,
        document: DocumentId,
        revision: Revision,
    ) -> Result<(), EditorError> {
        self.document_mut(document)?.saved = Some(revision);
        Ok(())
    }

    /// Records that no revision of the document is on disk, so it reads
    /// as modified until saved.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn mark_unsaved(&mut self, document: DocumentId) -> Result<(), EditorError> {
        self.document_mut(document)?.saved = None;
        Ok(())
    }

    /// Replaces the text with the file's new text, given as `changes`
    /// computed against `version`, as one sealed revision that undo can
    /// take back. Views map their selections through it and settle into
    /// the mode; the document reads unmodified and takes the file's
    /// encoding, read-only state and line ending. Read-only documents
    /// reload too. False and no change when the document is no longer at
    /// `version`.
    ///
    /// # Errors
    ///
    /// `History` if `changes` does not fit the text. Nothing changes then.
    pub fn reload(
        &mut self,
        document: DocumentId,
        version: u64,
        changes: &ChangeSet,
        file: &FileText,
    ) -> Result<bool, EditorError> {
        if !self.is_current(document, version) {
            return Ok(false);
        }
        self.apply_sealed(document, changes)?;
        let doc = self.document_mut(document)?;
        debug_assert_eq!(doc.rope.len_chars(), file.text.len_chars());
        doc.saved = Some(doc.history.current());
        doc.encoding = file.encoding;
        doc.read_only = file.read_only;
        doc.line_ending = detect_line_ending(doc.rope.slice(..));
        doc.indent_unit = IndentUnit::detect(doc.rope.slice(..));
        self.store.map_spots(document, changes);
        self.map_views(document, changes);
        Ok(true)
    }

    /// The path relative to the working directory when under it, else as
    /// it is; the scratch name without a path.
    pub(crate) fn document_name(&self, doc: &Document) -> String {
        doc.path()
            .map_or_else(|| doc.name(), |path| self.relative(path))
    }

    /// The document's path relative to the working directory, or its
    /// name without one.
    pub(crate) fn document_label(&self, document: DocumentId) -> String {
        self.store
            .document(document)
            .map_or_default(|doc| self.document_name(doc))
    }

    pub(crate) fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.working_dir)
            .unwrap_or(path)
            .display()
            .to_string()
    }

    pub(super) fn document_mut(&mut self, id: DocumentId) -> Result<&mut Document, EditorError> {
        self.store
            .document_mut(id)
            .ok_or(EditorError::UnknownDocument(id))
    }

    /// # Errors
    ///
    /// `UnknownDocument`, `ReadOnly`.
    pub(crate) fn writable(&mut self, id: DocumentId) -> Result<&mut Document, EditorError> {
        let doc = self.document_mut(id)?;
        match doc.read_only {
            Some(why) => Err(EditorError::ReadOnly(why)),
            None => Ok(doc),
        }
    }
}
