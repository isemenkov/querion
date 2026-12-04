//! Label jumps: two typed characters find their pairs in the visible
//! rows, each pair gets a label, typing a label goes there. Node labels:
//! each syntax node around the primary range gets a label, typing it
//! selects that node. Search labels: while `/` or `?` is typed, each
//! visible match gets a label, typing it accepts the search there. The
//! targets, their order and the labels are shared by every command that
//! labels places on screen.

use std::collections::{BTreeMap, VecDeque};

use querion_config::{Key, KeyCode, Modifiers};
use querion_core::grapheme::next_grapheme_boundary;
use querion_core::position::line_content_len;
use querion_core::search::{self as core_search, Query};
use querion_core::{Range, RopeSlice, Selection};

use crate::command::{Command, Context, Scope};
use crate::cursor;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::inlays::Inlays;
use crate::input::{KeyPress, char_argument, register_prefix};
use crate::jump::{Spot, Where};
use crate::keymap::Lookup;
use crate::mode::Mode;
use crate::prompt::PromptKind;
use crate::rows::{Top, ViewRow, ViewRows};
use crate::view::{View, ViewId};
use crate::wrap::{self, Measure};

pub(crate) const GOTO_LABEL: &str = "goto_label";

pub(crate) const BUILTIN: [Command; 1] = [Command {
    name: GOTO_LABEL,
    doc: "Jump to a place on screen: type its first two characters, then its label.",
    run: goto_label,
    scope: Scope::Text,
}];

/// A place a label can jump to: the chars of `range` in `view`, drawn on
/// screen row `row` of the view, `column` chars into that row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabelTarget {
    pub view: ViewId,
    pub range: Range,
    pub row: usize,
    pub column: usize,
}

/// Where distances to targets are measured from: the primary cursor's
/// view, screen row and column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabelOrigin {
    pub view: ViewId,
    pub row: usize,
    pub column: usize,
}

/// Targets in order of distance with the labels they get.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assigned {
    targets: Vec<LabelTarget>,
    auto: bool,
    labels: Vec<char>,
}

impl Assigned {
    /// Nearest first.
    #[must_use]
    pub fn targets(&self) -> &[LabelTarget] {
        &self.targets
    }

    /// Whether the nearest target is jumped to at once and gets no label,
    /// every other one fitting in the safe labels.
    #[must_use]
    pub const fn auto_jump(&self) -> bool {
        self.auto
    }

    /// The labels in use: the safe ones with an auto-jump, else all.
    #[must_use]
    pub fn labels(&self) -> &[char] {
        &self.labels
    }

    const fn first_labeled(&self) -> usize {
        if self.auto { 1 } else { 0 }
    }

    /// How many groups of labels it takes to label every target; one
    /// with an auto-jump.
    #[must_use]
    pub fn groups(&self) -> usize {
        let labeled = self.targets.len() - self.first_labeled().min(self.targets.len());
        if self.auto || self.labels.is_empty() {
            1
        } else {
            labeled.div_ceil(self.labels.len()).max(1)
        }
    }

    /// The label of the `index`th target while `group` is shown.
    #[must_use]
    pub fn label(&self, index: usize, group: usize) -> Option<char> {
        let at = index.checked_sub(self.first_labeled())?;
        if self.labels.is_empty() || index >= self.targets.len() {
            return None;
        }
        let n = self.labels.len();
        (at / n == group).then(|| self.labels[at % n])
    }

    /// The target `label` names while `group` is shown.
    #[must_use]
    pub fn find(&self, group: usize, label: char) -> Option<&LabelTarget> {
        self.targets.get(self.find_index(group, label)?)
    }

    fn find_index(&self, group: usize, label: char) -> Option<usize> {
        let at = self.labels.iter().position(|&c| c == label)?;
        let index = group
            .checked_mul(self.labels.len())?
            .checked_add(at)?
            .checked_add(self.first_labeled())?;
        (index < self.targets.len()).then_some(index)
    }

    /// `targets` labeled in their order from `labels`, in groups, with no
    /// auto-jump.
    fn in_order(targets: Vec<LabelTarget>, labels: &[char]) -> Self {
        Self {
            targets,
            auto: false,
            labels: labels.to_vec(),
        }
    }
}

/// `targets` ordered by distance from `origin`: those in its view first,
/// by screen rows, then by columns, then the other views'. The nearest
/// gets no label and is auto-jumped to when the rest fit in `safe`;
/// otherwise every target is labeled from `labels`, in groups.
#[must_use]
pub fn assign(
    mut targets: Vec<LabelTarget>,
    origin: LabelOrigin,
    labels: &[char],
    safe: &[char],
) -> Assigned {
    by_distance(&mut targets, origin);
    let auto = targets.len().saturating_sub(1) <= safe.len();
    let labels = if auto { safe } else { labels };
    Assigned {
        targets,
        auto,
        labels: labels.to_vec(),
    }
}

/// `targets` ordered by distance from `origin`, each labeled from
/// `labels` in that order while they last, with no auto-jump.
fn nearest(mut targets: Vec<LabelTarget>, origin: LabelOrigin, labels: &[char]) -> Assigned {
    by_distance(&mut targets, origin);
    Assigned::in_order(targets, labels)
}

