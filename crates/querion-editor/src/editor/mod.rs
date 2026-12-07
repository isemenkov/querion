use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_config::{EXPERIMENTAL_PREFIX, Experiments, KeyCode, Languages};
use querion_core::{Range, Rope, RopeSlice, Selection};

use crate::activity::{Activities, Loading};
use crate::command::{Command, Invocation, Registry};
use crate::commands::{self, Placement};
use crate::cursor;
use crate::document::{Document, DocumentId};
use crate::error::EditorError;
use crate::input::KeyPress;
use crate::keymap::Keymap;
use crate::layout::Layout;
use crate::mode::Mode;
use crate::pairs;
use crate::panels::PanelSettings;
use crate::pickers::PickerState;
use crate::prompt::Prompt;
use crate::register::Registers;
use crate::request::Request;
use crate::rows::{Top, ViewRows};
use crate::session::Restoring;
use crate::typed;
use crate::view::{View, ViewId};
use crate::window::{WindowId, WindowState};

mod blocks;
mod diagnostics;
mod documents;
mod edits;
mod histories;
mod keys;
mod paste;
mod prompts;
mod render_cache;
mod searching;
mod settings;
mod spots;
mod store;
mod syntax;
mod windows;

use diagnostics::DiagnosticsState;
use histories::Histories;
use render_cache::RenderCache;
use searching::SearchState;
use settings::Settings;
use store::Store;

/// Lines kept visible above and below the primary cursor, fewer in views
/// too short for them.
const SCROLL_OFF: usize = 3;

/// The scroll-off of a view `height` lines tall, more than zero.
pub(crate) fn scroll_off(height: usize) -> usize {
    SCROLL_OFF.min(height.saturating_sub(1) / 2)
}

/// The smallest half a split may leave, in text rows and columns.
const MIN_SPLIT_ROWS: usize = 2;
const MIN_SPLIT_COLUMNS: usize = 10;

/// Keys and text held while a system paste is read; more are dropped.
pub const MAX_HELD: usize = 1024;

/// A system paste asked for; input waits for it.
#[derive(Debug)]
pub(crate) struct Waiting {
    pub(crate) seq: u64,
    into: PasteInto,
    held: VecDeque<Held>,
}

/// Where a system paste goes once its text comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PasteInto {
    /// At the focused selection, as the paste command that asked.
    Selection {
        placement: Placement,
        count: Option<NonZeroUsize>,
    },
    /// Into the prompt with this id, if it is still open.
    Prompt(u64),
}

#[derive(Debug)]
pub(crate) enum Held {
    Key(KeyPress, Instant),
    Text(String, Instant),
}

/// The focused view as a pattern prompt found it, restored on `esc`.
#[derive(Debug)]
pub(crate) struct Preview {
    view: ViewId,
    version: u64,
    mode: Mode,
    selection: Selection,
    top: Top,
}

/// How `Editor::apply_recorded` records an edit in the history.
#[derive(Debug, Clone, Copy)]
enum Record {
    /// Merged with the edit before it as `History::apply` decides.
    Grouped,
    /// Composed into the current revision as `History::apply_joined` allows.
    Joined,
    /// A new revision.
    Sealed,
}

/// The find-all asked for last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wanted {
    document: DocumentId,
    version: u64,
    pattern: String,
    pub(crate) generation: u64,
}

/// A jump to a closed document, waiting for `view` to show `path` again.
#[derive(Debug)]
pub(crate) struct PendingJump {
    pub(crate) view: ViewId,
    pub(crate) path: PathBuf,
    pub(crate) selection: Selection,
    /// For a spot known by its line alone: lands at that line's start.
    pub(crate) line: Option<usize>,
}

impl PendingJump {
    /// The selection to land in `text`, the opened document's.
    pub(crate) fn landing(&self, text: RopeSlice<'_>) -> Selection {
        match self.line {
            Some(line) => Selection::point(text.line_to_char(line.min(text.len_lines() - 1))),
            None => self.selection.clone(),
        }
    }
}

impl Waiting {
    fn hold(&mut self, held: Held) -> Result<(), EditorError> {
        if self.held.len() >= MAX_HELD {
            return Err(EditorError::InputDropped);
        }
        self.held.push_back(held);
        Ok(())
    }
}

