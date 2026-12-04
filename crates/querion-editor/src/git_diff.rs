use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use querion_core::diff::{self, LineHunk};
use querion_core::{
    ChangeSet, Edit, Operation, Range as TextRange, Rope, RopeSlice, Selection, Transaction,
};

use std::collections::HashMap;

use querion_syntax::{Grammar, Syntax, Tree};

use crate::command::{Command, Context, Scope};
use crate::cursor;
use crate::document::{Document, DocumentId, Encoding, WHOLE_FILE_LIMIT};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::git::{Base, IndexWrite};
use crate::jump::jumping;
use crate::markup::{Role, RoleSpan};
use crate::mode::Mode;
use crate::request::Request;
use crate::rows::{Block, BlockSource, VirtualRow};
use crate::view::{View, ViewId};

pub(crate) const BUILTIN: [Command; 9] = [
    Command {
        name: "goto_next_change",
        doc: "Move each cursor to the start of the next changed hunk, or count hunks on.",
        run: goto_next_change,
        scope: Scope::Text,
    },
    Command {
        name: "goto_prev_change",
        doc: "Move each cursor to the start of the previous changed hunk, or count hunks back.",
        run: goto_prev_change,
        scope: Scope::Text,
    },
    Command {
        name: "goto_first_change",
        doc: "Move the cursor to the start of the first changed hunk.",
        run: goto_first_change,
        scope: Scope::Text,
    },
    Command {
        name: "goto_last_change",
        doc: "Move the cursor to the start of the last changed hunk.",
        run: goto_last_change,
        scope: Scope::Text,
    },
    Command {
        name: "git_select_hunk",
        doc: "Select the lines of the changed hunks each selection touches.",
        run: git_select_hunk,
        scope: Scope::Text,
    },
    Command {
        name: "git_revert_hunk",
        doc: "Revert the changed hunks the selections touch: unstaged lines to the index, a fully staged hunk to HEAD.",
        run: git_revert_hunk,
        scope: Scope::Text,
    },
    Command {
        name: "git_stage_hunk",
        doc: "Stage the changed hunks the selections touch, as the editor shows them.",
        run: git_stage_hunk,
        scope: Scope::Text,
    },
    Command {
        name: "git_unstage_hunk",
        doc: "Unstage the changed hunks the selections touch: their staged lines back to HEAD.",
        run: git_unstage_hunk,
        scope: Scope::Text,
    },
    Command {
        name: "git_diff_toggle",
        doc: "Show or hide the file's changes in the view: the lines at HEAD above each change, changed words marked.",
        run: git_diff_toggle,
        scope: Scope::Text,
    },
];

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

/// What a background of the inline changes covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiffMark {
    /// A line of the base shown above its hunk.
    Old,
    /// A line of an added or changed hunk.
    New,
    /// Changed words of an old line.
    OldWord,
    /// Changed words of a new line.
    NewWord,
}

/// A changed hunk with this many old and new lines or fewer, as many of
/// each, gets its changed words marked.
pub const WORD_DIFF_LINES: usize = 50;

/// The changed words of a hunk whose old and new lines pair one to one:
/// for each pair, runs of chars of the line without its break.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Words {
    pub old: Vec<Vec<Range<usize>>>,
    pub new: Vec<Vec<Range<usize>>>,
}

/// Lines `base` at `HEAD` that are lines `current` of the text now.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hunk {
    pub base: Range<usize>,
    pub current: Range<usize>,
    pub kind: HunkKind,
    pub stage: Stage,
    /// For a changed hunk of up to `WORD_DIFF_LINES` lines on both
    /// sides, as many; dropped once an edit touches the hunk.
    pub words: Option<Arc<Words>>,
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
            words: None,
        }
    }

    /// The hunk with its changed words, when it pairs its lines.
    fn with_words(mut self, head: &Rope, text: &Rope, deadline: Instant) -> Self {
        let lines = self.base.len();
        if self.kind != HunkKind::Changed || lines != self.current.len() || lines > WORD_DIFF_LINES
        {
            return self;
        }
        let (mut old, mut new) = (Vec::with_capacity(lines), Vec::with_capacity(lines));
        for (a, b) in self.base.clone().zip(self.current.clone()) {
            let (removed, inserted) =
                diff::words(&line_text(head, a), &line_text(text, b), deadline);
            old.push(removed);
            new.push(inserted);
        }
        self.words = Some(Arc::new(Words { old, new }));
        self
    }
}

/// Line `line` of `text` without its line break.
pub(crate) fn line_text(text: &Rope, line: usize) -> String {
    let mut line = text.line(line).to_string();
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
    line
}

/// What a view shows a document's inline changes against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChangesBase {
    Head,
    Index,
}

impl ChangesBase {
    const fn slot(self) -> usize {
        match self {
            Self::Head => 0,
            Self::Index => 1,
        }
    }

    /// The base's text: the file at `HEAD` or in the index.
    fn text(self, base: &Base) -> Option<&Rope> {
        match self {
            Self::Head => base.head_text(),
            Self::Index => base.index_text().map(|(text, _)| text),
        }
    }
}

/// A hunk's lines in the text it is against and in the text now.
trait Lines {
    fn base(&self) -> &Range<usize>;
    fn current(&self) -> &Range<usize>;
}

