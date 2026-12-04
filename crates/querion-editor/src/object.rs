//! Selections that follow the syntax tree (expand, shrink, function,
//! type, argument, comment, key and value objects) and plain text
//! objects (words, paragraphs, bracket, quote and tag pairs, and the
//! scans of `object_scan`) that work in any file.

use std::ops;

use querion_core::grapheme::next_grapheme_boundary;
use querion_core::{Direction, Range, RopeSlice, Selection};
use querion_syntax::{Syntax, TextObject};

use crate::command::{Command, Context, Scope};
use crate::commands::{fit, snap_out};
use crate::cursor;
use crate::document::WHOLE_FILE_LIMIT;
use crate::error::EditorError;
use crate::mode::Mode;
use crate::motion::{self, Class, PAIRS};
use crate::object_scan;
use crate::tag;

pub(crate) const BUILTIN: [Command; 5] = [
    Command {
        name: "expand_selection",
        doc: "Grow each selection to the syntax node around it.",
        run: expand_selection,
        scope: Scope::Text,
    },
    Command {
        name: "shrink_selection",
        doc: "Shrink each selection back to where expanding started, or to its first syntax node.",
        run: shrink_selection,
        scope: Scope::Text,
    },
    Command {
        name: "select_node_label",
        doc: "Label every syntax node around the primary selection; a label selects its node.",
        run: select_node_label,
        scope: Scope::Text,
    },
    Command {
        name: "select_textobject_inner",
        doc: "Select inside the text object of the character typed next around each selection.",
        run: select_textobject_inner,
        scope: Scope::Text,
    },
    Command {
        name: "select_textobject_around",
        doc: "Select the text object of the character typed next around each selection, with its delimiters or spacing.",
        run: select_textobject_around,
        scope: Scope::Text,
    },
];

/// The syntax with a tree of the focused document.
fn tree_syntax<'a>(ctx: &'a Context<'_>) -> Result<&'a Syntax, EditorError> {
    let syntax = ctx.document().syntax().ok_or(EditorError::NoSyntax)?;
    if syntax.tree().is_none() {
        return Err(EditorError::SyntaxNotReady);
    }
    Ok(syntax)
}

fn bytes(text: RopeSlice<'_>, range: Range) -> ops::Range<usize> {
    text.char_to_byte(range.from())..text.char_to_byte(range.to())
}

/// The chars of `bytes` as the range a selection command leaves in
/// `mode`: forward, its ends on grapheme boundaries, and the cursor of
/// `mode` when it is at most one grapheme.
fn selected(text: RopeSlice<'_>, bytes: ops::Range<usize>, mode: Mode) -> Range {
    let from = text.byte_to_char(bytes.start);
    let to = text.byte_to_char(bytes.end);
    fit(text, snap_out(text, Range::new(from, to), mode), mode)
}

fn expand_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let (mode, count) = (ctx.mode(), ctx.count());
    let mut before: Vec<Selection> = ctx
        .view()
        .expansions()
        .map_or_default(<[Selection]>::to_vec);
    let mut current = ctx.selection().clone();
    {
        let syntax = tree_syntax(ctx)?;
        let text = ctx.text().slice(..);
        for _ in 0..count {
            let next = current.transform(|range| {
                querion_syntax::expand(syntax, bytes(text, range))
                    .map_or(range, |grown| selected(text, grown, mode))
            });
            if next == current {
                break;
            }
            before.push(std::mem::replace(&mut current, next));
        }
    }
    if current == *ctx.selection() {
        return Ok(());
    }
    ctx.set_selection(current.clone())?;
    ctx.set_expansions(Some((current, before)));
    Ok(())
}

