//! Edits a language server makes across files: renames, code actions
//! and its own `workspace/applyEdit`. An edit applies all or nothing:
//! files not open are opened in the background first, every document is
//! checked, then each gets one transaction of its own. Nothing is saved.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_core::change::{keep_breaks, map_kept};
use querion_core::position::{Encoding as PositionEncoding, LineCol, clamped_char};
use querion_core::{ChangeSet, Edit, HistoryError, Range, Selection, Transaction};

use crate::command::{Command, Context, Scope};
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::mouse;
use crate::navigate::Ask;
use crate::picker::{Cell, CellStyle, Item, PickerKind, Target};
use crate::prompt::{Prompt, PromptKind};
use crate::request::{Place, Request};
use crate::server_messages::ServerFailure;
use crate::sync;
use crate::view::ViewId;

pub(crate) const BUILTIN: [Command; 2] = [
    Command {
        name: "rename_symbol",
        doc: "Rename the symbol under the cursor in every file, through the language server.",
        run: rename_symbol,
        scope: Scope::Text,
    },
    Command {
        name: "code_action",
        doc: "Pick from the language server's code actions at the selection.",
        run: code_action,
        scope: Scope::Text,
    },
];

/// One text edit of a server, columns in code units of its encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspEdit {
    pub start: LineCol,
    pub end: LineCol,
    pub text: String,
}

/// The edits of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    pub path: PathBuf,
    pub edits: Vec<LspEdit>,
}

/// An edit across files, checked against the servers' versions already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceEdit {
    /// Given back in `Request::EditDone` once the edit is applied or
    /// refused.
    pub token: Option<u64>,
    pub encoding: PositionEncoding,
    pub files: Vec<FileEdit>,
}

/// What `textDocument/prepareRename` found, in chars of the text the
/// request was made on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prepared {
    Range {
        start: usize,
        end: usize,
        placeholder: Option<String>,
    },
    /// The server leaves the range to the editor: the word under the
    /// cursor.
    Default,
}

/// A code action as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRow {
    pub title: String,
    pub preferred: bool,
    /// Why the action cannot be run now.
    pub disabled: Option<String>,
}

/// A rename on its way: asked to prepare, or prompting for the name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RenameAsk {
    pub(crate) ask: Ask,
    pub(crate) position: LineCol,
    /// The text the prompt opened with.
    pub(crate) old: String,
    /// Whether the name was sent and the edit is awaited.
    pub(crate) sent: bool,
}

/// The code actions asked for last, or listed in the open picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActionList {
    pub(crate) ask: Ask,
    pub(crate) listed: bool,
}

/// An edit waiting for its files to open in the background.
#[derive(Debug, Clone)]
pub(crate) struct PendingEdit {
    edit: WorkspaceEdit,
    /// The document and version the request was made at, for an edit
    /// that answers one.
    origin: Option<(DocumentId, u64)>,
    waiting: BTreeSet<PathBuf>,
    /// Opened for this edit, closed again if it is refused.
    opened: Vec<DocumentId>,
    /// A server's edit for a file rename, which goes ahead once it is
    /// applied or refused.
    for_files: bool,
}

