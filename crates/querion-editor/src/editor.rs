use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::num::NonZeroUsize;
use std::ops;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use querion_config::{EXPERIMENTAL_PREFIX, Experiments, Key, KeyCode, Languages, Modifiers};
use querion_core::change::{keep_breaks, map_kept};
use querion_core::grapheme::{
    next_grapheme_boundary, snap_to_grapheme_next, snap_to_grapheme_prev,
};
use querion_core::position::Encoding as PositionEncoding;
use querion_core::search::Query;
use querion_core::{
    ChangeSet, Edit, HistoryError, Range, Revision, Rope, RopeSlice, Selection, Transaction,
};
use querion_syntax::{Grammar, HIGHLIGHT_LINE_LIMIT, LanguageNames, Span, Syntax, Tree};

use crate::activity::{Activities, Loading};
use crate::command::{Command, Context, Invocation, Registry, Scope};
use crate::commands::{self, Placement};
use crate::cursor;
use crate::diagnostic::{self, Diagnostic};
use crate::document::{
    Document, DocumentId, Encoding, FileText, ReadOnly, WHOLE_FILE_LIMIT, detect_line_ending,
};
use crate::error::EditorError;
use crate::indent::IndentUnit;
use crate::inlays::{Inlay, InlaySource};
use crate::inline_diagnostics::InlineDiagnostics;
use crate::input::{
    Action, KeyPress, Named, Pending, has_command_modifier, printable, register_named,
};
use crate::jump::{self, Marks, Spot, Where};
use crate::keymap::{KeyLayer, Keymap};
use crate::label::Labels;
use crate::layout::{Axis, Direction, Layout};
use crate::locations::Locations;
use crate::mode::Mode;
use crate::navigate::Asks;
use crate::pairs;
use crate::panels::PanelSettings;
use crate::pickers::PickerState;
use crate::projects::RunProjects;
use crate::prompt::{self, Prompt, PromptKind, SearchKind, TagAction};
use crate::register::{CLIPBOARD, ClipText, PRIMARY, Registers, SEARCH_REGISTER, SelectionTarget};
use crate::request::{PasteError, Place, Request};
use crate::rows::{Block, BlockSource, ROW_UNITS, Top, ViewRows, Wrap};
use crate::search::{self, Hits};
use crate::server_messages::{ServerMessages, ServerStatus};
use crate::session::Restoring;
use crate::surround;
use crate::sync::Synced;
use crate::typed;
use crate::view::{FollowX, View, ViewId};
use crate::window::{WindowId, WindowState};
use crate::wrap::Measure;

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

/// The highlights a view was given last, for the frames that draw the
/// same lines of the same text and tree again.
#[derive(Debug)]
struct Highlighted {
    document: DocumentId,
    version: u64,
    /// The id, not a copy: the last copy of a replaced tree is freed
    /// where the parse answer is taken.
    tree: Option<u64>,
    lines: ops::Range<usize>,
    spans: Arc<[Span]>,
}

/// The inlays a view was given last, for the frames that draw the same
/// lines of the same text and inlays again.
#[derive(Debug)]
struct Inlaid {
    document: DocumentId,
    version: u64,
    generation: u64,
    lines: ops::Range<usize>,
    inlays: Arc<[Inlay]>,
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
#[allow(clippy::struct_excessive_bools)]
pub struct Editor {
    pub(crate) window: WindowState,
    /// The other windows, each with its own views of the shared documents.
    pub(crate) parked: BTreeMap<WindowId, WindowState>,
    pub(crate) next_window: u32,
    /// The window input went to last.
    pub(crate) typing: WindowId,
    /// The last popup request asked, counted over every window.
    popup_seq: u64,
    pub(crate) explorer_taken: Option<crate::explorer::Taken>,
    pub(crate) documents: BTreeMap<DocumentId, Document>,
    pub(crate) views: BTreeMap<ViewId, View>,
    /// Raised each time a view gets focus.
    focus_count: u64,
    pub(crate) registry: Registry,
    pub(crate) keymap: Keymap,
    pub(crate) requests: Vec<Request>,
    pub(crate) next_picker: u64,
    pub(crate) pickers: PickerState,
    pub(crate) file_ops: crate::file_ops::FileOps,
    /// The working directory buffer labels are relative to.
    pub(crate) working_dir: PathBuf,
    /// The directory the file picker lists.
    pub(crate) project_root: PathBuf,
    /// Shown as `~` in project labels.
    pub(crate) home: Option<PathBuf>,
    pub(crate) projects: RunProjects,
    /// Local projects whose directory was gone when the list was read.
    pub(crate) hidden_projects: BTreeSet<crate::projects::ProjectAt>,
    /// Given to the document shown next, so the buffer picker lists the
    /// most recently shown first.
    next_shown: u64,
    pub(crate) history: VecDeque<String>,
    pub(crate) search_history: VecDeque<String>,
    /// The host and connection of a remote Querion.
    pub(crate) remote: Option<crate::remote::Remote>,
    /// The config's ssh hosts, read for the open `ssh_connect` prompt.
    pub(crate) ssh_hosts: crate::remote::SshHosts,
    /// Palette labels of the commands run from it, newest first.
    pub(crate) recent_commands: VecDeque<String>,
    /// The pattern compiled last.
    query: Option<Query>,
    generation: u64,
    hits_serial: u64,
    /// Raised each time a view's blocks change.
    blocks_generation: u64,
    scan_limit: usize,
    pub(crate) registers: Registers,
    next_paste: u64,
    primary_selection: bool,
    /// The range last offered as the primary selection, with its document
    /// and version.
    offered: Option<(DocumentId, u64, Range)>,
    auto_pairs: bool,
    /// Whether views wrap lines wider than their text area.
    soft_wrap: bool,
    /// Whether document views tint their blocks.
    pub(crate) code_blocks: bool,
    /// Cells between tab stops.
    pub(crate) tab_width: usize,
    pub(crate) blocked: RefCell<HashMap<ViewId, crate::code_block::Blocked>>,
    /// How the binary's fonts measure text, raised in generation on
    /// every new one.
    pub(crate) measure: Option<(Measure, u64)>,
    pub(crate) dashboard_on_last_close: bool,
    /// The characters label jumps use, in order of preference.
    pub(crate) jump_labels: Vec<char>,
    /// The pair the last label jump was given, for `g w ret`.
    pub(crate) last_label_pair: Option<(char, char)>,
    /// Whether `/` and `?` label the visible matches while typed.
    pub(crate) search_labels: bool,
    /// The motion `repeat_last_motion` runs again, with what it was run
    /// with.
    pub(crate) last_motion: Option<(&'static str, Invocation)>,
    experiments: Experiments,
    pub(crate) inline_diagnostics: InlineDiagnostics,
    /// Whether diagnostics show inside the text this run.
    pub(crate) inline_shown: bool,
    /// Whether `color-preview` is on.
    pub(crate) color_preview: bool,
    /// Whether swatches show this run.
    pub(crate) colors_shown: bool,
    /// The sequence number of the last `Request::DocumentColors`.
    pub(crate) colors_serial: u64,
    /// Whether shown documents keep their symbols for the breadcrumbs.
    pub(crate) breadcrumbs: bool,
    /// The theme in use, and every theme `:theme` can switch to.
    theme_name: String,
    theme_names: Vec<String>,
    pub(crate) languages: Languages,
    /// What `languages` calls the languages injected into a document.
    language_names: LanguageNames,
    pub(crate) marks: Marks,
    pub(crate) restoring: Restoring,
    pub(crate) activities: Activities,
    pub(crate) server_messages: ServerMessages,
    /// Every language server, for the list of messages.
    pub(crate) servers: Vec<ServerStatus>,
    pub(crate) loading: Loading,
    pub(crate) asks: Asks,
    /// Whether saving formats first in a language that does not say.
    pub(crate) auto_format: bool,
    highlighted: RefCell<HashMap<ViewId, Highlighted>>,
    inlaid: RefCell<HashMap<ViewId, Inlaid>>,
    next_document: u32,
    pub(crate) next_view: u32,
    pub(crate) panel_settings: PanelSettings,
    /// Raised whenever a document's diagnostics or the open documents
    /// change, for the Problems panel.
    pub(crate) diagnostics_serial: u64,
    /// Each document's Problems group, with the diagnostics stamp and the
    /// path it was built for.
    pub(crate) problem_cache:
        BTreeMap<DocumentId, (u64, Option<PathBuf>, Arc<crate::panel::Group>)>,
    pub(crate) locations: Locations,
    /// Loads of the git log asked for so far.
    pub(crate) log_loads: u64,
    pub(crate) git_status: crate::git_status::StatusState,
    pub(crate) commit_files: crate::git_commit_files::CommitFilesState,
    pub(crate) git_commit: crate::git_commit::CommitState,
    pub(crate) git_reword: crate::git_reword::RewordState,
    pub(crate) git_sync: crate::git_sync::SyncState,
    pub(crate) database: crate::database::DatabaseState,
    pub(crate) git_branch: crate::git_branch::BranchState,
    pub(crate) git_conflict: crate::git_conflict::ConflictState,
    pub(crate) project_head: crate::dashboard::ProjectHead,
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
        let first = View {
            focused_at: 1,
            ..View::new(document)
        };
        Self {
            window: WindowState::new(WindowId(0), view),
            parked: BTreeMap::new(),
            next_window: 1,
            typing: WindowId(0),
            popup_seq: 0,
            explorer_taken: None,
            documents: BTreeMap::from([(document, Document::new(Rope::new(), None))]),
            views: BTreeMap::from([(view, first)]),
            focus_count: 1,
            registry: Registry::default(),
            keymap: Keymap::default(),
            requests: Vec::new(),
            next_picker: 1,
            pickers: PickerState::default(),
            file_ops: crate::file_ops::FileOps::default(),
            working_dir: PathBuf::new(),
            project_root: PathBuf::new(),
            home: None,
            projects: RunProjects::default(),
            hidden_projects: BTreeSet::new(),
            next_shown: 1,
            history: VecDeque::new(),
            search_history: VecDeque::new(),
            remote: None,
            ssh_hosts: crate::remote::SshHosts::default(),
            recent_commands: VecDeque::new(),
            query: None,
            generation: 0,
            hits_serial: 0,
            blocks_generation: 0,
            scan_limit: WHOLE_FILE_LIMIT,
            registers: Registers::default(),
            next_paste: 0,
            primary_selection: true,
            offered: None,
            auto_pairs: true,
            soft_wrap: false,
            code_blocks: true,
            tab_width: 4,
            blocked: RefCell::new(HashMap::new()),
            measure: None,
            dashboard_on_last_close: true,
            last_motion: None,
            jump_labels: querion_config::JUMP_LABELS_DEFAULT.chars().collect(),
            last_label_pair: None,
            search_labels: false,
            experiments: Experiments::default(),
            inline_diagnostics: InlineDiagnostics::default(),
            inline_shown: true,
            color_preview: true,
            colors_shown: true,
            colors_serial: 0,
            breadcrumbs: false,
            theme_name: String::new(),
            theme_names: Vec::new(),
            languages: Languages::builtin(),
            language_names: language_names(&Languages::builtin()),
            marks: Marks::default(),
            restoring: Restoring::default(),
            activities: Activities::default(),
            server_messages: ServerMessages::default(),
            servers: Vec::new(),
            loading: Loading::default(),
            asks: Asks::default(),
            auto_format: false,
            highlighted: RefCell::new(HashMap::new()),
            inlaid: RefCell::new(HashMap::new()),
            next_document: 1,
            next_view: 1,
            panel_settings: PanelSettings::default(),
            diagnostics_serial: 0,
            problem_cache: BTreeMap::new(),
            locations: Locations::default(),
            git_status: crate::git_status::StatusState::default(),
            commit_files: crate::git_commit_files::CommitFilesState::default(),
            git_commit: crate::git_commit::CommitState::default(),
            git_reword: crate::git_reword::RewordState::default(),
            git_sync: crate::git_sync::SyncState::default(),
            database: crate::database::DatabaseState::default(),
            git_branch: crate::git_branch::BranchState::default(),
            git_conflict: crate::git_conflict::ConflictState::default(),
            project_head: crate::dashboard::ProjectHead::default(),
            log_loads: 0,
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
        self.documents.iter().map(|(&id, doc)| (id, doc))
    }

    pub fn views(&self) -> impl Iterator<Item = (ViewId, &View)> {
        self.views.iter().map(|(&id, view)| (id, view))
    }

    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn document(&self, id: DocumentId) -> Result<&Document, EditorError> {
        self.documents
            .get(&id)
            .ok_or(EditorError::UnknownDocument(id))
    }

    /// Whether a result computed for `version` of the document still
    /// matches it; false once the document is closed or its text changed.
    #[must_use]
    pub fn is_current(&self, document: DocumentId, version: u64) -> bool {
        self.documents
            .get(&document)
            .is_some_and(|doc| doc.version == version)
    }

    /// # Errors
    ///
    /// `UnknownView`.
    pub fn view(&self, id: ViewId) -> Result<&View, EditorError> {
        self.views.get(&id).ok_or(EditorError::UnknownView(id))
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
        &self.views[&self.window.focused]
    }

    #[must_use]
    pub fn focused_document(&self) -> &Document {
        &self.documents[&self.focused_view().document]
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

    pub fn open_document(&mut self, rope: Rope, path: Option<PathBuf>) -> DocumentId {
        let id = DocumentId(self.next_document);
        self.next_document += 1;
        self.documents.insert(id, Document::new(rope, path));
        if let Some(path) = self.documents.get(&id).and_then(|doc| doc.path.clone()) {
            self.commit_message_opened(id, &path);
            self.reword_message_opened(id, &path);
        }
        self.pick_language(id);
        self.reopen_spots(id);
        self.ask_git(id);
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
        let previewed = place == Place::Focused
            && self
                .window
                .preview_path
                .take_if(|wanted| *wanted == path)
                .is_some();
        let id = DocumentId(self.next_document);
        self.next_document += 1;
        self.commit_message_opened(id, &path);
        self.reword_message_opened(id, &path);
        let console = self.console_opening(&path);
        self.documents
            .insert(id, Document::from_file(file, Some(path)));
        self.pick_language(id);
        self.reopen_spots(id);
        self.ask_git(id);
        if place == Place::Hidden {
            if let Some(path) = self.documents.get(&id).and_then(|doc| doc.path.clone()) {
                self.hidden_opened(id, &path, true);
            }
            return id;
        }
        if place == Place::Restored {
            self.fill_restored(id);
            return id;
        }
        self.window.previewing = previewed;
        let shown = self.show_at(id, place, landing.is_none());
        self.window.previewing = false;
        if let Err(err) = shown {
            self.set_message(err.to_string());
        }
        if let Some(path) = self.documents.get(&id).and_then(|doc| doc.path.clone()) {
            self.show_status_changes(&path, place);
        }
        if previewed {
            self.replace_preview(id);
        }
        if let Some(landing) = landing {
            let selection = landing.landing(self.documents[&id].rope.slice(..));
            self.land_spot(self.window.focused, &selection);
        }
        if console {
            self.console_opened(id);
        }
        id
    }

    /// Makes `id` the preview document; the one before it closes unless
    /// it is modified or another view shows it.
    fn replace_preview(&mut self, id: DocumentId) {
        let Some(old) = self.window.preview_document.replace(id) else {
            return;
        };
        let shown = self.views.values().any(|view| view.document == old);
        if old != id && !shown {
            self.close_buffer_of(old, false).ok();
        }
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

    fn show_at(&mut self, id: DocumentId, place: Place, push: bool) -> Result<(), EditorError> {
        match place {
            Place::Focused => {
                if self.focused_view().document != id {
                    self.show(id, push);
                }
            }
            Place::Split { from, axis } => {
                let from = if self.views.contains_key(&from) {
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
            Place::Hidden => {
                if let Some(path) = self.documents.get(&id).and_then(|doc| doc.path.clone()) {
                    self.hidden_opened(id, &path, false);
                }
            }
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
        self.documents
            .iter()
            .find(|(_, doc)| doc.path() == Some(path))
            .map(|(&id, _)| id)
    }

    /// Gives the document a new path, after it was saved there.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn set_path(&mut self, document: DocumentId, path: PathBuf) -> Result<(), EditorError> {
        let moved = self.document_mut(document)?.path.replace(path.clone()) != Some(path);
        self.pick_language(document);
        self.reopen_spots(document);
        if moved {
            self.ask_git(document);
        }
        Ok(())
    }

    #[must_use]
    pub const fn languages(&self) -> &Languages {
        &self.languages
    }

    /// The grammars injected languages resolve to: by the languages'
    /// names, then their file types, a later language winning.
    #[must_use]
    pub const fn language_names(&self) -> &LanguageNames {
        &self.language_names
    }

    /// The theme in use, which `:theme` names.
    pub fn set_theme_name(&mut self, name: impl Into<String>) {
        self.theme_name = name.into();
    }

    #[must_use]
    pub fn theme_name(&self) -> &str {
        &self.theme_name
    }

    /// The themes `:theme` completes.
    pub fn set_theme_names(&mut self, names: Vec<String>) {
        self.theme_names = names;
    }

    #[must_use]
    pub fn theme_names(&self) -> &[String] {
        &self.theme_names
    }

    /// The file types and grammars documents are highlighted by; every
    /// open document takes its language again.
    pub fn set_languages(&mut self, languages: Languages) {
        self.language_names = language_names(&languages);
        self.languages = languages;
        let ids: Vec<DocumentId> = self.documents.keys().copied().collect();
        for id in ids {
            self.pick_language(id);
        }
    }

    /// The grammar and the language server of the document's language.
    /// A server is asked for when the language or path changes, after
    /// the old one is told the document closed.
    pub(crate) fn pick_language(&mut self, id: DocumentId) {
        let Some(doc) = self.documents.get(&id) else {
            return;
        };
        let commit = doc
            .path()
            .filter(|path| self.is_commit_path(path) || self.is_reword_path(path))
            .and_then(|_| {
                self.languages
                    .iter()
                    .find(|language| language.name == crate::git_commit::COMMIT_LANGUAGE)
            });
        let named = doc
            .path()
            .or_else(|| doc.commit_file.as_ref().map(|commit| commit.path.as_path()));
        let language = commit
            .or_else(|| named.and_then(|path| self.languages.language_for(path)))
            .filter(|_| doc.read_only != Some(ReadOnly::Hex))
            .cloned();
        let grammar = language
            .as_ref()
            .and_then(|language| Grammar::from_name(&language.grammar));
        let name = language.as_ref().map(|language| language.name.clone());
        let server = language
            .filter(|language| !language.language_servers.is_empty())
            .filter(|_| doc.whole_file_features())
            .zip(doc.path().map(Path::to_path_buf));
        let wanted = server
            .as_ref()
            .map(|(language, path)| (language.name.clone(), path.clone()));
        let changed = doc.server != wanted;
        if changed {
            self.detach(id);
        }
        let Some(doc) = self.documents.get_mut(&id) else {
            return;
        };
        doc.set_grammar(grammar);
        doc.language = name;
        if changed && let Some((language, path)) = server {
            doc.server = wanted;
            self.requests.push(Request::LanguageServer {
                document: id,
                path,
                language: Box::new(language),
            });
        }
    }

    /// Tells the document's server it closed; its diagnostics go.
    fn detach(&mut self, id: DocumentId) {
        let Some(doc) = self.documents.get_mut(&id) else {
            return;
        };
        if doc.server.take().is_some() {
            doc.synced = None;
            doc.server_states.clear();
            doc.diagnostics.clear();
            self.requests.push(Request::DidClose { document: id });
            self.diagnostics_serial += 1;
            doc.diagnostics_stamp = self.diagnostics_serial;
        }
    }

    /// Drops what was drawn or offered for views and documents.
    pub(crate) fn forget_view_caches(&mut self) {
        self.highlighted.get_mut().clear();
        self.inlaid.get_mut().clear();
        self.blocked.get_mut().clear();
        self.offered = None;
    }

    /// Removes the document, telling its server first. Spots on it keep
    /// its path, or go with a document without one.
    pub(crate) fn remove_document(&mut self, id: DocumentId) {
        self.detach(id);
        self.forget_git(id);
        self.git_log_closed(id);
        self.database_result_closed(id);
        self.forget_folds(id);
        let Some(doc) = self.documents.remove(&id) else {
            return;
        };
        self.close_spots(id, doc.path(), doc.rope.slice(..));
        for view in self.views.values_mut() {
            view.changes_shown.remove(&id);
        }
        for window in self.all_windows_mut() {
            window.preview_document.take_if(|preview| *preview == id);
        }
        self.diagnostics_serial += 1;
    }

    /// Turns the spots on the document into spots on `path` at their
    /// line and column in `text`; without a path they go.
    fn close_spots(&mut self, id: DocumentId, path: Option<&Path>, text: RopeSlice<'_>) {
        for view in self.views.values_mut() {
            view.jumps.retain_map(|spot| spot.close(id, path, text));
        }
        self.marks.retain_map(|spot| spot.close(id, path, text));
        let before = self.locations.places.len();
        let mut touched = false;
        self.locations.places = std::mem::take(&mut self.locations.places)
            .into_iter()
            .filter_map(|mut place| {
                touched |= place.spot.at == Where::Open(id);
                place.spot = place.spot.close(id, path, text)?;
                Some(place)
            })
            .collect();
        if touched || self.locations.places.len() != before {
            self.locations.current = None;
            self.locations.touched();
        }
    }

    /// Asks to read the focused document's file again as its hex dump,
    /// or as text when it shows the dump. Refused with a message for a
    /// document without a file or with unsaved changes.
    pub(crate) fn hex_toggle(&mut self) {
        let document = self.focused_view().document;
        let doc = self.focused_document();
        let Some(path) = doc.path().map(Path::to_path_buf) else {
            self.set_message("no file name");
            return;
        };
        if doc.is_modified() {
            self.set_message("save or undo the changes first");
            return;
        }
        let request = Request::Reread {
            document,
            version: doc.version,
            path,
            hex: doc.read_only != Some(ReadOnly::Hex),
        };
        self.requests.push(request);
    }

    /// Replaces the document with `file` read again from its path, as if
    /// it were closed and opened: a new history, unmodified, its language
    /// and git state asked for again. Each view keeps its top line,
    /// clamped, and gets a cursor at its start. False and no change when
    /// the document is no longer at `version` or is modified.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn replace_file(
        &mut self,
        document: DocumentId,
        version: u64,
        file: FileText,
    ) -> Result<bool, EditorError> {
        let doc = self.document(document)?;
        if doc.version != version || doc.is_modified() {
            return Ok(false);
        }
        self.detach(document);
        self.forget_git(document);
        self.forget_folds(document);
        let doc = self.document_mut(document)?;
        let mut fresh = Document::from_file(file, doc.path.clone());
        fresh.version = doc.version + 1;
        fresh.shown = doc.shown;
        let old = std::mem::replace(doc, fresh);
        self.close_spots(document, old.path(), old.rope.slice(..));
        drop(old);
        self.pick_language(document);
        self.reopen_spots(document);
        self.ask_git(document);
        let text = self.document(document)?.rope.clone();
        let last = text.len_lines() - 1;
        for view in self.views.values_mut() {
            if view.document == document {
                let line = view.top.line.min(last);
                view.top = Top::line(line);
                view.selection = Selection::point(text.line_to_char(line));
                view.sticky = None;
                view.sticky_x = None;
                view.expansions = None;
            }
        }
        let ids: Vec<ViewId> = self
            .views
            .iter()
            .filter(|(_, view)| view.document == document)
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            self.settle_view(id);
        }
        self.clear_hits();
        Ok(true)
    }

    /// Points the spots on the document's path at it again.
    fn reopen_spots(&mut self, id: DocumentId) {
        let Self {
            documents,
            views,
            marks,
            locations,
            ..
        } = self;
        let Some(doc) = documents.get(&id) else {
            return;
        };
        let Some(path) = doc.path() else {
            return;
        };
        let text = doc.rope.slice(..);
        let spots = views
            .values_mut()
            .flat_map(|view| view.jumps.spots_mut())
            .chain(marks.spots_mut())
            .chain(locations.spots_mut());
        for spot in spots {
            spot.reopen(path, id, text);
        }
        locations.touched();
        self.diagnostics_serial += 1;
    }

    /// Moves the spots on the document through `changes` to its text.
    pub(crate) fn map_spots(&mut self, document: DocumentId, changes: &ChangeSet) {
        if changes.is_identity() {
            return;
        }
        if let Some((selection, _)) = self
            .documents
            .get_mut(&document)
            .and_then(|doc| doc.left.as_mut())
        {
            *selection = selection.map(changes);
        }
        let spots = self
            .views
            .values_mut()
            .flat_map(|view| view.jumps.spots_mut())
            .chain(self.marks.spots_mut());
        for spot in spots {
            spot.map(document, changes);
        }
        let mut touched = false;
        for spot in self.locations.spots_mut() {
            touched |= spot.at == Where::Open(document);
            spot.map(document, changes);
        }
        if touched {
            self.locations.touched();
        }
    }

    /// The focused view's document and selection.
    pub(crate) fn focused_spot(&self) -> Spot {
        let view = self.focused_view();
        Spot {
            at: Where::Open(view.document),
            selection: view.selection.clone(),
        }
    }

    /// Adds the view's present spot to its jump list.
    pub(crate) fn push_jump(&mut self, view: ViewId) {
        let Some(v) = self.views.get(&view) else {
            return;
        };
        let spot = Spot {
            at: Where::Open(v.document),
            selection: v.selection.clone(),
        };
        self.push_spot(view, spot);
    }

    pub(crate) fn push_spot(&mut self, view: ViewId, spot: Spot) {
        let Self {
            views, documents, ..
        } = self;
        if let Some(v) = views.get_mut(&view) {
            v.jumps.push(spot, |a, b| same_place(documents, a, b));
        }
    }

    /// The spot `count` back in the view's jump list, which moves there.
    pub(crate) fn jump_back(&mut self, view: ViewId, count: usize) -> Option<Spot> {
        let Self {
            views, documents, ..
        } = self;
        let v = views.get_mut(&view)?;
        let present = Spot {
            at: Where::Open(v.document),
            selection: v.selection.clone(),
        };
        v.jumps
            .back(present, count, |a, b| same_place(documents, a, b))
    }

    /// The spot `count` forward in the view's jump list, which moves there.
    pub(crate) fn jump_ahead(&mut self, view: ViewId, count: usize) -> Option<Spot> {
        let Self {
            views, documents, ..
        } = self;
        let v = views.get_mut(&view)?;
        let present = Spot {
            at: Where::Open(v.document),
            selection: v.selection.clone(),
        };
        v.jumps
            .forward(&present, count, |a, b| same_place(documents, a, b))
    }

    /// `show` without a jump, unless the focused view shows it already.
    pub(crate) fn show_restored(&mut self, id: DocumentId) {
        if self.focused_view().document != id {
            self.show(id, false);
        }
    }

    /// Shows the spot in the focused view without adding to its jump
    /// list. A spot in a closed document opens it; the selection lands
    /// once it is shown in this view.
    ///
    /// # Errors
    ///
    /// As `open_path`; opening the file may still fail in the binary,
    /// which leaves the view as it is.
    pub(crate) fn go_to_spot(&mut self, spot: Spot) -> Result<(), EditorError> {
        let id = match &spot.at {
            Where::Open(id) if self.documents.contains_key(id) => *id,
            Where::Open(_) => return Ok(()),
            Where::Closed { path, line, .. } => {
                if let Some(id) = self.document_at(path) {
                    id
                } else {
                    let line = (spot.selection == Selection::point(0)).then_some(*line);
                    let path = path.clone();
                    if !self.restoring.contains(&path) {
                        self.open_path(path.clone(), Place::Focused)?;
                    }
                    self.window.pending_jump = Some(PendingJump {
                        view: self.window.focused,
                        path,
                        selection: spot.selection,
                        line,
                    });
                    return Ok(());
                }
            }
        };
        if self.focused_view().document != id {
            self.show(id, false);
        }
        self.land_spot(self.window.focused, &spot.selection);
        Ok(())
    }

    /// Gives the view `selection` fitted to its text and the mode.
    pub(crate) fn land_spot(&mut self, view: ViewId, selection: &Selection) {
        let Some(v) = self.views.get(&view) else {
            return;
        };
        let Some(doc) = self.documents.get(&v.document) else {
            return;
        };
        let fitted = jump::fit(doc.rope.slice(..), selection, self.window.mode);
        if let Some(v) = self.views.get_mut(&view) {
            v.selection = fitted;
        }
        self.scroll_to_cursor(view);
    }

    /// Keeps the document in step with its server from now on: every edit
    /// becomes `TextChange`s with columns in `encoding`, sent as
    /// `Request::DidChange`. The caller sends the text as it is now.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn sync(
        &mut self,
        document: DocumentId,
        encoding: PositionEncoding,
    ) -> Result<(), EditorError> {
        self.document_mut(document)?.synced = Some(Synced {
            encoding,
            pending: Vec::new(),
        });
        Ok(())
    }

    /// Stops `sync`; changes not taken yet are dropped. Nothing for a
    /// closed document.
    pub fn unsync(&mut self, document: DocumentId) {
        if let Some(doc) = self.documents.get_mut(&document) {
            doc.synced = None;
            doc.features = None;
            doc.symbols.ask_again();
        }
    }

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
        let stamp = self.diagnostics_serial + 1;
        let doc = self.document_mut(document)?;
        diagnostic::settle(&mut items, doc.rope.len_chars());
        doc.diagnostics = items;
        doc.diagnostics_stamp = stamp;
        self.diagnostics_serial = stamp;
        self.sync_diagnostic_blocks();
        Ok(())
    }

    /// Replaces the diagnostics one of the document's servers gave, as
    /// `set_diagnostics` does, keeping the other servers' ones.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn set_server_diagnostics(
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
        let doc = self.documents.get(&view.document)?;
        let pos = cursor::cursor_position(doc.rope.slice(..), view.selection.primary());
        let end = doc.diagnostics.partition_point(|item| item.start <= pos);
        doc.diagnostics[..end]
            .iter()
            .filter(|item| item.covers(pos))
            .min_by_key(|item| item.severity)
    }