/// Those in `origin`'s view first, by screen rows, then by columns, then
/// the other views'.
fn by_distance(targets: &mut [LabelTarget], origin: LabelOrigin) {
    targets.sort_unstable_by_key(|target| {
        let other = target.view != origin.view;
        (
            other,
            other.then_some(target.view),
            target.row.abs_diff(origin.row),
            target.column.abs_diff(origin.column),
            target.row,
            target.column,
        )
    });
}

/// What follows a target's first grapheme: a one-char grapheme or the
/// line's end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Second {
    Char(char),
    End,
}

impl Second {
    /// The pairs typing this as the second character reaches, so the
    /// preview groups pairs as the second key will.
    fn key(self) -> Self {
        match self {
            Self::Char(c) => Self::Char(c.to_lowercase().next().unwrap_or(c)),
            Self::End => Self::End,
        }
    }

    fn matches(self, typed: char) -> bool {
        match self {
            Self::Char(c) => typed != '\n' && same(c, typed),
            Self::End => typed == '\n',
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Candidate {
    target: LabelTarget,
    second: Second,
}

/// Smart case: a typed lowercase char matches either case.
fn same(c: char, typed: char) -> bool {
    c == typed || (!typed.is_uppercase() && c.to_lowercase().eq(typed.to_lowercase()))
}

/// The pixels of a line's start a view without wrapping shows, its
/// inlays taking room.
#[derive(Debug, Clone, Copy)]
struct Columns<'m> {
    left: f32,
    right: f32,
    measure: &'m Measure,
    inlays: &'m Inlays,
}

impl Columns<'_> {
    /// Whether the char `pos` of the line starting at `start` is drawn
    /// between the edges, the inlays before it taking room.
    fn shows(&self, text: RopeSlice<'_>, start: usize, pos: usize) -> bool {
        let inlays = self.inlays.between(start, pos + 1);
        let mut next = 0;
        let mut x = 0.0f32;
        let mut at = start;
        loop {
            while let Some(inlay) = inlays.get(next).filter(|i| i.pos <= at) {
                x += wrap::inlay_width(inlay.content.text(), x, self.measure);
                next += 1;
            }
            if x >= self.right {
                return false;
            }
            if at >= pos {
                return x >= self.left;
            }
            let end = next_grapheme_boundary(text, at).max(at + 1);
            x += self.measure.width(&String::from(text.slice(at..end)), x);
            at = end;
        }
    }
}

/// The chars of a row read once, front to back, a few ahead.
struct Ahead<I> {
    chars: I,
    at: usize,
    window: VecDeque<char>,
}

impl<I: Iterator<Item = char>> Ahead<I> {
    fn get(&mut self, pos: usize) -> Option<char> {
        let index = pos.checked_sub(self.at)?;
        while self.window.len() <= index {
            self.window.push_back(self.chars.next()?);
        }
        self.window.get(index).copied()
    }

