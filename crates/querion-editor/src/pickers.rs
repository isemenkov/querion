//! The pickers the editor opens: their items per kind, the actions on
//! their rows, the preview of the selected row, resuming the last one,
//! query histories and the visits that put recent files first.

use std::collections::{BTreeMap, VecDeque};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::command::Invocation;
use crate::cursor;
use crate::document::{Document, DocumentId};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::explorer::Explorer;
use crate::frecency::{self, Frecency};
use crate::git_tree::ChangeTree;
use crate::input::{KeyPress, has_command_modifier, printable};
use crate::jump::{Spot, Where};
use crate::layout::Axis;
use crate::mode::Mode;
use crate::picker::{
    ActionId, Cache, Cell, CellStyle, CommandEntry, Item, Items, Kept, KeyResult, Marks, Picker,
    PickerId, PickerKind, Prefix, Preview, PreviewBody, PreviewFile, PreviewPane, Ranked, RefsMode,
    Run, Target, clamp_scroll, first_hunk, top, wants_colors,
};
use crate::prompt::{self, HISTORY_LEN, Prompt, PromptKind};
use crate::request::{Place, ProjectOpen, Request};
use crate::session::RECENT_COMMANDS;
use crate::typed::{self, ArgKind};

/// Chars of a line shown in a spot's row.
const SPOT_TEXT_CHARS: usize = 120;
/// The smallest part a split of several rows may leave.
const MIN_SPLIT_ROWS: usize = 2;
const MIN_SPLIT_COLUMNS: usize = 10;

fn system_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// What the editor keeps about pickers beside the open one.
#[derive(Debug)]
pub(crate) struct PickerState {
    /// Whether the preview is shown: `picker-preview`, toggled by `A-p`.
    pub(crate) preview_on: bool,
    /// The rows of the preview pane when the box has room for it.
    pub(crate) preview_rows: Option<usize>,
    pub(crate) cache: Cache,
    /// The closed file whose preview was asked for last, which preview of
    /// it, and the generation it was asked with.
    asked: Option<(PathBuf, Kept, u64)>,
    /// The kept closed file whose colors were asked for last, which
    /// preview of it, and the generation they were asked with.
    coloring: Option<(PathBuf, Kept, u64)>,
    generation: u64,
    last: Option<Resume>,
    /// The accepted queries of each kind, oldest first.
    pub(crate) history: BTreeMap<String, VecDeque<String>>,
    pub(crate) frecency: Frecency,
    /// The path of the focused document counted last.
    visited: Option<PathBuf>,
    /// Unix seconds now.
    pub(crate) clock: fn() -> u64,
    pub(crate) symbols: crate::symbols::SymbolState,
    pub(crate) grep: crate::grep::GrepState,
}

impl Default for PickerState {
    fn default() -> Self {
        Self {
            preview_on: true,
            preview_rows: None,
            cache: Cache::default(),
            asked: None,
            coloring: None,
            generation: 0,
            last: None,
            history: BTreeMap::new(),
            frecency: Frecency::default(),
            visited: None,
            clock: system_now,
            symbols: crate::symbols::SymbolState::default(),
            grep: crate::grep::GrepState::default(),
        }
    }
}

impl PickerState {
    /// Emptied for another project; the preview toggle, the queries, the
    /// file visits and the generation stay.
    pub(crate) fn leave(&mut self) {
        self.cache = Cache::default();
        self.asked = None;
        self.coloring = None;
        self.last = None;
        self.visited = None;
        self.symbols = crate::symbols::SymbolState::default();
        self.grep.leave();
    }
}

/// A closed picker, to open again as it was.
#[derive(Debug, Clone)]
struct Resume {
    kind: PickerKind,
    query: String,
    cursor: usize,
    selected: Option<Target>,
    scroll: usize,
    marks: Vec<Target>,
    preview_scroll: isize,
    items: Items,
    /// The name path of the outline's selected symbol.
    symbol: Option<Vec<String>>,
    prefix: Option<Prefix>,
    /// The commit files picker's tree.
    changes: Option<ChangeTree>,
}

impl Editor {
    /// The picker drawn over the panes, if one is open.
    #[must_use]
    pub const fn picker(&self) -> Option<&Picker> {
        self.window.picker.as_ref()
    }

    /// Whether `picker-preview` shows the preview; `A-p` toggles it for
    /// the run.
    pub fn set_picker_preview(&mut self, on: bool) {
        self.pickers.preview_on = on;
    }

    /// Unix seconds now, for the visits of files; the system clock
    /// unless set.
    pub fn set_wall_clock(&mut self, clock: fn() -> u64) {
        self.pickers.clock = clock;
    }

    /// Opens a picker in place of any open prompt; nothing in insert mode.
    pub(crate) fn open_picker(
        &mut self,
        kind: PickerKind,
        items: Items,
        walking: bool,
    ) -> Option<PickerId> {
        self.open_picker_with(|id| Picker::new(id, kind, items, walking))
    }

    /// As `open_picker`, the picker made by `make` with its id.
    pub(crate) fn open_picker_with(
        &mut self,
        make: impl FnOnce(PickerId) -> Picker,
    ) -> Option<PickerId> {
        if self.window.mode == Mode::Insert {
            return None;
        }
        if self.window.prompt.is_some() {
            self.displace_question();
            self.window.prompt = None;
            self.end_preview();
        }
        if self.window.picker.is_some() {
            self.take_picker();
        }
        self.close_explorer_for_overlay();
        let id = PickerId(self.next_picker);
        self.next_picker += 1;
        let mut picker = make(id);
        picker.set_height(self.window.picker_height);
        self.window.picker = Some(picker);
        self.window.message = None;
        self.window.pending.clear();
        Some(id)
    }

    /// Closes the picker, keeping it to resume; the outline puts the
    /// view back where it was.
    pub(crate) fn take_picker(&mut self) -> Option<Picker> {
        let picker = self.window.picker.take()?;
        if let PickerKind::Grep { .. } = picker.kind() {
            self.requests.push(Request::CancelGrep {
                picker: picker.id(),
            });
        }
        self.forget_previews();
        let symbol = self.close_outline(&picker);
        self.close_status(&picker);
        self.close_commit_files(&picker);
        let changes = matches!(picker.kind(), PickerKind::CommitFiles { .. })
            .then(|| picker.changes().cloned())
            .flatten();
        self.pickers.last = Some(Resume {
            kind: picker.kind().clone(),
            query: picker.query().to_owned(),
            cursor: picker.cursor(),
            selected: picker.target().cloned(),
            scroll: picker.scroll(),
            marks: picker.marked_targets(),
            preview_scroll: picker.preview_scroll(),
            items: picker.items().clone(),
            symbol,
            prefix: picker.prefix(),
            changes,
        });
        Some(picker)
    }

    /// Drops the kept previews and the answers awaited, so they are read
    /// again.
    pub(crate) fn forget_previews(&mut self) {
        self.pickers.cache.clear();
        self.pickers.asked = None;
        self.pickers.coloring = None;
    }

    /// Forgets the rankings and preview the active window asked for and
    /// has not taken, so its next requests ask again: another window's
    /// newer job may have taken their place.
    pub(crate) fn ask_again(&mut self) {
        if let Some(picker) = &mut self.window.picker {
            picker.ask_again();
        }
        if let Some(explorer) = &mut self.window.explorer {
            explorer.ask_again();
        }
        self.pickers.asked = None;
        self.pickers.coloring = None;
    }

    pub fn close_picker(&mut self) {
        self.take_picker();
        self.open_offer();
    }

    /// A picker of the files under the project root, listed by the
    /// binary.
    pub(crate) fn file_picker(&mut self) {
        let root = self.project_root.clone();
        let kind = PickerKind::Files { root: root.clone() };
        if let Some(picker) = self.open_picker(kind, Items::default(), true) {
            self.requests.push(Request::ListFiles { picker, root });
        }
    }

