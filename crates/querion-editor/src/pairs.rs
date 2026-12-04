//! Auto-pairs: what typing a character, backspace and a line break do
//! next to the brackets and quotes of a language's pair set.

use querion_config::{DEFAULT_PAIRS, Language};
use querion_core::grapheme::{next_grapheme_boundary, prev_grapheme_boundary};
use querion_core::{
    Assoc, ChangeError, ChangeSet, Direction, Edit, Range, RopeSlice, Selection, Transaction,
};

use crate::cursor;
use crate::document::WHOLE_FILE_LIMIT;
use crate::indent;
use crate::motion;

/// An edit and where the cursor goes after it, in chars from the edit's
/// start in the new text.
pub(crate) type Action = (Edit, usize);

/// The pairs in effect: none while pairing is off, the language's own,
/// else the default ones.
pub(crate) fn pairs_for(on: bool, language: Option<&Language>) -> &[(char, char)] {
    if !on {
        return &[];
    }
    language
        .and_then(|language| language.auto_pairs.as_deref())
        .unwrap_or(&DEFAULT_PAIRS)
}

/// The grapheme after `pos` when it is one char.
fn next_char(text: RopeSlice<'_>, pos: usize) -> Option<char> {
    (pos < text.len_chars() && next_grapheme_boundary(text, pos) == pos + 1).then(|| text.char(pos))
}

/// The grapheme before `pos` when it is one char.
fn prev_char(text: RopeSlice<'_>, pos: usize) -> Option<char> {
    (pos > 0 && prev_grapheme_boundary(text, pos) == pos - 1).then(|| text.char(pos - 1))
}

fn closes(pairs: &[(char, char)], c: char) -> bool {
    pairs.iter().any(|&(_, close)| close == c)
}

/// Whether an opener typed at `pos` gets its closer: at the end, before
/// whitespace or before a closer.
fn may_open(text: RopeSlice<'_>, pos: usize, pairs: &[(char, char)]) -> bool {
    pos == text.len_chars()
        || text.char(pos).is_whitespace()
        || next_char(text, pos).is_some_and(|next| closes(pairs, next))
}

/// Whether a quote typed at `pos` may open: not after a word char or the
/// same quote.
fn quote_may_open(text: RopeSlice<'_>, pos: usize, quote: char) -> bool {
    let before = (pos > 0).then(|| text.char(prev_grapheme_boundary(text, pos)));
    !before.is_some_and(|prev| prev.is_alphanumeric() || prev == '_' || prev == quote)
}

/// What typing `c` at `pos` does besides inserting it: `None` for a plain
/// insert.
pub(crate) fn typed(
    text: RopeSlice<'_>,
    pos: usize,
    c: char,
    pairs: &[(char, char)],
) -> Option<Action> {
    if next_char(text, pos) == Some(c) && closes(pairs, c) {
        return Some((Edit::delete(pos, pos), 1));
    }
    if let Some(&(open, close)) = pairs.iter().find(|&&(open, _)| open == c) {
        let opens = may_open(text, pos, pairs) && (open != close || quote_may_open(text, pos, c));
        return opens.then(|| (Edit::insert(pos, String::from_iter([open, close])), 1));
    }
    if closes(pairs, c) {
        return dedent(text, pos, c);
    }
    None
}

/// A closing bracket typed with only spaces and tabs before it on its
/// line takes the indentation of the line holding its opener.
fn dedent(text: RopeSlice<'_>, pos: usize, c: char) -> Option<Action> {
    let &pair = motion::PAIRS.iter().find(|&&(_, close)| close == c)?;
    let line = cursor::line_of(text, pos);
    let start = cursor::line_start(text, line);
    if !text
        .slice(start..pos)
        .chars()
        .all(|c| matches!(c, ' ' | '\t'))
    {
        return None;
    }
    let bound = motion::scan_bound(text, pos, Direction::Backward, WHOLE_FILE_LIMIT);
    let open = motion::unmatched(text, pos, Direction::Backward, pair, bound)?;
    let mut indent = indent::leading_whitespace(text, cursor::line_of(text, open), usize::MAX);
    indent.push(c);
    let after = indent.chars().count();
    Some((Edit::replace(start, pos, indent), after))
}

