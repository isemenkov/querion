//! Panels shown in the docks: a two-level list of groups (a file) and
//! items (a place in it), with a selection, scrolling and a filter.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use querion_config::{Key, KeyCode, Modifiers};

use crate::diagnostic::Severity;
use crate::jump::Spot;
use crate::line::LineInput;
use crate::picker::{Cell, Item, Items, PickerKind, rank};

/// Never reused within an editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PanelId(pub(crate) u32);

impl fmt::Display for PanelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PanelKind {
    /// The diagnostics of the open documents.
    Problems,
    /// A kept list of places sent from a picker.
    Locations,
    /// The connections' schemas as a tree.
    Database,
}

impl PanelKind {
    pub const ALL: [Self; 3] = [Self::Problems, Self::Locations, Self::Database];

    /// The name in the session and the config.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Problems => "problems",
            Self::Locations => "locations",
            Self::Database => "database",
        }
    }

    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Problems => "Problems",
            Self::Locations => "Locations",
            Self::Database => "Database",
        }
    }

    const fn empty(self) -> &'static str {
        match self {
            Self::Problems => "No problems in open files",
            Self::Locations => "No locations",
            Self::Database => "No connections; database_add adds one",
        }
    }

    const fn is_tree(self) -> bool {
        matches!(self, Self::Database)
    }
}

/// A file and its places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Group {
    /// Tells the group apart across rebuilds.
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) detail: String,
    pub(crate) right: String,
    pub(crate) entries: Vec<Entry>,
}

/// A place in a group's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    /// Tells the entry apart within its group across rebuilds.
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) detail: String,
    pub(crate) right: String,
    pub(crate) severity: Option<Severity>,
    pub(crate) spot: Spot,
}

/// What a tree row is, for its icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TreeIcon {
    Connection,
    Schema,
    Folder,
    Table,
    View,
    Routine,
    Column,
    Index,
    Key,
    Trigger,
}

impl TreeIcon {
    pub const ALL: [Self; 10] = [
        Self::Connection,
        Self::Schema,
        Self::Folder,
        Self::Table,
        Self::View,
        Self::Routine,
        Self::Column,
        Self::Index,
        Self::Key,
        Self::Trigger,
    ];
}

/// A row of a tree, in depth-first order after its parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Node {
    /// Tells the node apart across rebuilds, and whether it is expanded.
    pub(crate) key: String,
    pub(crate) depth: u8,
    pub(crate) label: String,
    pub(crate) detail: String,
    pub(crate) right: String,
    pub(crate) icon: Option<TreeIcon>,
    /// It has children, loaded or not.
    pub(crate) branch: bool,
    /// A row that says something of its parent's children (loading, an
    /// error, how many more): dimmed and never matched by the filter.
    pub(crate) note: bool,
}

/// What a row stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    Group(usize),
    Entry(usize, usize),
    Node(usize),
    Empty,
}

/// What the selection is kept on across a rebuild.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Identity {
    Group(String),
    Entry(String, String),
    Node(String),
}

/// One shown row as plain data for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// 0 for a group, 1 for an item; a tree row's depth.
    pub depth: u8,
    /// A group's or a tree branch's chevron: `Some(true)` expanded.
    pub chevron: Option<bool>,
    pub label: String,
    /// The label's chars the filter matched, as char indices.
    pub spans: Vec<usize>,
    pub detail: String,
    /// Drawn right-aligned and never cut.
    pub right: String,
    pub severity: Option<Severity>,
    /// Drawn before the label of a tree row.
    pub icon: Option<TreeIcon>,
    /// Drawn dimmed, as the row of an empty list.
    pub dim: bool,
    at: At,
}

/// The filter typed in the panel's header.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Filter {
    input: LineInput,
    editing: bool,
}

/// What a key did to the filter line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilterKey {
    Done,
    /// The filter was kept and the list takes keys again.
    Kept,
    /// The filter was dropped.
    Cleared,
    Other,
}

/// What a panel lists.
#[derive(Debug, Clone)]
enum PanelBody {
    /// Groups of items, two levels.
    List(Vec<Arc<Group>>),
    /// Nodes at any depth.
    Tree(Vec<Node>),
}

