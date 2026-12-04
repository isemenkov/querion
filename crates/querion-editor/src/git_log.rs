//! The git log: a read-only document Querion generates, one line per
//! commit, filled batch by batch by a job of the binary that lays the
//! graph out; the gutter draws the graph, the text badges the refs.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::ops;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};

use querion_core::{Range, Rope, RopeSlice, Selection};
use querion_git::{Commit, Details, Graph, ObjectId, Order, RefEntry, RefKind, Repo, Row, RowSet};

use crate::command::{Command, Context, Scope};
use crate::cursor::cursor_position;
use crate::document::{DocumentId, ReadOnly};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::input::KeyPress;
use crate::markup::{Markup, Role};
use crate::picker::{Cell, CellStyle, Item, Items, PickerKind, RefsMode, Target};
use crate::register::CLIPBOARD;
use crate::request::Request;
use crate::rows::Top;
use crate::view::ViewId;

/// The log document's name; a filtered log adds `: <ref>`.
pub const LOG_NAME: &str = "git log";
/// Commits the load job sends at a time.
pub const LOG_BATCH: usize = 2_000;
/// Rows before the end where the next batch is asked for.
pub const LOG_AHEAD: usize = 1_000;
/// Chars the author column takes at most.
pub const AUTHOR_CHARS: usize = 20;
const DATE_CHARS: usize = 10;
const HASH_CHARS: usize = 7;
const GAP: &str = "  ";
/// Chars refs and subject need before lines are padded and cut.
const MIN_SUBJECT: usize = 24;
const NOT_OPEN: &str = "the git log is not open";
pub(crate) const NOT_IN_LOG: &str = "not in the git log";

pub(crate) const BUILTIN: [Command; 8] = [
    Command {
        name: "git_log",
        doc: "Show the git log of the focused document's repository.",
        run: git_log,
        scope: Scope::Global,
    },
    Command {
        name: "git_log_refresh",
        doc: "Load the git log again if a branch, tag or HEAD moved.",
        run: git_log_refresh,
        scope: Scope::Global,
    },
    Command {
        name: "git_log_branches",
        doc: "Pick a branch or tag and go to its commit in the git log.",
        run: git_log_branches,
        scope: Scope::Global,
    },
    Command {
        name: "git_log_filter",
        doc: "Pick a branch or tag and show only its history in the git log.",
        run: git_log_filter,
        scope: Scope::Global,
    },
    Command {
        name: "git_log_details",
        doc: "Show the details of the commit under the cursor in the git log.",
        run: git_log_details,
        scope: Scope::Global,
    },
    Command {
        name: "git_log_copy_hash",
        doc: "Copy the full hash of the commit under each cursor in the git log.",
        run: git_log_copy_hash,
        scope: Scope::Global,
    },
    Command {
        name: "git_log_order",
        doc: "Switch the git log between topological and date order.",
        run: git_log_order,
        scope: Scope::Global,
    },
    Command {
        name: "git_log_switch",
        doc: "Switch to the branch or tag on the commit under the cursor in the git log, or detach HEAD there.",
        run: git_log_switch,
        scope: Scope::Global,
    },
];

/// The layout of one load, shared by the job laying commits out and
/// the editor asking for ancestries.
#[derive(Clone)]
pub struct SharedGraph(Arc<Mutex<Graph>>);

impl SharedGraph {
    #[must_use]
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(Graph::new(std::iter::empty()))))
    }

    /// A panic while it was locked leaves the layout as it was.
    pub fn lock(&self) -> MutexGuard<'_, Graph> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Default for SharedGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for SharedGraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedGraph").finish_non_exhaustive()
    }
}

impl PartialEq for SharedGraph {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SharedGraph {}

/// Where a load finds its repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogStart {
    /// The repository holding `path`, else the one holding `dir`.
    Discover {
        path: Option<PathBuf>,
        dir: PathBuf,
    },
    Repo(Repo),
}

/// The refs and `HEAD` a load saw; a refresh compares them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RefsState {
    pub refs: Vec<RefEntry>,
    pub head: Option<ObjectId>,
}

/// What the refs are read for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefsFor {
    /// The ref picker; `filter` adds an `all refs` row and reloads.
    Picker { filter: bool },
    /// A reload when they moved.
    Refresh,
}

/// One commit and its graph row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRow {
    pub commit: Commit,
    pub graph: Row,
}

/// Commits a load read, with what its first batch also carries.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LogBatch {
    /// Set on the first batch.
    pub repo: Option<Repo>,
    /// Set on the first batch.
    pub refs: Option<RefsState>,
    pub rows: Vec<LogRow>,
    /// The log ended.
    pub done: bool,
}

/// What one line shows beside its commit: the refs at its start and
/// where the author column starts, in chars from the line start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineInfo {
    pub refs: Vec<(ops::Range<usize>, RefKind)>,
    pub right: Option<usize>,
}

#[derive(Debug, Clone)]
struct Line {
    row: LogRow,
    info: LineInfo,
}

#[derive(Debug, Clone)]
struct Jump {
    target: ObjectId,
    name: String,
}

/// A load asked for whose first batch has not come.
#[derive(Debug, Clone)]
struct Loading {
    graph: SharedGraph,
    /// The commit each view showing the log was on.
    keep: Vec<(ViewId, Option<ObjectId>)>,
    /// The commit the last view on the log was on when it left it, and
    /// the rows its top was above that.
    left: Option<(ObjectId, usize)>,
}