/// Backspace between an opener and its closer deletes both.
pub(crate) fn backspace(text: RopeSlice<'_>, pos: usize, pairs: &[(char, char)]) -> Option<Action> {
    let pair = (prev_char(text, pos)?, next_char(text, pos)?);
    pairs
        .contains(&pair)
        .then(|| (Edit::delete(pos - 1, pos + 1), 0))
}

/// The opener before `pos` and the closer after it with only spaces and
/// tabs around `pos` between them, as the span from after the opener to
/// the closer; the span and the closer stay inside `room`, which holds
/// `pos`.
pub(crate) fn between(
    text: RopeSlice<'_>,
    pos: usize,
    room: std::ops::Range<usize>,
    pairs: &[(char, char)],
) -> Option<(usize, usize)> {
    let blank = |c: char| matches!(c, ' ' | '\t');
    let mut start = pos;
    while start > room.start && blank(text.char(start - 1)) {
        start -= 1;
    }
    let mut end = pos;
    while end < room.end && blank(text.char(end)) {
        end += 1;
    }
    let pair = (prev_char(text, start)?, next_char(text, end)?);
    (pairs.contains(&pair) && end < room.end).then_some((start, end))
}

/// One action per cursor of `selection`, at most one per position, as a
/// transaction; each range becomes a gap where its action puts it. A
/// paired action reaching another cursor gives way to the plain one, so
/// edits never overlap.
pub(crate) fn transaction(
    text: RopeSlice<'_>,
    selection: &Selection,
    plain: impl Fn(usize) -> Action,
    paired: impl Fn(usize) -> Option<Action>,
) -> Result<Transaction, ChangeError> {
    let mut positions: Vec<usize> = selection
        .iter()
        .map(|&range| cursor::cursor_position(text, range))
        .collect();
    positions.sort_unstable();
    positions.dedup();
    let actions: Vec<Action> = positions
        .iter()
        .enumerate()
        .map(|(idx, &pos)| {
            let before = idx.checked_sub(1).map(|prev| positions[prev]);
            let after = positions.get(idx + 1).copied();
            paired(pos)
                .filter(|(edit, _)| {
                    before.is_none_or(|prev| prev < edit.from)
                        && after.is_none_or(|next| next > edit.to)
                })
                .unwrap_or_else(|| plain(pos))
        })
        .collect();
    let changes = ChangeSet::from_edits(
        text.len_chars(),
        actions.iter().map(|(edit, _)| edit.clone()),
    )?;
    let after = selection.transform(|range| {
        let pos = cursor::cursor_position(text, range);
        let place = positions.binary_search(&pos).ok().map_or(pos, |idx| {
            let (edit, offset) = &actions[idx];
            changes.map_pos(edit.from, Assoc::Before) + offset
        });
        Range::point(place)
    });
    Ok(Transaction::new(changes).with_selection(after))
}

#[cfg(test)]
mod tests {
    use querion_core::Rope;

    use super::*;

    const RUST: [(char, char); 5] = [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('`', '`')];

