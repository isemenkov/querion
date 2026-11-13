//! Regex search, regex selections and replace in the focused view.

use std::sync::Arc;

use glyph_core::search::{self as core_search, Query};
use glyph_core::{Assoc, ChangeSet, Operation, Range, RopeSlice, Selection, Transaction};

use crate::command::{Command, Context, Scope};
use crate::commands;
use crate::document::DocumentId;
use crate::error::EditorError;
use crate::jump::jumping;
use crate::mode::Mode;
use crate::motion::{Class, class_of};
use crate::prompt::SearchKind;
use crate::register::SEARCH_REGISTER;

/// The most hits a search keeps for drawing.
pub const HIT_CAP: usize = 100_000;

/// Chars of a pattern shown in a message.
const SHOWN_CHARS: usize = 60;

pub(crate) const BUILTIN: [Command; 10] = [
    Command {
        name: "search",
        doc: "Search for a regex after the selection.",
        run: search,
        scope: Scope::Text,
    },
    Command {
        name: "rsearch",
        doc: "Search for a regex before the selection.",
        run: rsearch,
        scope: Scope::Text,
    },
    Command {
        name: "search_next",
        doc: "Select the next match of the last search; in select mode add it.",
        run: search_next,
        scope: Scope::Text,
    },
    Command {
        name: "search_prev",
        doc: "Select the previous match of the last search; in select mode add it.",
        run: search_prev,
        scope: Scope::Text,
    },
    Command {
        name: "search_selection_detect_word_boundaries",
        doc: "Search for the selected texts, as whole words where they are words.",
        run: search_selection_detect_word_boundaries,
        scope: Scope::Text,
    },
    Command {
        name: "search_selection",
        doc: "Search for the selected texts.",
        run: search_selection,
        scope: Scope::Text,
    },
    Command {
        name: "select_regex",
        doc: "Select the matches of a regex inside each selection.",
        run: select_regex,
        scope: Scope::Text,
    },
    Command {
        name: "split_selection",
        doc: "Split each selection on the matches of a regex.",
        run: split_selection,
        scope: Scope::Text,
    },
    Command {
        name: "keep_selections",
        doc: "Keep the selections that match a regex.",
        run: keep_selections,
        scope: Scope::Text,
    },
    Command {
        name: "remove_selections",
        doc: "Drop the selections that match a regex.",
        run: remove_selections,
        scope: Scope::Text,
    },
];

/// The matches of the last search in one document at one version, sorted
/// and apart. Provisional ones were mapped through an edit and wait for a
/// new search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hits {
    pub(crate) document: DocumentId,
    pub(crate) version: u64,
    pub(crate) ranges: Arc<[Range]>,
    pub(crate) capped: bool,
    pub(crate) provisional: bool,
    pub(crate) serial: u64,
}

impl Hits {
    /// Different for every set of ranges the editor took or mapped, so a
    /// cache built from one set can tell it is still current.
    #[must_use]
    pub const fn serial(&self) -> u64 {
        self.serial
    }

    #[must_use]
    pub const fn document(&self) -> DocumentId {
        self.document
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    #[must_use]
    pub fn ranges(&self) -> &[Range] {
        &self.ranges
    }

    /// Whether the search stopped at `HIT_CAP` with more matches left.
    #[must_use]
    pub const fn capped(&self) -> bool {
        self.capped
    }

    /// Mapped through an edit; a new search will replace them.
    #[must_use]
    pub const fn provisional(&self) -> bool {
        self.provisional
    }

    /// The hits overlapping the chars `from..to`.
    #[must_use]
    pub fn overlapping(&self, from: usize, to: usize) -> &[Range] {
        let start = self.ranges.partition_point(|hit| hit.to() <= from);
        let end = self.ranges.partition_point(|hit| hit.from() < to);
        &self.ranges[start..end.max(start)]
    }

    /// The index of the hit covering exactly `range`.
    #[must_use]
    pub fn index_of(&self, range: Range) -> Option<usize> {
        let idx = self.ranges.partition_point(|hit| hit.from() < range.from());
        self.ranges
            .get(idx)
            .filter(|hit| hit.from() == range.from() && hit.to() == range.to())
            .map(|_| idx)
    }
}

/// `ranges` after `changes`: those an edit deleted from or inserted into
/// are dropped, the others move with the text.
pub(crate) fn map_hits(ranges: &[Range], changes: &ChangeSet) -> Vec<Range> {
    let mut touched = Vec::new();
    let mut pos = 0;
    for op in changes.ops() {
        match op {
            Operation::Retain(n) => pos += n,
            Operation::Delete(n) => {
                touched.push((pos, pos + n));
                pos += n;
            }
            Operation::Insert(_) => touched.push((pos, pos)),
        }
    }
    let mut next = 0;
    let kept: Vec<Range> = ranges
        .iter()
        .filter(|hit| {
            while touched.get(next).is_some_and(|&(_, end)| end <= hit.from()) {
                next += 1;
            }
            touched
                .get(next)
                .is_none_or(|&(start, _)| start >= hit.to())
        })
        .copied()
        .collect();
    let mut positions: Vec<(usize, Assoc)> = kept
        .iter()
        .flat_map(|hit| [(hit.from(), Assoc::After), (hit.to(), Assoc::Before)])
        .collect();
    changes.map_positions(&mut positions);
    positions
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[(from, _), (to, _)]| Range::new(*from, *to))
        .collect()
}

