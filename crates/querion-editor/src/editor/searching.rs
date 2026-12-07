use std::time::Instant;

use querion_core::search::Query;
use querion_core::{Range, Rope};

use crate::command::{Context, Invocation};
use crate::document::{DocumentId, WHOLE_FILE_LIMIT};
use crate::error::EditorError;
use crate::jump;
use crate::prompt::{Prompt, PromptKind, SearchKind};
use crate::register::SEARCH_REGISTER;
use crate::request::Request;
use crate::search::{self, Hits};

use super::{Editor, Preview, Wanted};

impl Editor {
    /// Opens a pattern prompt on the focused view, keeping its selection
    /// and top line for `esc`.
    pub(crate) fn open_search(&mut self, kind: SearchKind) {
        self.open_prompt(Prompt::new(PromptKind::Search(kind), kind.label()));
        self.save_place();
    }

    /// Keeps the focused view's selection and top line, for
    /// `end_preview` to put back.
    pub(crate) fn save_place(&mut self) {
        let view = self.focused_view();
        self.window.preview = Some(Preview {
            view: self.window.focused,
            version: self.store[view.document].version,
            mode: self.window.mode,
            selection: view.selection.clone(),
            top: view.top,
        });
    }

    /// Puts the selection and top line the pattern prompt found back, if
    /// the text and the mode did not change since.
    pub(crate) fn end_preview(&mut self) {
        let Some(preview) = self.window.preview.take() else {
            return;
        };
        let current = self
            .store
            .view(preview.view)
            .and_then(|view| self.store.document(view.document))
            .is_some_and(|doc| doc.version == preview.version && self.window.mode == preview.mode);
        if current && let Some(view) = self.store.view_mut(preview.view) {
            view.selection = preview.selection;
            view.top = preview.top;
        }
    }

    /// Shows in the focused view what the pattern typed so far would
    /// select; an invalid pattern leaves the selection as it is. Only
    /// documents with whole-file features.
    pub(super) fn preview_search(&mut self, kind: SearchKind) {
        let (Some(preview), Some(prompt)) = (&self.window.preview, &self.window.prompt) else {
            return;
        };
        let Some(view) = self.store.view(preview.view) else {
            return;
        };
        let doc = &self.store[view.document];
        let stale = doc.version != preview.version || self.window.mode != preview.mode;
        if !doc.whole_file_features() || stale {
            return;
        }
        let input = prompt.input().to_owned();
        let selection = if input.is_empty() {
            preview.selection.clone()
        } else {
            let Ok(query) = self.query(&input) else {
                return;
            };
            let Some(preview) = &self.window.preview else {
                return;
            };
            let doc = &self.store[self.store[preview.view].document];
            let outcome = search::outcome(
                doc.rope.slice(..),
                &preview.selection,
                &query,
                kind,
                self.window.mode,
                1,
                self.search.scan_limit(),
            );
            match outcome {
                Ok(search::Outcome::Selected { selection, .. }) => selection,
                Ok(search::Outcome::NoMatch) | Err(_) => preview.selection.clone(),
            }
        };
        let Some(preview) = &self.window.preview else {
            return;
        };
        let (id, top, back) = (preview.view, preview.top, selection == preview.selection);
        if let Some(view) = self.store.view_mut(id) {
            view.selection = selection;
            if back {
                view.top = top;
            }
        }
        if !back {
            self.scroll_to_cursor(id);
        }
    }

    /// Runs the pattern accepted with `ret` from the selection the prompt
    /// found; an empty line takes the `/` register.
    pub(super) fn accept_search(
        &mut self,
        kind: SearchKind,
        line: &str,
        now: Instant,
    ) -> Result<(), EditorError> {
        self.end_preview();
        let pattern = if line.is_empty() {
            self.search_pattern()
                .ok_or(EditorError::EmptyRegister(SEARCH_REGISTER))?
        } else {
            line.to_owned()
        };
        let query = self.query(&pattern)?;
        self.set_search_pattern(&pattern);
        let result = jump::jumping(&mut Context::new(self, None, Invocation::new(now)), |ctx| {
            search::run(ctx, kind, &query)
        });
        self.after_command(result)
    }

    /// Accepted patterns of this session, oldest first.
    pub fn search_history(&self) -> impl Iterator<Item = &str> {
        self.histories.searches()
    }

    /// The last search pattern, from the `/` register.
    pub(crate) fn search_pattern(&self) -> Option<String> {
        self.registers
            .get(SEARCH_REGISTER)
            .and_then(<[Rope]>::first)
            .map(ToString::to_string)
            .filter(|pattern| !pattern.is_empty())
    }

