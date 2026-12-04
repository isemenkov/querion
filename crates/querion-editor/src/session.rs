//! What Querion keeps across runs: the workspace of a project (layout,
//! views, jump lists, marks) and the history shared by all projects
//! (prompt lines, registers, palette commands, picker queries, file
//! visits). Plain types the binary
//! writes as JSON; the editor builds them and takes them back.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

use querion_core::{Range, Rope, Selection};
use serde::{Deserialize, Serialize};

use crate::cursor;
use crate::dock::DockSide;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::frecency::{self, Visit};
use crate::jump::{self, JumpList, Spot, Where};
use crate::layout::{Axis, Layout, Shape};
use crate::panel::{Panel, PanelId, PanelKind};
use crate::path_text;
use crate::prompt::HISTORY_LEN;
use crate::register::DEFAULT_REGISTER;
use crate::request::{Place, Request};
use crate::rows::Top;
use crate::view::{View, ViewId};
use crate::window::WindowState;

/// The `version` both files are written with and the only one read.
pub const SESSION_VERSION: u32 = 1;
/// Commands run from the palette that are kept, newest first.
pub const RECENT_COMMANDS: usize = 50;
/// The largest register value kept, in bytes of all its ranges together.
pub const REGISTER_CAP: usize = 64 * 1024;

/// Whether register `name` is kept across runs.
#[must_use]
pub const fn is_kept_register(name: char) -> bool {
    name == DEFAULT_REGISTER || name.is_ascii_lowercase()
}

/// Why a state file is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionError(pub u32);

impl fmt::Display for VersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "version {} is not {SESSION_VERSION}", self.0)
    }
}

impl Error for VersionError {}

/// The `version` field alone, read before the rest so another version is
/// told as such rather than as a wrong shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Versioned {
    pub version: u32,
}

impl Versioned {
    /// # Errors
    ///
    /// `VersionError` for any version but `SESSION_VERSION`.
    pub const fn check(self) -> Result<(), VersionError> {
        if self.version == SESSION_VERSION {
            Ok(())
        } else {
            Err(VersionError(self.version))
        }
    }
}

/// One project's windows as they were left, and its marks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Workspace {
    pub version: u32,
    /// The project root the workspace belongs to.
    #[serde(with = "path_text::serde")]
    pub root: PathBuf,
    /// In the order they were opened; at least one.
    pub windows: Vec<SavedWindow>,
    /// The index of the window commands acted in.
    #[serde(default)]
    pub active: usize,
    pub marks: BTreeMap<char, SavedSpot>,
}

impl Workspace {
    /// The same windows, the active one first and the others in the order
    /// they follow it, for a restore into the window shown now.
    #[must_use]
    pub fn active_first(mut self) -> Self {
        if self.active < self.windows.len() {
            self.windows.rotate_left(self.active);
            self.active = 0;
        }
        self
    }
}

/// One window's views and docks as they were left.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SavedWindow {
    pub layout: SavedLayout,
    /// The focused view's index in leaf order.
    pub focused: usize,
    #[serde(default)]
    pub docks: SavedDocks,
    /// The panel that had the keys, if one did.
    #[serde(default)]
    pub focus_panel: Option<SavedPanel>,
}

/// The three docks as they were left.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SavedDocks {
    #[serde(default)]
    pub left: SavedDock,
    #[serde(default)]
    pub right: SavedDock,
    #[serde(default)]
    pub bottom: SavedDock,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SavedDock {
    #[serde(default)]
    pub open: bool,
    /// In cells; `None` keeps the configured size.
    #[serde(default)]
    pub size: Option<u16>,
    /// The kind of the panel shown.
    #[serde(default)]
    pub active: Option<String>,
    /// The kinds of the panels placed there, in tab order.
    #[serde(default)]
    pub panels: Vec<String>,
}