/// The rows a panel shows: groups and the items of expanded groups, or
/// the nodes under expanded nodes, narrowed by a filter, with a
/// selection kept in view.
#[derive(Debug, Clone)]
pub struct PanelList {
    body: PanelBody,
    /// Errors, warnings and items over every group, or nodes.
    counts: (usize, usize, usize),
    collapsed: BTreeSet<String>,
    /// The tree's nodes shown with their children.
    expanded: BTreeSet<String>,
    filter: Option<Filter>,
    /// Per group, per entry, the label chars the filter matched; `None`
    /// for an entry it does not match. Empty without a filter.
    matched: Vec<Vec<Option<Vec<usize>>>>,
    /// The same per tree node.
    node_matched: Vec<Option<Vec<usize>>>,
    rows: Vec<At>,
    selected: usize,
    scroll: usize,
    height: usize,
    empty: &'static str,
}

impl PanelList {
    pub(crate) fn new(kind: PanelKind) -> Self {
        let mut list = Self {
            body: if kind.is_tree() {
                PanelBody::Tree(Vec::new())
            } else {
                PanelBody::List(Vec::new())
            },
            counts: (0, 0, 0),
            collapsed: BTreeSet::new(),
            expanded: BTreeSet::new(),
            filter: None,
            matched: Vec::new(),
            node_matched: Vec::new(),
            rows: Vec::new(),
            selected: 0,
            scroll: 0,
            height: 0,
            empty: kind.empty(),
        };
        list.build_rows();
        list
    }

    fn groups(&self) -> &[Arc<Group>] {
        match &self.body {
            PanelBody::List(groups) => groups,
            PanelBody::Tree(_) => &[],
        }
    }

    fn nodes(&self) -> &[Node] {
        match &self.body {
            PanelBody::Tree(nodes) => nodes,
            PanelBody::List(_) => &[],
        }
    }

    fn is_empty(&self) -> bool {
        match &self.body {
            PanelBody::List(groups) => groups.is_empty(),
            PanelBody::Tree(nodes) => nodes.is_empty(),
        }
    }

    /// Every row; `shown` builds only those in view.
    #[must_use]
    pub fn rows(&self) -> Vec<Row> {
        self.rows.iter().map(|&at| self.row_at(at)).collect()
    }

    #[must_use]
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The rows in view, from `scroll`.
    #[must_use]
    pub fn shown(&self) -> Vec<Row> {
        let start = self.scroll.min(self.rows.len());
        let end = (start + self.height.max(1)).min(self.rows.len());
        self.rows[start..end]
            .iter()
            .map(|&at| self.row_at(at))
            .collect()
    }

    fn row_at(&self, at: At) -> Row {
        let plain = Row {
            depth: 0,
            chevron: None,
            label: String::new(),
            spans: Vec::new(),
            detail: String::new(),
            right: String::new(),
            severity: None,
            icon: None,
            dim: false,
            at,
        };
        match at {
            At::Group(g) => {
                let group = &self.groups()[g];
                Row {
                    chevron: Some(!self.collapsed.contains(&group.key)),
                    label: group.label.clone(),
                    detail: group.detail.clone(),
                    right: group.right.clone(),
                    ..plain
                }
            }
            At::Entry(g, e) => {
                let entry = &self.groups()[g].entries[e];
                Row {
                    depth: 1,
                    label: entry.label.clone(),
                    spans: self.matches(g, e).map_or_default(<[usize]>::to_vec),
                    detail: entry.detail.clone(),
                    right: entry.right.clone(),
                    severity: entry.severity,
                    ..plain
                }
            }
            At::Node(n) => {
                let node = &self.nodes()[n];
                Row {
                    depth: node.depth,
                    chevron: node.branch.then(|| self.expanded.contains(&node.key)),
                    label: node.label.clone(),
                    spans: self.node_matches(n).map_or_default(<[usize]>::to_vec),
                    detail: node.detail.clone(),
                    right: node.right.clone(),
                    icon: node.icon,
                    dim: node.note,
                    ..plain
                }
            }
            At::Empty => Row {
                label: if self.is_empty() {
                    self.empty
                } else {
                    "No matches"
                }
                .to_owned(),
                dim: true,
                ..plain
            },
        }
    }

    #[must_use]
    pub const fn selected(&self) -> usize {
        self.selected
    }

    #[must_use]
    pub const fn scroll(&self) -> usize {
        self.scroll
    }

    #[must_use]
    pub const fn height(&self) -> usize {
        self.height
    }

    /// The filter's text, while one is typed or kept.
    #[must_use]
    pub fn filter(&self) -> Option<&str> {
        self.filter.as_ref().map(|filter| filter.input.text())
    }