fn shrink_selection(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let (mode, count) = (ctx.mode(), ctx.count());
    let mut before: Vec<Selection> = ctx
        .view()
        .expansions()
        .map_or_default(<[Selection]>::to_vec);
    let mut current = ctx.selection().clone();
    {
        let syntax = tree_syntax(ctx)?;
        let text = ctx.text().slice(..);
        for _ in 0..count {
            if let Some(last) = before.pop() {
                current = last;
                continue;
            }
            let next = current.transform(|range| {
                querion_syntax::shrink(syntax, bytes(text, range))
                    .map_or(range, |less| selected(text, less, mode))
            });
            if next == current {
                break;
            }
            current = next;
        }
    }
    if current == *ctx.selection() {
        return Ok(());
    }
    ctx.set_selection(current.clone())?;
    let kept = (!before.is_empty()).then_some((current, before));
    ctx.set_expansions(kept);
    Ok(())
}

/// Labels the nodes the primary range takes on expanding one step at a
/// time; the other ranges stay.
fn select_node_label(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let mode = ctx.mode();
    let history: Vec<Selection> = ctx
        .view()
        .expansions()
        .map_or_default(<[Selection]>::to_vec);
    let mut steps = vec![ctx.selection().clone()];
    {
        let syntax = tree_syntax(ctx)?;
        let text = ctx.text().slice(..);
        loop {
            let current = &steps[steps.len() - 1];
            let primary = current.primary_index();
            let mut index = 0;
            let next = current.transform(|range| {
                let grown = if index == primary {
                    querion_syntax::expand(syntax, bytes(text, range))
                        .map_or(range, |grown| selected(text, grown, mode))
                } else {
                    range
                };
                index += 1;
                grown
            });
            if next == *current {
                break;
            }
            steps.push(next);
        }
    }
    ctx.editor_mut().node_labels(steps, history);
    Ok(())
}

/// What `m i` and `m a` select for the character typed after them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Object {
    Syntax(TextObject),
    Word { long: bool },
    Paragraph,
    Pair(char, char),
    Quote(char),
    AnyBracket,
    AnyQuote,
    Indentation,
    Subword,
    Number,
    Url,
    Tag,
}

impl Object {
    fn of(c: char) -> Option<Self> {
        let pair = |open: char| {
            PAIRS
                .into_iter()
                .chain([('<', '>')])
                .find(|&(o, _)| o == open)
                .map(|(o, close)| Self::Pair(o, close))
        };
        match c {
            'f' => Some(Self::Syntax(TextObject::Function)),
            't' => Some(Self::Syntax(TextObject::Type)),
            'a' => Some(Self::Syntax(TextObject::Argument)),
            'c' => Some(Self::Syntax(TextObject::Comment)),
            'k' => Some(Self::Syntax(TextObject::Key)),
            'v' => Some(Self::Syntax(TextObject::Value)),
            'w' => Some(Self::Word { long: false }),
            'W' => Some(Self::Word { long: true }),
            'p' => Some(Self::Paragraph),
            '(' | ')' => pair('('),
            '[' | ']' => pair('['),
            '{' | '}' => pair('{'),
            '<' | '>' => pair('<'),
            '"' | '\'' | '`' => Some(Self::Quote(c)),
            'm' => Some(Self::AnyBracket),
            'q' => Some(Self::AnyQuote),
            'i' => Some(Self::Indentation),
            's' => Some(Self::Subword),
            'n' => Some(Self::Number),
            'u' => Some(Self::Url),
            'x' => Some(Self::Tag),
            _ => None,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Syntax(object) => object.name(),
            Self::Word { long: false } => "word",
            Self::Word { long: true } => "WORD",
            Self::Paragraph => "paragraph",
            Self::Pair('(', _) => "( pair",
            Self::Pair('[', _) => "[ pair",
            Self::Pair('{', _) => "{ pair",
            Self::Pair(..) => "< pair",
            Self::Quote('"') => "\" pair",
            Self::Quote('\'') => "' pair",
            Self::Quote(_) => "` pair",
            Self::AnyBracket => "bracket pair",
            Self::AnyQuote => "quote pair",
            Self::Indentation => "indentation block",
            Self::Subword => "subword",
            Self::Number => "number",
            Self::Url => "URL",
            Self::Tag => "tag pair",
        }
    }
}

