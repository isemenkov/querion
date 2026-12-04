//! Places the cursor jumped from, per view, and named marks. Spots follow
//! the text of their document while it is open and keep its path once it
//! closes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use querion_core::grapheme::{snap_to_grapheme_next, snap_to_grapheme_prev};
use querion_core::{ChangeSet, Direction, Range, RopeSlice, Selection};

use crate::command::{Command, Context, Scope};
use crate::commands;
use crate::cursor;
use crate::document::DocumentId;
use crate::error::EditorError;
use crate::mode::Mode;

/// Entries a jump list keeps; the oldest goes first.
pub const JUMP_LIMIT: usize = 30;

pub(crate) const BUILTIN: [Command; 7] = [
    Command {
        name: "jump_backward",
        doc: "Go back to the place jumped from, or count places back.",
        run: jump_backward,
        scope: Scope::Text,
    },
    Command {
        name: "jump_forward",
        doc: "Go forward again through the places jumped from.",
        run: jump_forward,
        scope: Scope::Text,
    },
    Command {
        name: "save_selection",
        doc: "Add the selection to the jump list.",
        run: save_selection,
        scope: Scope::Text,
    },
    Command {
        name: "set_mark",
        doc: "Keep the selection under the letter typed next.",
        run: set_mark,
        scope: Scope::Text,
    },
    Command {
        name: "goto_mark",
        doc: "Go to the selection kept under the letter typed next.",
        run: goto_mark,
        scope: Scope::Text,
    },
    Command {
        name: "jump_picker",
        doc: "Pick a place from the jump list.",
        run: jump_picker,
        scope: Scope::Global,
    },
    Command {
        name: "marks_picker",
        doc: "Pick a mark.",
        run: marks_picker,
        scope: Scope::Global,
    },
];

/// The document a spot is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Where {
    Open(DocumentId),
    /// A document closed since, with the zero-based line and grapheme
    /// column of the primary cursor when it closed.
    Closed {
        path: PathBuf,
        line: usize,
        column: usize,
    },
}

/// A selection in a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    pub(crate) at: Where,
    pub(crate) selection: Selection,
}

impl Spot {
    #[must_use]
    pub const fn at(&self) -> &Where {
        &self.at
    }

    #[must_use]
    pub const fn selection(&self) -> &Selection {
        &self.selection
    }

    /// Follows a change to the text of `document`.
    pub(crate) fn map(&mut self, document: DocumentId, changes: &ChangeSet) {
        if self.at == Where::Open(document) {
            self.selection = self.selection.map(changes);
        }
    }

    /// The spot once `document`, with `text` and at `path`, closed: on its
    /// path, or gone without one. Spots elsewhere stay.
    pub(crate) fn close(
        mut self,
        document: DocumentId,
        path: Option<&Path>,
        text: RopeSlice<'_>,
    ) -> Option<Self> {
        if self.at != Where::Open(document) {
            return Some(self);
        }
        let path = path?;
        let pos = cursor::cursor_position(text, self.selection.primary());
        self.at = Where::Closed {
            path: path.to_path_buf(),
            line: cursor::line_of(text, pos),
            column: cursor::grapheme_column(text, pos),
        };
        Some(self)
    }

    /// Points a spot on `path`, compared as written, at `document` again,
    /// its selection clamped to the document's `text`.
    pub(crate) fn reopen(&mut self, path: &Path, document: DocumentId, text: RopeSlice<'_>) {
        if matches!(&self.at, Where::Closed { path: closed, .. } if closed == path) {
            self.at = Where::Open(document);
            self.selection = clamp(text, &self.selection);
        }
    }
}

/// `selection` cut to `text`: each end at most its length and on a
/// grapheme boundary, `from` snapped back and `to` forward.
pub(crate) fn clamp(text: RopeSlice<'_>, selection: &Selection) -> Selection {
    let len = text.len_chars();
    selection.transform(|range| {
        let (from, to) = (range.from().min(len), range.to().min(len));
        if from == to {
            return Range::point(snap_to_grapheme_prev(text, from));
        }
        let (from, to) = (
            snap_to_grapheme_prev(text, from),
            snap_to_grapheme_next(text, to),
        );
        match range.direction() {
            Direction::Forward => Range::new(from, to),
            Direction::Backward => Range::new(to, from),
        }
    })
}