impl Lines for LineHunk {
    fn base(&self) -> &Range<usize> {
        &self.base
    }

    fn current(&self) -> &Range<usize> {
        &self.current
    }
}

impl Lines for Hunk {
    fn base(&self) -> &Range<usize> {
        &self.base
    }

    fn current(&self) -> &Range<usize> {
        &self.current
    }
}

/// The hunks of sorted `hunks` on `lines`: those with a line in it, and
/// deletions on one of its line boundaries, its end included.
fn hunks_on(hunks: &[Hunk], lines: Range<usize>) -> &[Hunk] {
    let first = hunks.partition_point(|hunk| {
        hunk.current.end < lines.start
            || (hunk.current.end == lines.start && !hunk.current.is_empty())
    });
    let end = first
        + hunks[first..].partition_point(|hunk| {
            hunk.current.start < lines.end
                || (hunk.current.start == lines.end && hunk.current.is_empty())
        });
    &hunks[first..end]
}

/// A document's changed lines against its base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    /// Against `HEAD`, sorted.
    pub hunks: Vec<Hunk>,
    /// Against the index, sorted, all unstaged, words against the index
    /// text; `hunks` when the index and `HEAD` are the same blob, empty
    /// without an index side.
    pub unstaged: Vec<Hunk>,
    /// The index against `HEAD`, sorted; empty when they are the same
    /// blob and without an index side. Edits leave it as it is.
    pub staged: Vec<LineHunk>,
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
        hunks_on(&self.hunks, lines)
    }

    /// The hunks against `base`.
    #[must_use]
    pub fn shown(&self, base: ChangesBase) -> &[Hunk] {
        match base {
            ChangesBase::Head => &self.hunks,
            ChangesBase::Index => &self.unstaged,
        }
    }

    /// The hunks against `base` on `lines`, as `hunks_in`.
    #[must_use]
    pub fn shown_in(&self, base: ChangesBase, lines: Range<usize>) -> &[Hunk] {
        hunks_on(self.shown(base), lines)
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
        let deadline = Instant::now() + diff::DIFF_DEADLINE;
        let to_head = diff::lines(&head, text);
        let Some(index) = base.index.as_ref().and_then(|side| side.text.as_ref()) else {
            let hunks = to_head
                .into_iter()
                .map(|hunk| {
                    Hunk::new(hunk.base, hunk.current, Stage::Unstaged)
                        .with_words(&head, text, deadline)
                })
                .collect();
            return Some(Self {
                hunks,
                unstaged: Vec::new(),
                staged: Vec::new(),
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
        let text_blocks = Blocks::of_text(
            text.len_lines(),
            &pairs(&to_head, |hunk| (&hunk.current, &hunk.base)),
            &unstaged,
            &staged,
        );
        let head_blocks = Blocks::of_head(
            head.len_lines(),
            &pairs(&to_head, |hunk| (&hunk.base, &hunk.current)),
            &staged,
            &unstaged,
        );
        let hunks: Vec<Hunk> = to_head
            .into_iter()
            .map(|hunk| {
                let stage = if text_blocks
                    .members(&unstaged, |unstaged| &unstaged.current, &hunk.current)
                    .is_empty()
                {
                    Stage::Staged
                } else if head_blocks
                    .members(&staged, |staged| &staged.base, &hunk.base)
                    .is_empty()
                {
                    Stage::Unstaged
                } else {
                    Stage::Partly
                };
                Hunk::new(hunk.base, hunk.current, stage).with_words(&head, text, deadline)
            })
            .collect();
        let unstaged = if unchanged {
            hunks.clone()
        } else {
            unstaged
                .into_iter()
                .map(|hunk| {
                    Hunk::new(hunk.base, hunk.current, Stage::Unstaged)
                        .with_words(index, text, deadline)
                })
                .collect()
        };
        Some(Self {
            hunks,
            unstaged,
            staged,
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
        self.hunks = map_hunks(&self.hunks, &edits, last);
        self.unstaged = map_hunks(&self.unstaged, &edits, last);
    }
}

/// Sorted `hunks` moved through `edits` as `Changes::map` moves them.
fn map_hunks(hunks: &[Hunk], edits: &[LineEdit], last: usize) -> Vec<Hunk> {
    let spans: Vec<Span> = hunks
        .iter()
        .map(|hunk| Span {
            base: hunk.base.clone(),
            current: hunk.current.clone(),
        })
        .collect();
    map_spans(&spans, edits, last)
        .into_iter()
        .map(|group| match (group.edited, group.members.start) {
            (false, member) => Hunk {
                base: group.base,
                current: group.current,
                ..hunks[member].clone()
            },
            (true, _) => Hunk::new(group.base, group.current, Stage::Unstaged),
        })
        .collect()
}

/// Whether every side present has text. A base without sides, which
/// only a file a commit added has, diffs against an empty text.
fn diffable(base: &Base) -> bool {
    base.head.as_ref().is_none_or(|side| side.text.is_some())
        && (base.head.is_some() || base.index.as_ref().is_none_or(|side| side.text.is_some()))
}

/// Lines of one text, then the lines of another that replace them.
type Pair = (Range<usize>, Range<usize>);

fn pairs<T>(items: &[T], of: impl Fn(&T) -> (&Range<usize>, &Range<usize>)) -> Vec<Pair> {
    items
        .iter()
        .map(|item| {
            let (from, to) = of(item);
            (from.clone(), to.clone())
        })
        .collect()
}

/// Maps lines no pair of sorted `pairs` changes, asked in rising order.
struct LineMap<'a> {
    pairs: &'a [Pair],
    next: usize,
    delta: isize,
}

impl<'a> LineMap<'a> {
    const fn new(pairs: &'a [Pair]) -> Self {
        Self {
            pairs,
            next: 0,
            delta: 0,
        }
    }

    fn map(&mut self, line: usize) -> Option<usize> {
        while let Some((from, to)) = self.pairs.get(self.next)
            && from.end <= line
        {
            self.delta += delta(from, to);
            self.next += 1;
        }
        match self.pairs.get(self.next) {
            Some((from, _)) if from.contains(&line) => None,
            _ => Some(moved(line, self.delta)),
        }
    }
}

/// The lines of a text cut at its anchors: lines that its diffs to two
/// other texts and the diff between those leave unchanged and map
/// alike. Diffs between different texts can align one edit at
/// different repeated lines, so its ranges in two of them need not
/// touch; between two anchors the three texts correspond, so a block
/// holds the edit in all three.
struct Blocks {
    anchors: Vec<usize>,
}

impl Blocks {
    fn new(lines: usize, to_x: &[Pair], to_y: &[Pair], x_to_y: &[Pair]) -> Self {
        let (mut x, mut y, mut xy) = (LineMap::new(to_x), LineMap::new(to_y), LineMap::new(x_to_y));
        let anchors = (0..lines)
            .filter(|&line| match (x.map(line), y.map(line)) {
                (Some(at_x), Some(at_y)) => xy.map(at_x) == Some(at_y),
                _ => false,
            })
            .collect();
        Self { anchors }
    }

    /// Blocks of the text's `lines` lines, `to_head` its hunks as text
    /// lines then `HEAD` lines.
    fn of_text(
        lines: usize,
        to_head: &[Pair],
        unstaged: &[impl Lines],
        staged: &[impl Lines],
    ) -> Self {
        Self::new(
            lines,
            to_head,
            &pairs(unstaged, |unstaged| (unstaged.current(), unstaged.base())),
            &pairs(staged, |staged| (staged.base(), staged.current())),
        )
    }

    /// Blocks of `HEAD`'s `lines` lines, `to_text` the hunks as `HEAD`
    /// lines then text lines.
    fn of_head(
        lines: usize,
        to_text: &[Pair],
        staged: &[impl Lines],
        unstaged: &[impl Lines],
    ) -> Self {
        Self::new(
            lines,
            to_text,
            &pairs(staged, |staged| (staged.base(), staged.current())),
            &pairs(unstaged, |unstaged| (unstaged.current(), unstaged.base())),
        )
    }

    fn of(&self, range: &Range<usize>) -> usize {
        self.anchors.partition_point(|&anchor| anchor < range.start)
    }

    /// The items of sorted `items` in the block of `range`.
    fn members<'a, T>(
        &self,
        items: &'a [T],
        lines: impl Fn(&T) -> &Range<usize>,
        range: &Range<usize>,
    ) -> &'a [T] {
        let block = self.of(range);
        let start = items.partition_point(|item| self.of(lines(item)) < block);
        let end = items.partition_point(|item| self.of(lines(item)) <= block);
        &items[start..end]
    }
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

/// Where each hunk starts, in chars, sorted and each once: its first
/// line, or for a deletion the line after it, the last line when it is
/// at the end.
fn hunk_starts(changes: &Changes, text: RopeSlice<'_>) -> Vec<usize> {
    let lines = diff::line_count(text);
    let mut starts: Vec<usize> = changes
        .hunks
        .iter()
        .map(|hunk| {
            let line = if hunk.current.is_empty() && hunk.current.start >= lines {
                lines.saturating_sub(1)
            } else {
                hunk.current.start
            };
            text.line_to_char(line.min(text.len_lines() - 1))
        })
        .collect();
    starts.sort_unstable();
    starts.dedup();
    starts
}

/// The lines `range` covers; one ending right after a line break ends
/// on its line.
fn range_lines(text: RopeSlice<'_>, range: TextRange) -> Range<usize> {
    let first = cursor::line_of(text, range.from());
    let last = if range.to() > range.from() {
        cursor::line_of(text, range.to() - 1)
    } else {
        first
    };
    first..last + 1
}

/// The focused document's changes, or the message to show without them.
fn focused_changes<'a>(ctx: &'a Context<'_>) -> Result<&'a Changes, &'static str> {
    ctx.document().git_changes().ok_or("not a git file")
}

/// Moves each range to the hunk start `pick` gives for its cursor, as a
/// motion; `missing` is the message when no range has one.
fn goto_hunk(
    ctx: &mut Context<'_>,
    missing: &'static str,
    pick: impl Fn(&[usize], usize) -> Option<usize>,
) -> Result<(), EditorError> {
    let starts = match focused_changes(ctx) {
        Ok(changes) => hunk_starts(changes, ctx.text().slice(..)),
        Err(message) => {
            ctx.editor_mut().set_message(message);
            return Ok(());
        }
    };
    let mode = ctx.mode();
    let text = ctx.text().slice(..);
    let mut moved = false;
    let selection = ctx.selection().transform(|range| {
        let Some(pos) = pick(&starts, cursor::cursor_position(text, range)) else {
            return range;
        };
        moved = true;
        match mode {
            Mode::Select => cursor::extend(text, range, cursor::clamp(text, pos, mode)),
            Mode::Normal | Mode::Insert => cursor::place(text, pos, mode),
        }
    });
    if !moved {
        ctx.editor_mut().set_message(missing);
        return Ok(());
    }
    ctx.set_selection(selection)
}

fn goto_next_change(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let count = ctx.count();
    jumping(ctx, |ctx| {
        goto_hunk(ctx, "no next change", |starts, pos| {
            let first = starts.partition_point(|&start| start <= pos);
            (first < starts.len()).then(|| starts[(first + count - 1).min(starts.len() - 1)])
        })
    })
}

fn goto_prev_change(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let count = ctx.count();
    jumping(ctx, |ctx| {
        goto_hunk(ctx, "no previous change", |starts, pos| {
            let before = starts.partition_point(|&start| start < pos);
            (before > 0).then(|| starts[before - count.min(before)])
        })
    })
}

fn goto_first_change(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    jumping(ctx, |ctx| {
        goto_hunk(ctx, "no changes", |starts, _| starts.first().copied())
    })
}

fn goto_last_change(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    jumping(ctx, |ctx| {
        goto_hunk(ctx, "no changes", |starts, _| starts.last().copied())
    })
}

/// Each range becomes the whole lines of the hunks it touches, one range
/// a hunk; a range touching only deletions stays.
fn git_select_hunk(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let changes = match focused_changes(ctx) {
        Ok(changes) => changes,
        Err(message) => {
            ctx.editor_mut().set_message(message);
            return Ok(());
        }
    };
    let text = ctx.text().slice(..);
    let selection = ctx.selection();
    let mut ranges = Vec::new();
    let mut primary = 0;
    let mut found = false;
    for (idx, &range) in selection.iter().enumerate() {
        if idx == selection.primary_index() {
            primary = ranges.len();
        }
        let hunks = changes.hunks_in(range_lines(text, range));
        found |= !hunks.is_empty();
        let before = ranges.len();
        ranges.extend(
            hunks
                .iter()
                .filter(|hunk| !hunk.current.is_empty())
                .map(|hunk| {
                    TextRange::new(
                        text.line_to_char(hunk.current.start),
                        text.line_to_char(hunk.current.end),
                    )
                }),
        );
        if ranges.len() == before {
            ranges.push(range);
        }
    }
    if !found {
        ctx.editor_mut().set_message("no change here");
        return Ok(());
    }
    match Selection::new(ranges, primary) {
        Ok(selection) => ctx.set_selection(selection),
        Err(_) => Ok(()),
    }
}

/// The hunks the ranges of `selection` touch, each once, in the order
/// first touched.
fn touched_hunks<'a>(
    changes: &'a Changes,
    text: RopeSlice<'_>,
    selection: &Selection,
) -> Vec<&'a Hunk> {
    let mut touched: Vec<&Hunk> = Vec::new();
    for &range in selection {
        for hunk in changes.hunks_in(range_lines(text, range)) {
            if !touched.iter().any(|seen| std::ptr::eq(*seen, hunk)) {
                touched.push(hunk);
            }
        }
    }
    touched
}