fn select_textobject_inner(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    select_textobject(ctx, false)
}

fn select_textobject_around(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    select_textobject(ctx, true)
}

/// Selects the object of the typed character around each range; ranges
/// without one stay. An error when no range has one.
fn select_textobject(ctx: &mut Context<'_>, around: bool) -> Result<(), EditorError> {
    if ctx.mode() == Mode::Insert {
        return Ok(());
    }
    let Some(c) = ctx.char_arg() else {
        ctx.wait_for_char();
        return Ok(());
    };
    let object = Object::of(c).ok_or(EditorError::UnknownTextObject(c))?;
    ctx.repeatable();
    let mode = ctx.mode();
    let tab_width = ctx.editor().tab_width;
    let mut found = false;
    let selection = {
        let syntax = match object {
            Object::Syntax(_) => Some(tree_syntax(ctx)?),
            _ => None,
        };
        let rope = ctx.text();
        let text = rope.slice(..);
        ctx.selection().transform(|range| {
            let span = match (object, syntax) {
                (Object::Syntax(object), Some(syntax)) => {
                    querion_syntax::text_object(syntax, rope, object, around, bytes(text, range))
                        .map(|bytes| selected(text, bytes, mode))
                }
                _ => plain(text, range, object, around, tab_width)
                    .map(|(from, to)| fit(text, snap_out(text, Range::new(from, to), mode), mode)),
            };
            span.map_or(range, |span| {
                found = true;
                span
            })
        })
    };
    if !found {
        return Err(EditorError::NoTextObject(object.name()));
    }
    ctx.set_selection(selection)
}

/// The chars a plain object around `range` covers.
fn plain(
    text: RopeSlice<'_>,
    range: Range,
    object: Object,
    around: bool,
    tab_width: usize,
) -> Option<(usize, usize)> {
    match object {
        Object::Word { long } => word(text, range, long, around),
        Object::Paragraph => paragraph(text, range, around),
        Object::Pair(open, close) => pair(text, range, (open, close), around),
        Object::Quote(quote) => quoted(text, range, quote, around),
        Object::AnyBracket => PAIRS
            .into_iter()
            .filter_map(|pair| pair_ends(text, range, pair))
            .min_by_key(|&(open, close)| close - open)
            .map(|ends| inside_or_around(ends, around)),
        Object::AnyQuote => any_quote(text, range, around),
        Object::Indentation => object_scan::indentation(text, range, around, tab_width),
        Object::Subword => object_scan::subword(text, range, around),
        Object::Number => object_scan::number(text, range, around),
        Object::Url => object_scan::url(text, range),
        Object::Tag => element(text, range, around),
        Object::Syntax(_) => None,
    }
}

/// The first of the spans `spans` gives for counts 1, 2 and on that is
/// not `range` itself, so repeating an object on its result takes the
/// enclosing one; a cursor takes the first.
fn grown(
    text: RopeSlice<'_>,
    range: Range,
    mut spans: impl FnMut(usize) -> Option<(usize, usize)>,
) -> Option<(usize, usize)> {
    let cursor = is_cursor(text, range);
    (1..)
        .map_while(&mut spans)
        .find(|&span| cursor || span != (range.from(), range.to()))
}

/// Of the `"`, `'` and `` ` `` pairs around `range` on its line, the
/// smallest.
fn any_quote(text: RopeSlice<'_>, range: Range, around: bool) -> Option<(usize, usize)> {
    ['"', '\'', '`']
        .into_iter()
        .filter_map(|quote| {
            grown(text, range, |count| {
                quote_ends(text, range, quote, count).map(|ends| inside_or_around(ends, around))
            })
        })
        .min_by_key(|&(from, to)| to - from)
}