/// `pattern` for a message: line breaks and tabs escaped, cut short.
pub(crate) fn shown(pattern: &str) -> String {
    let mut out = String::new();
    for (idx, c) in pattern.chars().enumerate() {
        if idx == SHOWN_CHARS {
            out.push('…');
            break;
        }
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn no_match(pattern: &str) -> String {
    format!("no match for {}", shown(pattern))
}

/// What a pattern does to a selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    Selected { selection: Selection, wrapped: bool },
    NoMatch,
}

/// The selection `kind` makes of `selection` with `query`, `count` times
/// for searches, scanning at most `bound` bytes.
///
/// # Errors
///
/// `SelectionTooLarge` for a regex selection over more than `bound`
/// selected bytes.
pub(crate) fn outcome(
    text: RopeSlice<'_>,
    selection: &Selection,
    query: &Query,
    kind: SearchKind,
    mode: Mode,
    count: usize,
    bound: usize,
) -> Result<Outcome, EditorError> {
    let backward = match kind {
        SearchKind::Forward => false,
        SearchKind::Backward => true,
        SearchKind::Select | SearchKind::Split | SearchKind::Keep | SearchKind::Remove => {
            check_size(text, selection, bound)?;
            let selected = regex_selection(text, selection, query, kind)
                .map(|selected| selected.transform(|range| commands::fit(text, range, mode)));
            return Ok(
                selected.map_or(Outcome::NoMatch, |selection| Outcome::Selected {
                    selection,
                    wrapped: false,
                }),
            );
        }
    };
    let mut current = selection.clone();
    let mut wrapped = false;
    for step in 0..count.max(1) {
        let primary = current.primary();
        let found = if backward {
            core_search::find_prev(text, query, primary.from(), bound)
        } else {
            core_search::find_next(text, query, primary.to(), bound)
        };
        let Some(found) = found else {
            if step == 0 {
                return Ok(Outcome::NoMatch);
            }
            break;
        };
        wrapped |= found.wrapped;
        let range = commands::fit(text, found.range, mode);
        current = match mode {
            Mode::Select => {
                let mut ranges = current.ranges().to_vec();
                ranges.push(range);
                let primary = ranges.len() - 1;
                Selection::new(ranges, primary).unwrap_or_else(|_| current.clone())
            }
            Mode::Normal | Mode::Insert => Selection::single(range.anchor, range.head),
        };
    }
    Ok(Outcome::Selected {
        selection: current,
        wrapped,
    })
}

fn regex_selection(
    text: RopeSlice<'_>,
    selection: &Selection,
    query: &Query,
    kind: SearchKind,
) -> Option<Selection> {
    match kind {
        SearchKind::Select => select_matches(text, selection, query),
        SearchKind::Split => split_matches(text, selection, query),
        SearchKind::Keep => keep_matches(text, selection, query, true),
        SearchKind::Remove => keep_matches(text, selection, query, false),
        SearchKind::Forward | SearchKind::Backward => None,
    }
}

fn check_size(text: RopeSlice<'_>, selection: &Selection, bound: usize) -> Result<(), EditorError> {
    let total = selection.iter().fold(0usize, |total, range| {
        total.saturating_add(text.char_to_byte(range.to()) - text.char_to_byte(range.from()))
    });
    if total > bound {
        return Err(EditorError::SelectionTooLarge);
    }
    Ok(())
}

/// The new ranges with the primary at the first one made from the old
/// primary range, or the next range that made one.
fn rebuild(
    selection: &Selection,
    mut each: impl FnMut(Range, &mut Vec<Range>),
) -> Option<Selection> {
    let mut ranges = Vec::new();
    let mut primary = 0;
    for (idx, &range) in selection.iter().enumerate() {
        if idx == selection.primary_index() {
            primary = ranges.len();
        }
        each(range, &mut ranges);
    }
    if ranges.is_empty() {
        return None;
    }
    let primary = primary.min(ranges.len() - 1);
    Selection::new(ranges, primary).ok()
}

pub(crate) fn select_matches(
    text: RopeSlice<'_>,
    selection: &Selection,
    query: &Query,
) -> Option<Selection> {
    rebuild(selection, |range, ranges| {
        ranges.extend(core_search::matches_in(text, query, range));
    })
}

pub(crate) fn split_matches(
    text: RopeSlice<'_>,
    selection: &Selection,
    query: &Query,
) -> Option<Selection> {
    rebuild(selection, |range, ranges| {
        let mut start = range.from();
        for hit in core_search::matches_in(text, query, range) {
            if hit.from() > start {
                ranges.push(Range::new(start, hit.from()));
            }
            start = start.max(hit.to());
        }
        if start < range.to() {
            ranges.push(Range::new(start, range.to()));
        }
    })
}

pub(crate) fn keep_matches(
    text: RopeSlice<'_>,
    selection: &Selection,
    query: &Query,
    keep: bool,
) -> Option<Selection> {
    rebuild(selection, |range, ranges| {
        if core_search::matches_in(text, query, range).is_empty() != keep {
            ranges.push(range);
        }
    })
}

/// The selected texts as one pattern of alternatives, each once, with
/// `\b` on a side where `words` is set and the text starts or ends a word
/// there.
pub(crate) fn selection_pattern(text: RopeSlice<'_>, selection: &Selection, words: bool) -> String {
    let len = text.len_chars();
    let word = |pos: usize| class_of(text.char(pos)) == Class::Word;
    let mut parts: Vec<String> = Vec::new();
    for range in selection {
        let (from, to) = (range.from(), range.to());
        if from == to {
            continue;
        }
        let piece = String::from(text.slice(from..to));
        let mut part = core_search::escape(&piece);
        if words {
            if word(from) && (from == 0 || !word(from - 1)) {
                part.insert_str(0, r"\b");
            }
            if word(to - 1) && (to == len || !word(to)) {
                part.push_str(r"\b");
            }
        }
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    parts.join("|")
}

/// `<d><pattern><d><replacement>[<d>]`: the pattern and the replacement,
/// `\<d>` read as `<d>` in both. `None` when it does not have that shape.
pub(crate) fn parse_replace(argument: &str) -> Option<(String, String)> {
    let mut chars = argument.chars();
    let delimiter = chars.next()?;
    if delimiter.is_alphanumeric() || delimiter.is_whitespace() || delimiter == '\\' {
        return None;
    }
    let mut parts = vec![String::new()];
    let mut escaped = false;
    for c in chars {
        let part = parts.last_mut()?;
        if escaped {
            if c != delimiter {
                part.push('\\');
            }
            part.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == delimiter {
            if parts.len() == 3 {
                return None;
            }
            parts.push(String::new());
        } else {
            part.push(c);
        }
    }
    if escaped {
        parts.last_mut()?.push('\\');
    }
    match parts.as_mut_slice() {
        [pattern, replacement] => Some((std::mem::take(pattern), std::mem::take(replacement))),
        [pattern, replacement, rest] if rest.is_empty() => {
            Some((std::mem::take(pattern), std::mem::take(replacement)))
        }
        _ => None,
    }
}

#[allow(clippy::unnecessary_wraps)]
fn open(ctx: &mut Context<'_>, kind: SearchKind) -> Result<(), EditorError> {
    if ctx.mode() != Mode::Insert {
        ctx.editor_mut().open_search(kind);
    }
    Ok(())
}

fn search(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    open(ctx, SearchKind::Forward)
}

fn rsearch(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    open(ctx, SearchKind::Backward)
}

fn select_regex(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    open(ctx, SearchKind::Select)
}

fn split_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    open(ctx, SearchKind::Split)
}

fn keep_selections(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    open(ctx, SearchKind::Keep)
}

fn remove_selections(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    open(ctx, SearchKind::Remove)
}

fn search_next(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    repeat(ctx, SearchKind::Forward)
}

fn search_prev(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    repeat(ctx, SearchKind::Backward)
}

/// `n` / `N`: the last pattern from the primary cursor.
fn repeat(ctx: &mut Context<'_>, kind: SearchKind) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let pattern = ctx
        .editor()
        .search_pattern()
        .ok_or(EditorError::EmptyRegister(SEARCH_REGISTER))?;
    let query = ctx.editor_mut().query(&pattern)?;
    ctx.editor_mut().show_hits();
    jumping(ctx, |ctx| run(ctx, kind, &query))
}

/// Gives the focused view the selection `kind` makes with `query`, with
/// the message for a wrap or no match.
pub(crate) fn run(
    ctx: &mut Context<'_>,
    kind: SearchKind,
    query: &Query,
) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let bound = ctx.editor().scan_limit();
    let outcome = outcome(
        ctx.text().slice(..),
        ctx.selection(),
        query,
        kind,
        ctx.mode(),
        ctx.count(),
        bound,
    )?;
    match outcome {
        Outcome::Selected { selection, wrapped } => {
            ctx.set_selection(selection)?;
            if wrapped {
                ctx.editor_mut().set_message("search wrapped around");
            }
        }
        Outcome::NoMatch => ctx.editor_mut().set_message(no_match(query.pattern())),
    }
    Ok(())
}

fn search_selection_detect_word_boundaries(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    star(ctx, true)
}

fn search_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    star(ctx, false)
}