/// A panel by its kind's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SavedPanel {
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub enum SavedLayout {
    View(SavedView),
    Split {
        axis: SavedAxis,
        children: Vec<Self>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SavedAxis {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SavedView {
    #[serde(with = "path_text::serde")]
    pub path: PathBuf,
    pub selection: SavedSelection,
    pub top: usize,
    pub jumps: Vec<SavedSpot>,
    pub jump_position: usize,
}

/// A selection in a file, with the zero-based line and grapheme column of
/// its primary cursor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SavedSpot {
    #[serde(with = "path_text::serde")]
    pub path: PathBuf,
    pub selection: SavedSelection,
    pub line: usize,
    pub column: usize,
}

/// Ranges as `[anchor, head]` char offsets and the primary's index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SavedSelection {
    pub ranges: Vec<[usize; 2]>,
    pub primary: usize,
}

impl From<&Selection> for SavedSelection {
    fn from(selection: &Selection) -> Self {
        Self {
            ranges: selection
                .ranges()
                .iter()
                .map(|range| [range.anchor, range.head])
                .collect(),
            primary: selection.primary_index(),
        }
    }
}

impl SavedSelection {
    /// The selection, or a cursor at 0 when it has no ranges or its
    /// primary is not one of them.
    #[must_use]
    pub fn selection(&self) -> Selection {
        let ranges = self
            .ranges
            .iter()
            .map(|&[anchor, head]| Range::new(anchor, head))
            .collect();
        Selection::new(ranges, self.primary).unwrap_or_else(|_| Selection::point(0))
    }
}

/// Typed lines, registers, palette commands, picker queries and file
/// visits, for every project.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct History {
    pub version: u32,
    /// Accepted `:` lines, oldest first.
    pub commands: Vec<String>,
    /// Accepted search patterns, oldest first.
    pub searches: Vec<String>,
    /// The kept registers, one string per selection range.
    pub registers: BTreeMap<char, Vec<String>>,
    /// Palette labels of the commands run from it, newest first.
    pub palette: Vec<String>,
    /// Accepted picker queries per kind, oldest first.
    #[serde(default)]
    pub picker: BTreeMap<String, Vec<String>>,
    /// Files looked at, absolute, for the file picker's order.
    #[serde(default)]
    pub frecency: Vec<Visit>,
}

/// This run's history and the registers set in it; its `frecency` holds
/// this run's own visits.
#[derive(Debug, Clone, PartialEq)]
pub struct RunHistory {
    pub history: History,
    pub set_registers: BTreeSet<char>,
}

impl RunHistory {
    /// What to write over `file`, the history another run may have
    /// written meanwhile: per list the file's lines not in this run's
    /// followed by this run's, one of each line kept (the newest) and the
    /// oldest cut past the cap; the registers this run set as it has them,
    /// the others as the file has them; picker queries per kind as the
    /// other lists. Merging the result again gives the same, but for the
    /// visits: this run's counts are added to the file's, so they are
    /// to be merged once (`frecency::unwritten`).
    #[must_use]
    pub fn merge(&self, file: Option<&History>) -> History {
        let empty = History::default();
        let file = file.unwrap_or(&empty);
        let run = &self.history;
        let mut registers: BTreeMap<char, Vec<String>> = file
            .registers
            .iter()
            .filter(|(name, values)| is_kept_register(**name) && fits(values))
            .map(|(&name, values)| (name, values.clone()))
            .collect();
        for &name in &self.set_registers {
            match run.registers.get(&name) {
                Some(values) => registers.insert(name, values.clone()),
                None => registers.remove(&name),
            };
        }
        let mut palette_file = file.palette.clone();
        let mut palette_run = run.palette.clone();
        palette_file.reverse();
        palette_run.reverse();
        let mut palette = merge_list(&palette_file, &palette_run, RECENT_COMMANDS);
        palette.reverse();
        History {
            version: SESSION_VERSION,
            commands: merge_list(&file.commands, &run.commands, HISTORY_LEN),
            searches: merge_list(&file.searches, &run.searches, HISTORY_LEN),
            registers,
            palette,
            picker: merge_lists(&file.picker, &run.picker),
            frecency: frecency::merge(&file.frecency, &run.frecency),
        }
    }
}

/// Each kind's lists merged as `merge_list` does.
fn merge_lists(
    file: &BTreeMap<String, Vec<String>>,
    run: &BTreeMap<String, Vec<String>>,
) -> BTreeMap<String, Vec<String>> {
    let empty = Vec::new();
    file.keys()
        .chain(run.keys())
        .map(|kind| {
            let lists = (
                file.get(kind).unwrap_or(&empty),
                run.get(kind).unwrap_or(&empty),
            );
            (kind.clone(), merge_list(lists.0, lists.1, HISTORY_LEN))
        })
        .filter(|(_, list)| !list.is_empty())
        .collect()
}