#[allow(clippy::unnecessary_wraps)]
fn rename_symbol(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().ask_rename();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn code_action(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().ask_code_actions();
    Ok(())
}

impl Editor {
    fn ask_rename(&mut self) {
        let (document, encoding, features) = match self.served() {
            Ok(served) => served,
            Err(message) => {
                self.set_message(message);
                return;
            }
        };
        let Some(prepare) = features.rename else {
            self.set_message("the language server has no rename");
            return;
        };
        let ask = self.new_ask(document);
        let position = self.cursor_position(encoding);
        if prepare {
            self.requests.push(Request::PrepareRename {
                document,
                version: ask.version,
                seq: ask.seq,
                position,
            });
            self.asks.rename = Some(RenameAsk {
                ask,
                position,
                old: String::new(),
                sent: false,
            });
        } else {
            let old = self.word_under_cursor();
            self.prompt_rename(ask, position, old);
        }
    }

    fn word_under_cursor(&self) -> String {
        let text = self.focused_document().text().slice(..);
        let pos = crate::cursor::cursor_position(text, self.focused_view().selection().primary());
        mouse::word_at(text, pos)
            .map_or_default(|range| text.slice(range.from()..range.to()).to_string())
    }

    fn prompt_rename(&mut self, ask: Ask, position: LineCol, old: String) {
        self.open_prompt(Prompt::with_input(
            PromptKind::Rename,
            "rename to: ",
            old.clone(),
        ));
        self.asks.rename = Some(RenameAsk {
            ask,
            position,
            old,
            sent: false,
        });
    }

    /// The answer to `Request::PrepareRename`: the rename prompt opens
    /// with the server's placeholder, the text of its range or the word
    /// under the cursor. Dropped as `goto_result` drops answers. True
    /// when taken.
    pub(crate) fn prepare_rename_result_here(
        &mut self,
        seq: u64,
        result: Result<Option<Prepared>, ServerFailure>,
    ) -> bool {
        let Some(rename) = self
            .asks
            .rename
            .take_if(|rename| rename.ask.seq == seq && !rename.sent)
        else {
            return false;
        };
        if !self.still_at(&rename.ask) {
            return false;
        }
        let old = match result {
            Err(failure) => {
                self.show_failure(failure);
                return true;
            }
            Ok(None) => {
                self.set_message("cannot rename here");
                return true;
            }
            Ok(Some(Prepared::Range {
                placeholder: Some(placeholder),
                ..
            })) => placeholder,
            Ok(Some(Prepared::Range { start, end, .. })) => {
                let text = self.focused_document().text().slice(..);
                let end = end.min(text.len_chars());
                text.slice(start.min(end)..end).to_string()
            }
            Ok(Some(Prepared::Default)) => self.word_under_cursor(),
        };
        self.prompt_rename(rename.ask, rename.position, old);
        true
    }

    /// `ret` in the rename prompt: sends the name unless it is empty or
    /// the old one.
    pub(crate) fn accept_rename(&mut self, name: &str) {
        let Some(rename) = self.asks.rename.as_ref().filter(|rename| !rename.sent) else {
            return;
        };
        if name.is_empty() || name == rename.old {
            self.asks.rename = None;
            return;
        }
        let (ask, position) = (rename.ask.clone(), rename.position);
        if !self.is_current(ask.document, ask.version) {
            self.asks.rename = None;
            self.set_message("not renamed: the document changed");
            return;
        }
        if let Some(rename) = &mut self.asks.rename {
            rename.sent = true;
        }
        self.requests.push(Request::Rename {
            document: ask.document,
            version: ask.version,
            seq: ask.seq,
            position,
            new_name: name.to_owned(),
        });
    }

    /// The answer to `Request::Rename`: the edit is applied unless the
    /// document changed since. True when taken.
    pub(crate) fn rename_result_here(
        &mut self,
        seq: u64,
        result: Result<Option<WorkspaceEdit>, ServerFailure>,
    ) -> bool {
        let Some(rename) = self
            .asks
            .rename
            .take_if(|rename| rename.ask.seq == seq && rename.sent)
        else {
            return false;
        };
        match result {
            Err(failure) => self.show_failure(failure),
            Ok(None) => self.set_message("nothing to rename"),
            Ok(Some(edit)) => {
                self.begin_edit(edit, Some((rename.ask.document, rename.ask.version)));
            }
        }
        true
    }

    fn ask_code_actions(&mut self) {
        let (document, encoding, features) = match self.served() {
            Ok(served) => served,
            Err(message) => {
                self.set_message(message);
                return;
            }
        };
        if !features.code_action {
            self.set_message("the language server has no code actions");
            return;
        }
        let ask = self.new_ask(document);
        let text = self.focused_document().text().slice(..);
        let range = ask.range;
        let to = if range.is_empty() {
            range.to()
        } else {
            range.to().min(text.len_chars())
        };
        self.requests.push(Request::CodeActions {
            document,
            version: ask.version,
            seq: ask.seq,
            start: sync::position(text, range.from(), encoding),
            end: sync::position(text, to, encoding),
        });
        self.asks.actions = Some(ActionList { ask, listed: false });
    }

    /// The answer to `Request::CodeActions`: a picker of the actions,
    /// the preferred ones first. Dropped as `goto_result` drops answers.
    /// True when taken.
    pub(crate) fn code_actions_result_here(
        &mut self,
        seq: u64,
        result: Result<Vec<ActionRow>, ServerFailure>,
    ) -> bool {
        let Some(ask) = self
            .asks
            .actions
            .as_ref()
            .filter(|list| list.ask.seq == seq && !list.listed)
            .map(|list| list.ask.clone())
        else {
            return false;
        };
        if !self.still_at(&ask) {
            self.asks.actions = None;
            return false;
        }
        let rows = match result {
            Ok(rows) if rows.is_empty() => {
                self.asks.actions = None;
                self.set_message("no code actions here");
                return true;
            }
            Ok(rows) => rows,
            Err(failure) => {
                self.asks.actions = None;
                self.show_failure(failure);
                return true;
            }
        };
        if let Some(list) = &mut self.asks.actions {
            list.listed = true;
        }
        let mut order: Vec<usize> = (0..rows.len()).collect();
        order.sort_by_key(|&n| !rows[n].preferred);
        let items = order
            .into_iter()
            .map(|index| {
                let row = &rows[index];
                let reason = row
                    .disabled
                    .as_ref()
                    .map_or_default(|reason| format!("disabled: {reason}"));
                Item::new(
                    [
                        Cell::matched(row.title.as_str()),
                        Cell::styled(reason, CellStyle::Dim),
                    ],
                    Target::Action {
                        seq,
                        index,
                        disabled: row.disabled.clone(),
                    },
                )
            })
            .collect();
        self.open_picker(PickerKind::CodeActions, items, false);
        true
    }

    /// A code action row chosen in the picker.
    pub(crate) fn choose_action(&mut self, seq: u64, index: usize, disabled: Option<String>) {
        if let Some(reason) = disabled {
            self.set_message(reason);
            return;
        }
        let Some(list) = self
            .asks
            .actions
            .as_ref()
            .filter(|list| list.ask.seq == seq)
        else {
            return;
        };
        self.requests.push(Request::ChooseAction {
            document: list.ask.document,
            seq,
            index,
        });
    }

    /// The edit of the code action chosen from the list `seq`; refused
    /// when the document changed since the actions were asked for. True
    /// when taken.
    pub fn action_edit(&mut self, seq: u64, result: Result<WorkspaceEdit, ServerFailure>) -> bool {
        let Some(list) = self
            .asks
            .actions
            .as_ref()
            .filter(|list| list.ask.seq == seq)
        else {
            return false;
        };
        let origin = (list.ask.document, list.ask.version);
        match result {
            Ok(edit) => self.begin_edit(edit, Some(origin)),
            Err(failure) => self.show_failure(failure),
        }
        true
    }

    /// An edit the server asked for with `workspace/applyEdit`.
    pub fn apply_edit(&mut self, edit: WorkspaceEdit) {
        self.begin_edit(edit, None);
    }

    /// Opens the files the edit needs in the background, then applies it;
    /// at once when they are open already.
    fn begin_edit(&mut self, edit: WorkspaceEdit, origin: Option<(DocumentId, u64)>) {
        self.begin_any_edit(edit, origin, false);
    }

    /// A server's edit for the renames of a file operation; the operation
    /// goes on once it is applied or refused.
    pub(crate) fn begin_file_edit(&mut self, edit: WorkspaceEdit) {
        if self.asks.edit.is_some() {
            self.file_edit_done(0);
            return;
        }
        self.begin_any_edit(edit, None, true);
    }

    fn begin_any_edit(
        &mut self,
        edit: WorkspaceEdit,
        origin: Option<(DocumentId, u64)>,
        for_files: bool,
    ) {
        if self.asks.edit.is_some() {
            self.refuse(edit.token, "another edit is being applied".to_owned());
            return;
        }
        if let Some((document, version)) = origin
            && !self.is_current(document, version)
        {
            self.refuse(edit.token, "not applied: the document changed".to_owned());
            return;
        }
        let waiting: BTreeSet<PathBuf> = edit
            .files
            .iter()
            .filter(|file| self.document_at(&file.path).is_none())
            .map(|file| file.path.clone())
            .collect();
        for path in &waiting {
            self.requests.push(Request::Open {
                path: path.clone(),
                place: Place::Hidden,
            });
        }
        self.asks.edit = Some(PendingEdit {
            edit,
            origin,
            waiting,
            opened: Vec::new(),
            for_files,
        });
        self.settle_edit(Instant::now());
    }

    /// A document opened for `Place::Hidden`, or found open there.
    pub(crate) fn hidden_opened(&mut self, id: DocumentId, path: &Path, fresh: bool) {
        let Some(pending) = &mut self.asks.edit else {
            if fresh {
                self.remove_document(id);
            }
            return;
        };
        if pending.waiting.remove(path) && fresh {
            pending.opened.push(id);
        }
        self.settle_edit(Instant::now());
    }

    /// A file a waiting edit needs could not be opened: the edit is
    /// refused. True when an edit waited for it.
    pub fn hidden_open_failed(&mut self, path: &Path, reason: &str) -> bool {
        let waited = self
            .asks
            .edit
            .as_ref()
            .is_some_and(|pending| pending.waiting.contains(path));
        if waited && let Some(pending) = self.asks.edit.take() {
            self.drop_edit(
                pending,
                format!("cannot open {}: {reason}", self.relative(path)),
            );
        }
        waited
    }

    fn refuse(&mut self, token: Option<u64>, message: String) {
        if let Some(token) = token {
            self.requests.push(Request::EditDone {
                token,
                result: Err(message.clone()),
            });
        }
        self.set_message(message);
    }

    fn drop_edit(&mut self, pending: PendingEdit, message: String) {
        for id in pending.opened {
            let shown = self.views.values().any(|view| view.document == id);
            if !shown
                && self
                    .documents
                    .get(&id)
                    .is_some_and(|doc| !doc.is_modified())
            {
                self.remove_document(id);
            }
        }
        let for_files = pending.for_files;
        self.refuse(pending.edit.token, message);
        if for_files {
            self.file_edit_done(0);
        }
    }

    /// Applies the waiting edit once every file it needs is open.
    fn settle_edit(&mut self, now: Instant) {
        if self
            .asks
            .edit
            .as_ref()
            .is_none_or(|pending| !pending.waiting.is_empty())
        {
            return;
        }
        let Some(pending) = self.asks.edit.take() else {
            return;
        };
        if let Some((document, version)) = pending.origin
            && !self.is_current(document, version)
        {
            self.drop_edit(pending, "not applied: the document changed".to_owned());
            return;
        }
        let planned = match self.plan_edit(&pending.edit) {
            Ok(planned) => planned,
            Err(message) => {
                self.drop_edit(pending, message);
                return;
            }
        };
        let focused = self.focused_view().document();
        let mut changed = 0;
        let mut unsaved = 0;
        let mut others = false;
        let mut failed = None;
        for (document, changes) in planned {
            if changes.is_identity() {
                continue;
            }
            let was_modified = self.documents[&document].is_modified();
            if let Err(err) = self.apply_to_document(document, &changes, now) {
                failed.get_or_insert(err.to_string());
                continue;
            }
            changed += 1;
            others |= document != focused;
            if !was_modified && self.documents[&document].is_modified() {
                unsaved += 1;
            }
        }
        for id in pending.opened {
            let untouched = self
                .documents
                .get(&id)
                .is_some_and(|doc| !doc.is_modified());
            if untouched && !self.views.values().any(|view| view.document == id) {
                self.remove_document(id);
            }
        }
        if let Some(message) = failed {
            self.set_message(message);
        } else if others {
            let files = if changed == 1 { "file" } else { "files" };
            self.set_message(if unsaved > 0 {
                format!("changed {changed} {files}, {unsaved} unsaved")
            } else {
                format!("changed {changed} {files}")
            });
        }
        if let Some(token) = pending.edit.token {
            self.requests.push(Request::EditDone {
                token,
                result: Ok(()),
            });
        }
        if pending.for_files {
            self.file_edit_done(changed);
        }
    }

    /// Every document's change, or why the edit cannot be applied.
    fn plan_edit(&self, edit: &WorkspaceEdit) -> Result<Vec<(DocumentId, ChangeSet)>, String> {
        let mut planned: Vec<(DocumentId, Vec<Edit>)> = Vec::new();
        for file in &edit.files {
            let name = self.relative(&file.path);
            let Some(document) = self.document_at(&file.path) else {
                return Err(format!("cannot open {name}: not open"));
            };
            let doc = &self.documents[&document];
            if let Some(why) = doc.read_only() {
                return Err(format!("{name} is read-only: {}", why.reason()));
            }
            let text = doc.text().slice(..);
            let mut edits: Vec<Edit> = file
                .edits
                .iter()
                .map(|lsp| {
                    let at = |pos: LineCol| clamped_char(text, pos.line, pos.col, edit.encoding);
                    let from = at(lsp.start);
                    Edit::replace(from, at(lsp.end).max(from), lsp.text.clone())
                })
                .collect();
            if let Some((_, existing)) = planned.iter_mut().find(|(id, _)| *id == document) {
                existing.append(&mut edits);
            } else {
                planned.push((document, edits));
            }
        }
        planned
            .into_iter()
            .map(|(document, mut edits)| {
                edits.sort_by_key(|edit| edit.from);
                let name = self.document_label(document);
                if edits.windows(2).any(|pair| pair[1].from < pair[0].to) {
                    return Err(format!("the server sent overlapping edits for {name}"));
                }
                let len = self.documents[&document].text().len_chars();
                ChangeSet::from_edits(len, edits)
                    .map(|changes| (document, changes))
                    .map_err(|_| format!("the server sent overlapping edits for {name}"))
            })
            .collect()
    }

    /// Applies `changes` to the document as one sealed undo step, from
    /// the focused view when it shows the document, else from a view on
    /// it; every view and spot on it maps through the change.
    ///
    /// # Errors
    ///
    /// `ReadOnly`; `History` when the changes do not fit the text.
    pub(crate) fn apply_to_document(
        &mut self,
        document: DocumentId,
        changes: &ChangeSet,
        now: Instant,
    ) -> Result<(), EditorError> {
        let view: Option<ViewId> = if self.focused_view().document() == document {
            Some(self.window.focused)
        } else {
            self.views
                .iter()
                .find(|(_, view)| view.document == document)
                .map(|(&id, _)| id)
        };
        let before = view.map_or_else(
            || {
                self.documents
                    .get(&document)
                    .and_then(|doc| doc.left.as_ref())
                    .map_or_else(|| Selection::point(0), |(selection, _)| selection.clone())
            },
            |id| self.views[&id].selection.clone(),
        );
        let doc = self.writable(document)?;
        let fix = keep_breaks(&doc.rope, changes, doc.line_ending.as_str())
            .map_err(HistoryError::from)?;
        let changes = if fix.is_identity() {
            changes.clone()
        } else {
            changes.compose(&fix).map_err(HistoryError::from)?
        };
        let mapped = before.map(&changes);
        let after = if fix.is_identity() {
            mapped
        } else {
            mapped.transform(|range| {
                Range::new(map_kept(&fix, range.anchor), map_kept(&fix, range.head))
            })
        };
        let tx = Transaction::new(changes.clone()).with_selection(after.clone());
        doc.history.seal();
        let text_before = doc.before_edit();
        doc.history.apply(&tx, &before, &mut doc.rope, now)?;
        doc.edited(text_before, &changes);
        doc.history.seal();
        self.close_popups();
        if let Some(view) = view {
            self.land(view, document, &changes, after);
            self.settle_view(view);
        } else {
            self.map_spots(document, &changes);
            if let Some(doc) = self.documents.get_mut(&document)
                && !changes.is_identity()
            {
                doc.version += 1;
            }
        }
        Ok(())
    }
}
