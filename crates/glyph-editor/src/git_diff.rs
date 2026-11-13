use std::ops::Range;
use std::time::{Duration, Instant};

use glyph_core::diff::{self, LineHunk};
use glyph_core::{ChangeSet, Operation, Rope};

use crate::document::{Document, DocumentId};
use crate::editor::Editor;
use crate::git::Base;
use crate::request::Request;

/// How long after the last edit the changed lines are computed again.
pub const DIFF_DEBOUNCE: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HunkKind {
    /// Lines that are not at `HEAD`.
    Added,
    /// Lines that replace lines at `HEAD`.
    Changed,
    /// Lines at `HEAD` that are gone; the hunk sits on a line boundary.
    Deleted,
}

/// How much of a hunk is in the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    Unstaged,
    Staged,
    Partly,
}

/// Lines `base` at `HEAD` that are lines `current` of the text now.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hunk {
    pub base: Range<usize>,
    pub current: Range<usize>,
    pub kind: HunkKind,
    pub stage: Stage,
}

impl Hunk {
    fn new(base: Range<usize>, current: Range<usize>, stage: Stage) -> Self {
        let kind = if base.is_empty() {
            HunkKind::Added
        } else if current.is_empty() {
            HunkKind::Deleted
        } else {
            HunkKind::Changed
        };
        Self {
            base,
            current,
            kind,
            stage,
        }
    }
}

/// A document's changed lines against its base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    /// Against `HEAD`, sorted.
    pub hunks: Vec<Hunk>,
    /// Against the index, sorted; empty without an index side.
    pub unstaged: Vec<LineHunk>,
    /// The document version the hunks were computed at; below the
    /// document's own version they were moved through edits since and
    /// are provisional.
    pub version: u64,
}

impl Changes {
    /// The hunks on `lines`: those with a line in it, and deletions on
    /// one of its line boundaries, its end included.
    #[must_use]
    pub fn hunks_in(&self, lines: Range<usize>) -> &[Hunk] {
        let first = self.hunks.partition_point(|hunk| {
            hunk.current.end < lines.start
                || (hunk.current.end == lines.start && !hunk.current.is_empty())
        });
        let end = first
            + self.hunks[first..].partition_point(|hunk| {
                hunk.current.start < lines.end
                    || (hunk.current.start == lines.end && hunk.current.is_empty())
            });
        &self.hunks[first..end]
    }

    /// The changes of `text` at `version` against `base`. A file not at
    /// `HEAD` is one added hunk; one without an index side (a conflict)
    /// has every hunk unstaged. `None` when a side present is not text.
    #[must_use]
    pub fn compute(base: &Base, text: &Rope, version: u64) -> Option<Self> {
        if !diffable(base) {
            return None;
        }
        let head = base
            .head
            .as_ref()
            .and_then(|side| side.text.clone())
            .unwrap_or_default();
        let to_head = diff::lines(&head, text);
        let Some(index) = base.index.as_ref().and_then(|side| side.text.as_ref()) else {
            let hunks = to_head
                .into_iter()
                .map(|hunk| Hunk::new(hunk.base, hunk.current, Stage::Unstaged))
                .collect();
            return Some(Self {
                hunks,
                unstaged: Vec::new(),
                version,
            });
        };
        let unchanged = base
            .head
            .as_ref()
            .zip(base.index.as_ref())
            .is_some_and(|(head, index)| head.oid == index.oid);
        let (unstaged, staged) = if unchanged {
            (to_head.clone(), Vec::new())
        } else {
            (diff::lines(index, text), diff::lines(&head, index))
        };
        let hunks = to_head
            .into_iter()
            .map(|hunk| {
                let stage = if !any_touches(&unstaged, &hunk.current, |u| &u.current) {
                    Stage::Staged
                } else if !any_touches(&staged, &hunk.base, |s| &s.base) {
                    Stage::Unstaged
                } else {
                    Stage::Partly
                };
                Hunk::new(hunk.base, hunk.current, stage)
            })
            .collect();
        Some(Self {
            hunks,
            unstaged,
            version,
        })
    }