/// Lines `current` of the text replaced by lines `base` of `source`.
struct Revert<'a> {
    current: Range<usize>,
    source: Option<&'a Rope>,
    base: Range<usize>,
}

/// What reverting `hunks` replaces, sorted and disjoint: the unstaged
/// lines of a hunk that has some, by the index text; a fully staged one,
/// or any without an index side, by the `HEAD` text.
fn reverts<'a>(
    changes: &Changes,
    base: &'a Base,
    lines: usize,
    hunks: &[&Hunk],
) -> Vec<Revert<'a>> {
    let index = base.index_text().map(|(text, _)| text);
    let head = base.head_text();
    let blocks = Blocks::of_text(
        lines,
        &pairs(&changes.hunks, |hunk| (&hunk.current, &hunk.base)),
        &changes.unstaged,
        &changes.staged,
    );
    let mut reverts: Vec<Revert<'a>> = Vec::new();
    for hunk in hunks {
        match index.filter(|_| hunk.stage != Stage::Staged) {
            Some(index) => reverts.extend(
                blocks
                    .members(
                        &changes.unstaged,
                        |unstaged| &unstaged.current,
                        &hunk.current,
                    )
                    .iter()
                    .map(|unstaged| Revert {
                        current: unstaged.current.clone(),
                        source: Some(index),
                        base: unstaged.base.clone(),
                    }),
            ),
            None => reverts.push(Revert {
                current: hunk.current.clone(),
                source: head,
                base: hunk.base.clone(),
            }),
        }
    }
    reverts.sort_by_key(|revert| (revert.current.start, revert.current.end));
    let mut disjoint: Vec<Revert<'a>> = Vec::with_capacity(reverts.len());
    for revert in reverts {
        let overlaps = disjoint.last().is_some_and(|last| {
            revert.current.start < last.current.end
                || (revert.current.start == last.current.start
                    && (revert.current.is_empty() || last.current.is_empty()))
        });
        if !overlaps {
            disjoint.push(revert);
        }
    }
    disjoint
}