    fn skip_to(&mut self, pos: usize) {
        while self.at < pos {
            if self.window.pop_front().is_none() {
                self.chars.next();
            }
            self.at += 1;
        }
    }
}

/// The end of the grapheme at `pos` of a line whose content ends at
/// `content_end`. Two ASCII chars other than CR LF always have a
/// boundary between them, which skips the rope's grapheme walk on most
/// text.
fn grapheme_end<I: Iterator<Item = char>>(
    text: RopeSlice<'_>,
    ahead: &mut Ahead<I>,
    pos: usize,
    content_end: usize,
) -> usize {
    let ascii = ahead.get(pos).is_some_and(|c| c.is_ascii() && c != '\r');
    if ascii && (pos + 1 >= content_end || ahead.get(pos + 1).is_some_and(|c| c.is_ascii())) {
        return pos + 1;
    }
    next_grapheme_boundary(text, pos).max(pos + 1)
}

/// The pairs on `height` rows from `top` whose first grapheme is `first`,
/// in text order.
fn scan(
    layout: &ViewRows<'_>,
    view: ViewId,
    top: Top,
    height: usize,
    columns: Option<Columns<'_>>,
    first: char,
    out: &mut Vec<Candidate>,
) {
    let text = layout.text();
    let mut buf = [0u8; 4];
    for (n, row) in layout
        .rows_from(layout.clamp(top), layout.fitting(top, height))
        .into_iter()
        .enumerate()
    {
        let ViewRow::Line { line, part } = row else {
            continue;
        };
        let start = text.line_to_char(line);
        let content_end = start + line_content_len(text, line).unwrap_or_default();
        let (s, e) = layout.span(line, part);
        let (row_start, end) = (start + s, start + e);
        let mut ahead = Ahead {
            chars: text.slice(row_start..content_end).chars(),
            at: row_start,
            window: VecDeque::new(),
        };
        let inlays = columns.map_or_default(|columns| columns.inlays.between(row_start, end));
        let mut next_inlay = 0;
        let mut pos = row_start;
        let mut x = 0.0f32;
        while pos < end {
            let next = grapheme_end(text, &mut ahead, pos, content_end);
            let single = if next - pos == 1 {
                ahead.get(pos)
            } else {
                None
            };
            let shown = match columns {
                None => true,
                Some(columns) => {
                    while let Some(inlay) = inlays.get(next_inlay).filter(|i| i.pos <= pos) {
                        x += wrap::inlay_width(inlay.content.text(), x, columns.measure);
                        next_inlay += 1;
                    }
                    if x >= columns.right {
                        break;
                    }
                    let owned;
                    let grapheme: &str = if let Some(c) = single {
                        c.encode_utf8(&mut buf)
                    } else {
                        owned = String::from(text.slice(pos..next));
                        &owned
                    };
                    let shown = x >= columns.left;
                    x += columns.measure.width(grapheme, x);
                    shown
                }
            };
            if shown && single.is_some_and(|c| same(c, first)) {
                let second = if next >= content_end {
                    Some((Second::End, next))
                } else {
                    let after = grapheme_end(text, &mut ahead, next, content_end);
                    (after - next == 1)
                        .then(|| ahead.get(next))
                        .flatten()
                        .map(|c| (Second::Char(c), after))
                };
                if let Some((second, pair_end)) = second {
                    out.push(Candidate {
                        target: LabelTarget {
                            view,
                            range: Range::new(pos, pair_end),
                            row: n,
                            column: pos - row_start,
                        },
                        second,
                    });
                }
            }
            ahead.skip_to(next);
            pos = next;
        }
    }
}

/// `targets` without those overlapping the one before them in their view,
/// as `aa` twice in `aaa`.
fn apart(targets: impl IntoIterator<Item = LabelTarget>) -> Vec<LabelTarget> {
    let mut last: Option<(ViewId, usize)> = None;
    targets
        .into_iter()
        .filter(|target| {
            let overlaps =
                last.is_some_and(|(view, end)| view == target.view && target.range.from() < end);
            if !overlaps {
                last = Some((target.view, target.range.to()));
            }
            !overlaps
        })
        .collect()
}

/// A place the UI marks while labels are shown: the chars it puts on
/// the target background, if any, and its label drawn over the char `at`
/// (the one after a pair, a node's first or the one after a node).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JumpMark {
    pub target: Option<Range>,
    pub at: usize,
    pub label: Option<char>,
    /// Whether it shows the label the pair gets once the second character
    /// is typed.
    pub preview: bool,
}

/// What the labels wait for.
#[derive(Debug, Clone)]
enum Phase {
    /// The second character; each pair shows its coming label.
    Preview(Vec<(ViewId, JumpMark)>),
    /// A label.
    Live {
        assigned: Assigned,
        group: usize,
        /// Where the cursor was before the auto-jump, if there was one.
        before: Option<Before>,
    },
    /// A label of a syntax node.
    Nodes {
        assigned: Assigned,
        group: usize,
        nodes: Nodes,
    },
    /// The visible matches of the pattern a search prompt has, the
    /// nearest labeled; typed into the prompt, a label accepts there.
    Search(Assigned),
}

/// The syntax nodes labeled in a view, as the ranges its selection's
/// primary range takes on expanding.
#[derive(Debug, Clone)]
struct Nodes {
    view: ViewId,
    /// The char each target's label is drawn over.
    spots: Vec<usize>,
    /// The step of `steps` each target selects.
    reach: Vec<usize>,
    /// The selection before, then after each expand.
    steps: Vec<Selection>,
    /// What shrinking returned to before the first step.
    history: Vec<Selection>,
}

#[derive(Debug, Clone)]
struct Before {
    view: ViewId,
    selection: Selection,
    /// The view landed in and its selection before, when it is another.
    landed: Option<(ViewId, Selection)>,
}

/// The labels shown in a window, and the documents they were found in at
/// the versions they had.
#[derive(Debug, Clone)]
pub(crate) struct Labels {
    seen: Vec<(DocumentId, u64)>,
    phase: Phase,
}

impl Labels {
    pub(crate) const fn is_preview(&self) -> bool {
        matches!(self.phase, Phase::Preview(_))
    }

    pub(crate) const fn is_live(&self) -> bool {
        matches!(self.phase, Phase::Live { .. } | Phase::Nodes { .. })
    }
}

fn goto_label(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    match (ctx.char_arg(), ctx.second_char_arg()) {
        (None, _) => {
            ctx.wait_for_char();
            Ok(())
        }
        (Some('\n'), None) => match ctx.editor().last_label_pair {
            Some((first, second)) => ctx.editor_mut().label_jump(first, second),
            None => Ok(()),
        },
        (Some(first), None) => {
            ctx.editor_mut().label_preview(first);
            ctx.wait_for_second_char();
            Ok(())
        }
        (Some(first), Some(second)) => ctx.editor_mut().label_jump(first, second),
    }
}

const fn plain(code: KeyCode) -> Key {
    Key::new(code, Modifiers::NONE)
}

impl Editor {
    /// The label characters, in order of preference.
    pub fn set_jump_labels(&mut self, labels: Vec<char>) {
        self.jump_labels = labels;
    }

    #[must_use]
    pub fn jump_labels(&self) -> &[char] {
        &self.jump_labels
    }