    /// Moves the hunks through `changes`, which turned `before` into
    /// `after`: lines inserted or removed before a hunk shift it; an
    /// edit inside or next to hunks joins them into one unstaged hunk
    /// covering the edit, and an edit away from every hunk becomes one.
    pub(crate) fn map(&mut self, changes: &ChangeSet, before: &Rope, after: &Rope) {
        let edits = line_edits(changes, before, after);
        if edits.is_empty() {
            return;
        }
        let last = diff::line_count(after.slice(..));
        let spans: Vec<Span> = self
            .hunks
            .iter()
            .map(|hunk| Span {
                base: hunk.base.clone(),
                current: hunk.current.clone(),
            })
            .collect();
        let mapped = map_spans(&spans, &edits, last);
        self.hunks = mapped
            .into_iter()
            .map(|group| match (group.edited, group.members.start) {
                (false, member) => Hunk {
                    base: group.base,
                    current: group.current,
                    ..self.hunks[member].clone()
                },
                (true, _) => Hunk::new(group.base, group.current, Stage::Unstaged),
            })
            .collect();
        let spans: Vec<Span> = self
            .unstaged
            .iter()
            .map(|hunk| Span {
                base: hunk.base.clone(),
                current: hunk.current.clone(),
            })
            .collect();
        self.unstaged = map_spans(&spans, &edits, last)
            .into_iter()
            .map(|group| LineHunk {
                base: group.base,
                current: group.current,
            })
            .collect();
    }
}

/// Whether every side present has text.
fn diffable(base: &Base) -> bool {
    base.head.as_ref().is_none_or(|side| side.text.is_some())
        && (base.head.is_some() || base.index.as_ref().is_some_and(|side| side.text.is_some()))
}

/// Whether two line ranges share a line; an empty one, a line boundary,
/// touches the lines on both sides of it.
fn touches(a: &Range<usize>, b: &Range<usize>) -> bool {
    if a.is_empty() || b.is_empty() {
        a.start <= b.end && b.start <= a.end
    } else {
        a.start < b.end && b.start < a.end
    }
}

/// Whether a range of the sorted, disjoint `hunks` touches `range`.
fn any_touches<T>(hunks: &[T], range: &Range<usize>, of: impl Fn(&T) -> &Range<usize>) -> bool {
    let first = hunks.partition_point(|hunk| of(hunk).end < range.start);
    hunks[first..]
        .iter()
        .take_while(|hunk| of(hunk).start <= range.end)
        .any(|hunk| touches(of(hunk), range))
}

/// Lines `old` of the text before an edit that are `new` after it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LineEdit {
    old: Range<usize>,
    new: Range<usize>,
}

/// The lines each run of `changes` replaced, sorted; runs sharing a line
/// are one. A run of whole lines covers just them, any other the lines
/// it starts and ends in; the empty line after a final break is none.
fn line_edits(changes: &ChangeSet, before: &Rope, after: &Rope) -> Vec<LineEdit> {
    let mut edits: Vec<LineEdit> = Vec::new();
    let (mut old, mut new) = (0, 0);
    let mut run: Option<(usize, usize)> = None;
    let mut flush = |run: &mut Option<(usize, usize)>, old: usize, new: usize| {
        let Some((from, new_from)) = run.take() else {
            return;
        };
        let edit = line_edit(before, from..old, after, new_from..new);
        match edits.last_mut() {
            Some(last) if edit.old.start < last.old.end => {
                last.old.end = last.old.end.max(edit.old.end);
                last.new.end = last.new.end.max(edit.new.end);
            }
            _ => edits.push(edit),
        }
    };
    for op in changes.ops() {
        match op {
            Operation::Retain(n) => {
                flush(&mut run, old, new);
                old += n;
                new += n;
            }
            Operation::Delete(n) => {
                run.get_or_insert((old, new));
                old += n;
            }
            Operation::Insert(text) => {
                run.get_or_insert((old, new));
                new += text.chars().count();
            }
        }
    }
    flush(&mut run, old, new);
    edits
}