/// Documents, views on them, the mode and the commands.
///
/// There is always at least one view, and the focused one exists; every
/// view's document exists and its selection fits the text. The layout's
/// leaves are the views.
#[derive(Debug)]
pub struct Editor {
    pub(crate) window: WindowState,
    pub(crate) store: Store,
    pub(crate) registry: Registry,
    pub(crate) keymap: Keymap,
    pub(crate) requests: Vec<Request>,
    pub(crate) next_picker: u64,
    pub(crate) pickers: PickerState,
    /// The directory Querion started in: buffer labels are relative to
    /// it and the file picker and path completion start from it.
    pub(crate) working_dir: PathBuf,
    /// Shown as `~` in paths.
    pub(crate) home: Option<PathBuf>,
    pub(crate) histories: Histories,
    /// The config's ssh hosts, read for the connection form's ssh field.
    pub(crate) ssh_hosts: crate::ssh_hosts::SshHosts,
    pub(crate) search: SearchState,
    pub(crate) registers: Registers,
    next_paste: u64,
    /// The range last offered as the primary selection, with its document
    /// and version.
    offered: Option<(DocumentId, u64, Range)>,
    pub(crate) settings: Settings,
    pub(crate) render: RenderCache,
    /// The motion `repeat_last_motion` runs again, with what it was run
    /// with.
    pub(crate) last_motion: Option<(&'static str, Invocation)>,
    experiments: Experiments,
    pub(crate) diagnostics: DiagnosticsState,
    pub(crate) languages: Languages,
    pub(crate) restoring: Restoring,
    pub(crate) activities: Activities,
    pub(crate) loading: Loading,
    pub(crate) panel_settings: PanelSettings,
    pub(crate) questions: crate::question::Questions,
    pub(crate) asks: crate::format::Asks,
    pub(crate) database: crate::database::DatabaseState,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    /// An editor with one empty scratch document shown in a focused view.
    #[must_use]
    pub fn new() -> Self {
        let document = DocumentId(0);
        let view = ViewId(0);
        Self {
            window: WindowState::new(WindowId(0), view),
            store: Store::new(Document::new(Rope::new(), None), View::new(document)),
            registry: Registry::default(),
            keymap: Keymap::default(),
            requests: Vec::new(),
            next_picker: 1,
            pickers: PickerState::default(),
            working_dir: PathBuf::new(),
            home: None,
            histories: Histories::default(),
            ssh_hosts: crate::ssh_hosts::SshHosts::default(),
            registers: Registers::default(),
            next_paste: 0,
            offered: None,
            settings: Settings::default(),
            render: RenderCache::default(),
            last_motion: None,
            experiments: Experiments::default(),
            diagnostics: DiagnosticsState::default(),
            search: SearchState::default(),
            languages: Languages::builtin(),
            restoring: Restoring::default(),
            activities: Activities::default(),
            loading: Loading::default(),
            panel_settings: PanelSettings::default(),
            questions: crate::question::Questions::default(),
            asks: crate::format::Asks::default(),
            database: crate::database::DatabaseState::default(),
        }
        .with_panels_placed()
    }

    fn with_panels_placed(mut self) -> Self {
        self.place_panels();
        self
    }

    /// `new` with the built-in commands registered.
    #[must_use]
    pub fn with_builtin_commands() -> Self {
        let mut editor = Self::new();
        for command in commands::builtin() {
            let registered = editor.registry.register(command);
            debug_assert!(registered.is_ok(), "{registered:?}");
        }
        editor
    }

    pub fn documents(&self) -> impl Iterator<Item = (DocumentId, &Document)> {
        self.store.documents()
    }

    pub fn views(&self) -> impl Iterator<Item = (ViewId, &View)> {
        self.store.views()
    }

    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn document(&self, id: DocumentId) -> Result<&Document, EditorError> {
        self.store
            .document(id)
            .ok_or(EditorError::UnknownDocument(id))
    }

    /// Whether a result computed for `version` of the document still
    /// matches it; false once the document is closed or its text changed.
    #[must_use]
    pub fn is_current(&self, document: DocumentId, version: u64) -> bool {
        self.store
            .document(document)
            .is_some_and(|doc| doc.version == version)
    }

    /// # Errors
    ///
    /// `UnknownView`.
    pub fn view(&self, id: ViewId) -> Result<&View, EditorError> {
        self.store.view(id).ok_or(EditorError::UnknownView(id))
    }

    #[must_use]
    pub const fn focused(&self) -> ViewId {
        self.window.focused
    }

    /// How the views share the window.
    #[must_use]
    pub const fn layout(&self) -> &Layout {
        &self.window.layout
    }

    #[must_use]
    pub fn focused_view(&self) -> &View {
        &self.store[self.window.focused]
    }

    #[must_use]
    pub fn focused_document(&self) -> &Document {
        &self.store[self.focused_view().document]
    }

    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.window.mode
    }