/// `selection` as a spot lands it: clamped to `text`, then blocks of at
/// most one grapheme in normal mode, ranges snapped out to grapheme
/// boundaries in select mode, gaps in insert mode.
pub(crate) fn fit(text: RopeSlice<'_>, selection: &Selection, mode: Mode) -> Selection {
    let clamped = clamp(text, selection);
    match mode {
        Mode::Normal => {
            let snapped = clamped.transform(|range| commands::snap_out(text, range, mode));
            commands::fitted(text, &snapped).unwrap_or(snapped)
        }
        Mode::Select => clamped.transform(|range| commands::snap_out(text, range, mode)),
        Mode::Insert => {
            commands::settle(text, &clamped, mode, snap_to_grapheme_prev).unwrap_or(clamped)
        }
    }
}

/// Places the view jumped from, oldest first, and where going back and
/// forward has got to: an entry, or `len` for the present place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JumpList {
    entries: Vec<Spot>,
    position: usize,
}

impl JumpList {
    /// `entries` oldest first with `position` into them, the oldest past
    /// `JUMP_LIMIT` dropped and the position clamped to the present place.
    pub(crate) fn from_entries(mut entries: Vec<Spot>, position: usize) -> Self {
        let over = entries.len().saturating_sub(JUMP_LIMIT);
        entries.drain(..over);
        let position = position.saturating_sub(over).min(entries.len());
        Self { entries, position }
    }

    #[must_use]
    pub fn entries(&self) -> &[Spot] {
        &self.entries
    }

    /// An index into `entries`, or its length when at the present place.
    #[must_use]
    pub const fn position(&self) -> usize {
        self.position
    }

    /// Adds `spot` as the newest entry: the entries after the position go,
    /// so does an older one `same` as it, and the oldest past
    /// `JUMP_LIMIT`. The position is then the present place.
    pub(crate) fn push(&mut self, spot: Spot, same: impl Fn(&Spot, &Spot) -> bool) {
        let keep = (self.position + 1).min(self.entries.len());
        self.entries.truncate(keep);
        self.entries.retain(|entry| !same(entry, &spot));
        self.entries.push(spot);
        if self.entries.len() > JUMP_LIMIT {
            self.entries.remove(0);
        }
        self.position = self.entries.len();
    }

    /// `count` entries back from the position, not counting those `same`
    /// as `present`, clamped to the oldest; `None` and no change when
    /// there is none. From the present place `present` is pushed first, so
    /// going forward comes back to it.
    pub(crate) fn back(
        &mut self,
        present: Spot,
        count: usize,
        same: impl Fn(&Spot, &Spot) -> bool,
    ) -> Option<Spot> {
        let mut target = self.step_back(&present, count, &same)?;
        if self.position == self.entries.len() {
            let dropped = |entries: &[Spot]| entries.iter().filter(|e| same(e, &present)).count();
            let before = dropped(&self.entries[..target]);
            let capped = self.entries.len() - dropped(&self.entries) + 1 > JUMP_LIMIT;
            self.push(present, &same);
            target = (target - before).saturating_sub(usize::from(capped));
        }
        self.position = target;
        Some(self.entries[target].clone())
    }

    fn step_back(
        &self,
        present: &Spot,
        count: usize,
        same: impl Fn(&Spot, &Spot) -> bool,
    ) -> Option<usize> {
        let end = self.position.min(self.entries.len());
        (0..end)
            .rev()
            .filter(|&n| !same(&self.entries[n], present))
            .take(count.max(1))
            .last()
    }

    /// `count` entries forward from the position, not counting those
    /// `same` as `present`, clamped to the newest; `None` and no change at
    /// the newest entry or the present place.
    pub(crate) fn forward(
        &mut self,
        present: &Spot,
        count: usize,
        same: impl Fn(&Spot, &Spot) -> bool,
    ) -> Option<Spot> {
        let target = (self.position + 1..self.entries.len())
            .filter(|&n| !same(&self.entries[n], present))
            .take(count.max(1))
            .last()?;
        self.position = target;
        Some(self.entries[target].clone())
    }

