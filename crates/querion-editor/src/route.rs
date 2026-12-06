use std::time::Instant;

use querion_core::{ChangeSet, Range};

use crate::dir_entry::DirEntry;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::picker::{PickerId, Ranked};
use crate::register::SelectionTarget;
use crate::request::PasteError;
use crate::window::{WindowId, WindowState};

impl Editor {
    fn window_where(&self, owns: impl Fn(&WindowState) -> bool) -> Option<WindowId> {
        self.all_windows()
            .find(|window| owns(window))
            .map(|window| window.id)
    }

    fn ask_window(&self, seq: u64) -> WindowId {
        self.asks.window_of(seq).unwrap_or(self.window.id)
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

    /// The answer to `Request::ListPathDir`; true when taken.
    pub fn path_dir_result(&mut self, seq: u64, entries: &[DirEntry]) -> bool {
        self.database_dir_listed(seq, entries)
    }

    pub fn format_result(
        &mut self,
        document: DocumentId,
        seq: u64,
        result: Result<ChangeSet, String>,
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

    pub fn picker_items(&mut self, picker: PickerId, labels: Vec<String>, done: bool) -> bool {
        self.in_picker_window(picker, |e| e.picker_items_here(picker, labels, done))
    }

    pub fn picker_error(&mut self, picker: PickerId, message: &str) -> bool {
        self.in_picker_window(picker, |e| e.picker_error_here(picker, message))
    }

    pub fn picker_ranked(&mut self, picker: PickerId, generation: u64, ranked: Ranked) -> bool {
        self.in_picker_window(picker, |e| e.picker_ranked_here(picker, generation, ranked))
    }
}
