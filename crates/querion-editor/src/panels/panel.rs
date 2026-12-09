//! Panels shown in the docks: a tree of rows with a selection,
//! scrolling and a filter.

use std::collections::BTreeSet;
use std::fmt;

use querion_config::{Color, ConnectionColor, Key, KeyCode, Modifiers};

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
    /// The connections' schemas as a tree.
    Database,
}

impl PanelKind {
    pub const ALL: [Self; 1] = [Self::Database];

    /// The name in the session and the config.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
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
            Self::Database => "Database",
        }
    }

    const fn empty(self) -> &'static str {
        match self {
            Self::Database => "No connections; database_add adds one",
        }
    }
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
    /// Its connection's color.
    pub(crate) color: Option<ConnectionColor>,
}

/// What a row stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    Node(usize),
    Empty,
}

/// What the selection is kept on across a rebuild.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity(String);

/// One shown row as plain data for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub depth: u8,
    /// A branch's chevron: `Some(true)` expanded.
    pub chevron: Option<bool>,
    pub label: String,
    /// The label's chars the filter matched, as char indices.
    pub spans: Vec<usize>,
    pub detail: String,
    /// Drawn right-aligned and never cut.
    pub right: String,
    /// Drawn before the label.
    pub icon: Option<TreeIcon>,
    /// Drawn dimmed, as the row of an empty list.
    pub dim: bool,
    /// Laid over the row's background, under the selection.
    pub tint: Option<Color>,
    /// The label's color, opaque, in place of the text color.
    pub label_color: Option<Color>,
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

/// The rows a panel shows: the nodes under expanded nodes, narrowed by
/// a filter, with a selection kept in view.
#[derive(Debug, Clone)]
pub struct PanelList {
    nodes: Vec<Node>,
    /// The nodes shown with their children.
    expanded: BTreeSet<String>,
    filter: Option<Filter>,
    /// Per node, the label chars the filter matched; `None` for a node
    /// it does not match. Empty without a filter.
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
            nodes: Vec::new(),
            expanded: BTreeSet::new(),
            filter: None,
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