    /// Changes or drops every entry by `f`; the position stays on the same
    /// entry, or the next one kept when it was dropped.
    pub(crate) fn retain_map(&mut self, mut f: impl FnMut(Spot) -> Option<Spot>) {
        let position = self.position;
        let mut kept_before = 0;
        let entries = std::mem::take(&mut self.entries);
        for (n, entry) in entries.into_iter().enumerate() {
            if let Some(entry) = f(entry) {
                if n < position {
                    kept_before += 1;
                }
                self.entries.push(entry);
            }
        }
        self.position = kept_before;
    }

    pub(crate) fn spots_mut(&mut self) -> impl Iterator<Item = &mut Spot> {
        self.entries.iter_mut()
    }
}

/// Named spots, `a`–`z` and `A`–`Z`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Marks {
    spots: BTreeMap<char, Spot>,
}

/// Whether `c` names a mark.
pub(crate) const fn is_mark(c: char) -> bool {
    c.is_ascii_alphabetic()
}

impl Marks {
    /// # Errors
    ///
    /// `NotAMarkName` for a character other than an ASCII letter.
    pub(crate) fn set(&mut self, name: char, spot: Spot) -> Result<(), EditorError> {
        if !is_mark(name) {
            return Err(EditorError::NotAMarkName(name));
        }
        self.spots.insert(name, spot);
        Ok(())
    }

    /// # Errors
    ///
    /// `NotAMarkName`; `NoMark` when it is not set.
    pub(crate) fn get(&self, name: char) -> Result<&Spot, EditorError> {
        if !is_mark(name) {
            return Err(EditorError::NotAMarkName(name));
        }
        self.spots.get(&name).ok_or(EditorError::NoMark(name))
    }

    pub(crate) fn remove(&mut self, name: char) {
        self.spots.remove(&name);
    }

    /// The set marks, `a`–`z` then `A`–`Z`.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (char, &Spot)> {
        let lower = self.spots.range('a'..='z');
        let upper = self.spots.range('A'..='Z');
        lower.chain(upper).map(|(&name, spot)| (name, spot))
    }

    pub(crate) fn retain_map(&mut self, mut f: impl FnMut(Spot) -> Option<Spot>) {
        let spots = std::mem::take(&mut self.spots);
        self.spots = spots
            .into_iter()
            .filter_map(|(name, spot)| f(spot).map(|spot| (name, spot)))
            .collect();
    }

    pub(crate) fn spots_mut(&mut self) -> impl Iterator<Item = &mut Spot> {
        self.spots.values_mut()
    }
}

/// Runs `f`, a move within the focused view's document; when it succeeds
/// and the selection changed, the place it left joins the jump list.
///
/// # Errors
///
/// `f`'s own; nothing is added then.
pub(crate) fn jumping(
    ctx: &mut Context<'_>,
    f: impl FnOnce(&mut Context<'_>) -> Result<(), EditorError>,
) -> Result<(), EditorError> {
    let view = ctx.view_id();
    let before = ctx.editor().focused_spot();
    f(ctx)?;
    let editor = ctx.editor_mut();
    if editor.focused() == view && editor.focused_spot() != before {
        editor.push_spot(view, before);
    }
    Ok(())
}

fn jump_backward(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let count = ctx.count();
    let editor = ctx.editor_mut();
    let view = editor.focused();
    match editor.jump_back(view, count) {
        Some(spot) => editor.go_to_spot(spot),
        None => Ok(()),
    }
}

fn jump_forward(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let count = ctx.count();
    let editor = ctx.editor_mut();
    let view = editor.focused();
    match editor.jump_ahead(view, count) {
        Some(spot) => editor.go_to_spot(spot),
        None => Ok(()),
    }
}

#[allow(clippy::unnecessary_wraps)]
fn save_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.push_jump();
    Ok(())
}

fn set_mark(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let Some(name) = ctx.char_arg() else {
        ctx.wait_for_char();
        return Ok(());
    };
    let editor = ctx.editor_mut();
    let spot = editor.focused_spot();
    editor.marks.set(name, spot)
}