/// Oldest-first lists merged as `RunHistory::merge` says.
fn merge_list(file: &[String], run: &[String], cap: usize) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut merged: Vec<String> = file
        .iter()
        .filter(|line| !run.contains(line))
        .chain(run)
        .rev()
        .filter(|line| seen.insert(line.as_str()))
        .take(cap)
        .cloned()
        .collect();
    merged.reverse();
    merged
}

fn fits(values: &[String]) -> bool {
    values.iter().map(String::len).sum::<usize>() <= REGISTER_CAP
}

/// A view a restored session made, waiting for its file.
#[derive(Debug, Clone)]
pub(crate) struct Waiting {
    view: ViewId,
    selection: Selection,
    top: usize,
}

/// A session restore in progress: the views waiting per path, how many
/// paths failed and the empty scratch the waiting views show.
#[derive(Debug, Default)]
pub(crate) struct Restoring {
    waiting: BTreeMap<PathBuf, Vec<Waiting>>,
    failed: usize,
    scratch: Option<DocumentId>,
}

impl Restoring {
    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.waiting.contains_key(path)
    }

    /// The view waits for nothing any more: it closed or shows another
    /// document.
    pub(crate) fn forget(&mut self, view: ViewId) {
        for waiting in self.waiting.values_mut() {
            waiting.retain(|waiting| waiting.view != view);
        }
    }

    fn waiting_for(&self, view: ViewId) -> Option<(&Path, &Waiting)> {
        self.waiting.iter().find_map(|(path, waiting)| {
            waiting
                .iter()
                .find(|waiting| waiting.view == view)
                .map(|waiting| (path.as_path(), waiting))
        })
    }
}

fn saved_axis(axis: Axis) -> SavedAxis {
    match axis {
        Axis::Vertical => SavedAxis::Vertical,
        Axis::Horizontal => SavedAxis::Horizontal,
    }
}

const fn axis_of(saved: SavedAxis) -> Axis {
    match saved {
        SavedAxis::Vertical => Axis::Vertical,
        SavedAxis::Horizontal => Axis::Horizontal,
    }
}

fn saved_layout(shape: Shape<ViewId>, view: &mut impl FnMut(ViewId) -> SavedView) -> SavedLayout {
    match shape {
        Shape::Leaf(id) => SavedLayout::View(view(id)),
        Shape::Split(axis, children) => SavedLayout::Split {
            axis: saved_axis(axis),
            children: children
                .into_iter()
                .map(|child| saved_layout(child, view))
                .collect(),
        },
    }
}

fn shape_of(saved: SavedLayout, leaf: &mut impl FnMut(SavedView) -> ViewId) -> Shape<ViewId> {
    match saved {
        SavedLayout::View(view) => Shape::Leaf(leaf(view)),
        SavedLayout::Split { axis, children } => Shape::Split(
            axis_of(axis),
            children
                .into_iter()
                .map(|child| shape_of(child, leaf))
                .collect(),
        ),
    }
}

fn saved_docks(window: &WindowState) -> SavedDocks {
    let saved = |side: DockSide| {
        let dock = window.docks.get(side);
        let kind = |id: &PanelId| window.panels.get(id).map(|p| p.kind().name().to_owned());
        SavedDock {
            open: dock.is_open(),
            size: Some(dock.size()),
            active: dock.active().as_ref().and_then(kind),
            panels: dock.panels().iter().filter_map(kind).collect(),
        }
    };
    SavedDocks {
        left: saved(DockSide::Left),
        right: saved(DockSide::Right),
        bottom: saved(DockSide::Bottom),
    }
}

fn closed_spot(saved: SavedSpot) -> Spot {
    Spot {
        selection: saved.selection.selection(),
        at: Where::Closed {
            path: saved.path,
            line: saved.line,
            column: saved.column,
        },
    }
}

impl Editor {
    /// This run's `:` and search history, kept registers (none over
    /// `REGISTER_CAP`) and recent palette commands, with the registers
    /// set since start.
    #[must_use]
    pub fn history_state(&self) -> RunHistory {
        let registers = self
            .registers
            .iter()
            .filter(|(name, _)| is_kept_register(*name))
            .map(|(name, values)| (name, values.iter().map(Rope::to_string).collect()))
            .filter(|(_, values): &(char, Vec<String>)| fits(values))
            .collect();
        RunHistory {
            history: History {
                version: SESSION_VERSION,
                commands: self.history.iter().cloned().collect(),
                searches: self.search_history.iter().cloned().collect(),
                registers,
                palette: self.recent_commands.iter().cloned().collect(),
                picker: self.picker_history(),
                frecency: self.pickers.frecency.own(),
            },
            set_registers: self
                .registers
                .changed()
                .iter()
                .copied()
                .filter(|&name| is_kept_register(name))
                .collect(),
        }
    }