    /// The filter line's cursor as a char index, while it is edited.
    #[must_use]
    pub fn filter_cursor(&self) -> Option<usize> {
        self.filter
            .as_ref()
            .filter(|filter| filter.editing)
            .map(|filter| filter.input.cursor())
    }

    #[must_use]
    pub fn is_filtering(&self) -> bool {
        self.filter.as_ref().is_some_and(|filter| filter.editing)
    }

    /// How many items there are, filtered or not.
    #[must_use]
    pub const fn item_count(&self) -> usize {
        self.counts.2
    }

    /// Items of error and of warning severity.
    #[must_use]
    pub const fn severity_counts(&self) -> (usize, usize) {
        (self.counts.0, self.counts.1)
    }

    /// Replaces the groups, keeping the selection on the same group or
    /// item, else on the nearest row.
    pub(crate) fn set_groups(&mut self, groups: Vec<Arc<Group>>) {
        let kept = self.identity();
        self.counts =
            groups
                .iter()
                .flat_map(|group| &group.entries)
                .fold((0, 0, 0), |(e, w, n), entry| match entry.severity {
                    Some(Severity::Error) => (e + 1, w, n + 1),
                    Some(Severity::Warning) => (e, w + 1, n + 1),
                    _ => (e, w, n + 1),
                });
        let keys: BTreeSet<&String> = groups.iter().map(|group| &group.key).collect();
        self.collapsed.retain(|key| keys.contains(key));
        self.body = PanelBody::List(groups);
        self.rank();
        self.build_rows();
        self.restore(kept.as_ref());
    }

    /// Replaces the tree's nodes, keeping what is expanded and the
    /// selection on the same node, else on the nearest row.
    pub(crate) fn set_nodes(&mut self, nodes: Vec<Node>) {
        let kept = self.identity();
        self.counts = (0, 0, nodes.iter().filter(|node| !node.note).count());
        self.body = PanelBody::Tree(nodes);
        self.rank();
        self.build_rows();
        self.restore(kept.as_ref());
    }

    /// The rows the list has room for.
    pub(crate) fn set_height(&mut self, height: usize) {
        if self.height != height {
            self.height = height;
            self.keep_in_view();
        }
    }

    /// The selected row's place, for an item.
    #[must_use]
    pub fn selected_spot(&self) -> Option<&Spot> {
        match *self.rows.get(self.selected)? {
            At::Entry(g, e) => Some(&self.groups()[g].entries[e].spot),
            At::Group(_) | At::Node(_) | At::Empty => None,
        }
    }

    /// The selected tree node's key.
    #[must_use]
    pub fn selected_key(&self) -> Option<&str> {
        match *self.rows.get(self.selected)? {
            At::Node(n) => Some(&self.nodes()[n].key),
            _ => None,
        }
    }

    /// Whether the tree node `key` shows its children.
    #[must_use]
    pub fn is_expanded(&self, key: &str) -> bool {
        self.expanded.contains(key)
    }

    /// The tree's expanded nodes.
    pub(crate) const fn expanded(&self) -> &BTreeSet<String> {
        &self.expanded
    }

    pub(crate) fn selected_is_group(&self) -> bool {
        match self.rows.get(self.selected).copied() {
            Some(At::Group(_)) => true,
            Some(At::Node(n)) => self.nodes()[n].branch,
            _ => false,
        }
    }

    /// The flat index, in group then entry order, of the selected item.
    pub(crate) fn selected_index(&self) -> Option<usize> {
        match *self.rows.get(self.selected)? {
            At::Entry(g, e) => Some(self.flat(g, e)),
            At::Group(_) | At::Node(_) | At::Empty => None,
        }
    }

    fn flat(&self, g: usize, e: usize) -> usize {
        self.groups()[..g]
            .iter()
            .map(|group| group.entries.len())
            .sum::<usize>()
            + e
    }

    /// Selects the item at flat index `n`, expanding its group and
    /// dropping a filter that hides it. False when there is none.
    pub(crate) fn select_index(&mut self, n: usize) -> bool {
        let mut left = n;
        let mut at = None;
        for (g, group) in self.groups().iter().enumerate() {
            if left < group.entries.len() {
                at = Some((g, left));
                break;
            }
            left -= group.entries.len();
        }
        let Some((g, e)) = at else {
            return false;
        };
        let key = self.groups()[g].key.clone();
        self.collapsed.remove(&key);
        if self.matches(g, e).is_none() {
            self.filter = None;
            self.matched.clear();
        }
        self.build_rows();
        if let Some(row) = self.rows.iter().position(|&at| at == At::Entry(g, e)) {
            self.selected = row;
        }
        self.keep_in_view();
        true
    }

