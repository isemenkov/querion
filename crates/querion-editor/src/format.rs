//! Formatting a document through its language's formatter, and
//! formatting before a save. A format result lands
//! only on the text it was made for; a save waiting for one goes out
//! unformatted when it fails, comes too late or the text changed.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use querion_config::PATH_PLACEHOLDER;
use querion_core::change::{keep_breaks, map_kept};
use querion_core::{ChangeSet, HistoryError, Range, Selection, Transaction};

use crate::command::{Command, Context, Scope};
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::request::Request;
use crate::view::ViewId;
use crate::window::WindowId;

pub(crate) const BUILTIN: [Command; 1] = [Command {
    name: "format",
    doc: "Format the document with its language's formatter.",
    run: format,
    scope: Scope::Text,
}];

/// The asks whose window is remembered, for their answers.
const ASKS_REMEMBERED: usize = 64;

/// How long a save waits for its formatting.
pub const FORMAT_SAVE_WAIT: Duration = Duration::from_secs(5);

/// Who formats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatSource {
    /// A program given the text on stdin, run in `dir`, writing the
    /// formatted text to stdout; `%{path}` is replaced in `args`.
    External {
        command: String,
        args: Vec<String>,
        dir: PathBuf,
    },
}

/// A save prepared at the command, sent once the formatting lands.
#[derive(Debug, Clone)]
pub(crate) struct HeldSave {
    to: Option<PathBuf>,
    force: bool,
    request: Request,
    deadline: Instant,
}

/// The format asked for a document last.
#[derive(Debug, Clone)]
pub(crate) struct FormatAsk {
    seq: u64,
    version: u64,
    held: Option<HeldSave>,
}

/// The format and symbols requests waiting for answers, and the window
/// each came from.
#[derive(Debug, Default)]
pub(crate) struct Asks {
    seq: u64,
    /// The window each recent ask came from.
    from: BTreeMap<u64, WindowId>,
    formats: BTreeMap<DocumentId, FormatAsk>,
    /// A quit asked for while saves wait for formatting; true when
    /// forced.
    quit: Option<bool>,
}

impl Asks {
    /// Emptied for another project; the sequence goes on.
    pub(crate) fn leave(&mut self) {
        *self = Self {
            seq: self.seq,
            ..Self::default()
        };
    }

    pub(crate) fn next_seq(&mut self, window: WindowId) -> u64 {
        self.seq += 1;
        self.from.insert(self.seq, window);
        if self.from.len() > ASKS_REMEMBERED {
            self.from.pop_first();
        }
        self.seq
    }

    pub(crate) fn window_of(&self, seq: u64) -> Option<WindowId> {
        self.from.get(&seq).copied()
    }
}

#[allow(clippy::unnecessary_wraps)]
fn format(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().format_focused();
    Ok(())
}

impl Editor {
    /// Formats the focused document.
    pub(crate) fn format_focused(&mut self) {
        let document = self.focused_view().document();
        if let Err(message) = self.start_format(document, None) {
            self.set_message(message);
        }
    }

    /// Whether saving formats first: `auto-format` of the document's
    /// language, else the global one.
    pub fn set_auto_format(&mut self, on: bool) {
        self.auto_format = on;
    }

    fn formats_on_save(&self, document: DocumentId) -> bool {
        let Some(doc) = self.documents.get(&document) else {
            return false;
        };
        doc.path()
            .and_then(|path| self.languages.language_for(path))
            .and_then(|language| language.auto_format)
            .unwrap_or(self.auto_format)
    }

    /// The document's language's formatter; the message to show without
    /// one.
    fn format_source(&self, document: DocumentId) -> Result<FormatSource, String> {
        let doc = &self.documents[&document];
        let formatter = doc
            .path()
            .and_then(|path| self.languages.language_for(path))
            .and_then(|language| language.formatter.clone())
            .ok_or_else(|| "no formatter for this file".to_owned())?;
        let needs_path = formatter
            .args
            .iter()
            .any(|arg| arg.contains(PATH_PLACEHOLDER));
        let path = doc.path().map(|path| path.display().to_string());
        if needs_path && path.is_none() {
            return Err("the formatter needs a file path".to_owned());
        }
        let args = formatter
            .args
            .iter()
            .map(|arg| arg.replace(PATH_PLACEHOLDER, path.as_deref().unwrap_or_default()))
            .collect();
        let dir = doc
            .path()
            .and_then(|path| path.parent())
            .map_or_else(|| self.working_dir.clone(), PathBuf::from);
        Ok(FormatSource::External {
            command: formatter.command,
            args,
            dir,
        })
    }

