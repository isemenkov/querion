use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_core::{ChangeSet, Range};
use querion_git::{Details, ObjectId, Repo};
use querion_syntax::SyntaxSymbol;

use crate::completion::CompletionItem;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::explorer::DirEntry;
use crate::git_log::{LogBatch, RefsFor, RefsState};
use crate::grep::GrepAnswer;
use crate::navigate::Location;
use crate::picker::{PickerId, PreviewFile, Ranked};
use crate::popup::Doc;
use crate::register::SelectionTarget;
use crate::request::PasteError;
use crate::server_messages::ServerFailure;
use crate::signature::SignatureHelp;
use crate::symbols::{SymbolNode, WorkspaceSymbolRow};
use crate::window::{WindowId, WindowState};
use crate::workspace_edit::{ActionRow, Prepared, WorkspaceEdit};

impl Editor {
    fn window_where(&self, owns: impl Fn(&WindowState) -> bool) -> Option<WindowId> {
        self.all_windows()
            .find(|window| owns(window))
            .map(|window| window.id)
    }

    fn popup_window(&self, seq: u64) -> Option<WindowId> {
        self.window_where(|window| window.popups.asked(seq))
    }

    fn ask_window(&self, seq: u64) -> WindowId {
        self.asks.window_of(seq).unwrap_or(self.window.id)
    }

    fn log_window(&self, load: u64) -> Option<WindowId> {
        self.window_where(|window| {
            window
                .git_log
                .as_ref()
                .is_some_and(|log| log.load() == load)
        })
    }

    fn in_picker_window(&mut self, picker: PickerId, f: impl FnOnce(&mut Self) -> bool) -> bool {
        self.window_of_picker(picker)
            .and_then(|id| self.in_window(id, f))
            .unwrap_or(false)
    }

    fn in_ask_window(&mut self, seq: u64, f: impl FnOnce(&mut Self) -> bool) -> bool {
        let id = self.ask_window(seq);
        self.in_window(id, f).unwrap_or(false)
    }

    pub fn hover_result(&mut self, document: DocumentId, seq: u64, contents: Option<Doc>) -> bool {
        self.popup_window(seq)
            .and_then(|id| self.in_window(id, |e| e.hover_result_here(document, seq, contents)))
            .unwrap_or(false)
    }

    pub fn completion_result(
        &mut self,
        document: DocumentId,
        seq: u64,
        incomplete: bool,
        items: Vec<CompletionItem>,
        now: Instant,
    ) -> bool {
        self.popup_window(seq)
            .and_then(|id| {
                self.in_window(id, |e| {
                    e.completion_result_here(document, seq, incomplete, items, now)
                })
            })
            .unwrap_or(false)
    }

    /// The server failed `Request::Hover`; true when it was the latest.
    pub fn hover_failed(&mut self, document: DocumentId, seq: u64, failure: ServerFailure) -> bool {
        self.popup_window(seq)
            .and_then(|id| self.in_window(id, |e| e.hover_failed_here(document, seq, failure)))
            .unwrap_or(false)
    }

    /// The server failed `Request::Completion`: the menu goes on without
    /// its items. True when it was the latest.
    pub fn completion_failed(
        &mut self,
        document: DocumentId,
        seq: u64,
        failure: ServerFailure,
        now: Instant,
    ) -> bool {
        self.popup_window(seq)
            .and_then(|id| {
                self.in_window(id, |e| {
                    e.completion_failed_here(document, seq, failure, now)
                })
            })
            .unwrap_or(false)
    }

    /// The server failed `Request::SignatureHelp`; true when it was the
    /// latest.
    pub fn signature_failed(
        &mut self,
        document: DocumentId,
        seq: u64,
        failure: ServerFailure,
    ) -> bool {
        self.popup_window(seq)
            .and_then(|id| self.in_window(id, |e| e.signature_failed_here(document, seq, failure)))
            .unwrap_or(false)
    }

    /// The answer to `Request::ListPathDir`; true when taken.
    pub fn path_dir_result(&mut self, seq: u64, entries: Vec<DirEntry>, now: Instant) -> bool {
        if self.database_dir_listed(seq, &entries) {
            return true;
        }
        self.popup_window(seq)
            .and_then(|id| self.in_window(id, |e| e.path_dir_result_here(seq, entries, now)))
            .unwrap_or(false)
    }