/// Reverts the hunks the selections touch in one undo step; each
/// reverted span is selected after.
fn git_revert_hunk(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.check_writable()?;
    let doc = ctx.document();
    let (Some(changes), Some(base)) = (doc.git_changes(), doc.git_base()) else {
        ctx.editor_mut().set_message("not a git file");
        return Ok(());
    };
    let text = doc.text().slice(..);
    let touched = touched_hunks(changes, text, ctx.selection());
    if touched.is_empty() {
        ctx.editor_mut().set_message("no change here");
        return Ok(());
    }
    let count = touched.len();
    let reverts = reverts(changes, base, text.len_lines(), &touched);
    if reverts.is_empty() {
        ctx.editor_mut().set_message("no change here");
        return Ok(());
    }
    let mut edits = Vec::with_capacity(reverts.len());
    let mut spans = Vec::with_capacity(reverts.len());
    let mut shift = 0isize;
    for revert in &reverts {
        let from = text.line_to_char(revert.current.start);
        let to = text.line_to_char(revert.current.end);
        let insert = revert.source.map_or_else(String::new, |source| {
            source
                .slice(source.line_to_char(revert.base.start)..source.line_to_char(revert.base.end))
                .to_string()
        });
        let len = insert.chars().count();
        let start = from.saturating_add_signed(shift);
        spans.push(start..start + len);
        shift += len.cast_signed() - (to - from).cast_signed();
        edits.push(Edit::replace(from, to, insert));
    }
    let changeset = ChangeSet::from_edits(text.len_chars(), edits)?;
    let selected: Vec<TextRange> = spans
        .iter()
        .map(|span| TextRange::new(span.start, span.end))
        .collect();
    let mut tx = Transaction::new(changeset);
    if let Ok(selection) = Selection::new(selected, 0) {
        tx = tx.with_selection(selection);
    }
    ctx.apply(&tx)?;
    let mode = ctx.mode();
    if mode != Mode::Insert {
        let text = ctx.text().slice(..);
        let settled = ctx.selection().transform(|range| {
            if range.is_empty() {
                cursor::place(text, range.from(), mode)
            } else {
                range
            }
        });
        ctx.set_selection(settled)?;
    }
    let noun = if count == 1 { "change" } else { "changes" };
    ctx.editor_mut()
        .set_message(format!("reverted {count} {noun}"));
    Ok(())
}

