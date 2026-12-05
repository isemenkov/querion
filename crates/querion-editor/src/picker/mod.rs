mod action;
mod filter;
mod item;
mod prefix;
mod preview;
mod rank;
mod source;
pub(crate) mod tree;

use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use std::num::NonZeroUsize;
use std::path::PathBuf;

use querion_config::{Key, KeyCode, Modifiers};

pub use action::{Action, ActionId, Marks};
pub use filter::unknown_column;
pub(crate) use item::widen;
pub use item::{
    Align, Cell, CellStyle, Column, CommandEntry, Cut, GAP, Item, Items, Run, Target, layout,
};
pub use prefix::{Prefix, split as split_prefix, unescape as unescape_prefix};
pub(crate) use preview::{Cache, clamp_scroll, top};
pub use preview::{
    PREVIEW_BYTES, PREVIEW_CACHE, PREVIEW_PARSE_BYTES, Preview, PreviewBody, PreviewFile,
    PreviewPane, wants_colors,
};
pub use rank::{CellChar, Narrow, RANK_CAP, Ranked, Row, rank, rank_after};
pub use source::Source;

use crate::document::DocumentId;
use crate::line::LineInput;
use crate::prompt::{self, Browse};
use crate::symbols::Outline;
use tree::TreeView;

/// Never reused within an editor, so answers for a closed picker are
/// told apart from the open one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PickerId(pub(crate) u64);

impl fmt::Display for PickerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What a picker lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerKind {
    /// The files under `root`, by their path relative to it.
    Files { root: PathBuf },
    /// The open documents.
    Buffers,
    /// Every registered and `:` command, given the count and register the
    /// palette was opened with when chosen.
    Commands {
        count: Option<NonZeroUsize>,
        register: Option<char>,
    },
    /// The focused view's jump list, newest first.
    Jumps,
    /// The set marks.
    Marks,
    /// The recent projects, newest first.
    Projects,
    /// The outline of `document`, its symbols as a tree.
    Symbols { document: DocumentId },
    /// A line of `document` to go to, typed as `<line>` or
    /// `<line>:<column>`.
    Line { document: DocumentId },
    /// The file picker's query prefixes.
    Prefixes,
    /// The database passwords in the keyring, to delete one.
    Passwords,
    /// The formats `database_export` writes.
    ExportFormat,
    /// The connections of `databases.toml`, for `pick`: those of the
    /// project and the shared ones, or `all`.
    Connections { all: bool, pick: ConnectionPick },
    /// Every connection of `databases.toml`, to bind to the project or
    /// unbind.
    Bind,
    /// The running containers that hold a database; `context` names
    /// docker's context when its daemon is not on this machine.
    Containers { context: Option<String> },
    /// The fields of a connection being added or changed; `title` names
    /// it.
    ConnectionForm { title: String },
}

/// A part of a picker's title: its text in the text color, or with `on`
/// in `picker-match` when true and the status color when false.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitlePart {
    pub text: String,
    pub on: Option<bool>,
}

/// What the connections picker's rows are chosen for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionPick {
    /// To connect, or open a console or attach as it was opened for.
    Open,
    Edit,
    Remove,
}

const FILES: [Column; 2] = [Column::icon(), Column::fill(Cut::Left).named("path")];
const PROJECTS: [Column; 2] = [Column::inline_icon(), Column::fill(Cut::Left).named("path")];
const BUFFERS: [Column; 5] = [
    Column::icon(),
    Column::path().named("path"),
    Column::up_to(3),
    Column::up_to(6),
    Column::up_to(6),
];
const COMMANDS: [Column; 3] = [
    Column::up_to(32).named("name"),
    Column::up_to(24).named("keys"),
    Column::fill(Cut::Right).named("doc"),
];
const SPOTS: [Column; 3] = [
    Column::icon(),
    Column::path().named("path"),
    Column::fill(Cut::Right).named("text"),
];
const MARKS: [Column; 4] = [
    Column::up_to(1).named("letter"),
    Column::icon(),
    Column::path().named("path"),
    Column::fill(Cut::Right).named("text"),
];
const PASSWORDS: [Column; 3] = [
    Column::up_to(32).named("name"),
    Column::up_to(12).named("engine"),
    Column::fill(Cut::Right).named("server"),
];
const CONTAINERS: [Column; 5] = [
    Column::up_to(32).named("container"),
    Column::up_to(12).named("engine"),
    Column::fill(Cut::Left).named("image"),
    Column::up_to(12).named("health"),
    Column::up_to(16).named("context"),
];
const EXPORT_FORMATS: [Column; 2] = [
    Column::up_to(8).named("format"),
    Column::fill(Cut::Right).named("written as"),
];
const CONNECTIONS: [Column; 4] = [
    Column::up_to(32).named("name"),
    Column::up_to(12).named("engine"),
    Column::fill(Cut::Left).named("server"),
    Column::up_to(12).named("state"),
];
const ALL_CONNECTIONS: [Column; 5] = [
    Column::up_to(32).named("name"),
    Column::up_to(12).named("engine"),
    Column::fill(Cut::Left).named("server"),
    Column::up_to(12).named("state"),
    Column::up_to(40).named("projects"),
];
const CONNECTION_FORM: [Column; 3] = [
    Column::up_to(12).named("field"),
    Column::path().named("value"),
    Column::fill(Cut::Right).named("problem"),
];
const SYMBOLS: [Column; 7] = [
    Column::inline(),
    Column::inline(),
    Column::inline(),
    Column::inline(),
    Column::shrink().named("name"),
    Column::fill(Cut::Right),
    Column::up_to(7).right(),
];
const LINE: [Column; 1] = [Column::fill(Cut::Right)];
const PREFIXES: [Column; 3] = [
    Column::up_to(1),
    Column::up_to(20).named("name"),
    Column::fill(Cut::Right).named("doc"),
];