    /// Takes the history of earlier runs as this run's start: the newest
    /// lines up to the caps, the kept registers that fit.
    pub fn seed_history(&mut self, history: History) {
        fn newest(lines: Vec<String>, cap: usize) -> VecDeque<String> {
            let skip = lines.len().saturating_sub(cap);
            lines.into_iter().skip(skip).collect()
        }
        self.history = newest(history.commands, HISTORY_LEN);
        self.search_history = newest(history.searches, HISTORY_LEN);
        for (name, values) in history.registers {
            if is_kept_register(name) && fits(&values) {
                let values = values.iter().map(|value| Rope::from_str(value)).collect();
                self.registers.seed(name, values);
            }
        }
        self.recent_commands = history.palette.into_iter().take(RECENT_COMMANDS).collect();
        self.seed_picker_history(history.picker);
        self.pickers.frecency.seed(history.frecency);
    }

    /// The workspace to keep: each window's layout with every view on a
    /// document with a path, as if the others were closed; their
    /// selections, top lines and jump lists; the docks; the marks. Spots
    /// on documents without a path are left out. A view still waiting for
    /// a restored file is kept as it was saved. A window without such a
    /// view is left out; `None` when none is left.
    #[must_use]
    pub fn session(&self) -> Option<Workspace> {
        let mut windows = Vec::new();
        let mut active = 0;
        for id in self.windows() {
            let window = self.all_windows().find(|window| window.id == id)?;
            if let Some(saved) = self.saved_window(window) {
                if id == self.window.id {
                    active = windows.len();
                }
                windows.push(saved);
            }
        }
        if windows.is_empty() {
            return None;
        }
        let marks = self
            .marks
            .iter()
            .filter_map(|(name, spot)| Some((name, self.saved_spot(spot)?)))
            .collect();
        Some(Workspace {
            version: SESSION_VERSION,
            root: self.project_root.clone(),
            windows,
            active,
            marks,
        })
    }

    fn saved_window(&self, window: &WindowState) -> Option<SavedWindow> {
        let mut layout = window.layout.clone();
        let mut views = BTreeMap::new();
        for id in window.layout.leaves() {
            match self
                .views
                .get(&id)
                .and_then(|view| self.saved_view(id, view))
            {
                Some(saved) => {
                    views.insert(id, saved);
                }
                None => {
                    layout.remove(id)?;
                }
            }
        }
        let focused = layout
            .leaves()
            .iter()
            .position(|&id| id == window.focused)
            .unwrap_or(0);
        let mut saved = |id: ViewId| {
            views.remove(&id).unwrap_or_else(|| SavedView {
                path: PathBuf::new(),
                selection: SavedSelection::from(&Selection::point(0)),
                top: 0,
                jumps: Vec::new(),
                jump_position: 0,
            })
        };
        Some(SavedWindow {
            layout: saved_layout(layout.shape(), &mut saved),
            focused,
            docks: saved_docks(window),
            focus_panel: window
                .panel_focus
                .and_then(|id| window.panels.get(&id))
                .map(|panel| SavedPanel {
                    kind: panel.kind().name().to_owned(),
                }),
        })
    }

    /// The docks as saved: open, sizes and the panel shown where that
    /// panel is placed now; the saved panel focused when its dock is
    /// open.
    fn restore_docks(&mut self, docks: &SavedDocks, focus: Option<&SavedPanel>) {
        for (side, saved) in [
            (DockSide::Left, &docks.left),
            (DockSide::Right, &docks.right),
            (DockSide::Bottom, &docks.bottom),
        ] {
            if let Some(size) = saved.size {
                self.window.docks.resize(side, size);
            }
            let active = saved
                .active
                .as_deref()
                .and_then(PanelKind::named)
                .and_then(|kind| self.panel_of(kind))
                .map(Panel::id)
                .filter(|&id| self.window.docks.side_of(id) == Some(side));
            let dock = self.window.docks.get_mut(side);
            dock.open = saved.open;
            if active.is_some() {
                dock.active = active;
            }
        }
        let panel = focus
            .and_then(|saved| PanelKind::named(&saved.kind))
            .and_then(|kind| self.panel_of(kind))
            .map(Panel::id);
        if let Some(id) = panel
            && let Some(side) = self.window.docks.side_of(id)
            && self.window.docks.get(side).is_open()
        {
            self.focus_panel(id);
        }
    }

