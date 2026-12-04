use crate::change::{ChangeError, ChangeSet, Edit};
use crate::selection::{Range, Selection};
use crate::text::Rope;

/// A change set and the selection after it; `None` leaves mapping the old
/// selection to the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    changes: ChangeSet,
    selection: Option<Selection>,
}

impl Transaction {
    #[must_use]
    pub const fn new(changes: ChangeSet) -> Self {
        Self {
            changes,
            selection: None,
        }
    }

    /// One edit per range, built in range order, in one change set.
    ///
    /// # Errors
    ///
    /// The `ChangeSet::from_edits` errors for the edits `f` returns.
    pub fn change_by_selection(
        len: usize,
        selection: &Selection,
        f: impl FnMut(&Range) -> Edit,
    ) -> Result<Self, ChangeError> {
        ChangeSet::from_edits(len, selection.iter().map(f)).map(Self::new)
    }

    #[must_use]
    pub fn with_selection(mut self, selection: Selection) -> Self {
        self.selection = Some(selection);
        self
    }

    #[must_use]
    pub const fn changes(&self) -> &ChangeSet {
        &self.changes
    }

    #[must_use]
    pub const fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    /// # Errors
    ///
    /// `SelectionOutOfBounds` if the selection does not fit the text after
    /// the change, `LengthMismatch` as in `ChangeSet::apply`. The rope is
    /// left unchanged on error.
    pub fn apply(&self, rope: &mut Rope) -> Result<(), ChangeError> {
        let len = self.changes.len_after();
        if let Some(pos) = self
            .selection
            .iter()
            .flatten()
            .map(Range::to)
            .find(|&to| to > len)
        {
            return Err(ChangeError::SelectionOutOfBounds { pos, len });
        }
        self.changes.apply(rope)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_cursors_type_one_char() {
        let mut rope = Rope::from_str("ab\ncd");
        let selection = Selection::new(vec![Range::point(1), Range::point(4)], 0).unwrap();
        let transaction = Transaction::change_by_selection(rope.len_chars(), &selection, |range| {
            Edit::insert(range.head, "x")
        })
        .unwrap();
        let after = selection.map(transaction.changes());
        let transaction = transaction.with_selection(after.clone());
        transaction.apply(&mut rope).unwrap();
        assert_eq!(rope, "axb\ncxd");
        assert_eq!(after.ranges(), [Range::point(2), Range::point(6)]);
        assert_eq!(transaction.selection(), Some(&after));
    }

    #[test]
    fn delete_each_range() {
        let mut rope = Rope::from_str("abcdef");
        let selection = Selection::new(vec![Range::new(1, 2), Range::new(5, 3)], 1).unwrap();
        let transaction = Transaction::change_by_selection(6, &selection, |range| {
            Edit::delete(range.from(), range.to())
        })
        .unwrap();
        assert_eq!(transaction.selection(), None);
        transaction.apply(&mut rope).unwrap();
        assert_eq!(rope, "acf");
        let after = selection.map(transaction.changes());
        assert_eq!(after.ranges(), [Range::point(1), Range::point(2)]);
        assert_eq!(after.primary_index(), 1);
    }

    #[test]
    fn overlapping_edits_are_an_error() {
        let selection = Selection::new(vec![Range::new(0, 2), Range::new(3, 4)], 0).unwrap();
        let result = Transaction::change_by_selection(6, &selection, |range| {
            Edit::delete(range.from(), range.to() + 2)
        });
        assert_eq!(result, Err(ChangeError::EditsOverlap { at: 3 }));
    }

    #[test]
    fn selection_out_of_bounds_leaves_the_rope() {
        let mut rope = Rope::from_str("abc");
        let changes = ChangeSet::from_edits(3, [Edit::delete(0, 1)]).unwrap();
        let transaction = Transaction::new(changes).with_selection(Selection::single(1, 3));
        assert_eq!(
            transaction.apply(&mut rope),
            Err(ChangeError::SelectionOutOfBounds { pos: 3, len: 2 })
        );
        assert_eq!(rope, "abc");
        let fits = Transaction::new(ChangeSet::from_edits(3, [Edit::delete(0, 1)]).unwrap())
            .with_selection(Selection::point(2));
        fits.apply(&mut rope).unwrap();
        assert_eq!(rope, "bc");
    }
}