/// Lines of a target text, then the lines of a source text that take
/// their place.
type Splice = (Range<usize>, Range<usize>);

/// `target` with the lines of each of `splices` replaced by its lines of
/// `source`; one overlapping an earlier one is skipped.
fn splice(target: &Rope, source: &Rope, mut splices: Vec<Splice>) -> Rope {
    splices.sort_by_key(|(lines, _)| (lines.start, lines.end));
    splices.dedup();
    let mut out = String::with_capacity(target.len_bytes());
    let push = |out: &mut String, text: &Rope, lines: Range<usize>| {
        let end = lines.end.min(text.len_lines());
        let start = lines.start.min(end);
        for chunk in text
            .slice(text.line_to_char(start)..text.line_to_char(end))
            .chunks()
        {
            out.push_str(chunk);
        }
    };
    let mut at = 0;
    for (lines, from) in splices {
        if lines.start < at {
            continue;
        }
        push(&mut out, target, at..lines.start);
        push(&mut out, source, from);
        at = lines.end;
    }
    push(&mut out, target, at..target.len_lines());
    Rope::from_str(&out)
}

/// `target` spliced by every hunk's splices, and how many hunks had
/// any; `None` when none had.
fn spliced(target: &Rope, source: &Rope, by_hunk: &[Vec<Splice>]) -> Option<(Rope, usize)> {
    let count = by_hunk.iter().filter(|splices| !splices.is_empty()).count();
    (count > 0).then(|| (splice(target, source, by_hunk.concat()), count))
}

/// The index text after staging `hunks` of `changes`, `text`'s changes
/// against `base`: the index text, or the `HEAD` text without an index
/// side, with the hunks' unstaged lines as `text` has them; and how
/// many of the hunks had unstaged lines. `None` when none had, or when
/// the index side is not text.
#[must_use]
pub fn stage_text(
    base: &Base,
    changes: &Changes,
    text: &Rope,
    hunks: &[&Hunk],
) -> Option<(Rope, usize)> {
    if base.index.is_none() {
        let head = base.head_text().cloned().unwrap_or_default();
        let by_hunk: Vec<Vec<Splice>> = hunks
            .iter()
            .map(|hunk| vec![(hunk.base.clone(), hunk.current.clone())])
            .collect();
        return spliced(&head, text, &by_hunk);
    }
    let (index, _) = base.index_text()?;
    let blocks = Blocks::of_text(
        text.len_lines(),
        &pairs(&changes.hunks, |hunk| (&hunk.current, &hunk.base)),
        &changes.unstaged,
        &changes.staged,
    );
    let by_hunk: Vec<Vec<Splice>> = hunks
        .iter()
        .map(|hunk| {
            blocks
                .members(
                    &changes.unstaged,
                    |unstaged| &unstaged.current,
                    &hunk.current,
                )
                .iter()
                .map(|unstaged| (unstaged.base.clone(), unstaged.current.clone()))
                .collect()
        })
        .collect();
    spliced(index, text, &by_hunk)
}