impl PickerKind {
    /// The columns of the kind's rows, one per cell.
    #[must_use]
    pub const fn columns(&self) -> &'static [Column] {
        match self {
            Self::Files { .. } => &FILES,
            Self::Projects => &PROJECTS,
            Self::Buffers => &BUFFERS,
            Self::Commands { .. } => &COMMANDS,
            Self::Jumps => &SPOTS,
            Self::Marks => &MARKS,
            Self::Symbols { .. } => &SYMBOLS,
            Self::Line { .. } => &LINE,
            Self::Prefixes => &PREFIXES,
            Self::Passwords => &PASSWORDS,
            Self::Containers { .. } => &CONTAINERS,
            Self::ExportFormat => &EXPORT_FORMATS,
            Self::Connections { all: false, .. } => &CONNECTIONS,
            Self::Connections { all: true, .. } | Self::Bind => &ALL_CONNECTIONS,
            Self::ConnectionForm { .. } => &CONNECTION_FORM,
        }
    }

    /// Where its items come from.
    #[must_use]
    pub const fn source(&self) -> Source {
        match self {
            Self::Files { .. } | Self::Symbols { .. } => Source::Streamed,
            Self::Buffers
            | Self::Commands { .. }
            | Self::Jumps
            | Self::Marks
            | Self::Projects
            | Self::Line { .. }
            | Self::Prefixes
            | Self::Passwords
            | Self::Containers { .. }
            | Self::ExportFormat
            | Self::Connections { .. }
            | Self::Bind
            | Self::ConnectionForm { .. } => Source::Static,
        }
    }

    /// The name its query history is kept under.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Files { .. } => "files",
            Self::Buffers => "buffers",
            Self::Commands { .. } => "commands",
            Self::Jumps => "jumps",
            Self::Marks => "marks",
            Self::Projects => "projects",
            Self::Symbols { .. } => "symbols",
            Self::Line { .. } => "line",
            Self::Prefixes => "prefixes",
            Self::Passwords => "passwords",
            Self::Containers { .. } => "containers",
            Self::ExportFormat => "export-formats",
            Self::Connections { .. } => "connections",
            Self::Bind => "bind",
            Self::ConnectionForm { .. } => "connection-form",
        }
    }

    /// The title a kind always shows, or shows when a prefix opened it.
    const fn label(&self) -> Option<&'static str> {
        Some(match self {
            Self::Commands { .. } => Prefix::Commands.label(),
            Self::Line { .. } => Prefix::Line.label(),
            Self::Prefixes => Prefix::Help.label(),
            Self::Symbols { .. } => Prefix::Outline.label(),
            _ => return None,
        })
    }
}

/// What a key did to the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyResult {
    Done,
    Action(ActionId),
    Close,
    TogglePreview,
    /// Scroll the preview by lines, down when positive.
    PreviewLines(isize),
    /// Scroll the preview by its height, down when positive.
    PreviewPages(isize),
    /// Step through the kind's query history, `true` to older queries.
    History(bool),
    /// The prefix deleted: back to the file picker with the query.
    DropPrefix,
    /// Not a picker key.
    Other,
}

/// The rows of an empty query: `front` first, then the other items in
/// item order, `last` at the end.
#[derive(Debug, Clone, Default)]
struct Order {
    front: Vec<usize>,
    /// The scores `front` is sorted by, best first; empty when it was set
    /// as a list.
    scores: Vec<f64>,
    last: Option<usize>,
    /// `front` and `last`, ascending.
    skipped: Vec<usize>,
}

impl Order {
    fn resort(&mut self) {
        self.skipped = self.front.iter().copied().chain(self.last).collect();
        self.skipped.sort_unstable();
        self.skipped.dedup();
    }