    pub fn resolve_result(
        &mut self,
        document: DocumentId,
        seq: u64,
        detail: Option<String>,
        documentation: Option<Doc>,
    ) -> bool {
        self.popup_window(seq)
            .and_then(|id| {
                self.in_window(id, |e| {
                    e.resolve_result_here(document, seq, detail, documentation)
                })
            })
            .unwrap_or(false)
    }

    pub fn signature_result(
        &mut self,
        document: DocumentId,
        seq: u64,
        help: Option<SignatureHelp>,
    ) -> bool {
        self.popup_window(seq)
            .and_then(|id| self.in_window(id, |e| e.signature_result_here(document, seq, help)))
            .unwrap_or(false)
    }

    /// The answer to `Request::DocumentSymbols` `seq`, for a document's
    /// breadcrumbs or the outline that asked; true when taken.
    pub fn document_symbols_result(
        &mut self,
        seq: u64,
        result: Result<Vec<SymbolNode>, ServerFailure>,
    ) -> bool {
        if let Some(document) = self.breadcrumbs_asker(seq) {
            return self.breadcrumbs_server_result(document, seq, result);
        }
        self.in_ask_window(seq, |e| e.document_symbols_result_here(seq, result))
    }

    /// The answer to `Request::SyntaxSymbols` `seq`, as
    /// `document_symbols_result`.
    pub fn syntax_symbols_result(&mut self, seq: u64, symbols: Vec<SyntaxSymbol>) -> bool {
        if let Some(document) = self.breadcrumbs_asker(seq) {
            return self.breadcrumbs_syntax_result(document, seq, symbols);
        }
        self.in_ask_window(seq, |e| e.syntax_symbols_result_here(seq, symbols))
    }

    pub fn workspace_symbols_result(
        &mut self,
        seq: u64,
        result: Result<Vec<WorkspaceSymbolRow>, ServerFailure>,
    ) -> bool {
        self.in_ask_window(seq, |e| e.workspace_symbols_result_here(seq, result))
    }

    pub fn goto_result(
        &mut self,
        seq: u64,
        result: Result<Vec<Location>, ServerFailure>,
        now: Instant,
    ) -> bool {
        self.in_ask_window(seq, |e| e.goto_result_here(seq, result, now))
    }

    pub fn prepare_rename_result(
        &mut self,
        seq: u64,
        result: Result<Option<Prepared>, ServerFailure>,
    ) -> bool {
        self.in_ask_window(seq, |e| e.prepare_rename_result_here(seq, result))
    }

    pub fn rename_result(
        &mut self,
        seq: u64,
        result: Result<Option<WorkspaceEdit>, ServerFailure>,
    ) -> bool {
        self.in_ask_window(seq, |e| e.rename_result_here(seq, result))
    }

    pub fn code_actions_result(
        &mut self,
        seq: u64,
        result: Result<Vec<ActionRow>, ServerFailure>,
    ) -> bool {
        self.in_ask_window(seq, |e| e.code_actions_result_here(seq, result))
    }

    pub fn format_result(
        &mut self,
        document: DocumentId,
        seq: u64,
        result: Result<ChangeSet, ServerFailure>,
        now: Instant,
    ) -> bool {
        self.in_ask_window(seq, |e| e.format_result_here(document, seq, result, now))
    }

    /// # Errors
    ///
    /// As `paste_result_here`.
    pub fn paste_result(
        &mut self,
        seq: u64,
        target: SelectionTarget,
        result: Result<String, PasteError>,
        now: Instant,
    ) -> Result<(), EditorError> {
        let id = self
            .window_where(|window| window.waiting.as_ref().is_some_and(|w| w.seq == seq))
            .unwrap_or(self.window.id);
        self.in_window(id, |e| e.paste_result_here(seq, target, result, now))
            .unwrap_or(Ok(()))
    }