    fn saved_view(&self, id: ViewId, view: &View) -> Option<SavedView> {
        let (path, selection, top) = match self.restoring.waiting_for(id) {
            Some((path, waiting)) => (path, &waiting.selection, waiting.top),
            None => (
                self.documents.get(&view.document)?.path()?,
                &view.selection,
                view.top.line,
            ),
        };
        let entries = view.jumps.entries();
        let position = view.jumps.position();
        let mut jumps = Vec::with_capacity(entries.len());
        let mut kept_before = 0;
        for (n, spot) in entries.iter().enumerate() {
            if let Some(saved) = self.saved_spot(spot) {
                jumps.push(saved);
                kept_before += usize::from(n < position);
            }
        }
        Some(SavedView {
            path: path.to_path_buf(),
            selection: SavedSelection::from(selection),
            top,
            jumps,
            jump_position: kept_before,
        })
    }

    fn saved_spot(&self, spot: &Spot) -> Option<SavedSpot> {
        let selection = SavedSelection::from(&spot.selection);
        match &spot.at {
            Where::Open(id) => {
                let doc = self.documents.get(id)?;
                let text = doc.rope.slice(..);
                let pos = cursor::cursor_position(text, spot.selection.primary());
                Some(SavedSpot {
                    path: doc.path()?.to_path_buf(),
                    selection,
                    line: cursor::line_of(text, pos),
                    column: cursor::grapheme_column(text, pos),
                })
            }
            Where::Closed { path, line, column } => Some(SavedSpot {
                path: path.clone(),
                selection,
                line: *line,
                column: *column,
            }),
        }
    }

    /// Rebuilds `workspace` in a fresh editor: each window's layout with
    /// every view on the focused view's empty scratch document, the saved
    /// view focused, jump lists and marks as spots in closed documents,
    /// the saved window active; then one `Request::Open` with
    /// `Place::Restored` per path. When every file fails to open, the last
    /// view of a window shows the dashboard over an empty scratch. Nothing
    /// changes for a workspace without views.
    pub fn restore_session(&mut self, workspace: Workspace) {
        let scratch = self.focused_view().document;
        let mut restoring = Restoring {
            scratch: Some(scratch),
            ..Restoring::default()
        };
        let mut shapes = Vec::new();
        let mut next_view = self.next_view;
        for saved in workspace.windows {
            let mut leaves = Vec::new();
            let shape = shape_of(saved.layout, &mut |view| {
                let id = ViewId(next_view);
                next_view += 1;
                leaves.push((id, view));
                id
            });
            if let Some(layout) = Layout::from_shape(shape) {
                shapes.push((
                    layout,
                    leaves,
                    saved.focused,
                    saved.docks,
                    saved.focus_panel,
                ));
            }
        }
        if shapes.is_empty() {
            return;
        }
        self.next_view = next_view;
        self.views.clear();
        self.window.pending_jump = None;
        let mut ids = Vec::new();
        for (n, (layout, leaves, focused, docks, panel)) in shapes.into_iter().enumerate() {
            for (id, saved) in leaves {
                let entries = saved.jumps.into_iter().map(closed_spot).collect();
                let view = View {
                    jumps: JumpList::from_entries(entries, saved.jump_position),
                    ..View::new(scratch)
                };
                self.views.insert(id, view);
                restoring
                    .waiting
                    .entry(saved.path)
                    .or_default()
                    .push(Waiting {
                        view: id,
                        selection: saved.selection.selection(),
                        top: saved.top,
                    });
            }
            let order = layout.leaves();
            let focus = order.get(focused).copied().unwrap_or(order[0]);
            let window = if n == 0 {
                self.window.id
            } else {
                self.add_window(focus)
            };
            ids.push(window);
            self.in_window(window, |editor| {
                editor.window.focused = focus;
                editor.window.layout = layout;
                editor.stamp_focus();
                editor.restore_docks(&docks, panel.as_ref());
            });
        }
        if let Some(&active) = ids.get(workspace.active) {
            self.show_window(active).ok();
            self.typing = active;
        }
        for (name, spot) in workspace.marks {
            self.marks.set(name, closed_spot(spot)).ok();
        }
        for path in restoring.waiting.keys() {
            self.requests.push(Request::Open {
                path: path.clone(),
                place: Place::Restored,
            });
        }
        self.restoring = restoring;
    }