    /// Lists the file picker that waited until the directories of a
    /// remote Querion were known.
    pub(crate) fn list_placed_picker(&mut self) {
        let root = self.project_root.clone();
        if let Some(picker) = &mut self.window.picker
            && picker.set_files_root(&root)
        {
            let picker = picker.id();
            self.requests.push(Request::ListFiles { picker, root });
        }
    }

    /// Ends the file picker's wait for a root that will not be known.
    pub(crate) fn fail_placed_picker(&mut self, message: &str) {
        if let Some(picker) = &self.window.picker
            && matches!(picker.kind(), PickerKind::Files { .. })
            && picker.walking()
        {
            let id = picker.id();
            self.picker_error_here(id, message);
        }
    }

    /// A picker of the open documents, the most recently shown first.
    pub(crate) fn buffer_picker(&mut self) {
        let items = self.buffer_items();
        self.open_picker(PickerKind::Buffers, items, false);
    }

    fn buffer_items(&self) -> Items {
        let mut documents: Vec<(&DocumentId, &Document)> = self.documents.iter().collect();
        documents.sort_by_key(|(id, doc)| (std::cmp::Reverse(doc.shown), **id));
        documents
            .into_iter()
            .map(|(&id, doc)| Item::new(self.buffer_cells(doc), Target::Document(id)))
            .collect()
    }

    /// Its name, `[+]` when modified, its errors and warnings counted.
    fn buffer_cells(&self, doc: &Document) -> [Cell; 5] {
        let count = |severity| {
            doc.diagnostics()
                .iter()
                .filter(|diagnostic| diagnostic.severity == severity)
                .count()
        };
        let counted = |letter: char, n: usize, style| {
            let text = if n == 0 {
                String::new()
            } else {
                format!("{letter}{n}")
            };
            Cell::styled(text, style)
        };
        let modified = if doc.is_modified() { "[+]" } else { "" };
        let name = self.document_name(doc);
        [
            Cell::file_icon(&name),
            Cell::matched(name),
            Cell::styled(modified, CellStyle::Modified),
            counted('E', count(crate::Severity::Error), CellStyle::Error),
            counted('W', count(crate::Severity::Warning), CellStyle::Warning),
        ]
    }

    /// The command palette: every registered command in name order with
    /// the keys bound to it in the current mode, then every `:` command
    /// with its aliases; while the query is empty the ones run from it
    /// come first, newest first. The chosen one gets `count` and
    /// `register`.
    pub(crate) fn command_palette(&mut self, count: Option<NonZeroUsize>, register: Option<char>) {
        if self.window.mode == Mode::Insert {
            return;
        }
        let (items, front) = self.command_items();
        if self
            .open_picker(PickerKind::Commands { count, register }, items, false)
            .is_some()
            && let Some(picker) = &mut self.window.picker
        {
            picker.set_front(front);
        }
    }

    fn command_items(&self) -> (Items, Vec<usize>) {
        let mut bound: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
        for (keys, name) in self.keymap.bindings(self.window.mode) {
            bound.entry(name).or_default().push(keys.to_string());
        }
        for (keys, name) in self.keymap.git_log_bindings() {
            bound
                .entry(name)
                .or_default()
                .push(format!("{keys} (git log)"));
        }
        for (keys, name) in self.keymap.grid_bindings() {
            bound
                .entry(name)
                .or_default()
                .push(format!("{keys} (result)"));
        }
        let row = |name: String, entry: CommandEntry| {
            Item::new(
                [
                    Cell::matched(name),
                    Cell::styled(entry.keys.as_str(), CellStyle::Dim),
                    Cell::styled(entry.doc, CellStyle::Dim),
                ],
                Target::Command(entry),
            )
        };
        let registered = self
            .registry
            .iter()
            .filter(|command| self.command_on(command.name))
            .map(|command| {
                row(
                    command.name.to_owned(),
                    CommandEntry {
                        run: Run::Registered(command.name),
                        keys: bound
                            .get(command.name)
                            .map_or_default(|keys| keys.join(", ")),
                        doc: command.doc,
                    },
                )
            });
        let typed = typed::typed_commands()
            .iter()
            .filter(|command| self.command_on(command.name))
            .map(|command| {
                row(
                    format!(":{}", command.name),
                    CommandEntry {
                        run: Run::Typed {
                            name: command.name,
                            needs_argument: matches!(command.args, ArgKind::Required(_)),
                        },
                        keys: command
                            .aliases
                            .iter()
                            .map(|alias| format!(":{alias}"))
                            .collect::<Vec<_>>()
                            .join(", "),
                        doc: command.doc,
                    },
                )
            });
        let items: Vec<Item> = registered.chain(typed).collect();
        let front = self
            .recent_commands
            .iter()
            .filter_map(|recent| {
                items
                    .iter()
                    .position(|item| *item.cells[0].text == **recent)
            })
            .collect();
        (items.into_iter().collect(), front)
    }

    /// The place `<name>:<line>:<column>` and the line's text of the
    /// primary cursor, one-based; the place alone in a closed document.
    fn spot_cells(&self, spot: &Spot) -> [Cell; 3] {
        let (icon, place, line) = match &spot.at {
            Where::Open(id) => {
                let Some(doc) = self.documents.get(id) else {
                    return [
                        Cell::file_icon(""),
                        Cell::matched(""),
                        Cell::new("", CellStyle::Dim, true),
                    ];
                };
                let text = doc.rope.slice(..);
                let pos = cursor::cursor_position(text, spot.selection.primary());
                let line = text.char_to_line(pos);
                let column = cursor::grapheme_column(text, pos);
                let shown: String = text.line(line).chars().take(SPOT_TEXT_CHARS).collect();
                let name = self.document_name(doc);
                (
                    Cell::file_icon(&name),
                    format!("{name}:{}:{}", line + 1, column + 1),
                    shown.trim().to_owned(),
                )
            }
            Where::Closed { path, line, column } => {
                let name = self.relative(path);
                (
                    Cell::file_icon(&name),
                    format!("{name}:{}:{}", line + 1, column + 1),
                    String::new(),
                )
            }
        };
        [
            icon,
            Cell::matched(place),
            Cell::new(line, CellStyle::Dim, true),
        ]
    }

    /// A picker of the focused view's jump list, the newest first.
    pub(crate) fn jump_picker(&mut self) {
        let items = self.jump_items();
        self.open_picker(PickerKind::Jumps, items, false);
    }

    fn jump_items(&self) -> Items {
        self.focused_view()
            .jumps
            .entries()
            .iter()
            .rev()
            .map(|spot| Item::new(self.spot_cells(spot), Target::Spot(spot.clone())))
            .collect()
    }

    /// A picker of the set marks, `a`–`z` then `A`–`Z`.
    pub(crate) fn marks_picker(&mut self) {
        let items = self.mark_items();
        self.open_picker(PickerKind::Marks, items, false);
    }

    fn mark_items(&self) -> Items {
        self.marks
            .iter()
            .map(|(name, spot)| {
                let [icon, place, line] = self.spot_cells(spot);
                Item::new(
                    [
                        Cell::styled(name.to_string(), CellStyle::Mark),
                        icon,
                        place,
                        line,
                    ],
                    Target::Mark {
                        name,
                        spot: spot.clone(),
                    },
                )
            })
            .collect()
    }

    /// A picker of the recent projects, newest first, without the
    /// current one and those gone when the list was read.
    pub(crate) fn project_picker(&mut self) {
        let items = self.project_items();
        self.open_picker(PickerKind::Projects, items, false);
    }

