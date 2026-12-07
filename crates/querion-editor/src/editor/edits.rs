use std::path::PathBuf;
use std::time::Instant;

use querion_core::change::{keep_breaks, map_kept};
use querion_core::grapheme::snap_to_grapheme_next;
use querion_core::{ChangeSet, Edit, HistoryError, Range, Selection, Transaction};

use crate::commands;
use crate::document::{Document, DocumentId, Encoding, FileText};
use crate::error::EditorError;
use crate::indent::IndentUnit;
use crate::input::printable;
use crate::mode::Mode;
use crate::pairs;
use crate::prompt::PromptKind;
use crate::view::ViewId;

use super::{Editor, Held, Record};

impl Editor {
    /// Applies `changes` to the text as one sealed revision that undo can
    /// take back, as a change from outside the editor: no view's
    /// selection is the one it was made from.
    ///
    /// # Errors
    ///
    /// `History` if `changes` does not fit the text. Nothing changes then.
    pub(crate) fn apply_sealed(
        &mut self,
        document: DocumentId,
        changes: &ChangeSet,
    ) -> Result<(), EditorError> {
        let before = self
            .store
            .views_of(document)
            .map(|(_, view)| view)
            .next()
            .map_or_else(|| Selection::point(0), |view| view.selection.clone());
        let tx = Transaction::new(changes.clone());
        let now = Instant::now();
        let doc = self.document_mut(document)?;
        doc.history.seal();
        let text_before = doc.before_edit();
        doc.history.apply(&tx, &before, &mut doc.rope, now)?;
        doc.edited(text_before, changes);
        doc.history.seal();
        if !changes.is_identity() {
            doc.version += 1;
        }
        Ok(())
    }

    /// Maps the selections of the views on the document through
    /// `changes`, applied by `apply_sealed`, and settles them.
    pub(crate) fn map_views(&mut self, document: DocumentId, changes: &ChangeSet) {
        let Some(last) = self
            .store
            .document(document)
            .map(|doc| doc.rope.len_lines() - 1)
        else {
            return;
        };
        let ids: Vec<ViewId> = self.store.views_of(document).map(|(id, _)| id).collect();
        for id in ids {
            if let Some(view) = self.store.view_mut(id) {
                view.selection = view.selection.map(changes);
                view.top = view.top.min_line(last);
                view.expansions = None;
            }
            self.settle_view(id);
        }
        self.scroll_to_cursor(self.window.focused);
    }

    /// Applies `tx` as an edit made from `view` and records it. The view
    /// gets the transaction's selection, or its own mapped through the
    /// change; other views on the document map theirs. An edit that would
    /// join a lone `\r` with a `\n` into one break also turns that `\r`
    /// into the document's line ending, so both stay breaks.
    ///
    /// # Errors
    ///
    /// `UnknownView`; `ReadOnly`; `History` as in `History::apply`.
    /// Nothing changes then.
    pub fn apply(
        &mut self,
        view: ViewId,
        tx: &Transaction,
        now: Instant,
    ) -> Result<(), EditorError> {
        self.apply_recorded(view, tx, now, Record::Grouped)
    }

    /// As `apply` for a text move: the edit joins the undo step of the
    /// move before it when the view still shows the document, revision,
    /// selection and mode that move left, else it starts a new one.
    ///
    /// # Errors
    ///
    /// As `apply`.
    pub(crate) fn apply_joined(
        &mut self,
        view: ViewId,
        tx: &Transaction,
        now: Instant,
    ) -> Result<(), EditorError> {
        let mode = self.window.mode;
        let joins = {
            let v = self.view(view)?;
            let revision = self.document(v.document)?.history.current();
            v.move_run
                .as_ref()
                .is_some_and(|(document, at, selection, was)| {
                    *document == v.document
                        && *at == revision
                        && *selection == v.selection
                        && *was == mode
                })
        };
        let record = if joins {
            Record::Joined
        } else {
            Record::Sealed
        };
        self.apply_recorded(view, tx, now, record)?;
        let Some(v) = self.store.view(view) else {
            return Ok(());
        };
        let run = self
            .store
            .document(v.document)
            .map(|doc| (v.document, doc.history.current(), v.selection.clone(), mode));
        if let Some(v) = self.store.view_mut(view) {
            v.move_run = run;
        }
        Ok(())
    }