    /// Selects row `n`, cut to the last one.
    pub(crate) fn select(&mut self, n: usize) {
        self.selected = n.min(self.rows.len().saturating_sub(1));
        self.keep_in_view();
    }

    /// Moves the selection by `rows`, down when positive, stopping at the
    /// ends.
    pub(crate) fn step(&mut self, rows: isize) {
        let to = self.selected.saturating_add_signed(rows);
        self.select(to);
    }

    pub(crate) fn page(&mut self, forward: bool) {
        let rows = isize::try_from(self.height.max(1)).unwrap_or(isize::MAX);
        self.step(if forward { rows } else { -rows });
    }

    /// Scrolls the list by `lines`, the selection kept in view.
    pub(crate) fn scroll_by(&mut self, lines: isize) -> bool {
        let max = self.rows.len().saturating_sub(self.height.max(1));
        let scroll = self.scroll.saturating_add_signed(lines).min(max);
        if scroll == self.scroll {
            return false;
        }
        self.scroll = scroll;
        let margin = self.margin();
        let last = self.rows.len().saturating_sub(1);
        let low = if scroll == 0 { 0 } else { scroll + margin };
        let high = if scroll == max {
            last
        } else {
            (scroll + self.height.max(1)).saturating_sub(1 + margin)
        };
        self.selected = self.selected.clamp(low, high.max(low)).min(last);
        true
    }

    /// Expands the selected group or tree branch; false on an item or a
    /// leaf.
    pub(crate) fn expand(&mut self) -> bool {
        match self.rows.get(self.selected).copied() {
            Some(At::Group(g)) => {
                let key = self.groups()[g].key.clone();
                if self.collapsed.remove(&key) {
                    self.rebuild_keeping();
                }
                true
            }
            Some(At::Node(n)) if self.nodes()[n].branch => {
                let key = self.nodes()[n].key.clone();
                if self.expanded.insert(key) {
                    self.rebuild_keeping();
                }
                true
            }
            _ => false,
        }
    }

    /// Collapses the selected group, or the selected item's group and
    /// selects it; in a tree the expanded branch, else its parent.
    pub(crate) fn collapse(&mut self) {
        match self.rows.get(self.selected).copied() {
            Some(At::Group(g) | At::Entry(g, _)) => {
                let key = self.groups()[g].key.clone();
                self.collapsed.insert(key);
                self.build_rows();
                if let Some(row) = self.rows.iter().position(|&at| at == At::Group(g)) {
                    self.selected = row;
                }
                self.keep_in_view();
            }
            Some(At::Node(n)) => {
                let node = &self.nodes()[n];
                if node.branch && self.expanded.contains(&node.key) {
                    let key = node.key.clone();
                    self.expanded.remove(&key);
                    self.rebuild_keeping();
                    return;
                }
                let depth = node.depth;
                let Some(parent) = (0..n).rev().find(|&p| self.nodes()[p].depth < depth) else {
                    return;
                };
                let key = self.nodes()[parent].key.clone();
                self.expanded.remove(&key);
                self.build_rows();
                if let Some(row) = self.rows.iter().position(|&at| at == At::Node(parent)) {
                    self.selected = row;
                }
                self.keep_in_view();
            }
            Some(At::Empty) | None => {}
        }
    }

    /// Expands a collapsed group or branch or collapses an expanded one.
    pub(crate) fn toggle(&mut self) {
        match self.rows.get(self.selected).copied() {
            Some(At::Group(g)) => {
                let key = self.groups()[g].key.clone();
                if !self.collapsed.remove(&key) {
                    self.collapsed.insert(key);
                }
            }
            Some(At::Node(n)) if self.nodes()[n].branch => {
                let key = self.nodes()[n].key.clone();
                if !self.expanded.remove(&key) {
                    self.expanded.insert(key);
                }
            }
            _ => return,
        }
        self.rebuild_keeping();
    }

    /// Opens the filter line, with the kept filter in it.
    pub(crate) fn start_filter(&mut self) {
        let filter = self.filter.get_or_insert_with(Filter::default);
        filter.editing = true;
    }