    fn project_items(&self) -> Items {
        self.shown_projects()
            .into_iter()
            .map(|at| {
                let icon = if at.is_remote() {
                    Cell::styled("", CellStyle::Remote)
                } else {
                    Cell::styled("", CellStyle::Normal)
                };
                Item::new(
                    [icon, Cell::matched(self.project_label(&at))],
                    Target::Project(at),
                )
            })
            .collect()
    }

    /// The kind's items built again, with the rows to show first; `None`
    /// for kinds whose items come from elsewhere.
    fn rebuilt(&self, kind: &PickerKind) -> Option<(Items, Vec<usize>)> {
        match kind {
            PickerKind::Buffers => Some((self.buffer_items(), Vec::new())),
            PickerKind::Commands { .. } => Some(self.command_items()),
            PickerKind::Jumps => Some((self.jump_items(), Vec::new())),
            PickerKind::Marks => Some((self.mark_items(), Vec::new())),
            PickerKind::Projects => Some((self.project_items(), Vec::new())),
            PickerKind::Files { .. }
            | PickerKind::Locations { .. }
            | PickerKind::CodeActions
            | PickerKind::Refs { .. }
            | PickerKind::GitStatus { .. }
            | PickerKind::Remotes { .. }
            | PickerKind::Symbols { .. }
            | PickerKind::WorkspaceSymbols { .. }
            | PickerKind::Grep { .. }
            | PickerKind::Line { .. }
            | PickerKind::Prefixes
            | PickerKind::Passwords
            | PickerKind::Containers { .. }
            | PickerKind::ExportFormat
            | PickerKind::CommitFiles { .. } => None,
            PickerKind::Connections { all, .. } => Some((self.connection_rows(*all), Vec::new())),
            PickerKind::Bind => Some((self.connection_items(true), Vec::new())),
            PickerKind::ConnectionForm { .. } => Some((self.form_items(), Vec::new())),
            PickerKind::ServerMessages => Some((self.server_message_items(), Vec::new())),
        }
    }

    /// Opens the last closed picker again with its query, selection,
    /// scroll, marks and preview scroll, its items listed again; places a
    /// language server named and the files of a commit (their tree and
    /// folds) are kept as they were. Code actions are not
    /// resumed: their edits are for the text they were asked for; nor are
    /// remotes, which belong to one push, passwords, which may be gone,
    /// and connections, whose states change.
    pub(crate) fn resume_picker(&mut self) {
        let Some(resume) = self.pickers.last.clone() else {
            self.set_message("nothing to resume");
            return;
        };
        let opened = match &resume.kind {
            PickerKind::CodeActions
            | PickerKind::Remotes { .. }
            | PickerKind::Passwords
            | PickerKind::Containers { .. }
            | PickerKind::ExportFormat
            | PickerKind::Connections { .. }
            | PickerKind::Bind
            | PickerKind::ConnectionForm { .. } => {
                self.set_message("nothing to resume");
                return;
            }
            PickerKind::Files { root } => {
                let root = root.clone();
                let id = self.open_picker(resume.kind.clone(), resume.items.clone(), true);
                if let (Some(id), Some(picker)) = (id, &mut self.window.picker) {
                    picker.replace_on_next_chunk();
                    self.requests.push(Request::ListFiles { picker: id, root });
                }
                id
            }
            PickerKind::Locations { .. } => {
                self.open_picker(resume.kind.clone(), resume.items.clone(), false)
            }
            PickerKind::CommitFiles { .. } => resume
                .changes
                .clone()
                .and_then(|tree| self.open_commit_tree(resume.kind.clone(), tree)),
            PickerKind::GitStatus { root } => {
                let root = root.clone();
                self.resume_git_status(&root)
            }
            PickerKind::Commands { count, register } => {
                self.command_palette(*count, *register);
                self.window.picker.as_ref().map(Picker::id)
            }
            PickerKind::Refs {
                mode: RefsMode::Switch { root, commit },
            } => {
                let (root, commit) = (root.clone(), commit.clone());
                self.resume_switch_picker(root, commit)
            }
            PickerKind::Refs { mode } => {
                let filter = *mode == RefsMode::Filter;
                self.resume_refs_picker(filter)
                    .then(|| self.window.picker.as_ref().map(Picker::id))
                    .flatten()
            }
            PickerKind::ServerMessages => {
                self.open_server_messages();
                self.window.picker.as_ref().map(Picker::id)
            }
            PickerKind::Buffers | PickerKind::Jumps | PickerKind::Marks | PickerKind::Projects => {
                let items = self
                    .rebuilt(&resume.kind)
                    .map_or_default(|(items, _)| items);
                self.open_picker(resume.kind.clone(), items, false)
            }
            PickerKind::Symbols { .. } => {
                self.open_outline(resume.symbol.clone(), &resume.query, resume.cursor);
                self.resumed_prefix(resume.prefix);
                return;
            }
            PickerKind::WorkspaceSymbols { .. } => {
                self.open_workspace_symbols(&resume.query, resume.cursor);
                self.resumed_prefix(resume.prefix);
                return;
            }
            PickerKind::Grep { .. } => {
                self.resume_grep(resume.kind.clone(), &resume.query, resume.cursor)
            }
            PickerKind::Line { .. } => {
                self.line_picker(&resume.query, resume.cursor);
                self.resumed_prefix(resume.prefix);
                return;
            }
            PickerKind::Prefixes => {
                self.prefix_picker(&resume.query, resume.cursor);
                self.window.picker.as_ref().map(Picker::id)
            }
        };
        if opened.is_none() {
            return;
        }
        self.resumed_prefix(resume.prefix);
        if let Some(picker) = &mut self.window.picker {
            picker.set_query(&resume.query, resume.cursor);
            picker.restore(resume.selected, resume.marks);
            picker.set_scroll(resume.scroll);
            picker.set_preview_scroll(resume.preview_scroll);
        }
    }

    /// Gives the resumed picker the prefix it was opened with.
    fn resumed_prefix(&mut self, prefix: Option<Prefix>) {
        if let Some(picker) = &mut self.window.picker {
            picker.set_prefix(prefix);
        }
    }

    /// The rows the picker shows at once and the preview pane's rows when
    /// the box has room for one, from the layout; the list scrolls to keep
    /// the selected row among them. True when a preview is to be read
    /// now.
    pub fn set_picker_room(&mut self, rows: usize, preview: Option<usize>) -> bool {
        self.window.picker_height = rows;
        self.pickers.preview_rows = preview;
        if let Some(picker) = &mut self.window.picker {
            picker.set_height(rows);
        }
        if let Some(explorer) = &mut self.window.explorer {
            explorer.set_room(rows);
        }
        let before = self.requests.len();
        self.queue_preview();
        self.requests.len() > before
    }

    fn open_picker_id(&self, picker: PickerId) -> Option<&Picker> {
        self.window
            .picker
            .as_ref()
            .filter(|open| open.id() == picker)
    }

    /// Files listed for `Request::ListFiles`, as paths relative to the
    /// root, appended to the open picker if it is `picker`; `done` once
    /// the listing ended. Files visited often and lately come first while
    /// the query is empty, the focused document's last. True when taken.
    pub(crate) fn picker_items_here(
        &mut self,
        picker: PickerId,
        labels: Vec<String>,
        done: bool,
    ) -> bool {
        let Some(PickerKind::Files { root }) = self.open_picker_id(picker).map(Picker::kind) else {
            return self.explorer_files(picker, labels, done);
        };
        let now = (self.pickers.clock)();
        let current = self.focused_document().path().map(Path::to_path_buf);
        let mut scores = Vec::new();
        let items: Vec<Item> = labels
            .into_iter()
            .map(|label| {
                let path = root.join(&label);
                let score = self.pickers.frecency.score(&path, now);
                scores.push((score, current.as_deref() == Some(path.as_path())));
                let mut item = Item::new(
                    [Cell::file_icon(&label), Cell::matched(label)],
                    Target::Path(path),
                );
                item.bonus = frecency::bonus(score);
                item
            })
            .collect();
        if let Some(open) = &mut self.window.picker {
            let start = open.append(items, done);
            for (n, (score, current)) in scores.into_iter().enumerate() {
                if current {
                    open.set_last(start + n);
                } else if score > 0.0 {
                    open.add_front(start + n, score);
                }
            }
        }
        true
    }