    #[must_use]
    pub const fn registry(&self) -> &Registry {
        &self.registry
    }

    /// # Errors
    ///
    /// `DuplicateCommand` if the name is taken.
    pub fn register(&mut self, command: Command) -> Result<(), EditorError> {
        self.registry.register(command)
    }

    #[must_use]
    pub const fn languages(&self) -> &Languages {
        &self.languages
    }

    /// The theme in use, which `:theme` names.
    pub fn set_theme_name(&mut self, name: impl Into<String>) {
        self.settings.set_theme_name(name.into());
    }

    #[must_use]
    pub fn theme_name(&self) -> &str {
        self.settings.theme_name()
    }

    /// The themes `:theme` completes.
    pub fn set_theme_names(&mut self, names: Vec<String>) {
        self.settings.set_theme_names(names);
    }

    #[must_use]
    pub fn theme_names(&self) -> &[String] {
        self.settings.theme_names()
    }

    /// The file types and grammars documents are highlighted by; every
    /// open document takes its language again.
    pub fn set_languages(&mut self, languages: Languages) {
        self.languages = languages;
        let ids: Vec<DocumentId> = self.store.document_ids();
        for id in ids {
            self.pick_language(id);
        }
    }

    /// The directory Querion started in; empty until set.
    pub fn set_working_dir(&mut self, working: PathBuf) {
        self.working_dir = working;
    }

    /// The directory Querion started in; empty until set.
    #[must_use]
    pub fn working_dir(&self) -> &Path {
        &self.working_dir
    }

    /// The home directory paths show as `~`.
    pub fn set_home(&mut self, home: Option<PathBuf>) {
        self.home = home.filter(|home| home.is_absolute());
    }

    pub fn request(&mut self, request: Request) {
        self.requests.push(request);
    }

    /// Whether a selection longer than one grapheme becomes the primary
    /// selection after each input.
    pub const fn set_primary_selection(&mut self, on: bool) {
        self.settings.set_primary_selection(on);
    }

    /// Whether typing pairs brackets and quotes in insert mode.
    pub const fn set_auto_pairs(&mut self, on: bool) {
        self.settings.set_auto_pairs(on);
    }

    /// Whether views wrap lines wider than their text area; each view
    /// keeps its cursor's line on screen.
    pub fn set_soft_wrap(&mut self, on: bool) {
        if self.settings.set_soft_wrap(on) {
            self.rewrap();
        }
    }

    #[must_use]
    pub const fn soft_wrap(&self) -> bool {
        self.settings.soft_wrap()
    }

    /// Whether closing the last open document shows the dashboard.
    pub const fn set_dashboard_on_last_close(&mut self, on: bool) {
        self.settings.set_dashboard_on_last_close(on);
    }

    /// The experimental features that are on.
    pub fn set_experiments(&mut self, experiments: Experiments) {
        self.experiments = experiments;
    }

    /// Whether the experiment `name` is on.
    ///
    /// # Panics
    ///
    /// In debug builds, when `name` is not a known experiment.
    #[must_use]
    pub fn experiment(&self, name: &str) -> bool {
        self.experiments.is_on(name)
    }

    /// False for an `exp_` command whose experiment is off or unknown.
    pub(crate) fn command_on(&self, name: &str) -> bool {
        command_on(&self.experiments, name)
    }