#[allow(clippy::unnecessary_wraps)]
fn star(ctx: &mut Context<'_>, words: bool) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let pattern = selection_pattern(ctx.text().slice(..), ctx.selection(), words);
    if pattern.is_empty() {
        return Ok(());
    }
    let message = format!("register {SEARCH_REGISTER} set to {}", shown(&pattern));
    let editor = ctx.editor_mut();
    editor.set_search_pattern(&pattern);
    editor.set_message(message);
    Ok(())
}

/// `:replace`: every match inside every range replaced, as one change;
/// each range then covers its replaced text.
pub(crate) fn replace(ctx: &mut Context<'_>, argument: &str) -> Result<(), EditorError> {
    let (pattern, replacement) = parse_replace(argument).ok_or(EditorError::ReplaceSyntax)?;
    ctx.check_writable()?;
    let pattern = if pattern.is_empty() {
        ctx.editor()
            .search_pattern()
            .ok_or(EditorError::EmptyRegister(SEARCH_REGISTER))?
    } else {
        pattern
    };
    let query = ctx.editor_mut().query(&pattern)?;
    commands::leave_select(ctx);
    let replaced = replace_in_ranges(ctx, &pattern, &query, &replacement);
    let fitted = commands::fit_selection(ctx);
    replaced.and(fitted)
}