    /// The views waiting for the file of a restored session.
    pub(crate) fn restoring_views(&self) -> impl Iterator<Item = ViewId> {
        self.restoring
            .waiting
            .values()
            .flatten()
            .map(|waiting| waiting.view)
    }

    /// The path of the file the view of a restored session waits for.
    pub(crate) fn waiting_path(&self, view: ViewId) -> Option<&Path> {
        self.restoring.waiting_for(view).map(|(path, _)| path)
    }

    /// Whether restored files are still being opened.
    #[must_use]
    pub fn is_restoring(&self) -> bool {
        !self.restoring.waiting.is_empty()
    }

    /// Shows the document in every view waiting for its path, each at its
    /// saved selection fitted to the text and the mode, its top line
    /// clamped; lands a jump waiting for the path in the focused view. A
    /// document no view shows then is closed unless modified.
    pub(crate) fn fill_restored(&mut self, id: DocumentId) {
        let Some(doc) = self.documents.get(&id) else {
            return;
        };
        let Some(path) = doc.path().map(Path::to_path_buf) else {
            return;
        };
        let waiting = self.restoring.waiting.remove(&path).unwrap_or_default();
        let text = doc.rope.slice(..);
        let last = doc.rope.len_lines() - 1;
        for Waiting {
            view,
            selection,
            top,
        } in waiting
        {
            if let Some(v) = self.views.get_mut(&view) {
                v.document = id;
                v.selection = jump::fit(text, &selection, self.window.mode);
                v.top = Top::line(top.min(last));
            }
        }
        let focused = self.window.focused;
        if let Some(pending) = self
            .window
            .pending_jump
            .take_if(|pending| pending.path == path && pending.view == focused)
        {
            self.show_restored(id);
            let selection = pending.landing(self.documents[&id].rope.slice(..));
            self.land_spot(focused, &selection);
        }
        let shown = self.views.values().any(|view| view.document == id);
        if !shown
            && self
                .documents
                .get(&id)
                .is_some_and(|doc| !doc.is_modified())
        {
            self.remove_document(id);
        }
        self.restore_answered();
    }

    /// The file at `path` of a restored session could not be opened: the
    /// views waiting for it close, except the last view, which shows the
    /// dashboard over an empty scratch.
    pub fn restore_failed(&mut self, path: &Path) {
        let Some(waiting) = self.restoring.waiting.remove(path) else {
            return;
        };
        self.restoring.failed += 1;
        for window in self.all_windows_mut() {
            window.pending_jump.take_if(|pending| pending.path == path);
        }
        let mut dashboards = Vec::new();
        for Waiting { view, .. } in waiting {
            let Some(window) = self.window_of_view(view) else {
                continue;
            };
            let emptied = self.in_window(window, |editor| {
                if editor.window_view_count() > 1 {
                    editor.remove_view(view);
                    return false;
                }
                let document = editor.open_document(Rope::new(), None);
                editor.show_restored(document);
                true
            });
            if emptied == Some(true) {
                dashboards.push(window);
            }
        }
        self.restore_answered();
        for window in dashboards {
            self.in_window(window, Self::show_dashboard);
        }
    }

