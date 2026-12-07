//! Surround: wrapping each range in a pair, and deleting or replacing
//! the pair around it, found as the `m a` text objects find it.

use querion_core::{ChangeSet, Edit, Range, RopeSlice, Selection, Transaction};

use crate::command::{Command, Context, Handler, Scope};
use crate::commands::{fit, snap_out};
use crate::cursor;
use crate::error::EditorError;
use crate::indent::leading_whitespace;
use crate::mode::Mode;
use crate::motion::PAIRS;
use crate::text_objects::object::{is_cursor, pair_ends, quote_ends};

pub(crate) const BUILTIN: [Command; 3] = [
    Command {
        name: "surround_add",
        doc: "Wrap each selection in the pair of the character typed next.",
        run: Handler::Fallible(surround_add),
        scope: Scope::Text,
    },
    Command {
        name: "surround_delete",
        doc: "Delete the pair of the character typed next around each selection.",
        run: Handler::Fallible(surround_delete),
        scope: Scope::Text,
    },
    Command {
        name: "surround_replace",
        doc: "Replace the pair of the character typed first around each selection with the pair of the one typed second.",
        run: Handler::Fallible(surround_replace),
        scope: Scope::Text,
    },
];

/// What a surround character stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bracket(char, char),
    /// The same character on both sides.
    Same(char),
    /// The nearest of `()`, `[]` and `{}`; only found, never added.
    AnyBracket,
}

impl Kind {
    fn name(self) -> String {
        match self {
            Self::Bracket(open, _) => format!("{open} pair"),
            Self::Same(c) => c.to_string(),
            Self::AnyBracket => "brackets".to_owned(),
        }
    }
}

/// # Errors
///
/// `UnknownSurround` for a letter other than `m`, a digit,
/// whitespace or a control character.
fn surround_pair(c: char) -> Result<Kind, EditorError> {
    let bracket = |open| {
        PAIRS
            .into_iter()
            .chain([('<', '>')])
            .find(|&(o, _)| o == open)
            .map_or(Kind::Same(open), |(o, close)| Kind::Bracket(o, close))
    };
    match c {
        '(' | ')' => Ok(bracket('(')),
        '[' | ']' => Ok(bracket('[')),
        '{' | '}' => Ok(bracket('{')),
        '<' | '>' => Ok(bracket('<')),
        'm' => Ok(Kind::AnyBracket),
        c if c.is_alphanumeric() || c.is_whitespace() || c.is_control() => {
            Err(EditorError::UnknownSurround(c))
        }
        c => Ok(Kind::Same(c)),
    }
}

/// The pair `c` adds.
fn added(c: char) -> Result<Wrap, EditorError> {
    let (open, close, block) = match surround_pair(c)? {
        Kind::Bracket(open, close) => (open, close, true),
        Kind::Same(c) => (c, c, false),
        Kind::AnyBracket => return Err(EditorError::UnknownSurround(c)),
    };
    Ok(Wrap {
        open: open.to_string(),
        close: close.to_string(),
        block,
    })
}

/// The text of a pair to add; `block` pairs go on lines of their own
/// around a line range.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Wrap {
    open: String,
    close: String,
    block: bool,
}

/// The char spans of the two ends of a found pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Ends {
    open: (usize, usize),
    close: (usize, usize),
}

impl Ends {
    const fn chars(open: usize, close: usize) -> Self {
        Self {
            open: (open, open + 1),
            close: (close, close + 1),
        }
    }
}

/// The `count`-th pair of `kind` around `range`, as `m a` finds the
/// first: brackets count nesting levels, the same character
/// takes the `count`-th one before and after the range on its line.
fn find(text: RopeSlice<'_>, range: Range, kind: Kind, count: usize) -> Option<Ends> {
    let level = |range: Range| match kind {
        Kind::Bracket(open, close) => pair_ends(text, range, (open, close)),
        Kind::AnyBracket | Kind::Same(_) => PAIRS
            .into_iter()
            .filter_map(|pair| pair_ends(text, range, pair))
            .min_by_key(|&(open, close)| close - open),
    };
    match kind {
        Kind::Same(c) => quote_ends(text, range, c, count).map(|(o, c)| Ends::chars(o, c)),
        Kind::Bracket(..) | Kind::AnyBracket => {
            let mut ends = level(range)?;
            for _ in 1..count {
                ends = level(Range::new(ends.0, ends.1 + 1))?;
            }
            Some(Ends::chars(ends.0, ends.1))
        }
    }
}