/// The open git log.
#[derive(Debug)]
pub(crate) struct GitLog {
    document: Option<DocumentId>,
    repo: Option<Repo>,
    order: Order,
    scope: Option<String>,
    /// The newest load asked for.
    load: u64,
    loading: Option<Loading>,
    graph: SharedGraph,
    lines: Vec<Line>,
    lanes: usize,
    /// The text columns lines are padded to.
    width: usize,
    /// Unix seconds dates are relative to.
    now: i64,
    done: bool,
    asked: bool,
    refs: Option<RefsState>,
    refreshing: bool,
    /// A picker to open once the log is loaded.
    picker: Option<bool>,
    jump: Option<Jump>,
    /// What commits rewritten since the rows loaded became.
    moved: BTreeMap<ObjectId, ObjectId>,
    /// The commits the last reload did not find: of the views on the
    /// log, and where it was left, without a view.
    lost: Vec<(Option<ViewId>, ObjectId)>,
    highlight: RefCell<Option<(u32, u32, Rc<RowSet>)>>,
}

impl GitLog {
    pub(crate) const fn load(&self) -> u64 {
        self.load
    }

    fn line(&self, n: usize) -> Option<&Line> {
        self.lines.get(n)
    }

    /// Whether the refs last read have `HEAD` at one of the new commits
    /// of `moved`.
    fn shows_head_of(&self, moved: &BTreeMap<ObjectId, ObjectId>) -> bool {
        self.refs
            .as_ref()
            .and_then(|refs| refs.head.as_ref())
            .is_some_and(|head| moved.values().any(|new| new == head))
    }
}

/// A read-only view of the open log for drawing.
#[derive(Debug, Clone, Copy)]
pub struct LogView<'a> {
    log: &'a GitLog,
}

impl<'a> LogView<'a> {
    /// Rows loaded; line `n` of the document is row `n`.
    #[must_use]
    pub fn len(&self) -> usize {
        self.log.lines.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.log.lines.is_empty()
    }

    /// The widest graph row loaded, in lanes; at least 1.
    #[must_use]
    pub fn lanes(&self) -> usize {
        self.log.lanes.max(1)
    }

    #[must_use]
    pub fn graph_row(&self, n: usize) -> Option<&'a Row> {
        self.log.line(n).map(|line| &line.row.graph)
    }

    #[must_use]
    pub fn commit(&self, n: usize) -> Option<&'a Commit> {
        self.log.line(n).map(|line| &line.row.commit)
    }

    #[must_use]
    pub fn info(&self, n: usize) -> Option<&'a LineInfo> {
        self.log.line(n).map(|line| &line.info)
    }
}

/// `5 min`, `3 h`, `2 d`, then the UTC date `2026-10-02`, of `time` seen
/// at `now`.
#[must_use]
pub fn relative_date(now: i64, time: i64) -> String {
    let age = now.saturating_sub(time).max(0);
    match age {
        0..3_600 => format!("{} min", age / 60),
        3_600..86_400 => format!("{} h", age / 3_600),
        86_400..2_592_000 => format!("{} d", age / 86_400),
        _ => civil_date(time),
    }
}