    fn item(&self, n: usize, len: usize) -> Option<usize> {
        if let Some(&item) = self.front.get(n) {
            return Some(item);
        }
        let rest = len - self.skipped.len();
        let m = n - self.front.len();
        if m < rest {
            let mut item = m;
            for &skipped in &self.skipped {
                if skipped <= item {
                    item += 1;
                } else {
                    break;
                }
            }
            return Some(item);
        }
        (m == rest).then_some(self.last).flatten()
    }

    fn row(&self, item: usize, len: usize) -> Option<usize> {
        if item >= len {
            return None;
        }
        if let Some(n) = self.front.iter().position(|&front| front == item) {
            return Some(n);
        }
        if self.last == Some(item) {
            return Some(len - 1);
        }
        let before = self.skipped.partition_point(|&skipped| skipped < item);
        Some(self.front.len() + item - before)
    }
}

/// Where a resumed picker puts back its selection and marks, as the items
/// they were on come back.
#[derive(Debug, Clone, Default)]
struct Pending {
    selected: Option<Target>,
    marks: Vec<Target>,
}

/// A list to choose from, narrowed by a query. With an empty query the
/// items show in the order set; otherwise the newest ranking taken, which
/// may be for an older query until the newer one arrives.
#[derive(Debug, Clone)]
pub struct Picker {
    id: PickerId,
    kind: PickerKind,
    input: LineInput,
    items: Items,
    order: Order,
    walking: bool,
    /// The ranking taken last and the generation it was asked for.
    ranked: Option<(u64, Ranked)>,
    selected: usize,
    scroll: usize,
    height: usize,
    /// Raised by every change that makes the ranking stale.
    generation: u64,
    /// The newest generation a ranking was asked for.
    asked: u64,
    widths: Vec<usize>,
    marked: BTreeSet<usize>,
    browse: Option<Browse>,
    /// The preview's scroll and the item it is for.
    preview: Option<(usize, isize)>,
    /// The next chunk replaces the items, for a resumed file list.
    replace: bool,
    pending: Option<Pending>,
    /// The tree whose rows are the items: the symbols picker's outline.
    tree: Option<Box<TreeView>>,
    /// The marked targets of a tree's rows folded away or not matched.
    hidden_marks: Vec<Target>,
    /// The file picker prefix that opened it, drawn before the query.
    prefix: Option<Prefix>,
    /// What the count says in place of the matches.
    note: Option<String>,
}

impl Picker {
    pub(crate) fn new(id: PickerId, kind: PickerKind, items: Items, walking: bool) -> Self {
        let mut widths = Vec::new();
        for item in items.iter() {
            item::widen(&mut widths, kind.columns(), std::slice::from_ref(item));
        }
        Self {
            id,
            kind,
            input: LineInput::default(),
            items,
            order: Order::default(),
            walking,
            ranked: None,
            selected: 0,
            scroll: 0,
            height: 0,
            generation: 0,
            asked: 0,
            widths,
            marked: BTreeSet::new(),
            browse: None,
            preview: None,
            replace: false,
            pending: None,
            tree: None,
            hidden_marks: Vec::new(),
            prefix: None,
            note: None,
        }
    }

    /// A picker of `outline`'s rows, waiting for its symbols.
    pub(crate) fn with_outline(id: PickerId, kind: PickerKind, outline: Outline) -> Self {
        Self::with_tree(id, kind, TreeView::Outline(outline))
    }

    fn with_tree(id: PickerId, kind: PickerKind, tree: TreeView) -> Self {
        let mut picker = Self::new(id, kind, Items::default(), true);
        picker.tree = Some(Box::new(tree));
        picker
    }

    /// The outline of a symbols picker.
    #[must_use]
    pub fn outline(&self) -> Option<&Outline> {
        match self.tree.as_deref()? {
            TreeView::Outline(outline) => Some(outline),
        }
    }

    /// Changes the outline as `change_tree`.
    pub(crate) fn change_outline(&mut self, change: impl FnOnce(&mut Outline) -> Option<usize>) {
        self.change_tree(|tree| match tree {
            TreeView::Outline(outline) => change(outline),
        });
    }