/// The pair each range finds, `None` where it finds none.
///
/// # Errors
///
/// `NoSurround` when no range finds one.
fn find_all(
    text: RopeSlice<'_>,
    selection: &Selection,
    kind: Kind,
    count: usize,
) -> Result<Vec<Ends>, EditorError> {
    let mut found: Vec<Ends> = selection
        .iter()
        .filter_map(|&range| find(text, range, kind, count))
        .collect();
    if found.is_empty() {
        return Err(EditorError::NoSurround(kind.name()));
    }
    found.sort_unstable();
    found.dedup();
    Ok(found)
}

fn spaces_only(text: RopeSlice<'_>, from: usize, to: usize) -> bool {
    text.slice(from..to)
        .chars()
        .all(|c| matches!(c, ' ' | '\t'))
}

/// The lines `range` covers whole, first and last: it starts at a line
/// start and ends right after a line break, and is more than a cursor.
fn whole_lines(text: RopeSlice<'_>, range: Range) -> Option<(usize, usize)> {
    if is_cursor(text, range) {
        return None;
    }
    let first = cursor::line_of(text, range.from());
    let after = cursor::line_of(text, range.to());
    let starts = cursor::line_start(text, first) == range.from();
    let ends = after > first && cursor::line_start(text, after) == range.to();
    (starts && ends).then(|| (first, after - 1))
}

/// The edits wrapping every range of `selection` in `wrap`, and the
/// ranges after them, each covering its content and the new pair. A
/// line range gets a block pair on lines of its own at its first line's
/// indentation, its lines with content `unit` deeper; other pairs go
/// before the range and after it, before the trailing break of a line
/// range.
fn add_edits(
    text: RopeSlice<'_>,
    selection: &Selection,
    wrap: &Wrap,
    ending: &str,
    unit: &str,
) -> (Vec<Edit>, Vec<Range>) {
    let mut edits = Vec::new();
    let mut ranges = Vec::with_capacity(selection.len());
    let mut shift = 0;
    let insert = |edits: &mut Vec<Edit>, shift: &mut usize, at: usize, s: String| {
        *shift += s.chars().count();
        edits.push(Edit::insert(at, s));
    };
    for &range in selection {
        let (from, to) = (range.from(), range.to());
        let new_from = from + shift;
        match whole_lines(text, range) {
            Some((first, last)) if wrap.block => {
                let indent = leading_whitespace(text, first, usize::MAX);
                let content = |line| {
                    let start = cursor::line_start(text, line);
                    !spaces_only(text, start, cursor::line_content_end(text, line))
                };
                let mut head = format!("{indent}{}{ending}", wrap.open);
                if content(first) {
                    head.push_str(unit);
                }
                insert(&mut edits, &mut shift, from, head);
                for line in first + 1..=last {
                    if content(line) {
                        let start = cursor::line_start(text, line);
                        insert(&mut edits, &mut shift, start, unit.to_owned());
                    }
                }
                let tail = format!("{indent}{}{ending}", wrap.close);
                insert(&mut edits, &mut shift, to, tail);
            }
            Some((_, last)) => {
                insert(&mut edits, &mut shift, from, wrap.open.clone());
                let end = cursor::line_content_end(text, last);
                insert(&mut edits, &mut shift, end, wrap.close.clone());
            }
            None => {
                insert(&mut edits, &mut shift, from, wrap.open.clone());
                insert(&mut edits, &mut shift, to, wrap.close.clone());
            }
        }
        let new_to = to + shift;
        ranges.push(if range.head < range.anchor {
            Range::new(new_to, new_from)
        } else {
            Range::new(new_from, new_to)
        });
    }
    (edits, ranges)
}