    /// Asks for the document formatted, with `held` sent once it lands.
    /// A newer format of the document replaces the one waiting.
    fn start_format(&mut self, document: DocumentId, held: Option<HeldSave>) -> Result<(), String> {
        let source = self.format_source(document)?;
        let seq = self.asks.next_seq(self.window.id);
        let doc = &self.documents[&document];
        let version = doc.version();
        self.requests.push(Request::Format {
            document,
            version,
            seq,
            text: doc.text().clone(),
            source,
        });
        self.asks
            .formats
            .insert(document, FormatAsk { seq, version, held });
        Ok(())
    }

    /// Saves the document, to `to` as a new path or to its file,
    /// formatting it first when its language formats on save.
    ///
    /// # Errors
    ///
    /// As `save_request`.
    pub(crate) fn save_document(
        &mut self,
        document: DocumentId,
        to: Option<PathBuf>,
        force: bool,
        now: Instant,
    ) -> Result<(), EditorError> {
        let request = self.save_request(document, to.clone(), force)?;
        if !self.formats_on_save(document) {
            self.request(request);
            return Ok(());
        }
        let held = HeldSave {
            to,
            force,
            request,
            deadline: now + FORMAT_SAVE_WAIT,
        };
        if let Err(held) = self
            .start_format(document, Some(held.clone()))
            .map_err(|_| held)
        {
            self.request(held.request);
        }
        Ok(())
    }

    /// The answer to `Request::Format`: `changes` from the text at the
    /// request's version, applied as one undo step while the document is
    /// still there; then a save waiting for it goes out. True when taken.
    pub(crate) fn format_result_here(
        &mut self,
        document: DocumentId,
        seq: u64,
        result: Result<ChangeSet, String>,
        now: Instant,
    ) -> bool {
        if self
            .asks
            .formats
            .get(&document)
            .is_none_or(|ask| ask.seq != seq)
        {
            return false;
        }
        let Some(ask) = self.asks.formats.remove(&document) else {
            return false;
        };
        let current = self.is_current(document, ask.version);
        let outcome = match result {
            Ok(changes) if current => {
                if changes.is_identity() {
                    Ok(())
                } else {
                    self.apply_to_document(document, &changes, now)
                        .map_err(|err| err.to_string())
                }
            }
            Ok(_) => Err("not formatted: the document changed".to_owned()),
            Err(failure) => Err(failure),
        };
        if let Err(failure) = &outcome {
            self.set_message(failure.clone());
        }
        if let Some(held) = ask.held {
            let fresh = outcome
                .is_ok()
                .then(|| {
                    self.save_request(document, held.to.clone(), held.force)
                        .ok()
                })
                .flatten();
            self.request(fresh.unwrap_or(held.request));
        }
        self.release_quit();
        true
    }

    /// Sends the saves whose formatting did not come in time, unformatted.
    pub(crate) fn release_held_saves(&mut self, now: Instant) {
        let late: Vec<DocumentId> = self
            .asks
            .formats
            .iter()
            .filter(|(_, ask)| ask.held.as_ref().is_some_and(|held| held.deadline <= now))
            .map(|(&id, _)| id)
            .collect();
        for document in late {
            if let Some(held) = self.asks.formats.remove(&document).and_then(|ask| ask.held) {
                self.set_message("not formatted: the formatter did not answer in time");
                self.request(held.request);
            }
        }
        self.release_quit();
    }

    /// When the next waiting save gives up on its formatting.
    pub(crate) fn held_deadline(&self) -> Option<Instant> {
        self.asks
            .formats
            .values()
            .filter_map(|ask| ask.held.as_ref().map(|held| held.deadline))
            .min()
    }

    fn holds_saves(&self) -> bool {
        self.asks.formats.values().any(|ask| ask.held.is_some())
    }

    /// Quits once the saves waiting for formatting went out.
    pub(crate) fn quit_after_saves(&mut self, force: bool) {
        if self.holds_saves() {
            self.asks.quit = Some(force || self.asks.quit.unwrap_or(false));
        } else {
            self.request(Request::Quit { force });
        }
    }

    fn release_quit(&mut self) {
        if !self.holds_saves()
            && let Some(force) = self.asks.quit.take()
        {
            self.request(Request::Quit { force });
        }
    }

    /// Saves every modified document with a file, as `write` does each;
    /// the others are named in the message.
    pub(crate) fn write_all(&mut self, force: bool, now: Instant) {
        let mut skipped = Vec::new();
        for document in self.modified_documents() {
            let doc = &self.documents[&document];
            if doc.path().is_none() || doc.read_only().is_some() {
                skipped.push(self.document_label(document));
                continue;
            }
            if self.save_document(document, None, force, now).is_err() {
                skipped.push(self.document_label(document));
            }
        }
        match skipped.len() {
            0 => {}
            1 => self.set_message(format!("1 document not saved: {}", skipped[0])),
            n => self.set_message(format!("{n} documents not saved: {}", skipped.join(" "))),
        }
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