    /// Changes the tree, then shows its rows for the query: the
    /// selection on the row of the node `change` gives, else of a
    /// resume's target, else on the best match while searching, else
    /// where it was; never on a context row. The marks stay on their
    /// targets, those hidden kept while their node is in the tree.
    pub(crate) fn change_tree(&mut self, change: impl FnOnce(&mut TreeView) -> Option<usize>) {
        let before = self.selected_node();
        let mut marks = self.marked_targets();
        let pending = self.pending.take();
        let Some(tree) = self.tree.as_deref_mut() else {
            self.pending = pending;
            return;
        };
        let select = change(tree);
        let (wanted, kept) = pending.map_or((None, Vec::new()), |p| (p.selected, p.marks));
        marks.extend(kept);
        let select = select.or_else(|| wanted.and_then(|target| tree.node_of(&target)));
        tree.refresh(self.input.text());
        let view = tree.tree();
        let row = match select.or(before) {
            Some(node) if select.is_some() || !view.searching() => view.row_near(node),
            _ => None,
        }
        .or_else(|| view.searching().then(|| view.best()).flatten());
        let items = tree.items();
        self.marked.clear();
        self.hidden_marks.clear();
        for target in marks {
            let Some(node) = tree.node_of(&target) else {
                continue;
            };
            match tree.tree().row_of(node) {
                Some(row) => {
                    self.marked.insert(row);
                }
                None if !self.hidden_marks.contains(&target) => self.hidden_marks.push(target),
                None => {}
            }
        }
        self.widths.clear();
        item::widen(&mut self.widths, self.kind.columns(), &items);
        self.items = items.into_iter().collect();
        self.selected = row.unwrap_or(0);
        self.skip_context(true);
        self.show_selected();
    }

    /// The symbol on the selected row of a symbols picker.
    #[must_use]
    pub fn selected_symbol(&self) -> Option<usize> {
        self.outline()?;
        self.selected_node()
    }

    /// The node on the selected row of a tree picker.
    fn selected_node(&self) -> Option<usize> {
        let tree = self.tree.as_deref()?;
        tree.tree().row_node(self.selected()?)
    }

    /// Whether row `row` of a tree picker is only an ancestor of a match.
    #[must_use]
    pub fn is_context(&self, row: usize) -> bool {
        self.tree
            .as_deref()
            .is_some_and(|tree| tree.tree().is_context(row))
    }

    /// The hint row for the selected row: the kind's.
    #[must_use]
    pub fn hints(&self) -> String {
        self.kind.hints()
    }

    /// Moves the selection off a context row, the way `forward` says,
    /// wrapping; stays when every row is one.
    fn skip_context(&mut self, forward: bool) {
        let len = self.len();
        if len == 0 || !self.is_context(self.selected.min(len - 1)) {
            return;
        }
        let start = self.selected.min(len - 1);
        for step in 1..len {
            let row = if forward {
                (start + step) % len
            } else {
                (start + len - step) % len
            };
            if !self.is_context(row) {
                self.selected = row;
                return;
            }
        }
    }

    /// The fold keys of a tree: `A-h` folds the selected row (a leaf's
    /// parent), `A-l` unfolds it, `A-H` and `A-L` fold and unfold every
    /// row. `None` for other keys.
    fn fold_key(&mut self, key: Key) -> Option<KeyResult> {
        self.tree.as_ref()?;
        if key.mods != Modifiers::ALT {
            return None;
        }
        let selected = self.selected_node();
        match key.code {
            KeyCode::Char('h') => {
                self.change_tree(|tree| selected.and_then(|n| tree.fold(n)));
            }
            KeyCode::Char('l') => self.change_tree(|tree| {
                if let Some(n) = selected {
                    tree.unfold(n);
                }
                selected
            }),
            KeyCode::Char('H') => self.change_tree(|tree| {
                tree.fold_all(true);
                None
            }),
            KeyCode::Char('L') => self.change_tree(|tree| {
                tree.fold_all(false);
                None
            }),
            _ => return None,
        }
        Some(KeyResult::Done)
    }

    #[must_use]
    pub const fn id(&self) -> PickerId {
        self.id
    }

    #[must_use]
    pub const fn kind(&self) -> &PickerKind {
        &self.kind
    }

    /// A kind of the same columns in place of the old: the connections
    /// of the project or all of them.
    pub(crate) fn set_kind(&mut self, kind: PickerKind) {
        self.kind = kind;
        self.ranked = None;
        self.generation += 1;
    }

    /// The file picker prefix that opened it.
    #[must_use]
    pub const fn prefix(&self) -> Option<Prefix> {
        self.prefix
    }

    pub(crate) const fn set_prefix(&mut self, prefix: Option<Prefix>) {
        self.prefix = prefix;
    }

    /// What the count says in place of the matches.
    #[must_use]
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    pub(crate) fn set_note(&mut self, note: Option<String>) {
        self.note = note;
    }

    /// The title before the query: the kind's name for the go-to-line and
    /// prefix lists and when a prefix opened it, the connection pickers'
    /// and form's. `None` for the others.
    #[must_use]
    pub fn title(&self) -> Option<Vec<TitlePart>> {
        let part = |text: String, on| TitlePart { text, on };
        let title = match &self.kind {
            PickerKind::Connections { all, pick } => match (pick, all) {
                (ConnectionPick::Open, false) => None,
                (ConnectionPick::Open, true) => Some("All connections"),
                (ConnectionPick::Edit, _) => Some("Edit a connection"),
                (ConnectionPick::Remove, _) => Some("Remove a connection"),
            },
            PickerKind::Bind => Some("Bind to this project"),
            PickerKind::ConnectionForm { title } => {
                return Some(vec![part(title.clone(), None)]);
            }
            _ => None,
        };
        if let Some(title) = title {
            return Some(vec![part(title.to_owned(), None)]);
        }
        let label = self.kind.label()?;
        let always = matches!(self.kind, PickerKind::Line { .. } | PickerKind::Prefixes);
        (always || self.prefix.is_some()).then(|| vec![part(label.to_owned(), None)])
    }

