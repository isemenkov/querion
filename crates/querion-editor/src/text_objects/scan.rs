//! Plain text objects read from the text around a range: indentation
//! blocks, subwords, number literals and URLs.

use querion_core::{Direction, Range, RopeSlice};

use crate::cursor;
use crate::document::WHOLE_FILE_LIMIT;
use crate::motion;
use crate::text_objects::object::is_cursor;

/// The lines of the indentation block around `range` with their breaks:
/// the lines around its lines indented at least as deep as the least
/// indented of them, blank lines among them included, without blank
/// lines at either end. Around adds the less indented line before them
/// and the line after when it starts with a closing bracket or `end`. A
/// range of blank lines alone takes the deeper indent of the nearest
/// lines with content above and below. An inside equal to `range`
/// gives the block of the line before it. `None` in blank text.
pub(crate) fn indentation(
    text: RopeSlice<'_>,
    range: Range,
    around: bool,
    tab_width: usize,
) -> Option<(usize, usize)> {
    let (first, last) = if is_cursor(text, range) {
        let line = cursor::line_of(text, cursor::cursor_position(text, range));
        (line, line)
    } else {
        (
            cursor::line_of(text, range.from()),
            cursor::line_of(text, range.to() - 1),
        )
    };
    let block = Block::around(text, first, last, tab_width)?;
    let span = block.span(text, around);
    match block.header {
        Some(header)
            if !around && !is_cursor(text, range) && span == (range.from(), range.to()) =>
        {
            Block::around(text, header, header, tab_width).map(|outer| outer.span(text, false))
        }
        _ => Some(span),
    }
}

struct Block {
    start: usize,
    end: usize,
    header: Option<usize>,
    closer: Option<usize>,
}

impl Block {
    fn around(text: RopeSlice<'_>, first: usize, last: usize, tab_width: usize) -> Option<Self> {
        let lines = text.len_lines();
        let width = |line| indent_width(text, line, tab_width);
        let level = (first..=last).filter_map(width).min().or_else(|| {
            let above = (0..first).rev().find_map(width);
            let below = (last + 1..lines).find_map(width);
            above.into_iter().chain(below).max()
        })?;
        let deep = |line| width(line).is_none_or(|indent| indent >= level);
        let mut start = first;
        while start > 0 && deep(start - 1) {
            start -= 1;
        }
        let mut end = last;
        while end + 1 < lines && deep(end + 1) {
            end += 1;
        }
        let header = start.checked_sub(1);
        let closer = (end + 1 < lines && closes(text, end + 1)).then_some(end + 1);
        while start < end && width(start).is_none() {
            start += 1;
        }
        while end > start && width(end).is_none() {
            end -= 1;
        }
        width(start)?;
        Some(Self {
            start,
            end,
            header,
            closer,
        })
    }