    /// `marked` with `|` as the cursor, after `action` or `plain`.
    fn run(
        marked: &str,
        action: impl Fn(RopeSlice<'_>, usize) -> Option<Action>,
        plain: &str,
    ) -> String {
        let pos = marked
            .chars()
            .position(|c| c == '|')
            .unwrap_or_else(|| panic!("no |"));
        let text: String = marked.chars().filter(|&c| c != '|').collect();
        let mut rope = Rope::from_str(&text);
        let (edit, offset) = action(rope.slice(..), pos)
            .unwrap_or_else(|| (Edit::insert(pos, plain), plain.chars().count()));
        let changes = ChangeSet::from_edits(rope.len_chars(), [edit.clone()])
            .unwrap_or_else(|err| panic!("{err}"));
        let at = changes.map_pos(edit.from, Assoc::Before) + offset;
        changes
            .apply(&mut rope)
            .unwrap_or_else(|err| panic!("{err}"));
        let mut out = rope.to_string();
        let byte = rope.char_to_byte(at);
        out.insert(byte, '|');
        out
    }

    fn typing(marked: &str, c: char, pairs: &[(char, char)]) -> String {
        run(
            marked,
            |text, pos| typed(text, pos, c, pairs),
            &c.to_string(),
        )
    }

    fn back(marked: &str) -> String {
        run(marked, |text, pos| backspace(text, pos, &DEFAULT_PAIRS), "")
    }

    #[test]
    fn pairs_follow_the_setting_and_the_language() {
        let mut language = querion_config::Languages::builtin()
            .iter()
            .find(|language| language.name == "json")
            .cloned()
            .unwrap_or_else(|| panic!("no json"));
        assert_eq!(pairs_for(true, None), DEFAULT_PAIRS);
        assert_eq!(pairs_for(true, Some(&language)), DEFAULT_PAIRS);
        assert_eq!(pairs_for(false, Some(&language)), []);
        language.auto_pairs = Some(vec![('<', '>')]);
        assert_eq!(pairs_for(true, Some(&language)), [('<', '>')]);
        assert_eq!(pairs_for(false, Some(&language)), []);
        language.auto_pairs = Some(Vec::new());
        assert_eq!(pairs_for(true, Some(&language)), []);
    }

    #[test]
    fn openers_pair_before_end_space_break_and_closers() {
        let p = &DEFAULT_PAIRS;
        assert_eq!(typing("a|", '(', p), "a(|)");
        assert_eq!(typing("|", '[', p), "[|]");
        assert_eq!(typing("a| b", '{', p), "a{|} b");
        assert_eq!(typing("a|\nb", '(', p), "a(|)\nb");
        assert_eq!(typing("a|\r\nb", '(', p), "a(|)\r\nb");
        assert_eq!(typing("a|\tb", '(', p), "a(|)\tb");
        assert_eq!(typing("(|)", '(', p), "((|))");
        assert_eq!(typing("f(|]", '{', p), "f({|}]");
        assert_eq!(typing("x|\"", '(', p), "x(|)\"");
        assert_eq!(typing("|foo", '(', p), "(|foo");
        assert_eq!(typing("|é", '(', p), "(|é");
        assert_eq!(typing("|<", '(', p), "(|<");
        assert_eq!(typing("|e\u{301})", '(', p), "(|e\u{301})");
    }

    #[test]
    fn quotes_pair_after_no_word_char() {
        let p = &DEFAULT_PAIRS;
        assert_eq!(typing("|", '"', p), "\"|\"");
        assert_eq!(typing("a |", '\'', p), "a '|'");
        assert_eq!(typing("x\n|", '\'', p), "x\n'|'");
        assert_eq!(typing("(|)", '"', p), "(\"|\")");
        assert_eq!(typing("=|", '`', p), "=`|`");
        assert_eq!(typing("👍\u{200d}👍|", '"', p), "👍\u{200d}👍\"|\"");
        assert_eq!(typing("don|", '\'', p), "don'|");
        assert_eq!(typing("é|", '\'', p), "é'|");
        assert_eq!(typing("e\u{301}|", '\'', p), "e\u{301}'|");
        assert_eq!(typing("9|", '"', p), "9\"|");
        assert_eq!(typing("a_|", '\'', p), "a_'|");
        assert_eq!(typing("'|", '\'', p), "''|");
        assert_eq!(typing("'|a", '\'', p), "''|a");
        assert_eq!(typing(" |a", '"', p), " \"|a");
    }

    #[test]
    fn closers_step_over_the_same_char() {
        let p = &DEFAULT_PAIRS;
        assert_eq!(typing("(|)", ')', p), "()|");
        assert_eq!(typing("[a|]", ']', p), "[a]|");
        assert_eq!(typing("{|}", '}', p), "{}|");
        assert_eq!(typing("\"a|\"", '"', p), "\"a\"|");
        assert_eq!(typing("'|'", '\'', p), "''|");
        assert_eq!(typing("a|)", ']', p), "a]|)");
        assert_eq!(typing("a|)\u{301}", ')', p), "a)|)\u{301}");
        assert_eq!(typing("a|", ')', p), "a)|");
        assert_eq!(typing("(|)", ')', &[]), "()|)");
    }

    #[test]
    fn rust_pairs_leave_single_quotes_alone() {
        assert_eq!(typing("&|", '\'', &RUST), "&'|");
        assert_eq!(typing("'|'", '\'', &RUST), "''|'");
        assert_eq!(typing("|", '(', &RUST), "(|)");
        assert_eq!(typing("|", '<', &[('<', '>')]), "<|>");
        assert_eq!(typing("|", '(', &[('<', '>')]), "(|");
        assert_eq!(typing("|", '(', &[]), "(|");
    }

    #[test]
    fn backspace_deletes_an_empty_pair() {
        assert_eq!(back("(|)"), "|");
        assert_eq!(back("a\"|\"b"), "a|b");
        assert_eq!(back("[|]"), "|");
        assert_eq!(back("(|x)"), "(|x)");
        assert_eq!(back("(|]"), "(|]");
        assert_eq!(back("|()"), "|()");
        assert_eq!(back("()|"), "()|");
        assert_eq!(back("(|)\u{301}"), "(|)\u{301}");
        assert_eq!(run("(|)", |text, pos| backspace(text, pos, &[]), ""), "(|)");
    }

    #[test]
    fn between_finds_the_pair_around_blanks() {
        let at = |marked: &str| {
            let pos = marked.chars().position(|c| c == '|').unwrap_or_default();
            let text: String = marked.chars().filter(|&c| c != '|').collect();
            let room = 0..text.chars().count();
            between(Rope::from_str(&text).slice(..), pos, room, &DEFAULT_PAIRS)
        };
        assert_eq!(at("{|}"), Some((1, 1)));
        assert_eq!(at("{  |  }"), Some((1, 5)));
        assert_eq!(at("a(\t|)"), Some((2, 3)));
        assert_eq!(at("\"|\""), Some((1, 1)));
        assert_eq!(at("(|]"), None);
        assert_eq!(at("(x|)"), None);
        assert_eq!(at("|)"), None);
        assert_eq!(at("(|"), None);
        assert_eq!(at("{\n|}"), None);
        let text = Rope::from_str("{    }");
        let within = |room| between(text.slice(..), 3, room, &DEFAULT_PAIRS);
        assert_eq!(within(0..6), Some((1, 5)));
        assert_eq!(within(1..6), Some((1, 5)));
        assert_eq!(within(1..5), None);
        assert_eq!(within(2..6), None);
        assert_eq!(within(0..4), None);
        assert_eq!(within(3..3), None);
    }

    #[test]
    fn closing_brackets_take_the_opener_line_indentation() {
        let p = &DEFAULT_PAIRS;
        assert_eq!(
            typing("fn f() {\n    if x {\n        a();\n        |", '}', p),
            "fn f() {\n    if x {\n        a();\n    }|"
        );
        assert_eq!(typing("{\n    a\n    |\nb", '}', p), "{\n    a\n}|\nb");
        assert_eq!(
            typing("\tf(\n\t\t\ta,\n\t\t|", ')', p),
            "\tf(\n\t\t\ta,\n\t)|"
        );
        assert_eq!(typing("  [\n|", ']', p), "  [\n  ]|");
        assert_eq!(typing("{\n  a |", '}', p), "{\n  a }|");
        assert_eq!(typing("x\n    |", '}', p), "x\n    }|");
        assert_eq!(
            typing("{\n    (\n    )\n        |", '}', p),
            "{\n    (\n    )\n}|"
        );
        assert_eq!(typing("(\n    |", '}', p), "(\n    }|");
        assert_eq!(typing("{\n    |", '}', &[]), "{\n    }|");
        assert_eq!(typing("{\n    |", '}', &[('<', '>')]), "{\n    }|");
        assert_eq!(typing("<\n    |", '>', &[('<', '>')]), "<\n    >|");
        assert_eq!(typing("{\n    |)", '}', p), "{\n}|)");
    }
}