fn line_edit(before: &Rope, old: Range<usize>, after: &Rope, new: Range<usize>) -> LineEdit {
    let at_start = |text: &Rope, char: usize| text.line_to_char(text.char_to_line(char)) == char;
    let whole = at_start(before, old.start)
        && at_start(before, old.end)
        && at_start(after, new.start)
        && at_start(after, new.end);
    let tail = usize::from(!whole);
    let lines = |text: &Rope, chars: Range<usize>| {
        let start = text.char_to_line(chars.start);
        let end = (text.char_to_line(chars.end) + tail).min(diff::line_count(text.slice(..)));
        start..end.max(start)
    };
    LineEdit {
        old: lines(before, old),
        new: lines(after, new),
    }
}

/// A hunk's lines in the base and in the text.
#[derive(Debug, Clone)]
struct Span {
    base: Range<usize>,
    current: Range<usize>,
}

/// Spans after edits: `members`, indices of the spans joined, and
/// whether an edit is in it.
#[derive(Debug)]
struct Group {
    base: Range<usize>,
    current: Range<usize>,
    members: Range<usize>,
    edited: bool,
}

/// Moves sorted, disjoint `spans` through sorted `edits`, joining the
/// edits and the spans they touch, lines included; `last`, the line
/// count of the text after, bounds the result.
fn map_spans(spans: &[Span], edits: &[LineEdit], last: usize) -> Vec<Group> {
    struct Open {
        old: Range<usize>,
        members: Range<usize>,
        edit_delta: isize,
        base_delta: isize,
        edited: bool,
    }
    let mut groups = Vec::new();
    let (mut shift, mut base_shift) = (0isize, 0isize);
    let mut open: Option<Open> = None;
    let close = |open: Open, shift: &mut isize, base_shift: &mut isize, groups: &mut Vec<Group>| {
        let start = moved(open.old.start, *shift).min(last);
        let end = moved(open.old.end, *shift + open.edit_delta).clamp(start, last);
        let base_start = moved(open.old.start, *base_shift);
        let base_end = moved(open.old.end, *base_shift + open.base_delta).max(base_start);
        *shift += open.edit_delta;
        *base_shift += open.base_delta;
        groups.push(Group {
            base: base_start..base_end,
            current: start..end,
            members: open.members,
            edited: open.edited,
        });
    };
    let (mut s, mut e) = (0, 0);
    while s < spans.len() || e < edits.len() {
        let take_span =
            e == edits.len() || (s < spans.len() && spans[s].current.start <= edits[e].old.start);
        let (range, edit_delta, base_delta, is_edit) = if take_span {
            let span = &spans[s];
            s += 1;
            (
                span.current.clone(),
                0,
                delta(&span.current, &span.base),
                false,
            )
        } else {
            let edit = &edits[e];
            e += 1;
            (edit.old.clone(), delta(&edit.old, &edit.new), 0, true)
        };
        let member = if is_edit { s..s } else { s - 1..s };
        match &mut open {
            Some(group)
                if (is_edit || group.edited)
                    && group.old.start <= range.end
                    && range.start <= group.old.end =>
            {
                group.old.end = group.old.end.max(range.end);
                group.members.end = member.end;
                group.edit_delta += edit_delta;
                group.base_delta += base_delta;
                group.edited |= is_edit;
            }
            _ => {
                if let Some(done) = open.take() {
                    close(done, &mut shift, &mut base_shift, &mut groups);
                }
                open = Some(Open {
                    old: range,
                    members: member,
                    edit_delta,
                    base_delta,
                    edited: is_edit,
                });
            }
        }
    }
    if let Some(done) = open {
        close(done, &mut shift, &mut base_shift, &mut groups);
    }
    groups
}