    /// The label characters no single key is bound to in the mode, so a
    /// key after an auto-jump runs as a command.
    #[must_use]
    pub fn safe_labels(&self) -> Vec<char> {
        let mode = self.window.mode;
        self.jump_labels
            .iter()
            .copied()
            .filter(|&c| {
                let key = plain(KeyCode::Char(c));
                key != register_prefix(mode)
                    && !(mode != Mode::Insert && c.is_ascii_digit())
                    && self.keymap.lookup(mode, &[key]) == Lookup::None
            })
            .collect()
    }

    /// The pairs to mark in `view` while labels are shown; none once a
    /// document they were found in changed.
    #[must_use]
    pub fn jump_marks(&self, view: ViewId) -> Vec<JumpMark> {
        let Some(labels) = self
            .window
            .labels
            .as_ref()
            .filter(|_| self.labels_current())
        else {
            return Vec::new();
        };
        match &labels.phase {
            Phase::Preview(marks) => marks
                .iter()
                .filter(|(at, _)| *at == view)
                .map(|&(_, mark)| mark)
                .collect(),
            Phase::Live {
                assigned, group, ..
            } => assigned
                .targets()
                .iter()
                .enumerate()
                .filter(|(_, target)| target.view == view)
                .map(|(index, target)| JumpMark {
                    target: Some(target.range),
                    at: target.range.to(),
                    label: assigned.label(index, *group),
                    preview: false,
                })
                .collect(),
            Phase::Nodes {
                assigned,
                group,
                nodes,
            } if nodes.view == view => {
                let mut first = true;
                assigned
                    .targets()
                    .iter()
                    .zip(&nodes.spots)
                    .enumerate()
                    .filter_map(|(index, (target, &at))| {
                        let label = assigned.label(index, *group)?;
                        let target = std::mem::take(&mut first).then_some(target.range);
                        Some(JumpMark {
                            target,
                            at,
                            label: Some(label),
                            preview: false,
                        })
                    })
                    .collect()
            }
            Phase::Search(assigned) if self.search_prompt_open() => assigned
                .targets()
                .iter()
                .enumerate()
                .filter(|(_, target)| target.view == view)
                .map(|(index, target)| JumpMark {
                    target: Some(target.range),
                    at: target.range.to(),
                    label: assigned.label(index, 0),
                    preview: false,
                })
                .collect(),
            Phase::Nodes { .. } | Phase::Search(_) => Vec::new(),
        }
    }

    fn search_prompt_open(&self) -> bool {
        self.window.prompt.as_ref().is_some_and(
            |prompt| matches!(prompt.kind(), PromptKind::Search(kind) if kind.picks_one()),
        )
    }

    /// Whether `/` and `?` label the visible matches while typed.
    pub fn set_search_labels(&mut self, on: bool) {
        self.search_labels = on;
        if !on {
            self.drop_search_labels();
        }
    }

    #[must_use]
    pub const fn search_labels(&self) -> bool {
        self.search_labels
    }

    pub(crate) fn drop_search_labels(&mut self) {
        if self
            .window
            .labels
            .as_ref()
            .is_some_and(|labels| matches!(labels.phase, Phase::Search(_)))
        {
            self.window.labels = None;
        }
    }

    /// Labels the matches of `query` showing in `view`, nearest to the
    /// cursor of `from` first. `picked`, the match the prompt previews,
    /// gets none. A label is never a char right after a visible match, in
    /// either case when `query` ignores case, so typing it would rather
    /// go on with the pattern.
    pub(crate) fn label_search(
        &mut self,
        view: ViewId,
        query: &Query,
        from: Range,
        picked: Option<Range>,
    ) {
        self.drop_search_labels();
        if !self.search_labels {
            return;
        }
        let Some(v) = self.views.get(&view) else {
            return;
        };
        let (Some(layout), Some(doc)) = (self.layout_of(v), self.documents.get(&v.document)) else {
            return;
        };
        let measure = self.measure.as_ref().map(|(measure, _)| measure);
        let columns = columns_of(measure, &layout, v, &doc.inlays);
        let text = layout.text();
        let top = layout.clamp(v.top);
        let rows = layout.fitting(top, v.height);
        let mut span: Option<(usize, usize)> = None;
        for row in layout.rows_from(top, rows) {
            let ViewRow::Line { line, part } = row else {
                continue;
            };
            let start = text.line_to_char(line) + layout.span(line, part).0;
            let end = text.line_to_char((line + 1).min(text.len_lines()));
            span = Some(span.map_or((start, end), |(first, _)| (first, end)));
        }
        let Some((start, end)) = span else {
            return;
        };
        let mut after = Vec::new();
        let mut targets = Vec::new();
        for range in core_search::matches_in(text, query, Range::new(start, end)) {
            let Some((row, column)) = shown_at(&layout, top, rows, columns, range.from()) else {
                continue;
            };
            if range.to() < text.len_chars() {
                after.push(text.char(range.to()));
            }
            if picked.is_none_or(|picked| picked.from() != range.from()) {
                targets.push(LabelTarget {
                    view,
                    range,
                    row,
                    column,
                });
            }
        }
        if targets.is_empty() {
            return;
        }
        let ignores_case = query.ignores_case();
        let labels: Vec<char> = self
            .jump_labels
            .iter()
            .copied()
            .filter(|&label| {
                !after.iter().any(|&c| {
                    c == label || (ignores_case && c.to_lowercase().eq(label.to_lowercase()))
                })
            })
            .collect();
        if labels.is_empty() {
            return;
        }
        let origin = origin_of(&layout, view, v.top, v.height, from);
        let assigned = nearest(targets, origin, &labels);
        let seen = vec![(v.document, doc.version())];
        self.window.labels = Some(Labels {
            seen,
            phase: Phase::Search(assigned),
        });
    }