/// The HTML or XML element around `range`: between its tags or with them.
fn element(text: RopeSlice<'_>, range: Range, around: bool) -> Option<(usize, usize)> {
    grown(text, range, |count| {
        tag::enclosing(text, range, count).map(|element| {
            if around {
                (element.open.0, element.close.1)
            } else {
                (element.open.1, element.close.0)
            }
        })
    })
}

const fn inside_or_around((open, close): (usize, usize), around: bool) -> (usize, usize) {
    if around {
        (open, close + 1)
    } else {
        (open + 1, close)
    }
}

/// The run of graphemes of the cursor's class on its line, words and
/// punctuation one class for `long`; around adds the spaces after it, or
/// before it when none follow. `None` on a line break.
fn word(text: RopeSlice<'_>, range: Range, long: bool, around: bool) -> Option<(usize, usize)> {
    let joined = |class| match class {
        Class::Punctuation if long => Class::Word,
        class => class,
    };
    let pos = cursor::cursor_position(text, range);
    let (class, _) = motion::step(text, pos, Direction::Forward)?;
    let class = joined(class);
    if class == Class::Break {
        return None;
    }
    let run = |from: usize, direction, wanted: Class| {
        let mut at = from;
        while let Some((next, past)) = motion::step(text, at, direction)
            && joined(next) == wanted
        {
            at = past;
        }
        at
    };
    let start = run(pos, Direction::Backward, class);
    let end = run(pos, Direction::Forward, class);
    if !around || class == Class::Space {
        return Some((start, end));
    }
    let after = run(end, Direction::Forward, Class::Space);
    if after > end {
        return Some((start, after));
    }
    Some((run(start, Direction::Backward, Class::Space), end))
}

/// The lines around the cursor's that are blank as it is or not, with
/// their line breaks; around adds the blank lines after a paragraph, or
/// before it when none follow. `None` in empty text.
fn paragraph(text: RopeSlice<'_>, range: Range, around: bool) -> Option<(usize, usize)> {
    let lines = text.len_lines();
    let line = cursor::line_of(text, cursor::cursor_position(text, range));
    let is_blank = motion::blank(text, line);
    let mut first = line;
    while first > 0 && motion::blank(text, first - 1) == is_blank {
        first -= 1;
    }
    let mut last = line;
    while last + 1 < lines && motion::blank(text, last + 1) == is_blank {
        last += 1;
    }
    let start = text.line_to_char(first);
    let end = text.line_to_char(last + 1);
    if start == end {
        return None;
    }
    if !around || is_blank {
        return Some((start, end));
    }
    let mut after = last + 1;
    while after < lines && motion::blank(text, after) {
        after += 1;
    }
    let after = text.line_to_char(after);
    if after > end {
        return Some((start, after));
    }
    let mut before = first;
    while before > 0 && motion::blank(text, before - 1) {
        before -= 1;
    }
    Some((text.line_to_char(before), end))
}

pub(crate) fn one_char(text: RopeSlice<'_>, pos: usize, c: char) -> bool {
    pos < text.len_chars() && text.char(pos) == c && next_grapheme_boundary(text, pos) == pos + 1
}

/// Whether `range` is a cursor: a gap or one grapheme.
pub(crate) fn is_cursor(text: RopeSlice<'_>, range: Range) -> bool {
    range.is_empty() || next_grapheme_boundary(text, range.from()) >= range.to()
}