    /// A `DidChange` with the document's pending changes, if any.
    pub(crate) fn flush_changes(&mut self, document: DocumentId) {
        let Some(doc) = self.documents.get_mut(&document) else {
            return;
        };
        let Some(synced) = &mut doc.synced else {
            return;
        };
        if synced.pending.is_empty() {
            return;
        }
        self.requests.push(Request::DidChange {
            document,
            version: doc.version,
            changes: std::mem::take(&mut synced.pending),
            text: doc.rope.clone(),
        });
    }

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
        let Some(doc) = self.documents.get_mut(&document) else {
            return Err(tree);
        };
        let Some(syntax) = doc.syntax.as_mut() else {
            return Err(tree);
        };
        let before = syntax.tree().map(Tree::id);
        let replaced = syntax.set_tree(tree);
        doc.block_edges.get_mut().reparsed(
            syntax,
            &doc.rope,
            self.tab_width,
            doc.version,
            before,
            changed.as_deref(),
        );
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
        let Some((document, doc)) = self.views.get(&view).and_then(|view| {
            self.documents
                .get(&view.document)
                .map(|doc| (view.document, doc))
        }) else {
            return Arc::new([]);
        };
        let Some(syntax) = &doc.syntax else {
            return Arc::new([]);
        };
        let mut highlighted = self.highlighted.borrow_mut();
        if let Some(last) = highlighted.get(&view)
            && last.document == document
            && last.version == doc.version
            && last.tree == syntax.tree().map(Tree::id)
            && last.lines == lines
        {
            return Arc::clone(&last.spans);
        }
        let mut line_spans = doc.line_spans.borrow_mut();
        let spans: Arc<[Span]> = if syntax.tree().is_some() {
            line_spans.fill(syntax, &doc.rope, lines.clone());
            line_spans.collect(&doc.rope, lines.clone()).into()
        } else {
            Arc::new([])
        };
        highlighted.retain(|id, _| self.views.contains_key(id));
        highlighted.insert(
            view,
            Highlighted {
                document,
                version: doc.version,
                tree: syntax.tree().map(Tree::id),
                lines,
                spans: Arc::clone(&spans),
            },
        );
        let kept: Vec<ops::Range<usize>> = highlighted
            .values()
            .filter(|last| last.document == document)
            .map(|last| {
                let screen = last.lines.len();
                last.lines.start.saturating_sub(screen)..last.lines.end.saturating_add(screen)
            })
            .collect();
        line_spans.keep(&kept);
        spans
    }

