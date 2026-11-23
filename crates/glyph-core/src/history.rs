use std::error::Error;
use std::fmt;
use std::time::{Duration, Instant};

use crate::change::{ChangeError, ChangeSet};
use crate::selection::{Range, Selection};
use crate::text::Rope;
use crate::transaction::Transaction;

/// Edits closer together than this merge into one revision.
pub const DEFAULT_PAUSE: Duration = Duration::from_secs(1);

/// A node of the undo tree; ids are given in creation order, the root is 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Revision(usize);

impl Revision {
    pub const ROOT: Self = Self(0);

    #[must_use]
    pub const fn new(index: usize) -> Self {
        Self(index)
    }

    #[must_use]
    pub const fn index(self) -> usize {
        self.0
    }
}

impl fmt::Display for Revision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryError {
    Change(ChangeError),
    UnknownRevision { revision: Revision, len: usize },
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Change(err) => write!(f, "{err}"),
            Self::UnknownRevision { revision, len } => {
                write!(
                    f,
                    "revision {revision} does not exist, the history has {len} revisions"
                )
            }
        }
    }
}

impl Error for HistoryError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Change(err) => Some(err),
            Self::UnknownRevision { .. } => None,
        }
    }
}

impl From<ChangeError> for HistoryError {
    fn from(err: ChangeError) -> Self {
        Self::Change(err)
    }
}

#[derive(Debug, Clone)]
struct Node {
    parent: usize,
    depth: usize,
    last_child: Option<usize>,
    changes: ChangeSet,
    inverse: ChangeSet,
    selection_before: Selection,
    selection_after: Selection,
    created: Option<Instant>,
}

/// Branching undo history of one document.
///
/// Nodes are never removed, so a `Revision` stays valid for the life of the
/// history. Edits merge into the current revision while the group is open:
/// `seal` closes it, and so does every move through the tree.
#[derive(Debug, Clone)]
pub struct History {
    nodes: Vec<Node>,
    current: usize,
    open: bool,
    pause: Duration,
}

impl History {
    /// A history of a text of `len` chars with the default pause.
    #[must_use]
    pub fn new(len: usize) -> Self {
        Self::with_pause(len, DEFAULT_PAUSE)
    }

    /// `Duration::ZERO` turns grouping by time off.
    #[must_use]
    pub fn with_pause(len: usize, pause: Duration) -> Self {
        let root = Node {
            parent: 0,
            depth: 0,
            last_child: None,
            changes: ChangeSet::identity(len),
            inverse: ChangeSet::identity(len),
            selection_before: Selection::point(0),
            selection_after: Selection::point(0),
            created: None,
        };
        Self {
            nodes: vec![root],
            current: 0,
            open: false,
            pause,
        }
    }

    #[must_use]
    pub const fn current(&self) -> Revision {
        Revision(self.current)
    }

    #[must_use]
    pub const fn at_root(&self) -> bool {
        self.current == 0
    }

    #[must_use]
    pub const fn can_undo(&self) -> bool {
        !self.at_root()
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        self.nodes[self.current].last_child.is_some()
    }

    /// Number of revisions, the root included.
    #[must_use]
    pub fn revision_count(&self) -> usize {
        self.nodes.len()
    }

    /// Closes the open group: the next edit starts a new revision.
    pub fn seal(&mut self) {
        self.open = false;
    }

    /// Applies `tx` to `rope` and records it. The edit merges into the
    /// current revision when the group is open, less than the pause has
    /// passed since the last edit and `selection_before` is the selection
    /// that edit left. A change set that changes nothing is not recorded.
    ///
    /// # Errors
    ///
    /// `Change` if the rope is not the current revision's text, if
    /// `selection_before` does not fit it, or as in `Transaction::apply`.
    /// Rope and history are left unchanged.
    pub fn apply(
        &mut self,
        tx: &Transaction,
        selection_before: &Selection,
        rope: &mut Rope,
        now: Instant,
    ) -> Result<(), HistoryError> {
        let merge = self.merges(selection_before, now);
        self.record(tx, selection_before, rope, now, merge)
    }