/// The positions of the brackets of the `pair` around `range`; a cursor
/// on one of them takes that bracket and its match.
pub(crate) fn pair_ends(
    text: RopeSlice<'_>,
    range: Range,
    pair: (char, char),
) -> Option<(usize, usize)> {
    let bound = |pos, direction| motion::scan_bound(text, pos, direction, WHOLE_FILE_LIMIT);
    let pos = cursor::cursor_position(text, range);
    let on_cursor = is_cursor(text, range);
    if on_cursor && one_char(text, pos, pair.0) {
        let close = motion::unmatched(
            text,
            pos + 1,
            Direction::Forward,
            pair,
            bound(pos, Direction::Forward),
        )?;
        return Some((pos, close));
    }
    if on_cursor && one_char(text, pos, pair.1) {
        let open = motion::unmatched(
            text,
            pos,
            Direction::Backward,
            pair,
            bound(pos, Direction::Backward),
        )?;
        return Some((open, pos));
    }
    let open = motion::unmatched(
        text,
        range.from(),
        Direction::Backward,
        pair,
        bound(range.from(), Direction::Backward),
    )?;
    let close = motion::unmatched(
        text,
        range.to(),
        Direction::Forward,
        pair,
        bound(range.to(), Direction::Forward),
    )?;
    Some((open, close))
}

fn pair(
    text: RopeSlice<'_>,
    range: Range,
    pair: (char, char),
    around: bool,
) -> Option<(usize, usize)> {
    pair_ends(text, range, pair).map(|ends| inside_or_around(ends, around))
}

fn quoted(text: RopeSlice<'_>, range: Range, quote: char, around: bool) -> Option<(usize, usize)> {
    quote_ends(text, range, quote, 1).map(|ends| inside_or_around(ends, around))
}

/// The positions of the `count`-th `quote` pair around `range` on its
/// line: the `count`-th quote before the range and the `count`-th after
/// it. A cursor on a quote pairs it with the next one when an even number
/// of quotes come before it on the line, else with the one before; that
/// pair is the first. No escapes.
pub(crate) fn quote_ends(
    text: RopeSlice<'_>,
    range: Range,
    quote: char,
    count: usize,
) -> Option<(usize, usize)> {
    let line = cursor::line_of(text, range.from());
    let start = cursor::line_start(text, line);
    let end = cursor::line_content_end(text, line);
    if range.to() > end && !range.is_empty() {
        return None;
    }
    let quotes: Vec<usize> = (start..end)
        .filter(|&at| one_char(text, at, quote))
        .collect();
    let pos = cursor::cursor_position(text, range);
    let (open, close) = match quotes.binary_search(&pos) {
        Ok(idx) if is_cursor(text, range) => {
            if idx % 2 == 0 {
                (idx, idx + 1)
            } else {
                (idx - 1, idx)
            }
        }
        _ => {
            let before = quotes.partition_point(|&at| at < range.from());
            let after = quotes.partition_point(|&at| at < range.to());
            (before.checked_sub(1)?, after)
        }
    };
    let extra = count.saturating_sub(1);
    let open = open.checked_sub(extra)?;
    let close = close.checked_add(extra)?;
    Some((quotes[open], *quotes.get(close)?))
}

#[cfg(test)]
mod tests {
    use querion_core::Rope;

    use super::*;

