use std::ops::Range;

use querion_core::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, QueryCursor};

use crate::grammar::{Grammar, QueryKind};
use crate::parse::Syntax;

/// What `text_object` selects, from the grammar's `textobjects.scm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextObject {
    Function,
    Type,
    Argument,
    Comment,
    Key,
    Value,
}

impl TextObject {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Type => "type",
            Self::Argument => "argument",
            Self::Comment => "comment",
            Self::Key => "key",
            Self::Value => "value",
        }
    }

    const fn capture(self) -> &'static str {
        match self {
            Self::Argument => "parameter",
            Self::Function | Self::Type | Self::Comment | Self::Key | Self::Value => self.name(),
        }
    }

    /// The object whose inside node the around range of this one needs.
    const fn partner(self) -> Option<Self> {
        match self {
            Self::Key => Some(Self::Value),
            Self::Value => Some(Self::Key),
            Self::Function | Self::Type | Self::Argument | Self::Comment => None,
        }
    }
}

const OPENING: [&str; 3] = ["{", "(", "["];
const CLOSING: [&str; 3] = ["}", ")", "]"];

/// The smallest named node whose range strictly contains `bytes`; a node
/// equal to them gives way to its parent. `None` past the document's
/// root or without a tree.
#[must_use]
pub fn expand(syntax: &Syntax, bytes: Range<usize>) -> Option<Range<usize>> {
    let tree = syntax.tree()?;
    let mut node = tree
        .root_node()
        .named_descendant_for_byte_range(bytes.start, bytes.end)?;
    loop {
        let range = node.byte_range();
        if range.start <= bytes.start && range.end >= bytes.end && range != bytes {
            return Some(range);
        }
        node = named_parent(node)?;
    }
}

/// The first named child inside `bytes` of the smallest named node
/// covering them, going further down while that child is `bytes` itself.
/// `None` when there is none or without a tree.
#[must_use]
pub fn shrink(syntax: &Syntax, bytes: Range<usize>) -> Option<Range<usize>> {
    let tree = syntax.tree()?;
    let mut node = tree
        .root_node()
        .named_descendant_for_byte_range(bytes.start, bytes.end)?;
    loop {
        let child = {
            let mut cursor = node.walk();
            node.named_children(&mut cursor).find(|child| {
                child.start_byte() >= bytes.start
                    && child.end_byte() <= bytes.end
                    && child.start_byte() < child.end_byte()
            })?
        };
        if child.byte_range() != bytes {
            return Some(child.byte_range());
        }
        node = child;
    }
}