/// The UTC date of Unix seconds `time`, `YYYY-MM-DD`.
#[must_use]
pub fn civil_date(time: i64) -> String {
    let days = time.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn cut(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(chars.saturating_sub(1)).collect();
    if chars > 0 {
        out.push('…');
    }
    out
}

fn short(id: &ObjectId) -> &str {
    &id.as_str()[..HASH_CHARS]
}

/// A commit's line: `<refs> <subject>` padded to `width` chars, then
/// author, date and short hash; the subject cut when it does not fit, no
/// padding when that would leave it fewer than `MIN_SUBJECT` chars.
#[must_use]
pub fn line_text(commit: &Commit, width: usize, now: i64) -> (String, LineInfo) {
    let mut left = String::new();
    let mut refs = Vec::new();
    let mut chars = 0;
    for r in &commit.refs {
        let len = r.name.chars().count();
        refs.push((chars..chars + len, r.kind));
        left.push_str(&r.name);
        left.push(' ');
        chars += len + 1;
    }
    let subject: String = commit
        .subject
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    left.push_str(&subject);
    let right = format!(
        "{:<AUTHOR_CHARS$}{GAP}{:>DATE_CHARS$}{GAP}{}",
        cut(&commit.author, AUTHOR_CHARS),
        relative_date(now, commit.time),
        short(&commit.id)
    );
    let right_chars = AUTHOR_CHARS + DATE_CHARS + HASH_CHARS + 2 * GAP.len();
    let room = width.saturating_sub(right_chars + GAP.len());
    let left = if room >= MIN_SUBJECT {
        let cut_left = cut(&left, room);
        let len = cut_left.chars().count();
        if cut_left.len() != left.len() {
            let shown = len - 1;
            for (range, _) in &mut refs {
                range.end = range.end.min(shown);
            }
            refs.retain(|(range, _)| range.start < range.end);
        }
        format!("{cut_left}{}", " ".repeat(room - len))
    } else {
        left
    };
    let start = left.chars().count() + GAP.len();
    (
        format!("{left}{GAP}{right}"),
        LineInfo {
            refs,
            right: Some(start),
        },
    )
}

fn now_seconds(editor: &Editor) -> i64 {
    i64::try_from((editor.pickers.clock)()).unwrap_or(i64::MAX)
}

impl Editor {
    /// The open log if `document` is its document.
    #[must_use]
    pub fn git_log_view(&self, document: DocumentId) -> Option<LogView<'_>> {
        let log = self.window.git_log.as_ref()?;
        (log.document == Some(document)).then_some(LogView { log })
    }

    /// The log document, once its first batch came.
    #[must_use]
    pub fn git_log_document(&self) -> Option<DocumentId> {
        self.window.git_log.as_ref()?.document
    }

    /// Rows of the ancestry of the commit under the view's primary
    /// cursor and the lines carrying its edges, when the view shows the
    /// log.
    #[must_use]
    pub fn git_log_highlight(&self, view: ViewId) -> Option<Rc<RowSet>> {
        let log = self.window.git_log.as_ref()?;
        let view = self.views.get(&view)?;
        if log.document != Some(view.document) || log.lines.is_empty() {
            return None;
        }
        let text = self.documents.get(&view.document)?.rope.slice(..);
        let line = text.char_to_line(cursor_position(text, view.selection.primary()));
        let row = u32::try_from(line).ok()?;
        let rows = u32::try_from(log.lines.len()).ok()?;
        if let Some((at, count, set)) = log.highlight.borrow().as_ref()
            && *at == row
            && *count == rows
        {
            return Some(Rc::clone(set));
        }
        let set = Rc::new(log.graph.lock().ancestors(row));
        *log.highlight.borrow_mut() = Some((row, rows, Rc::clone(&set)));
        Some(set)
    }

    /// `git_log`: shows the log, loading it first when it is not
    /// open.
    pub(crate) fn open_git_log(&mut self, picker: Option<bool>) {
        if let Some(log) = &mut self.window.git_log {
            if let Some(document) = log.document {
                self.show_document(document).ok();
                if let Some(filter) = picker {
                    self.ask_refs(RefsFor::Picker { filter });
                }
            } else if picker.is_some() {
                log.picker = picker;
            }
            return;
        }
        self.log_loads += 1;
        let graph = SharedGraph::new();
        let path = self.focused_document().path().map(PathBuf::from);
        self.requests.push(Request::GitLogLoad {
            load: self.log_loads,
            start: LogStart::Discover {
                path,
                dir: self.working_dir.clone(),
            },
            order: Order::Topo,
            scope: None,
            graph: graph.clone(),
        });
        self.window.git_log = Some(GitLog {
            document: None,
            repo: None,
            order: Order::Topo,
            scope: None,
            load: self.log_loads,
            loading: Some(Loading {
                graph: graph.clone(),
                keep: Vec::new(),
                left: None,
            }),
            graph,
            lines: Vec::new(),
            lanes: 0,
            width: self.focused_view().width,
            now: now_seconds(self),
            done: false,
            asked: false,
            refs: None,
            refreshing: false,
            picker,
            jump: None,
            moved: BTreeMap::new(),
            lost: Vec::new(),
            highlight: RefCell::new(None),
        });
    }

    /// Loads the log again from the top with `scope` and `order`.
    fn reload_log(&mut self, scope: Option<String>, order: Order) {
        let Some(log) = &self.window.git_log else {
            return;
        };
        let (Some(document), Some(repo)) = (log.document, log.repo.clone()) else {
            return;
        };
        let keep = self
            .views
            .iter()
            .filter(|(_, view)| view.document == document)
            .map(|(&id, view)| {
                let text = self.documents[&document].rope.slice(..);
                let line = text.char_to_line(cursor_position(text, view.selection.primary()));
                (id, log.line(line).map(|line| line.row.commit.id.clone()))
            })
            .collect();
        let left = self.documents[&document]
            .left
            .as_ref()
            .and_then(|(selection, top)| {
                let text = self.documents[&document].rope.slice(..);
                let line = text.char_to_line(cursor_position(text, selection.primary()));
                let id = log.line(line)?.row.commit.id.clone();
                Some((id, line.saturating_sub(*top)))
            });
        self.log_loads += 1;
        let load = self.log_loads;
        let graph = SharedGraph::new();
        self.requests.push(Request::GitLogLoad {
            load,
            start: LogStart::Repo(repo),
            order,
            scope: scope.clone(),
            graph: graph.clone(),
        });
        let Some(log) = &mut self.window.git_log else {
            return;
        };
        log.load = load;
        log.order = order;
        log.scope = scope;
        log.loading = Some(Loading { graph, keep, left });
        log.asked = false;
        log.jump = None;
        log.refreshing = false;
    }

    /// A batch of load `load`; dropped unless it is the newest load.
    /// The first batch of a load replaces the text, opening the log
    /// document on the first load. True when taken.
    pub(crate) fn git_log_batch_here(&mut self, load: u64, batch: LogBatch) -> bool {
        let now = now_seconds(self);
        let Some(log) = &mut self.window.git_log else {
            return false;
        };
        if log.load != load {
            return false;
        }
        log.asked = false;
        log.done = batch.done;
        let first = log.loading.take();
        if let Some(repo) = batch.repo {
            log.repo = Some(repo);
        }
        if let Some(refs) = batch.refs {
            log.refs = Some(refs);
        }
        if let Some(loading) = &first {
            log.graph = loading.graph.clone();
            log.lines.clear();
            log.lanes = 0;
            log.now = now;
            *log.highlight.borrow_mut() = None;
        }
        let width = log.width;
        let start = log.lines.len();
        for row in batch.rows {
            let (_, info) = line_text(&row.commit, width, log.now);
            let lanes = row
                .graph
                .segments
                .iter()
                .map(|s| usize::from(s.from_lane.max(s.to_lane)) + 1)
                .chain(row.graph.cuts.iter().map(|c| usize::from(c.lane) + 1))
                .chain([usize::from(row.graph.lane) + 1])
                .max()
                .unwrap_or(1);
            log.lanes = log.lanes.max(lanes);
            log.lines.push(Line { row, info });
        }
        let text: Vec<String> = log.lines[start..]
            .iter()
            .map(|line| line_text(&line.row.commit, width, log.now).0)
            .collect();
        let name = match &log.scope {
            Some(scope) => format!("{LOG_NAME}: {scope}"),
            None => LOG_NAME.to_owned(),
        };
        let picker = log.picker.take();
        let document = if let Some(document) = log.document {
            document
        } else {
            let document = self.open_document(Rope::new(), None);
            if let Some(doc) = self.documents.get_mut(&document) {
                doc.read_only = Some(ReadOnly::Generated);
            }
            if let Some(log) = &mut self.window.git_log {
                log.document = Some(document);
            }
            self.show_document(document).ok();
            document
        };
        if let Some(doc) = self.documents.get_mut(&document) {
            doc.generated = Some(name);
        }
        let joined = text.join("\n");
        if first.is_some() {
            self.set_log_text(document, Rope::from(joined.as_str()));
        } else if !joined.is_empty()
            && let Some(doc) = self.documents.get_mut(&document)
        {
            let joined = if doc.rope.len_chars() == 0 {
                joined
            } else {
                format!("\n{joined}")
            };
            doc.append_generated(&joined);
        }
        if let Some(loading) = first {
            self.keep_log_cursors(document, loading);
        }
        if let Some(filter) = picker {
            self.ask_refs(RefsFor::Picker { filter });
        }
        self.settle_log_jump();
        true
    }

    /// Replaces the log's text; views on it go to its first line.
    fn set_log_text(&mut self, document: DocumentId, rope: Rope) {
        let Some(doc) = self.documents.get_mut(&document) else {
            return;
        };
        doc.rope = rope;
        doc.line_spans.get_mut().clear();
        doc.history = querion_core::History::new(doc.rope.len_chars());
        doc.saved = Some(doc.history.current());
        doc.version += 1;
        doc.left = None;
        for view in self.views.values_mut() {
            if view.document == document {
                view.selection = Selection::point(0);
                view.top = Top::default();
                view.sticky = None;
                view.expansions = None;
            }
        }
        self.clear_hits();
    }

    /// Puts the cursors back on the commits they were on before a
    /// reload, or what those became; a view that came to the log since
    /// goes where the log was left.
    fn keep_log_cursors(&mut self, document: DocumentId, loading: Loading) {
        let mut keep: BTreeMap<ViewId, ObjectId> = self
            .views
            .iter()
            .filter(|(_, view)| view.document == document)
            .filter_map(|(&view, _)| Some((view, loading.left.as_ref()?.0.clone())))
            .collect();
        for (view, id) in loading.keep {
            match id {
                Some(id) => keep.insert(view, id),
                None => keep.remove(&view),
            };
        }
        let mut lost = Vec::new();
        for (view, id) in keep {
            match self.kept_log_row(&id) {
                Some(line) => self.put_log_cursor(view, document, line),
                None => lost.push((Some(view), id)),
            }
        }
        if let Some((id, above)) = loading.left {
            match self.kept_log_row(&id) {
                Some(line) => self.leave_log_at(document, line, above),
                None => lost.push((None, id)),
            }
        }
        if let Some(log) = &mut self.window.git_log {
            log.lost = lost;
            if log.shows_head_of(&log.moved) {
                log.moved.clear();
            }
        }
    }

    /// The row of what `id` became, else of `id`.
    fn kept_log_row(&self, id: &ObjectId) -> Option<usize> {
        let moved = self.window.git_log.as_ref()?.moved.get(id);
        moved
            .and_then(|new| self.log_row_of(new))
            .or_else(|| self.log_row_of(id))
    }

    /// The next view to show the log starts at `line`, its top `above`
    /// rows over it.
    fn leave_log_at(&mut self, document: DocumentId, line: usize, above: usize) {
        if let Some(doc) = self.documents.get_mut(&document)
            && line < doc.rope.len_lines()
        {
            let pos = doc.rope.line_to_char(line);
            doc.left = Some((Selection::point(pos), line.saturating_sub(above)));
        }
    }

    /// Commits of `repo` were rewritten, `moved` from old to new id: the
    /// cursors on the old ones go to the new ones, now in a log that has
    /// them already, else once it is loaded again.
    pub(crate) fn move_log_commits(&mut self, repo: &Repo, moved: &BTreeMap<ObjectId, ObjectId>) {
        self.in_every_window(|editor| editor.move_log_commits_here(repo, moved));
    }

    fn move_log_commits_here(&mut self, repo: &Repo, moved: &BTreeMap<ObjectId, ObjectId>) {
        let Some(log) = &mut self.window.git_log else {
            return;
        };
        let of_repo = log
            .repo
            .as_ref()
            .is_some_and(|of| of.common_dir == repo.common_dir);
        if !of_repo {
            return;
        }
        if log.loading.is_some() || !log.shows_head_of(moved) {
            for new in log.moved.values_mut() {
                if let Some(newer) = moved.get(new) {
                    *new = newer.clone();
                }
            }
            log.moved
                .extend(moved.iter().map(|(old, new)| (old.clone(), new.clone())));
            return;
        }
        let Some(document) = log.document else {
            return;
        };
        for (view, id) in std::mem::take(&mut log.lost) {
            let line = moved.get(&id).and_then(|new| self.log_row_of(new));
            let Some(line) = line else {
                continue;
            };
            match view {
                Some(view) => {
                    let untouched = self.views.get(&view).is_some_and(|v| {
                        v.document == document && v.selection == Selection::point(0)
                    });
                    if untouched {
                        self.put_log_cursor(view, document, line);
                    }
                }
                None => self.leave_log_at(document, line, 0),
            }
        }
    }

    fn log_row_of(&self, id: &ObjectId) -> Option<usize> {
        self.window
            .git_log
            .as_ref()?
            .lines
            .iter()
            .position(|line| line.row.commit.id == *id)
    }

    fn put_log_cursor(&mut self, view: ViewId, document: DocumentId, line: usize) {
        let Some(doc) = self.documents.get(&document) else {
            return;
        };
        if line >= doc.rope.len_lines() {
            return;
        }
        let pos = doc.rope.line_to_char(line);
        if let Some(v) = self.views.get_mut(&view)
            && v.document == document
        {
            v.selection = Selection::point(pos);
            v.sticky = None;
            v.expansions = None;
        }
        self.scroll_to_cursor(view);
    }

    /// Load `load` failed; a log not shown yet is dropped.
    pub(crate) fn git_log_failed_here(&mut self, load: u64, message: &str) -> bool {
        let Some(log) = &mut self.window.git_log else {
            return false;
        };
        if log.load != load {
            return false;
        }
        log.asked = false;
        log.loading = None;
        log.jump = None;
        if log.document.is_none() {
            self.window.git_log = None;
        } else {
            log.done = true;
        }
        self.set_message(message);
        true
    }

    /// Pads the log's lines to the widest view showing it when that
    /// width changed; cursors keep their line and column.
    pub(crate) fn fit_git_log(&mut self) {
        let Some(log) = &self.window.git_log else {
            return;
        };
        let Some(document) = log.document else {
            return;
        };
        let width = self
            .views
            .values()
            .filter(|view| view.document == document)
            .map(|view| view.width)
            .max()
            .unwrap_or(0);
        if width == 0 || width == log.width {
            return;
        }
        let now = log.now;
        let mut lines = Vec::with_capacity(log.lines.len());
        let mut infos = Vec::with_capacity(log.lines.len());
        for line in &log.lines {
            let (text, info) = line_text(&line.row.commit, width, now);
            lines.push(text);
            infos.push(info);
        }
        let rope = Rope::from(lines.join("\n").as_str());
        if let Some(log) = &mut self.window.git_log {
            log.width = width;
            for (line, info) in log.lines.iter_mut().zip(infos) {
                line.info = info;
            }
        }
        let Some(doc) = self.documents.get_mut(&document) else {
            return;
        };
        let old = std::mem::replace(&mut doc.rope, rope);
        doc.history = querion_core::History::new(doc.rope.len_chars());
        doc.saved = Some(doc.history.current());
        doc.version += 1;
        let new = doc.rope.clone();
        if let Some((selection, _)) = &mut doc.left {
            *selection = remap(old.slice(..), new.slice(..), selection);
        }
        for view in self.views.values_mut() {
            if view.document == document {
                view.selection = remap(old.slice(..), new.slice(..), &view.selection);
                view.sticky = None;
                view.expansions = None;
            }
        }
        self.clear_hits();
    }

    /// The log document closed: its load stops.
    pub(crate) fn git_log_closed(&mut self, document: DocumentId) {
        let mut stopped = Vec::new();
        for window in self.all_windows_mut() {
            if let Some(log) = window.git_log.take_if(|log| log.document == Some(document)) {
                stopped.push(log.load);
            }
        }
        for load in stopped {
            self.requests.push(Request::GitLogStop { load });
        }
    }

    /// Asks for the next batch when a view on the log comes within
    /// `LOG_AHEAD` rows of its end, or a jump waits for a commit.
    pub(crate) fn queue_log_more(&mut self) {
        let Some(log) = &self.window.git_log else {
            return;
        };
        let Some(document) = log.document else {
            return;
        };
        if log.done || log.asked || log.loading.is_some() {
            return;
        }
        let Some(doc) = self.documents.get(&document) else {
            return;
        };
        let text = doc.rope.slice(..);
        let near = self
            .views
            .values()
            .filter(|view| view.document == document)
            .any(|view| {
                let cursor = text.char_to_line(cursor_position(text, view.selection.primary()));
                let bottom = view.top.line + view.height;
                cursor.max(bottom) + LOG_AHEAD >= log.lines.len()
            });
        if near || log.jump.is_some() {
            let load = log.load;
            if let Some(log) = &mut self.window.git_log {
                log.asked = true;
            }
            self.requests.push(Request::GitLogMore { load });
        }
    }

    /// Reads the refs again when the log is open: on focus, a change in
    /// the git dir or `git_log_refresh`.
    pub fn refresh_git_log(&mut self) {
        self.in_every_window(|editor| editor.ask_refs(RefsFor::Refresh));
    }

    /// Whether the open log is of the repository with this git dir.
    #[must_use]
    pub fn git_log_repo(&self) -> Option<&Repo> {
        self.window.git_log.as_ref()?.repo.as_ref()
    }

    fn ask_refs(&mut self, purpose: RefsFor) {
        let Some(log) = &mut self.window.git_log else {
            return;
        };
        let Some(repo) = log.repo.clone() else {
            return;
        };
        if purpose == RefsFor::Refresh {
            if log.refreshing || log.loading.is_some() {
                return;
            }
            log.refreshing = true;
        }
        self.requests.push(Request::GitLogRefs {
            load: log.load,
            repo,
            purpose,
        });
    }

    /// The refs read for `purpose`: a refresh reloads the log when they
    /// moved since its load, a picker lists them.
    pub(crate) fn git_log_refs_here(
        &mut self,
        load: u64,
        purpose: RefsFor,
        result: Result<RefsState, String>,
    ) -> bool {
        let Some(log) = &mut self.window.git_log else {
            return false;
        };
        if purpose == RefsFor::Refresh {
            log.refreshing = false;
        }
        if log.load != load {
            return false;
        }
        let state = match result {
            Ok(state) => state,
            Err(message) => {
                if let Some(picker) = &mut self.window.picker
                    && matches!(picker.kind(), PickerKind::Refs { .. })
                {
                    picker.stop_walking();
                }
                self.set_message(message);
                return true;
            }
        };
        match purpose {
            RefsFor::Refresh => {
                if log.refs.as_ref() != Some(&state) {
                    let (scope, order) = (log.scope.clone(), log.order);
                    log.refs = Some(state);
                    self.reload_log(scope, order);
                }
            }
            RefsFor::Picker { filter } => {
                let kind = log_picker(filter);
                let items = ref_items(&state.refs, filter, false);
                match &mut self.window.picker {
                    Some(picker) if *picker.kind() == kind => {
                        picker.append(items.into_iter().collect(), true);
                    }
                    Some(_) => {}
                    None => {
                        self.open_picker(kind, Items::default(), true);
                        if let Some(picker) = &mut self.window.picker {
                            picker.append(items.into_iter().collect(), true);
                        }
                    }
                }
            }
        }
        true
    }

    /// Opens the ref picker over the refs read again, for a resume.
    pub(crate) fn resume_refs_picker(&mut self, filter: bool) -> bool {
        let wanted = self
            .window
            .git_log
            .as_ref()
            .is_some_and(|log| log.repo.is_some() && log.document.is_some());
        if !wanted {
            self.set_message(NOT_OPEN);
            return false;
        }
        self.open_picker(log_picker(filter), Items::default(), true);
        self.ask_refs(RefsFor::Picker { filter });
        true
    }

    /// A ref picker row chosen: jump to the ref's commit, or reload over
    /// it.
    pub(crate) fn accept_ref(&mut self, target: &Target, filter: bool) {
        let Some(log) = &self.window.git_log else {
            self.set_message(NOT_OPEN);
            return;
        };
        let order = log.order;
        if filter {
            let scope = match target {
                Target::Ref { name, .. } => Some(name.clone()),
                _ => None,
            };
            self.reload_log(scope, order);
            return;
        }
        let Target::Ref { name, target, .. } = target else {
            return;
        };
        if let Some(document) = log.document {
            self.show_document(document).ok();
        }
        if let Some(log) = &mut self.window.git_log {
            log.jump = Some(Jump {
                target: target.clone(),
                name: name.clone(),
            });
        }
        self.settle_log_jump();
    }

    /// Lands a waiting jump once its commit is loaded; when the log ended
    /// without it, says so.
    fn settle_log_jump(&mut self) {
        let Some(log) = &self.window.git_log else {
            return;
        };
        let (Some(jump), Some(document)) = (&log.jump, log.document) else {
            return;
        };
        if let Some(line) = self.log_row_of(&jump.target.clone()) {
            if let Some(log) = &mut self.window.git_log {
                log.jump = None;
            }
            if self.focused_view().document == document {
                self.push_jump(self.window.focused);
                self.put_log_cursor(self.window.focused, document, line);
            }
        } else if log.done {
            let name = jump.name.clone();
            if let Some(log) = &mut self.window.git_log {
                log.jump = None;
            }
            self.set_message(format!("{name} is not in the log"));
        }
    }

    /// Whether a jump in a window's log waits for a commit not loaded yet.
    #[must_use]
    pub fn git_log_jumping(&self) -> bool {
        self.all_windows()
            .filter_map(|window| window.git_log.as_ref())
            .any(|log| log.jump.is_some())
    }

    /// `Esc` stops a jump that waits for its commit.
    pub(crate) fn log_key(&mut self, press: &KeyPress) -> Option<Result<(), EditorError>> {
        let esc = press.key
            == querion_config::Key::new(
                querion_config::KeyCode::Esc,
                querion_config::Modifiers::NONE,
            );
        let log = self.window.git_log.as_mut()?;
        if esc && log.jump.take().is_some() {
            self.set_message("stopped loading");
            return Some(Ok(()));
        }
        None
    }

    /// The log document and the primary cursor's line when the focused
    /// view shows the log.
    fn focused_log_line(&self) -> Option<(DocumentId, usize)> {
        let log = self.window.git_log.as_ref()?;
        let document = log.document?;
        let view = self.focused_view();
        if view.document != document {
            return None;
        }
        let text = self.documents.get(&document)?.rope.slice(..);
        Some((
            document,
            text.char_to_line(cursor_position(text, view.selection.primary())),
        ))
    }

    /// The log's repository and the commit under the primary cursor when
    /// the focused view shows the log.
    pub(crate) fn focused_log_commit(&self) -> Option<(&Repo, &Commit)> {
        let (_, line) = self.focused_log_line()?;
        let log = self.window.git_log.as_ref()?;
        Some((log.repo.as_ref()?, &log.line(line)?.row.commit))
    }

    fn show_details(&mut self) {
        let Some((_, line)) = self.focused_log_line() else {
            self.set_message(NOT_IN_LOG);
            return;
        };
        let Some(log) = &self.window.git_log else {
            return;
        };
        let (Some(row), Some(repo)) = (log.line(line), log.repo.clone()) else {
            return;
        };
        self.requests.push(Request::GitLogShow {
            load: log.load,
            repo,
            id: row.row.commit.id.clone(),
        });
    }

    /// The answer to `Request::GitLogShow`: a popup at the subject of the
    /// row still under the cursor.
    pub(crate) fn git_log_details_here(
        &mut self,
        load: u64,
        id: &ObjectId,
        result: Result<Details, String>,
    ) -> bool {
        if self
            .window
            .git_log
            .as_ref()
            .is_none_or(|log| log.load != load)
        {
            return false;
        }
        let details = match result {
            Ok(details) => details,
            Err(message) => {
                self.set_message(message);
                return true;
            }
        };
        let Some((document, line)) = self.focused_log_line() else {
            return true;
        };
        let Some(log) = &self.window.git_log else {
            return true;
        };
        let Some(row) = log.line(line) else {
            return true;
        };
        if row.row.commit.id != *id {
            return true;
        }
        let subject: usize = row
            .row
            .commit
            .refs
            .iter()
            .map(|r| r.name.chars().count() + 1)
            .sum();
        let anchor = self.documents[&document].rope.line_to_char(line) + subject;
        let markup = details_markup(&details);
        let view = self.window.focused;
        self.open_info_popup(view, document, anchor, markup);
        true
    }

    fn copy_hashes(&mut self) {
        let Some((document, _)) = self.focused_log_line() else {
            self.set_message(NOT_IN_LOG);
            return;
        };
        let Some(log) = &self.window.git_log else {
            return;
        };
        let text = self.documents[&document].rope.slice(..);
        let mut hashes: Vec<String> = Vec::new();
        for range in &self.focused_view().selection {
            let line = text.char_to_line(cursor_position(text, *range));
            if let Some(row) = log.line(line) {
                hashes.push(row.row.commit.id.to_string());
            }
        }
        let message = match hashes.as_slice() {
            [] => return,
            [one] => format!("copied {}", &one[..HASH_CHARS]),
            many => format!("copied {} hashes", many.len()),
        };
        let values = hashes
            .iter()
            .map(|hash| Rope::from(hash.as_str()))
            .collect();
        self.write_register(CLIPBOARD, values);
        self.set_message(message);
    }

    /// `git_log_switch`: switches to the refs of the commit under the
    /// primary cursor, the current branch and remote `HEAD`s left out.
    fn switch_from_log(&mut self) {
        let Some((_, line)) = self.focused_log_line() else {
            self.set_message(NOT_IN_LOG);
            return;
        };
        let Some(log) = &self.window.git_log else {
            return;
        };
        let (Some(row), Some(repo)) = (log.line(line), log.repo.as_ref()) else {
            return;
        };
        let commit = &row.row.commit;
        let known = log.refs.as_ref().map_or(&[][..], |state| &state.refs[..]);
        let refs: Vec<RefEntry> = commit
            .refs
            .iter()
            .filter(|r| match r.kind {
                RefKind::Head => false,
                RefKind::Remote => !r.name.ends_with("/HEAD"),
                RefKind::Local | RefKind::Tag => true,
            })
            .map(|r| {
                known
                    .iter()
                    .find(|entry| entry.kind == r.kind && entry.name == r.name)
                    .map_or_else(
                        || RefEntry {
                            kind: r.kind,
                            name: r.name.clone(),
                            target: commit.id.clone(),
                            current: false,
                            track: None,
                            date: commit.time,
                        },
                        |entry| RefEntry {
                            current: false,
                            ..entry.clone()
                        },
                    )
            })
            .collect();
        let head = commit
            .refs
            .iter()
            .find(|r| r.kind == RefKind::Head)
            .map(|r| r.name.clone());
        let (root, id) = (repo.root.clone(), commit.id.clone());
        self.switch_at_commit(root, id, &refs, head);
    }

    fn toggle_log_order(&mut self) {
        let Some(log) = &self.window.git_log else {
            self.set_message(NOT_OPEN);
            return;
        };
        if log.document.is_none() {
            return;
        }
        let order = match log.order {
            Order::Topo => Order::Date,
            Order::Date => Order::Topo,
        };
        self.reload_log(log.scope.clone(), order);
    }
}