    /// The pairs typing in `doc` uses: its language's, none while
    /// pairing is off.
    pub(crate) fn pairs_of(&self, doc: &Document) -> &[(char, char)] {
        let language = doc
            .path()
            .and_then(|path| self.languages.language_for(path));
        pairs::pairs_for(self.settings.auto_pairs(), language)
    }

    /// The queued requests in the order they were made; empties the queue.
    /// Then a parse for every document whose tree is behind its text, a
    /// find-all for the hits of the focused document when they are stale,
    /// and a ranking for the open picker when its newest query or items
    /// are not ranked yet.
    pub fn take_requests(&mut self) -> Vec<Request> {
        self.queue_parses();
        self.sync_diagnostic_blocks();
        self.queue_find_all();
        self.queue_ranking();
        self.queue_grid_more();
        std::mem::take(&mut self.requests)
    }

    pub(crate) const fn next_popup_seq(&mut self) -> u64 {
        self.window.next_popup_seq()
    }
}

/// `tab` on the `:` line: an argument from what completes it, else a
/// command name.
fn complete_prompt(
    prompt: &mut Prompt,
    registry: &Registry,
    experiments: &Experiments,
    theme_names: &[String],
    back: bool,
) {
    if let Some((at, completes)) = argument_completion(prompt.input()) {
        let names = match completes {
            typed::Completes::Themes => theme_names.iter().map(String::as_str),
        };
        prompt.complete_after(at, names, back);
        return;
    }
    let names = typed::typed_commands()
        .iter()
        .map(|command| command.name)
        .filter(|name| command_on(experiments, name))
        .chain(
            registry
                .iter()
                .map(|command| command.name)
                .filter(|name| command_on(experiments, name)),
        );
    prompt.complete(names, back);
}

/// Where the argument of a `:` line starts and what completes it, once
/// the name of a command with completed arguments and a space are typed.
fn argument_completion(input: &str) -> Option<(usize, typed::Completes)> {
    let start = input.len() - input.trim_start().len();
    let (name, rest) = input[start..].split_once(' ')?;
    let completes = typed::find(name)?.completes?;
    let spaces = rest.len() - rest.trim_start_matches(' ').len();
    Some((start + name.len() + 1 + spaces, completes))
}

fn command_on(experiments: &Experiments, name: &str) -> bool {
    !name.starts_with(EXPERIMENTAL_PREFIX)
        || experiments
            .of_command(name)
            .is_some_and(|experiment| experiments.is_on(experiment))
}

/// A view's scroll place and height for `scrolled_top`; `block` keeps
/// the block above the cursor's line with it.
#[derive(Debug, Clone, Copy)]
struct Scroll {
    top: Top,
    height: usize,
    block: bool,
}

/// The top that keeps the primary cursor's row inside `height` rows,
/// with the scroll-off rows around it, moving as little as it can and
/// not past the last row. With `block`, the rows of the block above the
/// cursor's line and the line's rows above it show too when they fit
/// with it and the scroll-off below.
fn scrolled_top(
    text: RopeSlice<'_>,
    selection: &Selection,
    layout: &ViewRows<'_>,
    at: Scroll,
) -> Top {
    let top = layout.clamp(at.top);
    let height = at.height;
    if height == 0 {
        return top;
    }
    let pos = cursor::cursor_position(text, selection.primary());
    let row = layout.row_of_pos(pos);
    let off = scroll_off(height);
    let mut low = layout.backward(row, off);
    if at.block && layout.rows_between(Top::line(row.line), row) + off <= height {
        low = low.min(Top::line(row.line));
    }
    let high = layout.forward(row, off);
    let mut new = top;
    if high > layout.bottom(new, height) {
        new = layout.backward(high, height - 1);
    }
    if low < new {
        new = low;
    }
    new
}

/// Whether `press` is a plain `y`.
pub(crate) fn yes_key(press: &KeyPress) -> bool {
    std::iter::once(press.key)
        .chain(press.fallback)
        .any(|key| key.code == KeyCode::Char('y') && key.mods.is_empty())
}

#[cfg(test)]
mod tests;
