use std::error::Error;
use std::fmt;

use crate::text::{Rope, RopeSlice};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeError {
    LengthMismatch { expected: usize, actual: usize },
    EditOutOfBounds { from: usize, to: usize, len: usize },
    EditsOverlap { at: usize },
    SelectionOutOfBounds { pos: usize, len: usize },
}

impl fmt::Display for ChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::LengthMismatch { expected, actual } => {
                write!(
                    f,
                    "the change expects a text of {expected} chars, the text has {actual}"
                )
            }
            Self::EditOutOfBounds { from, to, len } => {
                write!(
                    f,
                    "edit {from}..{to} does not fit in the text ({len} chars)"
                )
            }
            Self::EditsOverlap { at } => {
                write!(
                    f,
                    "edit at char {at} starts before the end of the previous edit"
                )
            }
            Self::SelectionOutOfBounds { pos, len } => {
                write!(
                    f,
                    "selection position {pos} is past the end of the text ({len} chars)"
                )
            }
        }
    }
}

impl Error for ChangeError {}

/// Which side of text inserted exactly at a position the position ends up on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Assoc {
    Before,
    After,
}

/// Replaces the chars `from..to` with `text`; `None` deletes them, and
/// `from == to` inserts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Edit {
    pub from: usize,
    pub to: usize,
    pub text: Option<String>,
}