/// `selection` moved from `old` to `new` text by line and column.
fn remap(old: RopeSlice<'_>, new: RopeSlice<'_>, selection: &Selection) -> Selection {
    let at = |pos: usize| {
        let pos = pos.min(old.len_chars());
        let line = old.char_to_line(pos);
        let column = pos - old.line_to_char(line);
        let line = line.min(new.len_lines().saturating_sub(1));
        let start = new.line_to_char(line);
        let len = querion_core::position::line_content_len(new, line).unwrap_or_default();
        start + column.min(len)
    };
    selection.transform(|range| Range::new(at(range.anchor), at(range.head)))
}

/// The refs picker of the git log, with `filter` to show one's history.
pub(crate) const fn log_picker(filter: bool) -> PickerKind {
    PickerKind::Refs {
        mode: if filter {
            RefsMode::Filter
        } else {
            RefsMode::Jump
        },
    }
}

/// Picker rows of the refs: the current branch first, then by date,
/// newest first; a filter picker starts with `all refs`, and
/// `skip_current` leaves the current branch out.
pub(crate) fn ref_items(refs: &[RefEntry], filter: bool, skip_current: bool) -> Vec<Item> {
    let mut refs: Vec<&RefEntry> = refs
        .iter()
        .filter(|r| !(skip_current && r.current))
        .collect();
    refs.sort_by_key(|r| (!r.current, std::cmp::Reverse(r.date)));
    let mut items = Vec::new();
    if filter {
        items.push(Item::new(
            [
                Cell::styled("", CellStyle::Mark),
                Cell::styled("", CellStyle::Dim),
                Cell::matched("all refs"),
                Cell::styled("", CellStyle::Dim),
            ],
            Target::AllRefs,
        ));
    }
    for r in refs {
        let kind = match r.kind {
            RefKind::Local | RefKind::Head => "branch",
            RefKind::Remote => "remote",
            RefKind::Tag => "tag",
        };
        let track = r
            .track
            .map_or_default(|(ahead, behind)| format!("↑{ahead} ↓{behind}"));
        items.push(Item::new(
            [
                Cell::styled(if r.current { "*" } else { "" }, CellStyle::Mark),
                Cell::styled(kind, CellStyle::Dim),
                Cell::matched(r.name.as_str()),
                Cell::styled(track, CellStyle::Dim),
            ],
            Target::Ref {
                kind: r.kind,
                name: r.name.clone(),
                target: r.target.clone(),
            },
        ));
    }
    items
}