    pub(super) fn apply_recorded(
        &mut self,
        view: ViewId,
        tx: &Transaction,
        now: Instant,
        record: Record,
    ) -> Result<(), EditorError> {
        let (document, before) = {
            let v = self.view(view)?;
            (v.document, v.selection.clone())
        };
        let doc = self.writable(document)?;
        let fix = keep_breaks(&doc.rope, tx.changes(), doc.line_ending.as_str())
            .map_err(HistoryError::from)?;
        let after = tx
            .selection()
            .cloned()
            .unwrap_or_else(|| before.map(tx.changes()));
        let kept;
        let tx = if fix.is_identity() {
            tx
        } else {
            let changes = tx.changes().compose(&fix).map_err(HistoryError::from)?;
            let after = after.transform(|range| {
                Range::new(map_kept(&fix, range.anchor), map_kept(&fix, range.head))
            });
            kept = Transaction::new(changes).with_selection(after);
            &kept
        };
        let text_before = doc.before_edit();
        match record {
            Record::Grouped => doc.history.apply(tx, &before, &mut doc.rope, now)?,
            Record::Joined => {
                let saved = doc.saved;
                doc.history
                    .apply_joined(tx, &before, &mut doc.rope, now, saved)?;
            }
            Record::Sealed => {
                doc.history.seal();
                doc.history.apply(tx, &before, &mut doc.rope, now)?;
            }
        }
        doc.edited(text_before, tx.changes());
        let after = tx.selection().cloned().unwrap_or(after);
        self.land(view, document, tx.changes(), after);
        Ok(())
    }

    /// Moves the document's history one step back; false at the root.
    ///
    /// # Errors
    ///
    /// `UnknownView`, `ReadOnly`.
    pub fn undo(&mut self, view: ViewId) -> Result<bool, EditorError> {
        let document = self.view(view)?.document;
        let doc = self.writable(document)?;
        let text_before = doc.before_edit();
        let tx = doc.history.undo(&mut doc.rope)?;
        if let Some(tx) = &tx {
            doc.edited(text_before, tx.changes());
        }
        Ok(self.land_step(view, document, tx))
    }

    /// Moves the document's history one step forward; false at a leaf.
    ///
    /// # Errors
    ///
    /// `UnknownView`, `ReadOnly`.
    pub fn redo(&mut self, view: ViewId) -> Result<bool, EditorError> {
        let document = self.view(view)?.document;
        let doc = self.writable(document)?;
        let text_before = doc.before_edit();
        let tx = doc.history.redo(&mut doc.rope)?;
        if let Some(tx) = &tx {
            doc.edited(text_before, tx.changes());
        }
        Ok(self.land_step(view, document, tx))
    }

    /// A selection change alone; it records nothing in the history.
    ///
    /// # Errors
    ///
    /// `UnknownView`; `SelectionOutOfBounds` if it does not fit the text.
    pub fn set_selection(&mut self, view: ViewId, selection: Selection) -> Result<(), EditorError> {
        let document = self.view(view)?.document;
        let len = self.document(document)?.rope.len_chars();
        if !selection.is_within(len) {
            return Err(EditorError::SelectionOutOfBounds { len });
        }
        if let Some(v) = self.store.view_mut(view) {
            v.selection = selection;
        }
        self.scroll_to_cursor(view);
        Ok(())
    }