impl Edit {
    #[must_use]
    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Self {
            from: at,
            to: at,
            text: Some(text.into()),
        }
    }

    #[must_use]
    pub const fn delete(from: usize, to: usize) -> Self {
        Self {
            from,
            to,
            text: None,
        }
    }

    #[must_use]
    pub fn replace(from: usize, to: usize, text: impl Into<String>) -> Self {
        Self {
            from,
            to,
            text: Some(text.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation<'a> {
    Retain(usize),
    Delete(usize),
    Insert(&'a str),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Op {
    Retain(usize),
    Delete(usize),
    Insert { text: String, chars: usize },
}

/// Retain / delete / insert operations covering a whole text of
/// `len_before` chars.
///
/// Canonical: no zero-length ops, no two neighbouring ops of one kind, and
/// an insert always comes before a delete at the same position.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChangeSet {
    ops: Vec<Op>,
    len_before: usize,
    len_after: usize,
}

impl ChangeSet {
    #[must_use]
    pub fn identity(len: usize) -> Self {
        let mut builder = Builder::default();
        builder.retain(len);
        builder.finish()
    }

    /// Edits must be sorted by `from` and must not overlap; inserts at one
    /// position are applied in the given order.
    ///
    /// # Errors
    ///
    /// `EditOutOfBounds` for `from > to` or `to > len`, `EditsOverlap` for
    /// an edit starting before the end of the previous one.
    pub fn from_edits(
        len: usize,
        edits: impl IntoIterator<Item = Edit>,
    ) -> Result<Self, ChangeError> {
        let mut builder = Builder::default();
        let mut pos = 0;
        for edit in edits {
            if edit.from > edit.to || edit.to > len {
                return Err(ChangeError::EditOutOfBounds {
                    from: edit.from,
                    to: edit.to,
                    len,
                });
            }
            if edit.from < pos {
                return Err(ChangeError::EditsOverlap { at: edit.from });
            }
            builder.retain(edit.from - pos);
            builder.delete(edit.to - edit.from);
            if let Some(text) = &edit.text {
                builder.insert(text, text.chars().count());
            }
            pos = edit.to;
        }
        builder.retain(len - pos);
        Ok(builder.finish())
    }

    #[must_use]
    pub const fn len_before(&self) -> usize {
        self.len_before
    }

    #[must_use]
    pub const fn len_after(&self) -> usize {
        self.len_after
    }

    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.ops.iter().all(|op| matches!(op, Op::Retain(_)))
    }

    pub fn ops(&self) -> impl Iterator<Item = Operation<'_>> {
        self.ops.iter().map(|op| match op {
            Op::Retain(n) => Operation::Retain(*n),
            Op::Delete(n) => Operation::Delete(*n),
            Op::Insert { text, .. } => Operation::Insert(text),
        })
    }

    /// # Errors
    ///
    /// `LengthMismatch` if the rope is not `len_before` chars long; the rope
    /// is left unchanged.
    pub fn apply(&self, rope: &mut Rope) -> Result<(), ChangeError> {
        check_len(self.len_before, rope.len_chars())?;
        let mut pos = 0;
        for op in &self.ops {
            match op {
                Op::Retain(n) => pos += n,
                Op::Delete(n) => rope.remove(pos..pos + n),
                Op::Insert { text, chars } => {
                    rope.insert(pos, text);
                    pos += chars;
                }
            }
        }
        Ok(())
    }

    /// The change set that applies `self`, then `next`.
    ///
    /// # Errors
    ///
    /// `LengthMismatch` unless `next` starts from the text `self` produces.
    pub fn compose(&self, next: &Self) -> Result<Self, ChangeError> {
        check_len(next.len_before, self.len_after)?;
        let mut builder = Builder::default();
        let mut first = self.ops.iter().map(Part::from);
        let mut second = next.ops.iter().map(Part::from);
        let mut a = first.next();
        let mut b = second.next();
        loop {
            match (a, b) {
                (Some(Part::Delete(n)), _) => {
                    builder.delete(n);
                    a = first.next();
                }
                (_, Some(Part::Insert(text, chars))) => {
                    builder.insert(text, chars);
                    b = second.next();
                }
                (Some(left), Some(right)) => {
                    let n = left.len().min(right.len());
                    match (left, right) {
                        (Part::Retain(_), Part::Retain(_)) => builder.retain(n),
                        (Part::Retain(_), Part::Delete(_)) => builder.delete(n),
                        (Part::Insert(text, _), Part::Retain(_)) => {
                            builder.insert(&text[..char_to_byte(text, n)], n);
                        }
                        _ => {}
                    }
                    a = left.skip(n).or_else(|| first.next());
                    b = right.skip(n).or_else(|| second.next());
                }
                _ => break,
            }
        }
        Ok(builder.finish())
    }

    /// The change set that undoes `self` on the text it produced.
    ///
    /// # Errors
    ///
    /// `LengthMismatch` if `original` is not `len_before` chars long.
    pub fn invert(&self, original: RopeSlice<'_>) -> Result<Self, ChangeError> {
        check_len(self.len_before, original.len_chars())?;
        let mut builder = Builder::default();
        let mut pos = 0;
        for op in &self.ops {
            match op {
                Op::Retain(n) => {
                    builder.retain(*n);
                    pos += n;
                }
                Op::Delete(n) => {
                    let text = original.slice(pos..pos + n).to_string();
                    builder.insert(&text, *n);
                    pos += n;
                }
                Op::Insert { chars, .. } => builder.delete(*chars),
            }
        }
        Ok(builder.finish())
    }

    /// A delete together with the inserts next to it is one replaced span,
    /// endpoints included; a position in it goes to the start (`Before`) or
    /// the end (`After`) of the inserted text. Positions past `len_before`
    /// map to `len_after`.
    #[must_use]
    pub fn map_pos(&self, pos: usize, assoc: Assoc) -> usize {
        Walk::new(self).map(pos, assoc)
    }

    /// Same as `map_pos` for each entry, in one walk over the ops.
    pub fn map_positions(&self, positions: &mut [(usize, Assoc)]) {
        if positions.is_sorted_by_key(|&(pos, _)| pos) {
            let mut walk = Walk::new(self);
            for (pos, assoc) in positions {
                *pos = walk.map(*pos, *assoc);
            }
            return;
        }
        let mut order: Vec<usize> = (0..positions.len()).collect();
        order.sort_by_key(|&idx| positions[idx].0);
        let mut walk = Walk::new(self);
        for idx in order {
            let (pos, assoc) = positions[idx];
            positions[idx].0 = walk.map(pos, assoc);
        }
    }
}