/// Full hash, parents, author with mail, date, message, then the changed
/// files.
#[must_use]
pub fn details_markup(details: &Details) -> Markup {
    let mut markup = Markup::default();
    markup.push_paragraph(vec![(details.id.to_string(), Role::Code)]);
    let parents: Vec<&str> = details.parents.iter().map(short).collect();
    if !parents.is_empty() {
        let label = if parents.len() == 1 {
            "parent "
        } else {
            "parents "
        };
        markup.push_paragraph(vec![
            (label.to_owned(), Role::Dim),
            (parents.join(" "), Role::Code),
        ]);
    }
    markup.push_paragraph(vec![
        (details.author.clone(), Role::Text),
        (format!(" <{}>", details.mail), Role::Dim),
    ]);
    markup.push_paragraph(vec![(details.date.clone(), Role::Dim)]);
    markup.push_rule();
    markup.push_plain(&details.message);
    if !details.files.is_empty() {
        markup.push_rule();
        for file in &details.files {
            let count = |n: Option<u64>| n.map_or_else(|| "-".to_owned(), |n| n.to_string());
            markup.push_paragraph(vec![
                (format!("+{}", count(file.added)), Role::Heading),
                (
                    format!(" −{} ", count(file.deleted)),
                    Role::Severity(crate::Severity::Error),
                ),
                (file.path.clone(), Role::Text),
            ]);
        }
        if details.more > 0 {
            markup.push_paragraph(vec![(format!("and {} more", details.more), Role::Dim)]);
        }
    }
    markup
}