    /// The listing for `picker` failed; what it listed stays. True when
    /// `picker` is open.
    pub(crate) fn picker_error_here(&mut self, picker: PickerId, message: &str) -> bool {
        if self.open_picker_id(picker).is_none() {
            return self.explorer_files_failed(picker, message);
        }
        if let Some(open) = &mut self.window.picker {
            open.stop_walking();
        }
        self.set_message(format!("cannot list files: {message}"));
        true
    }

    /// The answer to `Request::RankPicker`; taken when `picker` is open
    /// and `generation` is newer than the ranking shown. True when taken.
    pub(crate) fn picker_ranked_here(
        &mut self,
        picker: PickerId,
        generation: u64,
        ranked: Ranked,
    ) -> bool {
        match &mut self.window.picker {
            Some(open) if open.id() == picker => open.take_ranking(generation, ranked),
            _ => self.explorer_ranked(picker, generation, ranked),
        }
    }

    pub(crate) fn queue_ranking(&mut self) {
        let Some(picker) = &mut self.window.picker else {
            return;
        };
        if let Some((generation, query)) = picker.wanted_ranking() {
            self.requests.push(Request::RankPicker {
                picker: picker.id(),
                generation,
                query,
                kind: picker.kind().clone(),
                items: picker.items().clone(),
                narrow: picker.narrow(),
            });
        }
    }

    /// Counts a visit of the focused document's file when it is not the
    /// one counted last. A remote Querion counts none: the history is
    /// shared with local ones, where the same path is another file.
    pub(crate) fn note_visit(&mut self) {
        if self.remote.is_some() {
            return;
        }
        let Some(path) = self.focused_document().path() else {
            return;
        };
        if self.pickers.visited.as_deref() == Some(path) {
            return;
        }
        let path = path.to_path_buf();
        let now = (self.pickers.clock)();
        self.pickers.frecency.visit(&path, now);
        self.pickers.visited = Some(path);
    }

    /// A key while a picker is open; the keymap is not used.
    pub(crate) fn picker_key(&mut self, press: &KeyPress, now: Instant) -> Result<(), EditorError> {
        let Some(picker) = &mut self.window.picker else {
            return Ok(());
        };
        let mut result = picker.key(press.key);
        if result == KeyResult::Other {
            if !has_command_modifier(press.key)
                && let Some(text) = printable(press.text.as_deref())
            {
                picker.insert(text);
                self.switch_typed_prefix();
                return Ok(());
            }
            if let Some(fallback) = press.fallback {
                result = picker.key(fallback);
            }
        }
        match result {
            KeyResult::Grep(key) => self.grep_key(key),
            KeyResult::DropPrefix => self.drop_prefix(),
            KeyResult::Action(id) => return self.picker_action(id, now),
            KeyResult::Close if matches!(picker.kind(), PickerKind::ConnectionForm { .. }) => {
                self.leave_form();
            }
            KeyResult::Close => self.close_picker(),
            KeyResult::TogglePreview => self.pickers.preview_on = !self.pickers.preview_on,
            KeyResult::PreviewLines(lines) => {
                self.scroll_picker_preview(lines);
            }
            KeyResult::PreviewPages(pages) => {
                let rows = self.pickers.preview_rows.unwrap_or(1).max(1);
                let rows = isize::try_from(rows).unwrap_or(isize::MAX);
                self.scroll_picker_preview(pages.saturating_mul(rows));
            }
            KeyResult::History(back) => {
                let name = picker.kind().name();
                let history = self.pickers.history.get(name).cloned().unwrap_or_default();
                picker.browse(&history, back);
                self.switch_typed_prefix();
            }
            KeyResult::File(forward) => {
                let documents = &self.documents;
                picker.jump_run(forward, |a, b| {
                    let file = |target| row_file(documents, target);
                    matches!((file(a), file(b)), (Some(a), Some(b)) if a == b)
                });
            }
            KeyResult::Done => self.switch_typed_prefix(),
            KeyResult::Other => {}
        }
        Ok(())
    }

    /// The targets the action applies to: the marked rows for one of
    /// marked rows when some are marked, else the selected row.
    fn action_targets(&self, marks: Marks) -> Vec<Target> {
        let Some(picker) = &self.window.picker else {
            return Vec::new();
        };
        if marks == Marks::Many && picker.marked_count() > 0 {
            return picker.marked_targets();
        }
        picker.target().cloned().into_iter().collect()
    }

    /// Runs the open picker's action `id` on its rows.
    ///
    /// # Errors
    ///
    /// The command's own error; `NoRoom` for a split of one row.
    fn picker_action(&mut self, id: ActionId, now: Instant) -> Result<(), EditorError> {
        let Some(picker) = &self.window.picker else {
            return Ok(());
        };
        let kind = picker.kind().clone();
        let Some(action) = kind.actions().iter().find(|action| action.id == id) else {
            return Ok(());
        };
        if id == ActionId::SendToList {
            self.send_picker_rows();
            return Ok(());
        }
        let unmarked = picker.marked_count() == 0;
        if self.connections_action(id, &kind) {
            return Ok(());
        }
        if id == ActionId::Accept
            && unmarked
            && let Some(open) = &mut self.window.picker
            && open.toggle_selected_fold()
        {
            return Ok(());
        }
        let targets = self.action_targets(action.marks);
        let Some(picker) = &self.window.picker else {
            return Ok(());
        };
        if targets.is_empty() {
            return Ok(());
        }
        if action.stays_open {
            self.change_rows(id, &targets, now);
            self.rebuild_picker();
            return Ok(());
        }
        let selected = picker.target().cloned();
        let query = history_query(picker);
        if !query.is_empty() {
            let history = self
                .pickers
                .history
                .entry(kind.name().to_owned())
                .or_default();
            prompt::remember(history, &query);
        }
        if let (ActionId::NewWindow, [Target::Project(project)]) = (id, targets.as_slice()) {
            let project = project.clone();
            self.close_picker();
            self.requests.push(Request::OpenProject {
                project,
                how: ProjectOpen::NewWindow,
            });
            return Ok(());
        }
        let place = match id {
            ActionId::Split(axis) => Place::Split {
                from: self.window.focused,
                axis,
            },
            _ => Place::Focused,
        };
        if let PickerKind::GitStatus { .. } = kind {
            return self.open_status_rows(&targets, selected, place);
        }
        if let [target] = targets.as_slice() {
            return self.accept_target(&kind, target.clone(), place, now);
        }
        let first = selected
            .filter(|target| targets.contains(target))
            .unwrap_or_else(|| targets[0].clone());
        self.close_picker();
        if let Place::Split { axis, .. } = place {
            self.open_in_splits(targets, axis);
        } else {
            let rest: Vec<Target> = targets.into_iter().filter(|t| *t != first).collect();
            self.open_target(first, Place::Focused)?;
            for target in rest {
                self.open_target(target, Place::Tab)?;
            }
        }
        self.scroll_to_cursor(self.window.focused);
        Ok(())
    }