    /// Asks for a parse of every document whose tree is behind its text,
    /// unless asked at this version already.
    fn queue_parses(&mut self) {
        for (&document, doc) in &mut self.documents {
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

    /// Modified documents, the focused one first, the rest in id order.
    #[must_use]
    pub fn modified_documents(&self) -> Vec<DocumentId> {
        let focused = self.focused_view().document;
        let mut modified: Vec<DocumentId> = self
            .documents
            .iter()
            .filter(|(_, doc)| doc.is_modified())
            .map(|(&id, _)| id)
            .collect();
        modified.sort_by_key(|&id| id != focused);
        modified
    }

    /// Shows the document in the focused view where it was left (see
    /// `landing`); with `push` the place left joins the view's jump list
    /// first. The document shown before stays open unless it has no path,
    /// is unmodified and no other view shows it.
    fn show(&mut self, id: DocumentId, push: bool) {
        if !self.window.previewing && self.window.preview_document == Some(id) {
            self.window.preview_document = None;
        }
        self.seal_focused();
        self.restoring.forget(self.window.focused);
        if let Some(doc) = self.documents.get_mut(&id) {
            doc.shown = self.next_shown;
            self.next_shown += 1;
        }
        let focused = self.window.focused;
        let left = self.focused_spot();
        let landing = self.landing(focused, id);
        if push && (left.at != Where::Open(id) || left.selection != landing.0) {
            self.push_spot(focused, left);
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
        let shown = self.views.values().any(|view| view.document == previous);
        if !shown
            && self.documents.get(&previous).is_some_and(|doc| {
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
    fn landing(&self, view: ViewId, id: DocumentId) -> (Selection, Top) {
        if let Some(v) = self.views.get(&view)
            && v.document == id
        {
            return (v.selection.clone(), v.top);
        }
        self.documents
            .get(&id)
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
    fn put(&mut self, view: ViewId, id: DocumentId, (selection, top): (Selection, Top)) {
        let Some(v) = self.views.get_mut(&view) else {
            return;
        };
        let next = View {
            height: v.height,
            width: v.width,
            focused_at: v.focused_at,
            jumps: std::mem::take(&mut v.jumps),
            changes_shown: std::mem::take(&mut v.changes_shown),
            selection,
            top,
            ..View::new(id)
        };
        let replaced = std::mem::replace(v, next);
        if replaced.document != id
            && let Some(doc) = self.documents.get_mut(&replaced.document)
        {
            doc.left = Some((replaced.selection, replaced.top.line));
        }
    }

    /// The marks on `document` whose primary cursor is on a line of
    /// `lines`, one per line in line order, `a`–`z` before `A`–`Z`.
    #[must_use]
    pub fn marks_on(&self, document: DocumentId, lines: ops::Range<usize>) -> Vec<(usize, char)> {
        let Some(doc) = self.documents.get(&document) else {
            return Vec::new();
        };
        let text = doc.rope.slice(..);
        let mut out: Vec<(usize, char)> = self
            .marks
            .iter()
            .filter(|(_, spot)| spot.at == Where::Open(document))
            .map(|(name, spot)| {
                let pos = cursor::cursor_position(text, spot.selection.primary());
                (text.char_to_line(pos.min(text.len_chars())), name)
            })
            .filter(|(line, _)| lines.contains(line))
            .collect();
        out.sort_by_key(|&(line, _)| line);
        out.dedup_by_key(|&mut (line, _)| line);
        out
    }

    /// The documents the tab bar lists, in open order: every open one
    /// but a document without a path, unmodified and in no view, which
    /// holds nothing to switch to.
    #[must_use]
    pub fn tabs(&self) -> Vec<DocumentId> {
        self.documents
            .iter()
            .filter(|&(id, doc)| {
                doc.path().is_some()
                    || doc.is_generated()
                    || doc.is_modified()
                    || self.views.values().any(|view| view.document == *id)
            })
            .map(|(&id, _)| id)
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
        if self.dashboard_on_last_close {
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
        if !force && self.documents.get(&id).is_some_and(Document::is_modified) {
            return Err(EditorError::Unsaved);
        }
        let next = self
            .tabs()
            .into_iter()
            .filter(|&tab| tab != id)
            .max_by_key(|tab| (self.documents[tab].shown, std::cmp::Reverse(*tab)));
        let to_scratch = next.is_none();
        let next = next.unwrap_or_else(|| self.open_document(Rope::new(), None));
        self.seal_focused();
        let on: Vec<ViewId> = self
            .views
            .iter()
            .filter(|(_, view)| view.document == id)
            .map(|(&view, _)| view)
            .collect();
        for view in on {
            self.restoring.forget(view);
            for window in self.all_windows_mut() {
                window.pending_jump.take_if(|pending| pending.view == view);
            }
            let landing = self.landing(view, next);
            self.put(view, next, landing);
            if let Some(doc) = self.documents.get_mut(&next) {
                doc.shown = self.next_shown;
                self.next_shown += 1;
            }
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
        if self.documents[&document].server.is_some() {
            self.flush_changes(document);
            self.requests.push(Request::DidSave { document });
        }
        if let Some(path) = self.documents[&document].path().map(Path::to_path_buf) {
            self.refresh_explorer_for(&path);
            self.refresh_explorer_git_for(&path);
        }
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
        let hex_changed =
            (doc.read_only == Some(ReadOnly::Hex)) != (file.read_only == Some(ReadOnly::Hex));
        doc.read_only = file.read_only;
        doc.line_ending = detect_line_ending(doc.rope.slice(..));
        doc.indent_unit = IndentUnit::detect(doc.rope.slice(..));
        self.map_spots(document, changes);
        if hex_changed {
            self.pick_language(document);
            self.ask_git(document);
        }
        self.map_views(document, changes);
        Ok(true)
    }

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
            .views
            .values()
            .find(|view| view.document == document)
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
            doc.symbols.ask_again();
        }
        Ok(())
    }

    /// Maps the selections of the views on the document through
    /// `changes`, applied by `apply_sealed`, and settles them.
    pub(crate) fn map_views(&mut self, document: DocumentId, changes: &ChangeSet) {
        let Some(last) = self
            .documents
            .get(&document)
            .map(|doc| doc.rope.len_lines() - 1)
        else {
            return;
        };
        let ids: Vec<ViewId> = self
            .views
            .iter()
            .filter(|(_, view)| view.document == document)
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            if let Some(view) = self.views.get_mut(&id) {
                view.selection = view.selection.map(changes);
                view.top = view.top.min_line(last);
                view.expansions = None;
            }
            self.settle_view(id);
        }
        self.scroll_to_cursor(self.window.focused);
    }

    /// The status message, shown until the next key.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.window.message.as_deref()
    }

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.window.message = Some(message.into());
        self.window.message_of_server = false;
    }

    pub(crate) fn clear_message(&mut self) {
        self.window.message = None;
    }

    /// The line being read in the minibuffer, if any.
    #[must_use]
    pub const fn prompt(&self) -> Option<&Prompt> {
        self.window.prompt.as_ref()
    }

    /// Replaces any open prompt or picker; clears the message and the
    /// pending keys.
    pub(crate) fn open_prompt(&mut self, prompt: Prompt) {
        self.displace_question();
        self.end_preview();
        self.window.picker = None;
        self.close_explorer_for_overlay();
        self.window.prompt = Some(prompt);
        self.window.message = None;
        self.window.pending.clear();
    }

    /// A pattern prompt closed this way puts the selection back.
    pub fn close_prompt(&mut self) {
        self.window.prompt = None;
        self.end_preview();
        self.open_offer();
    }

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
            version: self.documents[&view.document].version,
            mode: self.window.mode,
            selection: view.selection.clone(),
            top: view.top,
        });
    }

    /// Puts the selection and top line the pattern prompt found back, if
    /// the text and the mode did not change since.
    pub(crate) fn end_preview(&mut self) {
        self.drop_search_labels();
        let Some(preview) = self.window.preview.take() else {
            return;
        };
        let current = self
            .views
            .get(&preview.view)
            .and_then(|view| self.documents.get(&view.document))
            .is_some_and(|doc| doc.version == preview.version && self.window.mode == preview.mode);
        if current && let Some(view) = self.views.get_mut(&preview.view) {
            view.selection = preview.selection;
            view.top = preview.top;
        }
    }

    /// Shows in the focused view what the pattern typed so far would
    /// select, and for `/` and `?` labels the other visible matches when
    /// `search-labels` is on; an invalid pattern leaves the selection as
    /// it is and shows no labels. Only documents with whole-file features.
    fn preview_search(&mut self, kind: SearchKind) {
        self.drop_search_labels();
        let (Some(preview), Some(prompt)) = (&self.window.preview, &self.window.prompt) else {
            return;
        };
        let Some(view) = self.views.get(&preview.view) else {
            return;
        };
        let doc = &self.documents[&view.document];
        let stale = doc.version != preview.version || self.window.mode != preview.mode;
        if !doc.whole_file_features() || stale {
            return;
        }
        let input = prompt.input().to_owned();
        let mut labeled = None;
        let selection = if input.is_empty() {
            preview.selection.clone()
        } else {
            let Ok(query) = self.query(&input) else {
                return;
            };
            if kind.picks_one() {
                labeled = Some(query.clone());
            }
            let Some(preview) = &self.window.preview else {
                return;
            };
            let doc = &self.documents[&self.views[&preview.view].document];
            let outcome = search::outcome(
                doc.rope.slice(..),
                &preview.selection,
                &query,
                kind,
                self.window.mode,
                1,
                self.scan_limit,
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
        if let Some(view) = self.views.get_mut(&id) {
            view.selection = selection;
            if back {
                view.top = top;
            }
        }
        if !back {
            self.scroll_to_cursor(id);
        }
        if let Some(query) = labeled
            && let Some(preview) = &self.window.preview
        {
            let from = preview.selection.primary();
            let picked = (!back)
                .then(|| self.views.get(&id).map(|view| view.selection.primary()))
                .flatten();
            self.label_search(id, &query, from, picked);
        }
    }

    /// Accepts the pattern prompt's `line` as `ret` does, but selecting
    /// `target`, a labeled match: the only range, or in select mode one
    /// more, the primary.
    fn accept_search_label(
        &mut self,
        line: &str,
        target: Range,
        now: Instant,
    ) -> Result<(), EditorError> {
        self.window.prompt = None;
        prompt::remember(&mut self.search_history, line);
        self.end_preview();
        self.set_search_pattern(line);
        let result = jump::jumping(&mut Context::new(self, None, Invocation::new(now)), |ctx| {
            let selection =
                search::select_match(ctx.text().slice(..), ctx.selection(), target, ctx.mode());
            ctx.set_selection(selection)
        });
        self.after_command(result)
    }

    /// The match a key typed into a `/` or `?` prompt names as a label.
    fn search_label_of(&self, press: &KeyPress) -> Option<Range> {
        if has_command_modifier(press.key) {
            return None;
        }
        let mut chars = printable(press.text.as_deref())?.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        self.search_label_target(c)
    }

    /// Runs the pattern accepted with `ret` from the selection the prompt
    /// found; an empty line takes the `/` register.
    fn accept_search(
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
        self.search_history.iter().map(String::as_str)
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
        if let Some(query) = self.query.as_ref().filter(|q| q.pattern() == pattern) {
            return Ok(query.clone());
        }
        let query = Query::new(pattern)?;
        self.query = Some(query.clone());
        Ok(query)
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
        let version = self.documents[&doc].version;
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
        self.hits_serial += 1;
        self.window.hits = Some(Hits {
            document,
            version,
            ranges: ranges.into(),
            edits: Vec::new(),
            capped,
            provisional: false,
            serial: self.hits_serial,
        });
        true
    }

    /// The bytes a search, regex selection or replace on this thread
    /// scans at most; `WHOLE_FILE_LIMIT` unless set.
    #[must_use]
    pub const fn scan_limit(&self) -> usize {
        self.scan_limit
    }

    pub const fn set_scan_limit(&mut self, bytes: usize) {
        self.scan_limit = bytes;
    }

    /// Asks for the hits of the focused document when the shown ones are
    /// not for its text and the last pattern, unless that was asked
    /// already. The shown ones are provisional until the answer.
    fn queue_find_all(&mut self) {
        if !self.window.hits_on {
            return;
        }
        let Some(pattern) = self.search_pattern() else {
            return;
        };
        let document = self.focused_view().document;
        let doc = &self.documents[&document];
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
        self.generation += 1;
        let generation = self.generation;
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

    /// Asks whether to restore the documents named, now or as soon as the
    /// open prompt closes; without names says there is nothing to recover.
    pub fn offer_recovery(&mut self, names: &[String]) {
        let Some(first) = names.first() else {
            self.window.offer = None;
            self.set_message("nothing to recover");
            return;
        };
        let question = match names.len() {
            1 => format!("1 unsaved document from a crash: {first}. Restore? y/n, esc later"),
            n => format!(
                "{n} unsaved documents from a crash: {first} and {} more. Restore? y/n, esc later",
                n - 1
            ),
        };
        self.window.offer = Some(question);
        self.open_offer();
    }

    pub(crate) fn open_offer(&mut self) {
        if self.open_question() {
            return;
        }
        if self.window.prompt.is_none()
            && self.window.picker.is_none()
            && self.window.explorer.is_none()
            && let Some(question) = self.window.offer.take()
        {
            self.open_prompt(Prompt::new(PromptKind::Recover, question));
        }
    }

    /// The directories pickers work from: buffer labels are relative to
    /// `working`, the file picker lists `root`. Both empty until set. A
    /// new root under a shown dashboard has its `HEAD` read.
    pub fn set_directories(&mut self, working: PathBuf, root: PathBuf) {
        self.working_dir = working;
        let moved = self.project_root != root;
        self.project_root = root;
        if moved {
            self.refresh_project_head();
        }
    }

    /// The working directory buffer labels are relative to; empty until
    /// set.
    #[must_use]
    pub fn working_dir(&self) -> &Path {
        &self.working_dir
    }

    /// The directory the file picker lists; empty until set.
    #[must_use]
    pub fn project_root(&self) -> &Path {
        &self.project_root
    }

    /// The home directory project labels show as `~`.
    pub fn set_home(&mut self, home: Option<PathBuf>) {
        self.home = home.filter(|home| home.is_absolute());
    }

    /// The project's name: the last component of its root, lossy as
    /// UTF-8; `None` without a root, for `/` and for the home directory
    /// (the host's in a remote Querion), which are no project.
    #[must_use]
    pub fn project_name(&self) -> Option<String> {
        let home = match &self.remote {
            Some(remote) => remote.home.as_deref(),
            None => self.home.as_deref(),
        };
        if home == Some(self.project_root.as_path()) {
            return None;
        }
        self.project_root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    }

    /// The root as shown: under the home directory with `~` for it.
    #[must_use]
    pub fn root_label(&self, root: &Path) -> String {
        match self.home.as_deref().map(|home| root.strip_prefix(home)) {
            Some(Ok(rest)) if rest.as_os_str().is_empty() => "~".to_owned(),
            Some(Ok(rest)) => format!("~/{}", rest.display()),
            _ => root.display().to_string(),
        }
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
        self.documents
            .get(&document)
            .map_or_default(|doc| self.document_name(doc))
    }

    pub(crate) fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.working_dir)
            .unwrap_or(path)
            .display()
            .to_string()
    }

    /// Accepted `:` lines of this session, oldest first.
    pub fn history(&self) -> impl Iterator<Item = &str> {
        self.history.iter().map(String::as_str)
    }

    /// Runs a `:` line: `name[!] [argument]`, the name a typed command or
    /// alias, or a registered command given no `!` and no argument. A
    /// blank line does nothing.
    ///
    /// # Errors
    ///
    /// `UnknownCommand`, `NoArgument`, `MissingArgument`, or the command's
    /// own error.
    pub fn run_typed(&mut self, line: &str, now: Instant) -> Result<(), EditorError> {
        let Some(line) = typed::parse(line) else {
            return Ok(());
        };
        if let Some(command) = typed::find(line.name) {
            if !self.command_on(command.name) {
                let experiment = self.experiments.of_command(command.name).unwrap_or("");
                return Err(EditorError::ExperimentOff(experiment.to_owned()));
            }
            typed::check(command, line)?;
            let result = (command.run)(&mut Context::new(self, None, Invocation::new(now)), line);
            return self.after_command(result);
        }
        if self.registry.get(line.name).is_none() || line.bang {
            let bang = if line.bang { "!" } else { "" };
            return Err(EditorError::UnknownCommand(format!("{}{bang}", line.name)));
        }
        if line.argument.is_some() {
            return Err(EditorError::NoArgument(line.name.to_owned()));
        }
        self.run(line.name, Invocation::new(now))
    }

    /// Shows the document already open at `path` at `place`, or queues
    /// its opening.
    ///
    /// # Errors
    ///
    /// `NoRoom` for a split. Nothing changes then.
    pub(crate) fn open_path(&mut self, path: PathBuf, place: Place) -> Result<(), EditorError> {
        if let Some(id) = self.document_at(&path) {
            if place == Place::Focused {
                self.show(id, true);
                return Ok(());
            }
            return self.show_at(id, place, true);
        }
        if place == Place::Focused && self.restoring.contains(&path) {
            self.push_jump(self.window.focused);
            self.window.pending_jump = Some(PendingJump {
                view: self.window.focused,
                path,
                selection: Selection::point(0),
                line: None,
            });
            return Ok(());
        }
        if let Place::Split { from, axis } = place {
            self.room(from, axis)?;
        }
        self.window.pending_jump = None;
        self.request(Request::Open { path, place });
        Ok(())
    }

    /// Quits at once with nothing modified and no transaction open;
    /// otherwise asks first.
    pub(crate) fn ask_quit(&mut self) {
        let open = self.sessions_in_transaction();
        if self.ask_to_roll_back(&open, crate::database_console::RollbackThen::Quit) {
            return;
        }
        let modified = self.modified_documents();
        let Some(&first) = modified.first() else {
            self.request(Request::Quit { force: false });
            return;
        };
        let unsavable = modified.iter().find_map(|&id| {
            let doc = &self.documents[&id];
            match (doc.read_only(), doc.path()) {
                (Some(why), _) => Some((doc.name(), why.reason())),
                (None, None) => Some((doc.name(), "no file")),
                (None, Some(_)) => None,
            }
        });
        let (save, question) = if let Some((name, why)) = unsavable {
            (
                false,
                format!("{name} cannot be saved ({why}). Quit without saving? n/esc"),
            )
        } else {
            let name = self.documents[&first].name();
            let names = match modified.len() {
                1 => name,
                n => format!("{name} and {} more", n - 1),
            };
            (true, format!("{names} unsaved. Save all and quit? y/n"))
        };
        self.open_prompt(Prompt::new(PromptKind::Quit { save }, question));
    }

    /// A save of the document's current text, its history sealed first: to
    /// `to` as a new path, or to its own file.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`; `ReadOnly`; `NoPath` without `to` for a document
    /// without a file.
    pub(crate) fn save_request(
        &mut self,
        document: DocumentId,
        to: Option<PathBuf>,
        force: bool,
    ) -> Result<Request, EditorError> {
        self.commit_save_asked(document);
        let doc = self.writable(document)?;
        let (path, rename) = match to {
            Some(path) => (path, true),
            None => (doc.path().ok_or(EditorError::NoPath)?.to_path_buf(), false),
        };
        doc.history.seal();
        Ok(Request::Save {
            document,
            version: doc.version,
            revision: doc.history.current(),
            path,
            text: doc.rope.clone(),
            force,
            rename,
        })
    }

    /// Adds a view with a cursor at 0 right of the focused one and
    /// focuses it.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn open_view(&mut self, document: DocumentId) -> Result<ViewId, EditorError> {
        self.document(document)?;
        let id = self.insert_view(View::new(document), Axis::Vertical);
        self.focus(id)?;
        Ok(id)
    }

    /// A new view of the focused document right of (`Vertical`) or below
    /// (`Horizontal`) the focused view, with its selection, top line and
    /// size; it gets focus.
    ///
    /// # Errors
    ///
    /// `NoRoom` when the focused view's size is known and a half would be
    /// under 2 rows or 10 columns. Nothing changes then.
    pub fn split_view(&mut self, axis: Axis) -> Result<ViewId, EditorError> {
        self.room(self.window.focused, axis)?;
        let old = self.focused_view();
        let view = View {
            selection: old.selection.clone(),
            top: old.top,
            rows: Arc::clone(&old.rows),
            height: old.height,
            width: old.width,
            jumps: old.jumps.clone(),
            ..View::new(old.document)
        };
        let id = self.insert_view(view, axis);
        self.focus(id)?;
        Ok(id)
    }

    /// A new view on `document` below `from`, in this window, focus left
    /// where it is; `None` without room or without `from`.
    pub(crate) fn split_below(&mut self, from: ViewId, document: DocumentId) -> Option<ViewId> {
        if !self.window.layout.leaves().contains(&from)
            || self.room(from, Axis::Horizontal).is_err()
        {
            return None;
        }
        let id = ViewId(self.next_view);
        self.next_view += 1;
        self.views.insert(id, View::new(document));
        if !self.window.layout.split(from, id, Axis::Horizontal) {
            self.views.remove(&id);
            return None;
        }
        if let Some(doc) = self.documents.get_mut(&document) {
            doc.shown = self.next_shown;
            self.next_shown += 1;
        }
        self.settle_view(id);
        Some(id)
    }

    /// Shows `document` in `view`, which keeps or loses focus as it had.
    pub(crate) fn show_in(&mut self, view: ViewId, document: DocumentId) {
        if self.views.get(&view).is_none_or(|v| v.document == document) {
            return;
        }
        let landing = self.landing(view, document);
        self.put(view, document, landing);
        if let Some(doc) = self.documents.get_mut(&document) {
            doc.shown = self.next_shown;
            self.next_shown += 1;
        }
        self.settle_view(view);
        self.scroll_to_cursor(view);
    }

    /// Whether `view` splits along `axis` into halves big enough to read;
    /// a size of 0, not set yet, always does.
    pub(crate) fn room(&self, view: ViewId, axis: Axis) -> Result<(), EditorError> {
        let Some(view) = self.views.get(&view) else {
            return Ok(());
        };
        let (size, least) = match axis {
            Axis::Horizontal => (view.height, MIN_SPLIT_ROWS),
            Axis::Vertical => (view.width, MIN_SPLIT_COLUMNS),
        };
        if size != 0 && size / 2 < least {
            return Err(EditorError::NoRoom);
        }
        Ok(())
    }

    /// Adds `view` to the views and the layout, next to the focused one.
    fn insert_view(&mut self, view: View, axis: Axis) -> ViewId {
        let id = ViewId(self.next_view);
        self.next_view += 1;
        self.views.insert(id, view);
        let split = self.window.layout.split(self.window.focused, id, axis);
        debug_assert!(
            split,
            "focused view {} not in the layout",
            self.window.focused
        );
        id
    }

    /// Removes the view from the views and the layout; when it had focus
    /// the view taking its space gets it, its cursors settled into the
    /// mode. A pattern prompt's preview of it is dropped.
    pub(crate) fn remove_view(&mut self, id: ViewId) {
        let Some(heir) = self.window.layout.remove(id) else {
            return;
        };
        if let Some(view) = self.views.remove(&id)
            && let Some(doc) = self.documents.get_mut(&view.document)
        {
            doc.left = Some((view.selection, view.top.line));
        }
        self.restoring.forget(id);
        if self
            .window
            .preview
            .as_ref()
            .is_some_and(|preview| preview.view == id)
        {
            self.window.preview = None;
        }
        if self
            .window
            .pending_jump
            .as_ref()
            .is_some_and(|pending| pending.view == id)
        {
            self.window.pending_jump = None;
        }
        if id == self.window.focused {
            self.window.focused = heir;
            self.stamp_focus();
            self.settle_view(heir);
            self.window.pending.clear();
        }
    }

    pub(crate) fn stamp_focus(&mut self) {
        self.focus_count += 1;
        let count = self.focus_count;
        if let Some(view) = self.views.get_mut(&self.window.focused) {
            view.focused_at = count;
        }
    }

    /// Closing the focused view focuses the view that takes its space.
    /// The document stays open.
    ///
    /// # Errors
    ///
    /// `UnknownView`; `LastView` for the only view. Nothing changes then.
    pub fn close_view(&mut self, id: ViewId) -> Result<(), EditorError> {
        self.view(id)?;
        if self.window_of_view(id) != Some(self.window.id) {
            return Err(EditorError::UnknownView(id));
        }
        if self.window_view_count() == 1 {
            return Err(EditorError::LastView);
        }
        if id == self.window.focused {
            self.seal_focused();
        }
        self.remove_view(id);
        Ok(())
    }

    /// Closes every view but the focused one.
    pub fn close_other_views(&mut self) {
        let others: Vec<ViewId> = self
            .window
            .layout
            .leaves()
            .into_iter()
            .filter(|&id| id != self.window.focused)
            .collect();
        for id in others {
            self.remove_view(id);
        }
    }

    /// Removes the document and every view on it, one after the other as
    /// `close_view` does.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`; `LastView` if no view on another document would
    /// remain. Nothing changes then.
    pub fn close_document(&mut self, id: DocumentId) -> Result<(), EditorError> {
        self.document(id)?;
        let emptied = self.all_windows().any(|window| {
            window
                .layout
                .leaves()
                .iter()
                .all(|view| self.views[view].document == id)
        });
        if emptied {
            return Err(EditorError::LastView);
        }
        self.in_every_window(|editor| {
            let on: Vec<ViewId> = editor
                .window
                .layout
                .leaves()
                .into_iter()
                .filter(|view| editor.views[view].document == id)
                .collect();
            for view in on {
                editor.remove_view(view);
            }
        });
        self.remove_document(id);
        Ok(())
    }

    /// Seals the history of the document shown in the view losing focus.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn focus(&mut self, id: ViewId) -> Result<(), EditorError> {
        self.view(id)?;
        if self.window.panel_focus.take().is_some() {
            self.window.preview_origin = None;
            self.window.pending.clear();
        }
        if id != self.window.focused {
            self.seal_focused();
            self.window.focused = id;
            self.stamp_focus();
            self.window.pending.clear();
        }
        Ok(())
    }

    /// Focuses the view next to the focused one towards `direction`: of
    /// those touching it there, the one focused last, else the one
    /// sharing the longest edge with it, the topmost or leftmost on a tie.
    /// Nothing without one.
    pub fn focus_direction(&mut self, direction: Direction) {
        if let Some(panel) = self.window.panel_focus {
            self.panel_direction(panel, direction);
            return;
        }
        let mut best: Option<(ViewId, u64, u32)> = None;
        for (id, overlap) in self
            .window
            .layout
            .candidates(self.window.focused, direction)
        {
            let at = self.views.get(&id).map_or(0, |view| view.focused_at);
            let better = best.is_none_or(|(_, best_at, best_overlap)| {
                at > best_at || (at == best_at && at == 0 && overlap > best_overlap)
            });
            if better {
                best = Some((id, at, overlap));
            }
        }
        if let Some((id, _, _)) = best {
            self.focus(id).ok();
            self.settle_view(id);
        } else if let Some(panel) = self.dock_towards(direction) {
            self.focus_panel(panel);
        }
    }

    /// Focuses the view after the focused one in layout order, wrapping;
    /// from a panel, the last focused view.
    pub fn focus_next(&mut self) {
        if self.window.panel_focus.is_some() {
            self.leave_panel();
            return;
        }
        if let Some(id) = self.window.layout.next(self.window.focused) {
            self.focus(id).ok();
            self.settle_view(id);
        }
    }

    /// Changing the mode seals the focused document's history and drops
    /// the pending keys.
    pub fn set_mode(&mut self, mode: Mode) {
        if mode != self.window.mode {
            self.seal_focused();
            let view = self.window.focused;
            if let Some(v) = self.views.get_mut(&view) {
                v.move_run = None;
            }
            self.window.mode = mode;
            self.window.pending.clear();
        }
    }