#[allow(clippy::unnecessary_wraps)]
fn git_log(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().open_git_log(None);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_log_refresh(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    if editor.git_log_document().is_none() {
        editor.set_message(NOT_OPEN);
    } else {
        editor.refresh_git_log();
    }
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_log_branches(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().open_git_log(Some(false));
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_log_filter(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().open_git_log(Some(true));
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_log_details(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().show_details();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_log_copy_hash(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().copy_hashes();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_log_switch(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().switch_from_log();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn git_log_order(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().toggle_log_order();
    Ok(())
}

#[cfg(test)]
mod tests {
    use querion_git::Ref;

    use super::*;

    #[test]
    fn a_replaced_log_text_starts_its_highlights_over() {
        let mut editor = Editor::new();
        let document = editor.open_document(Rope::from_str("fn a() {}\n"), None);
        let Some(doc) = editor.documents.get_mut(&document) else {
            panic!("no document");
        };
        doc.set_grammar(Some(querion_syntax::Grammar::Rust));
        let tree = querion_syntax::parse(querion_syntax::Grammar::Rust, &doc.rope, None);
        let (Some(syntax), Some(tree)) = (doc.syntax.as_mut(), tree) else {
            panic!("no tree");
        };
        syntax.set_tree(tree);
        let (Some(syntax), spans) = (doc.syntax.as_ref(), doc.line_spans.get_mut()) else {
            panic!("no syntax");
        };
        spans.fill(syntax, &doc.rope, 0..2);
        assert_eq!(spans.cached(), [0, 1]);
        editor.set_log_text(document, Rope::from_str("fn b() {}\n"));
        assert_eq!(
            editor.documents[&document].line_spans.borrow().cached(),
            Vec::<usize>::new()
        );
    }

    const A: &str = "5abd101ad1b642c3e35bd7cb9c93649d01c4b65d";

    fn commit(refs: Vec<Ref>, subject: &str) -> Commit {
        Commit {
            id: ObjectId::parse(A).unwrap_or_else(|| panic!()),
            parents: Vec::new(),
            refs,
            author: "Ann Author".into(),
            time: 1_000_000,
            subject: subject.into(),
        }
    }

    #[test]
    fn dates_age_from_minutes_to_days_then_dates() {
        let t = 1_794_588_137;
        assert_eq!(relative_date(t + 59, t), "0 min");
        assert_eq!(relative_date(t + 300, t), "5 min");
        assert_eq!(relative_date(t + 3 * 3_600 + 5, t), "3 h");
        assert_eq!(relative_date(t + 2 * 86_400, t), "2 d");
        assert_eq!(relative_date(t - 10, t), "0 min");
        assert_eq!(relative_date(t + 40 * 86_400, t), "2026-11-13");
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(951_782_400), "2000-02-29");
        assert_eq!(civil_date(-86_400), "1969-12-31");
    }

    #[test]
    fn a_line_pads_the_subject_and_aligns_the_columns() {
        let refs = vec![
            Ref {
                kind: RefKind::Head,
                name: "main".into(),
            },
            Ref {
                kind: RefKind::Tag,
                name: "v1".into(),
            },
        ];
        let (text, info) = line_text(&commit(refs, "Fix it"), 80, 1_000_000 + 120);
        assert_eq!(text.chars().count(), 80);
        assert!(text.starts_with("main v1 Fix it "));
        assert!(text.ends_with(&format!(
            "Ann Author{}  {}2 min  5abd101",
            " ".repeat(10),
            " ".repeat(5)
        )));
        assert_eq!(info.refs, vec![(0..4, RefKind::Head), (5..7, RefKind::Tag)]);
        assert_eq!(info.right, Some(80 - 41));
    }

    #[test]
    fn a_long_subject_is_cut_and_a_narrow_view_gets_no_padding() {
        let subject = "x".repeat(100);
        let (text, _) = line_text(&commit(Vec::new(), &subject), 80, 1_000_000);
        assert_eq!(text.chars().count(), 80);
        assert!(text.starts_with(&format!("{}…  Ann", "x".repeat(36))));
        let (text, info) = line_text(&commit(Vec::new(), "s\tt"), 66, 1_000_000);
        assert!(text.starts_with("s t  Ann Author"));
        assert_eq!(info.right, Some(5));
    }

    #[test]
    fn badges_are_cut_with_the_text() {
        let refs = vec![Ref {
            kind: RefKind::Local,
            name: "a-very-long-branch-name-to-cut".into(),
        }];
        let (_, info) = line_text(&commit(refs, "s"), 41 + 2 + 24, 1_000_000);
        assert_eq!(info.refs, vec![(0..23, RefKind::Local)]);
    }
}