/// The span deleting the end `span` removes: its whole line, break
/// included, when only spaces and tabs are left on it; on a last line
/// without a break, from the end of the line before.
fn removed(text: RopeSlice<'_>, (from, to): (usize, usize)) -> (usize, usize) {
    let line = cursor::line_of(text, from);
    let start = cursor::line_start(text, line);
    let end = cursor::line_content_end(text, line);
    if to > end || !spaces_only(text, start, from) || !spaces_only(text, to, end) {
        return (from, to);
    }
    if line + 1 < text.len_lines() {
        return (start, text.line_to_char(line + 1));
    }
    if line > 0 {
        return (cursor::line_content_end(text, line - 1), end);
    }
    (start, end)
}

/// The edits sorted, an error when two of them overlap.
fn checked(mut edits: Vec<Edit>) -> Result<Vec<Edit>, EditorError> {
    edits.sort_by_key(|edit| (edit.from, edit.to));
    if edits.windows(2).any(|pair| pair[0].to > pair[1].from) {
        return Err(EditorError::SurroundOverlap);
    }
    Ok(edits)
}

/// Deletes both ends of every pair; an end left alone on its line takes
/// the line.
fn delete_edits(text: RopeSlice<'_>, found: &[Ends]) -> Result<Vec<Edit>, EditorError> {
    let mut edits = Vec::with_capacity(found.len() * 2);
    for ends in found {
        let open = removed(text, ends.open);
        let mut close = removed(text, ends.close);
        close.0 = close.0.max(open.1);
        edits.push(Edit::delete(open.0, open.1));
        edits.push(Edit::delete(close.0, close.1));
    }
    checked(edits)
}

/// Replaces both ends of every pair with those of `wrap`.
fn replace_edits(found: &[Ends], wrap: &Wrap) -> Result<Vec<Edit>, EditorError> {
    let mut edits = Vec::with_capacity(found.len() * 2);
    for ends in found {
        edits.push(Edit::replace(ends.open.0, ends.open.1, wrap.open.clone()));
        edits.push(Edit::replace(
            ends.close.0,
            ends.close.1,
            wrap.close.clone(),
        ));
    }
    checked(edits)
}

fn add(ctx: &mut Context<'_>, wrap: &Wrap) -> Result<(), EditorError> {
    let doc = ctx.document();
    let text = doc.text().slice(..);
    let (ending, unit) = (doc.line_ending().as_str(), doc.indent_unit().as_str());
    let selection = ctx.selection();
    let (edits, ranges) = add_edits(text, selection, wrap, ending, unit);
    let changes = ChangeSet::from_edits(text.len_chars(), edits)?;
    let after = Selection::new(ranges, selection.primary_index()).map_err(|_| {
        EditorError::SelectionOutOfBounds {
            len: text.len_chars(),
        }
    })?;
    ctx.apply(&Transaction::new(changes).with_selection(after))?;
    snap(ctx)
}

/// Applies `edits`, each range mapped through them.
fn apply_mapped(ctx: &mut Context<'_>, edits: Vec<Edit>) -> Result<(), EditorError> {
    let changes = ChangeSet::from_edits(ctx.text().len_chars(), edits)?;
    ctx.apply(&Transaction::new(changes))?;
    snap(ctx)
}

/// Keeps every range a valid range of the mode after an edit, which may
/// have joined an inserted end with a combining mark next to it.
fn snap(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let mode = ctx.mode();
    let text = ctx.text().slice(..);
    let snapped = ctx
        .selection()
        .transform(|range| fit(text, snap_out(text, range, mode), mode));
    ctx.set_selection(snapped)
}

fn surround_add(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    ctx.check_writable()?;
    let Some(c) = ctx.char_arg() else {
        ctx.wait_for_char();
        return Ok(());
    };
    add(ctx, &added(c)?)
}

fn surround_delete(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    ctx.check_writable()?;
    let Some(c) = ctx.char_arg() else {
        ctx.wait_for_char();
        return Ok(());
    };
    let kind = surround_pair(c)?;
    let text = ctx.text().slice(..);
    let found = find_all(text, ctx.selection(), kind, ctx.count())?;
    let edits = delete_edits(text, &found)?;
    apply_mapped(ctx, edits)
}