    fn span(&self, text: RopeSlice<'_>, around: bool) -> (usize, usize) {
        let (first, last) = if around {
            (
                self.header.unwrap_or(self.start),
                self.closer.unwrap_or(self.end),
            )
        } else {
            (self.start, self.end)
        };
        (text.line_to_char(first), text.line_to_char(last + 1))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Upper,
    Lower,
    Digit,
}

fn case_of(c: char) -> Case {
    if c.is_numeric() {
        Case::Digit
    } else if c.is_uppercase() {
        Case::Upper
    } else {
        Case::Lower
    }
}

const fn separator(c: char) -> bool {
    matches!(c, '_' | '-')
}

/// The part of a `camelCase`, `PascalCase`, `snake_case` or `kebab-case`
/// word at the cursor: letters and digits split where digits start or
/// end, before a capital after a lowercase letter, and before the last
/// capital of a run followed by a lowercase letter (`HTTPServer`). A
/// cursor on a `_` or `-` takes the part after it, else the one before.
/// Around adds one separator after the part, or before it when none
/// follows, only when a part is on its other side. `None` off a word.
pub(crate) fn subword(text: RopeSlice<'_>, range: Range, around: bool) -> Option<(usize, usize)> {
    let len = text.len_chars();
    let char_at = |at: usize| (at < len).then(|| text.char(at));
    let alnum = |at: usize| char_at(at).is_some_and(char::is_alphanumeric);
    let sep = |at: usize| char_at(at).is_some_and(separator);
    let pos = cursor::cursor_position(text, range);
    let pos = if alnum(pos) {
        pos
    } else if sep(pos) && alnum(pos + 1) {
        pos + 1
    } else if sep(pos) && pos > 0 && alnum(pos - 1) {
        pos - 1
    } else {
        return None;
    };
    let case = |at: usize| case_of(text.char(at));
    let boundary = |at: usize| match (case(at - 1), case(at)) {
        (Case::Digit, Case::Digit) => false,
        (Case::Digit, _) | (_, Case::Digit) | (Case::Lower, Case::Upper) => true,
        (Case::Upper, Case::Upper) => alnum(at + 1) && case(at + 1) == Case::Lower,
        (_, Case::Lower) => false,
    };
    let mut start = pos;
    while start > 0 && alnum(start - 1) && !boundary(start) {
        start -= 1;
    }
    let mut end = pos + 1;
    while alnum(end) && !boundary(end) {
        end += 1;
    }
    if !around {
        return Some((start, end));
    }
    if sep(end) && alnum(end + 1) {
        return Some((start, end + 1));
    }
    if start >= 2 && sep(start - 1) && alnum(start - 2) {
        return Some((start - 1, end));
    }
    Some((start, end))
}

/// The bounds of `range`'s line, at most `WHOLE_FILE_LIMIT` bytes away
/// from it.
fn line_bounds(text: RopeSlice<'_>, range: Range) -> (usize, usize) {
    let line = cursor::line_of(text, range.from());
    let lo = cursor::line_start(text, line).max(motion::scan_bound(
        text,
        range.from(),
        Direction::Backward,
        WHOLE_FILE_LIMIT,
    ));
    let hi = cursor::line_content_end(text, line).min(motion::scan_bound(
        text,
        range.to(),
        Direction::Forward,
        WHOLE_FILE_LIMIT,
    ));
    (lo, hi)
}

/// Whether the span `(from, to)` holds `range`, or the cursor of a cursor.
fn holds(text: RopeSlice<'_>, range: Range, (from, to): (usize, usize)) -> bool {
    if is_cursor(text, range) {
        let pos = cursor::cursor_position(text, range);
        from <= pos && pos < to
    } else {
        from <= range.from() && range.to() <= to
    }
}

fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A number literal: its start, the end of its digits and the end of its
/// type suffix.
struct Literal {
    start: usize,
    digits: usize,
    suffix: usize,
}

/// The number literal around `range` on its line: decimal with an
/// optional fraction and exponent, or `0x` / `0o` / `0b`, `_` between
/// digits; not inside a word (`x1`). Inside is the literal without sign
/// and suffix; around adds a `-` or `+` right before it that is not a
/// binary operator and the identifier right after it (`u8`, `f64`, `n`).
pub(crate) fn number(text: RopeSlice<'_>, range: Range, around: bool) -> Option<(usize, usize)> {
    let (lo, hi) = line_bounds(text, range);
    let char_at = |at: usize| (at < hi).then(|| text.char(at));
    let mut at = lo;
    while at < hi {
        let c = text.char(at);
        if c.is_ascii_digit() {
            let literal = literal(text, at, hi);
            let sign = (at > lo && matches!(text.char(at - 1), '-' | '+'))
                .then(|| at - 1)
                .filter(|&sign| {
                    sign == lo || {
                        let before = text.char(sign - 1);
                        !(ident(before) || matches!(before, ')' | ']'))
                    }
                });
            let outer = (sign.unwrap_or(literal.start), literal.suffix);
            if holds(text, range, outer) {
                return Some(if around {
                    outer
                } else {
                    (literal.start, literal.digits)
                });
            }
            at = literal.suffix;
        } else if ident(c) {
            while char_at(at).is_some_and(ident) {
                at += 1;
            }
        } else {
            at += 1;
        }
    }
    None
}

fn literal(text: RopeSlice<'_>, start: usize, hi: usize) -> Literal {
    let char_at = |at: usize| (at < hi).then(|| text.char(at));
    let run = |from: usize, digit: fn(char) -> bool| {
        let mut end = from;
        while char_at(end).is_some_and(|c| digit(c) || c == '_') {
            end += 1;
        }
        end
    };
    let decimal: fn(char) -> bool = |c| c.is_ascii_digit();
    let radix: Option<fn(char) -> bool> = match (char_at(start), char_at(start + 1)) {
        (Some('0'), Some('x' | 'X')) => Some(|c| c.is_ascii_hexdigit()),
        (Some('0'), Some('o' | 'O')) => Some(|c| matches!(c, '0'..='7')),
        (Some('0'), Some('b' | 'B')) => Some(|c| matches!(c, '0' | '1')),
        _ => None,
    };
    let mut end = match radix {
        Some(digit) if char_at(start + 2).is_some_and(digit) => run(start + 2, digit),
        _ => {
            let mut end = run(start, decimal);
            if char_at(end) == Some('.') && char_at(end + 1).is_some_and(decimal) {
                end = run(end + 1, decimal);
            }
            if matches!(char_at(end), Some('e' | 'E')) {
                let sign = usize::from(matches!(char_at(end + 1), Some('+' | '-')));
                if char_at(end + 1 + sign).is_some_and(decimal) {
                    end = run(end + 1 + sign, decimal);
                }
            }
            end
        }
    };
    let mut suffix = end;
    while char_at(suffix).is_some_and(ident) {
        suffix += 1;
    }
    while end > start + 1 && text.char(end - 1) == '_' {
        end -= 1;
    }
    Literal {
        start,
        digits: end,
        suffix,
    }
}

fn url_end_bracket(c: char) -> Option<char> {
    match c {
        ')' => Some('('),
        ']' => Some('['),
        '}' => Some('{'),
        _ => None,
    }
}

/// The URL around `range` on its line: a scheme of letters, digits, `+`,
/// `.` and `-` starting with a letter, `://`, then the characters up to
/// whitespace, a quote, `<`, `>` or a closing bracket without its opening
/// one, without the `.` `,` `;` `:` `!` `?` it ends with.
pub(crate) fn url(text: RopeSlice<'_>, range: Range) -> Option<(usize, usize)> {
    let (lo, hi) = line_bounds(text, range);
    let char_at = |at: usize| (at < hi).then(|| text.char(at));
    let scheme_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-');
    let mut at = lo;
    while at + 3 <= hi {
        if !(text.char(at) == ':' && char_at(at + 1) == Some('/') && char_at(at + 2) == Some('/')) {
            at += 1;
            continue;
        }
        let mut start = at;
        while start > lo && scheme_char(text.char(start - 1)) {
            start -= 1;
        }
        while start < at && !text.char(start).is_ascii_alphabetic() {
            start += 1;
        }
        let mut end = at + 3;
        let mut open = Vec::new();
        while let Some(c) = char_at(end) {
            if c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>') {
                break;
            }
            if matches!(c, '(' | '[' | '{') {
                open.push(c);
            } else if let Some(opener) = url_end_bracket(c) {
                if open.last() != Some(&opener) {
                    break;
                }
                open.pop();
            }
            end += 1;
        }
        while end > at + 3 && matches!(text.char(end - 1), '.' | ',' | ';' | ':' | '!' | '?') {
            end -= 1;
        }
        if start < at && end > at + 3 && holds(text, range, (start, end)) {
            return Some((start, end));
        }
        at = end.max(at + 1);
    }
    None
}