    pub(crate) fn filter_insert(&mut self, text: &str) {
        if let Some(filter) = &mut self.filter {
            filter.input.insert(text);
            self.refilter();
        }
    }

    /// A key in the filter line.
    pub(crate) fn filter_key(&mut self, key: Key) -> FilterKey {
        let Some(filter) = &mut self.filter else {
            return FilterKey::Other;
        };
        let plain = key.mods.is_empty();
        let ctrl = key.mods == Modifiers::CTRL;
        let edit: fn(&mut LineInput) = match key.code {
            KeyCode::Enter if plain => {
                filter.editing = false;
                if filter.input.text().is_empty() {
                    self.filter = None;
                    self.refilter();
                }
                return FilterKey::Kept;
            }
            KeyCode::Esc if plain => {
                self.filter = None;
                self.refilter();
                return FilterKey::Cleared;
            }
            KeyCode::Char('c') if ctrl => {
                self.filter = None;
                self.refilter();
                return FilterKey::Cleared;
            }
            KeyCode::Down if plain => {
                self.step(1);
                return FilterKey::Done;
            }
            KeyCode::Char('n') if ctrl => {
                self.step(1);
                return FilterKey::Done;
            }
            KeyCode::Char('p') if ctrl => {
                self.step(-1);
                return FilterKey::Done;
            }
            KeyCode::Up if plain => {
                self.step(-1);
                return FilterKey::Done;
            }
            KeyCode::Backspace if plain && filter.input.text().is_empty() => {
                self.filter = None;
                self.refilter();
                return FilterKey::Cleared;
            }
            KeyCode::Backspace if plain => LineInput::backspace,
            KeyCode::Delete if plain => LineInput::delete,
            KeyCode::Left if plain => LineInput::left,
            KeyCode::Right if plain => LineInput::right,
            KeyCode::Home if plain => LineInput::home,
            KeyCode::Char('a') if ctrl => LineInput::home,
            KeyCode::End if plain => LineInput::end,
            KeyCode::Char('e') if ctrl => LineInput::end,
            KeyCode::Char('u') if ctrl => LineInput::clear_to_start,
            KeyCode::Char('w') if ctrl => LineInput::delete_word_back,
            _ => return FilterKey::Other,
        };
        let before = filter.input.text().to_owned();
        edit(&mut filter.input);
        if filter.input.text() != before {
            self.refilter();
        }
        FilterKey::Done
    }

    fn refilter(&mut self) {
        self.rank();
        self.build_rows();
        self.selected = self
            .rows
            .iter()
            .position(|&at| match at {
                At::Entry(..) => true,
                At::Node(n) => !self.node_matched.is_empty() && self.node_matched[n].is_some(),
                At::Group(_) | At::Empty => false,
            })
            .unwrap_or(0);
        self.scroll = 0;
        self.keep_in_view();
    }

    /// The matched chars of each entry or node under the filter.
    fn rank(&mut self) {
        self.matched.clear();
        self.node_matched.clear();
        let Some(query) = self.filter().filter(|query| !query.trim().is_empty()) else {
            return;
        };
        let mut at = Vec::new();
        let mut items = Vec::new();
        let no_spot = || Spot {
            at: crate::jump::Where::Open(crate::document::DocumentId(0)),
            selection: querion_core::Selection::point(0),
        };
        match &self.body {
            PanelBody::List(groups) => {
                for (g, group) in groups.iter().enumerate() {
                    for (e, entry) in group.entries.iter().enumerate() {
                        at.push((g, e));
                        items.push(Item::new(
                            [
                                Cell::matched(entry.label.as_str()),
                                Cell::matched(group.label.as_str()),
                            ],
                            crate::picker::Target::Spot(entry.spot.clone()),
                        ));
                    }
                }
            }
            PanelBody::Tree(nodes) => {
                for (n, node) in nodes.iter().enumerate().filter(|(_, node)| !node.note) {
                    at.push((n, 0));
                    items.push(Item::new(
                        [Cell::matched(node.label.as_str())],
                        crate::picker::Target::Spot(no_spot()),
                    ));
                }
            }
        }
        let mut all = Items::default();
        let len = items.len();
        all.push(items);
        let kind = PickerKind::Locations { title: "" };
        let ranked = rank(&all, query, &kind, len);
        match &self.body {
            PanelBody::List(groups) => {
                self.matched = groups
                    .iter()
                    .map(|group| vec![None; group.entries.len()])
                    .collect();
            }
            PanelBody::Tree(nodes) => self.node_matched = vec![None; nodes.len()],
        }
        let tree = matches!(self.body, PanelBody::Tree(_));
        for row in ranked.rows.iter() {
            let Some(&(g, e)) = at.get(row.item) else {
                continue;
            };
            let chars = row
                .indices
                .iter()
                .filter(|char| char.cell == 0)
                .map(|char| char.index)
                .collect();
            if tree {
                self.node_matched[g] = Some(chars);
            } else {
                self.matched[g][e] = Some(chars);
            }
        }
    }