/// `to`'s length less `from`'s.
fn delta(from: &Range<usize>, to: &Range<usize>) -> isize {
    to.len().cast_signed() - from.len().cast_signed()
}

fn moved(line: usize, by: isize) -> usize {
    line.saturating_add_signed(by)
}

impl Document {
    /// The changed lines against the git base: what the last diff gave,
    /// moved through edits since. `None` without a base or with a side
    /// that is not text.
    #[must_use]
    pub const fn git_changes(&self) -> Option<&Changes> {
        self.git.changes.as_ref()
    }

    /// Raised whenever `git_changes` is replaced by a new diff or
    /// dropped; edits since move them and raise the version instead.
    #[must_use]
    pub const fn git_changes_serial(&self) -> u64 {
        self.git.changes_serial
    }
}

impl Editor {
    /// Asks for the diff of every document whose base changed since it
    /// was last asked, and starts the wait of one edited since.
    pub(crate) fn queue_git_diffs(&mut self) {
        let now = Instant::now();
        for (&document, doc) in &mut self.documents {
            let git = &mut doc.git;
            let Some(base) = &git.base else {
                continue;
            };
            if !diffable(base) {
                git.set_changes(None);
                git.diff_due = None;
                continue;
            }
            let want = (doc.version, git.generation);
            if git.diff_asked == Some(want) {
                git.diff_due = None;
                continue;
            }
            let edited = git
                .diff_asked
                .is_some_and(|(_, generation)| generation == git.generation);
            if edited {
                if git
                    .diff_due
                    .is_none_or(|(version, _)| version != doc.version)
                {
                    git.diff_due = Some((doc.version, now + DIFF_DEBOUNCE));
                }
                continue;
            }
            git.diff_asked = Some(want);
            git.diff_due = None;
            self.requests.push(Request::GitDiff {
                document,
                version: doc.version,
                generation: git.generation,
                base: base.clone(),
                text: doc.rope.clone(),
            });
        }
    }

    /// When an edited document's diff is due.
    pub(crate) fn git_diff_deadline(&self) -> Option<Instant> {
        self.documents
            .values()
            .filter_map(|doc| doc.git.diff_due.map(|(_, at)| at))
            .min()
    }

    /// Asks for the diffs due at `now`.
    pub(crate) fn git_diff_tick(&mut self, now: Instant) {
        for (&document, doc) in &mut self.documents {
            let git = &mut doc.git;
            let Some((version, at)) = git.diff_due else {
                continue;
            };
            if at > now {
                continue;
            }
            git.diff_due = None;
            let Some(base) = &git.base else {
                continue;
            };
            if version != doc.version {
                continue;
            }
            git.diff_asked = Some((version, git.generation));
            self.requests.push(Request::GitDiff {
                document,
                version,
                generation: git.generation,
                base: base.clone(),
                text: doc.rope.clone(),
            });
        }
    }

    /// The answer to `Request::GitDiff`; dropped unless the document is
    /// still at `version` and base `generation`. True when taken.
    pub fn set_git_changes(
        &mut self,
        document: DocumentId,
        version: u64,
        generation: u64,
        changes: Option<Changes>,
    ) -> bool {
        let Some(doc) = self.documents.get_mut(&document) else {
            return false;
        };
        if doc.version != version || doc.git.generation != generation {
            return false;
        }
        doc.git.set_changes(changes);
        true
    }
}

#[cfg(test)]
mod tests {
    use glyph_core::Edit;
    use std::hash::{DefaultHasher, Hash, Hasher};

    use proptest::prelude::*;

    use super::*;
    use crate::git::{ObjectId, Side};

    /// The same id for the same text, as git's.
    fn oid_of(text: &str) -> ObjectId {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        ObjectId::parse(&format!("{:040x}", hasher.finish())).unwrap_or_else(|| panic!("bad id"))
    }