    fn with<T>(text: &str, f: impl FnOnce(RopeSlice<'_>) -> T) -> T {
        let rope = Rope::from_str(text);
        f(rope.slice(..))
    }

    fn block(pos: usize) -> Range {
        Range::new(pos, pos + 1)
    }

    #[test]
    fn objects_by_char() {
        assert_eq!(Object::of('f'), Some(Object::Syntax(TextObject::Function)));
        assert_eq!(Object::of(')'), Some(Object::Pair('(', ')')));
        assert_eq!(Object::of('>'), Some(Object::Pair('<', '>')));
        assert_eq!(Object::of('`'), Some(Object::Quote('`')));
        assert_eq!(Object::of('z'), None);
        let names: Vec<_> = "ftacwWp([{<\"'`mkvqisnux"
            .chars()
            .filter_map(Object::of)
            .map(Object::name)
            .collect();
        assert_eq!(
            names,
            [
                "function",
                "type",
                "argument",
                "comment",
                "word",
                "WORD",
                "paragraph",
                "( pair",
                "[ pair",
                "{ pair",
                "< pair",
                "\" pair",
                "' pair",
                "` pair",
                "bracket pair",
                "key",
                "value",
                "quote pair",
                "indentation block",
                "subword",
                "number",
                "URL",
                "tag pair"
            ]
        );
    }

    #[test]
    fn words() {
        with("ab cd.ef  gh", |t| {
            assert_eq!(word(t, block(0), false, false), Some((0, 2)));
            assert_eq!(word(t, block(1), false, true), Some((0, 3)));
            assert_eq!(word(t, block(3), false, true), Some((2, 5)));
            assert_eq!(word(t, block(5), false, false), Some((5, 6)));
            assert_eq!(word(t, block(4), true, false), Some((3, 8)));
            assert_eq!(word(t, block(4), true, true), Some((3, 10)));
            assert_eq!(word(t, block(8), false, true), Some((8, 10)));
            assert_eq!(word(t, block(11), false, true), Some((8, 12)));
        });
        with("a\n\nb", |t| {
            assert_eq!(word(t, block(2), false, false), None);
            assert_eq!(word(t, block(0), false, true), Some((0, 1)));
        });
        with("", |t| {
            assert_eq!(word(t, Range::point(0), false, false), None);
        });
    }

    #[test]
    fn paragraphs() {
        with("a\nb\n\n\nc\n", |t| {
            assert_eq!(paragraph(t, block(0), false), Some((0, 4)));
            assert_eq!(paragraph(t, block(2), true), Some((0, 6)));
            assert_eq!(paragraph(t, block(4), true), Some((4, 6)));
            assert_eq!(paragraph(t, block(6), false), Some((6, 8)));
            assert_eq!(paragraph(t, block(6), true), Some((4, 8)));
        });
        with("", |t| {
            assert_eq!(paragraph(t, Range::point(0), true), None);
        });
    }

    #[test]
    fn pairs() {
        with("(a (b) c)", |t| {
            assert_eq!(pair(t, block(1), ('(', ')'), false), Some((1, 8)));
            assert_eq!(pair(t, block(4), ('(', ')'), true), Some((3, 6)));
            assert_eq!(pair(t, block(3), ('(', ')'), false), Some((4, 5)));
            assert_eq!(pair(t, block(5), ('(', ')'), false), Some((4, 5)));
            assert_eq!(pair(t, Range::new(3, 6), ('(', ')'), true), Some((0, 9)));
            assert_eq!(pair(t, Range::new(4, 5), ('(', ')'), false), Some((4, 5)));
            assert_eq!(pair(t, block(1), ('[', ']'), false), None);
        });
        with("(a", |t| {
            assert_eq!(pair(t, block(1), ('(', ')'), false), None);
        });
        with("{[a]}", |t| {
            assert_eq!(
                plain(t, block(2), Object::AnyBracket, false, 4),
                Some((2, 3))
            );
            assert_eq!(
                plain(t, block(1), Object::AnyBracket, true, 4),
                Some((1, 4))
            );
        });
    }

    #[test]
    fn quotes() {
        with("x \"ab\" y \"cd\"", |t| {
            assert_eq!(quoted(t, block(3), '"', false), Some((3, 5)));
            assert_eq!(quoted(t, block(2), '"', true), Some((2, 6)));
            assert_eq!(quoted(t, block(5), '"', false), Some((3, 5)));
            assert_eq!(quoted(t, block(7), '"', false), Some((6, 9)));
            assert_eq!(quoted(t, block(0), '"', false), None);
            assert_eq!(quoted(t, block(9), '"', true), Some((9, 13)));
        });
        with("\"a\nb\"", |t| {
            assert_eq!(quoted(t, block(1), '"', false), None);
        });
    }

    #[test]
    fn any_quote_takes_the_nearest_and_grows() {
        with("f(\"a 'b' `c`\", 'd')", |t| {
            assert_eq!(any_quote(t, block(6), false), Some((6, 7)));
            assert_eq!(any_quote(t, block(10), true), Some((9, 12)));
            assert_eq!(any_quote(t, block(3), false), Some((3, 12)));
            assert_eq!(any_quote(t, Range::new(6, 7), false), Some((6, 7)));
            assert_eq!(any_quote(t, Range::new(5, 8), false), Some((3, 12)));
            assert_eq!(any_quote(t, Range::new(5, 8), true), Some((2, 13)));
            assert_eq!(any_quote(t, block(16), true), Some((15, 18)));
            assert_eq!(any_quote(t, block(0), true), None);
        });
    }

    #[test]
    fn elements_nest_and_grow() {
        let text = "<div><p>a <br/> b</p></div>";
        with(text, |t| {
            let at = |s: &str| text.find(s).unwrap_or_default();
            assert_eq!(
                element(t, block(at("a")), false),
                Some((at("a"), at("</p>")))
            );
            assert_eq!(
                element(t, block(at("b")), true),
                Some((at("<p>"), at("</div>")))
            );
            let inside_p = Range::new(at("a"), at("</p>"));
            assert_eq!(element(t, inside_p, false), Some((at("<p>"), at("</div>"))));
            let around_p = Range::new(at("<p>"), at("</div>"));
            assert_eq!(element(t, around_p, true), Some((0, text.len())));
            assert_eq!(element(t, Range::new(0, text.len()), true), None);
        });
        with("<a></a>", |t| {
            assert_eq!(element(t, block(1), false), Some((3, 3)));
        });
    }

    const PIECES: [&str; 10] = [
        "fn fooBar() {\n",
        "    let x = -1.5e3_f64;\n",
        "\tHTTPServer_v2 'a \"b\"'\n",
        "\n",
        "<div><p>é</p></div>",
        "(https://x.org/a_(b)).\n",
        "}\n",
        "  0xFF_u8 `c`",
        "e\u{301}\u{1f469}\u{200d}\u{1f4bb}kebab-case\r\n",
        "end\n",
    ];

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(128))]

        #[test]
        fn plain_results_are_forward_ranges_on_grapheme_bounds(
            pieces in proptest::collection::vec(0..PIECES.len(), 1..6),
            at in proptest::prelude::any::<proptest::sample::Index>(),
            len in 0..6_usize,
            around in proptest::prelude::any::<bool>(),
            select in proptest::prelude::any::<bool>(),
        ) {
            let source: String = pieces.iter().map(|&n| PIECES[n]).collect();
            let rope = Rope::from_str(&source);
            let t = rope.slice(..);
            let from = at.index(t.len_chars() + 1);
            let range = Range::new(from, (from + len).min(t.len_chars()));
            let mode = if select { Mode::Select } else { Mode::Normal };
            for object in [
                Object::AnyQuote,
                Object::Indentation,
                Object::Subword,
                Object::Number,
                Object::Url,
                Object::Tag,
            ] {
                if let Some((start, end)) = plain(t, range, object, around, 4) {
                    proptest::prop_assert!(start <= end && end <= t.len_chars(), "{object:?}");
                    let result = fit(t, snap_out(t, Range::new(start, end), mode), mode);
                    proptest::prop_assert!(result.anchor <= result.head, "{object:?}");
                    proptest::prop_assert!(
                        querion_core::grapheme::is_grapheme_boundary(t, result.from())
                            && querion_core::grapheme::is_grapheme_boundary(t, result.to()),
                        "{object:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn quote_ends_take_a_count() {
        with("* * *a* * *", |t| {
            assert_eq!(quote_ends(t, block(5), '*', 1), Some((4, 6)));
            assert_eq!(quote_ends(t, block(5), '*', 2), Some((2, 8)));
            assert_eq!(quote_ends(t, block(5), '*', 3), Some((0, 10)));
            assert_eq!(quote_ends(t, block(5), '*', 4), None);
            assert_eq!(quote_ends(t, block(4), '*', 2), Some((2, 8)));
            assert_eq!(quote_ends(t, block(6), '*', 2), Some((2, 8)));
        });
    }
}
