//! Regex search over a rope, in char offsets. Matches are never empty and
//! always widened to grapheme boundaries.

use std::error::Error;
use std::fmt;

use regex_cursor::engines::meta::{Cache, Regex};
use regex_cursor::regex_automata::util::interpolate;
use regex_cursor::regex_automata::util::syntax;
use regex_cursor::regex_automata::{Match, PatternID};
use regex_cursor::{Input, RopeyCursor};
use regex_syntax::ast::{self, Ast, ClassSetItem};

use crate::change::Edit;
use crate::grapheme::{snap_to_grapheme_next, snap_to_grapheme_prev};
use crate::selection::Range;
use crate::text::RopeSlice;

/// The first window a backward search scans before doubling it.
const BACK_WINDOW: usize = 64 * 1024;

/// Why a pattern does not compile: the regex parser's message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchError(String);

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for SearchError {}

/// A compiled pattern: multi-line, `^` and `$` at `\n`, `\r\n` and lone
/// `\r` breaks, Unicode on, and case-insensitive unless the pattern has
/// an uppercase letter.
#[derive(Debug, Clone)]
pub struct Query {
    pattern: String,
    regex: Regex,
    ignores_case: bool,
}

impl Query {
    /// # Errors
    ///
    /// `SearchError` with the parser's message for an invalid pattern.
    pub fn new(pattern: &str) -> Result<Self, SearchError> {
        let ignores_case = !has_uppercase(pattern);
        let config = syntax::Config::new()
            .multi_line(true)
            .crlf(true)
            .unicode(true)
            .case_insensitive(ignores_case);
        let regex = Regex::builder()
            .syntax(config)
            .build(pattern)
            .map_err(|err| {
                let message = match err.syntax_error() {
                    Some(regex_syntax::Error::Parse(err)) => err.kind().to_string(),
                    Some(regex_syntax::Error::Translate(err)) => err.kind().to_string(),
                    Some(err) => err.to_string(),
                    None if err.size_limit().is_some() => "the pattern is too large".to_owned(),
                    None => err.to_string(),
                };
                SearchError(message)
            })?;
        Ok(Self {
            pattern: pattern.to_owned(),
            regex,
            ignores_case,
        })
    }

    #[must_use]
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// Whether letters match either case: the pattern has no uppercase
    /// letter.
    #[must_use]
    pub const fn ignores_case(&self) -> bool {
        self.ignores_case
    }
}

/// Whether a literal of the pattern is an uppercase letter; escapes such
/// as `\W` and class names such as `\p{Greek}` do not count.
fn has_uppercase(pattern: &str) -> bool {
    struct Upper(bool);

    impl ast::Visitor for Upper {
        type Output = bool;
        type Err = ();

        fn finish(self) -> Result<bool, ()> {
            Ok(self.0)
        }

        fn visit_pre(&mut self, ast: &Ast) -> Result<(), ()> {
            if let Ast::Literal(lit) = ast {
                self.0 |= lit.c.is_uppercase();
            }
            Ok(())
        }

        fn visit_class_set_item_pre(&mut self, item: &ClassSetItem) -> Result<(), ()> {
            match item {
                ClassSetItem::Literal(lit) => self.0 |= lit.c.is_uppercase(),
                ClassSetItem::Range(range) => {
                    self.0 |= range.start.c.is_uppercase() || range.end.c.is_uppercase();
                }
                _ => {}
            }
            Ok(())
        }
    }

    ast::parse::Parser::new()
        .parse(pattern)
        .ok()
        .and_then(|ast| ast::visit(&ast, Upper(false)).ok())
        .unwrap_or_else(|| pattern.chars().any(char::is_uppercase))
}

/// `text` with every regex meta character escaped.
#[must_use]
pub fn escape(text: &str) -> String {
    regex_syntax::escape(text)
}

/// A match a search went to, and whether it wrapped around the text end
/// to find it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub range: Range,
    pub wrapped: bool,
}