    fn oid() -> ObjectId {
        oid_of("")
    }

    fn side(text: &str) -> Side {
        Side {
            oid: oid_of(text),
            text: Some(Rope::from_str(text)),
        }
    }

    fn base(head: Option<&str>, index: Option<&str>) -> Base {
        Base {
            head: head.map(side),
            index: index.map(side),
        }
    }

    fn compute(head: Option<&str>, index: Option<&str>, text: &str) -> Changes {
        Changes::compute(&base(head, index), &Rope::from_str(text), 0)
            .unwrap_or_else(|| panic!("no changes"))
    }

    fn stages(changes: &Changes) -> Vec<(HunkKind, Stage)> {
        changes
            .hunks
            .iter()
            .map(|hunk| (hunk.kind, hunk.stage))
            .collect()
    }

    const HEAD: &str = "a\nb\nc\nd\ne\nf\n";

    #[test]
    fn all_staged_all_unstaged_and_partly() {
        let text = "a\nB\nc\nd\nE\nf\n";
        let staged = compute(Some(HEAD), Some(text), text);
        assert_eq!(
            stages(&staged),
            [
                (HunkKind::Changed, Stage::Staged),
                (HunkKind::Changed, Stage::Staged)
            ]
        );
        assert_eq!(staged.unstaged.len(), 0);
        let unstaged = compute(Some(HEAD), Some(HEAD), text);
        assert_eq!(
            stages(&unstaged),
            [
                (HunkKind::Changed, Stage::Unstaged),
                (HunkKind::Changed, Stage::Unstaged)
            ]
        );
        assert_eq!(unstaged.unstaged.len(), 2);
        let other_blob = Base {
            head: Some(side(HEAD)),
            index: Some(Side {
                oid: oid(),
                text: Some(Rope::from_str(HEAD)),
            }),
        };
        assert_eq!(
            Changes::compute(&other_blob, &Rope::from_str(text), 0),
            Some(unstaged)
        );
        let one = compute(Some(HEAD), Some("a\nB\nc\nd\ne\nf\n"), text);
        assert_eq!(
            stages(&one),
            [
                (HunkKind::Changed, Stage::Staged),
                (HunkKind::Changed, Stage::Unstaged)
            ]
        );
    }

    #[test]
    fn hunks_in_lines_take_deletions_on_both_boundaries() {
        let changes = compute(Some(HEAD), Some(HEAD), "x\na\nB\nc\ne\nf\n");
        let currents = |lines: Range<usize>| -> Vec<(usize, usize)> {
            changes
                .hunks_in(lines)
                .iter()
                .map(|hunk| (hunk.current.start, hunk.current.end))
                .collect()
        };
        assert_eq!(currents(0..6), [(0, 1), (2, 3), (4, 4)]);
        assert_eq!(currents(1..2), []);
        assert_eq!(currents(1..3), [(2, 3)]);
        assert_eq!(currents(3..4), [(4, 4)]);
        assert_eq!(currents(4..5), [(4, 4)]);
        assert_eq!(currents(5..6), []);
        assert_eq!(currents(0..1), [(0, 1)]);
        assert_eq!(currents(1..1), []);
    }

    #[test]
    fn half_a_hunk_staged_is_partly() {
        let text = "a\nB\nC\nd\ne\nf\n";
        let changes = compute(Some(HEAD), Some("a\nB\nc\nd\ne\nf\n"), text);
        assert_eq!(stages(&changes), [(HunkKind::Changed, Stage::Partly)]);
        assert_eq!(changes.hunks[0].current, 1..3);
        let other = compute(Some(HEAD), Some("a\nX\nc\nd\ne\nf\n"), "a\nY\nc\nd\ne\nf\n");
        assert_eq!(stages(&other), [(HunkKind::Changed, Stage::Partly)]);
    }