fn goto_mark(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let Some(name) = ctx.char_arg() else {
        ctx.wait_for_char();
        return Ok(());
    };
    let spot = ctx.editor().marks.get(name)?.clone();
    let editor = ctx.editor_mut();
    if editor.focused_spot() != spot {
        editor.push_jump(editor.focused());
    }
    editor.go_to_spot(spot)
}

#[allow(clippy::unnecessary_wraps)]
fn jump_picker(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().jump_picker();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn marks_picker(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().marks_picker();
    Ok(())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use querion_core::{Edit, Rope};

    use super::*;

    const DOC: DocumentId = DocumentId(1);

    /// A spot whose place is `line`, one cursor at `line * 10`.
    fn at(line: usize) -> Spot {
        Spot {
            at: Where::Open(DOC),
            selection: Selection::point(line * 10),
        }
    }

    fn in_doc(doc: u32, line: usize) -> Spot {
        Spot {
            at: Where::Open(DocumentId(doc)),
            ..at(line)
        }
    }

    fn same(a: &Spot, b: &Spot) -> bool {
        a.at == b.at && a.selection.primary().head / 10 == b.selection.primary().head / 10
    }

    fn lines(list: &JumpList) -> Vec<usize> {
        list.entries()
            .iter()
            .map(|spot| spot.selection.primary().head / 10)
            .collect()
    }

    fn list(pushed: &[usize]) -> JumpList {
        let mut list = JumpList::default();
        for &line in pushed {
            list.push(at(line), same);
        }
        list
    }

    #[test]
    fn push_appends_and_moves_to_the_present() {
        let list = list(&[1, 2, 3]);
        assert_eq!(lines(&list), [1, 2, 3]);
        assert_eq!(list.position(), 3);
    }

    #[test]
    fn push_removes_an_older_entry_on_the_same_line() {
        let mut list = list(&[1, 2, 3]);
        let other_column = Spot {
            selection: Selection::single(21, 25),
            ..at(2)
        };
        list.push(other_column.clone(), same);
        assert_eq!(lines(&list), [1, 3, 2]);
        assert_eq!(list.entries()[2], other_column);
        let several = Spot {
            selection: Selection::new(vec![Range::point(0), Range::point(12)], 1)
                .unwrap_or_else(|err| panic!("{err}")),
            ..at(1)
        };
        list.push(several, same);
        assert_eq!(lines(&list), [3, 2, 1]);
    }

    #[test]
    fn push_keeps_other_lines_and_documents() {
        let mut list = list(&[1]);
        list.push(in_doc(2, 1), same);
        list.push(at(4), same);
        assert_eq!(list.entries().len(), 3);
    }

    #[test]
    fn the_limit_drops_the_oldest() {
        let pushed: Vec<usize> = (0..=JUMP_LIMIT).collect();
        let list = list(&pushed);
        assert_eq!(list.entries().len(), JUMP_LIMIT);
        assert_eq!(lines(&list)[0], 1);
    }

    #[test]
    fn back_from_the_present_pushes_it() {
        let mut list = list(&[1, 2]);
        assert_eq!(list.back(at(5), 1, same), Some(at(2)));
        assert_eq!(lines(&list), [1, 2, 5]);
        assert_eq!(list.position(), 1);
        assert_eq!(list.forward(&at(2), 1, same), Some(at(5)));
        assert_eq!(list.position(), 2);
    }

    #[test]
    fn back_skips_entries_on_the_present_line() {
        let mut list = list(&[1, 2, 3]);
        assert_eq!(list.back(at(3), 1, same), Some(at(2)));
        assert_eq!(lines(&list), [1, 2, 3]);
    }

    #[test]
    fn back_with_a_count_clamps_to_the_oldest() {
        let mut list = list(&[1, 2, 3]);
        assert_eq!(list.back(at(5), 2, same), Some(at(2)));
        let mut list = self::list(&[1, 2, 3]);
        assert_eq!(list.back(at(5), 9, same), Some(at(1)));
        assert_eq!(list.position(), 0);
    }

    #[test]
    fn back_at_the_oldest_or_with_only_the_present_does_nothing() {
        let mut list = list(&[1, 2]);
        assert_eq!(list.back(at(5), 9, same), Some(at(1)));
        let before = list.clone();
        assert_eq!(list.back(at(1), 1, same), None);
        assert_eq!(list, before);
        let mut list = self::list(&[1]);
        assert_eq!(list.back(at(1), 1, same), None);
        assert_eq!(lines(&list), [1]);
        assert_eq!(list.position(), 1);
        let mut empty = JumpList::default();
        assert_eq!(empty.back(at(1), 1, same), None);
        assert_eq!(empty.entries(), []);
    }

    #[test]
    fn forward_with_a_count_clamps_to_the_newest() {
        let mut list = list(&[1, 2, 3]);
        assert_eq!(list.back(at(5), 9, same), Some(at(1)));
        assert_eq!(list.forward(&at(1), 2, same), Some(at(3)));
        assert_eq!(list.forward(&at(3), 9, same), Some(at(5)));
        assert_eq!(list.forward(&at(5), 1, same), None);
        assert_eq!(list.position(), 3);
    }

    #[test]
    fn forward_at_the_present_does_nothing() {
        let mut list = list(&[1, 2]);
        assert_eq!(list.forward(&at(5), 1, same), None);
        assert_eq!(list.position(), 2);
    }

    #[test]
    fn push_after_going_back_drops_the_entries_after_the_position() {
        let mut list = list(&[1, 2, 3]);
        assert_eq!(list.back(at(5), 2, same), Some(at(2)));
        list.push(at(7), same);
        assert_eq!(lines(&list), [1, 2, 7]);
        assert_eq!(list.position(), 3);
    }

    #[test]
    fn from_entries_keeps_the_newest_and_clamps_the_position() {
        let list = JumpList::from_entries(vec![at(1), at(2)], 1);
        assert_eq!((lines(&list), list.position()), (vec![1, 2], 1));
        let list = JumpList::from_entries(vec![at(1)], 9);
        assert_eq!(list.position(), 1);
        let many: Vec<Spot> = (0..JUMP_LIMIT + 2).map(at).collect();
        let list = JumpList::from_entries(many.clone(), 3);
        assert_eq!(lines(&list)[0], 2);
        assert_eq!(list.entries().len(), JUMP_LIMIT);
        assert_eq!(list.position(), 1);
        let list = JumpList::from_entries(many, 1);
        assert_eq!(list.position(), 0);
    }

    #[test]
    fn retain_keeps_the_position_on_its_entry_or_the_next() {
        let drop_line = |line: usize| move |spot: Spot| (!same(&spot, &at(line))).then_some(spot);
        let mut list = list(&[1, 2, 3, 4]);
        list.back(at(9), 2, same);
        assert_eq!(list.position(), 2);
        list.retain_map(drop_line(1));
        assert_eq!((lines(&list), list.position()), (vec![2, 3, 4, 9], 1));
        list.retain_map(drop_line(3));
        assert_eq!((lines(&list), list.position()), (vec![2, 4, 9], 1));
        list.retain_map(drop_line(9));
        assert_eq!((lines(&list), list.position()), (vec![2, 4], 1));
        let mut list = self::list(&[1, 2]);
        list.retain_map(drop_line(2));
        assert_eq!((lines(&list), list.position()), (vec![1], 1));
    }

    fn rope(text: &str) -> Rope {
        Rope::from_str(text)
    }

    fn spot(anchor: usize, head: usize) -> Spot {
        Spot {
            at: Where::Open(DOC),
            selection: Selection::single(anchor, head),
        }
    }

    fn changes(text: &str, edits: Vec<Edit>) -> ChangeSet {
        ChangeSet::from_edits(text.chars().count(), edits).unwrap_or_else(|err| panic!("{err}"))
    }

    #[test]
    fn map_follows_edits_of_its_document_only() {
        let text = "abcdefghij";
        let mut s = spot(4, 6);
        s.map(DOC, &changes(text, vec![Edit::insert(1, "xy")]));
        assert_eq!(s, spot(6, 8));
        s.map(
            DocumentId(2),
            &changes("abcdefghijkl", vec![Edit::delete(0, 5)]),
        );
        assert_eq!(s, spot(6, 8));
        s.map(DOC, &changes("abcdefghijkl", vec![Edit::delete(5, 10)]));
        assert_eq!(s.selection.primary().len(), 0);
        let mut after = spot(1, 2);
        after.map(DOC, &changes(text, vec![Edit::insert(8, "zz")]));
        assert_eq!(after, spot(1, 2));
    }

    #[test]
    fn close_keeps_the_path_with_line_and_column() {
        let text = rope("ab\ncd\n");
        let path = Path::new("/t/a");
        let closed = spot(4, 5).close(DOC, Some(path), text.slice(..));
        assert_eq!(
            closed.map(|s| s.at),
            Some(Where::Closed {
                path: path.to_path_buf(),
                line: 1,
                column: 1
            })
        );
        assert_eq!(spot(4, 5).close(DOC, None, text.slice(..)), None);
        let other = in_doc(2, 0);
        assert_eq!(other.clone().close(DOC, None, text.slice(..)), Some(other));
    }

    #[test]
    fn reopen_matches_the_path_as_written_and_clamps() {
        let text = rope("abcdef\n");
        let closed = |path: &str| Spot {
            at: Where::Closed {
                path: PathBuf::from(path),
                line: 3,
                column: 0,
            },
            selection: Selection::single(30, 40),
        };
        let mut other = closed("/t/b/../a");
        other.reopen(Path::new("/t/a"), DOC, text.slice(..));
        assert_eq!(other, closed("/t/b/../a"));
        let mut s = closed("/t/a");
        s.reopen(Path::new("/t/a"), DOC, text.slice(..));
        assert_eq!(s.at, Where::Open(DOC));
        assert_eq!(s.selection, Selection::point(7));
    }

    #[test]
    fn fit_clamps_to_a_shorter_text() {
        let text = rope("ab\n");
        let fitted = fit(text.slice(..), &Selection::single(10, 12), Mode::Normal);
        assert_eq!(fitted, Selection::point(3));
        let fitted = fit(text.slice(..), &Selection::single(1, 12), Mode::Normal);
        assert_eq!(fitted, Selection::single(1, 3));
    }

    #[test]
    fn fit_never_cuts_a_grapheme() {
        let text = rope("ae\u{301}x\r\ny");
        let cut = fit(text.slice(..), &Selection::single(2, 3), Mode::Select);
        assert_eq!(cut, Selection::single(1, 3));
        let crlf = fit(text.slice(..), &Selection::single(1, 5), Mode::Select);
        assert_eq!(crlf, Selection::single(1, 6));
        let block = fit(text.slice(..), &Selection::point(5), Mode::Normal);
        assert_eq!(block, Selection::single(3, 4));
        let gap = clamp(text.slice(..), &Selection::point(5));
        assert_eq!(gap, Selection::point(4));
    }

    #[test]
    fn fit_next_to_a_lone_carriage_return() {
        let text = rope("a\rb");
        let fitted = fit(text.slice(..), &Selection::single(1, 2), Mode::Select);
        assert_eq!(fitted, Selection::single(1, 2));
        let fitted = fit(text.slice(..), &Selection::point(1), Mode::Normal);
        assert_eq!(fitted, Selection::single(0, 1));
        let fitted = fit(text.slice(..), &Selection::point(2), Mode::Normal);
        assert_eq!(fitted, Selection::single(2, 3));
    }

    #[test]
    fn fit_on_an_empty_text() {
        let text = rope("");
        let fitted = fit(text.slice(..), &Selection::single(3, 9), Mode::Normal);
        assert!(fitted.is_within(0));
        let fitted = fit(text.slice(..), &Selection::single(3, 9), Mode::Insert);
        assert_eq!(fitted, Selection::point(0));
    }

    #[test]
    fn marks_take_letters_only_and_list_lower_case_first() {
        let mut marks = Marks::default();
        assert_eq!(marks.set('1', at(1)), Err(EditorError::NotAMarkName('1')));
        assert_eq!(marks.get('ä'), Err(EditorError::NotAMarkName('ä')));
        assert_eq!(marks.get('a'), Err(EditorError::NoMark('a')));
        for (name, line) in [('B', 1), ('a', 2), ('A', 3), ('z', 4), ('a', 5)] {
            assert_eq!(marks.set(name, at(line)), Ok(()));
        }
        let names: Vec<char> = marks.iter().map(|(name, _)| name).collect();
        assert_eq!(names, ['a', 'z', 'A', 'B']);
        assert_eq!(marks.get('a'), Ok(&at(5)));
        marks.retain_map(|spot| (!same(&spot, &at(5))).then_some(spot));
        assert_eq!(marks.get('a'), Err(EditorError::NoMark('a')));
    }

    #[derive(Debug, Clone)]
    enum Op {
        Push(usize),
        Back(usize, usize),
        Forward(usize, usize),
        Drop(usize),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0..6usize).prop_map(Op::Push),
            (0..6usize, 1..4usize).prop_map(|(at, n)| Op::Back(at, n)),
            (0..6usize, 1..4usize).prop_map(|(at, n)| Op::Forward(at, n)),
            (0..6usize).prop_map(Op::Drop),
        ]
    }

    /// The rules on plain lines.
    #[derive(Debug, Default)]
    struct Model {
        entries: Vec<usize>,
        position: usize,
    }

    impl Model {
        fn push(&mut self, line: usize) {
            self.entries
                .truncate((self.position + 1).min(self.entries.len()));
            self.entries.retain(|&entry| entry != line);
            self.entries.push(line);
            if self.entries.len() > JUMP_LIMIT {
                self.entries.remove(0);
            }
            self.position = self.entries.len();
        }

        fn back(&mut self, present: usize, count: usize) -> Option<usize> {
            let candidates: Vec<usize> = (0..self.position.min(self.entries.len()))
                .rev()
                .filter(|&n| self.entries[n] != present)
                .collect();
            let target = self.entries[*candidates.get(count - 1).or(candidates.last())?];
            if self.position == self.entries.len() {
                self.push(present);
            }
            self.position = self
                .entries
                .iter()
                .position(|&line| line == target)
                .unwrap_or(0);
            Some(self.entries[self.position])
        }

        fn forward(&mut self, present: usize, count: usize) -> Option<usize> {
            let candidates: Vec<usize> = (self.position + 1..self.entries.len())
                .filter(|&n| self.entries[n] != present)
                .collect();
            let n = *candidates.get(count - 1).or(candidates.last())?;
            self.position = n;
            Some(self.entries[n])
        }

        fn drop_line(&mut self, line: usize) {
            let before = self.entries[..self.position.min(self.entries.len())]
                .iter()
                .filter(|&&entry| entry != line)
                .count();
            self.entries.retain(|&entry| entry != line);
            self.position = before;
        }
    }

    proptest! {
        #[test]
        fn the_list_follows_the_model(ops in prop::collection::vec(op(), 0..80)) {
            let mut list = JumpList::default();
            let mut model = Model::default();
            for op in ops {
                match op {
                    Op::Push(line) => {
                        list.push(at(line), same);
                        model.push(line);
                    }
                    Op::Back(present, n) => {
                        let got = list.back(at(present), n, same);
                        let want = model.back(present, n);
                        prop_assert_eq!(got, want.map(at));
                    }
                    Op::Forward(present, n) => {
                        let got = list.forward(&at(present), n, same);
                        let want = model.forward(present, n);
                        prop_assert_eq!(got, want.map(at));
                    }
                    Op::Drop(line) => {
                        list.retain_map(|spot| (!same(&spot, &at(line))).then_some(spot));
                        model.drop_line(line);
                    }
                }
                prop_assert!(list.position() <= list.entries().len());
                prop_assert!(list.entries().len() <= JUMP_LIMIT);
                prop_assert_eq!(lines(&list), model.entries.clone());
                prop_assert_eq!(list.position(), model.position);
                for pair in list.entries().windows(2) {
                    prop_assert!(!same(&pair[0], &pair[1]));
                }
            }
        }
    }
}