    /// The entry's matched label chars: empty without a filter, `None`
    /// when the filter hides it.
    fn matches(&self, g: usize, e: usize) -> Option<&[usize]> {
        if self.matched.is_empty() {
            return Some(&[]);
        }
        self.matched.get(g)?.get(e)?.as_deref()
    }

    /// As `matches`, of a tree node.
    fn node_matches(&self, n: usize) -> Option<&[usize]> {
        if self.node_matched.is_empty() {
            return Some(&[]);
        }
        self.node_matched.get(n)?.as_deref()
    }

    fn build_rows(&mut self) {
        let mut rows = Vec::with_capacity(self.rows.len());
        match &self.body {
            PanelBody::List(groups) => {
                for (g, group) in groups.iter().enumerate() {
                    let shown = (0..group.entries.len()).filter(|&e| self.matches(g, e).is_some());
                    let mut shown = shown.peekable();
                    if shown.peek().is_none() && !group.entries.is_empty() {
                        continue;
                    }
                    rows.push(At::Group(g));
                    if self.collapsed.contains(&group.key) {
                        continue;
                    }
                    rows.extend(shown.map(|e| At::Entry(g, e)));
                }
            }
            PanelBody::Tree(nodes) if self.node_matched.is_empty() => {
                let mut hidden_below: Option<u8> = None;
                for (n, node) in nodes.iter().enumerate() {
                    if hidden_below.is_some_and(|depth| node.depth > depth) {
                        continue;
                    }
                    hidden_below = None;
                    rows.push(At::Node(n));
                    if node.branch && !self.expanded.contains(&node.key) {
                        hidden_below = Some(node.depth);
                    }
                }
            }
            PanelBody::Tree(nodes) => {
                let deepest = nodes.iter().map(|node| usize::from(node.depth)).max();
                let mut below = vec![false; deepest.map_or(0, |d| d + 2)];
                let mut keep = vec![false; nodes.len()];
                for (n, node) in nodes.iter().enumerate().rev() {
                    let depth = usize::from(node.depth);
                    let any = self.node_matched[n].is_some() || below[depth + 1];
                    below[depth + 1] = false;
                    keep[n] = any;
                    below[depth] |= any;
                }
                rows.extend((0..nodes.len()).filter(|&n| keep[n]).map(At::Node));
            }
        }
        if rows.is_empty() {
            rows.push(At::Empty);
        }
        self.rows = rows;
    }

    /// What the selected row is.
    fn identity(&self) -> Option<Identity> {
        match *self.rows.get(self.selected)? {
            At::Group(g) => Some(Identity::Group(self.groups().get(g)?.key.clone())),
            At::Entry(g, e) => {
                let group = self.groups().get(g)?;
                Some(Identity::Entry(
                    group.key.clone(),
                    group.entries.get(e)?.key.clone(),
                ))
            }
            At::Node(n) => Some(Identity::Node(self.nodes().get(n)?.key.clone())),
            At::Empty => None,
        }
    }

    fn position_of(&self, identity: &Identity) -> Option<usize> {
        self.rows.iter().position(|&at| match (at, identity) {
            (At::Group(g), Identity::Group(key)) => self.groups()[g].key == *key,
            (At::Entry(g, e), Identity::Entry(group, entry)) => {
                self.groups()[g].key == *group && self.groups()[g].entries[e].key == *entry
            }
            (At::Node(n), Identity::Node(key)) => self.nodes()[n].key == *key,
            _ => false,
        })
    }

    fn restore(&mut self, kept: Option<&Identity>) {
        let found = kept.and_then(|kept| self.position_of(kept));
        self.selected = found.unwrap_or(self.selected);
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        self.keep_in_view();
    }