/// The index text after unstaging `hunks` of `changes`: the index text
/// with the staged lines on the hunks' `HEAD` lines back as `HEAD` has
/// them; and how many of the hunks had staged lines. `None` when none
/// had, or without index text.
#[must_use]
pub fn unstage_text(base: &Base, changes: &Changes, hunks: &[&Hunk]) -> Option<(Rope, usize)> {
    let (index, _) = base.index_text()?;
    let head = base.head_text().cloned().unwrap_or_default();
    let blocks = Blocks::of_head(
        head.len_lines(),
        &pairs(&changes.hunks, |hunk| (&hunk.base, &hunk.current)),
        &changes.staged,
        &changes.unstaged,
    );
    let by_hunk: Vec<Vec<Splice>> = hunks
        .iter()
        .map(|hunk| {
            blocks
                .members(&changes.staged, |staged| &staged.base, &hunk.base)
                .iter()
                .map(|staged| (staged.current.clone(), staged.base.clone()))
                .collect()
        })
        .collect();
    spliced(index, &head, &by_hunk)
}

/// `text` as the file would hold it: with the byte order mark of
/// `encoding`, line breaks as they are.
pub(crate) fn file_bytes(text: &Rope, encoding: Encoding) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len_bytes() + 3);
    if encoding == Encoding::Utf8Bom {
        bytes.extend_from_slice("\u{feff}".as_bytes());
    }
    for chunk in text.chunks() {
        bytes.extend_from_slice(chunk.as_bytes());
    }
    bytes
}

fn git_stage_hunk(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    write_index(ctx, false)
}

fn git_unstage_hunk(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    write_index(ctx, true)
}

/// Asks to write the index entry that stages, or unstages, the hunks the
/// selections touch; the message comes once it is written.
fn write_index(ctx: &mut Context<'_>, unstage: bool) -> Result<(), EditorError> {
    ctx.check_writable()?;
    let document = ctx.view().document();
    let doc = ctx.document();
    let (Some(changes), Some(base), Some(path)) = (doc.git_changes(), doc.git_base(), doc.path())
    else {
        ctx.editor_mut().set_message("not a git file");
        return Ok(());
    };
    let touched = touched_hunks(changes, doc.text().slice(..), ctx.selection());
    if touched.is_empty() {
        ctx.editor_mut().set_message("no change here");
        return Ok(());
    }
    let built = if unstage {
        unstage_text(base, changes, &touched)
    } else if base.index.as_ref().is_some_and(|side| side.text.is_none()) {
        ctx.editor_mut()
            .set_message("cannot stage: the staged file is not text");
        return Ok(());
    } else {
        stage_text(base, changes, doc.text(), &touched)
    };
    let Some((index, count)) = built else {
        ctx.editor_mut().set_message(if unstage {
            "nothing to unstage"
        } else {
            "nothing to stage"
        });
        return Ok(());
    };
    let write = if unstage && base.head.is_none() && index.len_chars() == 0 {
        IndexWrite::Remove
    } else {
        IndexWrite::Blob(file_bytes(&index, doc.encoding()))
    };
    let request = Request::GitWriteIndex {
        document,
        path: path.to_path_buf(),
        base: base.clone(),
        write,
        unstage,
        count,
    };
    ctx.editor_mut().request(request);
    Ok(())
}

/// Shows or hides the changes of the focused view's document.
fn git_diff_toggle(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.document().git_changes().is_none() {
        ctx.editor_mut().set_message("not a git file");
        return Ok(());
    }
    let view = ctx.view_id();
    let shown = ctx.editor_mut().toggle_changes(view)?;
    ctx.editor_mut().set_message(if shown {
        "changes shown"
    } else {
        "changes hidden"
    });
    Ok(())
}

/// A base text's syntax for the old lines of the inline changes.
#[derive(Debug, Clone)]
pub(crate) struct BaseSyntax {
    /// The base generation it was asked for at.
    pub(crate) generation: u64,
    pub(crate) syntax: Syntax,
}

/// What a hunk's old rows are built from, besides the base text.
type OldKey = (Range<usize>, bool, bool);

/// A document's old rows by hunk, kept while its changes and the base
/// tree stay, so an edit moving the hunks builds only the hunks it
/// touched.
#[derive(Debug, Clone, Default)]
pub(crate) struct OldRows {
    /// The changes serial and base syntax serial the rows are for.
    key: (u64, u64),
    rows: HashMap<OldKey, Vec<VirtualRow>>,
}

/// The old lines of one base of a document's inline changes.
#[derive(Debug, Clone, Default)]
pub(crate) struct OldSide {
    /// Once a view showed the changes against this base.
    pub(crate) syntax: Option<BaseSyntax>,
    /// Raised whenever `syntax` or its tree changes.
    pub(crate) serial: u64,
    pub(crate) rows: OldRows,
}

/// What a view's change blocks were built from: the changes serial, the
/// document version, the base syntax serial and the base.
pub(crate) type ChangesKey = (u64, u64, u64, ChangesBase);

