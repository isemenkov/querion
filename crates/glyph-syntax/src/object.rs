use std::ops::Range;

use glyph_core::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, QueryCursor};

use crate::grammar::QueryKind;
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
/// equal to them gives way to its parent. `None` past the root or
/// without a tree.
#[must_use]
pub fn expand(syntax: &Syntax, bytes: Range<usize>) -> Option<Range<usize>> {
    let tree = syntax.tree()?;
    let mut node = tree
        .tree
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
        .tree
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
    let query = syntax.grammar().query(QueryKind::TextObjects).ok()?;
    let capture = object.capture();
    let inside_index = query.capture_index_for_name(&format!("{capture}.inside"));
    let around_index = query.capture_index_for_name(&format!("{capture}.around"));
    let partner_index = object
        .partner()
        .and_then(|partner| query.capture_index_for_name(&format!("{}.inside", partner.capture())));
    let start = tree
        .tree
        .root_node()
        .descendant_for_byte_range(bytes.start, bytes.end)?;
    let source = |node: Node<'_>| {
        text.get_byte_slice(node.byte_range())
            .into_iter()
            .flat_map(|slice| slice.chunks())
            .map(str::as_bytes)
    };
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
            let Some((outer, result)) = candidate(text, object, around, &nodes) else {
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
            let joined = joined_comment(text, outer.or(inside)?);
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

fn between_brackets(text: &Rope, node: Node<'_>) -> Range<usize> {
    let count = node.child_count();
    let (Some(open), Some(close)) = (
        node.child(0),
        count.checked_sub(1).and_then(|last| node.child(last)),
    ) else {
        return node.byte_range();
    };
    if count < 2 || !OPENING.contains(&open.kind()) || !CLOSING.contains(&close.kind()) {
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

fn joined_comment(text: &Rope, node: Node<'_>) -> Range<usize> {
    if !own_line_comment(text, node) {
        return node.byte_range();
    }
    let mut first = node;
    while let Some(prev) = first.prev_sibling()
        && adjacent(text, prev, first)
    {
        first = prev;
    }
    let mut last = node;
    while let Some(next) = last.next_sibling()
        && adjacent(text, last, next)
    {
        last = next;
    }
    first.start_byte()..last.end_byte()
}

/// A `//` or `#` comment on one line with only whitespace before it.
fn own_line_comment(text: &Rope, node: Node<'_>) -> bool {
    let start = node.start_byte();
    let end = node.end_byte();
    let Some(slice) = text.get_byte_slice(start..end) else {
        return false;
    };
    let marked = slice.bytes().next() == Some(b'#') || slice.bytes().take(2).eq(*b"//");
    let one_line = slice
        .bytes()
        .take(slice.len_bytes().saturating_sub(1))
        .all(|b| b != b'\n');
    let line_start = text.line_to_byte(text.byte_to_line(start));
    marked && one_line && (line_start..start).all(|at| matches!(text.byte(at), b' ' | b'\t'))
}

fn adjacent(text: &Rope, first: Node<'_>, second: Node<'_>) -> bool {
    first.kind_id() == second.kind_id()
        && own_line_comment(text, first)
        && own_line_comment(text, second)
        && text.byte_to_line(second.start_byte()) == text.byte_to_line(first.start_byte()) + 1
        && skip_whitespace(text, first.end_byte(), second.start_byte()) == second.start_byte()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::grammar::Grammar;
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

    fn rust(marked: &str, which: TextObject, around: bool) -> Option<String> {
        object(Grammar::Rust, marked, which, around)
    }

    #[test]
    fn expand_walks_up_named_nodes() {
        let source = "fn f() {\n    foo(bar);\n}\n";
        let text = Rope::from_str(source);
        let syntax = syntax(Grammar::Rust, &text);
        let start = source.find("bar").unwrap_or_default();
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
                "bar",
                "(bar)",
                "foo(bar)",
                "foo(bar);",
                "{\n    foo(bar);\n}",
                "fn f() {\n    foo(bar);\n}",
                source,
            ]
        );
        assert_eq!(expand(&syntax, 0..source.len()), None);
    }

    #[test]
    fn expand_from_a_node_goes_to_its_parent() {
        let source = "fn f() { g(1, 2); }\n";
        let text = Rope::from_str(source);
        let syntax = syntax(Grammar::Rust, &text);
        let one = source.find('1').unwrap_or_default();
        assert_eq!(
            expand(&syntax, one..one + 1).map(|r| &source[r]),
            Some("(1, 2)")
        );
        let comma = one + 1;
        assert_eq!(
            expand(&syntax, comma..comma + 1).map(|r| &source[r]),
            Some("(1, 2)")
        );
        assert_eq!(expand(&Syntax::new(Grammar::Rust), 0..1), None);
    }

    #[test]
    fn shrink_gives_the_first_named_child() {
        let source = "fn f() { g(1, 2); }\n";
        let text = Rope::from_str(source);
        let syntax = syntax(Grammar::Rust, &text);
        let shrunk = |bytes: Range<usize>| shrink(&syntax, bytes).map(|r| &source[r]);
        let call = source.find("g(").unwrap_or_default();
        assert_eq!(shrunk(call..call + 8), Some("g(1, 2)"));
        assert_eq!(shrunk(call..call + 7), Some("g"));
        let args = call + 1..call + 7;
        assert_eq!(shrunk(args), Some("1"));
        assert_eq!(shrunk(call..call + 1), None);
        assert_eq!(shrunk(0..source.len() - 1), Some("f"));
        assert_eq!(shrink(&Syntax::new(Grammar::Rust), 0..4), None);
    }

    #[test]
    fn shrink_skips_zero_width_children() {
        let source = "fn f() { a. }\n";
        let text = Rope::from_str(source);
        let syntax = syntax(Grammar::Rust, &text);
        let dot = source.find('.').unwrap_or_default();
        assert_eq!(shrink(&syntax, dot..dot + 1), None);
    }

    #[test]
    fn inside_trims_whitespace_and_needs_brackets() {
        use TextObject::Function;
        assert_eq!(
            rust("fn f() {  ^a  }\n", Function, false),
            Some("fn f() {  [a]  }\n".to_owned())
        );
        assert_eq!(
            rust("fn f() {\n    let g = |x| a[^x];\n}\n", Function, false),
            Some("fn f() {\n    let g = |x| [a[x]];\n}\n".to_owned())
        );
    }

    #[test]
    fn inside_of_an_unclosed_empty_body_is_empty() {
        assert_eq!(
            rust("struct ^S {  \n", TextObject::Type, false),
            Some("struct S {[]  \n".to_owned())
        );
    }

    #[test]
    fn functions() {
        use TextObject::Function;
        let source = "fn f(a: u8) {\n    let g = |x| x + 1;\n    g(^a);\n}\n";
        assert_eq!(
            rust(source, Function, true),
            Some("[fn f(a: u8) {\n    let g = |x| x + 1;\n    g(a);\n}]\n".to_owned())
        );
        assert_eq!(
            rust(source, Function, false),
            Some("fn f(a: u8) {\n    [let g = |x| x + 1;\n    g(a);]\n}\n".to_owned())
        );
        let closure = "fn f() {\n    let g = |x| x ^+^ 1;\n}\n";
        assert_eq!(
            rust(closure, Function, true),
            Some("fn f() {\n    let g = [|x| x + 1];\n}\n".to_owned())
        );
        assert_eq!(
            rust(closure, Function, false),
            Some("fn f() {\n    let g = |x| [x + 1];\n}\n".to_owned())
        );
        let selected = "fn f() {\n    let g = ^|x| x + 1^;\n}\n";
        assert_eq!(
            rust(selected, Function, true),
            Some("fn f() {\n    let g = [|x| x + 1];\n}\n".to_owned())
        );
        assert_eq!(
            rust("fn f() {^}^\n", Function, false),
            Some("fn f() {[]}\n".to_owned())
        );
        assert_eq!(rust("fn f() {}\n^\n", Function, true), None);
        assert_eq!(
            rust("trait T { fn ^f(&self); }\n", Function, true),
            Some("trait T { [fn f(&self);] }\n".to_owned())
        );
        assert_eq!(rust("trait T { fn ^f(&self); }\n", Function, false), None);
    }

    #[test]
    fn types() {
        use TextObject::Type;
        assert_eq!(
            rust("impl S {\n    fn ^f() {}\n}\n", Type, true),
            Some("[impl S {\n    fn f() {}\n}]\n".to_owned())
        );
        assert_eq!(
            rust("impl S {\n    fn ^f() {}\n}\n", Type, false),
            Some("impl S {\n    [fn f() {}]\n}\n".to_owned())
        );
        assert_eq!(
            rust("struct S { ^a: u8 }\n", Type, false),
            Some("struct S { [a: u8] }\n".to_owned())
        );
        assert_eq!(
            rust("struct S(^u8);\n", Type, false),
            Some("struct S([u8]);\n".to_owned())
        );
        assert_eq!(
            rust("pub struct ^S;\n", Type, true),
            Some("[pub struct S;]\n".to_owned())
        );
        assert_eq!(rust("pub struct ^S;\n", Type, false), None);
        assert_eq!(
            rust("enum E { ^A, B }\n", Type, true),
            Some("[enum E { A, B }]\n".to_owned())
        );
    }

    #[test]
    fn arguments() {
        use TextObject::Argument;
        let call = |marked: &str, around| {
            rust(&format!("fn f() {{ g({marked}); }}\n"), Argument, around).map(|s| {
                s.trim_start_matches("fn f() { g(")
                    .trim_end_matches("); }\n")
                    .to_owned()
            })
        };
        assert_eq!(call("^a, b, c", true), Some("[a, ]b, c".to_owned()));
        assert_eq!(call("^a, b, c", false), Some("[a], b, c".to_owned()));
        assert_eq!(call("a, ^b, c", true), Some("a, [b, ]c".to_owned()));
        assert_eq!(call("a, b, ^c", true), Some("a, b[, c]".to_owned()));
        assert_eq!(call("a, b,^ c", true), Some("a, [b, ]c".to_owned()));
        assert_eq!(call("a^,^ b, c", true), Some("[a, ]b, c".to_owned()));
        assert_eq!(call("^a", true), Some("[a]".to_owned()));
        assert_eq!(call("^a,", true), Some("[a,]".to_owned()));
        assert_eq!(call("a, ^b,", true), Some("a[, b,]".to_owned()));
        assert_eq!(call("x(^y), z", false), Some("x([y]), z".to_owned()));
        assert_eq!(call("x(y)^, z", true), Some("x(y)[, z]".to_owned()));
        assert_eq!(
            rust("fn f(^a: u8,\n     b: u8) {}\n", Argument, true),
            Some("fn f([a: u8,\n     ]b: u8) {}\n".to_owned())
        );
        assert_eq!(
            rust("fn f<^T, U>() {}\n", Argument, true),
            Some("fn f<[T, ]U>() {}\n".to_owned())
        );
        assert_eq!(
            rust("fn f() { g::<u8, ^S>(); }\n", Argument, false),
            Some("fn f() { g::<u8, [S]>(); }\n".to_owned())
        );
    }

    #[test]
    fn a_range_over_two_arguments_takes_the_enclosing_object() {
        use TextObject::{Argument, Function};
        let marked = "fn f() { g(^a, b^); }\n";
        assert_eq!(rust(marked, Argument, true), None);
        assert_eq!(
            rust(marked, Function, true),
            Some("[fn f() { g(a, b); }]\n".to_owned())
        );
        assert_eq!(
            rust("fn f() { h(g(^a, b^)); }\n", Argument, false),
            Some("fn f() { h([g(a, b)]); }\n".to_owned())
        );
    }

    #[test]
    fn comments() {
        use TextObject::Comment;
        let lines = "fn f() {\n    // a\n    // ^b\n    // c\n\n    // d\n}\n";
        assert_eq!(
            rust(lines, Comment, true),
            Some("fn f() {\n    [// a\n    // b\n    // c]\n\n    // d\n}\n".to_owned())
        );
        assert_eq!(
            rust(lines, Comment, false),
            Some("fn f() {\n    [// a\n    // b\n    // c]\n\n    // d\n}\n".to_owned())
        );
        assert_eq!(
            rust("let x = 1; // ^a\n// b\n", Comment, true),
            Some("let x = 1; [// a]\n// b\n".to_owned())
        );
        assert_eq!(
            rust("/* a ^*/\n/* b */\n", Comment, true),
            Some("[/* a */]\n/* b */\n".to_owned())
        );
        assert_eq!(rust("fn ^f() {}\n", Comment, true), None);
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
    fn no_tree_no_object() {
        let text = Rope::from_str("fn f() {}");
        let syntax = Syntax::new(Grammar::Rust);
        assert_eq!(
            text_object(&syntax, &text, TextObject::Function, true, 0..1),
            None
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
    fn rust_keys_and_values() {
        use TextObject::{Key, Value};
        let body = |marked: &str, which, around| {
            rust(&format!("fn f() {{ {marked} }}\n"), which, around).map(|s| {
                s.trim_start_matches("fn f() { ")
                    .trim_end_matches(" }\n")
                    .to_owned()
            })
        };
        assert_eq!(
            body("let ^x: u8 = 1;", Key, false),
            Some("let [x]: u8 = 1;".to_owned())
        );
        assert_eq!(
            body("let x: u8 = ^1;", Key, true),
            Some("let [x: u8 = ]1;".to_owned())
        );
        assert_eq!(
            body("let ^x = a + 1;", Value, false),
            Some("let x = [a + 1];".to_owned())
        );
        assert_eq!(
            body("let x = ^a + 1;", Value, true),
            Some("let x = [a + 1;]".to_owned())
        );
        assert_eq!(body("a.b ^= 2;", Key, true), Some("[a.b = ]2;".to_owned()));
        assert_eq!(body("a ^+= 2;", Value, true), Some("a += [2;]".to_owned()));
        assert_eq!(
            body("let a = { let ^b = 1; b };", Key, false),
            Some("let a = { let [b] = 1; b };".to_owned())
        );
        assert_eq!(
            body("let a = { let b = 1; ^b };", Key, false),
            Some("let [a] = { let b = 1; b };".to_owned())
        );
        assert_eq!(
            body("S { a: 1, ^b: 2 }", Value, true),
            Some("S { a: 1, b: [2] }".to_owned())
        );
        assert_eq!(
            body("S { ^a: 1, b: 2 }", Value, true),
            Some("S { a: [1,] b: 2 }".to_owned())
        );
        assert_eq!(body("g(^x);", Key, false), None);
        assert_eq!(
            rust("const ^N: usize = 4;\n", Value, false),
            Some("const N: usize = [4];\n".to_owned())
        );
        assert_eq!(
            rust("static S: &str = ^\"a\";\n", Key, false),
            Some("static [S]: &str = \"a\";\n".to_owned())
        );
        assert_eq!(
            rust("struct S { ^a: u8, b: u16 }\n", Value, true),
            Some("struct S { a: [u8,] b: u16 }\n".to_owned())
        );
        assert_eq!(
            rust("struct S { a: u8, b: ^u16 }\n", Key, true),
            Some("struct S { a: u8, [b: ]u16 }\n".to_owned())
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

    const ITEMS: [&str; 8] = [
        "fn f(a: u8, b: u8) -> u8 { a + b }\n",
        "struct S { a: u8, b: String }\n",
        "// é comment\n// more\n",
        "impl S { fn new() -> Self { Self { a: 0, b: String::new() } } }\n",
        "fn g() { let h = |x: u8| x * 2; h(3); x += 1; }\n",
        "enum E { A, B(u8, char) }\n",
        "fn k() { println!(\"{}\", [1, 2, 3].len()); }\n",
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
            let syntax = syntax(Grammar::Rust, &text);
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