/// Every match of `query` inside every range replaced by `replacement`,
/// as `replace` describes.
fn replace_in_ranges(
    ctx: &mut Context<'_>,
    pattern: &str,
    query: &Query,
    replacement: &str,
) -> Result<(), EditorError> {
    let text = ctx.text().slice(..);
    let selection = ctx.selection();
    check_size(text, selection, ctx.editor().scan_limit())?;
    let mut edits = Vec::new();
    let mut ranges = Vec::with_capacity(selection.len());
    let mut shift: isize = 0;
    for &range in selection {
        let from = range.from().saturating_add_signed(shift);
        for edit in core_search::replacements(text, query, range, replacement) {
            let inserted = edit.text.as_deref().map_or(0, |text| text.chars().count());
            shift += inserted.cast_signed() - (edit.to - edit.from).cast_signed();
            edits.push(edit);
        }
        let to = range.to().saturating_add_signed(shift);
        ranges.push(if range.head < range.anchor {
            Range::new(to, from)
        } else {
            Range::new(from, to)
        });
    }
    if edits.is_empty() {
        ctx.editor_mut().set_message(no_match(pattern));
        return Ok(());
    }
    let count = edits.len();
    let changes = ChangeSet::from_edits(text.len_chars(), edits)?;
    let after = Selection::new(ranges, selection.primary_index()).map_err(|_| {
        EditorError::SelectionOutOfBounds {
            len: text.len_chars(),
        }
    })?;
    ctx.apply(&Transaction::new(changes).with_selection(after))?;
    let mode = ctx.mode();
    let text = ctx.text().slice(..);
    let snapped = ctx
        .selection()
        .transform(|range| commands::fit(text, commands::snap_out(text, range, mode), mode));
    ctx.set_selection(snapped)?;
    ctx.editor_mut().set_message(format!("replaced {count}"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use glyph_core::{Edit, Rope};

    use super::*;

    const fn r(from: usize, to: usize) -> Range {
        Range::new(from, to)
    }

    fn hits(ranges: &[Range]) -> Hits {
        Hits {
            document: DocumentId(0),
            version: 0,
            ranges: ranges.into(),
            capped: false,
            provisional: false,
            serial: 0,
        }
    }

    #[test]
    fn hits_overlapping_and_index() {
        let h = hits(&[r(0, 2), r(4, 6), r(8, 9)]);
        assert_eq!(h.overlapping(0, 10), [r(0, 2), r(4, 6), r(8, 9)]);
        assert_eq!(h.overlapping(2, 4), []);
        assert_eq!(h.overlapping(1, 5), [r(0, 2), r(4, 6)]);
        assert_eq!(h.overlapping(6, 8), []);
        assert_eq!(h.overlapping(9, 9), []);
        assert_eq!(h.index_of(r(4, 6)), Some(1));
        assert_eq!(h.index_of(r(6, 4)), Some(1));
        assert_eq!(h.index_of(r(4, 5)), None);
        assert_eq!(h.index_of(r(9, 10)), None);
    }

    fn mapped(ranges: &[Range], len: usize, edits: Vec<Edit>) -> Vec<Range> {
        let changes = ChangeSet::from_edits(len, edits).unwrap_or_else(|err| panic!("{err}"));
        map_hits(ranges, &changes)
    }

    #[test]
    fn hits_move_with_edits_and_touched_ones_go() {
        let ranges = [r(2, 4), r(6, 8), r(10, 12)];
        assert_eq!(
            mapped(&ranges, 12, vec![Edit::insert(0, "xx")]),
            [r(4, 6), r(8, 10), r(12, 14)]
        );
        assert_eq!(
            mapped(
                &ranges,
                12,
                vec![Edit::insert(4, "x"), Edit::insert(10, "y")]
            ),
            [r(2, 4), r(7, 9), r(12, 14)]
        );
        assert_eq!(
            mapped(&ranges, 12, vec![Edit::insert(7, "x")]),
            [r(2, 4), r(11, 13)]
        );
        assert_eq!(mapped(&ranges, 12, vec![Edit::delete(3, 7)]), [r(6, 8)]);
        assert_eq!(
            mapped(&ranges, 12, vec![Edit::replace(4, 6, "abc")]),
            [r(2, 4), r(7, 9), r(11, 13)]
        );
        assert_eq!(mapped(&ranges, 12, vec![Edit::delete(0, 12)]), []);
    }

    #[test]
    fn shown_patterns_are_one_short_line() {
        assert_eq!(shown("a\nb\tc\r"), r"a\nb\tc\r");
        let long = "x".repeat(SHOWN_CHARS + 5);
        assert_eq!(shown(&long), format!("{}…", "x".repeat(SHOWN_CHARS)));
        assert_eq!(shown(&"x".repeat(SHOWN_CHARS)), "x".repeat(SHOWN_CHARS));
    }

    #[test]
    fn replace_arguments() {
        let parsed = |arg: &str| parse_replace(arg);
        let pair = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
        assert_eq!(parsed("/a/b/"), pair("a", "b"));
        assert_eq!(parsed("/a/b"), pair("a", "b"));
        assert_eq!(parsed("/a//"), pair("a", ""));
        assert_eq!(parsed("#a/b#c#"), pair("a/b", "c"));
        assert_eq!(parsed(r"/a\/b/c\/d/"), pair("a/b", "c/d"));
        assert_eq!(parsed(r"/\d+/x\n/"), pair(r"\d+", r"x\n"));
        assert_eq!(parsed(r"/a\"), None);
        assert_eq!(parsed(r"/a/b\"), pair("a", r"b\"));
        assert_eq!(parsed("/a"), None);
        assert_eq!(parsed("/a/b/c"), None);
        assert_eq!(parsed("/a/b/c/"), None);
        assert_eq!(parsed("xaxbx"), None);
        assert_eq!(parsed(" a b "), None);
        assert_eq!(parsed(r"\a\b\"), None);
        assert_eq!(parsed(""), None);
    }

    fn pattern(text: &str, ranges: &[Range], words: bool) -> String {
        let rope = Rope::from_str(text);
        let selection = Selection::new(ranges.to_vec(), 0).unwrap_or_else(|err| panic!("{err}"));
        selection_pattern(rope.slice(..), &selection, words)
    }

    #[test]
    fn star_patterns() {
        assert_eq!(pattern("foo bar", &[r(0, 3)], true), r"\bfoo\b");
        assert_eq!(pattern("foo bar", &[r(0, 3)], false), "foo");
        assert_eq!(pattern("foo bar", &[r(1, 3)], true), r"oo\b");
        assert_eq!(pattern("foo bar", &[r(1, 2)], true), "o");
        assert_eq!(pattern("a.b a.b", &[r(0, 3), r(4, 7)], true), r"\ba\.b\b");
        assert_eq!(pattern("(x) y", &[r(0, 3), r(4, 5)], true), r"\(x\)|\by\b");
        assert_eq!(pattern(" x", &[r(0, 1)], true), " ");
        assert_eq!(pattern("x", &[r(1, 1)], true), "");
    }
}