/// Every match of a text in order, and whether more were left out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AllMatches {
    pub ranges: Vec<Range>,
    pub capped: bool,
}

fn input(text: RopeSlice<'_>, start: usize, end: usize) -> Input<RopeyCursor<'_>> {
    let mut input = Input::new(RopeyCursor::at(text, start));
    input.set_span(start..end);
    input
}

/// Where the next search of a scan over `..end` starts. Each search gets
/// a fresh input: `regex-cursor` 0.1.5's own iterators reuse one cursor
/// and in some texts lose a match starting right at the previous one's
/// end, such as `"\u{301}é\u{301}"` twice in a row.
struct Scan<'a> {
    text: RopeSlice<'a>,
    at: Option<usize>,
    end: usize,
}

impl<'a> Scan<'a> {
    const fn new(text: RopeSlice<'a>, start: usize, end: usize) -> Self {
        Self {
            text,
            at: Some(start),
            end,
        }
    }

    fn input(&self) -> Option<Input<RopeyCursor<'a>>> {
        self.at.map(|at| input(self.text, at, self.end))
    }

    /// Moves past what the last search found, one char on after an empty
    /// match; the match unless it is empty.
    fn pass(&mut self, found: Option<Match>) -> Option<Match> {
        match found {
            Some(m) if !m.is_empty() => {
                self.at = Some(m.end());
                return found;
            }
            Some(m) if m.end() < self.end => {
                let next = self.text.char_to_byte(self.text.byte_to_char(m.end()) + 1);
                self.at = Some(next).filter(|&next| next <= self.end);
            }
            _ => self.at = None,
        }
        None
    }
}

struct Matches<'a> {
    scan: Scan<'a>,
    regex: &'a Regex,
    cache: Cache,
}

impl Iterator for Matches<'_> {
    type Item = Match;

    fn next(&mut self) -> Option<Match> {
        loop {
            let mut input = self.scan.input()?;
            let found = self.regex.search_with(&mut self.cache, &mut input);
            if let Some(m) = self.scan.pass(found) {
                return Some(m);
            }
        }
    }
}

fn matches<'a>(
    text: RopeSlice<'a>,
    query: &'a Query,
    start: usize,
    end: usize,
) -> impl Iterator<Item = Match> + 'a {
    Matches {
        scan: Scan::new(text, start, end),
        regex: &query.regex,
        cache: query.regex.create_cache(),
    }
}

fn widen(text: RopeSlice<'_>, m: Match) -> Range {
    Range::new(
        snap_to_grapheme_prev(text, text.byte_to_char(m.start())),
        snap_to_grapheme_next(text, text.byte_to_char(m.end())),
    )
}

/// Ranges sorted by start, overlapping ones merged.
fn merge(ranges: &mut Vec<Range>, range: Range) {
    match ranges.last_mut() {
        Some(last) if range.from() < last.to() => {
            *last = Range::new(last.from(), last.to().max(range.to()));
        }
        _ => ranges.push(range),
    }
}

fn byte_of(text: RopeSlice<'_>, char_idx: usize) -> usize {
    text.char_to_byte(char_idx.min(text.len_chars()))
}

/// The first match starting at or after `from`, else the first one from
/// the text start, scanning at most about `bound` bytes in all.
#[must_use]
pub fn find_next(text: RopeSlice<'_>, query: &Query, from: usize, bound: usize) -> Option<Found> {
    let len = text.len_bytes();
    let start = byte_of(text, from);
    let end = start.saturating_add(bound).min(len);
    if let Some(m) = matches(text, query, start, end).next() {
        return Some(Found {
            range: widen(text, m),
            wrapped: false,
        });
    }
    if end < len {
        return None;
    }
    let budget = bound - (len - start);
    let m = matches(text, query, 0, budget.min(len)).next()?;
    Some(Found {
        range: widen(text, m),
        wrapped: true,
    })
}

