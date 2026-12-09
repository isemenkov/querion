mod action;
mod filter;
mod item;
mod prefix;
mod rank;
mod source;

use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use std::num::NonZeroUsize;
use std::path::PathBuf;

use querion_config::{Key, KeyCode, Modifiers};

pub use action::{Action, ActionId, Marks};
pub use filter::unknown_column;
pub use item::{Cell, CellStyle, Column, CommandEntry, Cut, GAP, Item, Items, Run, Target, layout};
pub use prefix::{Prefix, split as split_prefix, unescape as unescape_prefix};
pub use rank::{CellChar, Narrow, RANK_CAP, Ranked, Row, rank, rank_after};
pub use source::Source;

use crate::document::DocumentId;
use crate::line::LineInput;
use crate::prompt::{self, Browse};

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
    /// A line of `document` to go to, typed as `<line>` or
    /// `<line>:<column>`.
    Line { document: DocumentId },
    /// The file picker's query prefixes.
    Prefixes,
    /// The database passwords in the keyring, to delete one.
    Passwords,
    /// The formats `database_export` writes.
    ExportFormat,
    /// The connections of `databases.toml`, for `pick`.
    Connections { pick: ConnectionPick },
    /// The running containers that hold a database; `context` names
    /// docker's context when its daemon is not on this machine.
    Containers { context: Option<String> },
    /// The database servers found on `host`, for the connection form.
    Servers { host: String },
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
const SERVERS: [Column; 3] = [
    Column::up_to(12).named("engine"),
    Column::fill(Cut::Left).named("where"),
    Column::up_to(32).named("image"),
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
const CONNECTION_FORM: [Column; 3] = [
    Column::up_to(12).named("field"),
    Column::path().named("value"),
    Column::fill(Cut::Right).named("problem"),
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
            Self::Buffers => &BUFFERS,
            Self::Commands { .. } => &COMMANDS,
            Self::Line { .. } => &LINE,
            Self::Prefixes => &PREFIXES,
            Self::Passwords => &PASSWORDS,
            Self::Containers { .. } => &CONTAINERS,
            Self::Servers { .. } => &SERVERS,
            Self::ExportFormat => &EXPORT_FORMATS,
            Self::Connections { .. } => &CONNECTIONS,
            Self::ConnectionForm { .. } => &CONNECTION_FORM,
        }
    }

    /// Where its items come from.
    #[must_use]
    pub const fn source(&self) -> Source {
        match self {
            Self::Files { .. } => Source::Streamed,
            Self::Buffers
            | Self::Commands { .. }
            | Self::Line { .. }
            | Self::Prefixes
            | Self::Passwords
            | Self::Containers { .. }
            | Self::Servers { .. }
            | Self::ExportFormat
            | Self::Connections { .. }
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
            Self::Line { .. } => "line",
            Self::Prefixes => "prefixes",
            Self::Passwords => "passwords",
            Self::Containers { .. } => "containers",
            Self::Servers { .. } => "servers",
            Self::ExportFormat => "export-formats",
            Self::Connections { .. } => "connections",
            Self::ConnectionForm { .. } => "connection-form",
        }
    }

    /// The title a kind always shows, or shows when a prefix opened it.
    const fn label(&self) -> Option<&'static str> {
        Some(match self {
            Self::Commands { .. } => Prefix::Commands.label(),
            Self::Line { .. } => Prefix::Line.label(),
            Self::Prefixes => Prefix::Help.label(),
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
    /// Step through the kind's query history, `true` to older queries.
    History(bool),
    /// The prefix deleted: back to the file picker with the query.
    DropPrefix,
    /// Not a picker key.
    Other,
}

/// The rows of an empty query: `front` first, then the other items in
/// item order.
#[derive(Debug, Clone, Default)]
struct Order {
    front: Vec<usize>,
    /// `front`, ascending.
    skipped: Vec<usize>,
}

impl Order {
    fn resort(&mut self) {
        self.skipped.clone_from(&self.front);
        self.skipped.sort_unstable();
        self.skipped.dedup();
    }

    fn item(&self, n: usize, len: usize) -> Option<usize> {
        if let Some(&item) = self.front.get(n) {
            return Some(item);
        }
        let m = n - self.front.len();
        if m >= len - self.skipped.len() {
            return None;
        }
        let mut item = m;
        for &skipped in &self.skipped {
            if skipped <= item {
                item += 1;
            } else {
                break;
            }
        }
        Some(item)
    }

    fn row(&self, item: usize, len: usize) -> Option<usize> {
        if item >= len {
            return None;
        }
        if let Some(n) = self.front.iter().position(|&front| front == item) {
            return Some(n);
        }
        let before = self.skipped.partition_point(|&skipped| skipped < item);
        Some(self.front.len() + item - before)
    }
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
            prefix: None,
            note: None,
        }
    }

    /// The hint row for the selected row: the kind's.
    #[must_use]
    pub fn hints(&self) -> String {
        self.kind.hints()
    }

    #[must_use]
    pub const fn id(&self) -> PickerId {
        self.id
    }

    #[must_use]
    pub const fn kind(&self) -> &PickerKind {
        &self.kind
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
            PickerKind::Connections { pick } => match pick {
                ConnectionPick::Open => None,
                ConnectionPick::Edit => Some("Edit a connection"),
                ConnectionPick::Remove => Some("Remove a connection"),
            },
            PickerKind::ConnectionForm { title } => {
                return Some(vec![part(title.clone(), None)]);
            }
            PickerKind::Servers { host } => {
                return Some(vec![part(format!("Servers on {host}"), None)]);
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
    /// query.
    #[must_use]
    pub fn is_stale(&self) -> bool {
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
    /// ranking, or every item.
    #[must_use]
    pub fn matched(&self) -> usize {
        self.ranking()
            .map_or(self.items.len(), |ranked| ranked.total)
    }

    /// What the count is out of: every item.
    #[must_use]
    pub fn total(&self) -> usize {
        self.items.len()
    }

    /// Row `n`'s item and its matched chars.
    #[must_use]
    pub fn row(&self, n: usize) -> Option<(&Item, &[CellChar])> {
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
        self.order.resort();
        self.selected = 0;
        self.scroll = 0;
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

    /// The marked rows.
    #[must_use]
    pub fn marked_count(&self) -> usize {
        self.marked.len()
    }

    /// The marked items' targets in item order.
    pub(crate) fn marked_targets(&self) -> Vec<Target> {
        self.marked
            .iter()
            .filter_map(|&n| self.items.get(n))
            .map(|item| item.target.clone())
            .collect()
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

    /// Appends a chunk.
    pub(crate) fn append(&mut self, chunk: Vec<Item>, done: bool) {
        let added = !chunk.is_empty();
        item::widen(&mut self.widths, self.kind.columns(), &chunk);
        self.keeping_selection(|picker| picker.items.push(chunk));
        self.walking = !done;
        if added && !self.query().is_empty() {
            self.generation += 1;
        }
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

    /// Selects the item with `target`, when there is one.
    pub(crate) fn select_target(&mut self, target: &Target) {
        if let Some(row) = self
            .items
            .position(target)
            .and_then(|item| self.row_of(item))
        {
            self.selected = row;
            self.show_selected();
        }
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

    /// The generation and query to rank when the newest is not asked for
    /// yet; marks it asked.
    pub(crate) fn wanted_ranking(&mut self) -> Option<(u64, String)> {
        if self.query().is_empty() || self.asked >= self.generation {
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
            self.selected = n;
            self.show_selected();
        }
    }

    /// Scrolls the list by `lines` rows, the selection kept in view.
    pub(crate) fn scroll_by(&mut self, lines: isize) {
        let height = self.height.max(1);
        let last_top = self.len().saturating_sub(height);
        self.scroll = self.scroll.saturating_add_signed(lines).min(last_top);
        if !self.is_empty() {
            self.selected = self
                .selected
                .clamp(self.scroll, (self.scroll + height - 1).min(self.len() - 1));
        }
    }

    fn step(&mut self, forward: bool) {
        let len = self.len();
        if len == 0 {
            return;
        }
        self.selected = if forward {
            (self.selected + 1) % len
        } else {
            (self.selected + len - 1) % len
        };
        self.show_selected();
    }

    fn page(&mut self, forward: bool) {
        let len = self.len();
        if len == 0 {
            return;
        }
        let by = self.height.max(1);
        self.selected = if forward {
            (self.selected + by).min(len - 1)
        } else {
            self.selected.saturating_sub(by)
        };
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

    /// Marks every row shown, or unmarks them all when every one is
    /// marked.
    fn mark_all(&mut self) {
        if !self.kind.marks() {
            return;
        }
        let shown: Vec<usize> = (0..self.len()).filter_map(|n| self.item_of(n)).collect();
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
        if key.code == KeyCode::Backspace
            && plain
            && self.prefix.is_some()
            && self.input.cursor() == 0
        {
            return KeyResult::DropPrefix;
        }
        match key.code {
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