    /// As `apply`, but the edit composes into the current revision
    /// whatever the pause, the seal and the selection, unless that
    /// revision is the root, has children or is `saved`; then it starts a
    /// new one. Returns whether it composed. A composed revision stays
    /// one even when its change set becomes the identity.
    ///
    /// # Errors
    ///
    /// As `apply`.
    pub fn apply_joined(
        &mut self,
        tx: &Transaction,
        selection_before: &Selection,
        rope: &mut Rope,
        now: Instant,
        saved: Option<Revision>,
    ) -> Result<bool, HistoryError> {
        let joins = !self.at_root()
            && self.nodes[self.current].last_child.is_none()
            && saved != Some(self.current());
        self.record(tx, selection_before, rope, now, joins)?;
        Ok(joins && !tx.changes().is_identity())
    }

    fn record(
        &mut self,
        tx: &Transaction,
        selection_before: &Selection,
        rope: &mut Rope,
        now: Instant,
        merge: bool,
    ) -> Result<(), HistoryError> {
        let len = self.nodes[self.current].changes.len_after();
        check_len(len, rope.len_chars())?;
        if let Some(pos) = selection_before.iter().map(Range::to).find(|&to| to > len) {
            return Err(ChangeError::SelectionOutOfBounds { pos, len }.into());
        }
        if tx.changes().is_identity() {
            tx.apply(rope)?;
            return Ok(());
        }
        let inverse = tx.changes().invert(rope.slice(..))?;
        let selection_after = tx
            .selection()
            .cloned()
            .unwrap_or_else(|| selection_before.map(tx.changes()));
        let merged = if merge {
            let node = &self.nodes[self.current];
            Some((
                node.changes.compose(tx.changes())?,
                inverse.compose(&node.inverse)?,
            ))
        } else {
            None
        };
        tx.apply(rope)?;
        if let Some((changes, inverse)) = merged {
            let node = &mut self.nodes[self.current];
            node.changes = changes;
            node.inverse = inverse;
            node.selection_after = selection_after;
            node.created = Some(now);
        } else {
            let id = self.nodes.len();
            let depth = self.nodes[self.current].depth + 1;
            self.nodes.push(Node {
                parent: self.current,
                depth,
                last_child: None,
                changes: tx.changes().clone(),
                inverse,
                selection_before: selection_before.clone(),
                selection_after,
                created: Some(now),
            });
            self.nodes[self.current].last_child = Some(id);
            self.current = id;
        }
        self.open = true;
        Ok(())
    }

    /// Moves to the parent; `None` at the root.
    ///
    /// # Errors
    ///
    /// `Change` if the rope is not the current revision's text; rope and
    /// history are left unchanged.
    pub fn undo(&mut self, rope: &mut Rope) -> Result<Option<Transaction>, HistoryError> {
        if self.at_root() {
            self.seal();
            return Ok(None);
        }
        let node = &self.nodes[self.current];
        let tx =
            Transaction::new(node.inverse.clone()).with_selection(node.selection_before.clone());
        tx.apply(rope)?;
        let parent = node.parent;
        self.nodes[parent].last_child = Some(self.current);
        self.current = parent;
        self.seal();
        Ok(Some(tx))
    }

    /// Moves to the child last undone from, or the newest one after an
    /// edit; `None` at a leaf.
    ///
    /// # Errors
    ///
    /// `Change` if the rope is not the current revision's text; rope and
    /// history are left unchanged.
    pub fn redo(&mut self, rope: &mut Rope) -> Result<Option<Transaction>, HistoryError> {
        let Some(child) = self.nodes[self.current].last_child else {
            self.seal();
            return Ok(None);
        };
        let node = &self.nodes[child];
        let tx =
            Transaction::new(node.changes.clone()).with_selection(node.selection_after.clone());
        tx.apply(rope)?;
        self.current = child;
        self.seal();
        Ok(Some(tx))
    }

    /// Moves to any revision in one change set, through the common
    /// ancestor. The selection is the target's selection after its edit, or,
    /// for a jump to an ancestor, the one before the last edit undone.
    ///
    /// # Errors
    ///
    /// `UnknownRevision` for an id the history has not given out; `Change`
    /// if the rope is not the current revision's text. Rope and history are
    /// left unchanged.
    pub fn jump_to(
        &mut self,
        target: Revision,
        rope: &mut Rope,
    ) -> Result<Option<Transaction>, HistoryError> {
        let target = target.0;
        if target >= self.nodes.len() {
            return Err(HistoryError::UnknownRevision {
                revision: Revision(target),
                len: self.nodes.len(),
            });
        }
        if target == self.current {
            self.seal();
            return Ok(None);
        }
        let (up, down) = self.path(self.current, target);
        let mut changes = ChangeSet::identity(self.nodes[self.current].changes.len_after());
        for &id in &up {
            changes = compose_on_path(&changes, &self.nodes[id].inverse)?;
        }
        for &id in down.iter().rev() {
            changes = compose_on_path(&changes, &self.nodes[id].changes)?;
        }
        let selection = match up.last() {
            Some(&id) if down.is_empty() => &self.nodes[id].selection_before,
            _ => &self.nodes[target].selection_after,
        };
        let tx = Transaction::new(changes).with_selection(selection.clone());
        tx.apply(rope)?;
        for &id in up.iter().chain(down.iter().rev()) {
            let parent = self.nodes[id].parent;
            self.nodes[parent].last_child = Some(id);
        }
        self.current = target;
        self.seal();
        Ok(Some(tx))
    }