    /// Keeps the marked rows in item order, else every matched row in
    /// rank order, in the Locations panel, and closes the picker.
    fn send_picker_rows(&mut self) {
        let Some(picker) = &self.window.picker else {
            return;
        };
        let title = match picker.kind() {
            PickerKind::Locations { title } => *title,
            PickerKind::Jumps => "jumps",
            PickerKind::Marks => "marks",
            PickerKind::Grep { .. } => "grep",
            _ => "locations",
        };
        let kept = |item: &Item| {
            let text = item.cells.last().map(|cell| cell.text.to_string());
            (item.target.clone(), text.unwrap_or_default())
        };
        let rows: Vec<(Target, String)> = if picker.marked_count() > 0 {
            picker.marked_items().map(kept).collect()
        } else {
            (0..picker.len())
                .filter_map(|n| picker.row(n))
                .map(|(item, _)| kept(item))
                .collect()
        };
        let query = history_query(picker);
        let name = picker.kind().name().to_owned();
        if !query.is_empty() {
            prompt::remember(self.pickers.history.entry(name).or_default(), &query);
        }
        self.close_picker();
        self.send_to_locations(title, rows);
    }

    /// Each target in a new split off the focused view while there is
    /// room, the rest as tabs.
    pub(crate) fn open_in_splits(&mut self, targets: Vec<Target>, axis: Axis) {
        let from = self.window.focused;
        let fit = self.splits_fitting(from, axis).min(targets.len());
        let over = targets.len() - fit;
        for (n, target) in targets.into_iter().enumerate() {
            let place = if n < fit {
                Place::Split { from, axis }
            } else {
                Place::Tab
            };
            if let Err(err) = self.open_target(target, place) {
                self.set_message(err.to_string());
            }
        }
        if over > 0 {
            let splits = if over == 1 { "split" } else { "splits" };
            self.set_message(format!("no room for {over} more {splits}; opened as tabs"));
        }
    }

    /// How many splits along `axis` `view` takes, each leaving the parts
    /// big enough to read; all of them while its size is not known.
    fn splits_fitting(&self, view: crate::view::ViewId, axis: Axis) -> usize {
        let Some(view) = self.views.get(&view) else {
            return usize::MAX;
        };
        let (size, least) = match axis {
            Axis::Horizontal => (view.height, MIN_SPLIT_ROWS),
            Axis::Vertical => (view.width, MIN_SPLIT_COLUMNS),
        };
        if size == 0 {
            return usize::MAX;
        }
        size / (2 * least)
    }

    /// Opens a path, document or spot at `place`.
    ///
    /// # Errors
    ///
    /// `NoRoom` for a split.
    pub(crate) fn open_target(&mut self, target: Target, place: Place) -> Result<(), EditorError> {
        match target {
            Target::Path(path) => self.open_path(path, place),
            Target::Document(id) => match self.show_document_at(id, place) {
                Err(EditorError::UnknownDocument(_)) => {
                    self.set_message("buffer closed");
                    Ok(())
                }
                result => result,
            },
            Target::Spot(spot) | Target::Mark { spot, .. } | Target::Symbol { spot, .. } => {
                self.open_spot(spot, place)
            }
            Target::Command(_)
            | Target::Project(_)
            | Target::Action { .. }
            | Target::Ref { .. }
            | Target::AllRefs
            | Target::Remote(_)
            | Target::Change { .. }
            | Target::Prefix(_)
            | Target::ServerMessage { .. }
            | Target::Password(_)
            | Target::Connection(_)
            | Target::NewConnection
            | Target::Container(_)
            | Target::ExportFormat(_)
            | Target::FormField(_)
            | Target::CommitFile(_)
            | Target::CommitDir { .. } => Ok(()),
        }
    }

    /// Goes to `spot` at `place`, pushing a jump; as a tab its document
    /// is opened in no view.
    pub(crate) fn open_spot(&mut self, spot: Spot, place: Place) -> Result<(), EditorError> {
        match place {
            Place::Tab => {
                if let Where::Closed { path, .. } = spot.at {
                    return self.open_path(path, Place::Tab);
                }
                return Ok(());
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
            }
            Place::Focused | Place::Restored | Place::Hidden => {}
        }
        self.push_jump(self.window.focused);
        self.go_to_spot(spot)
    }

    /// Opens one row's target at `place`, or runs its command, and closes
    /// the picker.
    ///
    /// # Errors
    ///
    /// The command's own error; `NoRoom` for a split.
    fn accept_target(
        &mut self,
        kind: &PickerKind,
        target: Target,
        place: Place,
        now: Instant,
    ) -> Result<(), EditorError> {
        match target {
            Target::Command(entry) => return self.accept_command(kind, entry.run, now),
            Target::Project(project) => {
                self.close_picker();
                self.requests.push(Request::OpenProject {
                    project,
                    how: ProjectOpen::Switch,
                });
                return Ok(());
            }
            Target::Action {
                seq,
                index,
                disabled,
            } => {
                self.close_picker();
                self.choose_action(seq, index, disabled);
                return Ok(());
            }
            Target::Remote(remote) => {
                self.close_picker();
                self.push_to_remote(kind, remote);
                return Ok(());
            }
            Target::Password(item) => {
                self.close_picker();
                self.ask_to_forget(item);
                return Ok(());
            }
            target @ (Target::Connection(_) | Target::Container(_)) => {
                self.database_target(kind, target);
                return Ok(());
            }
            Target::ExportFormat(format) => {
                self.export_format_chosen(format);
                return Ok(());
            }
            target @ (Target::NewConnection | Target::FormField(_)) => {
                self.form_target(&target);
                return Ok(());
            }
            Target::Prefix(prefix) => {
                self.open_prefix(prefix, "", 0);
                return Ok(());
            }
            Target::ServerMessage { text, .. } => {
                self.close_picker();
                self.copy_server_message(&text);
                return Ok(());
            }
            Target::Change { .. } | Target::CommitDir { .. } => return Ok(()),
            Target::CommitFile(file) => {
                self.close_picker();
                self.open_commit_file(*file);
                return Ok(());
            }
            target @ (Target::Ref { .. } | Target::AllRefs) => {
                self.close_picker();
                match kind {
                    PickerKind::Refs {
                        mode: RefsMode::Switch { root, .. },
                    } => self.switch_to(root.clone(), &target),
                    PickerKind::Refs { mode } => {
                        self.accept_ref(&target, *mode == RefsMode::Filter);
                    }
                    _ => {}
                }
                return Ok(());
            }
            target @ (Target::Path(_)
            | Target::Document(_)
            | Target::Spot(_)
            | Target::Mark { .. }
            | Target::Symbol { .. }) => {
                self.close_picker();
                self.open_target(target, place)?;
            }
        }
        self.scroll_to_cursor(self.window.focused);
        Ok(())
    }

    /// Runs the palette's chosen command with the palette's count and
    /// register, and closes the palette.
    fn accept_command(
        &mut self,
        kind: &PickerKind,
        run: Run,
        now: Instant,
    ) -> Result<(), EditorError> {
        let name = self
            .window
            .picker
            .as_ref()
            .and_then(Picker::selected_item)
            .map(|item| item.cells[0].text.to_string());
        self.take_picker();
        if let Some(name) = name {
            self.note_command(name);
        }
        let (count, register) = match *kind {
            PickerKind::Commands { count, register } => (count, register),
            _ => (None, None),
        };
        let invocation = Invocation {
            count,
            register,
            char: None,
            second_char: None,
            now,
        };
        self.run_entry(run, invocation)
    }

    /// Puts a palette label first among the recent commands.
    fn note_command(&mut self, label: String) {
        self.recent_commands.retain(|recent| *recent != label);
        self.recent_commands.push_front(label);
        self.recent_commands.truncate(RECENT_COMMANDS);
    }

