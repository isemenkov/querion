//! A picker's rows as a tree: nodes flattened in order with their
//! parent, depth and subtree end, folds, the rows a query leaves with the
//! ancestors of its matches as context rows, and the guide parts drawn
//! before each row. The symbol outline and the git status picker are built on
//! it.

use nucleo_matcher::Utf32Str;

use super::{Cell, CellChar, CellStyle, Item, Target};
use crate::git_tree::ChangeTree;
use crate::rows::Guide;
use crate::symbols::Outline;

/// One node of a tree flattened in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Node {
    pub(crate) parent: Option<usize>,
    pub(crate) depth: usize,
    /// One past its last descendant.
    pub(crate) end: usize,
}

impl Node {
    pub(crate) const fn has_children(&self, at: usize) -> bool {
        self.end > at + 1
    }
}

/// A row shown: its node, whether it is only there as the ancestor of a
/// match, and the chars the query matched.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    node: usize,
    context: bool,
    indices: Vec<CellChar>,
}

/// What a row draws before its icon: its guides, its fold marker, and
/// whether it is folded with children hidden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lead {
    pub(crate) guides: Cell,
    pub(crate) fold: Cell,
    pub(crate) folded: bool,
}

const OPEN: &str = "▾ ";
const CLOSED: &str = "▸ ";
const LEAF: &str = "  ";
/// What a folded row shows after its name.
pub(crate) const FOLDED: &str = " …";

/// The cell of the name: guides, fold marker and icon are drawn inline
/// before it.
pub(crate) const NAME_CELL: usize = 3;

/// The nodes, which are folded, and the rows shown.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tree {
    nodes: Vec<Node>,
    folded: Vec<bool>,
    rows: Vec<Shown>,
    /// The row of each node, `None` for one not shown.
    row_of: Vec<Option<usize>>,
    matched: usize,
    /// The row of the best scored match, while searching.
    best: Option<usize>,
    searching: bool,
}

impl Tree {
    /// `nodes` in place of the old, none folded and no rows shown.
    pub(crate) fn set_nodes(&mut self, nodes: Vec<Node>) {
        self.folded = vec![false; nodes.len()];
        self.nodes = nodes;
        self.rows.clear();
        self.row_of.clear();
    }

    pub(crate) const fn len(&self) -> usize {
        self.nodes.len()
    }

    pub(crate) fn node(&self, n: usize) -> Option<&Node> {
        self.nodes.get(n)
    }

    pub(crate) fn parent(&self, n: usize) -> Option<usize> {
        self.nodes.get(n).and_then(|node| node.parent)
    }

    pub(crate) fn has_children(&self, n: usize) -> bool {
        self.nodes.get(n).is_some_and(|node| node.has_children(n))
    }

    pub(crate) fn is_folded(&self, n: usize) -> bool {
        self.folded.get(n) == Some(&true)
    }

    /// Folds or unfolds node `n`; true when that changed it.
    pub(crate) fn set_folded(&mut self, n: usize, folded: bool) -> bool {
        match self.folded.get_mut(n) {
            Some(slot) if *slot != folded => {
                *slot = folded;
                true
            }
            _ => false,
        }
    }

    pub(crate) const fn searching(&self) -> bool {
        self.searching
    }

    /// What folding node `n` folds: itself, or its parent for a leaf;
    /// nothing while searching.
    pub(crate) fn fold_target(&self, n: usize) -> Option<usize> {
        if self.searching {
            return None;
        }
        let node = self.nodes.get(n)?;
        if node.has_children(n) {
            Some(n)
        } else {
            node.parent
        }
    }

    /// Every node as a row, folds applied.
    pub(crate) fn show_all(&mut self) {
        self.best = None;
        self.searching = false;
        self.rows.clear();
        let mut n = 0;
        while n < self.nodes.len() {
            self.rows.push(Shown {
                node: n,
                context: false,
                indices: Vec::new(),
            });
            n = if self.is_folded(n) {
                self.nodes[n].end
            } else {
                n + 1
            };
        }
        self.matched = self.nodes.len();
        self.index_rows();
    }

    /// The nodes with a score as rows, with every ancestor as a context
    /// row, in order and folds ignored; `indices` gives the matched chars
    /// of a scored node.
    pub(crate) fn show_matches(
        &mut self,
        scores: &[Option<u32>],
        mut indices: impl FnMut(usize) -> Vec<CellChar>,
    ) {
        self.best = None;
        self.searching = true;
        self.rows.clear();
        let len = self.nodes.len();
        let score = |n: usize| scores.get(n).copied().flatten();
        let mut shown = vec![false; len];
        for n in (0..len).rev() {
            if score(n).is_some() || shown[n] {
                shown[n] = true;
                if let Some(up) = self.nodes[n].parent {
                    shown[up] = true;
                }
            }
        }
        let mut best: Option<(u32, usize)> = None;
        for n in (0..len).filter(|&n| shown[n]) {
            let found = score(n);
            if let Some(points) = found
                && best.is_none_or(|(kept, _)| points > kept)
            {
                best = Some((points, self.rows.len()));
            }
            self.rows.push(Shown {
                node: n,
                context: found.is_none(),
                indices: if found.is_some() {
                    indices(n)
                } else {
                    Vec::new()
                },
            });
        }
        self.matched = (0..len).filter(|&n| score(n).is_some()).count();
        self.best = best.map(|(_, row)| row);
        self.index_rows();
    }