    /// # Errors
    ///
    /// As `paste_timeout_here`.
    pub fn paste_timeout(&mut self, seq: u64) -> Result<(), EditorError> {
        let id = self
            .window_where(|window| window.waiting.as_ref().is_some_and(|w| w.seq == seq))
            .unwrap_or(self.window.id);
        self.in_window(id, |e| e.paste_timeout_here(seq))
            .unwrap_or(Ok(()))
    }

    pub fn search_result(
        &mut self,
        document: DocumentId,
        version: u64,
        generation: u64,
        ranges: Vec<Range>,
        capped: bool,
    ) -> bool {
        self.window_where(|window| {
            window
                .wanted
                .as_ref()
                .is_some_and(|wanted| wanted.generation == generation)
        })
        .and_then(|id| {
            self.in_window(id, |e| {
                e.search_result_here(document, version, generation, ranges, capped)
            })
        })
        .unwrap_or(false)
    }

    pub fn git_log_batch(&mut self, load: u64, batch: LogBatch) -> bool {
        self.log_window(load)
            .and_then(|id| self.in_window(id, |e| e.git_log_batch_here(load, batch)))
            .unwrap_or(false)
    }

    pub fn git_log_failed(&mut self, load: u64, message: &str) -> bool {
        self.log_window(load)
            .and_then(|id| self.in_window(id, |e| e.git_log_failed_here(load, message)))
            .unwrap_or(false)
    }

    pub fn git_log_refs(
        &mut self,
        load: u64,
        purpose: RefsFor,
        result: Result<RefsState, String>,
    ) -> bool {
        self.log_window(load)
            .and_then(|id| self.in_window(id, |e| e.git_log_refs_here(load, purpose, result)))
            .unwrap_or(false)
    }

    pub fn git_log_details(
        &mut self,
        load: u64,
        id: &ObjectId,
        result: Result<Details, String>,
    ) -> bool {
        self.log_window(load)
            .and_then(|window| self.in_window(window, |e| e.git_log_details_here(load, id, result)))
            .unwrap_or(false)
    }

    pub fn picker_items(&mut self, picker: PickerId, labels: Vec<String>, done: bool) -> bool {
        self.in_picker_window(picker, |e| e.picker_items_here(picker, labels, done))
    }

    pub fn picker_error(&mut self, picker: PickerId, message: &str) -> bool {
        self.in_picker_window(picker, |e| e.picker_error_here(picker, message))
    }

    pub fn picker_ranked(&mut self, picker: PickerId, generation: u64, ranked: Ranked) -> bool {
        self.in_picker_window(picker, |e| e.picker_ranked_here(picker, generation, ranked))
    }

    pub fn preview_result(
        &mut self,
        picker: PickerId,
        generation: u64,
        path: PathBuf,
        file: PreviewFile,
    ) -> bool {
        self.in_picker_window(picker, |e| {
            e.preview_result_here(picker, generation, path, file)
        })
    }

    pub fn preview_colors(
        &mut self,
        picker: PickerId,
        generation: u64,
        path: &Path,
        syntax: Option<crate::Syntax>,
    ) -> bool {
        self.in_picker_window(picker, |e| {
            e.preview_colors_here(picker, generation, path, syntax)
        })
    }

    pub fn grep_result(&mut self, picker: PickerId, search: u64, answer: GrepAnswer) -> bool {
        self.in_picker_window(picker, |e| e.grep_result_here(picker, search, answer))
    }

    pub fn explorer_listed(
        &mut self,
        explorer: PickerId,
        generation: u64,
        entries: Vec<DirEntry>,
        done: bool,
    ) -> bool {
        self.in_picker_window(explorer, |e| {
            e.explorer_listed_here(explorer, generation, entries, done)
        })
    }

    pub fn explorer_list_failed(
        &mut self,
        explorer: PickerId,
        generation: u64,
        message: &str,
    ) -> bool {
        self.in_picker_window(explorer, |e| {
            e.explorer_list_failed_here(explorer, generation, message)
        })
    }

    pub fn explorer_git_status(
        &mut self,
        explorer: PickerId,
        generation: u64,
        status: Option<(Repo, querion_git::Status)>,
    ) -> bool {
        self.in_picker_window(explorer, |e| {
            e.explorer_git_status_here(explorer, generation, status)
        })
    }
}