    /// Jumps `n` revisions back in creation order, across branches; stops
    /// at the root.
    ///
    /// # Errors
    ///
    /// As `jump_to`.
    pub fn earlier(
        &mut self,
        n: usize,
        rope: &mut Rope,
    ) -> Result<Option<Transaction>, HistoryError> {
        self.jump_to(Revision(self.current.saturating_sub(n)), rope)
    }

    /// Jumps `n` revisions forward in creation order, across branches;
    /// stops at the newest.
    ///
    /// # Errors
    ///
    /// As `jump_to`.
    pub fn later(
        &mut self,
        n: usize,
        rope: &mut Rope,
    ) -> Result<Option<Transaction>, HistoryError> {
        let newest = self.nodes.len() - 1;
        self.jump_to(Revision(self.current.saturating_add(n).min(newest)), rope)
    }

    /// The newest revision whose last edit was at or before `time`; the
    /// root if there is none.
    #[must_use]
    pub fn revision_at(&self, time: Instant) -> Revision {
        Revision(self.nodes[1..].partition_point(|node| node.created.is_some_and(|at| at <= time)))
    }

    fn merges(&self, selection_before: &Selection, now: Instant) -> bool {
        let node = &self.nodes[self.current];
        self.open
            && node
                .created
                .is_some_and(|at| now.saturating_duration_since(at) < self.pause)
            && *selection_before == node.selection_after
    }

    /// Nodes left going up from `from` (nearest first) and nodes entered
    /// going down to `to` (deepest first).
    fn path(&self, from: usize, to: usize) -> (Vec<usize>, Vec<usize>) {
        let (mut a, mut b) = (from, to);
        let (mut up, mut down) = (Vec::new(), Vec::new());
        while self.nodes[a].depth > self.nodes[b].depth {
            up.push(a);
            a = self.nodes[a].parent;
        }
        while self.nodes[b].depth > self.nodes[a].depth {
            down.push(b);
            b = self.nodes[b].parent;
        }
        while a != b {
            up.push(a);
            down.push(b);
            a = self.nodes[a].parent;
            b = self.nodes[b].parent;
        }
        (up, down)
    }
}

fn check_len(expected: usize, actual: usize) -> Result<(), ChangeError> {
    if expected == actual {
        Ok(())
    } else {
        Err(ChangeError::LengthMismatch { expected, actual })
    }
}