    /// Once nothing waits: closes the empty scratch if no view shows it
    /// and tells how many files failed.
    fn restore_answered(&mut self) {
        if self.is_restoring() {
            return;
        }
        let Restoring {
            failed, scratch, ..
        } = std::mem::take(&mut self.restoring);
        if let Some(scratch) = scratch
            && !self.views.values().any(|view| view.document == scratch)
            && self
                .documents
                .get(&scratch)
                .is_some_and(|doc| !doc.is_modified())
        {
            self.remove_document(scratch);
        }
        match failed {
            0 => {}
            1 => self.set_message("1 file from the last session could not be opened"),
            n => self.set_message(format!(
                "{n} files from the last session could not be opened"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn lines(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|&line| line.to_owned()).collect()
    }

    fn run(commands: &[&str], set: &[char]) -> RunHistory {
        RunHistory {
            history: History {
                version: SESSION_VERSION,
                commands: lines(commands),
                ..History::default()
            },
            set_registers: set.iter().copied().collect(),
        }
    }

    fn file(commands: &[&str]) -> History {
        History {
            version: SESSION_VERSION,
            commands: lines(commands),
            ..History::default()
        }
    }

    fn json<T: Serialize>(value: &T) -> String {
        serde_json::to_string(value).unwrap_or_else(|err| panic!("{err}"))
    }

    fn sample_workspace() -> Workspace {
        let spot = SavedSpot {
            path: PathBuf::from("/p/b.rs"),
            selection: SavedSelection {
                ranges: vec![[1, 4], [9, 7]],
                primary: 1,
            },
            line: 2,
            column: 3,
        };
        let view = |path: &str| SavedView {
            path: PathBuf::from(path),
            selection: SavedSelection {
                ranges: vec![[0, 0]],
                primary: 0,
            },
            top: 5,
            jumps: vec![spot.clone()],
            jump_position: 1,
        };
        let window = SavedWindow {
            layout: SavedLayout::Split {
                axis: SavedAxis::Vertical,
                children: vec![
                    SavedLayout::View(view("/p/a.rs")),
                    SavedLayout::Split {
                        axis: SavedAxis::Horizontal,
                        children: vec![
                            SavedLayout::View(view("/p/b.rs")),
                            SavedLayout::View(view("/p/a.rs")),
                        ],
                    },
                ],
            },
            focused: 2,
            docks: SavedDocks {
                left: SavedDock::default(),
                right: SavedDock {
                    open: true,
                    size: Some(50),
                    active: Some("problems".to_owned()),
                    panels: vec!["problems".to_owned()],
                },
                bottom: SavedDock::default(),
            },
            focus_panel: Some(SavedPanel {
                kind: "problems".to_owned(),
            }),
        };
        Workspace {
            version: SESSION_VERSION,
            root: PathBuf::from("/p"),
            windows: vec![
                window,
                SavedWindow {
                    layout: SavedLayout::View(view("/p/b.rs")),
                    focused: 0,
                    docks: SavedDocks::default(),
                    focus_panel: None,
                },
            ],
            active: 1,
            marks: BTreeMap::from([('a', spot)]),
        }
    }

    #[test]
    fn saved_types_round_trip_through_json() {
        let workspace = sample_workspace();
        let text = json(&workspace);
        let back: Workspace = serde_json::from_str(&text).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(back, workspace);
        let history = History {
            version: SESSION_VERSION,
            commands: lines(&["w", "q"]),
            searches: lines(&["fn"]),
            registers: BTreeMap::from([('a', lines(&["x", "y\n"])), ('"', lines(&["z"]))]),
            palette: lines(&["split_vertical", ":write"]),
            picker: BTreeMap::from([("files".to_owned(), lines(&["main"]))]),
            frecency: vec![Visit {
                path: PathBuf::from("/w/a.rs"),
                count: 2.5,
                last: 7,
            }],
        };
        let back: History =
            serde_json::from_str(&json(&history)).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(back, history);
    }

    #[test]
    fn other_versions_and_wrong_shapes_are_refused() {
        let versioned: Versioned =
            serde_json::from_str(r#"{"version":2,"other":1}"#).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(versioned.check(), Err(VersionError(2)));
        assert_eq!(VersionError(2).to_string(), "version 2 is not 1");
        assert_eq!(Versioned { version: 1 }.check(), Ok(()));
        let text = json(&sample_workspace());
        for bad in [
            text.replace("\"focused\"", "\"focus\""),
            text.replace("\"jump-position\":1", "\"jump-position\":\"1\""),
            r#"{"version":1}"#.to_owned(),
        ] {
            assert!(serde_json::from_str::<Workspace>(&bad).is_err(), "{bad}");
        }
        let bad = r#"{"version":1,"commands":[],"searches":[],"registers":{"ab":[]},"palette":[]}"#;
        assert!(serde_json::from_str::<History>(bad).is_err());
    }

    #[test]
    fn a_bad_selection_reads_as_a_cursor_at_zero() {
        let none = SavedSelection {
            ranges: Vec::new(),
            primary: 0,
        };
        assert_eq!(none.selection(), Selection::point(0));
        let outside = SavedSelection {
            ranges: vec![[1, 2]],
            primary: 1,
        };
        assert_eq!(outside.selection(), Selection::point(0));
        let selection = Selection::new(vec![Range::new(5, 3), Range::new(8, 8)], 1)
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(SavedSelection::from(&selection).selection(), selection);
    }

    #[test]
    fn disjoint_lists_put_this_run_last() {
        let merged = run(&["c", "d"], &[]).merge(Some(&file(&["a", "b"])));
        assert_eq!(merged.commands, ["a", "b", "c", "d"]);
        assert_eq!(merged.version, SESSION_VERSION);
        assert_eq!(run(&["c"], &[]).merge(None).commands, ["c"]);
    }

    #[test]
    fn overlapping_lists_keep_this_runs_order() {
        let merged = run(&["b", "a", "e"], &[]).merge(Some(&file(&["a", "b", "c"])));
        assert_eq!(merged.commands, ["c", "b", "a", "e"]);
        let repeated = run(&["w", "q", "w"], &[]).merge(None);
        assert_eq!(repeated.commands, ["q", "w"]);
    }

    #[test]
    fn the_oldest_go_past_the_cap() {
        let old: Vec<String> = (0..HISTORY_LEN).map(|n| format!("f{n}")).collect();
        let old: Vec<&str> = old.iter().map(String::as_str).collect();
        let merged = run(&["new"], &[]).merge(Some(&file(&old)));
        assert_eq!(merged.commands.len(), HISTORY_LEN);
        assert_eq!(merged.commands[0], "f1");
        assert_eq!(merged.commands[HISTORY_LEN - 1], "new");
    }

    #[test]
    fn the_palette_is_newest_first() {
        let mut here = run(&[], &[]);
        here.history.palette = lines(&["x", "y"]);
        let there = History {
            palette: lines(&["y", "z"]),
            ..file(&[])
        };
        assert_eq!(here.merge(Some(&there)).palette, ["x", "y", "z"]);
        let many: Vec<String> = (0..RECENT_COMMANDS).map(|n| format!("c{n}")).collect();
        let there = History {
            palette: many,
            ..file(&[])
        };
        let merged = here.merge(Some(&there)).palette;
        assert_eq!(merged.len(), RECENT_COMMANDS);
        assert_eq!(merged[..3], ["x", "y", "c0"]);
    }

    #[test]
    fn registers_set_here_win_and_the_rest_keep_the_files() {
        let mut here = run(&[], &['a', 'c']);
        here.history.registers = BTreeMap::from([('a', lines(&["new"])), ('b', lines(&["mine"]))]);
        let there = History {
            registers: BTreeMap::from([
                ('a', lines(&["old"])),
                ('b', lines(&["theirs"])),
                ('c', lines(&["gone"])),
                ('+', lines(&["clip"])),
                ('d', vec!["x".repeat(REGISTER_CAP + 1)]),
            ]),
            ..file(&[])
        };
        let merged = here.merge(Some(&there)).registers;
        assert_eq!(
            merged,
            BTreeMap::from([('a', lines(&["new"])), ('b', lines(&["theirs"]))])
        );
    }

    #[test]
    fn kept_registers() {
        for name in ['"', 'a', 'z'] {
            assert!(is_kept_register(name), "{name}");
        }
        for name in ['_', '+', '*', '/', 'A', '0'] {
            assert!(!is_kept_register(name), "{name}");
        }
    }

    fn list() -> impl Strategy<Value = Vec<String>> {
        prop::collection::vec("[a-e]{1,2}", 0..40)
    }

    proptest! {
        #[test]
        fn merging_keeps_no_duplicates_and_is_idempotent(
            here in list(),
            there in list(),
        ) {
            let cap = 20;
            let merged = merge_list(&there, &here, cap);
            prop_assert!(merged.len() <= cap);
            let unique: BTreeSet<&String> = merged.iter().collect();
            prop_assert_eq!(unique.len(), merged.len());
            let here_unique: BTreeSet<&String> = here.iter().collect();
            if here_unique.len() <= cap {
                for line in &here {
                    prop_assert!(merged.contains(line));
                }
            }
            prop_assert_eq!(merge_list(&merged, &here, cap), merged);
        }
    }
}