    /// The match the search label `label` names, while it is shown.
    pub(crate) fn search_label_target(&self, label: char) -> Option<Range> {
        let labels = self.window.labels.as_ref()?;
        let Phase::Search(assigned) = &labels.phase else {
            return None;
        };
        if !self.labels_current() || !self.search_prompt_open() {
            return None;
        }
        assigned.find(0, label).map(|target| target.range)
    }

    fn labels_current(&self) -> bool {
        self.window.labels.as_ref().is_some_and(|labels| {
            labels.seen.iter().all(|&(document, version)| {
                self.documents
                    .get(&document)
                    .is_some_and(|doc| doc.version() == version)
            })
        })
    }

    /// The candidates starting with `first` in the visible rows of the
    /// focused window's views, only the focused view's in select mode;
    /// the primary cursor's place; the documents scanned.
    fn label_candidates(
        &self,
        first: char,
    ) -> (Vec<Candidate>, LabelOrigin, Vec<(DocumentId, u64)>) {
        let focused = self.window.focused;
        let views = if self.window.mode == Mode::Select {
            vec![focused]
        } else {
            let mut views = self.window.layout.leaves();
            if !views.contains(&focused) {
                views.insert(0, focused);
            }
            views
        };
        let measure = self.measure.as_ref().map(|(measure, _)| measure);
        let mut origin = LabelOrigin {
            view: focused,
            row: 0,
            column: 0,
        };
        let mut out = Vec::new();
        let mut seen = Vec::new();
        for id in views {
            let Some(v) = self
                .views
                .get(&id)
                .filter(|v| self.git_log_document() != Some(v.document))
            else {
                continue;
            };
            let (Some(layout), Some(doc)) = (self.layout_of(v), self.documents.get(&v.document))
            else {
                continue;
            };
            let columns = columns_of(measure, &layout, v, &doc.inlays);
            let from = out.len();
            scan(&layout, id, v.top, v.height, columns, first, &mut out);
            if !seen.iter().any(|&(document, _)| document == v.document) {
                seen.push((v.document, doc.version()));
            }
            if id == focused {
                origin = origin_of(&layout, id, v.top, v.height, v.selection.primary());
                let cursor = cursor::cursor_position(layout.text(), v.selection.primary());
                let mut index = 0;
                out.retain(|candidate| {
                    index += 1;
                    index <= from || candidate.target.range.from() != cursor
                });
            }
        }
        (out, origin, seen)
    }

    /// Marks the pairs starting with `first` with the labels they get
    /// once the second character is typed.
    pub(crate) fn label_preview(&mut self, first: char) {
        let (candidates, origin, seen) = self.label_candidates(first);
        let safe = self.safe_labels();
        let mut pairs: BTreeMap<Second, Vec<LabelTarget>> = BTreeMap::new();
        for candidate in candidates {
            pairs
                .entry(candidate.second.key())
                .or_default()
                .push(candidate.target);
        }
        let mut marks = Vec::new();
        for targets in pairs.into_values() {
            let assigned = assign(apart(targets), origin, &self.jump_labels, &safe);
            marks.extend(
                assigned
                    .targets()
                    .iter()
                    .enumerate()
                    .map(|(index, target)| {
                        (
                            target.view,
                            JumpMark {
                                target: Some(target.range),
                                at: target.range.to(),
                                label: assigned.label(index, 0),
                                preview: true,
                            },
                        )
                    }),
            );
        }
        self.window.labels = Some(Labels {
            seen,
            phase: Phase::Preview(marks),
        });
    }

    /// Drops the preview once the second character is no longer awaited.
    pub(crate) fn settle_labels(&mut self) {
        if self.window.labels.as_ref().is_some_and(Labels::is_preview)
            && self.window.pending.waiting() != Some(GOTO_LABEL)
        {
            self.window.labels = None;
        }
    }

    /// Jumps to the pair `first` `second`: at once to a lone match or to
    /// the nearest when the rest fit in the safe labels, then shows the
    /// labels.
    pub(crate) fn label_jump(&mut self, first: char, second: char) -> Result<(), EditorError> {
        self.window.labels = None;
        self.last_label_pair = Some((first, second));
        let (candidates, origin, seen) = self.label_candidates(first);
        let targets = apart(
            candidates
                .into_iter()
                .filter(|candidate| candidate.second.matches(second))
                .map(|candidate| candidate.target),
        );
        let safe = self.safe_labels();
        let assigned = assign(targets, origin, &self.jump_labels, &safe);
        let Some(&nearest) = assigned.targets().first() else {
            return Ok(());
        };
        if assigned.targets().len() == 1 {
            return self.land_on_label(nearest);
        }
        let before = if assigned.auto_jump() {
            let before = Before {
                view: self.window.focused,
                selection: self.focused_view().selection.clone(),
                landed: (nearest.view != self.window.focused)
                    .then(|| self.views.get(&nearest.view))
                    .flatten()
                    .map(|v| (nearest.view, v.selection.clone())),
            };
            self.land_on_label(nearest)?;
            Some(before)
        } else {
            None
        };
        self.window.labels = Some(Labels {
            seen,
            phase: Phase::Live {
                assigned,
                group: 0,
                before,
            },
        });
        Ok(())
    }