    fn rebuild_keeping(&mut self) {
        let kept = self.identity();
        self.build_rows();
        self.restore(kept.as_ref());
    }

    fn margin(&self) -> usize {
        usize::from(self.height >= 3)
    }

    /// Scrolls so the selection is in view with a row of margin.
    fn keep_in_view(&mut self) {
        let height = self.height.max(1);
        let margin = self.margin();
        if self.selected < self.scroll + margin {
            self.scroll = self.selected.saturating_sub(margin);
        } else if self.selected + margin + 1 > self.scroll + height {
            self.scroll = self.selected + margin + 1 - height;
        }
        let max = self.rows.len().saturating_sub(height);
        self.scroll = self.scroll.min(max);
    }
}

/// A panel in a dock.
#[derive(Debug, Clone)]
pub struct Panel {
    pub(crate) id: PanelId,
    pub(crate) kind: PanelKind,
    pub(crate) title: String,
    pub(crate) list: PanelList,
}

impl Panel {
    pub(crate) fn new(id: PanelId, kind: PanelKind) -> Self {
        Self {
            id,
            kind,
            title: kind.title().to_owned(),
            list: PanelList::new(kind),
        }
    }

    #[must_use]
    pub const fn id(&self) -> PanelId {
        self.id
    }

    #[must_use]
    pub const fn kind(&self) -> PanelKind {
        self.kind
    }

    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    #[must_use]
    pub const fn list(&self) -> &PanelList {
        &self.list
    }

    /// What its tab shows after the title: errors and warnings for
    /// Problems, the item count for Locations; empty for none.
    #[must_use]
    pub fn count(&self) -> String {
        match self.kind {
            PanelKind::Problems => {
                let (errors, warnings) = self.list.severity_counts();
                severity_counts(errors, warnings)
            }
            PanelKind::Locations => match self.list.item_count() {
                0 => String::new(),
                n => n.to_string(),
            },
            PanelKind::Database => String::new(),
        }
    }
}