/// The last match ending at or before `from`, else the last one of the
/// text, scanning at most about `bound` bytes in all. It is the last one
/// forward iteration from the text start finds, except for a match
/// crossing lines that such iteration would skip.
#[must_use]
pub fn find_prev(text: RopeSlice<'_>, query: &Query, from: usize, bound: usize) -> Option<Found> {
    find_prev_in(text, query, from, bound, BACK_WINDOW)
}

fn find_prev_in(
    text: RopeSlice<'_>,
    query: &Query,
    from: usize,
    bound: usize,
    window: usize,
) -> Option<Found> {
    let len = text.len_bytes();
    let end = byte_of(text, from);
    let limit = end.saturating_sub(bound);
    if let Some(m) = last_match(text, query, end, limit, window) {
        return Some(Found {
            range: widen(text, m),
            wrapped: false,
        });
    }
    if limit > 0 {
        return None;
    }
    let budget = bound - end;
    let m = last_match(text, query, len, len.saturating_sub(budget), window)?;
    Some(Found {
        range: widen(text, m),
        wrapped: true,
    })
}

/// The last match ending at or before byte `end`, not starting before
/// `limit`. Windows start at line starts and double; a hit counts once it
/// starts past its window's first line, where a match from before the
/// window cannot have changed what iteration finds, or the window reached
/// `limit`.
fn last_match(
    text: RopeSlice<'_>,
    query: &Query,
    end: usize,
    limit: usize,
    window: usize,
) -> Option<Match> {
    let mut size = window.max(1);
    loop {
        let want = end.saturating_sub(size).max(limit);
        let line = text.byte_to_line(want);
        let start = text.line_to_byte(line).max(limit);
        let first_line_end = text.line_to_byte((line + 1).min(text.len_lines()));
        let last = matches(text, query, start, end).last();
        match last {
            Some(m) if start == limit || m.start() >= first_line_end => return Some(m),
            _ if start == limit => return None,
            _ => size = size.saturating_mul(2),
        }
    }
}

/// Every match from the text start, at most `cap`, scanning at most
/// `bound` bytes.
#[must_use]
pub fn find_all(text: RopeSlice<'_>, query: &Query, bound: usize, cap: usize) -> AllMatches {
    let end = bound.min(text.len_bytes());
    let mut all = AllMatches::default();
    for m in matches(text, query, 0, end) {
        if all.ranges.len() == cap {
            all.capped = true;
            break;
        }
        merge(&mut all.ranges, widen(text, m));
    }
    all
}

/// The matches inside `range`; the text around it counts for `^`, `$`
/// and `\b`.
#[must_use]
pub fn matches_in(text: RopeSlice<'_>, query: &Query, range: Range) -> Vec<Range> {
    let (start, end) = (byte_of(text, range.from()), byte_of(text, range.to()));
    let mut ranges = Vec::new();
    for m in matches(text, query, start, end) {
        merge(&mut ranges, widen(text, m));
    }
    ranges
}