    fn nodes(&self) -> &[Node] {
        &self.nodes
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
            icon: None,
            dim: false,
            tint: None,
            label_color: None,
            at,
        };
        match at {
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
                    tint: node.color.map(|color| color.tint),
                    label_color: node
                        .color
                        .filter(|_| node.icon == Some(TreeIcon::Connection))
                        .map(|color| color.rgb),
                    ..plain
                }
            }
            At::Empty => Row {
                label: if self.nodes.is_empty() {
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

    /// Replaces the tree's nodes, keeping what is expanded and the
    /// selection on the same node, else on the nearest row.
    pub(crate) fn set_nodes(&mut self, nodes: Vec<Node>) {
        let kept = self.identity();
        self.nodes = nodes;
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

    /// The selected tree node's key.
    #[must_use]
    pub fn selected_key(&self) -> Option<&str> {
        match *self.rows.get(self.selected)? {
            At::Node(n) => Some(&self.nodes()[n].key),
            At::Empty => None,
        }
    }

    /// The tree's expanded nodes.
    pub(crate) const fn expanded(&self) -> &BTreeSet<String> {
        &self.expanded
    }

    pub(crate) fn selected_is_branch(&self) -> bool {
        match self.rows.get(self.selected).copied() {
            Some(At::Node(n)) => self.nodes()[n].branch,
            _ => false,
        }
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

    /// Expands the selected branch; false on a leaf.
    pub(crate) fn expand(&mut self) -> bool {
        match self.rows.get(self.selected).copied() {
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

    /// Collapses the selected expanded branch, else its parent and
    /// selects it.
    pub(crate) fn collapse(&mut self) {
        match self.rows.get(self.selected).copied() {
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

    /// Expands a collapsed branch or collapses an expanded one.
    pub(crate) fn toggle(&mut self) {
        match self.rows.get(self.selected).copied() {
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
                At::Node(n) => !self.node_matched.is_empty() && self.node_matched[n].is_some(),
                At::Empty => false,
            })
            .unwrap_or(0);
        self.scroll = 0;
        self.keep_in_view();
    }

    /// The matched chars of each node under the filter.
    fn rank(&mut self) {
        self.node_matched.clear();
        let Some(query) = self.filter().filter(|query| !query.trim().is_empty()) else {
            return;
        };
        let anywhere = || crate::jump::Spot {
            at: crate::jump::Where::Open(crate::document::DocumentId(0)),
            selection: querion_core::Selection::point(0),
        };
        let mut at = Vec::new();
        let mut items = Vec::new();
        for (n, node) in self.nodes.iter().enumerate().filter(|(_, node)| !node.note) {
            at.push(n);
            items.push(Item::new(
                [Cell::matched(node.label.as_str())],
                crate::picker::Target::Spot(anywhere()),
            ));
        }
        let mut all = Items::default();
        let len = items.len();
        all.push(items);
        let ranked = rank(&all, query, &PickerKind::Buffers, len);
        self.node_matched = vec![None; self.nodes.len()];
        for row in ranked.rows.iter() {
            let Some(&n) = at.get(row.item) else {
                continue;
            };
            self.node_matched[n] = Some(
                row.indices
                    .iter()
                    .filter(|char| char.cell == 0)
                    .map(|char| char.index)
                    .collect(),
            );
        }
    }

    /// The node's matched label chars: empty without a filter, `None`
    /// when the filter hides it.
    fn node_matches(&self, n: usize) -> Option<&[usize]> {
        if self.node_matched.is_empty() {
            return Some(&[]);
        }
        self.node_matched.get(n)?.as_deref()
    }

    fn build_rows(&mut self) {
        let mut rows = Vec::with_capacity(self.rows.len());
        let nodes = &self.nodes;
        if self.node_matched.is_empty() {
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
        } else {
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
        if rows.is_empty() {
            rows.push(At::Empty);
        }
        self.rows = rows;
    }

    /// What the selected row is.
    fn identity(&self) -> Option<Identity> {
        match *self.rows.get(self.selected)? {
            At::Node(n) => Some(Identity(self.nodes().get(n)?.key.clone())),
            At::Empty => None,
        }
    }

    fn position_of(&self, identity: &Identity) -> Option<usize> {
        self.rows.iter().position(|&at| match at {
            At::Node(n) => self.nodes()[n].key == identity.0,
            At::Empty => false,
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
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn node(key: &str, depth: u8, branch: bool) -> Node {
        Node {
            key: key.to_owned(),
            depth,
            label: key.rsplit('/').next().unwrap_or(key).to_owned(),
            detail: String::new(),
            right: String::new(),
            icon: None,
            branch,
            note: false,
            color: None,
        }
    }

    fn labels(list: &PanelList) -> Vec<String> {
        list.rows()
            .iter()
            .map(|row| format!("{}{}", "  ".repeat(usize::from(row.depth)), row.label))
            .collect()
    }

    fn list() -> PanelList {
        let mut list = PanelList::new(PanelKind::Database);
        list.set_height(10);
        list.set_nodes(vec![
            node("a", 0, true),
            node("a/users", 1, false),
            node("a/orders", 1, false),
            node("b", 0, true),
            node("b/bad", 1, false),
        ]);
        list
    }

    #[test]
    fn rows_of_expanded_and_collapsed_branches() {
        let mut list = list();
        assert_eq!(labels(&list), ["a", "b"]);
        assert!(list.expand());
        assert_eq!(labels(&list), ["a", "  users", "  orders", "b"]);
        list.select(1);
        assert!(!list.expand());
        list.collapse();
        assert_eq!(labels(&list), ["a", "b"]);
        assert_eq!(list.selected(), 0);
        list.select(1);
        list.toggle();
        assert_eq!(labels(&list), ["a", "b", "  bad"]);
        assert!(list.selected_is_branch());
    }

    #[test]
    fn an_empty_list_has_one_dimmed_row() {
        let mut list = PanelList::new(PanelKind::Database);
        assert_eq!(labels(&list), ["No connections; database_add adds one"]);
        assert!(list.rows()[0].dim);
        assert!(list.selected_key().is_none());
        list.set_nodes(Vec::new());
        assert_eq!(list.rows().len(), 1);
    }

    #[test]
    fn filter_keeps_the_parents_of_matches_and_marks_chars() {
        let mut list = list();
        list.start_filter();
        list.filter_insert("bad");
        assert_eq!(labels(&list), ["b", "  bad"]);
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
        assert_eq!(list.rows().len(), 2);
        list.start_filter();
        list.filter_insert("qqq");
        assert_eq!(labels(&list), ["No matches"]);
    }

    #[test]
    fn selection_is_kept_by_identity_across_a_rebuild() {
        let mut list = list();
        list.select(1);
        list.set_nodes(vec![
            node("new", 0, false),
            node("a", 0, true),
            node("b", 0, true),
        ]);
        assert_eq!(list.selected_key(), Some("b"));
        list.set_nodes(vec![node("a", 0, true)]);
        assert_eq!(list.selected(), 0);
    }

    #[test]
    fn scrolling_keeps_a_row_of_margin() {
        let mut list = PanelList::new(PanelKind::Database);
        let keys: Vec<String> = (0..21).map(|n| format!("t{n}")).collect();
        list.set_nodes(keys.iter().map(|key| node(key, 0, false)).collect());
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