/// The change, on the text `changes` makes of `text`, that keeps every
/// line break the edits leave: where an edit puts a `\n` right after a
/// lone `\r`, or a `\r` right before a `\n`, so that the two would read as
/// one `\r\n`, that `\r` becomes `ending`. With an `ending` starting with
/// `\n`, the lone `\r`s right before it become `ending` too, so none of
/// them joins the new `\n`. Identity when no edit joins a `\r` with a `\n`;
/// pairs inside one inserted text, and a `\r` or `\n` that was half of a
/// `\r\n` before, are left alone.
///
/// # Errors
///
/// `LengthMismatch` if `text` is not `len_before` chars long.
pub fn keep_breaks(
    text: &Rope,
    changes: &ChangeSet,
    ending: &str,
) -> Result<ChangeSet, ChangeError> {
    check_len(changes.len_before, text.len_chars())?;
    let mut after = text.clone();
    changes.apply(&mut after)?;
    let old = |pos: usize| (pos < text.len_chars()).then(|| text.char(pos));
    let new = |pos: usize| (pos < after.len_chars()).then(|| after.char(pos));
    let mut joins = Vec::new();
    let (mut old_pos, mut new_pos) = (0, 0);
    let mut ops = changes.ops.iter().peekable();
    while let Some(op) = ops.next() {
        if let Op::Retain(n) = op {
            old_pos += n;
            new_pos += n;
            continue;
        }
        let (mut deleted, mut inserted) = (0, 0);
        let mut current = Some(op);
        while let Some(op) = current {
            match op {
                Op::Delete(n) => deleted += n,
                Op::Insert { chars, .. } => inserted += chars,
                Op::Retain(_) => {}
            }
            current = ops.next_if(|op| !matches!(op, Op::Retain(_)));
        }
        let (old_end, new_end) = (old_pos + deleted, new_pos + inserted);
        let prev_lone = new_pos > 0 && new(new_pos - 1) == Some('\r') && old(old_pos) != Some('\n');
        let next_alone =
            new(new_end) == Some('\n') && (old_end == 0 || old(old_end - 1) != Some('\r'));
        if inserted == 0 {
            if prev_lone && next_alone {
                joins.push(new_pos - 1);
            }
        } else {
            if prev_lone && new(new_pos) == Some('\n') {
                joins.push(new_pos - 1);
            }
            if next_alone && new(new_end - 1) == Some('\r') {
                joins.push(new_end - 1);
            }
        }
        old_pos = old_end;
        new_pos = new_end;
    }
    let mut edits = Vec::with_capacity(joins.len());
    for join in joins {
        let mut from = join;
        if ending.starts_with('\n') {
            while from > 0 && new(from - 1) == Some('\r') {
                from -= 1;
            }
        }
        edits.push(Edit::replace(
            from,
            join + 1,
            ending.repeat(join + 1 - from),
        ));
    }
    ChangeSet::from_edits(after.len_chars(), edits)
}

/// `pos` mapped through `fix`, a change from `keep_breaks`, so that each
/// replaced `\r` keeps its place: a position right after one lands right
/// after its line ending. Positions past `len_before` map to `len_after`.
#[must_use]
pub fn map_kept(fix: &ChangeSet, pos: usize) -> usize {
    let (mut old, mut new, mut inserted) = (0, 0, 0);
    for op in &fix.ops {
        match op {
            Op::Retain(n) => {
                if pos < old + n {
                    return new + (pos - old);
                }
                old += n;
                new += n;
            }
            Op::Insert { chars, .. } => inserted = *chars,
            Op::Delete(n) => {
                if pos <= old + n {
                    return new + (pos - old) * inserted / n;
                }
                old += n;
                new += inserted;
                inserted = 0;
            }
        }
    }
    fix.len_after
}

fn check_len(expected: usize, actual: usize) -> Result<(), ChangeError> {
    if expected == actual {
        Ok(())
    } else {
        Err(ChangeError::LengthMismatch { expected, actual })
    }
}

fn char_to_byte(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(byte, _)| byte)
}

#[derive(Debug, Default)]
struct Builder {
    ops: Vec<Op>,
    len_before: usize,
    len_after: usize,
}

impl Builder {
    fn retain(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        self.len_before += n;
        self.len_after += n;
        if let Some(Op::Retain(last)) = self.ops.last_mut() {
            *last += n;
        } else {
            self.ops.push(Op::Retain(n));
        }
    }