    /// Restores a document a crashed session left: opens `base` at `path`,
    /// or takes the document already open there, and applies `changes`
    /// as one sealed revision, so undo brings `base` back. A new document
    /// reads modified against `base` and takes `encoding`. The document is
    /// shown in the focused view; views on it settle in the mode.
    ///
    /// # Errors
    ///
    /// `ReadOnly` for a read-only document open at `path`; `History` if
    /// `changes` does not fit the text. Nothing changes then.
    pub fn restore(
        &mut self,
        path: Option<PathBuf>,
        base: FileText,
        changes: &ChangeSet,
        encoding: Encoding,
    ) -> Result<DocumentId, EditorError> {
        let tx = Transaction::new(changes.clone());
        let now = Instant::now();
        let open = path.as_deref().and_then(|path| self.document_at(path));
        let Some(id) = open else {
            let mut doc = Document::from_file(base, path);
            doc.encoding = encoding;
            doc.history
                .apply(&tx, &Selection::point(0), &mut doc.rope, now)?;
            doc.history.seal();
            doc.indent_unit = IndentUnit::detect(doc.rope.slice(..));
            if !changes.is_identity() {
                doc.version += 1;
            }
            let id = self.store.add_document(doc);
            self.pick_language(id);
            self.store.reopen_spots(id);
            self.show(id, true);
            return Ok(id);
        };
        let before = self
            .store
            .views_of(id)
            .map(|(_, view)| view)
            .next()
            .map_or_else(|| Selection::point(0), |view| view.selection.clone());
        let doc = self.writable(id)?;
        doc.history.seal();
        let text_before = doc.before_edit();
        doc.history.apply(&tx, &before, &mut doc.rope, now)?;
        doc.edited(text_before, changes);
        doc.history.seal();
        if !changes.is_identity() {
            doc.version += 1;
        }
        let last = doc.rope.len_lines() - 1;
        self.store.map_spots(id, changes);
        let ids: Vec<ViewId> = self.store.views_of(id).map(|(view, _)| view).collect();
        for view in ids {
            if let Some(v) = self.store.view_mut(view) {
                v.selection = v.selection.map(changes);
                v.top = v.top.min_line(last);
                v.expansions = None;
            }
            self.settle_view(view);
        }
        self.show_document(id)?;
        self.scroll_to_cursor(self.window.focused);
        Ok(id)
    }

    /// Typed text: into the `:` line while one is open; else in insert
    /// mode, inserted at every cursor of the focused view, which then sits
    /// after it. Not sealed, so typing merges into one undo step until a
    /// pause or a command. False and no change outside insert mode, for
    /// empty text, and while the quit question is open. While a system
    /// paste is read the text is held and true returned.
    ///
    /// # Errors
    ///
    /// As `apply`; `InputDropped` when too much input is held.
    pub fn insert_text(&mut self, text: &str, now: Instant) -> Result<bool, EditorError> {
        if let Some(waiting) = &mut self.window.waiting {
            return waiting
                .hold(Held::Text(text.to_owned(), now))
                .map(|()| true);
        }
        let typed = self.type_text(text, now);
        self.settle_popups();
        self.offer_primary();
        typed
    }

    pub(super) fn type_text(&mut self, text: &str, now: Instant) -> Result<bool, EditorError> {
        if let Some(picker) = &mut self.window.picker {
            let typed = printable(Some(text)).is_some();
            if typed {
                picker.insert(text);
                self.switch_typed_prefix();
                self.refresh_live_query();
            }
            return Ok(typed);
        }
        if let Some(prompt) = &mut self.window.prompt {
            let line = matches!(
                prompt.kind(),
                PromptKind::Command
                    | PromptKind::Search(_)
                    | PromptKind::DatabaseFile
                    | PromptKind::EnvFile
                    | PromptKind::Statement(_)
                    | PromptKind::Answer
                    | PromptKind::Secret
                    | PromptKind::FormField(_)
                    | PromptKind::ContainerUser
                    | PromptKind::FormSecret(_)
            );
            let typed = line && printable(Some(text)).is_some();
            if typed {
                let before = prompt.input().to_owned();
                prompt.insert(text);
                self.after_line_edit(Some(&before));
                crate::line::wipe(before);
            }
            return Ok(typed);
        }
        if self.window.mode != Mode::Insert || text.is_empty() {
            return Ok(false);
        }
        self.writable(self.focused_view().document)?;
        let view = self.window.focused;
        let doc = self.focused_document();
        let rope = doc.text().slice(..);
        let pairs = self.pairs_of(doc);
        let mut chars = text.chars();
        let single = chars.next().filter(|_| chars.next().is_none());
        let tx = pairs::transaction(
            rope,
            self.focused_view().selection(),
            |pos| (Edit::insert(pos, text), text.chars().count()),
            |pos| single.and_then(|c| pairs::typed(rope, pos, c, pairs)),
        )?;
        self.apply(view, &tx, now)?;
        let settled = commands::settle(
            self.focused_document().text().slice(..),
            self.focused_view().selection(),
            self.window.mode,
            snap_to_grapheme_next,
        );
        if let Some(selection) = settled {
            self.set_selection(view, selection)?;
        }
        self.popups_typed(text, now);
        Ok(true)
    }
}