    #[must_use]
    pub const fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    /// Drops the pending keys of every window.
    pub fn set_keymap(&mut self, keymap: Keymap) {
        self.keymap = keymap;
        for window in self.all_windows_mut() {
            window.pending.clear();
        }
    }

    /// Drops the keys typed towards a binding and the labels of a label
    /// jump.
    pub(crate) fn clear_pending(&mut self) {
        self.window.pending.clear();
        self.window.labels = None;
    }

    /// The count and keys typed so far towards a binding.
    #[must_use]
    pub const fn pending(&self) -> &Pending {
        &self.window.pending
    }

    pub(crate) fn wait_for_char(
        &mut self,
        name: &'static str,
        count: Option<NonZeroUsize>,
        register: Option<char>,
    ) {
        self.window.pending.wait_for_char(name, count, register);
    }

    pub(crate) fn wait_for_second_char(
        &mut self,
        name: &'static str,
        count: Option<NonZeroUsize>,
        register: Option<char>,
        first: char,
    ) {
        self.window
            .pending
            .wait_for_second_char(name, count, register, first);
    }

    pub(crate) fn set_sticky(&mut self, view: ViewId, sticky: Option<(Selection, Vec<usize>)>) {
        if let Some(v) = self.views.get_mut(&view) {
            v.sticky = sticky;
            v.sticky_x = None;
        }
    }

    pub(crate) fn set_sticky_x(&mut self, view: ViewId, sticky: Option<(Selection, Vec<f32>)>) {
        if let Some(v) = self.views.get_mut(&view) {
            v.sticky_x = sticky;
            v.sticky = None;
        }
    }

    pub(crate) fn set_expansions(
        &mut self,
        view: ViewId,
        expansions: Option<(Selection, Vec<Selection>)>,
    ) {
        if let Some(v) = self.views.get_mut(&view) {
            v.expansions = expansions;
        }
    }

    /// One key press. While a prompt is open it edits the prompt's line
    /// and the keymap is not used: printable text goes in; `backspace`,
    /// `del`, `left`, `right`, `home` / `C-a`, `end` / `C-e`, `C-u` (clear
    /// to start) and `C-w` (word back) edit; `up` / `down` go through the
    /// history, `tab` / `S-tab` complete the command name, `C-v` / `C-V`
    /// paste the clipboard and `C-r` then a name a register, `ret` runs
    /// the line, `esc` / `C-c` and `backspace` on an empty line cancel. The
    /// quit question takes `y`, `n` and `esc` / `C-c`.
    ///
    /// Otherwise, in normal mode with no keys pending, digits make up
    /// the count. Other keys join the pending keys and are looked up in
    /// the keymap: a command runs with the count, a prefix waits for the
    /// next key. An unbound key types its text in insert mode when it is
    /// the first key and has no `C-` or `A-`; otherwise its fallback is
    /// tried, and if that is unbound too the key and the pending input
    /// are dropped.
    ///
    /// # Errors
    ///
    /// As `run` and `insert_text`.
    pub fn key(&mut self, press: &KeyPress, now: Instant) -> Result<(), EditorError> {
        if let Some(waiting) = &mut self.window.waiting {
            if press.key == Key::new(KeyCode::Esc, Modifiers::NONE) {
                return self.cancel_paste();
            }
            return waiting.hold(Held::Key(press.clone(), now));
        }
        let result = self.dispatch_key(press, now);
        self.settle_snippet();
        self.settle_labels();
        self.settle_panels();
        self.settle_dashboard();
        self.settle_popups();
        self.settle_console_errors();
        self.offer_primary();
        self.open_offer();
        result
    }

    /// A key while a prompt of `kind` is open.
    fn open_prompt_key(
        &mut self,
        kind: &PromptKind,
        press: &KeyPress,
        now: Instant,
    ) -> Result<(), EditorError> {
        if kind.takes_text()
            && let Some(result) = self.prompt_paste_key(press)
        {
            return result;
        }
        match kind {
            PromptKind::Command
            | PromptKind::Search(_)
            | PromptKind::SurroundTag(_)
            | PromptKind::Rename
            | PromptKind::Branch
            | PromptKind::SshTarget
            | PromptKind::DatabaseFile
            | PromptKind::Statement(_)
            | PromptKind::ContainerUser
            | PromptKind::ExportPath
            | PromptKind::FormField(_) => self.line_key(press, now),
            PromptKind::Quit { save } => self.quit_key(press, *save),
            PromptKind::Recover => {
                self.recover_key(press);
                Ok(())
            }
            PromptKind::FileQuestion => {
                self.file_question_key(press);
                Ok(())
            }
            PromptKind::GitAbort => {
                self.window.prompt = None;
                self.answer_git_abort(yes_key(press));
                Ok(())
            }
            PromptKind::GitDetach { root, id } => {
                let (root, id) = (root.clone(), id.clone());
                self.window.prompt = None;
                self.answer_git_detach(yes_key(press), root, id);
                Ok(())
            }
            PromptKind::GitReword { repo, id } => {
                let (repo, id) = (repo.clone(), id.clone());
                self.window.prompt = None;
                self.answer_git_reword(yes_key(press), repo, id);
                Ok(())
            }
            PromptKind::Answer | PromptKind::Secret => {
                self.question_key(press);
                Ok(())
            }
            PromptKind::KeepPassword => {
                self.keep_password_key(press);
                Ok(())
            }
            PromptKind::FormSecret(_)
            | PromptKind::KeepFormPassword
            | PromptKind::BindOnly(_)
            | PromptKind::DiscardForm
            | PromptKind::RemoveConnection { .. }
            | PromptKind::ForgetPassword(_) => {
                self.connection_prompt_key(kind, press);
                Ok(())
            }
            PromptKind::DatabaseQuestion => {
                self.window.prompt = None;
                self.answer_database_question(yes_key(press));
                Ok(())
            }
            PromptKind::ExportReplace => {
                self.window.prompt = None;
                self.answer_export_replace(yes_key(press));
                Ok(())
            }
            PromptKind::DatabaseRollback(then) => {
                let then = *then;
                self.window.prompt = None;
                if yes_key(press) {
                    self.roll_back_then(then)
                } else {
                    Ok(())
                }
            }
        }
    }

    pub(crate) fn dispatch_key(
        &mut self,
        press: &KeyPress,
        now: Instant,
    ) -> Result<(), EditorError> {
        self.window.message = None;
        if self.window.labels.as_ref().is_some_and(Labels::is_live) {
            return self.label_key(press, now);
        }
        if self.window.picker.is_some() {
            self.close_popups();
            let result = self.picker_key(press, now);
            self.note_workspace_query(now);
            self.note_live_query(now);
            return result;
        }
        if self.window.explorer.is_some() {
            self.close_popups();
            return self.explorer_key(press);
        }
        if let Some(kind) = self
            .window
            .prompt
            .as_ref()
            .map(|prompt| prompt.kind().clone())
        {
            return self.open_prompt_key(&kind, press, now);
        }
        if self.window.panel_focus.is_some() {
            self.close_popups();
            return self.panel_key(press, now);
        }
        if self.window.pending.is_empty()
            && let Some(result) = self.popup_key(press, now)
        {
            return result;
        }
        if let Some(result) = self.dashboard_key(press.key, now) {
            return result;
        }
        if self.window.pending.is_empty()
            && let Some(result) = self.log_key(press)
        {
            return result;
        }
        if self.window.pending.is_empty()
            && let Some(result) = self.grid_key(press)
        {
            return result;
        }
        let before = (
            self.focused_view().document(),
            self.focused_document().version(),
        );
        let layer = if self.window.mode == Mode::Insert {
            None
        } else if self.git_log_document() == Some(before.0) {
            Some(KeyLayer::GitLog)
        } else if self.database.grids.contains_key(&before.0) {
            Some(KeyLayer::Grid)
        } else {
            None
        };
        match self
            .window
            .pending
            .feed(&self.keymap, self.window.mode, layer, press)
        {
            Action::Run {
                name,
                count,
                register,
                char,
                second_char,
            } => {
                let result = self.run(
                    name,
                    Invocation {
                        count,
                        register,
                        char,
                        second_char,
                        now,
                    },
                );
                self.window.pending.forget_ran();
                if layer == Some(KeyLayer::Grid) && result.is_ok() {
                    self.grid_moved(name);
                }
                let after = (
                    self.focused_view().document(),
                    self.focused_document().version(),
                );
                if self.window.mode == Mode::Insert && after.0 == before.0 && after != before {
                    self.popups_edited();
                }
                result
            }
            Action::Type(text) => self.type_text(text, now).map(|_| ()),
            Action::Wait | Action::Drop => Ok(()),
            Action::UnknownRegister(name) => Err(EditorError::UnknownRegister(name)),
        }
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
        let Some(v) = self.views.get(&view) else {
            return Ok(());
        };
        let run = self
            .documents
            .get(&v.document)
            .map(|doc| (v.document, doc.history.current(), v.selection.clone(), mode));
        if let Some(v) = self.views.get_mut(&view) {
            v.move_run = run;
        }
        Ok(())
    }

    fn apply_recorded(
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
        if self.window.preview_document == Some(document) {
            self.window.preview_document = None;
        }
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
        if let Some(v) = self.views.get_mut(&view) {
            v.selection = selection;
        }
        self.scroll_to_cursor(view);
        Ok(())
    }