    fn index_rows(&mut self) {
        self.row_of.clear();
        self.row_of.resize(self.nodes.len(), None);
        for (row, shown) in self.rows.iter().enumerate() {
            self.row_of[shown.node] = Some(row);
        }
    }

    /// The scored nodes; every node while not searching.
    pub(crate) const fn matched(&self) -> usize {
        self.matched
    }

    pub(crate) const fn best(&self) -> Option<usize> {
        self.best
    }

    #[cfg(test)]
    pub(crate) fn rows(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn row_node(&self, row: usize) -> Option<usize> {
        self.rows.get(row).map(|shown| shown.node)
    }

    pub(crate) fn row_of(&self, node: usize) -> Option<usize> {
        self.row_of.get(node).copied().flatten()
    }

    /// Whether row `row` is only an ancestor of a match.
    pub(crate) fn is_context(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|shown| shown.context)
    }

    pub(crate) fn indices(&self, row: usize) -> &[CellChar] {
        self.rows
            .get(row)
            .map_or(&[], |shown| shown.indices.as_slice())
    }

    /// The row of `node`, else of its nearest shown ancestor.
    pub(crate) fn row_near(&self, node: usize) -> Option<usize> {
        let mut at = Some(node);
        while let Some(n) = at {
            if let Some(row) = self.row_of(n) {
                return Some(row);
            }
            at = self.parent(n);
        }
        None
    }

    /// The lead of each row shown: guides to each ancestor, then the
    /// fold marker, open when its children show and folded when they are
    /// hidden.
    pub(crate) fn leads(&self) -> Vec<Lead> {
        let mut last_child = vec![false; self.rows.len()];
        let mut seen = vec![false; self.nodes.len() + 1];
        for (row, shown) in self.rows.iter().enumerate().rev() {
            let parent = self.nodes[shown.node].parent.map_or(0, |up| up + 1);
            if !seen[parent] {
                seen[parent] = true;
                last_child[row] = true;
            }
        }
        let mut lasts: Vec<bool> = Vec::new();
        let mut leads = Vec::with_capacity(self.rows.len());
        for (row, shown) in self.rows.iter().enumerate() {
            let n = shown.node;
            let node = &self.nodes[n];
            lasts.truncate(node.depth);
            let mut guides = Vec::new();
            if node.depth > 0 {
                for &last in lasts.iter().skip(1) {
                    guides.push(if last { Guide::Past } else { Guide::Through });
                }
                guides.push(if last_child[row] {
                    Guide::Last
                } else {
                    Guide::Middle
                });
            }
            lasts.push(last_child[row]);
            let shown_kids = self
                .rows
                .get(row + 1)
                .is_some_and(|next| self.nodes[next.node].parent == Some(n));
            let folded = !self.searching && self.is_folded(n) && node.has_children(n);
            let fold = if shown_kids {
                Cell::styled(OPEN, CellStyle::Fold { open: true })
            } else if folded {
                Cell::styled(CLOSED, CellStyle::Fold { open: false })
            } else {
                Cell::styled(LEAF, CellStyle::Normal)
            };
            leads.push(Lead {
                guides: Cell::guides(guides, shown.context),
                fold,
                folded,
            });
        }
        leads
    }
}

/// `name` as the matcher reads it, its chars kept in `chars` when it is
/// not ASCII.
pub(crate) fn haystack<'a>(name: &'a str, chars: &'a mut Vec<char>) -> Utf32Str<'a> {
    if name.is_ascii() {
        return Utf32Str::Ascii(name.as_bytes());
    }
    chars.clear();
    chars.extend(name.chars());
    Utf32Str::Unicode(chars)
}

/// The folds of a tree's owner, kept by the owner's own keys so they
/// survive the nodes being built again.
pub(crate) trait Folds {
    fn tree(&self) -> &Tree;

    /// Folds or unfolds node `n` and remembers it.
    fn set_fold(&mut self, n: usize, folded: bool);

    /// Forgets every fold remembered.
    fn forget_folds(&mut self);

    /// Folds node `n`, or its parent for a leaf; the node now on the
    /// folded row. Nothing while searching.
    fn fold(&mut self, n: usize) -> Option<usize> {
        let target = self.tree().fold_target(n)?;
        self.set_fold(target, true);
        Some(target)
    }

    fn unfold(&mut self, n: usize) {
        if !self.tree().searching() && n < self.tree().len() {
            self.set_fold(n, false);
        }
    }

    /// Folds every node with children, or unfolds every one. Nothing
    /// while searching.
    fn fold_all(&mut self, folded: bool) {
        if self.tree().searching() {
            return;
        }
        for n in 0..self.tree().len() {
            if !folded || self.tree().has_children(n) {
                self.set_fold(n, folded);
            }
        }
        if !folded {
            self.forget_folds();
        }
    }
}