    fn delete(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        self.len_before += n;
        if let Some(Op::Delete(last)) = self.ops.last_mut() {
            *last += n;
        } else {
            self.ops.push(Op::Delete(n));
        }
    }

    fn insert(&mut self, text: &str, chars: usize) {
        if chars == 0 {
            return;
        }
        self.len_after += chars;
        let at = match self.ops.last() {
            Some(Op::Delete(_)) => self.ops.len() - 1,
            _ => self.ops.len(),
        };
        if let Some(Op::Insert {
            text: prev,
            chars: count,
        }) = at.checked_sub(1).and_then(|idx| self.ops.get_mut(idx))
        {
            prev.push_str(text);
            *count += chars;
        } else {
            self.ops.insert(
                at,
                Op::Insert {
                    text: text.to_owned(),
                    chars,
                },
            );
        }
    }

    fn finish(self) -> ChangeSet {
        ChangeSet {
            ops: self.ops,
            len_before: self.len_before,
            len_after: self.len_after,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Part<'a> {
    Retain(usize),
    Delete(usize),
    Insert(&'a str, usize),
}

impl<'a> Part<'a> {
    fn from(op: &'a Op) -> Self {
        match op {
            Op::Retain(n) => Self::Retain(*n),
            Op::Delete(n) => Self::Delete(*n),
            Op::Insert { text, chars } => Self::Insert(text, *chars),
        }
    }

    const fn len(self) -> usize {
        match self {
            Self::Retain(n) | Self::Delete(n) | Self::Insert(_, n) => n,
        }
    }

    fn skip(self, n: usize) -> Option<Self> {
        if n >= self.len() {
            return None;
        }
        Some(match self {
            Self::Retain(len) => Self::Retain(len - n),
            Self::Delete(len) => Self::Delete(len - n),
            Self::Insert(text, len) => Self::Insert(&text[char_to_byte(text, n)..], len - n),
        })
    }
}

#[derive(Debug, Clone, Copy)]
enum Segment {
    Retain(usize),
    Replace { deleted: usize, inserted: usize },
}

/// Maps positions in non-decreasing order through one pass over the ops.
#[derive(Debug)]
struct Walk<'a> {
    ops: &'a [Op],
    next: usize,
    segment: Option<Segment>,
    old: usize,
    new: usize,
    len_after: usize,
}

impl<'a> Walk<'a> {
    fn new(changes: &'a ChangeSet) -> Self {
        let mut walk = Self {
            ops: &changes.ops,
            next: 0,
            segment: None,
            old: 0,
            new: 0,
            len_after: changes.len_after,
        };
        walk.segment = walk.read_segment();
        walk
    }

    fn read_segment(&mut self) -> Option<Segment> {
        if let Some(Op::Retain(n)) = self.ops.get(self.next) {
            self.next += 1;
            return Some(Segment::Retain(*n));
        }
        let (mut deleted, mut inserted) = (0, 0);
        while let Some(op) = self.ops.get(self.next) {
            match op {
                Op::Retain(_) => break,
                Op::Delete(n) => deleted += n,
                Op::Insert { chars, .. } => inserted += chars,
            }
            self.next += 1;
        }
        (deleted + inserted > 0).then_some(Segment::Replace { deleted, inserted })
    }

    fn map(&mut self, pos: usize, assoc: Assoc) -> usize {
        while let Some(segment) = self.segment {
            match segment {
                Segment::Retain(n) => {
                    if pos < self.old + n {
                        return self.new + (pos - self.old);
                    }
                    self.old += n;
                    self.new += n;
                }
                Segment::Replace { deleted, inserted } => {
                    if pos <= self.old + deleted {
                        return match assoc {
                            Assoc::Before => self.new,
                            Assoc::After => self.new + inserted,
                        };
                    }
                    self.old += deleted;
                    self.new += inserted;
                }
            }
            self.segment = self.read_segment();
        }
        self.len_after
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops(changes: &ChangeSet) -> Vec<Operation<'_>> {
        changes.ops().collect()
    }

    fn applied(text: &str, changes: &ChangeSet) -> String {
        let mut rope = Rope::from_str(text);
        changes.apply(&mut rope).unwrap();
        rope.to_string()
    }

    #[test]
    fn bad_edits_are_errors() {
        assert_eq!(
            ChangeSet::from_edits(3, [Edit::delete(2, 4)]),
            Err(ChangeError::EditOutOfBounds {
                from: 2,
                to: 4,
                len: 3
            })
        );
        assert_eq!(
            ChangeSet::from_edits(3, [Edit::delete(2, 1)]),
            Err(ChangeError::EditOutOfBounds {
                from: 2,
                to: 1,
                len: 3
            })
        );
        assert_eq!(
            ChangeSet::from_edits(5, [Edit::delete(1, 3), Edit::delete(2, 4)]),
            Err(ChangeError::EditsOverlap { at: 2 })
        );
        assert_eq!(
            ChangeSet::from_edits(5, [Edit::insert(3, "x"), Edit::insert(1, "y")]),
            Err(ChangeError::EditsOverlap { at: 1 })
        );
        assert!(ChangeSet::from_edits(3, [Edit::insert(3, "x")]).is_ok());
    }

    #[test]
    fn inserts_at_one_point_keep_their_order() {
        let changes =
            ChangeSet::from_edits(2, [Edit::insert(1, "a"), Edit::insert(1, "b")]).unwrap();
        assert_eq!(applied("xy", &changes), "xaby");
        assert_eq!(
            ops(&changes),
            [
                Operation::Retain(1),
                Operation::Insert("ab"),
                Operation::Retain(1)
            ]
        );
    }

    #[test]
    fn ops_are_canonical() {
        let changes = ChangeSet::from_edits(
            6,
            [
                Edit::delete(0, 1),
                Edit::replace(1, 2, "x"),
                Edit::insert(2, ""),
                Edit::delete(2, 3),
                Edit::insert(3, "y"),
                Edit::delete(4, 4),
            ],
        )
        .unwrap();
        assert_eq!(
            ops(&changes),
            [
                Operation::Insert("xy"),
                Operation::Delete(3),
                Operation::Retain(3)
            ]
        );
        assert_eq!(changes.len_before(), 6);
        assert_eq!(changes.len_after(), 5);
        assert_eq!(applied("abcdef", &changes), "xydef");
    }

    #[test]
    fn identity_is_identity() {
        let identity = ChangeSet::identity(4);
        assert!(identity.is_identity());
        assert_eq!(ops(&identity), [Operation::Retain(4)]);
        assert!(ChangeSet::identity(0).is_identity());
        assert_eq!(ChangeSet::from_edits(4, []).unwrap(), identity);
        assert!(
            !ChangeSet::from_edits(4, [Edit::insert(4, "x")])
                .unwrap()
                .is_identity()
        );
        assert!(
            !ChangeSet::from_edits(4, [Edit::delete(0, 1)])
                .unwrap()
                .is_identity()
        );
    }

    #[test]
    fn apply_on_the_wrong_length_leaves_the_rope() {
        let changes = ChangeSet::from_edits(3, [Edit::delete(0, 1)]).unwrap();
        let mut rope = Rope::from_str("abcd");
        assert_eq!(
            changes.apply(&mut rope),
            Err(ChangeError::LengthMismatch {
                expected: 3,
                actual: 4
            })
        );
        assert_eq!(rope, "abcd");
    }

    #[test]
    fn compose_checks_lengths() {
        let a = ChangeSet::from_edits(3, [Edit::insert(0, "x")]).unwrap();
        assert_eq!(
            a.compose(&ChangeSet::identity(3)),
            Err(ChangeError::LengthMismatch {
                expected: 3,
                actual: 4
            })
        );
    }

    #[test]
    fn insert_then_delete_composes_to_identity() {
        let a = ChangeSet::from_edits(4, [Edit::insert(2, "𝄞é")]).unwrap();
        let b = ChangeSet::from_edits(6, [Edit::delete(2, 4)]).unwrap();
        assert_eq!(a.compose(&b).unwrap(), ChangeSet::identity(4));
    }

    #[test]
    fn identity_is_neutral_in_compose() {
        let a =
            ChangeSet::from_edits(5, [Edit::replace(1, 3, "𝄞x"), Edit::insert(5, "z")]).unwrap();
        let before = ChangeSet::identity(5);
        let after = ChangeSet::identity(a.len_after());
        assert_eq!(before.compose(&a).unwrap(), a);
        assert_eq!(a.compose(&after).unwrap(), a);
    }

    #[test]
    fn compose_splits_inserts_inside_chars() {
        let a = ChangeSet::from_edits(2, [Edit::insert(1, "𝄞中é")]).unwrap();
        let b = ChangeSet::from_edits(5, [Edit::replace(2, 3, "q")]).unwrap();
        let composed = a.compose(&b).unwrap();
        assert_eq!(applied("ab", &composed), "a𝄞qéb");
        assert_eq!(applied(&applied("ab", &a), &b), "a𝄞qéb");
    }

    #[test]
    fn invert_restores_multi_byte_text() {
        let original = "a𝄞e\u{301}\r\nz";
        let rope = Rope::from_str(original);
        let edits = [
            vec![Edit::insert(1, "中\r\n")],
            vec![Edit::delete(1, 4)],
            vec![Edit::replace(3, 5, "e\u{301}𝄞"), Edit::delete(5, 6)],
        ];
        for edit in edits {
            let changes = ChangeSet::from_edits(rope.len_chars(), edit).unwrap();
            let inverse = changes.invert(rope.slice(..)).unwrap();
            assert_eq!(applied(&applied(original, &changes), &inverse), original);
        }
    }

    #[test]
    fn invert_checks_the_original_length() {
        let changes = ChangeSet::from_edits(2, [Edit::delete(0, 1)]).unwrap();
        assert_eq!(
            changes.invert(Rope::from_str("abc").slice(..)),
            Err(ChangeError::LengthMismatch {
                expected: 2,
                actual: 3
            })
        );
    }

    #[test]
    fn map_pure_insert() {
        let changes = ChangeSet::from_edits(4, [Edit::insert(2, "xyz")]).unwrap();
        let mapped = |pos, assoc| changes.map_pos(pos, assoc);
        assert_eq!(mapped(1, Assoc::Before), 1);
        assert_eq!(mapped(1, Assoc::After), 1);
        assert_eq!(mapped(2, Assoc::Before), 2);
        assert_eq!(mapped(2, Assoc::After), 5);
        assert_eq!(mapped(3, Assoc::Before), 6);
        assert_eq!(mapped(4, Assoc::After), 7);
    }

    #[test]
    fn map_replaced_span() {
        let changes = ChangeSet::from_edits(8, [Edit::replace(2, 5, "xy")]).unwrap();
        for pos in [2, 3, 5] {
            assert_eq!(changes.map_pos(pos, Assoc::Before), 2, "{pos}");
            assert_eq!(changes.map_pos(pos, Assoc::After), 4, "{pos}");
        }
        assert_eq!(changes.map_pos(1, Assoc::After), 1);
        assert_eq!(changes.map_pos(6, Assoc::Before), 5);
    }

    #[test]
    fn map_pure_delete() {
        let changes = ChangeSet::from_edits(6, [Edit::delete(1, 3)]).unwrap();
        for pos in 1..=3 {
            assert_eq!(changes.map_pos(pos, Assoc::Before), 1);
            assert_eq!(changes.map_pos(pos, Assoc::After), 1);
        }
        assert_eq!(changes.map_pos(0, Assoc::After), 0);
        assert_eq!(changes.map_pos(4, Assoc::Before), 2);
    }

    #[test]
    fn map_at_and_past_the_end() {
        let changes = ChangeSet::from_edits(4, [Edit::delete(0, 1)]).unwrap();
        assert_eq!(changes.map_pos(4, Assoc::Before), 3);
        assert_eq!(changes.map_pos(9, Assoc::After), 3);
        let appended = ChangeSet::from_edits(2, [Edit::insert(2, "ab")]).unwrap();
        assert_eq!(appended.map_pos(2, Assoc::Before), 2);
        assert_eq!(appended.map_pos(2, Assoc::After), 4);
        assert_eq!(appended.map_pos(7, Assoc::Before), 4);
        assert_eq!(ChangeSet::identity(0).map_pos(3, Assoc::Before), 0);
    }

    #[test]
    fn map_through_compose_differs_inside_a_replaced_span() {
        let a = ChangeSet::from_edits(4, [Edit::insert(2, "ab")]).unwrap();
        let b = ChangeSet::from_edits(6, [Edit::delete(1, 3)]).unwrap();
        let sequential = b.map_pos(a.map_pos(1, Assoc::After), Assoc::After);
        let composed = a.compose(&b).unwrap().map_pos(1, Assoc::After);
        assert_eq!((sequential, composed), (1, 2));
    }

    #[test]
    fn map_positions_matches_map_pos() {
        let changes = ChangeSet::from_edits(
            10,
            [
                Edit::insert(0, "a"),
                Edit::replace(2, 4, "xyz"),
                Edit::delete(6, 7),
                Edit::insert(10, "q"),
            ],
        )
        .unwrap();
        let mut positions = Vec::new();
        for pos in (0..=12).rev() {
            positions.push((pos, Assoc::After));
            positions.push((pos, Assoc::Before));
        }
        let expected: Vec<_> = positions
            .iter()
            .map(|&(pos, assoc)| (changes.map_pos(pos, assoc), assoc))
            .collect();
        changes.map_positions(&mut positions);
        assert_eq!(positions, expected);
    }

    #[test]
    fn errors_name_their_numbers() {
        let cases = [
            (
                ChangeError::LengthMismatch {
                    expected: 3,
                    actual: 7,
                },
                ["3", "7"].as_slice(),
            ),
            (
                ChangeError::EditOutOfBounds {
                    from: 4,
                    to: 9,
                    len: 6,
                },
                &["4..9", "6"],
            ),
            (ChangeError::EditsOverlap { at: 5 }, &["5"]),
            (
                ChangeError::SelectionOutOfBounds { pos: 8, len: 2 },
                &["8", "2"],
            ),
        ];
        for (error, numbers) in cases {
            let text = error.to_string();
            for number in numbers {
                assert!(text.contains(number), "{text}");
            }
        }
    }

    fn kept(text: &str, edits: Vec<Edit>, ending: &str) -> (String, ChangeSet) {
        let rope = Rope::from_str(text);
        let changes = ChangeSet::from_edits(rope.len_chars(), edits).unwrap();
        let fix = keep_breaks(&rope, &changes, ending).unwrap();
        assert_eq!(fix.len_before(), changes.len_after());
        let whole = changes.compose(&fix).unwrap();
        (applied(text, &whole), fix)
    }

    fn lines(text: &str) -> usize {
        Rope::from_str(text).len_lines()
    }

    #[test]
    fn a_new_line_feed_after_a_lone_cr_keeps_both_breaks() {
        for (ending, expected) in [("\n", "a\n\nb"), ("\r\n", "a\r\n\nb")] {
            let (text, _) = kept("a\rb", vec![Edit::insert(2, "\n")], ending);
            assert_eq!(text, expected);
            assert_eq!(lines(&text), lines("a\rb") + 1);
        }
    }

    #[test]
    fn new_text_ending_in_cr_before_a_line_feed_keeps_both_breaks() {
        for (ending, expected) in [("\n", "ax\n\nb"), ("\r\n", "ax\r\n\nb")] {
            let (text, _) = kept("a\nb", vec![Edit::insert(1, "x\r")], ending);
            assert_eq!(text, expected);
            assert_eq!(lines(&text), 3);
        }
    }

    #[test]
    fn deleting_between_a_lone_cr_and_a_line_feed_keeps_both_breaks() {
        let (text, _) = kept("a\rx\nb", vec![Edit::delete(2, 3)], "\n");
        assert_eq!(text, "a\n\nb");
        assert_eq!(lines(&text), lines("a\rx\nb"));
    }

    #[test]
    fn an_edit_joining_on_both_sides_keeps_all_breaks() {
        let (text, _) = kept("a\rX\nb", vec![Edit::replace(2, 3, "\nY\r")], "\n");
        assert_eq!(text, "a\n\nY\n\nb");
        assert_eq!(lines(&text), 5);
    }

    #[test]
    fn each_edit_of_a_set_is_kept_on_its_own() {
        let (text, _) = kept(
            "\ra\rb",
            vec![
                Edit::insert(1, "\n"),
                Edit::insert(3, "x"),
                Edit::insert(3, "\n"),
            ],
            "\n",
        );
        assert_eq!(text, "\n\na\rx\nb");
        let (text, _) = kept(
            "\ra\rb",
            vec![Edit::insert(1, "\n"), Edit::insert(3, "\n")],
            "\n",
        );
        assert_eq!(text, "\n\na\n\nb");
        assert_eq!(lines(&text), 5);
    }

    #[test]
    fn lone_crs_before_the_join_take_a_line_feed_ending_too() {
        let (text, _) = kept("\r\rx\n", vec![Edit::delete(2, 3)], "\n");
        assert_eq!(text, "\n\n\n");
        let (text, _) = kept("\r\rx\n", vec![Edit::delete(2, 3)], "\r\n");
        assert_eq!(text, "\r\r\n\n");
        assert_eq!(lines(&text), lines("\r\rx\n"));
    }

    #[test]
    fn edits_that_join_nothing_need_no_fix() {
        let cases = [
            ("a\r\nb", Edit::insert(3, "\n")),
            ("a\rb", Edit::insert(3, "\n")),
            ("a\rb", Edit::insert(1, "x\r")),
            ("ab", Edit::insert(1, "x\r\ny")),
            ("a\nb", Edit::insert(1, "\r\n")),
            ("a\r\nb", Edit::replace(2, 3, "\nfoo")),
            ("a\r\nb", Edit::replace(1, 2, "x\r")),
            ("a\rx\r\nb", Edit::delete(2, 4)),
            ("a\r\nx\nb", Edit::delete(2, 4)),
            ("a\rb", Edit::delete(0, 1)),
        ];
        for (text, edit) in cases {
            for ending in ["\n", "\r\n"] {
                let (_, fix) = kept(text, vec![edit.clone()], ending);
                assert!(fix.is_identity(), "{text:?} {edit:?} {ending:?}");
            }
        }
    }

    #[test]
    fn kept_positions_stay_next_to_their_chars() {
        let cases = [
            (
                "a\rb",
                Edit::insert(2, "\n"),
                "\n",
                vec![(0, 0), (1, 1), (2, 2), (3, 3), (4, 4)],
            ),
            (
                "a\rb",
                Edit::insert(2, "\n"),
                "\r\n",
                vec![(1, 1), (2, 3), (3, 4), (4, 5)],
            ),
            (
                "\r\rx\n",
                Edit::delete(2, 3),
                "\r\n",
                vec![(1, 1), (2, 3), (3, 4)],
            ),
            (
                "\r\rx\n",
                Edit::delete(2, 3),
                "\n",
                vec![(0, 0), (1, 1), (2, 2), (3, 3)],
            ),
        ];
        for (text, edit, ending, positions) in cases {
            let rope = Rope::from_str(text);
            let changes = ChangeSet::from_edits(rope.len_chars(), [edit]).unwrap();
            let fix = keep_breaks(&rope, &changes, ending).unwrap();
            for (pos, expected) in positions {
                assert_eq!(map_kept(&fix, pos), expected, "{text:?} {ending:?} {pos}");
            }
            assert_eq!(map_kept(&fix, fix.len_before() + 3), fix.len_after());
        }
        let fix = ChangeSet::from_edits(4, [Edit::replace(1, 3, "\r\n\r\n")]).unwrap();
        assert_eq!(map_kept(&fix, 2), 3);
    }

    #[test]
    fn an_insert_after_a_final_cr_keeps_it() {
        let (text, fix) = kept("a\r", vec![Edit::insert(2, "b")], "\n");
        assert_eq!(text, "a\rb");
        assert_eq!(fix, ChangeSet::identity(3));
    }

    #[test]
    fn keeping_breaks_checks_the_text_length() {
        let changes = ChangeSet::identity(4);
        assert_eq!(
            keep_breaks(&Rope::from_str("ab"), &changes, "\n"),
            Err(ChangeError::LengthMismatch {
                expected: 4,
                actual: 2
            })
        );
    }
}