    /// Sets how many lines and text columns the view shows and scrolls it
    /// to its cursor if the lines changed.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn set_view_size(
        &mut self,
        view: ViewId,
        rows: usize,
        columns: usize,
    ) -> Result<(), EditorError> {
        let v = self
            .views
            .get_mut(&view)
            .ok_or(EditorError::UnknownView(view))?;
        let resized = v.width != columns;
        if resized {
            v.width = columns;
            v.follow = true;
        }
        if v.height != rows {
            v.height = rows;
            self.scroll_to_cursor(view);
        }
        if resized {
            self.sync_view_diagnostics(view);
        }
        self.fit_git_log();
        Ok(())
    }

    /// Sets the width of the view's text area in logical pixels, which
    /// lines wrap at; a new width keeps the cursor's line on screen.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn set_view_width(&mut self, view: ViewId, width: f32) -> Result<(), EditorError> {
        let v = self
            .views
            .get_mut(&view)
            .ok_or(EditorError::UnknownView(view))?;
        let width = if width.is_finite() {
            width.max(0.0)
        } else {
            0.0
        };
        if v.text_width.to_bits() == width.to_bits() {
            return Ok(());
        }
        v.text_width = width;
        if self.wraps(view) {
            self.sync_view_diagnostics(view);
            self.scroll_to_cursor(view);
        }
        Ok(())
    }

    /// Runs a registered command. Unless the mode after it is insert, the
    /// focused document's history is sealed afterwards, also when the
    /// command fails.
    ///
    /// # Errors
    ///
    /// `UnknownCommand`, or the command's own error.
    pub fn run(&mut self, name: &str, invocation: Invocation) -> Result<(), EditorError> {
        let command = *self
            .registry
            .get(name)
            .ok_or_else(|| EditorError::UnknownCommand(name.to_owned()))?;
        if !self.command_on(command.name) {
            let rest = &command.name[EXPERIMENTAL_PREFIX.len()..];
            let experiment = self.experiments.of_command(command.name).unwrap_or(rest);
            return Err(EditorError::ExperimentOff(experiment.to_owned()));
        }
        if let Some(why) = self.refused_remotely(command.name) {
            self.set_message(why);
            return Ok(());
        }
        if command.scope == Scope::Text {
            self.leave_panel();
        }
        if self.window.mode == Mode::Insert && self.snippet_before(command.name, invocation.now)? {
            return self.after_command(Ok(()));
        }
        let result = (command.run)(&mut Context::new(self, Some(command.name), invocation));
        self.after_command(result)
    }

    fn after_command(&mut self, result: Result<(), EditorError>) -> Result<(), EditorError> {
        if self.window.mode != Mode::Insert {
            self.seal_focused();
        }
        self.scroll_to_cursor(self.window.focused);
        result
    }

    /// A key in the `:` line or a pattern prompt; a pattern prompt shows
    /// what its new input selects.
    fn line_key(&mut self, press: &KeyPress, now: Instant) -> Result<(), EditorError> {
        let typed = self
            .window
            .prompt
            .as_ref()
            .map(|prompt| prompt.input().to_owned());
        let result = self.line_edit(press, now);
        self.after_line_edit(typed.as_deref());
        result
    }

    fn after_line_edit(&mut self, typed: Option<&str>) {
        let Some(prompt) = &self.window.prompt else {
            return;
        };
        if let PromptKind::Search(kind) = *prompt.kind()
            && typed != Some(prompt.input())
        {
            self.preview_search(kind);
        }
    }

    fn line_edit(&mut self, press: &KeyPress, now: Instant) -> Result<(), EditorError> {
        if let Some(result) = self.prompt_key(press.key, now) {
            return result;
        }
        if let Some(target) = self.search_label_of(press) {
            let line = self
                .window
                .prompt
                .as_ref()
                .map_or_default(|prompt| prompt.input().to_owned());
            return self.accept_search_label(&line, target, now);
        }
        if !has_command_modifier(press.key)
            && let Some(text) = printable(press.text.as_deref())
        {
            if let Some(prompt) = &mut self.window.prompt {
                prompt.insert(text);
            }
            return Ok(());
        }
        match press.fallback {
            Some(fallback) => self.prompt_key(fallback, now).unwrap_or(Ok(())),
            None => Ok(()),
        }
    }

    /// The paste keys of a text prompt: `C-v` / `C-V` paste the system
    /// clipboard, `C-r` then a name inserts that register; `None` for
    /// other keys. After `C-r` the next key is always taken: one naming
    /// no register drops the `C-r`, an error for a character.
    fn prompt_paste_key(&mut self, press: &KeyPress) -> Option<Result<(), EditorError>> {
        let prompt = self.window.prompt.as_mut()?;
        if prompt.naming_register() {
            prompt.set_naming_register(false);
            return Some(match register_named(press) {
                Named::Register(name) => self.paste_into_prompt(name),
                Named::Unknown(c) => Err(EditorError::UnknownRegister(c)),
                Named::Nothing => Ok(()),
            });
        }
        for key in std::iter::once(press.key).chain(press.fallback) {
            if key.mods != Modifiers::CTRL {
                continue;
            }
            match key.code {
                KeyCode::Char('v' | 'V') => return Some(self.paste_into_prompt(CLIPBOARD)),
                KeyCode::Char('r') => {
                    prompt.set_naming_register(true);
                    return Some(Ok(()));
                }
                _ => {}
            }
        }
        None
    }

    /// Register `name`'s values, joined with spaces, into the open
    /// prompt. A system register Querion does not hold is asked for and
    /// waited for.
    fn paste_into_prompt(&mut self, name: char) -> Result<(), EditorError> {
        let Some(id) = self.window.prompt.as_ref().map(Prompt::id) else {
            return Ok(());
        };
        if let Some(target) = SelectionTarget::of_register(name) {
            if self.registers.available() && !self.registers.owns(target) {
                self.start_paste(target, PasteInto::Prompt(id));
                return Ok(());
            }
            self.tell_unavailable();
        }
        let values = self
            .registers
            .get(name)
            .ok_or(EditorError::EmptyRegister(name))?;
        let mut joined = String::new();
        for (idx, value) in values.iter().enumerate() {
            if idx > 0 {
                joined.push(' ');
            }
            joined.extend(value.chunks());
        }
        self.insert_into_prompt(id, &joined);
        crate::line::wipe(joined);
        Ok(())
    }

    /// `text` as one line at the cursor of prompt `id`, if it is open; a
    /// pattern prompt previews the new pattern.
    fn insert_into_prompt(&mut self, id: u64, text: &str) {
        let Some(prompt) = self
            .window
            .prompt
            .as_mut()
            .filter(|prompt| prompt.id() == id)
        else {
            return;
        };
        let typed =
            matches!(prompt.kind(), PromptKind::Search(_)).then(|| prompt.input().to_owned());
        prompt.insert_pasted(text);
        if typed.is_some() {
            self.after_line_edit(typed.as_deref());
        }
    }

    /// `None` when `key` is not a prompt key.
    fn prompt_key(&mut self, key: Key, now: Instant) -> Option<Result<(), EditorError>> {
        let own_history = self
            .ssh_prompt_history()
            .or_else(|| self.database_prompt_history());
        let Self {
            window:
                WindowState {
                    prompt: Some(prompt),
                    ..
                },
            history,
            search_history,
            registry,
            experiments,
            theme_names,
            ..
        } = self
        else {
            return None;
        };
        let kind = prompt.kind().clone();
        let search = matches!(kind, PromptKind::Search(_));
        let ssh = matches!(
            kind,
            PromptKind::SshTarget | PromptKind::FormField(crate::database::ConnectionField::Ssh)
        );
        let database_file = kind == PromptKind::DatabaseFile;
        let statement = matches!(kind, PromptKind::Statement(_));
        let history: &VecDeque<String> = match &own_history {
            Some(own) => own,
            None if search => search_history,
            None => history,
        };
        let unlisted = matches!(
            kind,
            PromptKind::SurroundTag(_)
                | PromptKind::Rename
                | PromptKind::Branch
                | PromptKind::ContainerUser
                | PromptKind::FormField(_)
        );
        let ctrl = key.mods == Modifiers::CTRL;
        let plain = key.mods.is_empty();
        match key.code {
            KeyCode::Enter if plain => {
                let line = prompt.input().to_owned();
                self.window.prompt = None;
                return Some(self.accept_line(&kind, &line, now));
            }
            KeyCode::Esc if plain => self.window.prompt = None,
            KeyCode::Char('c') if ctrl => self.window.prompt = None,
            KeyCode::Backspace if plain && prompt.input().is_empty() => self.window.prompt = None,
            KeyCode::Backspace if plain => prompt.backspace(),
            KeyCode::Delete if plain => prompt.delete(),
            KeyCode::Left if plain => prompt.left(),
            KeyCode::Right if plain => prompt.right(),
            KeyCode::Home if plain => prompt.home(),
            KeyCode::Char('a') if ctrl => prompt.home(),
            KeyCode::End if plain => prompt.end(),
            KeyCode::Char('e') if ctrl => prompt.end(),
            KeyCode::Char('u') if ctrl => prompt.clear_to_start(),
            KeyCode::Char('w') if ctrl => prompt.delete_word_back(),
            KeyCode::Tab if ssh && (plain || key.mods == Modifiers::SHIFT) => {
                self.complete_ssh_host(!plain);
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Tab if unlisted => {}
            KeyCode::Up if plain => prompt.browse(history, true),
            KeyCode::Down if plain => prompt.browse(history, false),
            KeyCode::Tab if database_file && (plain || key.mods == Modifiers::SHIFT) => {
                self.complete_database_file(!plain);
            }
            KeyCode::Tab if search || ssh || database_file || statement => {}
            KeyCode::Tab if plain || key.mods == Modifiers::SHIFT => {
                complete_prompt(prompt, registry, experiments, theme_names, !plain);
            }
            _ => return None,
        }
        if self.window.prompt.is_none() {
            self.end_preview();
            if let PromptKind::FormField(_) = kind {
                self.show_form();
            }
        }
        Some(Ok(()))
    }

    /// `ret` on `line` in a prompt of `kind`, closed already.
    fn accept_line(
        &mut self,
        kind: &PromptKind,
        line: &str,
        now: Instant,
    ) -> Result<(), EditorError> {
        match kind {
            PromptKind::Rename => self.accept_rename(line),
            PromptKind::Branch => self.accept_branch_name(line),
            PromptKind::SshTarget => self.accept_ssh_target(line),
            PromptKind::DatabaseFile => self.accept_database_file(line),
            PromptKind::Statement(session) => self.accept_statement(*session, line),
            PromptKind::FormField(field) => self.accept_field(*field, line),
            PromptKind::ContainerUser => self.accept_container_user(line),
            PromptKind::ExportPath => self.accept_export_path(line),
            PromptKind::FormSecret(_) => {}
            PromptKind::SurroundTag(action) => return self.accept_tag(*action, line, now),
            PromptKind::Search(kind) => {
                prompt::remember(&mut self.search_history, line);
                return self.accept_search(*kind, line, now);
            }
            PromptKind::Command
            | PromptKind::Quit { .. }
            | PromptKind::Recover
            | PromptKind::FileQuestion
            | PromptKind::GitAbort
            | PromptKind::GitDetach { .. }
            | PromptKind::GitReword { .. }
            | PromptKind::Answer
            | PromptKind::Secret
            | PromptKind::KeepPassword
            | PromptKind::ForgetPassword(_)
            | PromptKind::BindOnly(_)
            | PromptKind::KeepFormPassword
            | PromptKind::DiscardForm
            | PromptKind::RemoveConnection { .. }
            | PromptKind::DatabaseQuestion
            | PromptKind::DatabaseRollback(_)
            | PromptKind::ExportReplace => {
                prompt::remember(&mut self.history, line);
                return self.run_typed(line, now);
            }
        }
        Ok(())
    }

    /// The tag prompt's line: the surround edit made with it, as a
    /// command run.
    fn accept_tag(
        &mut self,
        action: TagAction,
        line: &str,
        now: Instant,
    ) -> Result<(), EditorError> {
        let result = surround::tag_entered(
            &mut Context::new(self, None, Invocation::new(now)),
            action,
            line,
        );
        self.after_command(result)
    }

    #[allow(clippy::unnecessary_wraps)]
    fn quit_key(&mut self, press: &KeyPress, save: bool) -> Result<(), EditorError> {
        let answer = |key: Key| match key.code {
            KeyCode::Char('y') if key.mods.is_empty() && save => Some(true),
            KeyCode::Char('n') if key.mods.is_empty() => Some(false),
            _ => None,
        };
        let cancel = |key: Key| {
            (key.code == KeyCode::Esc && key.mods.is_empty())
                || (key.code == KeyCode::Char('c') && key.mods == Modifiers::CTRL)
        };
        let keys = std::iter::once(press.key).chain(press.fallback);
        for key in keys {
            if cancel(key) {
                self.window.prompt = None;
                return Ok(());
            }
            if let Some(yes) = answer(key) {
                self.window.prompt = None;
                if yes {
                    let now = Instant::now();
                    for document in self.modified_documents() {
                        self.save_document(document, None, false, now)?;
                    }
                }
                self.quit_after_saves(!yes);
                return Ok(());
            }
        }
        Ok(())
    }

    /// `y` answers yes; any other key but a lone modifier no.
    fn file_question_key(&mut self, press: &KeyPress) {
        self.window.prompt = None;
        self.answer_file_question(yes_key(press));
    }

    fn recover_key(&mut self, press: &KeyPress) {
        for key in std::iter::once(press.key).chain(press.fallback) {
            let plain = key.mods.is_empty();
            match key.code {
                KeyCode::Char('y') if plain => {
                    self.window.prompt = None;
                    self.request(Request::Recover { restore: true });
                }
                KeyCode::Char('n') if plain => {
                    self.window.prompt = None;
                    self.request(Request::Recover { restore: false });
                }
                KeyCode::Esc if plain => self.window.prompt = None,
                KeyCode::Char('c') if key.mods == Modifiers::CTRL => self.window.prompt = None,
                _ => continue,
            }
            return;
        }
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
            let id = DocumentId(self.next_document);
            self.next_document += 1;
            self.documents.insert(id, doc);
            self.pick_language(id);
            self.reopen_spots(id);
            self.show(id, true);
            return Ok(id);
        };
        let before = self
            .views
            .values()
            .find(|view| view.document == id)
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
        self.map_spots(id, changes);
        let ids: Vec<ViewId> = self
            .views
            .iter()
            .filter(|(_, view)| view.document == id)
            .map(|(&view, _)| view)
            .collect();
        for view in ids {
            if let Some(v) = self.views.get_mut(&view) {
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
        self.settle_snippet();
        self.settle_popups();
        self.offer_primary();
        typed
    }

    fn type_text(&mut self, text: &str, now: Instant) -> Result<bool, EditorError> {
        if let Some(picker) = &mut self.window.picker {
            let typed = printable(Some(text)).is_some();
            if typed {
                picker.insert(text);
                self.switch_typed_prefix();
                self.note_live_query(now);
            }
            return Ok(typed);
        }
        if self.window.explorer.is_some() {
            return Ok(self.explorer_text(text));
        }
        if let Some(prompt) = &mut self.window.prompt {
            let line = matches!(
                prompt.kind(),
                PromptKind::Command
                    | PromptKind::Search(_)
                    | PromptKind::SurroundTag(_)
                    | PromptKind::Rename
                    | PromptKind::Branch
                    | PromptKind::SshTarget
                    | PromptKind::DatabaseFile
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
        self.take_placeholder(now)?;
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

    pub fn request(&mut self, request: Request) {
        self.requests.push(request);
    }

    #[must_use]
    pub const fn registers(&self) -> &Registers {
        &self.registers
    }

    /// Whether Querion holds `target`; while it does, pastes from it use the
    /// kept value at once.
    pub const fn set_selection_owned(&mut self, target: SelectionTarget, owned: bool) {
        self.registers.set_owned(target, owned);
    }

    /// Whether the system clipboard can be reached; without it `+` and `*`
    /// are registers inside Querion.
    pub const fn set_clipboard_available(&mut self, available: bool) {
        self.registers.set_available(available);
    }

    /// Whether a selection longer than one grapheme becomes the primary
    /// selection after each input.
    pub const fn set_primary_selection(&mut self, on: bool) {
        self.primary_selection = on;
    }

    /// Whether typing pairs brackets and quotes in insert mode.
    pub const fn set_auto_pairs(&mut self, on: bool) {
        self.auto_pairs = on;
    }

    /// Whether views wrap lines wider than their text area; each view
    /// keeps its cursor's line on screen.
    pub fn set_soft_wrap(&mut self, on: bool) {
        if self.soft_wrap == on {
            return;
        }
        self.soft_wrap = on;
        self.rewrap();
    }

    #[must_use]
    pub const fn soft_wrap(&self) -> bool {
        self.soft_wrap
    }

    /// How text is measured for wrapping, as the binary's fonts lay it
    /// out; a new one rewraps every view.
    pub fn set_measure(&mut self, measure: Measure) {
        let generation = self.measure.as_ref().map_or(1, |(_, at)| at + 1);
        self.measure = Some((measure, generation));
        if self.soft_wrap {
            self.rewrap();
        }
    }

    /// Every view's rows again after its wraps changed, its cursor's
    /// line on screen.
    fn rewrap(&mut self) {
        let ids: Vec<ViewId> = self.views.keys().copied().collect();
        for view in ids {
            if let Some(v) = self.views.get_mut(&view) {
                v.left = 0.0;
                v.follow = true;
            }
            self.sync_view_diagnostics(view);
            self.scroll_to_cursor(view);
        }
    }

    /// How `v` wraps its lines, when it does.
    pub(crate) fn wrap_of<'a>(&'a self, v: &'a View) -> Option<Wrap<'a>> {
        let (measure, generation) = self.measure.as_ref()?;
        let log = self.git_log_document() == Some(v.document)
            || self.database.grids.contains_key(&v.document);
        let doc = self.documents.get(&v.document)?;
        (self.soft_wrap && !log && v.text_width > 0.0).then_some(Wrap {
            measure,
            generation: *generation,
            width: v.text_width,
            cache: &v.wraps,
            inlays: &doc.inlays,
        })
    }

    /// The rows `v` shows of its document.
    pub(crate) fn layout_of<'a>(&'a self, v: &'a View) -> Option<ViewRows<'a>> {
        let doc = self.documents.get(&v.document)?;
        let rows = ViewRows::new(&v.rows, doc.rope.slice(..), self.wrap_of(v));
        Some(match self.block_edges(v) {
            Some(edges) => rows.with_edges(edges),
            None => rows,
        })
    }

    /// The rows the view shows of its document.
    ///
    /// # Errors
    ///
    /// `UnknownView`, `UnknownDocument`.
    pub fn view_rows(&self, view: ViewId) -> Result<ViewRows<'_>, EditorError> {
        let v = self.view(view)?;
        self.layout_of(v)
            .ok_or(EditorError::UnknownDocument(v.document))
    }

    /// Whether the view wraps its lines.
    #[must_use]
    pub fn wraps(&self, view: ViewId) -> bool {
        self.views
            .get(&view)
            .is_some_and(|v| self.wrap_of(v).is_some())
    }

    /// Whether closing the last open document shows the dashboard.
    pub const fn set_dashboard_on_last_close(&mut self, on: bool) {
        self.dashboard_on_last_close = on;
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
        pairs::pairs_for(self.auto_pairs, language)
    }

    /// The `seq` of the system paste input waits for.
    #[must_use]
    pub fn waiting_paste(&self) -> Option<u64> {
        self.window.waiting.as_ref().map(|waiting| waiting.seq)
    }

    /// Stores `values` in the register; for `+` and `*` also offers them
    /// to other apps.
    pub(crate) fn write_register(&mut self, name: char, values: Vec<Rope>) {
        if let Some(target) = SelectionTarget::of_register(name) {
            if self.registers.available() {
                let separator = self.focused_document().line_ending();
                self.request(Request::SetSelection {
                    target,
                    text: ClipText::new(values.clone(), separator),
                });
            } else {
                self.tell_unavailable();
            }
        }
        self.registers.set(name, values);
    }

    /// The message that the system clipboard cannot be reached, once.
    pub(crate) fn tell_unavailable(&mut self) {
        if self.registers.tell_unavailable() {
            self.set_message(PasteError::Unavailable.to_string());
        }
    }

    /// Asks for `target`'s text; input is held until it comes.
    pub(crate) fn start_paste(&mut self, target: SelectionTarget, into: PasteInto) {
        let seq = self.next_paste;
        self.next_paste += 1;
        self.window.pending.clear();
        self.window.waiting = Some(Waiting {
            seq,
            into,
            held: VecDeque::new(),
        });
        self.request(Request::Paste { target, seq });
    }

    /// The text of the system paste `seq`, pasted at the selection as the
    /// command that asked would have, or into the prompt that asked while
    /// it is open; then the held input runs in order. A result for
    /// another `seq` is dropped.
    ///
    /// # Errors
    ///
    /// The paste's error, else the first error of the held input.
    pub(crate) fn paste_result_here(
        &mut self,
        seq: u64,
        target: SelectionTarget,
        result: Result<String, PasteError>,
        now: Instant,
    ) -> Result<(), EditorError> {
        let Some(waiting) = self.window.waiting.take_if(|waiting| waiting.seq == seq) else {
            return Ok(());
        };
        let pasted = match result {
            Ok(text) => {
                if !text.is_empty() {
                    self.registers
                        .set(target.register(), vec![Rope::from_str(&text)]);
                }
                match waiting.into {
                    PasteInto::Selection { placement, count } => {
                        let invocation = Invocation {
                            count,
                            register: None,
                            char: None,
                            second_char: None,
                            now,
                        };
                        let result = commands::paste_text(
                            &mut Context::new(self, None, invocation),
                            &text,
                            placement,
                        );
                        self.after_command(result)
                    }
                    PasteInto::Prompt(id) => {
                        self.insert_into_prompt(id, &text);
                        Ok(())
                    }
                }
            }
            Err(err) => Err(EditorError::Paste(err)),
        };
        self.fit_focused();
        let replayed = self.replay(waiting.held);
        self.offer_primary();
        pasted.and(replayed)
    }

    /// Gives up the system paste `seq`: nothing is pasted, the held input
    /// runs.
    ///
    /// # Errors
    ///
    /// `Paste(TimedOut)` when it was still waited for; errors of the held
    /// input are dropped then.
    pub(crate) fn paste_timeout_here(&mut self, seq: u64) -> Result<(), EditorError> {
        let Some(waiting) = self.window.waiting.take_if(|waiting| waiting.seq == seq) else {
            return Ok(());
        };
        self.fit_focused();
        self.replay(waiting.held).ok();
        self.offer_primary();
        Err(EditorError::Paste(PasteError::TimedOut))
    }

    fn cancel_paste(&mut self) -> Result<(), EditorError> {
        let Some(waiting) = self.window.waiting.take() else {
            return Ok(());
        };
        self.fit_focused();
        let replayed = self.replay(waiting.held);
        self.offer_primary();
        replayed
    }

    /// Runs held input; a paste it starts holds the rest again.
    fn replay(&mut self, held: VecDeque<Held>) -> Result<(), EditorError> {
        let mut first = Ok(());
        for event in held {
            let result = match event {
                Held::Key(press, at) => self.key(&press, at),
                Held::Text(text, at) => self.insert_text(&text, at).map(drop),
            };
            if first.is_ok() {
                first = result;
            }
        }
        first
    }

    /// Offers the focused primary range as the primary selection when it
    /// is longer than one grapheme and not the one offered last.
    pub(crate) fn offer_primary(&mut self) {
        if !self.primary_selection || self.window.waiting.is_some() {
            return;
        }
        let view = self.focused_view();
        let document = view.document;
        let range = view.selection.primary();
        let doc = &self.documents[&document];
        let text = doc.rope.slice(..);
        if range.is_empty() || next_grapheme_boundary(text, range.from()) >= range.to() {
            return;
        }
        let offered = (document, doc.version, range);
        if self.offered == Some(offered) {
            return;
        }
        self.offered = Some(offered);
        let values = vec![Rope::from(text.slice(range.from()..range.to()))];
        if self.registers.available() {
            let separator = doc.line_ending;
            self.request(Request::SetSelection {
                target: SelectionTarget::Primary,
                text: ClipText::new(values.clone(), separator),
            });
        }
        self.registers.set(PRIMARY, values);
    }

    /// The queued requests in the order they were made; empties the queue.
    /// Then a parse for every document whose tree is behind its text, a
    /// find-all for the hits of the focused document when they are stale,
    /// a ranking for the open picker when its newest query or items are
    /// not ranked yet, a `GitDiff` for every document whose git base
    /// changed, an `IndexWords` for every document never indexed, a
    /// `DocumentColors` for every served document never asked, and a
    /// `DidChange` for every synced document edited since the last one.
    /// Documents get the swatches of their shown colors.
    pub fn take_requests(&mut self) -> Vec<Request> {
        self.queue_parses();
        self.queue_git_diffs();
        self.queue_word_index();
        self.sync_change_blocks();
        self.sync_diagnostic_blocks();
        self.queue_document_colors();
        self.queue_breadcrumb_symbols();
        self.sync_colors();
        self.sync_conflicts();
        self.queue_find_all();
        self.queue_outline();
        self.queue_ranking();
        self.queue_explorer_ranking();
        self.note_visit();
        self.queue_preview();
        self.queue_log_more();
        self.queue_grid_more();
        let synced: Vec<DocumentId> = self
            .documents
            .iter()
            .filter(|(_, doc)| doc.synced.is_some())
            .map(|(&id, _)| id)
            .collect();
        for document in synced {
            self.flush_changes(document);
        }
        std::mem::take(&mut self.requests)
    }

    fn document_mut(&mut self, id: DocumentId) -> Result<&mut Document, EditorError> {
        self.documents
            .get_mut(&id)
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

    /// Puts the view's cursors back into the model of the mode.
    pub(crate) fn settle_view(&mut self, id: ViewId) {
        let Some(view) = self.views.get(&id) else {
            return;
        };
        let Some(doc) = self.documents.get(&view.document) else {
            return;
        };
        let snap = match self.window.mode {
            Mode::Normal | Mode::Select => snap_to_grapheme_prev,
            Mode::Insert => snap_to_grapheme_next,
        };
        let settled = commands::settle(doc.rope.slice(..), &view.selection, self.window.mode, snap);
        if let Some(selection) = settled
            && let Some(view) = self.views.get_mut(&id)
        {
            view.selection = selection;
        }
    }

    /// The focused view's ranges fitted to normal mode, for a system
    /// paste that left select mode and pasted nothing.
    fn fit_focused(&mut self) {
        if self.window.mode != Mode::Normal {
            return;
        }
        let Some(view) = self.views.get(&self.window.focused) else {
            return;
        };
        let Some(doc) = self.documents.get(&view.document) else {
            return;
        };
        if let Some(selection) = commands::fitted(doc.rope.slice(..), &view.selection)
            && let Some(view) = self.views.get_mut(&self.window.focused)
        {
            view.selection = selection;
        }
    }

    pub(crate) const fn next_popup_seq(&mut self) -> u64 {
        self.popup_seq += 1;
        self.popup_seq
    }

    pub(crate) fn seal_focused(&mut self) {
        let document = self.focused_view().document;
        if let Some(doc) = self.documents.get_mut(&document) {
            doc.history.seal();
        }
    }

    pub(crate) fn scroll_to_cursor(&mut self, view: ViewId) {
        self.scroll_to_cursor_keeping(view, true);
    }

    /// As `scroll_to_cursor`; `block` keeps the block above the cursor's
    /// line on screen with it when it fits.
    pub(crate) fn scroll_to_cursor_keeping(&mut self, view: ViewId, block: bool) {
        let Some(v) = self.views.get(&view) else {
            return;
        };
        let Some(doc) = self.documents.get(&v.document) else {
            return;
        };
        let at = Scroll {
            top: v.top,
            height: v.height,
            block,
        };
        let Some(layout) = self.layout_of(v) else {
            return;
        };
        let top = scrolled_top(doc.rope.slice(..), &v.selection, &layout, at);
        if let Some(v) = self.views.get_mut(&view) {
            v.top = top;
            v.follow = true;
        }
    }

    /// Takes what the UI drew of the view: with the cursor followed since
    /// the last call, moves `left` to it as `FollowX::followed` does. The
    /// wheel and the scrollbar scroll within what it measured. False when
    /// `left` stayed.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn follow_x(&mut self, view: ViewId, measured: FollowX) -> Result<bool, EditorError> {
        let wraps = self.wraps(view);
        let v = self
            .views
            .get_mut(&view)
            .ok_or(EditorError::UnknownView(view))?;
        v.measured = measured;
        if wraps {
            v.follow = false;
            let moved = v.left != 0.0;
            v.left = 0.0;
            return Ok(moved);
        }
        if !std::mem::take(&mut v.follow) {
            return Ok(false);
        }
        let left = measured.followed(v.left);
        let moved = left.to_bits() != v.left.to_bits();
        v.left = left;
        Ok(moved)
    }

    /// Whether the row of `v`'s primary cursor is on screen.
    fn cursor_line_shown(&self, v: &View) -> bool {
        let Some(doc) = self.documents.get(&v.document) else {
            return false;
        };
        let text = doc.rope.slice(..);
        self.layout_of(v).is_some_and(|layout| {
            let row = layout.row_of_pos(cursor::cursor_position(text, v.selection.primary()));
            let top = layout.clamp(v.top);
            v.height > 0 && top <= row && row <= layout.forward_units(top, v.height * ROW_UNITS)
        })
    }

    /// Replaces the blocks `source` gave the view. The first shown row
    /// stays where it was in its block, at the line itself when that
    /// block is gone; a cursor line on screen stays on screen.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn set_blocks(
        &mut self,
        view: ViewId,
        source: BlockSource,
        mut blocks: Vec<Block>,
    ) -> Result<(), EditorError> {
        blocks.sort_by_key(|block| block.line);
        self.blocks_generation += 1;
        let generation = self.blocks_generation;
        let v = self
            .views
            .get(&view)
            .ok_or(EditorError::UnknownView(view))?;
        let Some(doc) = self.documents.get(&v.document) else {
            return Ok(());
        };
        let text = doc.rope.slice(..);
        let shown = self.cursor_line_shown(v);
        let rows = Arc::new(v.rows.with(source, blocks, generation));
        let v = self
            .views
            .get_mut(&view)
            .ok_or(EditorError::UnknownView(view))?;
        let line = v.top.line;
        let old = v.rows.block_len(line, text.len_lines());
        let new = rows.block_len(line, text.len_lines());
        v.top.skip = if v.top.skip >= old {
            new + (v.top.skip - old)
        } else {
            v.top.skip.min(new)
        };
        v.rows = rows;
        let follow = v.follow;
        if shown {
            self.scroll_to_cursor_keeping(view, false);
            if let Some(v) = self.views.get_mut(&view) {
                v.follow = follow;
            }
        }
        Ok(())
    }

    /// The view's blocks of every source, merged per line in line order.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn blocks(&self, view: ViewId) -> Result<&[Block], EditorError> {
        Ok(self.view(view)?.rows.blocks())
    }

    /// Replaces the inlays `source` gave the document. A view's cursor
    /// line on screen stays on screen when the inlays wrap its lines
    /// again.
    ///
    /// # Errors
    ///
    /// `UnknownDocument`.
    pub fn set_inlays(
        &mut self,
        document: DocumentId,
        source: InlaySource,
        inlays: Vec<Inlay>,
    ) -> Result<(), EditorError> {
        let views: Vec<ViewId> = self
            .views
            .iter()
            .filter(|(_, v)| v.document == document)
            .map(|(&id, _)| id)
            .collect();
        let shown: Vec<ViewId> = views
            .iter()
            .copied()
            .filter(|&id| {
                self.views
                    .get(&id)
                    .is_some_and(|v| self.wrap_of(v).is_some() && self.cursor_line_shown(v))
            })
            .collect();
        let doc = self.document_mut(document)?;
        let len = doc.rope.len_chars();
        doc.inlays.set(source, inlays, len);
        for &view in &views {
            self.sync_view_diagnostics(view);
        }
        for view in shown {
            let follow = self.views.get(&view).is_some_and(|v| v.follow);
            self.scroll_to_cursor_keeping(view, false);
            if let Some(v) = self.views.get_mut(&view) {
                v.follow = follow;
            }
        }
        Ok(())
    }

    /// The inlays on `lines` of the view's document in the order they
    /// show, cached per view until the text, the inlays or the lines
    /// change.
    #[must_use]
    pub fn inlays(&self, view: ViewId, lines: ops::Range<usize>) -> Arc<[Inlay]> {
        let Some((document, doc)) = self.views.get(&view).and_then(|view| {
            self.documents
                .get(&view.document)
                .map(|doc| (view.document, doc))
        }) else {
            return Arc::new([]);
        };
        if doc.inlays.is_empty() {
            return Arc::new([]);
        }
        let mut inlaid = self.inlaid.borrow_mut();
        if let Some(last) = inlaid.get(&view)
            && last.document == document
            && last.version == doc.version
            && last.generation == doc.inlays.generation()
            && last.lines == lines
        {
            return Arc::clone(&last.inlays);
        }
        let text = doc.rope.slice(..);
        let count = text.len_lines();
        let char_of = |line: usize| {
            if line >= count {
                text.len_chars() + 1
            } else {
                text.line_to_char(line)
            }
        };
        let (from, to) = (char_of(lines.start), char_of(lines.end));
        let inlays: Arc<[Inlay]> = doc.inlays.between(from, to).into_iter().cloned().collect();
        inlaid.retain(|id, _| self.views.contains_key(id));
        inlaid.insert(
            view,
            Inlaid {
                document,
                version: doc.version,
                generation: doc.inlays.generation(),
                lines,
                inlays: Arc::clone(&inlays),
            },
        );
        inlays
    }

    /// The generation of the inlays of the view's document, raised by
    /// every `set_inlays`; 0 for an unknown view.
    #[must_use]
    pub fn inlays_generation(&self, view: ViewId) -> u64 {
        self.views
            .get(&view)
            .and_then(|v| self.documents.get(&v.document))
            .map_or(0, |doc| doc.inlays.generation())
    }

    fn land_step(&mut self, view: ViewId, document: DocumentId, tx: Option<Transaction>) -> bool {
        let Some(tx) = tx else {
            return false;
        };
        self.snippet_undone(document);
        self.close_popups();
        let after = tx
            .selection()
            .cloned()
            .unwrap_or_else(|| self.views[&view].selection.map(tx.changes()));
        self.land(view, document, tx.changes(), after);
        true
    }

    /// After `changes` went into the document's rope: gives `view` its
    /// selection and scrolls it to its cursor, maps the other views on the
    /// document and keeps their top line, raises the version.
    pub(crate) fn land(
        &mut self,
        view: ViewId,
        document: DocumentId,
        changes: &ChangeSet,
        after: Selection,
    ) {
        self.snippet_land(view, document, changes);
        self.popups_land(view, document, changes);
        let last = self
            .documents
            .get(&document)
            .map_or(0, |doc| doc.rope.len_lines() - 1);
        for (&id, v) in &mut self.views {
            if v.document != document {
                continue;
            }
            v.expansions = None;
            if id != view {
                v.selection = v.selection.map(changes);
                v.top = v.top.min_line(last);
            }
        }
        if let Some(v) = self.views.get_mut(&view) {
            v.selection = after;
        }
        self.map_spots(document, changes);
        self.scroll_to_cursor(view);
        if !changes.is_identity()
            && let Some(doc) = self.documents.get_mut(&document)
        {
            let version = doc.version;
            doc.version += 1;
            let windows = std::iter::once(&mut self.window).chain(self.parked.values_mut());
            for window in windows {
                if let Some(hits) = window
                    .hits
                    .as_mut()
                    .filter(|hits| hits.document == document && hits.version == version)
                {
                    self.hits_serial += 1;
                    hits.push(changes);
                    hits.version = version + 1;
                    hits.provisional = true;
                    hits.serial = self.hits_serial;
                }
            }
        }
    }
}

/// Each language's name, then each file type, later languages first.
fn language_names(languages: &Languages) -> LanguageNames {
    let grammars: Vec<(&querion_config::Language, Grammar)> = languages
        .iter()
        .filter_map(|language| Some((language, Grammar::from_name(&language.grammar)?)))
        .collect();
    let names = grammars
        .iter()
        .rev()
        .map(|&(language, grammar)| (language.name.clone(), grammar));
    let types = grammars.iter().rev().flat_map(|&(language, grammar)| {
        language
            .file_types
            .iter()
            .map(move |file_type| (file_type.clone(), grammar))
    });
    LanguageNames::new(names.chain(types).collect::<Vec<_>>())
}

/// Whether two spots are on the same document with their primary
/// cursors on the same line.
fn same_place(documents: &BTreeMap<DocumentId, Document>, a: &Spot, b: &Spot) -> bool {
    let line = |spot: &Spot| match &spot.at {
        Where::Open(id) => documents.get(id).map(|doc| {
            let text = doc.rope.slice(..);
            cursor::line_of(
                text,
                cursor::cursor_position(text, spot.selection.primary()),
            )
        }),
        Where::Closed { line, .. } => Some(*line),
    };
    let same_document = match (&a.at, &b.at) {
        (Where::Open(x), Where::Open(y)) => x == y,
        (Where::Closed { path: x, .. }, Where::Closed { path: y, .. }) => x == y,
        _ => false,
    };
    same_document && line(a) == line(b)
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

/// `querion_syntax::highlights` over the lines, skipping lines over
/// `HIGHLIGHT_LINE_LIMIT` bytes.
pub(crate) fn highlight_lines(syntax: &Syntax, text: &Rope, lines: ops::Range<usize>) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut run: Option<ops::Range<usize>> = None;
    for line in lines.start..lines.end.min(text.len_lines()) {
        let (start, end) = (text.line_to_byte(line), text.line_to_byte(line + 1));
        if end - start > HIGHLIGHT_LINE_LIMIT {
            if let Some(bytes) = run.take() {
                spans.extend(querion_syntax::highlights(syntax, text, bytes));
            }
            continue;
        }
        run = Some(run.map_or(start..end, |bytes| bytes.start..end));
    }
    if let Some(bytes) = run {
        spans.extend(querion_syntax::highlights(syntax, text, bytes));
    }
    spans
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
/// counted in units with the gaps between rows, with the scroll-off
/// rows around it, moving as little as it can and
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
    let units = height * ROW_UNITS;
    let mut low = layout.backward(row, off);
    if at.block && layout.units_between(Top::line(row.line), row) + off * ROW_UNITS <= units {
        low = low.min(Top::line(row.line));
    }
    let high = layout.forward(row, off);
    let mut new = top;
    if high > layout.forward_units(new, units) {
        new = layout.backward_units(high, units);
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
mod tests {
    use std::num::NonZeroUsize;
    use std::time::Duration;

    use querion_core::{Edit, HistoryError, Range};

    use super::*;
    use crate::rows::RowMap;

    const STEP: Duration = Duration::from_millis(10);

    fn insert(len: usize, at: usize, text: &str) -> Transaction {
        let changes = ChangeSet::from_edits(len, [Edit::insert(at, text)]);
        Transaction::new(changes.unwrap_or_else(|err| panic!("{err}")))
    }

    fn two_views(text: &str) -> (Editor, DocumentId, ViewId, ViewId) {
        let mut editor = Editor::new();
        let doc = editor.open_document(Rope::from_str(text), None);
        let a = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
        let b = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(editor.focus(a), Ok(()));
        (editor, doc, a, b)
    }

    fn text(editor: &Editor, doc: DocumentId) -> String {
        editor
            .document(doc)
            .map_or_default(|d| d.text().to_string())
    }

    fn selection(editor: &Editor, view: ViewId) -> Selection {
        editor
            .view(view)
            .map_or_else(|err| panic!("{err}"), |v| v.selection().clone())
    }

    fn version(editor: &Editor, doc: DocumentId) -> u64 {
        editor.document(doc).map_or(u64::MAX, Document::version)
    }

    fn revisions(editor: &Editor, doc: DocumentId) -> usize {
        editor
            .document(doc)
            .map_or(0, |d| d.history().revision_count())
    }

    fn type_x(ctx: &mut Context<'_>) -> Result<(), EditorError> {
        let tx = Transaction::change_by_selection(ctx.text().len_chars(), ctx.selection(), |r| {
            Edit::insert(r.head, "x")
        })?;
        ctx.apply(&tx)
    }

    #[allow(clippy::unnecessary_wraps)]
    fn leave_insert(ctx: &mut Context<'_>) -> Result<(), EditorError> {
        ctx.set_mode(Mode::Normal);
        Ok(())
    }

    fn fail(_: &mut Context<'_>) -> Result<(), EditorError> {
        Err(EditorError::LastView)
    }

    #[allow(clippy::unnecessary_wraps)]
    fn record(ctx: &mut Context<'_>) -> Result<(), EditorError> {
        let count = ctx.count();
        let register = ctx.register().unwrap_or('-');
        let now = ctx.now();
        ctx.request(Request::Open {
            path: PathBuf::from(format!("{count}{register}{now:?}")),
            place: Place::Focused,
        });
        Ok(())
    }

    #[allow(clippy::unnecessary_wraps)]
    fn save(ctx: &mut Context<'_>) -> Result<(), EditorError> {
        let request = Request::Save {
            document: ctx.view().document(),
            version: ctx.document().version(),
            revision: ctx.document().history().current(),
            path: PathBuf::from("out.txt"),
            text: ctx.text().clone(),
            force: false,
            rename: false,
        };
        ctx.request(request);
        ctx.request(Request::Quit { force: false });
        Ok(())
    }

    fn editor_with_commands() -> Editor {
        let mut editor = Editor::new();
        for (name, run) in [
            ("type_x", type_x as fn(&mut Context<'_>) -> _),
            ("leave_insert", leave_insert),
            ("fail", fail),
            ("record", record),
            ("save", save),
        ] {
            let command = Command {
                name,
                doc: "Test command.",
                run,
                scope: Scope::Text,
            };
            assert_eq!(editor.register(command), Ok(()));
        }
        editor
    }

    #[test]
    fn starts_with_a_focused_scratch_view() {
        let mut editor = Editor::default();
        assert_eq!(editor.documents().count(), 1);
        assert_eq!(editor.views().count(), 1);
        let doc = editor.focused_document();
        assert_eq!(doc.text().len_chars(), 0);
        assert!(doc.path().is_none());
        assert_eq!(editor.focused_view().selection(), &Selection::point(0));
        assert_eq!(editor.mode(), Mode::Normal);
        assert!(editor.registry().is_empty());
        assert_eq!(editor.take_requests(), Vec::new());
    }

    #[test]
    fn ids_are_not_reused() {
        let mut editor = Editor::new();
        let first = editor.open_document(Rope::new(), None);
        let view = editor
            .open_view(first)
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(editor.close_document(first), Ok(()));
        let second = editor.open_document(Rope::new(), None);
        let other = editor
            .open_view(second)
            .unwrap_or_else(|err| panic!("{err}"));
        assert_ne!(first, second);
        assert_ne!(view, other);
        assert!(second > first && other > view);
    }

    #[test]
    fn open_view_focuses_it_with_a_cursor_at_zero() {
        let mut editor = Editor::new();
        let doc = editor.open_document(Rope::from_str("abc"), Some(PathBuf::from("a")));
        let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(editor.focused(), view);
        assert_eq!(editor.focused_view().document(), doc);
        assert_eq!(selection(&editor, view), Selection::point(0));
        assert!(editor.focused_document().whole_file_features());
    }

    #[test]
    fn closing_the_focused_view_focuses_the_one_taking_its_space() {
        let (mut editor, doc, a, b) = two_views("abc");
        assert_eq!(editor.close_view(a), Ok(()));
        assert_eq!(editor.focused(), ViewId(0));
        assert_eq!(editor.layout().leaves(), [ViewId(0), b]);
        assert!(editor.view(a).is_err());
        assert!(editor.document(doc).is_ok());
    }

    #[test]
    #[allow(clippy::many_single_char_names)]
    fn never_focused_neighbors_go_by_overlap_then_topmost() {
        let mut editor = Editor::new();
        let a = editor.focused();
        let split = |editor: &mut Editor, axis| {
            editor
                .split_view(axis)
                .unwrap_or_else(|err| panic!("{err}"))
        };
        let x = split(&mut editor, Axis::Vertical);
        let y = split(&mut editor, Axis::Horizontal);
        let z = split(&mut editor, Axis::Horizontal);
        assert_eq!(editor.focus(a), Ok(()));
        let b = split(&mut editor, Axis::Horizontal);
        assert_eq!(editor.layout().leaves(), [a, b, x, y, z]);
        let forget = |editor: &mut Editor| {
            for id in [x, y, z] {
                if let Some(view) = editor.views.get_mut(&id) {
                    view.focused_at = 0;
                }
            }
        };
        forget(&mut editor);
        assert_eq!(editor.focus(a), Ok(()));
        editor.focus_direction(Direction::Right);
        assert_eq!(editor.focused(), x);
        forget(&mut editor);
        assert_eq!(editor.focus(b), Ok(()));
        editor.focus_direction(Direction::Right);
        assert_eq!(editor.focused(), z);
        assert_eq!(editor.close_view(y), Ok(()));
        assert_eq!(editor.close_view(b), Ok(()));
        forget(&mut editor);
        assert_eq!(editor.focus(a), Ok(()));
        editor.focus_direction(Direction::Right);
        assert_eq!(editor.focused(), x);
    }

    #[test]
    fn closing_another_view_keeps_focus() {
        let (mut editor, _, a, b) = two_views("abc");
        assert_eq!(editor.close_view(b), Ok(()));
        assert_eq!(editor.focused(), a);
    }

    #[test]
    fn the_last_view_cannot_be_closed() {
        let mut editor = Editor::new();
        let view = editor.focused();
        let doc = editor.focused_view().document();
        assert_eq!(editor.close_view(view), Err(EditorError::LastView));
        assert_eq!(editor.close_document(doc), Err(EditorError::LastView));
        assert_eq!(editor.views().count(), 1);
        assert_eq!(editor.documents().count(), 1);
        assert_eq!(editor.focused(), view);
    }

    #[test]
    fn close_document_removes_its_views() {
        let (mut editor, doc, a, b) = two_views("abc");
        let scratch = ViewId(0);
        assert_eq!(editor.close_document(doc), Ok(()));
        assert!(editor.document(doc).is_err());
        assert!(editor.view(a).is_err() && editor.view(b).is_err());
        assert_eq!(editor.focused(), scratch);
    }

    #[test]
    fn a_document_without_views_stays_open() {
        let mut editor = Editor::new();
        let doc = editor.open_document(Rope::from_str("abc"), None);
        assert_eq!(editor.document(doc).map(Document::version), Ok(0));
        let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(editor.close_view(view), Ok(()));
        assert!(editor.document(doc).is_ok());
        assert_eq!(editor.documents().count(), 2);
    }

    #[test]
    fn unknown_ids_are_errors() {
        let mut editor = Editor::new();
        let doc = DocumentId(7);
        let view = ViewId(7);
        let now = Instant::now();
        let unknown_doc = Err(EditorError::UnknownDocument(doc));
        let unknown_view = EditorError::UnknownView(view);
        assert_eq!(editor.document(doc).map(|_| ()), unknown_doc);
        assert_eq!(editor.open_view(doc).map(|_| ()), unknown_doc);
        assert_eq!(editor.close_document(doc), unknown_doc);
        assert_eq!(editor.view(view).map(|_| ()), Err(unknown_view.clone()));
        assert_eq!(editor.close_view(view), Err(unknown_view.clone()));
        assert_eq!(editor.focus(view), Err(unknown_view.clone()));
        assert_eq!(
            editor.apply(view, &insert(0, 0, "a"), now),
            Err(unknown_view.clone())
        );
        assert_eq!(editor.undo(view), Err(unknown_view.clone()));
        assert_eq!(editor.redo(view), Err(unknown_view.clone()));
        assert_eq!(
            editor.set_selection(view, Selection::point(0)),
            Err(unknown_view)
        );
    }

    #[test]
    fn apply_maps_other_views() {
        let (mut editor, doc, a, b) = two_views("abcd");
        assert_eq!(editor.set_selection(b, Selection::point(3)), Ok(()));
        assert_eq!(editor.set_selection(a, Selection::point(1)), Ok(()));
        assert_eq!(editor.apply(a, &insert(4, 0, "xy"), Instant::now()), Ok(()));
        assert_eq!(text(&editor, doc), "xyabcd");
        assert_eq!(selection(&editor, a), Selection::point(3));
        assert_eq!(selection(&editor, b), Selection::point(5));
        assert_eq!(version(&editor, doc), 1);
    }

    #[test]
    fn apply_uses_the_transaction_selection() {
        let (mut editor, doc, a, b) = two_views("abcd");
        assert_eq!(editor.set_selection(b, Selection::point(4)), Ok(()));
        let tx = insert(4, 2, "x").with_selection(Selection::single(0, 5));
        assert_eq!(editor.apply(a, &tx, Instant::now()), Ok(()));
        assert_eq!(text(&editor, doc), "abxcd");
        assert_eq!(selection(&editor, a), Selection::single(0, 5));
        assert_eq!(selection(&editor, b), Selection::point(5));
    }

    #[test]
    fn identity_change_keeps_the_version() {
        let (mut editor, doc, a, _) = two_views("abcd");
        let tx = Transaction::new(ChangeSet::identity(4)).with_selection(Selection::point(2));
        assert_eq!(editor.apply(a, &tx, Instant::now()), Ok(()));
        assert_eq!(version(&editor, doc), 0);
        assert_eq!(selection(&editor, a), Selection::point(2));
        assert_eq!(revisions(&editor, doc), 1);
    }

    #[test]
    fn failed_apply_changes_nothing() {
        let (mut editor, doc, a, _) = two_views("abcd");
        let tx = insert(4, 0, "x").with_selection(Selection::point(9));
        assert!(matches!(
            editor.apply(a, &tx, Instant::now()),
            Err(EditorError::History(HistoryError::Change(_)))
        ));
        assert_eq!(text(&editor, doc), "abcd");
        assert_eq!(version(&editor, doc), 0);
        assert_eq!(selection(&editor, a), Selection::point(0));
    }

    #[test]
    fn undo_and_redo_restore_and_map() {
        let (mut editor, doc, a, b) = two_views("abcd");
        let now = Instant::now();
        assert_eq!(editor.set_selection(a, Selection::point(2)), Ok(()));
        assert_eq!(editor.set_selection(b, Selection::point(4)), Ok(()));
        let tx = insert(4, 2, "xyz").with_selection(Selection::point(5));
        assert_eq!(editor.apply(a, &tx, now), Ok(()));
        assert_eq!(selection(&editor, b), Selection::point(7));

        assert_eq!(editor.undo(a), Ok(true));
        assert_eq!(text(&editor, doc), "abcd");
        assert_eq!(selection(&editor, a), Selection::point(2));
        assert_eq!(selection(&editor, b), Selection::point(4));
        assert_eq!(version(&editor, doc), 2);
        assert_eq!(editor.undo(a), Ok(false));
        assert_eq!(version(&editor, doc), 2);

        assert_eq!(editor.redo(a), Ok(true));
        assert_eq!(text(&editor, doc), "abxyzcd");
        assert_eq!(selection(&editor, a), Selection::point(5));
        assert_eq!(selection(&editor, b), Selection::point(7));
        assert_eq!(version(&editor, doc), 3);
        assert_eq!(editor.redo(a), Ok(false));
        assert_eq!(version(&editor, doc), 3);
    }

    #[test]
    fn undo_from_another_view_moves_that_view() {
        let (mut editor, doc, a, b) = two_views("ab");
        let tx = insert(2, 0, "x").with_selection(Selection::point(1));
        assert_eq!(editor.apply(a, &tx, Instant::now()), Ok(()));
        assert_eq!(editor.set_selection(b, Selection::point(3)), Ok(()));
        assert_eq!(editor.undo(b), Ok(true));
        assert_eq!(text(&editor, doc), "ab");
        assert_eq!(selection(&editor, b), Selection::point(0));
        assert_eq!(selection(&editor, a), Selection::point(0));
    }

    #[test]
    fn set_selection_checks_bounds_and_records_nothing() {
        let (mut editor, doc, a, _) = two_views("ab");
        assert_eq!(
            editor.set_selection(a, Selection::point(3)),
            Err(EditorError::SelectionOutOfBounds { len: 2 })
        );
        assert_eq!(selection(&editor, a), Selection::point(0));
        let now = Instant::now();
        let tx = insert(2, 0, "x").with_selection(Selection::point(1));
        assert_eq!(editor.apply(a, &tx, now), Ok(()));
        assert_eq!(editor.set_selection(a, Selection::point(3)), Ok(()));
        assert_eq!(revisions(&editor, doc), 2);
        assert_eq!(editor.apply(a, &insert(3, 3, "y"), now + STEP), Ok(()));
        assert_eq!(revisions(&editor, doc), 3);
    }

    #[test]
    fn mode_change_seals() {
        let (mut editor, doc, a, _) = two_views("");
        let now = Instant::now();
        let tx = insert(0, 0, "x").with_selection(Selection::point(1));
        assert_eq!(editor.apply(a, &tx, now), Ok(()));
        editor.set_mode(Mode::Insert);
        assert_eq!(editor.mode(), Mode::Insert);
        assert_eq!(editor.apply(a, &insert(1, 1, "y"), now + STEP), Ok(()));
        assert_eq!(revisions(&editor, doc), 3);
    }

    #[test]
    fn same_mode_does_not_seal() {
        let (mut editor, doc, a, _) = two_views("");
        let now = Instant::now();
        let tx = insert(0, 0, "x").with_selection(Selection::point(1));
        assert_eq!(editor.apply(a, &tx, now), Ok(()));
        editor.set_mode(Mode::Normal);
        assert_eq!(editor.apply(a, &insert(1, 1, "y"), now + STEP), Ok(()));
        assert_eq!(revisions(&editor, doc), 2);
    }

    #[test]
    fn focus_change_seals_the_document_losing_focus() {
        let (mut editor, doc, a, b) = two_views("");
        let now = Instant::now();
        let tx = insert(0, 0, "x").with_selection(Selection::point(1));
        assert_eq!(editor.apply(a, &tx, now), Ok(()));
        assert_eq!(editor.focus(a), Ok(()));
        assert_eq!(editor.apply(a, &insert(1, 1, "y"), now + STEP), Ok(()));
        assert_eq!(revisions(&editor, doc), 2);
        assert_eq!(editor.focus(b), Ok(()));
        assert_eq!(editor.focus(a), Ok(()));
        assert_eq!(editor.apply(a, &insert(2, 2, "z"), now + STEP * 2), Ok(()));
        assert_eq!(revisions(&editor, doc), 3);
    }

    #[test]
    fn closing_the_focused_view_seals() {
        let (mut editor, doc, a, b) = two_views("");
        let now = Instant::now();
        let tx = insert(0, 0, "x").with_selection(Selection::point(1));
        assert_eq!(editor.apply(a, &tx, now), Ok(()));
        assert_eq!(editor.close_view(a), Ok(()));
        assert_eq!(editor.set_selection(b, Selection::point(1)), Ok(()));
        assert_eq!(editor.apply(b, &insert(1, 1, "y"), now + STEP), Ok(()));
        assert_eq!(revisions(&editor, doc), 3);
    }

    #[test]
    fn unknown_command_is_an_error() {
        let mut editor = Editor::new();
        assert_eq!(
            editor.run("nope", Invocation::new(Instant::now())),
            Err(EditorError::UnknownCommand("nope".into()))
        );
    }

    #[test]
    fn normal_mode_commands_are_sealed_after() {
        let mut editor = editor_with_commands();
        let doc = editor.focused_view().document();
        let now = Instant::now();
        assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
        assert_eq!(editor.run("type_x", Invocation::new(now + STEP)), Ok(()));
        assert_eq!(text(&editor, doc), "xx");
        assert_eq!(revisions(&editor, doc), 3);
    }

    #[test]
    fn insert_mode_commands_merge() {
        let mut editor = editor_with_commands();
        let doc = editor.focused_view().document();
        let now = Instant::now();
        editor.set_mode(Mode::Insert);
        assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
        assert_eq!(editor.run("type_x", Invocation::new(now + STEP)), Ok(()));
        assert_eq!(revisions(&editor, doc), 2);
        assert_eq!(editor.run("leave_insert", Invocation::new(now)), Ok(()));
        assert_eq!(editor.mode(), Mode::Normal);
        editor.set_mode(Mode::Insert);
        assert_eq!(
            editor.run("type_x", Invocation::new(now + STEP * 2)),
            Ok(())
        );
        assert_eq!(text(&editor, doc), "xxx");
        assert_eq!(revisions(&editor, doc), 3);
    }

    #[test]
    fn leaving_insert_mode_seals() {
        let mut editor = editor_with_commands();
        let doc = editor.focused_view().document();
        let now = Instant::now();
        editor.window.mode = Mode::Insert;
        assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
        assert_eq!(editor.run("leave_insert", Invocation::new(now)), Ok(()));
        editor.window.mode = Mode::Insert;
        assert_eq!(editor.run("type_x", Invocation::new(now + STEP)), Ok(()));
        assert_eq!(revisions(&editor, doc), 3);
    }

    #[test]
    fn a_failing_command_is_sealed_and_returns_its_error() {
        let mut editor = editor_with_commands();
        let doc = editor.focused_view().document();
        let now = Instant::now();
        editor.window.mode = Mode::Insert;
        assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
        editor.window.mode = Mode::Normal;
        assert_eq!(
            editor.run("fail", Invocation::new(now)),
            Err(EditorError::LastView)
        );
        let view = editor.focused();
        assert_eq!(editor.set_selection(view, Selection::point(1)), Ok(()));
        assert_eq!(editor.apply(view, &insert(1, 1, "y"), now + STEP), Ok(()));
        assert_eq!(revisions(&editor, doc), 3);
    }

    #[test]
    fn context_carries_the_invocation() {
        let mut editor = editor_with_commands();
        let then = Instant::now() + Duration::from_secs(5);
        assert_eq!(editor.run("record", Invocation::new(then)), Ok(()));
        let invocation = Invocation {
            count: NonZeroUsize::new(3),
            register: Some('a'),
            char: None,
            second_char: None,
            now: then,
        };
        assert_eq!(editor.run("record", invocation), Ok(()));
        let paths: Vec<_> = editor
            .take_requests()
            .into_iter()
            .filter_map(|r| match r {
                Request::Open { path, .. } => path.to_str().map(str::to_owned),
                _ => None,
            })
            .collect();
        assert_eq!(paths, [format!("1-{then:?}"), format!("3a{then:?}")]);
    }

    #[test]
    fn context_reads_the_focused_view() {
        fn check(ctx: &mut Context<'_>) -> Result<(), EditorError> {
            assert_eq!(ctx.view_id(), ctx.editor().focused());
            assert_eq!(ctx.mode(), Mode::Normal);
            assert_eq!(ctx.count_given(), None);
            assert_eq!(ctx.text(), "ab");
            assert_eq!(ctx.selection(), &Selection::point(0));
            ctx.set_selection(Selection::single(0, 2))?;
            assert!(ctx.set_selection(Selection::point(5)).is_err());
            assert!(!ctx.undo()?);
            assert!(!ctx.redo()?);
            Ok(())
        }
        let mut editor = Editor::new();
        let doc = editor.open_document(Rope::from_str("ab"), None);
        let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
        let command = Command {
            name: "check",
            doc: "Checks the context.",
            run: check,
            scope: Scope::Text,
        };
        assert_eq!(editor.register(command), Ok(()));
        assert_eq!(editor.run("check", Invocation::new(Instant::now())), Ok(()));
        assert_eq!(selection(&editor, view), Selection::single(0, 2));
    }

    #[test]
    fn context_undo_and_redo_act_on_the_focused_view() {
        fn undo(ctx: &mut Context<'_>) -> Result<(), EditorError> {
            assert!(ctx.undo()?);
            Ok(())
        }
        fn redo(ctx: &mut Context<'_>) -> Result<(), EditorError> {
            assert!(ctx.redo()?);
            Ok(())
        }
        let mut editor = editor_with_commands();
        for (name, run) in [("undo", undo as fn(&mut Context<'_>) -> _), ("redo", redo)] {
            let command = Command {
                name,
                doc: "Test command.",
                run,
                scope: Scope::Text,
            };
            assert_eq!(editor.register(command), Ok(()));
        }
        let doc = editor.focused_view().document();
        let now = Instant::now();
        assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
        assert_eq!(editor.run("undo", Invocation::new(now)), Ok(()));
        assert_eq!(text(&editor, doc), "");
        assert_eq!(editor.run("redo", Invocation::new(now)), Ok(()));
        assert_eq!(text(&editor, doc), "x");
    }

    #[test]
    fn requests_are_taken_in_order() {
        let mut editor = editor_with_commands();
        let doc = editor.focused_view().document();
        let now = Instant::now();
        assert_eq!(editor.run("type_x", Invocation::new(now)), Ok(()));
        assert_eq!(editor.run("save", Invocation::new(now)), Ok(()));
        let requests = editor.take_requests();
        assert_eq!(
            requests,
            [
                Request::Save {
                    document: doc,
                    version: 1,
                    revision: Revision::new(1),
                    path: PathBuf::from("out.txt"),
                    text: Rope::from_str("x"),
                    force: false,
                    rename: false,
                },
                Request::Quit { force: false },
            ]
        );
        assert_eq!(editor.take_requests(), Vec::new());
    }

    #[test]
    fn multi_range_edit_maps_other_views() {
        let (mut editor, doc, a, b) = two_views("abcd");
        let sel = Selection::new(vec![Range::point(1), Range::point(3)], 0)
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(editor.set_selection(a, sel), Ok(()));
        assert_eq!(editor.set_selection(b, Selection::single(2, 4)), Ok(()));
        let tx = Transaction::change_by_selection(4, &selection(&editor, a), |r| {
            Edit::insert(r.head, "é")
        })
        .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(editor.apply(a, &tx, Instant::now()), Ok(()));
        assert_eq!(text(&editor, doc), "aébcéd");
        assert_eq!(selection(&editor, b), Selection::single(3, 6));
    }

    fn lines(n: usize) -> Rope {
        let mut text = "x\n".repeat(n - 1);
        text.push('x');
        Rope::from_str(&text)
    }

    fn top_for(n: usize, line: usize, top: usize, height: usize) -> usize {
        let at = Scroll {
            top: Top::line(top),
            height,
            block: true,
        };
        scrolled_with(n, line, &RowMap::default(), at).line
    }

    fn scrolled_with(n: usize, line: usize, rows: &RowMap, at: Scroll) -> Top {
        let rope = lines(n);
        let text = rope.slice(..);
        let pos = text.line_to_char(line);
        let layout = ViewRows::new(rows, text, None);
        scrolled_top(text, &Selection::single(pos, pos + 1), &layout, at)
    }

    fn block_rows(blocks: &[(usize, usize)]) -> RowMap {
        let blocks = blocks
            .iter()
            .map(|&(line, n)| Block {
                line,
                rows: vec![crate::rows::VirtualRow::default(); n],
            })
            .collect();
        RowMap::default().with(BlockSource::Test, blocks, 1)
    }

    fn row_for(rows: &RowMap, line: usize, top: usize, height: usize, block: bool) -> usize {
        let at = Scroll {
            top: rows.top_at(top, 100),
            height,
            block,
        };
        rows.top_row(scrolled_with(100, line, rows, at), 100)
    }

    #[test]
    fn blocks_count_as_rows_of_the_scroll_off() {
        let rows = block_rows(&[(10, 4)]);
        assert_eq!(rows.row_of(10, 100), 14);
        assert_eq!(row_for(&rows, 9, 0, 20, true), 0);
        assert_eq!(row_for(&rows, 30, 0, 20, true), 18);
        assert_eq!(row_for(&rows, 11, 14, 20, false), 12);
        assert_eq!(row_for(&rows, 11, 30, 20, true), 12);
    }

    #[test]
    fn the_block_above_the_cursor_line_shows_with_it() {
        let rows = block_rows(&[(10, 4)]);
        assert_eq!(row_for(&rows, 10, 20, 20, true), 10);
        assert_eq!(row_for(&rows, 10, 20, 20, false), 11);
        assert_eq!(row_for(&rows, 10, 0, 20, true), 0);
        let tall = block_rows(&[(10, 30)]);
        assert_eq!(row_for(&tall, 10, 50, 20, true), 37);
        assert_eq!(row_for(&tall, 10, 0, 20, true), 24);
    }

    #[test]
    fn a_top_inside_a_block_keeps_its_place() {
        let rows = block_rows(&[(10, 4)]);
        let at = Scroll {
            top: Top { line: 10, skip: 2 },
            height: 20,
            block: true,
        };
        assert_eq!(scrolled_with(100, 15, &rows, at), Top { line: 10, skip: 2 });
    }

    #[test]
    fn cursor_inside_keeps_the_top() {
        assert_eq!(top_for(100, 10, 5, 20), 5);
        assert_eq!(top_for(100, 8, 5, 20), 5);
        assert_eq!(top_for(100, 21, 5, 20), 5);
    }

    #[test]
    fn cursor_below_scrolls_down_with_scroll_off() {
        assert_eq!(top_for(100, 22, 5, 20), 6);
        assert_eq!(top_for(100, 50, 5, 20), 34);
    }

    #[test]
    fn cursor_above_scrolls_up_with_scroll_off() {
        assert_eq!(top_for(100, 7, 5, 20), 4);
        assert_eq!(top_for(100, 0, 5, 20), 0);
        assert_eq!(top_for(100, 2, 50, 20), 0);
    }

    #[test]
    fn last_line_needs_no_scroll_off_below() {
        assert_eq!(top_for(100, 99, 0, 20), 80);
        assert_eq!(top_for(100, 98, 0, 20), 80);
        assert_eq!(top_for(100, 96, 0, 20), 80);
        assert_eq!(top_for(100, 95, 0, 20), 79);
    }

    #[test]
    fn short_views_shrink_the_scroll_off() {
        assert_eq!(top_for(100, 10, 0, 1), 10);
        assert_eq!(top_for(100, 10, 20, 1), 10);
        assert_eq!(top_for(100, 10, 0, 2), 9);
        assert_eq!(top_for(100, 10, 9, 2), 9);
        assert_eq!(top_for(100, 10, 0, 3), 9);
        assert_eq!(top_for(100, 10, 0, 7), 7);
        assert_eq!(top_for(100, 10, 10, 7), 7);
        assert_eq!(top_for(100, 10, 0, 4), 8);
    }

    #[test]
    fn zero_height_only_clamps_the_top() {
        assert_eq!(top_for(100, 50, 3, 0), 3);
        assert_eq!(top_for(10, 0, 30, 0), 9);
    }

    #[test]
    fn set_view_size_scrolls_and_rejects_unknown_views() {
        let mut editor = Editor::new();
        let doc = editor.open_document(lines(100), None);
        let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(editor.focused_view().height(), 0);
        let at = editor.focused_document().text().line_to_char(50);
        assert_eq!(editor.set_selection(view, Selection::point(at)), Ok(()));
        assert_eq!(editor.focused_view().top(), 0);
        assert_eq!(editor.set_view_size(view, 20, 0), Ok(()));
        assert_eq!(editor.focused_view().height(), 20);
        assert_eq!(editor.focused_view().top(), 34);
        assert_eq!(
            editor.set_view_size(ViewId(9), 5, 0),
            Err(EditorError::UnknownView(ViewId(9)))
        );
    }

    #[test]
    fn edits_scroll_their_view_and_clamp_the_others() {
        let (mut editor, doc, a, b) = two_views(&lines(100).to_string());
        for view in [a, b] {
            assert_eq!(editor.set_view_size(view, 10, 0), Ok(()));
        }
        let end = editor.focused_document().text().len_chars();
        assert_eq!(editor.set_selection(b, Selection::point(end)), Ok(()));
        assert_eq!(editor.view(b).map(View::top), Ok(90));
        let start = editor.document(doc).map_or(0, |d| d.text().line_to_char(5));
        let changes = ChangeSet::from_edits(end, [Edit::delete(start, end)]);
        let tx = Transaction::new(changes.unwrap_or_else(|err| panic!("{err}")))
            .with_selection(Selection::point(start));
        assert_eq!(editor.apply(a, &tx, Instant::now()), Ok(()));
        assert_eq!(editor.view(a).map(View::top), Ok(0));
        assert_eq!(editor.view(b).map(View::top), Ok(5));
    }

    #[test]
    fn a_fresh_document_is_current_at_version_zero() {
        let mut editor = Editor::new();
        let doc = editor.open_document(Rope::from_str("abc"), None);
        assert!(editor.is_current(doc, 0));
        assert!(!editor.is_current(doc, 1));
    }

    #[test]
    fn an_edit_makes_the_old_version_stale() {
        let (mut editor, doc, a, _) = two_views("abc");
        assert_eq!(editor.apply(a, &insert(3, 0, "x"), Instant::now()), Ok(()));
        let new = version(&editor, doc);
        assert_ne!(new, 0);
        assert!(!editor.is_current(doc, 0));
        assert!(editor.is_current(doc, new));
    }

    #[test]
    fn undo_moves_the_version_on() {
        let (mut editor, doc, a, _) = two_views("abc");
        assert_eq!(editor.apply(a, &insert(3, 0, "x"), Instant::now()), Ok(()));
        let edited = version(&editor, doc);
        assert_eq!(editor.undo(a), Ok(true));
        let undone = version(&editor, doc);
        assert!(!editor.is_current(doc, edited));
        assert!(editor.is_current(doc, undone));
    }

    #[test]
    fn a_closed_document_is_never_current() {
        let (mut editor, doc, _, _) = two_views("abc");
        assert_eq!(editor.close_document(doc), Ok(()));
        assert!(!editor.is_current(doc, 0));
    }

    #[test]
    fn undo_scrolls_back_to_the_change() {
        let (mut editor, doc, a, _) = two_views(&lines(100).to_string());
        assert_eq!(editor.set_view_size(a, 10, 0), Ok(()));
        let len = editor.document(doc).map_or(0, |d| d.text().len_chars());
        assert_eq!(editor.set_selection(a, Selection::point(len)), Ok(()));
        assert_eq!(
            editor.apply(a, &insert(len, len, "y"), Instant::now()),
            Ok(())
        );
        assert_eq!(editor.set_selection(a, Selection::point(0)), Ok(()));
        assert_eq!(editor.view(a).map(View::top), Ok(0));
        assert_eq!(editor.undo(a), Ok(true));
        assert_eq!(editor.view(a).map(View::top), Ok(90));
    }

    fn parses(editor: &mut Editor) -> Vec<(DocumentId, u64, Grammar, Rope, Option<Tree>)> {
        editor
            .take_requests()
            .into_iter()
            .filter_map(|request| match request {
                Request::Parse {
                    document,
                    version,
                    grammar,
                    text,
                    old,
                } => Some((document, version, grammar, text, old)),
                _ => None,
            })
            .collect()
    }

    /// Runs the one parse asked for and gives the editor the answer.
    fn parse_now(editor: &mut Editor) -> bool {
        let asked = parses(editor);
        let [(document, version, grammar, text, old)] = asked.as_slice() else {
            panic!("{asked:?}");
        };
        let tree = querion_syntax::parse(*grammar, text, old.as_ref());
        let tree = tree.unwrap_or_else(|| panic!("no tree"));
        let changed = old
            .as_ref()
            .map(|old| querion_syntax::changed_bytes(old, &tree));
        editor
            .parse_result(*document, *version, tree, changed)
            .is_ok()
    }

    fn grammar(editor: &Editor, doc: DocumentId) -> Option<Grammar> {
        editor
            .document(doc)
            .ok()
            .and_then(Document::syntax)
            .map(Syntax::grammar)
    }

    fn needs_parse(editor: &Editor, doc: DocumentId) -> bool {
        editor
            .document(doc)
            .ok()
            .and_then(Document::syntax)
            .is_some_and(Syntax::needs_parse)
    }

    fn rust_view(text: &str) -> (Editor, DocumentId, ViewId) {
        let mut editor = Editor::new();
        let doc = editor.open_document(Rope::from_str(text), Some(PathBuf::from("/a/main.rs")));
        let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
        (editor, doc, view)
    }

    #[test]
    fn documents_take_a_grammar_from_their_path() {
        let mut editor = Editor::new();
        let rust = editor.open_document(Rope::new(), Some(PathBuf::from("a.rs")));
        let text = editor.open_document(Rope::new(), Some(PathBuf::from("a.txt")));
        let scratch = editor.open_document(Rope::new(), None);
        assert_eq!(grammar(&editor, rust), Some(Grammar::Rust));
        assert_eq!(grammar(&editor, text), None);
        assert_eq!(grammar(&editor, scratch), None);
        let file = editor.open_file(
            PathBuf::from("/x/Cargo.lock"),
            FileText::new(Rope::new()),
            Place::Focused,
        );
        assert_eq!(grammar(&editor, file), Some(Grammar::Toml));
        assert_eq!(editor.set_path(text, PathBuf::from("b.json")), Ok(()));
        assert_eq!(grammar(&editor, text), Some(Grammar::Json));
        editor.set_languages(Languages::default());
        assert_eq!(grammar(&editor, rust), None);
        editor.set_languages(Languages::builtin());
        assert_eq!(grammar(&editor, rust), Some(Grammar::Rust));
    }

    #[test]
    fn every_builtin_language_has_a_compiled_in_grammar() {
        let mut grammars: Vec<Option<Grammar>> = Languages::builtin()
            .iter()
            .map(|language| Grammar::from_name(&language.grammar))
            .collect();
        grammars.sort_unstable();
        grammars.dedup();
        let files: Vec<Option<Grammar>> = querion_syntax::GRAMMARS
            .into_iter()
            .filter(|grammar| !grammar.injected_only())
            .map(Some)
            .collect();
        assert_eq!(grammars, files);
    }

    #[test]
    fn one_parse_per_version_and_stale_answers_are_dropped() {
        let (mut editor, doc, view) = rust_view("fn a() {}\n");
        let asked = parses(&mut editor);
        assert_eq!(asked.len(), 1);
        assert_eq!(
            (asked[0].0, asked[0].1, asked[0].2),
            (doc, 0, Grammar::Rust)
        );
        assert!(asked[0].4.is_none());
        assert_eq!(parses(&mut editor).len(), 0);
        let tree = querion_syntax::parse(Grammar::Rust, &asked[0].3, None);
        let tree = tree.unwrap_or_else(|| panic!("no tree"));
        assert_eq!(
            editor.apply(view, &insert(10, 0, "x"), Instant::now()),
            Ok(())
        );
        assert!(editor.parse_result(doc, 0, tree, None).is_err());
        assert!(needs_parse(&editor, doc));
        assert!(parse_now(&mut editor));
        assert!(!needs_parse(&editor, doc));
        assert_eq!(parses(&mut editor).len(), 0);
    }

    #[test]
    fn edits_move_the_tree_and_the_next_parse_reuses_it() {
        let (mut editor, doc, view) = rust_view("fn a() {}\n");
        assert!(parse_now(&mut editor));
        let parsed = editor
            .document(doc)
            .ok()
            .and_then(Document::syntax)
            .and_then(|syntax| syntax.tree().cloned());
        assert_eq!(
            editor.apply(view, &insert(10, 9, "fn b() {}\n"), Instant::now()),
            Ok(())
        );
        let asked = parses(&mut editor);
        let [(_, 1, _, text, Some(old))] = asked.as_slice() else {
            panic!("{asked:?}");
        };
        assert_ne!(Some(old), parsed.as_ref());
        let reused =
            querion_syntax::parse(Grammar::Rust, text, Some(old)).map(|tree| tree.to_sexp());
        let fresh = querion_syntax::parse(Grammar::Rust, text, None).map(|tree| tree.to_sexp());
        assert_eq!(reused, fresh);
    }

    #[test]
    fn undo_and_redo_edit_the_tree() {
        let (mut editor, doc, view) = rust_view("fn a() {}\n");
        assert!(parse_now(&mut editor));
        assert_eq!(
            editor.apply(view, &insert(10, 3, "bc"), Instant::now()),
            Ok(())
        );
        assert!(parse_now(&mut editor));
        assert_eq!(editor.undo(view), Ok(true));
        assert!(needs_parse(&editor, doc));
        assert!(parse_now(&mut editor));
        assert_eq!(editor.redo(view), Ok(true));
        assert!(needs_parse(&editor, doc));
        assert!(parse_now(&mut editor));
        let names: Vec<&str> = editor
            .highlights(view, 0..1)
            .iter()
            .map(|span| span.highlight.name())
            .collect();
        assert_eq!(
            names,
            [
                "keyword",
                "function",
                "punctuation.bracket",
                "punctuation.bracket"
            ]
        );
        assert_eq!(text(&editor, doc), "fn bca() {}\n");
    }

    #[test]
    fn highlights_are_kept_until_text_tree_or_lines_change() {
        let (mut editor, _, view) = rust_view("fn a() {}\nfn b() {}\n");
        let unparsed = editor.highlights(view, 0..2);
        assert_eq!(unparsed.len(), 0);
        assert!(parse_now(&mut editor));
        let first = editor.highlights(view, 0..2);
        assert_ne!(first.len(), 0);
        assert!(Arc::ptr_eq(&first, &editor.highlights(view, 0..2)));
        let one_line = editor.highlights(view, 0..1);
        assert!(!Arc::ptr_eq(&first, &one_line));
        assert!(one_line.len() < first.len());
        assert_eq!(
            editor.apply(view, &insert(20, 0, "x"), Instant::now()),
            Ok(())
        );
        let edited = editor.highlights(view, 0..1);
        assert!(!Arc::ptr_eq(&one_line, &edited));
        assert_eq!(edited[0].bytes, 1..3);
        assert!(parse_now(&mut editor));
        let reparsed = editor.highlights(view, 0..1);
        assert!(!Arc::ptr_eq(&edited, &reparsed));
        assert_eq!(reparsed[0].highlight.name(), "function.call");
    }

    #[test]
    fn each_view_keeps_its_own_highlights_until_it_closes() {
        let (mut editor, _, first) = rust_view("fn a() {}\nfn b() {}\nfn c() {}\n");
        assert!(parse_now(&mut editor));
        let second = editor
            .split_view(Axis::Vertical)
            .unwrap_or_else(|err| panic!("{err}"));
        let top = editor.highlights(first, 0..1);
        let below = editor.highlights(second, 1..3);
        assert!(Arc::ptr_eq(&top, &editor.highlights(first, 0..1)));
        assert!(Arc::ptr_eq(&below, &editor.highlights(second, 1..3)));
        assert_eq!(editor.close_view(second), Ok(()));
        assert!(editor.highlighted.borrow().contains_key(&second));
        let again = editor.highlights(first, 0..2);
        assert!(!Arc::ptr_eq(&top, &again));
        let kept = editor.highlighted.borrow();
        assert_eq!(kept.keys().collect::<Vec<_>>(), [&first]);
    }

    fn edit(editor: &Editor, doc: DocumentId, edit: Edit) -> Transaction {
        let len = editor.document(doc).map_or(0, |doc| doc.text().len_chars());
        let changes = ChangeSet::from_edits(len, [edit]);
        Transaction::new(changes.unwrap_or_else(|err| panic!("{err}")))
    }

    fn line_start(editor: &Editor, doc: DocumentId, line: usize) -> usize {
        editor
            .document(doc)
            .map_or(0, |doc| doc.text().line_to_char(line))
    }

    fn queried(editor: &Editor, doc: DocumentId) -> usize {
        editor.documents[&doc].line_spans.borrow().queried
    }

    fn cached(editor: &Editor, doc: DocumentId) -> Vec<usize> {
        editor.documents[&doc].line_spans.borrow().cached()
    }

    type Step = (&'static str, Box<dyn Fn(&Editor) -> Edit>);

    fn numbered_fns(count: usize) -> String {
        (0..count)
            .map(|n| format!("fn a{n}() {{}}\n"))
            .collect::<Vec<_>>()
            .concat()
    }

    fn assert_fresh(editor: &Editor, doc: DocumentId, view: ViewId, step: &str) {
        let document = &editor.documents[&doc];
        let Some(syntax) = document.syntax() else {
            panic!("no syntax");
        };
        let expected = highlight_lines(syntax, document.text(), 0..40);
        assert_eq!(&*editor.highlights(view, 0..40), &expected[..], "{step}");
    }

    #[test]
    fn kept_line_highlights_match_a_fresh_query_through_edits_and_parses() {
        let source = "/// Doc.\nfn a() {\n    let s = \"x\ny\";\n    /* c */ 1\n}\n\n#[derive(Debug)]\nstruct S { x: i32 }\n";
        let (mut editor, doc, view) = rust_view(source);
        assert!(parse_now(&mut editor));
        assert_fresh(&editor, doc, view, "parsed");
        let steps: Vec<Step> = vec![
            (
                "typed char",
                Box::new(move |e| Edit::insert(line_start(e, doc, 1) + 4, "b")),
            ),
            (
                "new line",
                Box::new(move |e| Edit::insert(line_start(e, doc, 2), "\n")),
            ),
            (
                "joined lines",
                Box::new(move |e| Edit::delete(line_start(e, doc, 3) - 1, line_start(e, doc, 3))),
            ),
            (
                "multi-line delete",
                Box::new(move |e| {
                    Edit::delete(line_start(e, doc, 4) + 2, line_start(e, doc, 7) + 3)
                }),
            ),
            (
                "opened comment",
                Box::new(move |e| Edit::insert(line_start(e, doc, 1), "/*")),
            ),
            (
                "opened string",
                Box::new(move |e| Edit::insert(line_start(e, doc, 0), "\"")),
            ),
        ];
        for (step, make) in &steps {
            let tx = edit(&editor, doc, make(&editor));
            assert_eq!(editor.apply(view, &tx, Instant::now()), Ok(()), "{step}");
            assert_fresh(&editor, doc, view, step);
            assert!(parse_now(&mut editor), "{step}");
            assert_fresh(&editor, doc, view, &format!("{step}, parsed"));
        }
        while editor.undo(view) == Ok(true) {
            assert_fresh(&editor, doc, view, "undo");
            assert!(parse_now(&mut editor));
            assert_fresh(&editor, doc, view, "undo, parsed");
        }
        assert_eq!(text(&editor, doc), source);
        while editor.redo(view) == Ok(true) {
            assert_fresh(&editor, doc, view, "redo");
        }
        assert!(parse_now(&mut editor));
        assert_fresh(&editor, doc, view, "redo, parsed");
    }

    #[test]
    fn kept_line_highlights_match_a_fresh_query_with_injected_layers() {
        let source = "<p>\n<?php echo 1; ?>\n<script>\nlet a = \"x\";\nf(a);\n</script>\n<style>\n.b { c: d; }\n</style>\n</p>\n";
        let mut editor = Editor::new();
        let doc = editor.open_document(Rope::from_str(source), Some(PathBuf::from("/a/page.php")));
        let view = editor.open_view(doc).unwrap_or_else(|err| panic!("{err}"));
        assert!(parse_now(&mut editor));
        assert_fresh(&editor, doc, view, "parsed");
        let script = source.find("<script>").unwrap_or_default();
        let steps: Vec<Step> = vec![
            (
                "typed in the script",
                Box::new(move |e| Edit::insert(line_start(e, doc, 3) + 9, "y")),
            ),
            (
                "opened a string in the script",
                Box::new(move |e| Edit::insert(line_start(e, doc, 4), "\"")),
            ),
            (
                "typed before the script",
                Box::new(move |e| Edit::insert(line_start(e, doc, 1), "<b>")),
            ),
            (
                "removed the script tag",
                Box::new(move |_| Edit::delete(script + 3, script + 3 + "<script>".len())),
            ),
            (
                "typed in the style",
                Box::new(move |e| Edit::insert(line_start(e, doc, 7) + 3, "x")),
            ),
        ];
        for (step, make) in &steps {
            let tx = edit(&editor, doc, make(&editor));
            assert_eq!(editor.apply(view, &tx, Instant::now()), Ok(()), "{step}");
            assert!(parse_now(&mut editor), "{step}");
            assert_fresh(&editor, doc, view, &format!("{step}, parsed"));
        }
        while editor.undo(view) == Ok(true) {
            assert!(parse_now(&mut editor));
            assert_fresh(&editor, doc, view, "undo, parsed");
        }
        assert_eq!(text(&editor, doc), source);
    }

    #[test]
    fn injected_languages_resolve_through_the_language_table() {
        let mut editor = Editor::new();
        let names = editor.language_names();
        assert_eq!(names.grammar("javascript"), Some(Grammar::Javascript));
        assert_eq!(names.grammar("htm"), Some(Grammar::Html));
        assert_eq!(names.grammar("typescriptreact"), Some(Grammar::Tsx));
        let user = Languages::parse(
            "[[language]]\nname = \"css\"\ngrammar = \"scss\"\nfile-types = [\"css\"]\n",
            std::path::Path::new("languages.toml"),
            &querion_syntax::GRAMMARS.map(Grammar::name),
        )
        .unwrap_or_else(|errors| panic!("{errors:?}"));
        editor.set_languages(Languages::builtin().merged(&user));
        assert_eq!(editor.language_names().grammar("css"), Some(Grammar::Scss));
    }

    #[test]
    fn a_typed_char_queries_its_line_only() {
        let source = numbered_fns(50);
        let (mut editor, doc, view) = rust_view(&source);
        assert!(parse_now(&mut editor));
        let _ = editor.highlights(view, 0..50);
        let before = queried(&editor, doc);
        let tx = edit(
            &editor,
            doc,
            Edit::insert(line_start(&editor, doc, 10) + 4, "x"),
        );
        assert_eq!(editor.apply(view, &tx, Instant::now()), Ok(()));
        let _ = editor.highlights(view, 0..50);
        assert_eq!(queried(&editor, doc), before + 1);
        assert!(parse_now(&mut editor));
        assert_fresh(&editor, doc, view, "parsed");
        assert!(queried(&editor, doc) <= before + 2);
    }

    #[test]
    fn split_views_far_apart_keep_their_lines() {
        let source = numbered_fns(300);
        let (mut editor, doc, first) = rust_view(&source);
        assert!(parse_now(&mut editor));
        let second = editor
            .split_view(Axis::Vertical)
            .unwrap_or_else(|err| panic!("{err}"));
        let _ = editor.highlights(first, 0..20);
        let _ = editor.highlights(second, 250..270);
        let before = queried(&editor, doc);
        assert_eq!(before, 40);
        let tx = edit(
            &editor,
            doc,
            Edit::insert(line_start(&editor, doc, 5) + 4, "x"),
        );
        assert_eq!(editor.apply(first, &tx, Instant::now()), Ok(()));
        let _ = editor.highlights(first, 0..20);
        let _ = editor.highlights(second, 250..270);
        assert_eq!(queried(&editor, doc), before + 1);
        let _ = editor.highlights(first, 100..120);
        let kept = cached(&editor, doc);
        assert!(
            kept.iter()
                .all(|line| (80..140).contains(line) || (230..290).contains(line)),
            "{kept:?}"
        );
        assert!(kept.contains(&250) && kept.contains(&100));
    }

    #[test]
    fn a_grammar_change_starts_the_highlights_over() {
        let (mut editor, doc, view) = rust_view("a = 1\n");
        assert!(parse_now(&mut editor));
        let _ = editor.highlights(view, 0..2);
        assert_ne!(cached(&editor, doc), Vec::<usize>::new());
        assert_eq!(editor.set_path(doc, PathBuf::from("/a/x.toml")), Ok(()));
        assert_eq!(cached(&editor, doc), Vec::<usize>::new());
    }

    #[test]
    fn writing_to_a_new_path_switches_the_grammar() {
        let (mut editor, doc, _) = rust_view("a = 1\n");
        assert!(parse_now(&mut editor));
        assert_eq!(editor.set_path(doc, PathBuf::from("/a/x.toml")), Ok(()));
        assert_eq!(grammar(&editor, doc), Some(Grammar::Toml));
        let asked = parses(&mut editor);
        let [(_, 0, Grammar::Toml, _, None)] = asked.as_slice() else {
            panic!("{asked:?}");
        };
    }

    #[test]
    fn highlights_skip_long_lines_and_lines_past_the_end() {
        let long = format!("// {}\n", "x".repeat(HIGHLIGHT_LINE_LIMIT));
        let (mut editor, _, view) = rust_view(&format!("fn a() {{}}\n{long}// c\n"));
        assert_eq!(editor.highlights(view, 0..3).len(), 0);
        assert!(parse_now(&mut editor));
        let spans: Vec<(usize, &str)> = editor
            .highlights(view, 0..9)
            .iter()
            .map(|span| (span.bytes.start, span.highlight.name()))
            .collect();
        let third = 10 + long.len();
        assert_eq!(
            spans,
            [
                (0, "keyword"),
                (3, "function"),
                (4, "punctuation.bracket"),
                (7, "punctuation.bracket"),
                (third, "comment"),
            ]
        );
        assert_eq!(editor.highlights(ViewId(99), 0..3).len(), 0);
    }

    fn named(root: &str, home: Option<&str>) -> Option<String> {
        let mut editor = Editor::new();
        editor.set_home(home.map(PathBuf::from));
        editor.set_directories(PathBuf::from(root), PathBuf::from(root));
        editor.project_name()
    }

    #[test]
    fn project_name_is_the_last_component_of_the_root() {
        assert_eq!(
            named("/p/querion", Some("/home/u")),
            Some("querion".to_owned())
        );
        assert_eq!(
            named("/home/u/code/querion/", Some("/home/u")),
            Some("querion".to_owned())
        );
        assert_eq!(named("/p/querion", None), Some("querion".to_owned()));
    }

    #[test]
    fn project_name_is_none_for_no_project() {
        assert_eq!(named("", Some("/home/u")), None);
        assert_eq!(named("/", Some("/home/u")), None);
        assert_eq!(named("/home/u", Some("/home/u")), None);
        assert_eq!(named("/home/u/", Some("/home/u")), None);
        assert_eq!(named("/", None), None);
        assert_eq!(named("/home/u", None), Some("u".to_owned()));
    }

    #[test]
    fn project_name_is_lossy_utf8() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let mut editor = Editor::new();
        let root = Path::new("/p").join(OsStr::from_bytes(b"gl\xffph"));
        editor.set_directories(root.clone(), root);
        assert_eq!(editor.project_name(), Some("gl\u{fffd}ph".to_owned()));
    }

    #[test]
    fn project_name_of_a_remote_querion_leaves_out_the_hosts_home() {
        let target =
            querion_remote::Target::parse(b"ssh://host/~").unwrap_or_else(|err| panic!("{err}"));
        let mut editor = Editor::new();
        editor.set_home(Some(PathBuf::from("/home/local")));
        editor.set_remote(Some(&target));
        editor.set_remote_home(Some(PathBuf::from("/home/far")));
        editor.set_directories(PathBuf::from("/home/far"), PathBuf::from("/home/far"));
        assert_eq!(editor.project_name(), None);
        editor.set_directories(PathBuf::from("/home/local"), PathBuf::from("/home/local"));
        assert_eq!(editor.project_name(), Some("local".to_owned()));
    }
}