/// The blocks of the old lines of `hunks`: for each hunk with lines in
/// the base, those lines above its first current line, or for a
/// deletion above the line after it.
fn change_blocks(
    hunks: &[Hunk],
    head: &Rope,
    syntax: Option<&Syntax>,
    cache: &mut OldRows,
    key: (u64, u64),
) -> Vec<Block> {
    let mut kept = if cache.key == key {
        std::mem::take(&mut cache.rows)
    } else {
        HashMap::new()
    };
    let mut rows = HashMap::new();
    let mut blocks = Vec::new();
    for hunk in hunks.iter().filter(|hunk| !hunk.base.is_empty()) {
        let staged = hunk.stage == Stage::Staged;
        let id = (hunk.base.clone(), hunk.words.is_some(), staged);
        let old = kept
            .remove(&id)
            .unwrap_or_else(|| old_rows(hunk, head, syntax));
        blocks.push(Block {
            line: hunk.current.start,
            rows: old.clone(),
        });
        rows.insert(id, old);
    }
    *cache = OldRows { key, rows };
    blocks
}

/// The hunk's lines of the base `head` as rows: highlighted by `syntax`, on the
/// old lines' background, changed words marked.
fn old_rows(hunk: &Hunk, head: &Rope, syntax: Option<&Syntax>) -> Vec<VirtualRow> {
    let staged = hunk.stage == Stage::Staged;
    let base = hunk.base.start.min(head.len_lines())..hunk.base.end.min(head.len_lines());
    let spans = syntax.map_or_else(Vec::new, |syntax| {
        crate::editor::highlight_lines(syntax, head, base.clone())
    });
    let mut next = 0;
    base.clone()
        .enumerate()
        .map(|(n, line)| {
            let text = line_text(head, line);
            let start = head.line_to_byte(line);
            let end = start + text.len();
            while spans.get(next).is_some_and(|span| span.bytes.end <= start) {
                next += 1;
            }
            let spans = spans[next..]
                .iter()
                .take_while(|span| span.bytes.start < end)
                .filter_map(|span| {
                    let bytes =
                        span.bytes.start.max(start) - start..span.bytes.end.min(end) - start;
                    (!bytes.is_empty()).then(|| RoleSpan {
                        bytes,
                        role: Role::Syntax(span.highlight.name()),
                    })
                })
                .collect();
            let marks = hunk
                .words
                .as_ref()
                .and_then(|words| words.old.get(n))
                .map_or_default(|runs| {
                    runs.iter()
                        .map(|run| RoleSpan {
                            bytes: byte_of(&text, run.start)..byte_of(&text, run.end),
                            role: Role::Diff {
                                mark: DiffMark::OldWord,
                                staged,
                            },
                        })
                        .collect()
                });
            VirtualRow {
                text,
                spans,
                background: Some(Role::Diff {
                    mark: DiffMark::Old,
                    staged,
                }),
                marks,
                guides: Vec::new(),
            }
        })
        .collect()
}