fn surround_replace(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    ctx.check_writable()?;
    let Some(c) = ctx.char_arg() else {
        ctx.wait_for_char();
        return Ok(());
    };
    let kind = surround_pair(c)?;
    let Some(d) = ctx.second_char_arg() else {
        ctx.wait_for_second_char();
        return Ok(());
    };
    let wrap = added(d)?;
    let text = ctx.text().slice(..);
    let found = find_all(text, ctx.selection(), kind, ctx.count())?;
    let edits = replace_edits(&found, &wrap)?;
    apply_mapped(ctx, edits)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use querion_core::Rope;

    use super::*;

    fn sel(ranges: &[(usize, usize)]) -> Selection {
        let ranges = ranges.iter().map(|&(a, h)| Range::new(a, h)).collect();
        Selection::new(ranges, 0).unwrap_or_else(|err| panic!("{err}"))
    }

    fn apply(text: &str, edits: Vec<Edit>) -> String {
        let mut rope = Rope::from_str(text);
        let changes =
            ChangeSet::from_edits(rope.len_chars(), edits).unwrap_or_else(|err| panic!("{err}"));
        changes
            .apply(&mut rope)
            .unwrap_or_else(|err| panic!("{err}"));
        rope.to_string()
    }

    fn added_to(text: &str, ranges: &[(usize, usize)], c: char) -> (String, Vec<(usize, usize)>) {
        let rope = Rope::from_str(text);
        let wrap = added(c).unwrap_or_else(|err| panic!("{err}"));
        let (edits, after) = add_edits(rope.slice(..), &sel(ranges), &wrap, "\n", "    ");
        let after = after.iter().map(|r| (r.anchor, r.head)).collect();
        (apply(text, edits), after)
    }

    fn found(text: &str, range: (usize, usize), c: char, count: usize) -> Option<(usize, usize)> {
        let rope = Rope::from_str(text);
        let kind = surround_pair(c).unwrap_or_else(|err| panic!("{err}"));
        find(rope.slice(..), Range::new(range.0, range.1), kind, count)
            .map(|ends| (ends.open.0, ends.close.0))
    }

    fn deleted(text: &str, ranges: &[(usize, usize)], c: char) -> Result<String, EditorError> {
        let rope = Rope::from_str(text);
        let t = rope.slice(..);
        let kind = surround_pair(c)?;
        let found = find_all(t, &sel(ranges), kind, 1)?;
        Ok(apply(text, delete_edits(t, &found)?))
    }

    fn replaced(
        text: &str,
        ranges: &[(usize, usize)],
        c: char,
        d: char,
    ) -> Result<String, EditorError> {
        let rope = Rope::from_str(text);
        let t = rope.slice(..);
        let found = find_all(t, &sel(ranges), surround_pair(c)?, 1)?;
        let wrap = added(d)?;
        Ok(apply(text, replace_edits(&found, &wrap)?))
    }

    #[test]
    fn surround_characters() {
        for (c, kind) in [
            ('(', Kind::Bracket('(', ')')),
            (')', Kind::Bracket('(', ')')),
            ('[', Kind::Bracket('[', ']')),
            (']', Kind::Bracket('[', ']')),
            ('{', Kind::Bracket('{', '}')),
            ('}', Kind::Bracket('{', '}')),
            ('<', Kind::Bracket('<', '>')),
            ('>', Kind::Bracket('<', '>')),
            ('"', Kind::Same('"')),
            ('\'', Kind::Same('\'')),
            ('`', Kind::Same('`')),
            ('*', Kind::Same('*')),
            ('\u{ab}', Kind::Same('\u{ab}')),
            ('m', Kind::AnyBracket),
        ] {
            assert_eq!(surround_pair(c), Ok(kind), "{c:?}");
        }
        for c in ['w', 't', 'T', '1', ' ', '\n', '\t', '\u{7}', '\u{e9}'] {
            assert_eq!(surround_pair(c), Err(EditorError::UnknownSurround(c)));
        }
        assert_eq!(added('m'), Err(EditorError::UnknownSurround('m')));
        let names: Vec<String> = "(<*m"
            .chars()
            .filter_map(|c| surround_pair(c).ok())
            .map(Kind::name)
            .collect();
        assert_eq!(names, ["( pair", "< pair", "*", "brackets"]);
    }

    #[test]
    fn add_inline() {
        assert_eq!(
            added_to("abc", &[(1, 2)], '('),
            ("a(b)c".into(), vec![(1, 4)])
        );
        assert_eq!(
            added_to("abcd", &[(1, 3)], '"'),
            ("a\"bc\"d".into(), vec![(1, 5)])
        );
        assert_eq!(
            added_to("abc", &[(3, 1)], '['),
            ("a[bc]".into(), vec![(5, 1)])
        );
        let zwj = "\u{1f469}\u{200d}\u{1f4bb}";
        assert_eq!(
            added_to(&format!("a{zwj}b"), &[(1, 4)], '*'),
            (format!("a*{zwj}*b"), vec![(1, 6)])
        );
        assert_eq!(
            added_to("ab", &[(0, 1), (1, 2)], ')'),
            ("(a)(b)".into(), vec![(0, 3), (3, 6)])
        );
        assert_eq!(
            added_to("a\n", &[(1, 2)], '('),
            ("a(\n)".into(), vec![(1, 4)])
        );
        assert_eq!(
            added_to("ab", &[(2, 2)], '('),
            ("ab()".into(), vec![(2, 4)])
        );
        assert_eq!(
            added_to("a\nb", &[(2, 3)], '{'),
            ("a\n{b}".into(), vec![(2, 5)])
        );
    }

    #[test]
    fn add_on_lines() {
        assert_eq!(
            added_to("foo();\n", &[(0, 7)], '{'),
            ("{\n    foo();\n}\n".into(), vec![(0, 15)])
        );
        assert_eq!(
            added_to("x\n  a\n\n  b\ny\n", &[(2, 11)], '('),
            ("x\n  (\n      a\n\n      b\n  )\ny\n".into(), vec![(2, 27)])
        );
        assert_eq!(
            added_to("a\n \nb\n", &[(0, 6)], '['),
            ("[\n    a\n \n    b\n]\n".into(), vec![(0, 18)])
        );
        assert_eq!(
            added_to("a\nb\n", &[(0, 4)], '"'),
            ("\"a\nb\"\n".into(), vec![(0, 6)])
        );
        assert_eq!(
            added_to("ab", &[(0, 2)], '('),
            ("(ab)".into(), vec![(0, 4)])
        );
        let rope = Rope::from_str("\ta\r\n");
        let wrap = added('{').unwrap_or_else(|err| panic!("{err}"));
        let (edits, _) = add_edits(rope.slice(..), &sel(&[(0, 4)]), &wrap, "\r\n", "\t");
        assert_eq!(apply("\ta\r\n", edits), "\t{\r\n\t\ta\r\n\t}\r\n");
    }

    #[test]
    fn find_brackets() {
        let text = "(a (b) c)";
        assert_eq!(found(text, (4, 5), '(', 1), Some((3, 5)));
        assert_eq!(found(text, (4, 5), ')', 2), Some((0, 8)));
        assert_eq!(found(text, (4, 5), '(', 3), None);
        assert_eq!(found(text, (3, 4), '(', 1), Some((3, 5)));
        assert_eq!(found(text, (5, 6), '(', 2), Some((0, 8)));
        assert_eq!(found(text, (3, 6), '(', 1), Some((0, 8)));
        assert_eq!(found("{[a]}", (2, 3), 'm', 1), Some((1, 3)));
        assert_eq!(found("{[a]}", (2, 3), 'm', 2), Some((0, 4)));
        assert_eq!(found("{(a]}", (2, 3), 'm', 1), Some((0, 4)));
        assert_eq!(found("<a>", (1, 2), '>', 1), Some((0, 2)));
    }

    #[test]
    fn find_same_characters() {
        assert_eq!(found("*a* *b*", (5, 6), '*', 1), Some((4, 6)));
        assert_eq!(found("**a**", (2, 3), '*', 2), Some((0, 4)));
        assert_eq!(found("**a**", (2, 3), '*', 3), None);
        assert_eq!(found("*a\nb*", (1, 2), '*', 1), None);
        assert_eq!(found("|a|", (0, 1), '|', 1), Some((0, 2)));
    }

    #[test]
    fn delete_pairs() {
        assert_eq!(deleted("a(b)c", &[(2, 3)], '('), Ok("abc".into()));
        assert_eq!(
            deleted("{\n    foo();\n}\n", &[(6, 7)], '{'),
            Ok("    foo();\n".into())
        );
        assert_eq!(
            deleted("x {\n  a\n  }\n", &[(6, 7)], '{'),
            Ok("x \n  a\n".into())
        );
        assert_eq!(deleted("{\na\n}", &[(2, 3)], '}'), Ok("a".into()));
        assert_eq!(deleted("{\n}", &[(0, 1)], '{'), Ok(String::new()));
        assert_eq!(
            deleted("\"a\" \"b\"", &[(1, 2), (5, 6)], '"'),
            Ok("a b".into())
        );
        assert_eq!(deleted("(ab)", &[(1, 2), (2, 3)], '('), Ok("ab".into()));
        assert_eq!(
            deleted("ab", &[(0, 1)], '*'),
            Err(EditorError::NoSurround("*".into()))
        );
        assert_eq!(
            deleted("\"a\"b\"", &[(1, 2), (3, 4)], '"'),
            Err(EditorError::SurroundOverlap)
        );
    }

    #[test]
    fn replace_pairs() {
        assert_eq!(replaced("a(b)c", &[(2, 3)], '(', '['), Ok("a[b]c".into()));
        assert_eq!(replaced("\"a\"", &[(1, 2)], '"', '\''), Ok("'a'".into()));
        assert_eq!(
            replaced("{\n  a\n}\n", &[(4, 5)], 'm', '('),
            Ok("(\n  a\n)\n".into())
        );
    }

    fn word() -> impl Strategy<Value = String> {
        "[a-z ]{0,4}"
    }

    proptest! {
        #[test]
        fn add_then_delete_inline_restores(
            words in prop::collection::vec(word(), 1..5),
            c in prop::sample::select(vec!['(', '[', '{', '<', '"', '\'', '*', '|']),
        ) {
            let text = words.concat();
            let mut ranges = Vec::new();
            let mut at = 0;
            for word in &words {
                let len = word.chars().count();
                if len > 0 {
                    ranges.push((at, at + len));
                }
                at += len;
            }
            prop_assume!(!ranges.is_empty());
            let (wrapped, after) = added_to(&text, &ranges, c);
            let inside: Vec<_> = after.iter().map(|&(a, h)| (a + 1, h - 1)).collect();
            let quote = !matches!(c, '(' | '[' | '{' | '<');
            prop_assume!(!quote || inside.iter().all(|&(a, h)| h > a));
            prop_assert_eq!(deleted(&wrapped, &inside, c), Ok(text));
        }

        #[test]
        fn add_then_delete_lines_restores_but_indentation(
            lines in prop::collection::vec("[a-z]{0,3}", 1..5),
            indent in "[ ]{0,2}",
            c in prop::sample::select(vec!['(', '[', '{', '<']),
        ) {
            let text: String = lines
                .iter()
                .flat_map(|line| [indent.as_str(), line.as_str(), "\n"])
                .collect();
            let len = text.chars().count();
            prop_assume!(lines.len() > 1 || len > 1);
            let (wrapped, after) = added_to(&text, &[(0, len)], c);
            prop_assert_eq!(after, vec![(0, wrapped.chars().count())]);
            let rope = Rope::from_str(&wrapped);
            let t = rope.slice(..);
            let content = (t.line_to_char(1), t.line_to_char(t.len_lines() - 2));
            prop_assert!(content.1 > content.0);
            let restored = deleted(&wrapped, &[content], c);
            let mut expected = String::new();
            for line in &lines {
                if !line.is_empty() {
                    expected.push_str("    ");
                }
                expected.push_str(&indent);
                expected.push_str(line);
                expected.push('\n');
            }
            prop_assert_eq!(restored, Ok(expected));
        }
    }
}