/// An edit for every match inside `range`, as `matches_in` finds them but
/// not widened: the match replaced by `replacement` with `$1`, `${name}`
/// and `$$` filled in from its groups.
#[must_use]
pub fn replacements(
    text: RopeSlice<'_>,
    query: &Query,
    range: Range,
    replacement: &str,
) -> Vec<Edit> {
    let (start, end) = (byte_of(text, range.from()), byte_of(text, range.to()));
    let mut edits = Vec::new();
    let mut scan = Scan::new(text, start, end);
    let mut cache = query.regex.create_cache();
    let mut caps = query.regex.create_captures();
    while let Some(mut input) = scan.input() {
        query
            .regex
            .search_captures_with(&mut cache, &mut input, &mut caps);
        let Some(m) = scan.pass(caps.get_match()) else {
            continue;
        };
        let mut value = String::new();
        interpolate::string(
            replacement,
            |group, dst| {
                if let Some(span) = caps.get_group(group) {
                    dst.extend(text.byte_slice(span.start..span.end).chunks());
                }
            },
            |name| caps.group_info().to_index(PatternID::ZERO, name),
            &mut value,
        );
        edits.push(Edit::replace(
            text.byte_to_char(m.start()),
            text.byte_to_char(m.end()),
            value,
        ));
    }
    edits
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::change::ChangeSet;
    use crate::text::Rope;

    const ALL: usize = usize::MAX;

    fn query(pattern: &str) -> Query {
        Query::new(pattern).unwrap_or_else(|err| panic!("{pattern}: {err}"))
    }

    const fn r(from: usize, to: usize) -> Range {
        Range::new(from, to)
    }

    fn all(text: &str, pattern: &str) -> Vec<(usize, usize)> {
        let rope = Rope::from_str(text);
        find_all(rope.slice(..), &query(pattern), ALL, ALL)
            .ranges
            .iter()
            .map(|range| (range.from(), range.to()))
            .collect()
    }

    fn next(text: &str, pattern: &str, from: usize) -> Option<(usize, usize, bool)> {
        let rope = Rope::from_str(text);
        find_next(rope.slice(..), &query(pattern), from, ALL)
            .map(|found| (found.range.from(), found.range.to(), found.wrapped))
    }

    fn prev(text: &str, pattern: &str, from: usize) -> Option<(usize, usize, bool)> {
        let rope = Rope::from_str(text);
        find_prev(rope.slice(..), &query(pattern), from, ALL)
            .map(|found| (found.range.from(), found.range.to(), found.wrapped))
    }

    #[test]
    fn smart_case() {
        assert_eq!(all("Foo foo FOO", "foo"), [(0, 3), (4, 7), (8, 11)]);
        assert_eq!(all("Foo foo FOO", "Foo"), [(0, 3)]);
        assert_eq!(all("Foo foo FOO", "(?-i)foo"), [(4, 7)]);
        assert_eq!(all("a-B c", r"\W"), [(1, 2), (3, 4)]);
        assert_eq!(all("a-B c", r"[A-Z]"), [(2, 3)]);
        assert_eq!(all("ΑΒγ", r"\p{Greek}"), [(0, 1), (1, 2), (2, 3)]);
        assert_eq!(all("Ärger ärger", "ärger"), [(0, 5), (6, 11)]);
        assert_eq!(all("Ärger ärger", "Ärger"), [(0, 5)]);
        assert!(has_uppercase("a[B]"));
        assert!(!has_uppercase(r"\S\D\B\pL"));
        assert!(has_uppercase("[A-z]"));
        assert!(has_uppercase("[0-Z]"));
        assert!(!has_uppercase("[0-z]"));
        assert!(query("foo").ignores_case());
        assert!(query(r"\W").ignores_case());
        assert!(!query("Foo").ignores_case());
    }

    #[test]
    fn unicode_classes() {
        assert_eq!(all("ab12 ٣", r"\d+"), [(2, 4), (5, 6)]);
        assert_eq!(all("über straße", r"\w+"), [(0, 4), (5, 11)]);
        assert_eq!(all("x ünd y", r"\bünd\b"), [(2, 5)]);
    }

    #[test]
    fn line_anchors_on_every_break() {
        let text = "ab\ncd\r\nef\rgh";
        assert_eq!(all(text, "^."), [(0, 1), (3, 4), (7, 8), (10, 11)]);
        assert_eq!(all(text, ".$"), [(1, 2), (4, 5), (8, 9), (11, 12)]);
        assert_eq!(all(text, "d$"), [(4, 5)]);
        assert_eq!(all(text, "^c"), [(3, 4)]);
        assert_eq!(all("a\r\nb", r"\n"), [(1, 3)]);
    }

    #[test]
    fn invalid_patterns_name_the_problem() {
        let err = Query::new("a(b").err().map(|err| err.to_string());
        assert_eq!(err.as_deref(), Some("unclosed group"));
        let err = Query::new("[z-a]").err().map(|err| err.to_string());
        assert_eq!(
            err.as_deref(),
            Some("invalid character class range, the start must be <= the end")
        );
        let err = Query::new(r"\p{Nope}").err().map(|err| err.to_string());
        assert_eq!(err.as_deref(), Some("Unicode property not found"));
        assert_eq!(query("a+").pattern(), "a+");
    }

    #[test]
    fn next_from_inside_before_and_after_matches() {
        let text = "foo bar foo";
        assert_eq!(next(text, "foo", 0), Some((0, 3, false)));
        assert_eq!(next(text, "foo", 1), Some((8, 11, false)));
        assert_eq!(next(text, "foo", 3), Some((8, 11, false)));
        assert_eq!(next(text, "foo", 8), Some((8, 11, false)));
        assert_eq!(next(text, "foo", 9), Some((0, 3, true)));
        assert_eq!(next(text, "foo", 11), Some((0, 3, true)));
        assert_eq!(next(text, "foo", 99), Some((0, 3, true)));
        assert_eq!(next(text, "baz", 0), None);
        assert_eq!(next("", "a", 0), None);
    }

    #[test]
    fn prev_from_inside_before_and_after_matches() {
        let text = "foo bar foo";
        assert_eq!(prev(text, "foo", 11), Some((8, 11, false)));
        assert_eq!(prev(text, "foo", 10), Some((0, 3, false)));
        assert_eq!(prev(text, "foo", 3), Some((0, 3, false)));
        assert_eq!(prev(text, "foo", 2), Some((8, 11, true)));
        assert_eq!(prev(text, "foo", 0), Some((8, 11, true)));
        assert_eq!(prev(text, "baz", 11), None);
        assert_eq!(prev("", "a", 0), None);
    }

    #[test]
    fn the_bound_cuts_scans_short() {
        let rope = Rope::from_str("xxxxxxxxxx foo");
        let text = rope.slice(..);
        let q = query("foo");
        assert_eq!(find_next(text, &q, 0, 5), None);
        assert_eq!(find_next(text, &q, 0, 14).map(|f| f.range), Some(r(11, 14)));
        assert_eq!(find_next(text, &q, 12, 2), None);
        assert_eq!(find_next(text, &q, 12, 13), None);
        assert_eq!(
            find_next(rope.slice(..), &q, 12, 16).map(|f| f.wrapped),
            Some(true)
        );
        let rope = Rope::from_str("foo xxxxxxxxxx");
        let text = rope.slice(..);
        assert_eq!(find_prev(text, &q, 14, 5), None);
        assert_eq!(find_prev(text, &q, 14, 14).map(|f| f.range), Some(r(0, 3)));
        assert_eq!(find_prev(text, &q, 2, 2), None);
        assert_eq!(find_prev(text, &q, 2, 13), None);
        assert_eq!(find_prev(text, &q, 2, 16).map(|f| f.wrapped), Some(true));
        let rope = Rope::from_str("foo foo foo");
        let all = find_all(rope.slice(..), &q, 7, ALL);
        assert_eq!(all.ranges, [r(0, 3), r(4, 7)]);
    }

    #[test]
    fn empty_matches_are_skipped() {
        assert_eq!(all("ab", "x*"), []);
        assert_eq!(all("a\nb", "^"), []);
        assert_eq!(all("baab", "a*"), [(1, 3)]);
        assert_eq!(next("ab", "x*", 0), None);
        assert_eq!(prev("ab", "x*", 2), None);
    }

    #[test]
    fn matches_widen_to_whole_graphemes() {
        assert_eq!(all("e\u{301}x", "e"), [(0, 2)]);
        assert_eq!(all("e\u{301}x", "\u{301}"), [(0, 2)]);
        assert_eq!(all("a👩\u{200d}💻b", "💻"), [(1, 4)]);
        assert_eq!(all("a\r\nb", r"\r"), [(1, 3)]);
        assert_eq!(all("e\u{301}\u{301}", "\u{301}"), [(0, 3)]);
    }

    #[test]
    fn matches_across_chunks() {
        let text = format!("{}needle{}needle", "x".repeat(3000), "y".repeat(5000));
        let rope = Rope::from_str(&text);
        assert!(rope.chunks().count() > 10);
        assert_eq!(all(&text, "needle"), [(3000, 3006), (8006, 8012)]);
        assert_eq!(next(&text, "needle", 3001), Some((8006, 8012, false)));
        assert_eq!(prev(&text, "needle", 8011), Some((3000, 3006, false)));
        let wide = format!("{}é😀{}", "x".repeat(4093), "z".repeat(4000));
        assert_eq!(all(&wide, "é😀"), [(4093, 4095)]);
        assert_eq!(all(&wide, r"\bé"), []);
        assert_eq!(
            all(&wide, r"x\B"),
            (0..4093).map(|n| (n, n + 1)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn find_all_caps() {
        let rope = Rope::from_str("aaaa");
        let text = rope.slice(..);
        let q = query("a");
        let capped = find_all(text, &q, ALL, 2);
        assert_eq!(capped.ranges, [r(0, 1), r(1, 2)]);
        assert!(capped.capped);
        let exact = find_all(text, &q, ALL, 4);
        assert_eq!(exact.ranges.len(), 4);
        assert!(!exact.capped);
    }

    #[test]
    fn matches_in_a_range() {
        let rope = Rope::from_str("foo foo foo\nfoo");
        let text = rope.slice(..);
        let q = query("foo");
        assert_eq!(matches_in(text, &q, r(1, 11)), [r(4, 7), r(8, 11)]);
        assert_eq!(matches_in(text, &q, r(10, 2)), [r(4, 7)]);
        assert_eq!(matches_in(text, &q, r(4, 4)), []);
        assert_eq!(matches_in(text, &query("^foo"), r(1, 15)), [r(12, 15)]);
        assert_eq!(matches_in(text, &query(r"\bo"), r(1, 3)), []);
    }

    #[test]
    fn replacements_fill_in_groups() {
        let rope = Rope::from_str("k1=v1 k2=v2");
        let text = rope.slice(..);
        let edits = replacements(text, &query(r"(\w+)=(?P<v>\w+)"), r(0, 11), "${v}:$1$$");
        assert_eq!(
            edits,
            [
                Edit::replace(0, 5, "v1:k1$"),
                Edit::replace(6, 11, "v2:k2$")
            ]
        );
        let edits = replacements(text, &query("x*"), r(0, 11), "y");
        assert_eq!(edits, []);
        let edits = replacements(text, &query(r"(\d)"), r(0, 5), "<$2$9>");
        assert_eq!(
            edits,
            [Edit::replace(1, 2, "<>"), Edit::replace(4, 5, "<>")]
        );
        let rope = Rope::from_str("e\u{301}");
        let edits = replacements(rope.slice(..), &query("e"), r(0, 2), "a");
        assert_eq!(edits, [Edit::replace(0, 1, "a")]);
        assert!(ChangeSet::from_edits(2, edits).is_ok());
    }

    #[test]
    fn a_match_right_at_the_previous_end_is_found() {
        let text = "\u{301}é\u{301}\u{301}é\u{301}";
        let pattern = "\u{301}é\u{301}";
        assert_eq!(all(text, pattern), [(0, 6)]);
        assert_eq!(next(text, pattern, 0), Some((0, 4, false)));
        assert_eq!(next(text, pattern, 3), Some((1, 6, false)));
        assert_eq!(prev(text, pattern, 6), Some((1, 6, false)));
        let rope = Rope::from_str(text);
        let slice = rope.slice(..);
        let q = query(pattern);
        assert_eq!(matches_in(slice, &q, r(0, 6)), [r(0, 6)]);
        assert_eq!(
            replacements(slice, &q, r(0, 6), "x"),
            [Edit::replace(0, 3, "x"), Edit::replace(3, 6, "x")]
        );
    }

    #[test]
    fn empty_matches_step_one_char() {
        assert_eq!(all("éaé", "a?"), [(1, 2)]);
        let rope = Rope::from_str("éaé");
        let edits = replacements(rope.slice(..), &query("a?"), r(0, 3), "x");
        assert_eq!(edits, [Edit::replace(1, 2, "x")]);
        let rope = Rope::from_str("aéa");
        let all = find_all(rope.slice(..), &query("a?"), 2, ALL);
        assert_eq!(all.ranges, [r(0, 1)]);
    }

    #[test]
    fn a_backward_window_does_not_cut_a_match_from_the_line_before() {
        let rope = Rope::from_str("a\nb");
        let found = find_prev_in(rope.slice(..), &query("a\nb|b"), 3, ALL, 1)
            .map(|found| (found.range.from(), found.range.to(), found.wrapped));
        assert_eq!(found, Some((0, 3, false)));
    }

    #[test]
    fn escape_makes_literals() {
        assert_eq!(escape("a.b*(c)"), r"a\.b\*\(c\)");
        assert_eq!(all("a.b axb", &escape("a.b")), [(0, 3)]);
    }

    /// The last match whole-prefix forward iteration finds ending at or
    /// before `from`, as `find_prev` without wrapping should give it.
    fn prefix_last(text: &str, pattern: &str, from: usize) -> Option<(usize, usize)> {
        let rope = Rope::from_str(text);
        let slice = rope.slice(..);
        let q = query(pattern);
        let end = byte_of(slice, from);
        matches(slice, &q, 0, end)
            .last()
            .map(|m| (slice.byte_to_char(m.start()), slice.byte_to_char(m.end())))
    }

    fn reference(text: &str, pattern: &str) -> Vec<(usize, usize)> {
        let Ok(re) = regex_cursor::engines::meta::Regex::new(&format!("(?i){pattern}")) else {
            return Vec::new();
        };
        let rope = Rope::from_str(text);
        let slice = rope.slice(..);
        let mut out: Vec<Range> = Vec::new();
        for m in re.find_iter(Input::new(text)).filter(|m| !m.is_empty()) {
            merge(&mut out, widen(slice, m));
        }
        out.iter().map(|range| (range.from(), range.to())).collect()
    }

    proptest! {
        #[test]
        fn find_all_equals_a_string_search(
            text in "[ab\n\r\u{301}é]{0,40}",
            literal in "[ab\u{301}é]{1,3}",
        ) {
            let pattern = escape(&literal);
            prop_assert_eq!(all(&text, &pattern), reference(&text, &pattern));
        }

        #[test]
        fn find_prev_equals_the_prefix_iteration_on_one_line(
            text in "[ab\n]{0,60}",
            literal in "[ab]{1,3}",
            from in 0usize..70,
            window in 1usize..8,
        ) {
            let rope = Rope::from_str(&text);
            let slice = rope.slice(..);
            let from = from.min(slice.len_chars());
            let pattern = escape(&literal);
            let found = find_prev_in(slice, &query(&pattern), from, ALL, window)
                .filter(|found| !found.wrapped)
                .map(|found| (found.range.from(), found.range.to()));
            prop_assert_eq!(found, prefix_last(&text, &pattern, from));
        }

        #[test]
        fn find_prev_across_lines_finds_a_match_before_the_cursor(
            text in "[ab\n]{0,60}",
            literal in "[ab]{0,2}\n[ab]{0,2}",
            from in 0usize..70,
            window in 1usize..8,
        ) {
            let rope = Rope::from_str(&text);
            let slice = rope.slice(..);
            let from = from.min(slice.len_chars());
            let pattern = escape(&literal);
            let q = query(&pattern);
            let found = find_prev_in(slice, &q, from, ALL, window);
            let expected = prefix_last(&text, &pattern, from);
            match found {
                Some(found) if !found.wrapped => {
                    prop_assert!(found.range.to() <= from);
                    let piece: String = slice.slice(found.range.from()..found.range.to()).into();
                    prop_assert_eq!(piece, literal.clone());
                    prop_assert!(expected.is_some());
                }
                _ => prop_assert_eq!(expected, None),
            }
        }
    }
}