/// The byte of `text` where char `char` starts, its length past the end.
fn byte_of(text: &str, char: usize) -> usize {
    text.char_indices()
        .nth(char)
        .map_or(text.len(), |(byte, _)| byte)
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
    /// Hides the changes of the view's document in it when they show,
    /// against either base, or else shows them against `HEAD`; true when
    /// they show now.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn toggle_changes(&mut self, view: ViewId) -> Result<bool, EditorError> {
        let v = self
            .views
            .get_mut(&view)
            .ok_or(EditorError::UnknownView(view))?;
        let shown = v.changes_shown.remove(&v.document).is_none();
        if shown {
            v.changes_shown.insert(v.document, ChangesBase::Head);
        }
        self.sync_change_blocks();
        Ok(shown)
    }

    /// Gives each view showing changes the blocks of its document's old
    /// lines against the view's base, built again when the changes, the
    /// text, the base or its tree moved, and clears them from views that
    /// stopped showing them.
    pub(crate) fn sync_change_blocks(&mut self) {
        let views: Vec<(ViewId, DocumentId)> = self
            .views
            .iter()
            .filter(|(_, v)| v.changes_shown() || v.changes_key.is_some())
            .map(|(&id, v)| (id, v.document))
            .collect();
        for (view, document) in views {
            let shown = self.views.get(&view).and_then(View::changes_base);
            if let Some(base) = shown {
                self.queue_base_parse(document, base);
            }
            let Some(doc) = self.documents.get_mut(&document) else {
                continue;
            };
            let git = &mut doc.git;
            let Some(v) = self.views.get_mut(&view) else {
                continue;
            };
            let Some(base) = shown else {
                v.changes_key = None;
                let _ = self.set_blocks(view, BlockSource::GitDiff, Vec::new());
                continue;
            };
            let side = &mut git.old[base.slot()];
            let key = (git.changes_serial, doc.version, side.serial, base);
            if v.changes_key == Some(key) {
                continue;
            }
            v.changes_key = Some(key);
            let text = git.base.as_ref().and_then(|kept| base.text(kept));
            let blocks = match (&git.changes, text) {
                (Some(changes), Some(text)) => {
                    let syntax = side
                        .syntax
                        .as_ref()
                        .filter(|kept| kept.generation == git.generation)
                        .map(|kept| &kept.syntax);
                    change_blocks(
                        changes.shown(base),
                        text,
                        syntax,
                        &mut side.rows,
                        (git.changes_serial, side.serial),
                    )
                }
                _ => Vec::new(),
            };
            let _ = self.set_blocks(view, BlockSource::GitDiff, blocks);
        }
    }

    /// Asks for the parse of the document's `side` text with its
    /// grammar, once per base generation; none without syntax or past
    /// the whole-file limit.
    fn queue_base_parse(&mut self, document: DocumentId, side: ChangesBase) {
        let Some(doc) = self.documents.get_mut(&document) else {
            return;
        };
        let git = &mut doc.git;
        let grammar = doc.syntax.as_ref().map(Syntax::grammar);
        let text = git
            .base
            .as_ref()
            .and_then(|base| side.text(base))
            .filter(|text| text.len_bytes() <= WHOLE_FILE_LIMIT);
        let old = &mut git.old[side.slot()];
        let (Some(grammar), Some(text)) = (grammar, text) else {
            if old.syntax.take().is_some() {
                old.serial += 1;
            }
            return;
        };
        let generation = git.generation;
        if old
            .syntax
            .as_ref()
            .is_some_and(|kept| kept.generation == generation && kept.syntax.grammar() == grammar)
        {
            return;
        }
        old.syntax = Some(BaseSyntax {
            generation,
            syntax: Syntax::new(grammar),
        });
        old.serial += 1;
        self.requests.push(Request::ParseBase {
            document,
            side,
            generation,
            grammar,
            text: text.clone(),
        });
    }

    /// The answer to `Request::ParseBase`; dropped unless the document's
    /// base is still at `generation` and its grammar `grammar`. True when
    /// taken.
    pub fn base_parse_result(
        &mut self,
        document: DocumentId,
        side: ChangesBase,
        generation: u64,
        grammar: Grammar,
        tree: Tree,
    ) -> bool {
        let Some(git) = self.documents.get_mut(&document).map(|doc| &mut doc.git) else {
            return false;
        };
        let current = git.generation;
        let old = &mut git.old[side.slot()];
        let Some(kept) = old.syntax.as_mut().filter(|kept| {
            kept.generation == generation
                && current == generation
                && kept.syntax.grammar() == grammar
        }) else {
            return false;
        };
        kept.syntax.set_tree(tree);
        old.serial += 1;
        true
    }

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
    use querion_core::Edit;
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
    fn an_edit_the_diffs_align_differently_keeps_its_stage() {
        let changes = compute(
            Some("a\na\nb\na\nc\n"),
            Some("a\na\nb\na\n"),
            "b\na\nb\nb\na\n",
        );
        assert_eq!(
            stages(&changes),
            [
                (HunkKind::Changed, Stage::Unstaged),
                (HunkKind::Added, Stage::Unstaged),
                (HunkKind::Deleted, Stage::Staged)
            ]
        );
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
    fn a_new_file_staged_then_edited_has_its_edits_against_the_index() {
        let changes = compute(None, Some("a\nb\nc\n"), "a\nB\nc\nx\n");
        assert_eq!(stages(&changes), [(HunkKind::Added, Stage::Partly)]);
        assert_eq!(
            spans(&changes.unstaged),
            [
                (1..2, 1..2, HunkKind::Changed),
                (3..3, 3..4, HunkKind::Added)
            ]
        );
        assert!(
            changes
                .unstaged
                .iter()
                .all(|hunk| hunk.stage == Stage::Unstaged)
        );
        assert!(changes.unstaged[0].words.is_some());
        assert_eq!(changes.shown(ChangesBase::Index), changes.unstaged);
        assert_eq!(changes.shown(ChangesBase::Head), changes.hunks);
        assert_eq!(
            spans(changes.shown_in(ChangesBase::Index, 3..4)),
            [(3..3, 3..4, HunkKind::Added)]
        );
    }

    #[test]
    fn with_the_index_at_head_the_hunks_against_it_are_the_hunks() {
        let changes = compute(Some(HEAD), Some(HEAD), "a\nB\nc\nd\nf\n");
        assert_eq!(changes.unstaged, changes.hunks);
    }

    fn mapped_unstaged(
        index: &str,
        text: &str,
        (from, to, insert): (usize, usize, &str),
    ) -> Vec<Hunk> {
        let mut changes = compute(Some(HEAD), Some(index), text);
        assert_ne!(changes.unstaged, changes.hunks);
        let (before, after, set) = edited(text, from, to, insert);
        changes.map(&set, &before, &after);
        changes.unstaged
    }

    #[test]
    fn an_edit_inside_a_hunk_against_the_index_keeps_it_without_words() {
        let index = "a\nb\nc\nd\ne\nF\n";
        let text = "a\nb\nc\nD\ne\nF\n";
        assert!(
            compute(Some(HEAD), Some(index), text).unstaged[0]
                .words
                .is_some()
        );
        let hunks = mapped_unstaged(index, text, (6, 7, "DD"));
        assert_eq!(spans(&hunks), [(3..4, 3..4, HunkKind::Changed)]);
        assert_eq!(hunks[0].words, None);
    }

    #[test]
    fn an_edit_joining_two_hunks_against_the_index_makes_one() {
        let index = "a\nb\nc\nd\ne\nF\n";
        let text = "a\nB\nc\nD\ne\nF\n";
        assert_eq!(
            spans(&mapped_unstaged(index, text, (4, 5, "C"))),
            [(1..4, 1..4, HunkKind::Changed)]
        );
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