    /// Goes to `target`, focusing its view: its first grapheme becomes
    /// the cursor, or the primary range extends to it in select mode. The
    /// view's place before goes on its jump list.
    fn land_on_label(&mut self, target: LabelTarget) -> Result<(), EditorError> {
        if target.view != self.window.focused {
            self.focus(target.view)?;
        }
        let mode = self.window.mode;
        let v = self.view(target.view)?;
        let text = self.document(v.document)?.text().slice(..);
        let before = Spot {
            at: Where::Open(v.document),
            selection: v.selection.clone(),
        };
        let pos = target.range.from();
        let selection = if mode == Mode::Select {
            let primary = v.selection.primary_index();
            let mut index = 0;
            v.selection.transform(|range| {
                let out = if index == primary {
                    cursor::extend(text, range, pos)
                } else {
                    range
                };
                index += 1;
                out
            })
        } else {
            let range = cursor::place(text, pos, mode);
            Selection::single(range.anchor, range.head)
        };
        let moved = selection != before.selection;
        self.set_selection(target.view, selection)?;
        if moved {
            self.push_spot(target.view, before);
        }
        Ok(())
    }

    /// Labels the nodes the primary range of the focused view's selection
    /// takes in `steps`, its selection before and after each expand, that
    /// show on screen, smallest first. A label is drawn over a node's
    /// first char, or the char after it when that one does not show or
    /// a smaller node's label is there; a node with neither free shows no
    /// label. `history` is what shrinking returns to before `steps`.
    pub(crate) fn node_labels(&mut self, steps: Vec<Selection>, history: Vec<Selection>) {
        self.window.labels = None;
        let view = self.window.focused;
        let Some(v) = self.views.get(&view) else {
            return;
        };
        let (Some(layout), Some(doc)) = (self.layout_of(v), self.documents.get(&v.document)) else {
            return;
        };
        let measure = self.measure.as_ref().map(|(measure, _)| measure);
        let columns = columns_of(measure, &layout, v, &doc.inlays);
        let top = layout.clamp(v.top);
        let rows = layout.fitting(top, v.height);
        let mut targets = Vec::new();
        let mut spots = Vec::new();
        let mut reach = Vec::new();
        for (step, selection) in steps.iter().enumerate().skip(1) {
            let range = selection.primary();
            let placed = [range.from(), range.to()].into_iter().find_map(|pos| {
                if spots.contains(&pos) {
                    return None;
                }
                shown_at(&layout, top, rows, columns, pos).map(|(row, column)| (pos, row, column))
            });
            let Some((at, row, column)) = placed else {
                continue;
            };
            targets.push(LabelTarget {
                view,
                range,
                row,
                column,
            });
            spots.push(at);
            reach.push(step);
        }
        if targets.is_empty() {
            return;
        }
        let seen = vec![(v.document, doc.version())];
        self.window.labels = Some(Labels {
            seen,
            phase: Phase::Nodes {
                assigned: Assigned::in_order(targets, &self.jump_labels),
                group: 0,
                nodes: Nodes {
                    view,
                    spots,
                    reach,
                    steps,
                    history,
                },
            },
        });
    }

    /// Selects the `index`th labeled node, leaving the steps before it to
    /// shrink back through; nothing once the view's selection changed.
    fn select_node(&mut self, nodes: Nodes, index: usize) -> Result<(), EditorError> {
        let Some(&step) = nodes.reach.get(index) else {
            return Ok(());
        };
        if self.view(nodes.view)?.selection != nodes.steps[0] {
            return Ok(());
        }
        let mut steps = nodes.steps;
        steps.truncate(step + 1);
        let Some(selection) = steps.pop() else {
            return Ok(());
        };
        let mut before = nodes.history;
        before.extend(steps);
        self.set_selection(nodes.view, selection.clone())?;
        self.set_expansions(nodes.view, Some((selection, before)));
        Ok(())
    }

    fn undo_auto_jump(&mut self, before: Before) -> Result<(), EditorError> {
        if let Some((view, selection)) = before.landed {
            self.set_selection(view, selection)?;
        }
        self.focus(before.view)?;
        self.set_selection(before.view, before.selection)
    }