    /// An action that keeps the picker open, on `targets`.
    fn change_rows(&mut self, id: ActionId, targets: &[Target], now: Instant) {
        match id {
            ActionId::CloseBuffer => {
                let mut kept = 0;
                let mut to_scratch = false;
                for target in targets {
                    let Target::Document(document) = target else {
                        continue;
                    };
                    match self.close_buffer_of(*document, false) {
                        Ok(scratch) => to_scratch |= scratch,
                        Err(EditorError::Unsaved) => kept += 1,
                        Err(err) => self.set_message(err.to_string()),
                    }
                }
                match kept {
                    0 => {}
                    1 => self.set_message("1 buffer has unsaved changes"),
                    n => self.set_message(format!("{n} buffers have unsaved changes")),
                }
                if to_scratch && self.dashboard_on_last_close {
                    self.close_picker();
                    self.dashboard_after_last_close();
                }
            }
            ActionId::SaveBuffer => {
                for target in targets {
                    if let Target::Document(document) = target
                        && let Err(err) = self.save_document(*document, None, false, now)
                    {
                        self.set_message(err.to_string());
                    }
                }
            }
            ActionId::RemoveJump => {
                let focused = self.window.focused;
                if let Some(view) = self.views.get_mut(&focused) {
                    view.jumps.retain_map(|spot| {
                        (!targets
                            .iter()
                            .any(|target| *target == Target::Spot(spot.clone())))
                        .then_some(spot)
                    });
                }
            }
            ActionId::DeleteMark => {
                for target in targets {
                    if let Target::Mark { name, .. } = target {
                        self.marks.remove(*name);
                    }
                }
            }
            ActionId::ForgetProject => {
                for target in targets {
                    if let Target::Project(project) = target {
                        self.projects.forget(project);
                    }
                }
            }
            ActionId::Stage => self.stage_rows(targets, false),
            ActionId::Unstage => self.stage_rows(targets, true),
            ActionId::Bind => {
                if let [Target::Connection(name)] = targets {
                    self.toggle_binding(name);
                }
            }
            ActionId::EditConnection => {
                if let [Target::Connection(name)] = targets {
                    self.edit_connection(name);
                }
            }
            ActionId::RemoveConnection => {
                if let [Target::Connection(name)] = targets {
                    self.ask_to_remove(name);
                }
            }
            ActionId::ChangeField => {
                if let [Target::FormField(field)] = targets {
                    self.change_field(*field);
                }
            }
            ActionId::Accept
            | ActionId::Split(_)
            | ActionId::SendToList
            | ActionId::NewWindow
            | ActionId::AllConnections
            | ActionId::AddConnection
            | ActionId::SaveConnection
            | ActionId::GivePassword
            | ActionId::TestConnection
            | ActionId::FillFromUrl
            | ActionId::FillFromEnv => {}
        }
    }

    /// The open picker's items built again, its query, selection and
    /// marks kept on the same targets.
    pub(crate) fn rebuild_picker(&mut self) {
        let Some(kind) = self
            .window
            .picker
            .as_ref()
            .map(|picker| picker.kind().clone())
        else {
            return;
        };
        let Some((items, _)) = self.rebuilt(&kind) else {
            return;
        };
        if let Some(picker) = &mut self.window.picker {
            picker.replace_items(items);
        }
    }

    /// A click on row `row` of those shown, the pinned group header in
    /// the first; a double click accepts it.
    ///
    /// # Errors
    ///
    /// As `ret`.
    pub fn click_picker(
        &mut self,
        row: usize,
        count: u32,
        now: Instant,
    ) -> Result<bool, EditorError> {
        let Some(picker) = &mut self.window.picker else {
            return Ok(false);
        };
        let n = picker.row_in_slot(row);
        if n >= picker.len() {
            return Ok(false);
        }
        picker.select(n);
        if count >= 2 {
            let first = picker.kind().actions().first();
            self.picker_action(first.map_or(ActionId::Accept, |action| action.id), now)?;
        }
        Ok(true)
    }

    /// The wheel over the list: scrolls it by `lines` rows.
    pub fn scroll_picker(&mut self, lines: isize) -> bool {
        let Some(picker) = &mut self.window.picker else {
            return self.window.explorer.as_mut().is_some_and(|explorer| {
                let before = (explorer.scroll(), explorer.selected());
                explorer.scroll_by(lines);
                (explorer.scroll(), explorer.selected()) != before
            });
        };
        let before = (picker.scroll(), picker.selected());
        picker.scroll_by(lines);
        (picker.scroll(), picker.selected()) != before
    }

    /// Scrolls the preview by `lines`, kept on the text's lines.
    pub fn scroll_picker_preview(&mut self, lines: isize) -> bool {
        let rows = self.pickers.preview_rows.unwrap_or(0);
        let Some((line, len)) = self.picker_preview().and_then(|pane| match pane.body {
            PreviewBody::Text { text, line, .. } => Some((line, text.len_lines())),
            PreviewBody::Plain(_) | PreviewBody::Message(_) | PreviewBody::Loading => None,
        }) else {
            return false;
        };
        let Some((_, before, _)) = self.overlay_preview() else {
            return false;
        };
        let scroll = clamp_scroll(line, rows, before.saturating_add(lines), len);
        if let Some(picker) = &mut self.window.picker {
            picker.set_preview_scroll(scroll);
        } else if let Some(explorer) = &mut self.window.explorer {
            explorer.set_preview_scroll(scroll);
        }
        scroll != before
    }

    /// What the selected row's preview shows.
    pub(crate) fn preview_of(&self, target: &Target) -> Option<Preview> {
        let document = |id: DocumentId, spot: Option<&Spot>| {
            let doc = self.documents.get(&id)?;
            let text = doc.rope.slice(..);
            let (selection, range) = match spot {
                Some(spot) => {
                    let primary = spot.selection.primary();
                    (Some(primary), Some(primary.from()..primary.to()))
                }
                None if self.focused_view().document == id => {
                    (Some(self.focused_view().selection.primary()), None)
                }
                None => (doc.left.as_ref().map(|(left, _)| left.primary()), None),
            };
            let line = selection.map_or(0, |primary| {
                let pos = cursor::cursor_position(text, primary).min(text.len_chars());
                text.char_to_line(pos)
            });
            Some(Preview::Document { id, line, range })
        };
        match target {
            Target::Path(path) => match self.document_at(path) {
                Some(id) => document(id, None),
                None => Some(Preview::File {
                    path: path.clone(),
                    line: 0,
                    range: None,
                }),
            },
            Target::Document(id) => document(*id, None),
            Target::Spot(spot) | Target::Mark { spot, .. } | Target::Symbol { spot, .. } => {
                match &spot.at {
                    Where::Open(id) => document(*id, Some(spot)),
                    Where::Closed { path, line, .. } => {
                        let primary = spot.selection.primary();
                        Some(Preview::File {
                            path: path.clone(),
                            line: *line,
                            range: (spot.selection != querion_core::Selection::point(0))
                                .then(|| primary.from()..primary.to()),
                        })
                    }
                }
            }
            Target::Command(entry) => {
                let title = self
                    .window
                    .picker
                    .as_ref()
                    .and_then(Picker::selected_item)
                    .map_or_default(|item| item.cells[0].text.to_string());
                let mut text = entry.doc.to_owned();
                if !entry.keys.is_empty() {
                    text.push_str("\n\nkeys: ");
                    text.push_str(&entry.keys);
                }
                Some(Preview::Text { title, text })
            }
            Target::ServerMessage { title, text } => Some(Preview::Text {
                title: title.clone(),
                text: text.clone(),
            }),
            Target::CommitFile(file) => crate::git_commit_files::commit_preview(file),
            Target::Project(_)
            | Target::Action { .. }
            | Target::Ref { .. }
            | Target::AllRefs
            | Target::Remote(_)
            | Target::Change { .. }
            | Target::Prefix(_)
            | Target::Password(_)
            | Target::Connection(_)
            | Target::NewConnection
            | Target::Container(_)
            | Target::ExportFormat(_)
            | Target::FormField(_)
            | Target::CommitDir { .. } => None,
        }
    }