    #[test]
    fn deletions_and_additions() {
        let text = "a\nc\nd\ne\nf\n";
        let staged = compute(Some(HEAD), Some(text), text);
        assert_eq!(stages(&staged), [(HunkKind::Deleted, Stage::Staged)]);
        assert_eq!(
            (
                staged.hunks[0].base.clone(),
                staged.hunks[0].current.clone()
            ),
            (1..2, 1..1)
        );
        let unstaged = compute(Some(HEAD), Some(HEAD), text);
        assert_eq!(stages(&unstaged), [(HunkKind::Deleted, Stage::Unstaged)]);
        let added = compute(Some(HEAD), Some(HEAD), "a\nb\nc\nx\nd\ne\nf\n");
        assert_eq!(stages(&added), [(HunkKind::Added, Stage::Unstaged)]);
        assert_eq!(added.hunks[0].current, 3..4);
    }

    #[test]
    fn a_new_file_in_the_index_is_one_added_hunk() {
        let staged = compute(None, Some("a\nb\n"), "a\nb\n");
        assert_eq!(stages(&staged), [(HunkKind::Added, Stage::Staged)]);
        assert_eq!(staged.hunks[0].current, 0..2);
        let partly = compute(None, Some("a\nb\n"), "a\nb\nc\n");
        assert_eq!(stages(&partly), [(HunkKind::Added, Stage::Partly)]);
        assert_eq!(compute(None, Some(""), "").hunks.len(), 0);
    }

    #[test]
    fn a_conflict_is_all_unstaged() {
        let changes = compute(Some(HEAD), None, "a\nB\nc\nd\ne\nf\n");
        assert_eq!(stages(&changes), [(HunkKind::Changed, Stage::Unstaged)]);
        assert_eq!(changes.unstaged.len(), 0);
    }

    #[test]
    fn a_side_that_is_not_text_gives_none() {
        let binary = Some(Side {
            oid: oid(),
            text: None,
        });
        let text = Rope::from_str("a\n");
        let head_binary = Base {
            head: binary.clone(),
            index: Some(side("a\n")),
        };
        assert!(Changes::compute(&head_binary, &text, 0).is_none());
        let index_binary = Base {
            head: None,
            index: binary,
        };
        assert!(Changes::compute(&index_binary, &text, 0).is_none());
        let only_head = Base {
            head: Some(side("a\n")),
            index: Some(Side {
                oid: oid(),
                text: None,
            }),
        };
        assert!(Changes::compute(&only_head, &text, 0).is_some());
    }

    fn edited(text: &str, from: usize, to: usize, insert: &str) -> (Rope, Rope, ChangeSet) {
        let before = Rope::from_str(text);
        let changes = ChangeSet::from_edits(
            before.len_chars(),
            vec![Edit::replace(from, to, insert.to_owned())],
        )
        .unwrap_or_else(|err| panic!("{err}"));
        let mut after = before.clone();
        changes
            .apply(&mut after)
            .unwrap_or_else(|err| panic!("{err}"));
        (before, after, changes)
    }

    fn mapped(head: &str, text: &str, from: usize, to: usize, insert: &str) -> Vec<Hunk> {
        let mut changes = compute(Some(head), Some(head), text);
        let (before, after, set) = edited(text, from, to, insert);
        changes.map(&set, &before, &after);
        changes.hunks
    }

    fn spans(hunks: &[Hunk]) -> Vec<(Range<usize>, Range<usize>, HunkKind)> {
        hunks
            .iter()
            .map(|hunk| (hunk.base.clone(), hunk.current.clone(), hunk.kind))
            .collect()
    }