    /// A key while labels wait for one: a label jumps, `space` and
    /// `backspace` show the next and previous group, `esc` / `C-c` drop
    /// the labels. Any other key drops them too, and after an auto-jump
    /// runs as a command.
    pub(crate) fn label_key(
        &mut self,
        press: &KeyPress,
        now: std::time::Instant,
    ) -> Result<(), EditorError> {
        if !self.labels_current() {
            self.window.labels = None;
            return self.dispatch_key(press, now);
        }
        let Some(labels) = self.window.labels.as_mut() else {
            return Ok(());
        };
        let (assigned, group) = match &mut labels.phase {
            Phase::Preview(_) | Phase::Search(_) => return Ok(()),
            Phase::Live {
                assigned, group, ..
            }
            | Phase::Nodes {
                assigned, group, ..
            } => (assigned, group),
        };
        let key = press.key;
        if key == plain(KeyCode::Esc) || key == Key::new(KeyCode::Char('c'), Modifiers::CTRL) {
            self.window.labels = None;
            return Ok(());
        }
        let groups = assigned.groups();
        if groups > 1 && key == plain(KeyCode::Char(' ')) {
            *group = (*group + 1) % groups;
            return Ok(());
        }
        if groups > 1 && key == plain(KeyCode::Backspace) {
            *group = (*group + groups - 1) % groups;
            return Ok(());
        }
        let found = char_argument(press).and_then(|c| assigned.find_index(*group, c));
        let Some(labels) = self.window.labels.take() else {
            return Ok(());
        };
        let (assigned, before) = match labels.phase {
            Phase::Nodes { nodes, .. } => {
                return found.map_or(Ok(()), |index| self.select_node(nodes, index));
            }
            Phase::Live {
                assigned, before, ..
            } => (assigned, before),
            Phase::Preview(_) | Phase::Search(_) => return Ok(()),
        };
        let found = found.and_then(|index| assigned.targets().get(index).copied());
        match (found, before) {
            (Some(target), before) => {
                if let Some(before) = before {
                    self.undo_auto_jump(before)?;
                }
                self.land_on_label(target)
            }
            (None, Some(_)) => self.dispatch_key(press, now),
            (None, None) => Ok(()),
        }
    }
}

/// The columns a view without wrapping shows, when it has a measure.
fn columns_of<'a>(
    measure: Option<&'a Measure>,
    layout: &ViewRows<'_>,
    v: &View,
    inlays: &'a Inlays,
) -> Option<Columns<'a>> {
    measure
        .filter(|_| !layout.wraps() && v.text_width > 0.0)
        .map(|measure| Columns {
            left: v.left,
            right: v.left + v.text_width,
            measure,
            inlays,
        })
}

/// The screen row and column of the char `pos` in a view showing `rows`
/// rows from `top`; `None` when it does not show.
fn shown_at(
    layout: &ViewRows<'_>,
    top: Top,
    rows: usize,
    columns: Option<Columns<'_>>,
    pos: usize,
) -> Option<(usize, usize)> {
    let text = layout.text();
    let pos = pos.min(text.len_chars());
    let at = layout.row_of_pos(pos);
    if at < top {
        return None;
    }
    let row = layout.distance(top, at, rows).filter(|&row| row < rows)?;
    let line = text.char_to_line(pos);
    let start = text.line_to_char(line);
    if columns.is_some_and(|columns| !columns.shows(text, start, pos)) {
        return None;
    }
    let (s, _) = layout.span(line, layout.part_of(line, pos - start));
    Some((row, pos - start - s))
}