fn named_parent(node: Node<'_>) -> Option<Node<'_>> {
    let mut parent = node.parent()?;
    while !parent.is_named() {
        parent = parent.parent()?;
    }
    Some(parent)
}

/// The `object` around `bytes`: of the matches of the grammar's
/// `textobjects.scm` whose around range contains `bytes`, the one with
/// the smallest; `around` gives that range, else its inside one (`None`
/// when it has none).
///
/// A bracketed inside node (a block, a field list) gives the text between
/// its brackets without the whitespace at either end. An argument's
/// around range adds the comma and the whitespace after it, or before it
/// for the last argument. Line comments on adjacent lines, each alone on
/// its line, are one comment. A key's around range runs up to its value
/// and a value's adds the `,` or `;` after it, so for them the around
/// range need not contain `bytes`; the match is chosen by the pair or
/// assignment around both. `None` without a tree or a match.
#[must_use]
pub fn text_object(
    syntax: &Syntax,
    text: &Rope,
    object: TextObject,
    around: bool,
    bytes: Range<usize>,
) -> Option<Range<usize>> {
    let tree = syntax.tree()?;
    text_object_in(
        tree.grammar(),
        tree.root_node(),
        text,
        object,
        around,
        &bytes,
    )
}

fn text_object_in(
    grammar: Grammar,
    root: Node<'_>,
    text: &Rope,
    object: TextObject,
    around: bool,
    bytes: &Range<usize>,
) -> Option<Range<usize>> {
    let query = grammar.query(QueryKind::TextObjects).ok()?;
    let capture = object.capture();
    let inside_index = query.capture_index_for_name(&format!("{capture}.inside"));
    let around_index = query.capture_index_for_name(&format!("{capture}.around"));
    let partner_index = object
        .partner()
        .and_then(|partner| query.capture_index_for_name(&format!("{}.inside", partner.capture())));
    let start = root.descendant_for_byte_range(bytes.start, bytes.end)?;
    let source = |node: Node<'_>| {
        text.get_byte_slice(node.byte_range())
            .into_iter()
            .flat_map(|slice| slice.chunks())
            .map(str::as_bytes)
    };
    let markers = grammar.line_comments();
    let mut cursor = QueryCursor::new();
    cursor.set_max_start_depth(Some(0));
    let mut best: Option<(Range<usize>, Option<Range<usize>>)> = None;
    let mut at = Some(start);
    while let Some(node) = at {
        let mut matches = cursor.matches(query, node, source);
        while let Some(found) = matches.next() {
            let mut nodes = Captured::default();
            for capture in found.captures() {
                if Some(capture.index) == inside_index {
                    nodes.inside = Some(capture.node);
                } else if Some(capture.index) == around_index {
                    nodes.outer = Some(capture.node);
                } else if Some(capture.index) == partner_index {
                    nodes.partner = Some(capture.node);
                }
            }
            let Some((outer, result)) = candidate(text, markers, object, around, &nodes) else {
                continue;
            };
            let contains = outer.start <= bytes.start && outer.end >= bytes.end;
            let key = (outer.len(), result.is_none());
            if contains
                && best
                    .as_ref()
                    .is_none_or(|(best, had)| key < (best.len(), had.is_none()))
            {
                best = Some((outer, result));
            }
        }
        at = node.parent();
    }
    best.and_then(|(_, result)| result)
}

/// The nodes one match captured for an object.
#[derive(Default)]
struct Captured<'tree> {
    inside: Option<Node<'tree>>,
    outer: Option<Node<'tree>>,
    partner: Option<Node<'tree>>,
}

/// The range that decides between matches and the range one match
/// selects, `None` for inside when the match has no inside capture.
fn candidate(
    text: &Rope,
    markers: &[&str],
    object: TextObject,
    around: bool,
    nodes: &Captured<'_>,
) -> Option<(Range<usize>, Option<Range<usize>>)> {
    let Captured {
        inside,
        outer,
        partner,
    } = *nodes;
    match object {
        TextObject::Argument => {
            let node = inside.filter(|node| !node.is_extra())?;
            let outer = argument_around(text, node);
            let result = if around {
                outer.clone()
            } else {
                node.byte_range()
            };
            Some((outer, Some(result)))
        }
        TextObject::Comment => {
            let joined = joined_comment(text, markers, outer.or(inside)?);
            Some((joined.clone(), Some(joined)))
        }
        TextObject::Function | TextObject::Type => {
            let outer = outer.or(inside)?.byte_range();
            let result = if around {
                Some(outer.clone())
            } else {
                inside.map(|inside| between_brackets(text, inside))
            };
            Some((outer, result))
        }
        TextObject::Key => {
            let key = inside?;
            let pair = outer.map_or_else(|| key.byte_range(), |outer| outer.byte_range());
            let result = match partner {
                Some(value) if around && value.start_byte() >= key.end_byte() => {
                    key.start_byte()..value.start_byte()
                }
                _ => key.byte_range(),
            };
            Some((pair, Some(result)))
        }
        TextObject::Value => {
            let value = inside?;
            let pair = outer.map_or_else(|| value.byte_range(), |outer| outer.byte_range());
            let result = if around {
                let end = next_token(value)
                    .or_else(|| outer.and_then(next_token))
                    .filter(|token| matches!(token.kind(), "," | ";"))
                    .map_or(value.end_byte(), |token| token.end_byte());
                value.start_byte()..end
            } else {
                value.byte_range()
            };
            Some((pair, Some(result)))
        }
    }
}

