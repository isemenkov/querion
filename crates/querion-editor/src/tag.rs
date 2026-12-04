//! The HTML or XML element around a range, read from the plain text: no
//! grammar, so it works in any file and inside strings too.

use querion_core::{Direction, Range, RopeSlice};

use crate::cursor;
use crate::document::WHOLE_FILE_LIMIT;
use crate::motion;
use crate::object::is_cursor;

/// The char spans of an element's open tag and close tag, `<` to `>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Element {
    pub(crate) open: (usize, usize),
    pub(crate) close: (usize, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    /// `<name …>`; the span of its name.
    Open { name: (usize, usize) },
    /// `</name>`.
    Close { name: (usize, usize) },
}

fn name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')
}

/// Whether `name` is a tag name: `[A-Za-z_][A-Za-z0-9_.:-]*`.
pub(crate) fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(name_start) && chars.all(name_char)
}

/// The text up to `end`, read char by char.
struct Scan<'a> {
    text: RopeSlice<'a>,
    end: usize,
}

impl Scan<'_> {
    fn at(&self, pos: usize) -> Option<char> {
        (pos < self.end).then(|| self.text.char(pos))
    }

    fn starts(&self, pos: usize, s: &str) -> bool {
        s.chars()
            .enumerate()
            .all(|(n, c)| self.at(pos + n) == Some(c))
    }

    /// The position right after the first `s` at or after `from`.
    fn after(&self, from: usize, s: &str) -> Option<usize> {
        let first = s.chars().next()?;
        let len = s.chars().count();
        let from = from.min(self.end);
        self.text
            .chars_at(from)
            .take(self.end - from)
            .enumerate()
            .find(|&(n, c)| c == first && self.starts(from + n, s))
            .map(|(n, _)| from + n + len)
    }

    /// The end of the name starting at `from`.
    fn name_end(&self, from: usize) -> usize {
        let mut pos = from;
        while self.at(pos).is_some_and(name_char) {
            pos += 1;
        }
        pos
    }

    /// The `<` at `pos` read as a tag token, and where scanning goes on.
    /// Comments, declarations, CDATA and processing instructions are
    /// skipped whole; a `<` that starts no tag gives `None` and the next
    /// position.
    fn token(&self, pos: usize) -> (Option<Token>, usize) {
        let skip_to = |s: &str, from: usize| (None, self.after(from, s).unwrap_or(self.end));
        if self.starts(pos, "<!--") {
            return skip_to("-->", pos + 4);
        }
        if self.starts(pos, "<![CDATA[") {
            return skip_to("]]>", pos + 9);
        }
        if self.starts(pos, "<!") || self.starts(pos, "<?") {
            return skip_to(">", pos + 2);
        }
        let none = (None, pos + 1);
        if self.at(pos + 1) == Some('/') {
            if !self.at(pos + 2).is_some_and(name_start) {
                return none;
            }
            let name = (pos + 2, self.name_end(pos + 2));
            let mut at = name.1;
            while self.at(at).is_some_and(char::is_whitespace) {
                at += 1;
            }
            if self.at(at) != Some('>') {
                return none;
            }
            return (Some(Token::Close { name }), at + 1);
        }
        if !self.at(pos + 1).is_some_and(name_start) {
            return none;
        }
        let name = (pos + 1, self.name_end(pos + 1));
        if !self
            .at(name.1)
            .is_some_and(|c| c.is_whitespace() || matches!(c, '/' | '>'))
        {
            return none;
        }
        let mut at = name.1;
        let mut last = None;
        loop {
            let Some(c) = self.at(at) else {
                return none;
            };
            match c {
                '>' => break,
                '<' => return none,
                '=' => {
                    at += 1;
                    while self.at(at).is_some_and(char::is_whitespace) {
                        at += 1;
                    }
                    if let Some(quote @ ('"' | '\'')) = self.at(at) {
                        let Some(past) = self.after(at + 1, &quote.to_string()) else {
                            return none;
                        };
                        at = past;
                        last = Some(quote);
                    }
                    continue;
                }
                c if c.is_whitespace() => {}
                c => last = Some(c),
            }
            at += 1;
        }
        if last == Some('/') {
            return (None, at + 1);
        }
        (Some(Token::Open { name }), at + 1)
    }
}