/// The width in cells of the spaces and tabs `line` starts with, a tab
/// reaching the next multiple of `tab_width`; `None` for a line of
/// whitespace alone.
fn indent_width(text: RopeSlice<'_>, line: usize, tab_width: usize) -> Option<usize> {
    if line >= text.len_lines() {
        return None;
    }
    let tab_width = tab_width.max(1);
    let mut width = 0;
    for c in text.line(line).chars() {
        match c {
            ' ' => width += 1,
            '\t' => width = (width / tab_width + 1) * tab_width,
            '\n' | '\r' => return None,
            _ => return Some(width),
        }
    }
    None
}

/// Whether `line` starts, after its indentation, with a closing bracket
/// or the word `end`.
fn closes(text: RopeSlice<'_>, line: usize) -> bool {
    let mut chars = text
        .line(line)
        .chars()
        .skip_while(|&c| matches!(c, ' ' | '\t'));
    match chars.next() {
        Some('}' | ')' | ']') => true,
        Some('e') => {
            chars.next() == Some('n')
                && chars.next() == Some('d')
                && chars
                    .next()
                    .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::ops;

    use querion_core::Rope;

    use super::*;

    /// `marked` without its `^` marks and with `[` `]` around what `f`
    /// gives: for the char after one `^`, or between two.
    fn at(marked: &str, f: impl FnOnce(RopeSlice<'_>, Range) -> Option<(usize, usize)>) -> String {
        let (before, after) = marked.split_once('^').unwrap_or((marked, ""));
        let from = before.chars().count();
        let (range, source) = if let Some((inner, rest)) = after.split_once('^') {
            (
                Range::new(from, from + inner.chars().count()),
                format!("{before}{inner}{rest}"),
            )
        } else {
            (Range::new(from, from + 1), format!("{before}{after}"))
        };
        let rope = Rope::from_str(&source);
        let Some((from, to)) = f(rope.slice(..), range) else {
            return source;
        };
        let chars: Vec<char> = source.chars().collect();
        let part = |r: ops::Range<usize>| chars[r].iter().collect::<String>();
        format!(
            "{}[{}]{}",
            part(0..from),
            part(from..to),
            part(to..chars.len())
        )
    }

    fn indent(marked: &str, around: bool) -> String {
        at(marked, |t, r| indentation(t, r, around, 4))
    }

    #[test]
    fn python_blocks() {
        let source = "def f():\n    a\n\n    ^b\n\nx = 1\n";
        assert_eq!(
            indent(source, false),
            "def f():\n[    a\n\n    b\n]\nx = 1\n"
        );
        assert_eq!(
            indent(source, true),
            "[def f():\n    a\n\n    b\n]\nx = 1\n"
        );
    }

    #[test]
    fn brace_and_end_blocks_take_their_closer() {
        assert_eq!(
            indent("fn f() {\n    ^a\n}\nb\n", true),
            "[fn f() {\n    a\n}\n]b\n"
        );
        assert_eq!(
            indent("fn f() {\n    ^a\n}\nb\n", false),
            "fn f() {\n[    a\n]}\nb\n"
        );
        assert_eq!(
            indent("if x then\n  ^a\n  b\nend\n", true),
            "[if x then\n  a\n  b\nend\n]"
        );
        assert_eq!(
            indent("if x then\n  ^a\nendless\n", true),
            "[if x then\n  a\n]endless\n"
        );
    }

    #[test]
    fn blank_lines_take_the_deeper_neighbour() {
        assert_eq!(
            indent("a:\n    b\n^\n    c\nd\n", false),
            "a:\n[    b\n\n    c\n]d\n"
        );
        assert_eq!(indent("a:\n    b\n^\nd\n", false), "a:\n[    b\n]\nd\n");
        assert_eq!(indent("^\n\n", false), "\n\n");
    }

    #[test]
    fn tabs_count_by_width() {
        assert_eq!(
            indent("a\n\t^b\n    c\n  d\n", false),
            "a\n[\tb\n    c\n]  d\n"
        );
    }

    #[test]
    fn repeating_grows_to_the_enclosing_block() {
        let source = "fn f() {\n    if x {\n        a\n    }\n}\n";
        assert_eq!(
            indent("fn f() {\n    if x {\n^        a\n^    }\n}\n", false),
            "fn f() {\n[    if x {\n        a\n    }\n]}\n"
        );
        assert_eq!(
            indent("fn f() {\n^    if x {\n        a\n    }\n^}\n", true),
            "[fn f() {\n    if x {\n        a\n    }\n}\n]"
        );
        assert_eq!(indent(&format!("^{source}^"), false), format!("[{source}]"));
    }

    fn sub(marked: &str, around: bool) -> String {
        at(marked, |t, r| subword(t, r, around))
    }

    #[test]
    fn subwords() {
        assert_eq!(sub("foo^Bar", false), "foo[Bar]");
        assert_eq!(sub("f^ooBar", false), "[foo]Bar");
        assert_eq!(sub("HTTP^Server", false), "HTTP[Server]");
        assert_eq!(sub("H^TTPServer", false), "[HTTP]Server");
        assert_eq!(sub("foo_^bar_baz", false), "foo_[bar]_baz");
        assert_eq!(sub("foo_^bar_baz", true), "foo_[bar_]baz");
        assert_eq!(sub("foo_bar_^baz", true), "foo_bar[_baz]");
        assert_eq!(sub("SCREAMING_^CASE", true), "SCREAMING[_CASE]");
        assert_eq!(sub("kebab-^case", false), "kebab-[case]");
        assert_eq!(sub("^kebab-case", true), "[kebab-]case");
        assert_eq!(sub("foo^_bar", false), "foo_[bar]");
        assert_eq!(sub("foo^_ x", false), "[foo]_ x");
        assert_eq!(sub("utf8^Decode", false), "utf8[Decode]");
        assert_eq!(sub("ut^f8", false), "[utf]8");
        assert_eq!(sub("utf^8x", false), "utf[8]x");
        assert_eq!(sub("_^foo", true), "_[foo]");
        assert_eq!(sub("a ^ b", false), "a  b");
    }

    fn num(marked: &str, around: bool) -> String {
        at(marked, |t, r| number(t, r, around))
    }

    #[test]
    fn numbers() {
        assert_eq!(num("x = -1.^5e3;", false), "x = -[1.5e3];");
        assert_eq!(num("x = -1.^5e3;", true), "x = [-1.5e3];");
        assert_eq!(num("x = ^0xFF_u8;", false), "x = [0xFF]_u8;");
        assert_eq!(num("x = 0xFF_u^8;", true), "x = [0xFF_u8];");
        assert_eq!(num("^1_000", false), "[1_000]");
        assert_eq!(num("x^1", false), "x1");
        assert_eq!(num("a-^1", true), "a-[1]");
        assert_eq!(num("(-^1)", true), "([-1])");
        assert_eq!(num("0..^10", false), "0..[10]");
        assert_eq!(num("^1.max(2)", false), "[1].max(2)");
        assert_eq!(num("1e+^9f64", true), "[1e+9f64]");
        assert_eq!(num("0b10^12", false), "[0b101]2");
        assert_eq!(num("10^n", true), "[10n]");
        assert_eq!(num("^0x", false), "[0]x");
        assert_eq!(num("a ^b", false), "a b");
    }

    fn link(marked: &str) -> String {
        at(marked, url)
    }

    #[test]
    fn urls() {
        assert_eq!(
            link("see (https://x.org/^a_(b)) now."),
            "see ([https://x.org/a_(b)]) now."
        );
        assert_eq!(link("at ^https://x.org/a."), "at [https://x.org/a].");
        assert_eq!(link("\"git+ssh://h/^r\" x"), "\"[git+ssh://h/r]\" x");
        assert_eq!(link("<http://^a>"), "<[http://a]>");
        assert_eq!(link("(^http://a)"), "([http://a])");
        assert_eq!(link("x ^:// y"), "x :// y");
        assert_eq!(link("http://a ^b"), "http://a b");
        assert_eq!(link("a http://b c ^http://d"), "a http://b c [http://d]");
    }

    #[test]
    fn indent_widths_reach_the_next_tab_stop_and_ignore_blank_lines() {
        let text = Rope::from_str("\tx\n  \ty\n    z\n \n");
        let widths = |tab| {
            (0..5)
                .map(|line| indent_width(text.slice(..), line, tab))
                .collect::<Vec<_>>()
        };
        assert_eq!(widths(4), [Some(4), Some(4), Some(4), None, None]);
        assert_eq!(widths(8), [Some(8), Some(8), Some(4), None, None]);
    }

    #[test]
    fn closing_lines_start_with_a_bracket_or_the_word_end() {
        let text = Rope::from_str("  }\n)\nend\nending()\n  end;\nx\n");
        let closing: Vec<bool> = (0..6).map(|line| closes(text.slice(..), line)).collect();
        assert_eq!(closing, [true, true, true, false, true, false]);
    }
}