/// The text between the node's brackets without the whitespace at either
/// end; the opening bracket may follow keywords (Go's `interface {`).
fn between_brackets(text: &Rope, node: Node<'_>) -> Range<usize> {
    let count = node.child_count();
    let mut cursor = node.walk();
    let open = node
        .children(&mut cursor)
        .take_while(|child| !child.is_named())
        .find(|child| OPENING.contains(&child.kind()));
    let close = count.checked_sub(1).and_then(|last| node.child(last));
    let (Some(open), Some(close)) = (open, close) else {
        return node.byte_range();
    };
    if open.id() == close.id() || !CLOSING.contains(&close.kind()) {
        return node.byte_range();
    }
    let start = skip_whitespace(text, open.end_byte(), close.start_byte());
    if start == close.start_byte() {
        return open.end_byte()..open.end_byte();
    }
    let mut end = close.start_byte();
    while end > start && is_space(text.byte(end - 1)) {
        end -= 1;
    }
    start..end
}

const fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

/// The first byte at or after `from` that is not whitespace, at most `to`.
fn skip_whitespace(text: &Rope, from: usize, to: usize) -> usize {
    let mut at = from;
    while at < to && is_space(text.byte(at)) {
        at += 1;
    }
    at
}

fn next_token(node: Node<'_>) -> Option<Node<'_>> {
    let mut next = node.next_sibling()?;
    while next.is_extra() {
        next = next.next_sibling()?;
    }
    Some(next)
}

fn prev_token(node: Node<'_>) -> Option<Node<'_>> {
    let mut prev = node.prev_sibling()?;
    while prev.is_extra() {
        prev = prev.prev_sibling()?;
    }
    Some(prev)
}

fn argument_around(text: &Rope, node: Node<'_>) -> Range<usize> {
    let after = comma(next_token(node));
    if let Some(after) = after
        && next_token(after).is_some_and(|next| next.is_named())
    {
        let end = skip_whitespace(text, after.end_byte(), text.len_bytes());
        return node.start_byte()..end;
    }
    let end = after.map_or(node.end_byte(), |after| after.end_byte());
    match comma(prev_token(node)) {
        Some(before) => {
            let start = prev_token(before).map_or(before.start_byte(), |prev| prev.end_byte());
            start..end
        }
        None => node.start_byte()..end,
    }
}

fn comma(token: Option<Node<'_>>) -> Option<Node<'_>> {
    token.filter(|token| token.kind() == ",")
}

fn joined_comment(text: &Rope, markers: &[&str], node: Node<'_>) -> Range<usize> {
    if !own_line_comment(text, markers, node) {
        return node.byte_range();
    }
    let mut first = node;
    while let Some(prev) = first.prev_sibling()
        && adjacent(text, markers, prev, first)
    {
        first = prev;
    }
    let mut last = node;
    while let Some(next) = last.next_sibling()
        && adjacent(text, markers, last, next)
    {
        last = next;
    }
    first.start_byte()..last.end_byte()
}

/// A comment opened by one of the grammar's line comment markers, with
/// only spaces and tabs before it on its line.
fn own_line_comment(text: &Rope, markers: &[&str], node: Node<'_>) -> bool {
    let start = node.start_byte();
    let Some(slice) = text.get_byte_slice(start..node.end_byte()) else {
        return false;
    };
    let marked = markers
        .iter()
        .any(|marker| slice.bytes().take(marker.len()).eq(marker.bytes()));
    let line_start = text.line_to_byte(text.byte_to_line(start));
    marked && (line_start..start).all(|at| matches!(text.byte(at), b' ' | b'\t'))
}

fn adjacent(text: &Rope, markers: &[&str], first: Node<'_>, second: Node<'_>) -> bool {
    first.kind_id() == second.kind_id()
        && own_line_comment(text, markers, first)
        && own_line_comment(text, markers, second)
        && text.byte_to_line(second.start_byte()) == text.byte_to_line(first.start_byte()) + 1
        && skip_whitespace(text, first.end_byte(), second.start_byte()) == second.start_byte()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::parse::parse;

    fn syntax(grammar: Grammar, text: &Rope) -> Syntax {
        let mut syntax = Syntax::new(grammar);
        if let Some(tree) = parse(grammar, text, None) {
            syntax.set_tree(tree);
        }
        syntax
    }

    /// `marked` without its `^` marks and with `[` `]` around the bytes
    /// `f` gives: for the grapheme after one `^`, or between two.
    fn at(
        marked: &str,
        f: impl FnOnce(&Syntax, &Rope, Range<usize>) -> Option<Range<usize>>,
        grammar: Grammar,
    ) -> Option<String> {
        let (before, after) = marked.split_once('^').unwrap_or((marked, ""));
        let (bytes, source) = if let Some((inner, rest)) = after.split_once('^') {
            (
                before.len()..before.len() + inner.len(),
                format!("{before}{inner}{rest}"),
            )
        } else {
            let len = after.chars().next().map_or(0, char::len_utf8);
            (before.len()..before.len() + len, format!("{before}{after}"))
        };
        let text = Rope::from_str(&source);
        let range = f(&syntax(grammar, &text), &text, bytes)?;
        Some(format!(
            "{}[{}]{}",
            &source[..range.start],
            &source[range.clone()],
            &source[range.end..]
        ))
    }

    fn object(grammar: Grammar, marked: &str, object: TextObject, around: bool) -> Option<String> {
        at(
            marked,
            |syntax, text, bytes| text_object(syntax, text, object, around, bytes),
            grammar,
        )
    }

    #[test]
    fn an_edited_tree_after_lone_crs_gives_a_fresh_parses_objects() {
        let (edited, fresh, text) = crate::fixtures::edited_after_lone_crs();
        let source = text.to_string();
        let b = source.find("b text").unwrap_or_default();
        for around in [false, true] {
            let found = text_object(&edited, &text, TextObject::Function, around, b..b + 1);
            assert!(found.is_some());
            assert_eq!(
                found,
                text_object(&fresh, &text, TextObject::Function, around, b..b + 1)
            );
        }
    }

    #[test]
    fn expand_walks_up_named_nodes() {
        let source = "{\"a\": [1, {\"b\": 2}]}\n";
        let text = Rope::from_str(source);
        let syntax = syntax(Grammar::Json, &text);
        let start = source.find('2').unwrap_or_default();
        let mut bytes = start..start + 1;
        let mut seen = Vec::new();
        while let Some(next) = expand(&syntax, bytes.clone()) {
            assert!(next.start <= bytes.start && next.end >= bytes.end && next != bytes);
            seen.push(source[next.clone()].to_owned());
            bytes = next;
        }
        assert_eq!(
            seen,
            [
                "\"b\": 2",
                "{\"b\": 2}",
                "[1, {\"b\": 2}]",
                "\"a\": [1, {\"b\": 2}]",
                "{\"a\": [1, {\"b\": 2}]}",
                source,
            ]
        );
        assert_eq!(expand(&syntax, 0..source.len()), None);
    }

    #[test]
    fn expand_from_a_node_goes_to_its_parent() {
        let source = "[1, 2]\n";
        let text = Rope::from_str(source);
        let syntax = syntax(Grammar::Json, &text);
        let one = source.find('1').unwrap_or_default();
        assert_eq!(
            expand(&syntax, one..one + 1).map(|r| &source[r]),
            Some("[1, 2]")
        );
        let comma = one + 1;
        assert_eq!(
            expand(&syntax, comma..comma + 1).map(|r| &source[r]),
            Some("[1, 2]")
        );
        assert_eq!(expand(&Syntax::new(Grammar::Json), 0..1), None);
    }

    #[test]
    fn shrink_gives_the_first_named_child() {
        let source = "{\"a\": [1, 2]}\n";
        let text = Rope::from_str(source);
        let syntax = syntax(Grammar::Json, &text);
        let shrunk = |bytes: Range<usize>| shrink(&syntax, bytes).map(|r| &source[r]);
        let array = source.find('[').unwrap_or_default();
        assert_eq!(shrunk(array..array + 6), Some("1"));
        assert_eq!(shrunk(array..array + 1), None);
        assert_eq!(shrunk(0..source.len() - 1), Some("\"a\": [1, 2]"));
        assert_eq!(shrink(&Syntax::new(Grammar::Json), 0..4), None);
    }

    #[test]
    fn no_tree_no_object() {
        let text = Rope::from_str("select 1;");
        let syntax = Syntax::new(Grammar::Sql);
        assert_eq!(
            text_object(&syntax, &text, TextObject::Function, true, 0..1),
            None
        );
    }

    #[test]
    fn json_and_toml() {
        use TextObject::{Argument, Comment, Function};
        let json = |marked, which, around| object(Grammar::Json, marked, which, around);
        assert_eq!(
            json("{\"a\": 1, \"b\": ^2}", Argument, true),
            Some("{\"a\": 1[, \"b\": 2]}".to_owned())
        );
        assert_eq!(
            json("{\"a\": ^1, \"b\": 2}", Argument, false),
            Some("{[\"a\": 1], \"b\": 2}".to_owned())
        );
        assert_eq!(
            json("[1, ^2, 3]", Argument, true),
            Some("[1, [2, ]3]".to_owned())
        );
        assert_eq!(json("[1, ^2]", Function, true), None);
        let toml = |marked, which, around| object(Grammar::Toml, marked, which, around);
        assert_eq!(
            toml("a = [1, ^2]\n", Argument, true),
            Some("a = [1[, 2]]\n".to_owned())
        );
        assert_eq!(
            toml("t = { a = 1, ^b = 2 }\n", Argument, false),
            Some("t = { a = 1, [b = 2] }\n".to_owned())
        );
        assert_eq!(
            toml("# a\n# ^b\nk = 1\n", Comment, true),
            Some("[# a\n# b]\nk = 1\n".to_owned())
        );
    }

    #[test]
    fn names() {
        let names = [
            TextObject::Function,
            TextObject::Type,
            TextObject::Argument,
            TextObject::Comment,
            TextObject::Key,
            TextObject::Value,
        ]
        .map(TextObject::name);
        assert_eq!(
            names,
            ["function", "type", "argument", "comment", "key", "value"]
        );
    }

    #[test]
    fn json_and_toml_keys_and_values() {
        use TextObject::{Key, Value};
        let json = |marked, which, around| object(Grammar::Json, marked, which, around);
        assert_eq!(
            json("{\"a\": ^1, \"b\": 2}", Key, false),
            Some("{[\"a\"]: 1, \"b\": 2}".to_owned())
        );
        assert_eq!(
            json("{\"a\": 1, ^\"b\": 2}", Key, true),
            Some("{\"a\": 1, [\"b\": ]2}".to_owned())
        );
        assert_eq!(
            json("{\"a\": ^1, \"b\": 2}", Value, true),
            Some("{\"a\": [1,] \"b\": 2}".to_owned())
        );
        assert_eq!(
            json("{\"a\": {\"b\": ^[1]}}", Value, false),
            Some("{\"a\": {\"b\": [[1]]}}".to_owned())
        );
        assert_eq!(json("[^1]", Key, false), None);
        let toml = |marked, which, around| object(Grammar::Toml, marked, which, around);
        assert_eq!(
            toml("a.b = ^1\n", Key, false),
            Some("[a.b] = 1\n".to_owned())
        );
        assert_eq!(
            toml("^a = 1\nb = 2\n", Value, true),
            Some("a = [1]\nb = 2\n".to_owned())
        );
        assert_eq!(
            toml("t = { ^a = 1, b = 2 }\n", Value, true),
            Some("t = { a = [1,] b = 2 }\n".to_owned())
        );
        assert_eq!(
            toml("t = { a = 1, b = ^2 }\n", Key, true),
            Some("t = { a = 1, [b = ]2 }\n".to_owned())
        );
    }

    #[test]
    fn sql_selects_its_objects() {
        use TextObject::{Argument, Comment, Function, Key, Value};
        let cases: [(&str, TextObject, bool, &str); 14] = [
            (
                "SELECT 1;\nSELECT ^a FROM t;\n",
                Function,
                true,
                "SELECT 1;\n[SELECT a FROM t];\n",
            ),
            (
                "CREATE TABLE t (\n    a int,\n    ^b text\n);\n",
                Function,
                false,
                "CREATE TABLE t (\n    [a int,\n    b text]\n);\n",
            ),
            (
                "CREATE FUNCTION f() RETURNS int AS $$\nBEGIN\n    RETURN ^1;\nEND;\n$$ LANGUAGE plpgsql;\n",
                Function,
                false,
                "CREATE FUNCTION f() RETURNS int [AS $$\nBEGIN\n    RETURN 1;\nEND;\n$$] LANGUAGE plpgsql;\n",
            ),
            (
                "CREATE VIEW v AS SELECT ^a FROM t;\n",
                Function,
                false,
                "CREATE VIEW v AS [SELECT a FROM t];\n",
            ),
            (
                "BEGIN;\nDELETE FROM ^t;\nEND;\n",
                Function,
                true,
                "BEGIN;\n[DELETE FROM t];\nEND;\n",
            ),
            (
                "CREATE TABLE t (a int, ^b text);\n",
                Argument,
                false,
                "CREATE TABLE t (a int, [b text]);\n",
            ),
            (
                "CREATE TABLE t (a int, ^b text);\n",
                Argument,
                true,
                "CREATE TABLE t (a int[, b text]);\n",
            ),
            (
                "CREATE FUNCTION f(^a int, b int) RETURNS int AS 'x';\n",
                Argument,
                false,
                "CREATE FUNCTION f([a int], b int) RETURNS int AS 'x';\n",
            ),
            ("SELECT f(a, ^b);\n", Argument, false, "SELECT f(a, [b]);\n"),
            (
                "INSERT INTO t VALUES (1, ^2);\n",
                Argument,
                false,
                "INSERT INTO t VALUES (1, [2]);\n",
            ),
            (
                "-- a\n-- ^b\nSELECT 1;\n",
                Comment,
                true,
                "[-- a\n-- b]\nSELECT 1;\n",
            ),
            (
                "/* ^a */ SELECT 1;\n",
                Comment,
                false,
                "[/* a */] SELECT 1;\n",
            ),
            (
                "UPDATE t SET ^a = 1;\n",
                Key,
                false,
                "UPDATE t SET [a] = 1;\n",
            ),
            (
                "CREATE TABLE t (a ^int);\n",
                Value,
                false,
                "CREATE TABLE t (a [int]);\n",
            ),
        ];
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|&(marked, which, around, expected)| {
                let found = object(Grammar::Sql, marked, which, around);
                (found.as_deref() != Some(expected))
                    .then(|| format!("{which:?} around={around} {marked:?}: {found:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn create_statements_are_around_and_their_bodies_inside() {
        let function = "CREATE FUNCTION f() RETURNS int AS $$\nBEGIN\n    RETURN 1;\nEND;\n$$ LANGUAGE plpgsql;\n";
        let body = "CREATE FUNCTION f() RETURNS int [AS $$\nBEGIN\n    RETURN 1;\nEND;\n$$] LANGUAGE plpgsql;\n";
        let whole = |source: &str| format!("[{}];\n", source.trim_end().trim_end_matches(';'));
        let marks = |source: &str, word: &str| source.replacen(word, &format!("^{word}"), 1);
        let cases: Vec<(String, bool, String)> = vec![
            (
                marks("CREATE TABLE t (a int, b text);\n", "b text"),
                true,
                whole("CREATE TABLE t (a int, b text);"),
            ),
            (
                marks("CREATE TABLE t (a int, b text);\n", "TABLE"),
                true,
                whole("CREATE TABLE t (a int, b text);"),
            ),
            (
                marks("CREATE TABLE t (a int, b text);\n", "TABLE"),
                false,
                "CREATE TABLE t ([a int, b text]);\n".to_owned(),
            ),
            (
                marks("CREATE VIEW v AS SELECT a FROM t;\n", "a FROM"),
                true,
                whole("CREATE VIEW v AS SELECT a FROM t;"),
            ),
            (
                marks("CREATE VIEW v AS SELECT a FROM t;\n", "v AS"),
                false,
                "CREATE VIEW v AS [SELECT a FROM t];\n".to_owned(),
            ),
            (
                marks("CREATE MATERIALIZED VIEW v AS SELECT a FROM t;\n", "a FROM"),
                true,
                whole("CREATE MATERIALIZED VIEW v AS SELECT a FROM t;"),
            ),
            (
                marks("CREATE MATERIALIZED VIEW v AS SELECT a FROM t;\n", "v AS"),
                false,
                "CREATE MATERIALIZED VIEW v AS [SELECT a FROM t];\n".to_owned(),
            ),
            (marks(function, "1;"), true, whole(function)),
            (marks(function, "f()"), false, body.to_owned()),
            (
                marks(
                    "CREATE PROCEDURE p() BEGIN ATOMIC\n    DELETE FROM t;\nEND;\n",
                    "p()",
                ),
                true,
                whole("CREATE PROCEDURE p() BEGIN ATOMIC\n    DELETE FROM t;\nEND;"),
            ),
            (
                marks(
                    "CREATE PROCEDURE p() BEGIN ATOMIC\n    DELETE FROM t;\nEND;\n",
                    "p()",
                ),
                false,
                "CREATE PROCEDURE p() [BEGIN ATOMIC\n    DELETE FROM t;\nEND];\n".to_owned(),
            ),
        ];
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|(marked, around, expected)| {
                let found = object(Grammar::Sql, marked, TextObject::Function, *around);
                (found.as_deref() != Some(expected.as_str()))
                    .then(|| format!("around={around} {marked:?}: {found:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn only_line_comments_alone_on_adjacent_lines_join() {
        let comment = |grammar, marked| object(grammar, marked, TextObject::Comment, true);
        let cases = [
            (
                Grammar::Sql,
                "SELECT 1; -- a\n-- ^b\n",
                "SELECT 1; -- a\n[-- b]\n",
            ),
            (
                Grammar::Sql,
                "SELECT 1; -- ^a\n-- b\n",
                "SELECT 1; [-- a]\n-- b\n",
            ),
            (Grammar::Toml, "a = 1 # x\n# ^y\n", "a = 1 # x\n[# y]\n"),
            (Grammar::Toml, "a = 1 # ^x\n# y\n", "a = 1 [# x]\n# y\n"),
            (Grammar::Sql, "/* a */\n/* ^b */\n", "/* a */\n[/* b */]\n"),
            (
                Grammar::Json,
                "/* a */\n// ^b\n[1]\n",
                "/* a */\n[// b]\n[1]\n",
            ),
            (
                Grammar::Json,
                "// ^a\n/* b */\n[1]\n",
                "[// a]\n/* b */\n[1]\n",
            ),
            (Grammar::Sql, "-- a\n\n-- ^b\n", "-- a\n\n[-- b]\n"),
            (
                Grammar::Sql,
                "-- a\n--[[ ^b\n-- c\n",
                "[-- a\n--[[ b\n-- c]\n",
            ),
            (Grammar::Sql, "\t-- a\n  -- ^b\n", "\t[-- a\n  -- b]\n"),
        ];
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|&(grammar, marked, expected)| {
                let found = comment(grammar, marked);
                (found.as_deref() != Some(expected))
                    .then(|| format!("{grammar:?} {marked:?}: {found:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn shrink_never_gives_a_made_up_node() {
        let source = "{\"a\": }\n";
        let text = Rope::from_str(source);
        let syntax = syntax(Grammar::Json, &text);
        let colon = source.find(':').unwrap_or_default();
        assert_eq!(shrink(&syntax, colon..colon + 1), None);
        assert_eq!(shrink(&syntax, colon - 1..colon + 1), None);
        assert_eq!(shrink(&syntax, 0..source.len() - 1), Some(1..colon + 1));
    }

    #[test]
    fn a_point_between_two_arguments_takes_the_first_of_equal_ones() {
        let argument = |marked, around| object(Grammar::Sql, marked, TextObject::Argument, around);
        assert_eq!(
            argument("SELECT f(a,^^b);\n", true),
            Some("SELECT f([a,]b);\n".to_owned())
        );
        assert_eq!(
            argument("SELECT f(aa, ^^b);\n", true),
            Some("SELECT f(aa[, b]);\n".to_owned())
        );
        assert_eq!(
            argument("SELECT f(a, ^^bb);\n", true),
            Some("SELECT f([a, ]bb);\n".to_owned())
        );
    }

    const ITEMS: [&str; 8] = [
        "create function f(a int, b int) returns int as $$ select a + b $$ language sql;\n",
        "create table s (a int, b text primary key);\n",
        "-- é comment\n-- more\n",
        "update s set a = 0, b = 'é' where a in (1, 2);\n",
        "select f(a, 2), count(*) from s group by a;\n",
        "insert into s values (1, 'x'), (2, 'y');\n",
        "select (select max(a) from s) as m;\n",
        "/* block é */\n",
    ];

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn results_lie_on_char_boundaries_and_contain_their_input(
            items in prop::collection::vec(0..ITEMS.len(), 1..6),
            at in any::<prop::sample::Index>(),
            len in 0..4_usize,
        ) {
            let source: String = items.iter().map(|&n| ITEMS[n]).collect();
            let text = Rope::from_str(&source);
            let syntax = syntax(Grammar::Sql, &text);
            let start = text.char_to_byte(at.index(text.len_chars()));
            let end = text.char_to_byte((text.byte_to_char(start) + len).min(text.len_chars()));
            let bytes = start..end;
            if let Some(next) = expand(&syntax, bytes.clone()) {
                prop_assert!(next.start <= bytes.start && next.end >= bytes.end && next != bytes);
                prop_assert!(source.is_char_boundary(next.start) && source.is_char_boundary(next.end));
            }
            if let Some(less) = shrink(&syntax, bytes.clone()) {
                prop_assert!(less.start >= bytes.start && less.end <= bytes.end && less != bytes);
            }
            for which in [
                TextObject::Function,
                TextObject::Type,
                TextObject::Argument,
                TextObject::Comment,
                TextObject::Key,
                TextObject::Value,
            ] {
                let outer = text_object(&syntax, &text, which, true, bytes.clone());
                let inner = text_object(&syntax, &text, which, false, bytes.clone());
                if let Some(outer) = &outer {
                    if which.partner().is_none() {
                        prop_assert!(outer.start <= bytes.start && outer.end >= bytes.end, "{which:?}");
                    }
                    prop_assert!(source.is_char_boundary(outer.start) && source.is_char_boundary(outer.end));
                }
                if let (Some(outer), Some(inner)) = (outer, inner) {
                    prop_assert!(outer.start <= inner.start && inner.end <= outer.end, "{which:?}");
                    prop_assert!(source.is_char_boundary(inner.start) && source.is_char_boundary(inner.end));
                }
            }
        }
    }
}