    /// What the open picker's or explorer's preview shows, its scroll and
    /// the id its answers come with; `None` for a picker kind without
    /// previews or without a row.
    fn overlay_preview(&self) -> Option<(Preview, isize, PickerId)> {
        if let Some(picker) = &self.window.picker {
            if !picker.kind().previews() {
                return None;
            }
            let target = picker.target()?;
            let preview = match picker.kind() {
                PickerKind::GitStatus { root } => self.status_preview(root, target),
                _ => self.preview_of(target),
            }?;
            return Some((preview, picker.preview_scroll(), picker.id()));
        }
        let explorer = self.window.explorer.as_ref()?;
        let (path, dir) = explorer.selected_path()?;
        let preview = if dir {
            Preview::Dir {
                path: path.to_path_buf(),
            }
        } else {
            self.preview_of(&Target::Path(path.to_path_buf()))?
        };
        Some((preview, explorer.preview_scroll(), explorer.id()))
    }

    /// Whether the open picker or explorer shows a preview pane: the
    /// preview is on and, for a picker, its kind has previews.
    #[must_use]
    pub fn picker_shows_preview(&self) -> bool {
        self.pickers.preview_on
            && (self.window.explorer.is_some()
                || self
                    .window
                    .picker
                    .as_ref()
                    .is_some_and(|picker| picker.kind().previews()))
    }