/// What a tree picker's rows are: a document's outline or a repository's
/// changes.
#[derive(Debug, Clone)]
pub(crate) enum TreeView {
    Outline(Outline),
    Changes(ChangeTree),
}

impl TreeView {
    pub(crate) fn tree(&self) -> &Tree {
        match self {
            Self::Outline(outline) => outline.tree(),
            Self::Changes(changes) => changes.tree(),
        }
    }

    pub(crate) fn refresh(&mut self, query: &str) {
        match self {
            Self::Outline(outline) => outline.refresh(query),
            Self::Changes(changes) => changes.refresh(query),
        }
    }

    pub(crate) fn items(&self) -> Vec<Item> {
        match self {
            Self::Outline(outline) => outline.items(),
            Self::Changes(changes) => changes.items(),
        }
    }

    /// The nodes the query matched: every symbol, or every file row,
    /// while it is empty.
    pub(crate) fn matched(&self) -> usize {
        match self {
            Self::Changes(changes) if !changes.tree().searching() => changes.files(),
            _ => self.tree().matched(),
        }
    }

    /// What the count is out of.
    pub(crate) fn total(&self) -> usize {
        match self {
            Self::Outline(outline) => outline.len(),
            Self::Changes(changes) => changes.files(),
        }
    }

    /// The node `target` is the row of.
    pub(crate) fn node_of(&self, target: &Target) -> Option<usize> {
        match (self, target) {
            (Self::Outline(outline), Target::Symbol { symbol, .. }) => {
                (*symbol < outline.len()).then_some(*symbol)
            }
            (Self::Changes(changes), target) => changes.node_of(target),
            (Self::Outline(_), _) => None,
        }
    }

    /// Whether `ret` on node `n` toggles its fold rather than opening it.
    pub(crate) fn toggles(&self, n: usize) -> bool {
        match self {
            Self::Outline(_) => false,
            Self::Changes(changes) => changes.is_dir(n),
        }
    }

    fn folds(&mut self) -> &mut dyn Folds {
        match self {
            Self::Outline(outline) => outline,
            Self::Changes(changes) => changes,
        }
    }

    pub(crate) fn fold(&mut self, n: usize) -> Option<usize> {
        self.folds().fold(n)
    }

    pub(crate) fn unfold(&mut self, n: usize) {
        self.folds().unfold(n);
    }

    pub(crate) fn fold_all(&mut self, folded: bool) {
        self.folds().fold_all(folded);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `a { b { c }, d }, e`.
    fn sample() -> Tree {
        let node = |parent, depth, end| Node { parent, depth, end };
        let mut tree = Tree::default();
        tree.set_nodes(vec![
            node(None, 0, 4),
            node(Some(0), 1, 3),
            node(Some(1), 2, 3),
            node(Some(0), 1, 4),
            node(None, 0, 5),
        ]);
        tree
    }

    fn guides(tree: &Tree) -> Vec<String> {
        tree.leads()
            .iter()
            .map(|lead| format!("{}{}", lead.guides.sketch(), lead.fold.text))
            .collect()
    }

    #[test]
    fn rows_draw_guides_and_folds() {
        let mut tree = sample();
        tree.show_all();
        assert_eq!(guides(&tree), ["▾ ", "├╴▾ ", "│ └╴  ", "└╴  ", "  "]);
        let leads = tree.leads();
        let lead = &leads[2];
        assert_eq!(&*lead.guides.text, "    ");
        assert_eq!(&*lead.guides.guides, [Guide::Through, Guide::Last]);
        assert_eq!(lead.guides.style, CellStyle::Guides { context: false });
        tree.set_folded(1, true);
        tree.show_all();
        assert_eq!(guides(&tree), ["▾ ", "├╴▸ ", "└╴  ", "  "]);
        assert!(tree.leads()[1].folded);
        assert_eq!(tree.row_near(2), Some(1));
        assert_eq!(tree.fold_target(2), Some(1));
        assert_eq!(tree.fold_target(4), None);
    }

    #[test]
    fn matches_keep_their_ancestors_and_the_best_row() {
        let mut tree = sample();
        tree.set_folded(0, true);
        tree.show_matches(&[None, None, Some(3), None, Some(5)], |n| {
            vec![CellChar { cell: 0, index: n }]
        });
        assert_eq!(tree.rows(), 4);
        assert!(tree.is_context(0) && tree.is_context(1) && !tree.is_context(2));
        assert_eq!(tree.best(), Some(3));
        assert_eq!(tree.matched(), 2);
        assert_eq!(tree.indices(2), [CellChar { cell: 0, index: 2 }]);
        assert_eq!(tree.fold_target(2), None);
        assert_eq!(tree.row_of(3), None);
        assert_eq!(guides(&tree), ["▾ ", "└╴▾ ", "  └╴  ", "  "]);
        let leads = tree.leads();
        assert_eq!(leads[1].guides.style, CellStyle::Guides { context: true });
        assert_eq!(leads[2].guides.style, CellStyle::Guides { context: false });
        assert_eq!(&*leads[2].guides.guides, [Guide::Past, Guide::Last]);
    }
}