    /// `pattern` compiled, the last one kept for the next call.
    pub(crate) fn query(&mut self, pattern: &str) -> Result<Query, EditorError> {
        self.search.query(pattern)
    }

    /// Stores the pattern in the `/` register and shows its hits.
    pub(crate) fn set_search_pattern(&mut self, pattern: &str) {
        self.write_register(SEARCH_REGISTER, vec![Rope::from_str(pattern)]);
        self.window.hits_on = true;
    }

    pub(crate) const fn show_hits(&mut self) {
        self.window.hits_on = true;
    }

    /// Hides the hits until the next search.
    pub(crate) fn clear_hits(&mut self) {
        self.window.hits_on = false;
        self.window.hits = None;
        self.window.wanted = None;
    }

    /// The last search's hits in the focused document at its version.
    #[must_use]
    pub fn search_hits(&self) -> Option<&Hits> {
        let doc = self.focused_view().document;
        let version = self.store[doc].version;
        self.window
            .hits
            .as_ref()
            .filter(|hits| self.window.hits_on && hits.document == doc && hits.version == version)
    }

    /// The answer to `Request::FindAll`; dropped unless it answers the
    /// last one asked for and the document is still at its version. True
    /// when taken.
    pub(crate) fn search_result_here(
        &mut self,
        document: DocumentId,
        version: u64,
        generation: u64,
        ranges: Vec<Range>,
        capped: bool,
    ) -> bool {
        let wanted = self
            .window
            .wanted
            .as_ref()
            .is_some_and(|wanted| wanted.generation == generation);
        if !wanted || !self.is_current(document, version) {
            return false;
        }
        let serial = self.search.next_hits_serial();
        self.window.hits = Some(Hits {
            document,
            version,
            ranges: ranges.into(),
            edits: Vec::new(),
            capped,
            provisional: false,
            serial,
        });
        true
    }

    /// The bytes a search, regex selection or replace on this thread
    /// scans at most; `WHOLE_FILE_LIMIT` unless set.
    #[must_use]
    pub const fn scan_limit(&self) -> usize {
        self.search.scan_limit()
    }

    pub const fn set_scan_limit(&mut self, bytes: usize) {
        self.search.set_scan_limit(bytes);
    }

    /// Asks for the hits of the focused document when the shown ones are
    /// not for its text and the last pattern, unless that was asked
    /// already. The shown ones are provisional until the answer.
    pub(super) fn queue_find_all(&mut self) {
        if !self.window.hits_on {
            return;
        }
        let Some(pattern) = self.search_pattern() else {
            return;
        };
        let document = self.focused_view().document;
        let doc = &self.store[document];
        if !doc.whole_file_features() {
            return;
        }
        let version = doc.version;
        let asked = self.window.wanted.as_ref().is_some_and(|wanted| {
            wanted.document == document && wanted.version == version && wanted.pattern == pattern
        });
        if asked {
            return;
        }
        let text = doc.rope.clone();
        let generation = self.search.next_generation();
        self.window.wanted = Some(Wanted {
            document,
            version,
            pattern: pattern.clone(),
            generation,
        });
        if let Some(hits) = &mut self.window.hits {
            hits.provisional = true;
        }
        self.requests.push(Request::FindAll {
            document,
            version,
            generation,
            pattern,
            text,
        });
    }
}

/// The compiled pattern and the counters searches are matched by.
#[derive(Debug)]
pub(crate) struct SearchState {
    /// The pattern compiled last.
    query: Option<Query>,
    /// Raised for each `Request::FindAll` asked.
    generation: u64,
    /// Raised each time the shown hits change.
    hits_serial: u64,
    scan_limit: usize,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            query: None,
            generation: 0,
            hits_serial: 0,
            scan_limit: WHOLE_FILE_LIMIT,
        }
    }
}

impl SearchState {
    /// `pattern` compiled, the last one kept for the next call.
    pub(crate) fn query(&mut self, pattern: &str) -> Result<Query, EditorError> {
        if let Some(query) = self.query.as_ref().filter(|q| q.pattern() == pattern) {
            return Ok(query.clone());
        }
        let query = Query::new(pattern)?;
        self.query = Some(query.clone());
        Ok(query)
    }

    pub(crate) const fn next_generation(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    pub(crate) const fn next_hits_serial(&mut self) -> u64 {
        self.hits_serial += 1;
        self.hits_serial
    }

    pub(crate) const fn scan_limit(&self) -> usize {
        self.scan_limit
    }

    pub(crate) const fn set_scan_limit(&mut self, bytes: usize) {
        self.scan_limit = bytes;
    }
}