    /// The preview of the open picker's or explorer's selected row, when
    /// it shows one.
    #[must_use]
    pub fn picker_preview(&self) -> Option<PreviewPane<'_>> {
        if !self.pickers.preview_on {
            return None;
        }
        let rows = self.pickers.preview_rows.unwrap_or(0);
        let (preview, scroll, _) = self.overlay_preview()?;
        let title = |name: String, line: usize| format!("{name}:{}", line + 1);
        Some(match preview {
            Preview::Document { id, line, range } => {
                let doc = self.documents.get(&id)?;
                PreviewPane {
                    title: title(self.document_name(doc), line),
                    body: PreviewBody::Text {
                        text: &doc.rope,
                        syntax: doc.syntax.as_ref(),
                        top: top(line, rows, scroll, doc.rope.len_lines()),
                        line,
                        range,
                        diff: false,
                    },
                }
            }
            Preview::File { path, line, range } => {
                let name = self.relative(&path);
                let body = match self
                    .pickers
                    .cache
                    .get(&path, &Kept::File)
                    .map(AsRef::as_ref)
                {
                    None => PreviewBody::Loading,
                    Some(PreviewFile::Message(message)) => PreviewBody::Message(message),
                    Some(PreviewFile::Listing(names)) => PreviewBody::Plain(names.clone()),
                    Some(PreviewFile::Text { text, syntax }) => {
                        let line = line.min(text.len_lines().saturating_sub(1));
                        let range = range.filter(|range| {
                            range.end <= text.len_chars() && text.char_to_line(range.start) == line
                        });
                        PreviewBody::Text {
                            text,
                            syntax: syntax.as_ref(),
                            top: top(line, rows, scroll, text.len_lines()),
                            line,
                            range,
                            diff: false,
                        }
                    }
                };
                PreviewPane {
                    title: title(name, line),
                    body,
                }
            }
            Preview::Diff { path, staged, .. } => self.diff_pane(&path, staged, rows, scroll),
            Preview::Commit { root, path, at, .. } => {
                self.commit_pane(&root, &path, at, rows, scroll)
            }
            Preview::Text { title, text } => PreviewPane {
                title,
                body: PreviewBody::Plain(text),
            },
            Preview::Dir { path } => {
                let body = match self
                    .pickers
                    .cache
                    .get(&path, &Kept::File)
                    .map(AsRef::as_ref)
                {
                    None | Some(PreviewFile::Text { .. }) => PreviewBody::Loading,
                    Some(PreviewFile::Message(message)) => PreviewBody::Message(message),
                    Some(PreviewFile::Listing(names)) if names.is_empty() => {
                        PreviewBody::Message("empty")
                    }
                    Some(PreviewFile::Listing(names)) => PreviewBody::Plain(names.clone()),
                };
                PreviewPane {
                    title: format!("{}/", self.relative(&path)),
                    body,
                }
            }
        })
    }

    /// The staged or work tree diff of `path`, at its first hunk.
    fn diff_pane(&self, path: &Path, staged: bool, rows: usize, scroll: isize) -> PreviewPane<'_> {
        let name = self.relative(path);
        let kept = self.pickers.cache.get(path, &Kept::Diff { staged });
        let body = match kept.map(AsRef::as_ref) {
            None | Some(PreviewFile::Listing(_)) => PreviewBody::Loading,
            Some(PreviewFile::Message(message)) => PreviewBody::Message(message),
            Some(PreviewFile::Text { text, .. }) => {
                let line = first_hunk(text);
                PreviewBody::Text {
                    text,
                    syntax: None,
                    top: top(line, rows, scroll, text.len_lines()),
                    line,
                    range: None,
                    diff: true,
                }
            }
        };
        let title = if staged {
            format!("{name} (staged)")
        } else {
            name
        };
        PreviewPane { title, body }
    }

    /// The preview of `path` as it is in commit `at`, from the top.
    fn commit_pane(
        &self,
        root: &Path,
        path: &Path,
        at: crate::git::ObjectId,
        rows: usize,
        scroll: isize,
    ) -> PreviewPane<'_> {
        let shown = path.strip_prefix(root).unwrap_or(path).display();
        let title = format!("{shown} @ {}", &at.as_str()[..7]);
        let kept = self.pickers.cache.get(path, &Kept::Commit(at));
        let body = match kept.map(AsRef::as_ref) {
            None | Some(PreviewFile::Listing(_)) => PreviewBody::Loading,
            Some(PreviewFile::Message(message)) => PreviewBody::Message(message),
            Some(PreviewFile::Text { text, syntax }) => PreviewBody::Text {
                text,
                syntax: syntax.as_ref(),
                top: top(0, rows, scroll, text.len_lines()),
                line: 0,
                range: None,
                diff: false,
            },
        };
        PreviewPane { title, body }
    }

    /// Asks for the selected row's closed file when the preview shows and
    /// has room, the file is not kept and was not asked for last; for the
    /// colors of a kept plain file whose parse was stopped.
    pub(crate) fn queue_preview(&mut self) {
        if !self.pickers.preview_on || self.pickers.preview_rows.is_none() {
            return;
        }
        let (path, dir, id) = match self.overlay_preview() {
            Some((Preview::File { path, .. }, _, id)) => (path, false, id),
            Some((Preview::Dir { path }, _, id)) => (path, true, id),
            Some((
                Preview::Diff {
                    root,
                    path,
                    old,
                    staged,
                },
                _,
                id,
            )) => {
                self.queue_diff(id, root, path, old, staged);
                return;
            }
            Some((
                Preview::Commit {
                    root,
                    path,
                    at,
                    blob,
                },
                _,
                id,
            )) => {
                self.queue_commit_preview(id, root, path, at, blob);
                return;
            }
            _ => return,
        };
        if let Some(file) = self.pickers.cache.get(&path, &Kept::File) {
            let text = match file.as_ref() {
                PreviewFile::Text { text, syntax: None } if !dir => Some(text.clone()),
                PreviewFile::Text { .. } | PreviewFile::Message(_) | PreviewFile::Listing(_) => {
                    None
                }
            };
            self.pickers.cache.touch(&path, &Kept::File);
            self.queue_colors(id, path, text);
            return;
        }
        if self
            .pickers
            .asked
            .as_ref()
            .is_some_and(|(asked, kept, _)| *asked == path && *kept == Kept::File)
        {
            return;
        }
        self.pickers.generation += 1;
        let generation = self.pickers.generation;
        self.pickers.asked = Some((path.clone(), Kept::File, generation));
        if dir {
            let hidden = self.window.explorer.as_ref().is_some_and(Explorer::hidden);
            self.requests.push(Request::PreviewDir {
                picker: id,
                generation,
                path,
                hidden,
            });
            return;
        }
        let grammar = self.preview_grammar(&path);
        self.requests.push(Request::Preview {
            picker: id,
            generation,
            path,
            grammar,
        });
    }

    /// Asks for the diff preview of `path` when it is not kept and was
    /// not asked for last.
    fn queue_diff(
        &mut self,
        picker: PickerId,
        root: PathBuf,
        path: PathBuf,
        old: Option<PathBuf>,
        staged: bool,
    ) {
        if self
            .pickers
            .cache
            .get(&path, &Kept::Diff { staged })
            .is_some()
        {
            self.pickers.cache.touch(&path, &Kept::Diff { staged });
            return;
        }
        if self
            .pickers
            .asked
            .as_ref()
            .is_some_and(|(asked, kept, _)| *asked == path && *kept == Kept::Diff { staged })
        {
            return;
        }
        self.pickers.generation += 1;
        let generation = self.pickers.generation;
        self.pickers.asked = Some((path.clone(), Kept::Diff { staged }, generation));
        self.requests.push(Request::PreviewDiff {
            picker,
            generation,
            root,
            path,
            old,
            staged,
        });
    }

    /// Asks for the preview of `path` as it is in commit `at` when it is
    /// not kept and was not asked for last.
    fn queue_commit_preview(
        &mut self,
        picker: PickerId,
        root: PathBuf,
        path: PathBuf,
        at: crate::git::ObjectId,
        blob: Option<crate::git::ObjectId>,
    ) {
        let kept = Kept::Commit(at);
        if self.pickers.cache.get(&path, &kept).is_some() {
            self.pickers.cache.touch(&path, &kept);
            return;
        }
        if self
            .pickers
            .asked
            .as_ref()
            .is_some_and(|(asked, which, _)| *asked == path && *which == kept)
        {
            return;
        }
        self.pickers.generation += 1;
        let generation = self.pickers.generation;
        self.pickers.asked = Some((path.clone(), kept, generation));
        let grammar = self.preview_grammar(&path);
        self.requests.push(Request::PreviewCommit {
            picker,
            generation,
            root,
            path,
            blob,
            grammar,
        });
    }

    fn preview_grammar(&self, path: &Path) -> Option<crate::Grammar> {
        self.languages
            .language_for(path)
            .and_then(|language| crate::Grammar::from_name(&language.grammar))
    }

    /// Asks for the colors of `path`'s kept plain `text` when it wants
    /// them and they are not being parsed.
    fn queue_colors(&mut self, picker: PickerId, path: PathBuf, text: Option<querion_core::Rope>) {
        let Some(text) = text else {
            return;
        };
        let Some(grammar) = self.preview_grammar(&path) else {
            return;
        };
        if !wants_colors(&text, Some(grammar))
            || self
                .pickers
                .coloring
                .as_ref()
                .is_some_and(|(coloring, kept, _)| *coloring == path && *kept == Kept::File)
        {
            return;
        }
        self.pickers.generation += 1;
        let generation = self.pickers.generation;
        self.pickers.coloring = Some((path.clone(), Kept::File, generation));
        self.requests.push(Request::PreviewColors {
            picker,
            generation,
            path,
            grammar,
            text,
        });
    }

    /// The text answer to `Request::Preview`: kept when `picker` is open
    /// and the request is the newest; its colors are then awaited when it
    /// wants them. True when taken.
    pub(crate) fn preview_result_here(
        &mut self,
        picker: PickerId,
        generation: u64,
        path: PathBuf,
        file: PreviewFile,
    ) -> bool {
        if self.overlay_id() != Some(picker)
            || self
                .pickers
                .asked
                .as_ref()
                .is_none_or(|(_, _, asked)| *asked != generation)
        {
            return false;
        }
        let Some((_, kept, _)) = self.pickers.asked.take() else {
            return false;
        };
        if let PreviewFile::Text { text, syntax: None } = &file
            && !matches!(kept, Kept::Diff { .. })
            && wants_colors(text, self.preview_grammar(&path))
        {
            self.pickers.coloring = Some((path.clone(), kept.clone(), generation));
        }
        self.pickers.cache.put(path, kept, file);
        true
    }

    /// The colors answer to `Request::Preview` or `Request::PreviewColors`,
    /// `None` when the parse was stopped: given to the kept text when
    /// `picker` is open and they are the colors asked for last. True when
    /// the text got them.
    pub(crate) fn preview_colors_here(
        &mut self,
        picker: PickerId,
        generation: u64,
        path: &Path,
        syntax: Option<crate::Syntax>,
    ) -> bool {
        if self.overlay_id() != Some(picker)
            || self
                .pickers
                .coloring
                .as_ref()
                .is_none_or(|(coloring, _, asked)| *asked != generation || coloring != path)
        {
            return false;
        }
        let Some((_, kept, _)) = self.pickers.coloring.take() else {
            return false;
        };
        syntax.is_some_and(|syntax| self.pickers.cache.color(path, &kept, syntax))
    }

    /// Opens the `:` line with `name ` typed; a `:` command needing no
    /// argument runs at once.
    pub(crate) fn run_entry(
        &mut self,
        run: Run,
        invocation: Invocation,
    ) -> Result<(), EditorError> {
        match run {
            Run::Registered(name) => self.run(name, invocation),
            Run::Typed {
                name,
                needs_argument: false,
            } => self.run_typed(name, invocation.now),
            Run::Typed {
                name,
                needs_argument: true,
            } => {
                let input = self.typed_prefill(name);
                self.open_prompt(Prompt::with_input(PromptKind::Command, ":", input));
                Ok(())
            }
        }
    }

    /// The accepted queries of each kind, oldest first, at most
    /// `HISTORY_LEN` each.
    pub(crate) fn picker_history(&self) -> BTreeMap<String, Vec<String>> {
        self.pickers
            .history
            .iter()
            .filter(|(_, queries)| !queries.is_empty())
            .map(|(kind, queries)| (kind.clone(), queries.iter().cloned().collect()))
            .collect()
    }

    pub(crate) fn seed_picker_history(&mut self, history: BTreeMap<String, Vec<String>>) {
        self.pickers.history = history
            .into_iter()
            .map(|(kind, queries)| {
                let skip = queries.len().saturating_sub(HISTORY_LEN);
                (kind, queries.into_iter().skip(skip).collect())
            })
            .collect();
    }
}

/// The query a picker's history keeps: grep's search text, frozen or
/// not; the typed query otherwise.
fn history_query(picker: &Picker) -> String {
    match picker.kind() {
        PickerKind::Grep {
            frozen: Some(text), ..
        } => text.clone(),
        _ => picker.query().to_owned(),
    }
}

/// The file of a picker row, to tell rows of one file apart.
#[derive(PartialEq, Eq)]
enum RowFile<'a> {
    Path(&'a Path),
    /// A document without a path.
    Document(DocumentId),
}

/// The file a row's spot is in: its open document's path, or its path
/// when closed. `None` for rows that are no spot.
fn row_file<'a>(
    documents: &'a BTreeMap<DocumentId, Document>,
    target: &'a Target,
) -> Option<RowFile<'a>> {
    let Target::Spot(spot) = target else {
        return None;
    };
    Some(match &spot.at {
        Where::Open(id) => documents
            .get(id)
            .and_then(Document::path)
            .map_or(RowFile::Document(*id), RowFile::Path),
        Where::Closed { path, .. } => RowFile::Path(path),
    })
}