    #[must_use]
    pub fn query(&self) -> &str {
        self.input.text()
    }

    /// In chars from the start of the query.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.input.cursor()
    }

    #[must_use]
    pub const fn items(&self) -> &Items {
        &self.items
    }

    /// The widest cell of each column, cut to its `max`.
    #[must_use]
    pub fn widths(&self) -> &[usize] {
        &self.widths
    }

    /// Whether more files are still being listed.
    #[must_use]
    pub const fn walking(&self) -> bool {
        self.walking
    }

    /// Whether more items may come or the rows shown are not yet for the
    /// query; a tree's rows are for it once they come.
    #[must_use]
    pub fn is_stale(&self) -> bool {
        if self.tree.is_some() {
            return self.walking;
        }
        self.walking || (!self.query().is_empty() && self.shown_generation() < self.generation)
    }

    fn shown_generation(&self) -> u64 {
        self.ranked
            .as_ref()
            .map_or(0, |(generation, _)| *generation)
    }

    fn ranking(&self) -> Option<&Ranked> {
        if self.query().is_empty() {
            return None;
        }
        self.ranked.as_ref().map(|(_, ranked)| ranked)
    }

    /// The rows shown: the ranked ones, or every item.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ranking()
            .map_or(self.items.len(), |ranked| ranked.rows.len())
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many items the rows shown come from: all matches of the
    /// ranking, or every item; a tree's matched nodes.
    #[must_use]
    pub fn matched(&self) -> usize {
        if let Some(tree) = &self.tree {
            return tree.matched();
        }
        self.ranking()
            .map_or(self.items.len(), |ranked| ranked.total)
    }

    /// What the count is out of: every item, every symbol of the
    /// outline, or every changed file's row.
    #[must_use]
    pub fn total(&self) -> usize {
        self.tree
            .as_ref()
            .map_or(self.items.len(), |tree| tree.total())
    }

    /// Row `n`'s item and its matched chars.
    #[must_use]
    pub fn row(&self, n: usize) -> Option<(&Item, &[CellChar])> {
        if let Some(tree) = &self.tree {
            return Some((self.items.get(n)?, tree.tree().indices(n)));
        }
        match self.ranking() {
            Some(ranked) => {
                let row = ranked.rows.get(n)?;
                Some((self.items.get(row.item)?, row.indices.as_slice()))
            }
            None => Some((self.items.get(self.plain_item(n)?)?, &[])),
        }
    }

    /// The index in `items` of row `n`'s item.
    #[must_use]
    pub fn item_of(&self, n: usize) -> Option<usize> {
        match self.ranking() {
            Some(ranked) => ranked.rows.get(n).map(|row| row.item),
            None => self.plain_item(n),
        }
    }

    /// The item on row `n` with an empty query.
    fn plain_item(&self, n: usize) -> Option<usize> {
        self.order.item(n, self.items.len())
    }

    fn row_of(&self, item: usize) -> Option<usize> {
        match self.ranking() {
            Some(ranked) => ranked.rows.iter().position(|row| row.item == item),
            None => self.order.row(item, self.items.len()),
        }
    }

    /// Shows `front`, item indices, first while the query is empty; the
    /// first row is selected.
    pub(crate) fn set_front(&mut self, front: Vec<usize>) {
        let len = self.items.len();
        let mut seen = BTreeSet::new();
        self.order.front = front
            .into_iter()
            .filter(|&item| item < len && seen.insert(item))
            .collect();
        self.order.scores.clear();
        self.order.resort();
        self.selected = 0;
        self.scroll = 0;
    }

    /// Puts `item` among the front rows by `score`, best first, after
    /// those scoring the same.
    pub(crate) fn add_front(&mut self, item: usize, score: f64) {
        if item >= self.items.len() || self.order.last == Some(item) {
            return;
        }
        self.keeping_selection(|picker| {
            let order = &mut picker.order;
            if order.front.contains(&item) {
                return;
            }
            let at = order.scores.partition_point(|&kept| kept >= score);
            order.front.insert(at, item);
            order.scores.insert(at, score);
            order.resort();
        });
    }

    /// Shows `item` last while the query is empty.
    pub(crate) fn set_last(&mut self, item: usize) {
        if item >= self.items.len() {
            return;
        }
        self.keeping_selection(|picker| {
            let order = &mut picker.order;
            if let Some(n) = order.front.iter().position(|&front| front == item) {
                order.front.remove(n);
                if n < order.scores.len() {
                    order.scores.remove(n);
                }
            }
            order.last = Some(item);
            order.resort();
        });
    }

    /// The selected row; `None` without rows.
    #[must_use]
    pub fn selected(&self) -> Option<usize> {
        (self.selected < self.len()).then_some(self.selected)
    }

    /// The first row shown.
    #[must_use]
    pub const fn scroll(&self) -> usize {
        self.scroll
    }

    /// The rows shown at once.
    #[must_use]
    pub const fn height(&self) -> usize {
        self.height
    }

    #[must_use]
    pub fn selected_item(&self) -> Option<&Item> {
        let (item, _) = self.row(self.selected()?)?;
        Some(item)
    }

    pub(crate) fn target(&self) -> Option<&Target> {
        self.selected_item().map(|item| &item.target)
    }

    /// Whether the item at `item` is marked.
    #[must_use]
    pub fn is_marked(&self, item: usize) -> bool {
        self.marked.contains(&item)
    }

    /// The marked rows, a tree's hidden ones counted.
    #[must_use]
    pub fn marked_count(&self) -> usize {
        self.marked.len() + self.hidden_marks.len()
    }

    /// The marked items in item order.
    pub(crate) fn marked_items(&self) -> impl Iterator<Item = &Item> {
        self.marked.iter().filter_map(|&n| self.items.get(n))
    }

    /// The marked items' targets in item order, then a tree's hidden
    /// ones.
    pub(crate) fn marked_targets(&self) -> Vec<Target> {
        self.marked
            .iter()
            .filter_map(|&n| self.items.get(n))
            .map(|item| item.target.clone())
            .chain(self.hidden_marks.iter().cloned())
            .collect()
    }

    /// The preview's scroll: kept while the selection stays on its item.
    #[must_use]
    pub fn preview_scroll(&self) -> isize {
        match (self.preview, self.selected().and_then(|n| self.item_of(n))) {
            (Some((item, scroll)), Some(selected)) if item == selected => scroll,
            _ => 0,
        }
    }

    pub(crate) fn set_preview_scroll(&mut self, scroll: isize) {
        self.preview = self
            .selected()
            .and_then(|n| self.item_of(n))
            .map(|item| (item, scroll));
    }

    /// Runs `change`, then selects the row of the item selected before,
    /// or the first row when it is gone.
    fn keeping_selection(&mut self, change: impl FnOnce(&mut Self)) {
        let item = self.selected().and_then(|n| self.item_of(n));
        change(self);
        let row = item.and_then(|item| self.row_of(item));
        self.selected = row.unwrap_or(0);
        self.show_selected();
    }

    fn show_selected(&mut self) {
        let height = self.height.max(1);
        let last_top = self.len().saturating_sub(height);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + height {
            self.scroll = self.selected + 1 - height;
        }
        self.scroll = self.scroll.min(last_top);
    }

    pub(crate) fn set_height(&mut self, rows: usize) {
        self.height = rows;
        self.show_selected();
    }

    /// Appends a chunk; for a resumed file list the first chunk replaces
    /// the items kept until then. The index of the chunk's first item.
    pub(crate) fn append(&mut self, chunk: Vec<Item>, done: bool) -> usize {
        if self.replace && (!chunk.is_empty() || done) {
            self.replace = false;
            let selected = self.target().cloned();
            let marks = self.marked_targets();
            let pending = self.pending.get_or_insert_default();
            if pending.selected.is_none() {
                pending.selected = selected;
            }
            pending.marks.extend(marks);
            self.items = Items::default();
            self.marked.clear();
            self.order = Order::default();
            self.ranked = None;
            self.widths.clear();
            self.selected = 0;
            self.generation += 1;
        }
        let start = self.items.len();
        let added = !chunk.is_empty();
        item::widen(&mut self.widths, self.kind.columns(), &chunk);
        self.keeping_selection(|picker| picker.items.push(chunk));
        self.walking = !done;
        if added && !self.query().is_empty() {
            self.generation += 1;
        }
        self.settle_pending(start, done);
        start
    }

    /// Marks and selects what a resume asked for among the items from
    /// `start`; forgets the rest once `done`.
    fn settle_pending(&mut self, start: usize, done: bool) {
        let Some(mut pending) = self.pending.take() else {
            return;
        };
        let items = &self.items;
        pending.marks.retain(|target| {
            let found =
                (start..items.len()).find(|&n| items.get(n).is_some_and(|i| i.target == *target));
            match found {
                Some(n) => {
                    self.marked.insert(n);
                    false
                }
                None => true,
            }
        });
        if let Some(target) = pending.selected.take() {
            let found =
                (start..items.len()).find(|&n| items.get(n).is_some_and(|i| i.target == target));
            match found.and_then(|item| self.row_of(item)) {
                Some(row) => {
                    self.selected = row;
                    self.show_selected();
                }
                None => pending.selected = Some(target),
            }
        }
        if !done && (pending.selected.is_some() || !pending.marks.is_empty()) {
            self.pending = Some(pending);
        }
    }

    /// The next chunk replaces the items, which show until then.
    pub(crate) const fn replace_on_next_chunk(&mut self) {
        self.replace = true;
    }

    /// New items in place of the old: the selection and the marks stay on
    /// the items with their targets, the others' go.
    pub(crate) fn replace_items(&mut self, items: Items) {
        let selected = self.target().cloned();
        let marks = self.marked_targets();
        let row = self.selected;
        self.items = items;
        self.marked = marks
            .iter()
            .filter_map(|target| self.items.position(target))
            .collect();
        self.order = Order::default();
        self.ranked = None;
        self.widths.clear();
        for item in self.items.iter() {
            item::widen(
                &mut self.widths,
                self.kind.columns(),
                std::slice::from_ref(item),
            );
        }
        self.generation += 1;
        let item = selected.and_then(|target| self.items.position(&target));
        self.selected = item
            .and_then(|item| self.row_of(item))
            .unwrap_or_else(|| row.min(self.len().saturating_sub(1)));
        self.show_selected();
    }

    /// Selects the item with `target` and marks those with `marks`, now
    /// or as the items arrive.
    pub(crate) fn restore(&mut self, selected: Option<Target>, marks: Vec<Target>) {
        self.pending = Some(Pending { selected, marks });
        if self.tree.is_some() {
            if !self.items.is_empty() {
                self.change_tree(|_| None);
            }
            return;
        }
        self.settle_pending(0, !self.walking && !self.replace);
    }

    /// The query typed, the caret at `cursor`.
    pub(crate) fn set_query(&mut self, query: &str, cursor: usize) {
        self.input.set(query.to_owned());
        while self.input.cursor() > cursor {
            let before = self.input.cursor();
            self.input.left();
            if self.input.cursor() == before {
                break;
            }
        }
        if !query.is_empty() {
            self.generation += 1;
        }
    }

    pub(crate) fn set_scroll(&mut self, scroll: usize) {
        self.scroll = scroll;
        self.show_selected();
    }

    pub(crate) const fn stop_walking(&mut self) {
        self.walking = false;
    }

    /// Takes a ranking newer than the one shown; false when it is not.
    pub(crate) fn take_ranking(&mut self, generation: u64, ranked: Ranked) -> bool {
        if generation <= self.shown_generation() || generation > self.generation {
            return false;
        }
        self.keeping_selection(|picker| picker.ranked = Some((generation, ranked)));
        true
    }

    /// The matches of the ranking taken last, to narrow the next one.
    pub(crate) fn narrow(&self) -> Option<Narrow> {
        self.ranked
            .as_ref()
            .map(|(_, ranked)| ranked.narrow.clone())
    }

    /// Counts a ranking asked for and not taken as never asked, so the
    /// next `wanted_ranking` asks again.
    pub(crate) fn ask_again(&mut self) {
        self.asked = self.asked.min(self.shown_generation());
    }

    /// The generation and query to rank when the newest is not asked for
    /// yet; marks it asked.
    pub(crate) fn wanted_ranking(&mut self) -> Option<(u64, String)> {
        if self.tree.is_some() || self.query().is_empty() || self.asked >= self.generation {
            return None;
        }
        self.asked = self.generation;
        Some((self.generation, self.query().to_owned()))
    }

    pub(crate) fn insert(&mut self, text: &str) {
        self.edit(|input| input.insert(text));
    }

    fn edit(&mut self, edit: impl FnOnce(&mut LineInput)) {
        self.browse = None;
        self.replace_query(edit);
    }

    fn replace_query(&mut self, edit: impl FnOnce(&mut LineInput)) {
        let before = self.input.text().to_owned();
        if self.tree.is_some() {
            edit(&mut self.input);
            if self.input.text() != before {
                self.change_tree(|_| None);
            }
            return;
        }
        self.keeping_selection(|picker| edit(&mut picker.input));
        if self.input.text() != before {
            self.generation += 1;
        }
    }

    /// One step through `history`, oldest first, as the prompt's `up` /
    /// `down` do.
    pub(crate) fn browse(&mut self, history: &VecDeque<String>, back: bool) {
        let mut state = self.browse.take();
        if let Some(query) = prompt::browse(history, &mut state, self.input.text(), back) {
            self.replace_query(|input| input.set(query));
        }
        self.browse = state;
    }

    /// Selects row `n`, as a click does.
    pub(crate) fn select(&mut self, n: usize) {
        if n < self.len() {
            self.moved();
            self.selected = n;
            self.skip_context(true);
            self.show_selected();
        }
    }

    /// Scrolls the list by `lines` rows, the selection kept in view.
    pub(crate) fn scroll_by(&mut self, lines: isize) {
        let height = self.height.max(1);
        let last_top = self.len().saturating_sub(height);
        self.scroll = self.scroll.saturating_add_signed(lines).min(last_top);
        if !self.is_empty() {
            self.moved();
            self.selected = self
                .selected
                .clamp(self.scroll, (self.scroll + height - 1).min(self.len() - 1));
            self.skip_context(lines >= 0);
        }
    }

    /// A move of the user's own: a resume no longer puts the selection
    /// back.
    fn moved(&mut self) {
        if let Some(pending) = &mut self.pending {
            pending.selected = None;
        }
    }

    fn step(&mut self, forward: bool) {
        let len = self.len();
        if len == 0 {
            return;
        }
        self.moved();
        self.selected = if forward {
            (self.selected + 1) % len
        } else {
            (self.selected + len - 1) % len
        };
        self.skip_context(forward);
        self.show_selected();
    }

    fn page(&mut self, forward: bool) {
        let len = self.len();
        if len == 0 {
            return;
        }
        self.moved();
        let by = self.height.max(1);
        self.selected = if forward {
            (self.selected + by).min(len - 1)
        } else {
            self.selected.saturating_sub(by)
        };
        self.skip_context(forward);
        self.show_selected();
    }

    /// Marks the selected row, or unmarks it when marked, then steps.
    fn toggle_and_step(&mut self, forward: bool) {
        if !self.kind.marks() {
            self.step(forward);
            return;
        }
        if let Some(item) = self.selected().and_then(|n| self.item_of(n))
            && !self.marked.remove(&item)
        {
            self.marked.insert(item);
        }
        self.step(forward);
    }

    /// Marks every row shown but context rows, or unmarks them all when
    /// every one is marked.
    fn mark_all(&mut self) {
        if !self.kind.marks() {
            return;
        }
        let shown: Vec<usize> = (0..self.len())
            .filter(|&n| !self.is_context(n))
            .filter_map(|n| self.item_of(n))
            .collect();
        if shown.iter().all(|item| self.marked.contains(item)) {
            for item in &shown {
                self.marked.remove(item);
            }
        } else {
            self.marked.extend(shown);
        }
    }

    pub(crate) fn key(&mut self, key: Key) -> KeyResult {
        let ctrl = key.mods == Modifiers::CTRL;
        let alt = key.mods == Modifiers::ALT;
        let plain = key.mods.is_empty();
        let shift = key.mods == Modifiers::SHIFT;
        match key.code {
            KeyCode::Esc if plain => return KeyResult::Close,
            KeyCode::Char('c') if ctrl => return KeyResult::Close,
            _ => {}
        }
        if let Some(action) = self.kind.action(key) {
            return KeyResult::Action(action.id);
        }
        if let Some(result) = self.fold_key(key) {
            return result;
        }
        if key.code == KeyCode::Backspace
            && plain
            && self.prefix.is_some()
            && self.input.cursor() == 0
        {
            return KeyResult::DropPrefix;
        }
        match key.code {
            KeyCode::Char('p') if alt => return KeyResult::TogglePreview,
            KeyCode::Up if shift => return KeyResult::PreviewLines(-1),
            KeyCode::Down if shift => return KeyResult::PreviewLines(1),
            KeyCode::PageUp if shift => return KeyResult::PreviewPages(-1),
            KeyCode::PageDown if shift => return KeyResult::PreviewPages(1),
            KeyCode::Up if ctrl => return KeyResult::History(true),
            KeyCode::Down if ctrl => return KeyResult::History(false),
            KeyCode::Tab if plain => self.toggle_and_step(true),
            KeyCode::Tab if shift => self.toggle_and_step(false),
            KeyCode::Char('a') if alt => self.mark_all(),
            KeyCode::Down if plain => self.step(true),
            KeyCode::Char('n') if ctrl => self.step(true),
            KeyCode::Up if plain => self.step(false),
            KeyCode::Char('p') if ctrl => self.step(false),
            KeyCode::PageDown if plain => self.page(true),
            KeyCode::PageUp if plain => self.page(false),
            KeyCode::Backspace if plain => self.edit(LineInput::backspace),
            KeyCode::Delete if plain => self.edit(LineInput::delete),
            KeyCode::Left if plain => self.edit(LineInput::left),
            KeyCode::Right if plain => self.edit(LineInput::right),
            KeyCode::Home if plain => self.edit(LineInput::home),
            KeyCode::Char('a') if ctrl => self.edit(LineInput::home),
            KeyCode::End if plain => self.edit(LineInput::end),
            KeyCode::Char('e') if ctrl => self.edit(LineInput::end),
            KeyCode::Char('u') if ctrl => self.edit(LineInput::clear_to_start),
            KeyCode::Char('w') if ctrl => self.edit(LineInput::delete_word_back),
            _ => return KeyResult::Other,
        }
        KeyResult::Done
    }
}

#[cfg(test)]
mod tests;