/// `E3 W4`, leaving out a zero count.
pub(crate) fn severity_counts(errors: usize, warnings: usize) -> String {
    let mut parts = Vec::new();
    if errors > 0 {
        parts.push(format!("E{errors}"));
    }
    if warnings > 0 {
        parts.push(format!("W{warnings}"));
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use querion_core::Selection;

    use super::*;
    use crate::document::DocumentId;
    use crate::jump::Where;

    fn entry(key: &str, label: &str) -> Entry {
        Entry {
            key: key.to_owned(),
            label: label.to_owned(),
            detail: String::new(),
            right: String::new(),
            severity: Some(Severity::Error),
            spot: Spot {
                at: Where::Open(DocumentId(0)),
                selection: Selection::point(0),
            },
        }
    }

    fn group(key: &str, entries: &[(&str, &str)]) -> Arc<Group> {
        Arc::new(Group {
            key: key.to_owned(),
            label: key.to_owned(),
            detail: String::new(),
            right: String::new(),
            entries: entries.iter().map(|(k, l)| entry(k, l)).collect(),
        })
    }

    fn labels(list: &PanelList) -> Vec<String> {
        list.rows()
            .iter()
            .map(|row| format!("{}{}", "  ".repeat(usize::from(row.depth)), row.label))
            .collect()
    }

    fn list() -> PanelList {
        let mut list = PanelList::new(PanelKind::Problems);
        list.set_height(10);
        list.set_groups(vec![
            group("a.rs", &[("1", "unused x"), ("2", "missing y")]),
            group("b.rs", &[("1", "bad z")]),
        ]);
        list
    }

    #[test]
    fn rows_of_expanded_and_collapsed_groups() {
        let mut list = list();
        assert_eq!(
            labels(&list),
            ["a.rs", "  unused x", "  missing y", "b.rs", "  bad z"]
        );
        list.select(1);
        list.collapse();
        assert_eq!(labels(&list), ["a.rs", "b.rs", "  bad z"]);
        assert_eq!(list.selected(), 0);
        assert!(list.expand());
        assert_eq!(list.rows().len(), 5);
        list.select(1);
        assert!(!list.expand());
        list.select(3);
        list.toggle();
        assert_eq!(labels(&list), ["a.rs", "  unused x", "  missing y", "b.rs"]);
    }

    #[test]
    fn an_empty_list_has_one_dimmed_row() {
        let mut list = PanelList::new(PanelKind::Problems);
        assert_eq!(labels(&list), ["No problems in open files"]);
        assert!(list.rows()[0].dim);
        assert!(list.selected_spot().is_none());
        list.set_groups(Vec::new());
        assert_eq!(list.rows().len(), 1);
    }

    #[test]
    fn filter_keeps_groups_with_matches_and_marks_chars() {
        let mut list = list();
        list.start_filter();
        list.filter_insert("bad");
        assert_eq!(labels(&list), ["b.rs", "  bad z"]);
        assert_eq!(list.rows()[1].spans, [0, 1, 2]);
        assert_eq!(list.selected(), 1);
        assert_eq!(
            list.filter_key(Key::new(KeyCode::Enter, Modifiers::NONE)),
            FilterKey::Kept
        );
        assert_eq!(list.filter(), Some("bad"));
        assert!(!list.is_filtering());
        list.start_filter();
        assert_eq!(
            list.filter_key(Key::new(KeyCode::Esc, Modifiers::NONE)),
            FilterKey::Cleared
        );
        assert_eq!(list.rows().len(), 5);
        list.start_filter();
        list.filter_insert("qqq");
        assert_eq!(labels(&list), ["No matches"]);
    }

    #[test]
    fn the_group_name_matches_too() {
        let mut list = list();
        list.start_filter();
        list.filter_insert("b.rs");
        assert_eq!(labels(&list), ["b.rs", "  bad z"]);
        assert_eq!(list.rows()[1].spans, Vec::<usize>::new());
    }

    #[test]
    fn selection_is_kept_by_identity_across_a_rebuild() {
        let mut list = list();
        list.select(4);
        list.set_groups(vec![
            group("new.rs", &[("1", "first")]),
            group("a.rs", &[("1", "unused x"), ("2", "missing y")]),
            group("b.rs", &[("1", "bad z")]),
        ]);
        assert_eq!(list.rows()[list.selected()].label, "bad z");
        list.set_groups(vec![group("a.rs", &[("1", "unused x")])]);
        assert_eq!(list.selected(), 1);
    }

    #[test]
    fn scrolling_keeps_a_row_of_margin() {
        let mut list = PanelList::new(PanelKind::Locations);
        let entries: Vec<(String, String)> = (0..20)
            .map(|n| (n.to_string(), format!("line {n}")))
            .collect();
        let entries: Vec<(&str, &str)> = entries
            .iter()
            .map(|(k, l)| (k.as_str(), l.as_str()))
            .collect();
        list.set_groups(vec![group("a", &entries)]);
        list.set_height(5);
        list.select(4);
        assert_eq!(list.scroll(), 1);
        list.select(20);
        assert_eq!(list.scroll(), 16);
        list.select(16);
        assert_eq!(list.scroll(), 15);
        assert!(list.scroll_by(-100));
        assert_eq!(list.scroll(), 0);
        assert_eq!(list.selected(), 3);
        list.page(true);
        assert_eq!(list.selected(), 8);
    }

    #[test]
    fn select_index_expands_and_clears_a_hiding_filter() {
        let mut list = list();
        list.select(0);
        list.collapse();
        list.start_filter();
        list.filter_insert("bad");
        assert!(list.select_index(1));
        assert_eq!(list.filter(), None);
        assert_eq!(list.rows()[list.selected()].label, "missing y");
        assert_eq!(list.selected_index(), Some(1));
        assert!(!list.select_index(3));
    }

    fn key_strategy() -> impl Strategy<Value = u8> {
        0u8..10
    }

    proptest! {
        #[test]
        fn any_key_sequence_keeps_the_selection_in_the_rows_and_in_view(
            keys in proptest::collection::vec(key_strategy(), 0..60),
            height in 1usize..8,
        ) {
            let mut list = list();
            list.set_height(height);
            for key in keys {
                match key {
                    0 => list.step(1),
                    1 => list.step(-1),
                    2 => list.page(true),
                    3 => list.page(false),
                    4 => { list.expand(); }
                    5 => list.collapse(),
                    6 => list.toggle(),
                    7 => { list.scroll_by(3); }
                    8 => { list.scroll_by(-2); }
                    _ => list.select(usize::MAX),
                }
                prop_assert!(list.selected() < list.rows().len());
                prop_assert!(list.selected() >= list.scroll());
                prop_assert!(list.selected() < list.scroll() + height);
            }
        }
    }
}