/// The primary cursor's screen row and column in a view showing `height`
/// rows from `top`; row 0 above them, the last below.
fn origin_of(
    layout: &ViewRows<'_>,
    view: ViewId,
    top: Top,
    height: usize,
    primary: Range,
) -> LabelOrigin {
    let text = layout.text();
    let pos = cursor::cursor_position(text, primary);
    let top = layout.clamp(top);
    let at = layout.row_of_pos(pos);
    let row = if at < top {
        0
    } else {
        layout
            .distance(top, at, height)
            .unwrap_or(height)
            .min(height)
    };
    let line = text.char_to_line(pos.min(text.len_chars()));
    let start = text.line_to_char(line);
    let (s, _) = layout.span(line, layout.part_of(line, pos - start));
    LabelOrigin {
        view,
        row,
        column: pos - (start + s),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const fn target(view: u32, row: usize, column: usize) -> LabelTarget {
        LabelTarget {
            view: ViewId(view),
            range: Range::new(row * 100 + column, row * 100 + column + 2),
            row,
            column,
        }
    }

    const ORIGIN: LabelOrigin = LabelOrigin {
        view: ViewId(1),
        row: 5,
        column: 10,
    };

    const LABELS: [char; 4] = ['a', 'b', 'c', 'd'];

    #[test]
    fn targets_go_by_rows_then_columns_the_focused_view_first() {
        let targets = vec![
            target(2, 5, 10),
            target(1, 9, 10),
            target(1, 5, 30),
            target(1, 4, 10),
            target(1, 5, 9),
        ];
        let assigned = assign(targets, ORIGIN, &LABELS, &[]);
        let order: Vec<(u32, usize, usize)> = assigned
            .targets()
            .iter()
            .map(|t| (t.view.0, t.row, t.column))
            .collect();
        assert_eq!(
            order,
            vec![(1, 5, 9), (1, 5, 30), (1, 4, 10), (1, 9, 10), (2, 5, 10)]
        );
    }

    #[test]
    fn the_nearest_is_auto_jumped_to_when_the_rest_fit_the_safe_labels() {
        let targets = vec![target(1, 5, 11), target(1, 6, 0), target(1, 7, 0)];
        let assigned = assign(targets.clone(), ORIGIN, &LABELS, &['x', 'y']);
        assert!(assigned.auto_jump());
        assert_eq!(assigned.labels(), ['x', 'y']);
        assert_eq!(assigned.label(0, 0), None);
        assert_eq!(assigned.label(1, 0), Some('x'));
        assert_eq!(assigned.label(2, 0), Some('y'));
        assert_eq!(assigned.groups(), 1);
        assert_eq!(assigned.find(0, 'y'), Some(&targets[2]));

        let assigned = assign(targets.clone(), ORIGIN, &LABELS, &['x']);
        assert!(!assigned.auto_jump());
        assert_eq!(assigned.labels(), LABELS);
        assert_eq!(assigned.label(0, 0), Some('a'));
        assert_eq!(assigned.find(0, 'a'), Some(&targets[0]));
    }

    #[test]
    fn a_lone_target_is_always_jumped_to() {
        let assigned = assign(vec![target(1, 0, 0)], ORIGIN, &LABELS, &[]);
        assert!(assigned.auto_jump());
        assert_eq!(assigned.label(0, 0), None);
    }

    #[test]
    fn more_targets_than_labels_fill_groups() {
        let targets: Vec<LabelTarget> = (0..10).map(|n| target(1, 5, 11 + n)).collect();
        let assigned = assign(targets, ORIGIN, &LABELS, &[]);
        assert_eq!(assigned.groups(), 3);
        assert_eq!(assigned.label(4, 1), Some('a'));
        assert_eq!(assigned.label(4, 0), None);
        assert_eq!(assigned.label(9, 2), Some('b'));
        assert_eq!(assigned.find(2, 'b'), Some(&assigned.targets()[9]));
        assert_eq!(assigned.find(2, 'c'), None);
    }

    #[test]
    fn overlapping_pairs_keep_the_first() {
        let a = LabelTarget {
            view: ViewId(1),
            range: Range::new(0, 2),
            row: 0,
            column: 0,
        };
        let b = LabelTarget {
            range: Range::new(1, 3),
            column: 1,
            ..a
        };
        let c = LabelTarget {
            range: Range::new(2, 4),
            column: 2,
            ..a
        };
        let other = LabelTarget {
            view: ViewId(2),
            ..b
        };
        assert_eq!(apart([a, b, c, other]), vec![a, c, other]);
    }

    #[test]
    fn smart_case() {
        assert!(same('a', 'a'));
        assert!(same('A', 'a'));
        assert!(!same('a', 'A'));
        assert!(same('A', 'A'));
        assert!(same('\u{416}', '\u{436}'));
        assert!(!same('b', 'a'));
        assert!(Second::End.matches('\n'));
        assert!(!Second::Char('\n').matches('\n'));
        assert!(!Second::End.matches('a'));
    }

    #[test]
    fn columns_show_the_chars_between_the_edges() {
        let measure = Measure::cells(1.0, 4);
        let rope = querion_core::Rope::from_str("abcdef\nxy");
        let text = rope.slice(..);
        let columns = Columns {
            left: 2.0,
            right: 4.0,
            measure: &measure,
            inlays: &Inlays::NONE,
        };
        let shown: Vec<usize> = (0..=6).filter(|&pos| columns.shows(text, 0, pos)).collect();
        assert_eq!(shown, [2, 3]);
        assert!(!columns.shows(text, 7, 8));
    }

    proptest! {
        #[test]
        fn groups_label_every_target_once(
            count in 0usize..200,
            labels in 2usize..30,
            safe in 0usize..30,
        ) {
            let targets: Vec<LabelTarget> = (0..count).map(|n| target(1, n / 7, n % 7)).collect();
            let labels: Vec<char> = ('a'..='z').chain('A'..='Z').take(labels).collect();
            let safe: Vec<char> = labels.iter().copied().take(safe).collect();
            let assigned = assign(targets, ORIGIN, &labels, &safe);
            let mut reached = vec![0usize; count];
            for group in 0..assigned.groups() {
                let shown: Vec<char> = (0..count)
                    .filter_map(|index| assigned.label(index, group))
                    .collect();
                let mut unique = shown.clone();
                unique.sort_unstable();
                unique.dedup();
                prop_assert_eq!(unique.len(), shown.len());
                for &label in &shown {
                    let found = assigned.find(group, label);
                    prop_assert!(found.is_some());
                    if let Some(found) = found {
                        let index = assigned.targets().iter().position(|t| t == found);
                        if let Some(index) = index {
                            prop_assert_eq!(assigned.label(index, group), Some(label));
                            reached[index] += 1;
                        }
                    }
                }
            }
            let unlabeled = usize::from(assigned.auto_jump() && count > 0);
            prop_assert!(reached.iter().skip(unlabeled).all(|&n| n == 1));
            if unlabeled == 1 {
                prop_assert_eq!(reached[0], 0);
            }
        }
    }
}