    #[test]
    fn lines_inserted_or_removed_before_a_hunk_shift_it_and_next_to_it_join_it() {
        let text = "a\nb\nc\nD\ne\nf\n";
        assert_eq!(
            spans(&mapped(HEAD, text, 0, 0, "x\ny\n")),
            [
                (0..0, 0..2, HunkKind::Added),
                (3..4, 5..6, HunkKind::Changed)
            ]
        );
        assert_eq!(
            spans(&mapped(HEAD, text, 2, 4, "")),
            [
                (1..2, 1..1, HunkKind::Deleted),
                (3..4, 2..3, HunkKind::Changed)
            ]
        );
        let next = mapped(HEAD, text, 8, 8, "z");
        assert_eq!(spans(&next), [(3..5, 3..5, HunkKind::Changed)]);
        assert_eq!(next[0].stage, Stage::Unstaged);
        assert_eq!(
            spans(&mapped(HEAD, text, 12, 12, "z")),
            [
                (3..4, 3..4, HunkKind::Changed),
                (6..6, 6..7, HunkKind::Added)
            ]
        );
    }

    #[test]
    fn an_edit_inside_a_hunk_keeps_it_and_one_after_leaves_it() {
        let text = "a\nb\nc\nD\ne\nf\n";
        assert_eq!(
            spans(&mapped(HEAD, text, 6, 7, "DD")),
            [(3..4, 3..4, HunkKind::Changed)]
        );
        assert_eq!(
            spans(&mapped(HEAD, text, 10, 11, "F")),
            [
                (3..4, 3..4, HunkKind::Changed),
                (5..6, 5..6, HunkKind::Changed)
            ]
        );
        let added = mapped(HEAD, "a\nb\nc\nx\nd\ne\nf\n", 6, 7, "xy");
        assert_eq!(spans(&added), [(3..3, 3..4, HunkKind::Added)]);
    }

    #[test]
    fn an_edit_joining_two_hunks_makes_one() {
        let text = "a\nB\nc\nD\ne\nf\n";
        assert_eq!(
            spans(&mapped(HEAD, text, 4, 5, "C")),
            [(1..4, 1..4, HunkKind::Changed)]
        );
        assert_eq!(
            spans(&mapped(HEAD, text, 2, 6, "")),
            [(1..4, 1..2, HunkKind::Changed)]
        );
    }

    fn git_lines(text: &Rope) -> Vec<String> {
        text.lines()
            .take(diff::line_count(text.slice(..)))
            .map(|line| line.to_string())
            .collect()
    }

    proptest! {
        #[test]
        fn lines_outside_the_mapped_hunks_are_the_base(
            head in proptest::collection::vec("[ab]{0,2}", 0..12),
            text in proptest::collection::vec("[ab]{0,2}", 0..12),
            edits in proptest::collection::vec((0usize..40, 0usize..8, "[ab\\n]{0,6}"), 1..4),
        ) {
            let head = head.iter().map(|line| line.clone() + "\n").collect::<String>();
            let mut text = text.iter().map(|line| line.clone() + "\n").collect::<String>();
            let mut changes = compute(Some(&head), Some(&head), &text);
            for (from, len, insert) in edits {
                let chars = text.chars().count();
                let from = from.min(chars);
                let to = (from + len).min(chars);
                let (before, after, set) = edited(&text, from, to, &insert);
                changes.map(&set, &before, &after);
                text = after.to_string();
            }
            let head_lines = git_lines(&Rope::from_str(&head));
            let text_lines = git_lines(&Rope::from_str(&text));
            let mut rebuilt = Vec::new();
            let (mut at, mut end) = (0, 0);
            for hunk in &changes.hunks {
                prop_assert!(hunk.base.start >= at && hunk.current.start >= end);
                prop_assert!(hunk.base.end <= head_lines.len());
                prop_assert!(hunk.current.end <= text_lines.len());
                rebuilt.extend_from_slice(&head_lines[at..hunk.base.start]);
                rebuilt.extend_from_slice(&text_lines[hunk.current.clone()]);
                at = hunk.base.end;
                end = hunk.current.end;
            }
            rebuilt.extend_from_slice(&head_lines[at.min(head_lines.len())..]);
            prop_assert_eq!(rebuilt, text_lines);
        }
    }
}