fn compose_on_path(changes: &ChangeSet, next: &ChangeSet) -> Result<ChangeSet, HistoryError> {
    debug_assert_eq!(changes.len_after(), next.len_before());
    Ok(changes.compose(next)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::Edit;

    const STEP: Duration = Duration::from_millis(10);

    struct Doc {
        history: History,
        rope: Rope,
        selection: Selection,
        now: Instant,
    }

    impl Doc {
        fn new(text: &str) -> Self {
            Self::with_pause(text, DEFAULT_PAUSE)
        }

        fn with_pause(text: &str, pause: Duration) -> Self {
            let rope = Rope::from_str(text);
            Self {
                history: History::with_pause(rope.len_chars(), pause),
                rope,
                selection: Selection::point(0),
                now: Instant::now(),
            }
        }

        fn edit(&mut self, edit: Edit) {
            self.edit_after(edit, STEP);
        }

        fn edit_after(&mut self, edit: Edit, wait: Duration) {
            self.now += wait;
            let changes = ChangeSet::from_edits(self.rope.len_chars(), [edit]).unwrap();
            let tx = Transaction::new(changes);
            let before = self.selection.clone();
            self.history
                .apply(&tx, &before, &mut self.rope, self.now)
                .unwrap();
            self.selection = before.map(tx.changes());
        }

        fn type_at(&mut self, at: usize, text: &str) {
            self.selection = Selection::point(at);
            self.edit(Edit::insert(at, text));
        }

        fn take(&mut self, tx: Option<Transaction>) -> Option<Transaction> {
            if let Some(selection) = tx.as_ref().and_then(Transaction::selection) {
                self.selection = selection.clone();
            }
            tx
        }

        fn undo(&mut self) -> Option<Transaction> {
            let tx = self.history.undo(&mut self.rope).unwrap();
            self.take(tx)
        }

        fn redo(&mut self) -> Option<Transaction> {
            let tx = self.history.redo(&mut self.rope).unwrap();
            self.take(tx)
        }

        fn jump(&mut self, revision: usize) -> Option<Transaction> {
            let tx = self
                .history
                .jump_to(Revision::new(revision), &mut self.rope)
                .unwrap();
            self.take(tx)
        }

        fn rev(&self) -> usize {
            self.history.current().index()
        }
    }

    #[test]
    fn new_history_has_nothing_to_undo_or_redo() {
        let mut doc = Doc::new("abc");
        assert!(doc.history.at_root());
        assert!(!doc.history.can_undo());
        assert!(!doc.history.can_redo());
        assert_eq!(doc.undo(), None);
        assert_eq!(doc.redo(), None);
        assert_eq!(doc.rope, "abc");
        assert_eq!(doc.history.current(), Revision::ROOT);
        assert_eq!(doc.history.revision_count(), 1);
    }

    #[test]
    fn undo_and_redo_restore_text_and_selection() {
        let mut doc = Doc::new("abc");
        doc.selection = Selection::single(1, 2);
        doc.edit(Edit::delete(1, 2));
        assert_eq!(doc.rope, "ac");
        assert_eq!(doc.selection, Selection::point(1));
        assert!(doc.history.can_undo());
        let tx = doc.undo().unwrap();
        assert_eq!(doc.rope, "abc");
        assert_eq!(tx.selection(), Some(&Selection::single(1, 2)));
        assert!(doc.history.at_root());
        assert!(doc.history.can_redo());
        let tx = doc.redo().unwrap();
        assert_eq!(doc.rope, "ac");
        assert_eq!(tx.selection(), Some(&Selection::point(1)));
        assert!(!doc.history.can_redo());
        assert_eq!(doc.redo(), None);
    }

    #[test]
    fn transaction_selection_is_the_selection_after() {
        let mut rope = Rope::from_str("ab");
        let mut history = History::new(2);
        let changes = ChangeSet::from_edits(2, [Edit::insert(2, "c")]).unwrap();
        let tx = Transaction::new(changes).with_selection(Selection::single(0, 3));
        history
            .apply(&tx, &Selection::point(2), &mut rope, Instant::now())
            .unwrap();
        history.undo(&mut rope).unwrap();
        let redo = history.redo(&mut rope).unwrap().unwrap();
        assert_eq!(redo.selection(), Some(&Selection::single(0, 3)));
    }

    #[test]
    fn edit_after_undo_starts_a_branch() {
        let mut doc = Doc::new("");
        doc.type_at(0, "a");
        doc.history.seal();
        doc.type_at(1, "b");
        assert_eq!((doc.rope.to_string(), doc.rev()), ("ab".into(), 2));
        doc.undo();
        doc.type_at(1, "c");
        assert_eq!((doc.rope.to_string(), doc.rev()), ("ac".into(), 3));
        doc.undo();
        assert_eq!(doc.rev(), 1);
        doc.redo();
        assert_eq!((doc.rope.to_string(), doc.rev()), ("ac".into(), 3));
        doc.jump(2);
        assert_eq!(doc.rope, "ab");
        doc.undo();
        doc.redo();
        assert_eq!((doc.rope.to_string(), doc.rev()), ("ab".into(), 2));
    }

    #[test]
    fn redo_follows_the_branch_last_undone_from() {
        let mut doc = Doc::new("");
        doc.type_at(0, "a");
        doc.undo();
        doc.type_at(0, "b");
        doc.jump(1);
        doc.undo();
        assert_eq!(doc.rope, "");
        doc.redo();
        assert_eq!((doc.rope.to_string(), doc.rev()), ("a".into(), 1));
    }

    #[test]
    fn typing_at_a_moving_cursor_is_one_revision() {
        let mut doc = Doc::new("");
        doc.type_at(0, "a");
        doc.edit(Edit::insert(1, "b"));
        doc.edit(Edit::insert(2, "c"));
        assert_eq!((doc.rope.to_string(), doc.rev()), ("abc".into(), 1));
        doc.undo();
        assert_eq!(doc.rope, "");
        assert_eq!(doc.history.revision_count(), 2);
    }

    #[test]
    fn a_pause_of_exactly_the_limit_starts_a_revision() {
        let pause = Duration::from_millis(500);
        let mut doc = Doc::with_pause("", pause);
        doc.type_at(0, "a");
        doc.edit_after(Edit::insert(1, "b"), Duration::from_nanos(499_999_999));
        assert_eq!(doc.rev(), 1);
        doc.edit_after(Edit::insert(2, "c"), pause);
        assert_eq!(doc.rev(), 2);
    }

    #[test]
    fn zero_pause_never_merges() {
        let mut doc = Doc::with_pause("", Duration::ZERO);
        doc.type_at(0, "a");
        doc.edit_after(Edit::insert(1, "b"), Duration::ZERO);
        assert_eq!(doc.rev(), 2);
    }

    #[test]
    fn a_cursor_move_starts_a_revision() {
        let mut doc = Doc::new("");
        doc.type_at(0, "ab");
        doc.type_at(1, "x");
        assert_eq!((doc.rope.to_string(), doc.rev()), ("axb".into(), 2));
    }

    #[test]
    fn seal_starts_a_revision() {
        let mut doc = Doc::new("");
        doc.type_at(0, "a");
        doc.history.seal();
        doc.edit(Edit::insert(1, "b"));
        assert_eq!(doc.rev(), 2);
    }

    #[test]
    fn an_edit_after_undo_never_merges_into_the_parent() {
        let mut doc = Doc::new("");
        doc.type_at(0, "a");
        doc.history.seal();
        doc.edit(Edit::insert(1, "b"));
        doc.undo();
        doc.edit(Edit::insert(1, "c"));
        assert_eq!((doc.rope.to_string(), doc.rev()), ("ac".into(), 3));
        doc.undo();
        assert_eq!(doc.rope, "a");
    }

    #[test]
    fn a_merged_group_undoes_to_the_text_before_it() {
        let mut doc = Doc::new("xy");
        doc.selection = Selection::point(1);
        doc.edit(Edit::insert(1, "ab"));
        doc.edit(Edit::delete(2, 3));
        doc.edit(Edit::insert(2, "c\n"));
        assert_eq!((doc.rope.to_string(), doc.rev()), ("xac\ny".into(), 1));
        let tx = doc.undo().unwrap();
        assert_eq!(doc.rope, "xy");
        assert_eq!(tx.selection(), Some(&Selection::point(1)));
        let tx = doc.redo().unwrap();
        assert_eq!(doc.rope, "xac\ny");
        assert_eq!(tx.selection(), Some(&Selection::point(4)));
    }

    impl Doc {
        fn join(&mut self, edit: Edit, saved: Option<Revision>) -> bool {
            self.now += DEFAULT_PAUSE * 10;
            let changes = ChangeSet::from_edits(self.rope.len_chars(), [edit]).unwrap();
            let tx = Transaction::new(changes);
            let before = self.selection.clone();
            let joined = self
                .history
                .apply_joined(&tx, &before, &mut self.rope, self.now, saved)
                .unwrap();
            self.selection = before.map(tx.changes());
            joined
        }
    }

    #[test]
    fn joined_edits_compose_whatever_the_pause_and_seal() {
        let mut doc = Doc::new("ab\ncd\n");
        doc.selection = Selection::single(0, 1);
        assert!(!doc.join(Edit::insert(0, "x"), None));
        doc.history.seal();
        doc.selection = Selection::point(5);
        assert!(doc.join(Edit::delete(4, 5), None));
        doc.history.seal();
        assert!(doc.join(Edit::insert(0, "y"), None));
        assert_eq!((doc.rope.to_string(), doc.rev()), ("yxab\nd\n".into(), 1));
        let tx = doc.undo().unwrap();
        assert_eq!(doc.rope, "ab\ncd\n");
        assert_eq!(tx.selection(), Some(&Selection::single(0, 1)));
        assert_eq!(doc.history.revision_count(), 2);
    }

    #[test]
    fn joined_edits_that_cancel_out_stay_a_revision() {
        let mut doc = Doc::new("ab");
        assert!(!doc.join(Edit::insert(0, "x"), None));
        assert!(doc.join(Edit::delete(0, 1), None));
        assert_eq!((doc.rope.to_string(), doc.rev()), ("ab".into(), 1));
        assert!(doc.history.can_undo());
    }

    #[test]
    fn no_join_into_the_root_a_parent_or_the_saved_revision() {
        let mut doc = Doc::new("ab");
        assert!(!doc.join(Edit::insert(0, "x"), None));
        assert!(!doc.join(Edit::insert(0, "y"), Some(Revision::new(1))));
        assert_eq!(doc.rev(), 2);
        doc.undo();
        assert!(!doc.join(Edit::insert(0, "z"), None));
        assert_eq!((doc.rope.to_string(), doc.rev()), ("zxab".into(), 3));
        doc.undo();
        doc.undo();
        assert!(doc.history.at_root());
        let identity = Transaction::new(ChangeSet::identity(2));
        let before = doc.selection.clone();
        let joined = doc
            .history
            .apply_joined(&identity, &before, &mut doc.rope, doc.now, None)
            .unwrap();
        assert!(!joined);
        assert_eq!(doc.history.revision_count(), 4);
    }

    #[test]
    fn identity_change_is_not_recorded() {
        let mut doc = Doc::new("ab");
        let tx = Transaction::new(ChangeSet::identity(2)).with_selection(Selection::point(2));
        doc.history
            .apply(&tx, &Selection::point(0), &mut doc.rope, doc.now)
            .unwrap();
        assert!(doc.history.at_root());
        assert_eq!(doc.history.revision_count(), 1);
        let out = doc
            .history
            .apply(&tx, &Selection::point(3), &mut doc.rope, doc.now);
        assert_eq!(
            out,
            Err(HistoryError::Change(ChangeError::SelectionOutOfBounds {
                pos: 3,
                len: 2
            }))
        );
    }

    #[test]
    fn selection_before_past_the_end_is_rejected() {
        let mut doc = Doc::new("ab");
        let tx = Transaction::new(ChangeSet::from_edits(2, [Edit::insert(0, "x")]).unwrap());
        let out = doc
            .history
            .apply(&tx, &Selection::single(0, 3), &mut doc.rope, doc.now);
        assert_eq!(
            out,
            Err(HistoryError::Change(ChangeError::SelectionOutOfBounds {
                pos: 3,
                len: 2
            }))
        );
        assert_eq!(doc.rope, "ab");
        assert!(doc.history.at_root());
    }

    #[test]
    fn a_rope_of_the_wrong_length_is_an_error_everywhere() {
        let mut doc = Doc::new("ab");
        doc.type_at(0, "x");
        doc.undo();
        doc.type_at(0, "y");
        let mismatch = |expected, actual| {
            Some(HistoryError::Change(ChangeError::LengthMismatch {
                expected,
                actual,
            }))
        };
        let mut wrong = Rope::from_str("abcd");
        let tx = Transaction::new(ChangeSet::from_edits(4, [Edit::insert(0, "z")]).unwrap());
        assert_eq!(
            doc.history
                .apply(&tx, &Selection::point(0), &mut wrong, doc.now)
                .err(),
            mismatch(3, 4)
        );
        assert_eq!(doc.history.undo(&mut wrong).err(), mismatch(3, 4));
        assert_eq!(
            doc.history.jump_to(Revision::new(1), &mut wrong).err(),
            mismatch(3, 4)
        );
        doc.undo();
        assert_eq!(doc.history.redo(&mut wrong).err(), mismatch(2, 4));
        assert_eq!(wrong, "abcd");
        assert_eq!(doc.rev(), 0);
        assert_eq!(doc.history.revision_count(), 3);
    }

    #[test]
    fn a_jump_down_a_branch_changes_only_the_branch() {
        let mut doc = Doc::new("");
        doc.type_at(0, "a");
        doc.history.seal();
        doc.type_at(1, "b");
        doc.history.seal();
        doc.type_at(2, "d");
        doc.undo();
        doc.undo();
        doc.type_at(1, "c");
        assert_eq!((doc.rope.to_string(), doc.rev()), ("ac".into(), 4));
        let tx = doc.jump(3).unwrap();
        assert_eq!((doc.rope.to_string(), doc.rev()), ("abd".into(), 3));
        let branch = ChangeSet::from_edits(2, [Edit::replace(1, 2, "bd")]).unwrap();
        assert_eq!(tx.changes(), &branch);
    }

    #[test]
    fn earlier_and_later_walk_creation_order_and_clamp() {
        let mut doc = Doc::new("");
        doc.type_at(0, "a");
        doc.history.seal();
        doc.type_at(1, "b");
        doc.undo();
        doc.type_at(1, "c");
        assert!(doc.history.earlier(1, &mut doc.rope).unwrap().is_some());
        assert_eq!((doc.rope.to_string(), doc.rev()), ("ab".into(), 2));
        doc.history.earlier(1, &mut doc.rope).unwrap();
        assert_eq!((doc.rope.to_string(), doc.rev()), ("a".into(), 1));
        doc.history.earlier(5, &mut doc.rope).unwrap();
        assert_eq!((doc.rope.to_string(), doc.rev()), (String::new(), 0));
        assert_eq!(doc.history.earlier(1, &mut doc.rope).unwrap(), None);
        doc.history.later(2, &mut doc.rope).unwrap();
        assert_eq!((doc.rope.to_string(), doc.rev()), ("ab".into(), 2));
        doc.history.later(9, &mut doc.rope).unwrap();
        assert_eq!((doc.rope.to_string(), doc.rev()), ("ac".into(), 3));
        assert_eq!(doc.history.later(usize::MAX, &mut doc.rope).unwrap(), None);
    }

    #[test]
    fn jump_errors_and_no_ops() {
        let mut doc = Doc::new("");
        doc.type_at(0, "a");
        assert_eq!(
            doc.history.jump_to(Revision::new(2), &mut doc.rope),
            Err(HistoryError::UnknownRevision {
                revision: Revision::new(2),
                len: 2
            })
        );
        assert_eq!(doc.jump(1), None);
        assert_eq!(doc.rope, "a");
    }

    #[test]
    fn jump_selection_up_and_across() {
        let mut doc = Doc::new("abc");
        doc.selection = Selection::single(0, 1);
        doc.edit(Edit::delete(0, 1));
        doc.history.seal();
        doc.selection = Selection::point(2);
        doc.edit(Edit::insert(2, "x"));
        let tx = doc.jump(0).unwrap();
        assert_eq!(doc.rope, "abc");
        assert_eq!(tx.selection(), Some(&Selection::single(0, 1)));
        doc.selection = Selection::point(3);
        doc.edit(Edit::insert(3, "y"));
        let tx = doc.jump(2).unwrap();
        assert_eq!(doc.rope, "bcx");
        assert_eq!(tx.selection(), Some(&Selection::point(3)));
        let tx = doc.jump(1).unwrap();
        assert_eq!(doc.rope, "bc");
        assert_eq!(tx.selection(), Some(&Selection::point(2)));
        doc.redo();
        assert_eq!(doc.rev(), 2);
    }

    #[test]
    fn revision_at_finds_the_newest_before() {
        let mut doc = Doc::new("");
        let start = doc.now;
        assert_eq!(doc.history.revision_at(start), Revision::ROOT);
        doc.type_at(0, "a");
        let first = doc.now;
        doc.edit(Edit::insert(1, "b"));
        let merged = doc.now;
        doc.history.seal();
        doc.edit(Edit::insert(2, "c"));
        let second = doc.now;
        assert_eq!(doc.history.revision_at(start), Revision::ROOT);
        assert_eq!(doc.history.revision_at(first), Revision::ROOT);
        assert_eq!(doc.history.revision_at(merged), Revision::new(1));
        assert_eq!(doc.history.revision_at(merged + STEP / 2), Revision::new(1));
        assert_eq!(doc.history.revision_at(second), Revision::new(2));
        assert_eq!(doc.history.revision_at(second + STEP), Revision::new(2));
    }

    #[test]
    fn errors_display_their_numbers() {
        let inner = ChangeError::LengthMismatch {
            expected: 3,
            actual: 4,
        };
        let change = HistoryError::Change(inner);
        assert_eq!(change.to_string(), inner.to_string());
        assert_eq!(
            change.source().map(ToString::to_string),
            Some(inner.to_string())
        );
        let unknown = HistoryError::UnknownRevision {
            revision: Revision::new(7),
            len: 5,
        };
        assert_eq!(
            unknown.to_string(),
            "revision 7 does not exist, the history has 5 revisions"
        );
        assert!(unknown.source().is_none());
    }
}