fn same_name(text: RopeSlice<'_>, a: (usize, usize), b: (usize, usize)) -> bool {
    a.1 - a.0 == b.1 - b.0
        && text
            .slice(a.0..a.1)
            .chars()
            .zip(text.slice(b.0..b.1).chars())
            .all(|(x, y)| x.eq_ignore_ascii_case(&y))
}

/// The `count`-th element around `range`, innermost first: its open tag
/// ends at or before the range's start and its close tag starts at or
/// after its end, or a cursor is inside one of its tags. A close tag
/// closes the nearest open tag of its name, names compared ignoring ASCII
/// case, and open tags between them without their own close tag are
/// skipped; a close tag without an open one is ignored. Self-closing tags
/// are no elements. The scan stops at the `count`-th match and goes at
/// most `WHOLE_FILE_LIMIT` bytes away from the range.
pub(crate) fn enclosing(text: RopeSlice<'_>, range: Range, count: usize) -> Option<Element> {
    let lo = motion::scan_bound(text, range.from(), Direction::Backward, WHOLE_FILE_LIMIT);
    let end = motion::scan_bound(text, range.to(), Direction::Forward, WHOLE_FILE_LIMIT);
    let scan = Scan { text, end };
    let pos = cursor::cursor_position(text, range);
    let on_cursor = is_cursor(text, range);
    let inside = |(from, to): (usize, usize)| on_cursor && from <= pos && pos < to;
    let mut open: Vec<((usize, usize), (usize, usize))> = Vec::new();
    let mut found = 0;
    let mut at = lo;
    while at < end {
        let Some(offset) = text.chars_at(at).take(end - at).position(|c| c == '<') else {
            break;
        };
        let start = at + offset;
        let (token, next) = scan.token(start);
        at = next;
        match token {
            Some(Token::Open { name }) => open.push((name, (start, next))),
            Some(Token::Close { name }) => {
                let Some(idx) = open
                    .iter()
                    .rposition(|&(open_name, _)| same_name(text, open_name, name))
                else {
                    continue;
                };
                let element = Element {
                    open: open[idx].1,
                    close: (start, next),
                };
                open.truncate(idx);
                let around = element.open.1 <= range.from() && element.close.0 >= range.to();
                if around || inside(element.open) || inside(element.close) {
                    found += 1;
                    if found >= count {
                        return Some(element);
                    }
                }
            }
            None => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use querion_core::Rope;

    use super::*;

    fn tokens(text: &str) -> Vec<Option<Token>> {
        let rope = Rope::from_str(text);
        let scan = Scan {
            text: rope.slice(..),
            end: rope.len_chars(),
        };
        let mut out = Vec::new();
        let mut at = 0;
        while at < scan.end {
            if scan.at(at) == Some('<') {
                let (token, next) = scan.token(at);
                out.push(token);
                at = next;
            } else {
                at += 1;
            }
        }
        out
    }

    fn around(text: &str, range: Range, count: usize) -> Option<(String, String)> {
        let rope = Rope::from_str(text);
        let t = rope.slice(..);
        enclosing(t, range, count).map(|e| {
            (
                t.slice(e.open.0..e.open.1).to_string(),
                t.slice(e.close.0..e.close.1).to_string(),
            )
        })
    }

    fn pair(open: &str, close: &str) -> (String, String) {
        (open.to_owned(), close.to_owned())
    }

    fn block(pos: usize) -> Range {
        Range::new(pos, pos + 1)
    }

    #[test]
    fn names() {
        for name in ["a", "div", "_x", "svg:rect", "my-el", "a.b", "h1"] {
            assert!(is_name(name), "{name}");
        }
        for name in ["", "1a", "-a", "a b", "a>", "\u{e9}"] {
            assert!(!is_name(name), "{name}");
        }
    }

    #[test]
    fn token_kinds() {
        let open = |a, b| Some(Token::Open { name: (a, b) });
        let close = |a, b| Some(Token::Close { name: (a, b) });
        assert_eq!(tokens("<a>"), [open(1, 2)]);
        assert_eq!(tokens("</ab >"), [close(2, 4)]);
        assert_eq!(tokens("<br/><br />"), [None, None]);
        assert_eq!(tokens("<!-- <a> --><b>"), [None, open(13, 14)]);
        assert_eq!(tokens("<!DOCTYPE html><a>"), [None, open(16, 17)]);
        assert_eq!(tokens("<![CDATA[<a>]]>"), [None]);
        assert_eq!(tokens("<?xml v=\"1\"?>"), [None]);
        assert_eq!(tokens("a < b <1 </ c"), [None, None, None]);
        assert_eq!(tokens("<a+b>"), [None]);
        assert_eq!(tokens("<a href=\"x>y\" t='>'>"), [open(1, 2)]);
        assert_eq!(tokens("<a"), [None]);
        assert_eq!(tokens("<a <b>"), [None, open(4, 5)]);
    }

    #[test]
    fn innermost_element_around() {
        let text = "<div><p>ab</p> <p>cd</p></div>";
        assert_eq!(around(text, block(8), 1), Some(pair("<p>", "</p>")));
        assert_eq!(around(text, block(8), 2), Some(pair("<div>", "</div>")));
        assert_eq!(around(text, block(8), 3), None);
        assert_eq!(around(text, block(14), 1), Some(pair("<div>", "</div>")));
        assert_eq!(
            around(text, Range::new(8, 19), 1),
            Some(pair("<div>", "</div>"))
        );
        assert_eq!(
            around(text, Range::new(5, 14), 1),
            Some(pair("<div>", "</div>"))
        );
    }

    #[test]
    fn same_names_nest() {
        let text = "<b><b>x</b>y</b>";
        assert_eq!(around(text, block(6), 1), Some(pair("<b>", "</b>")));
        let rope = Rope::from_str(text);
        let inner = enclosing(rope.slice(..), block(6), 1);
        assert_eq!(inner.map(|e| (e.open, e.close)), Some(((3, 6), (7, 11))));
        let outer = enclosing(rope.slice(..), block(11), 1);
        assert_eq!(outer.map(|e| (e.open, e.close)), Some(((0, 3), (12, 16))));
        assert_eq!(around("<A>x</a>", block(3), 1), Some(pair("<A>", "</a>")));
    }

    #[test]
    fn interleaved_and_unclosed() {
        assert_eq!(
            around("<a><b>x</a></b>", block(6), 1),
            Some(pair("<a>", "</a>"))
        );
        let list = "<ul><li>one<li>two</ul>";
        assert_eq!(around(list, block(15), 1), Some(pair("<ul>", "</ul>")));
        assert_eq!(
            around("<p>a<br>b</p>", block(8), 1),
            Some(pair("<p>", "</p>"))
        );
        assert_eq!(around("x</a>y", block(0), 1), None);
        assert_eq!(around("<a>x", block(3), 1), None);
    }

    #[test]
    fn cursor_in_a_tag_takes_its_element() {
        let text = "<a><b c=\"1\">x</b></a>";
        assert_eq!(around(text, block(5), 1), Some(pair("<b c=\"1\">", "</b>")));
        assert_eq!(
            around(text, block(14), 1),
            Some(pair("<b c=\"1\">", "</b>"))
        );
        assert_eq!(around(text, block(14), 2), Some(pair("<a>", "</a>")));
        assert_eq!(around(text, block(1), 1), Some(pair("<a>", "</a>")));
        assert_eq!(around(text, Range::new(4, 6), 1), Some(pair("<a>", "</a>")));
    }

    #[test]
    fn skips_comments_and_self_closing() {
        let text = "<a><!-- </a> --><br/>x</a>";
        assert_eq!(around(text, block(21), 1), Some(pair("<a>", "</a>")));
        assert_eq!(
            around("<a>x<?pi?>y</a>", block(10), 1),
            Some(pair("<a>", "</a>"))
        );
    }

    #[test]
    fn names_with_punctuation_and_text_between() {
        let text = "<svg:g data-x=\"1\"><my.el>\u{4e2d}\u{1f469}\u{200d}\u{1f4bb}</my.el></svg:g>";
        assert_eq!(
            around(text, block(25), 1),
            Some(pair("<my.el>", "</my.el>"))
        );
        assert_eq!(
            around(text, block(25), 2),
            Some(pair("<svg:g data-x=\"1\">", "</svg:g>"))
        );
    }
}
