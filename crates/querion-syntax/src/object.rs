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
/// equal to them gives way to its parent. Past an injected layer's root
/// it goes on in the layer around it. `None` past the document's root or
/// without a tree.
#[must_use]
pub fn expand(syntax: &Syntax, bytes: Range<usize>) -> Option<Range<usize>> {
    let tree = syntax.tree()?;
    tree.at(&bytes)
        .into_iter()
        .find_map(|layer| expand_in(layer.root, &bytes))
}

fn expand_in(root: Node<'_>, bytes: &Range<usize>) -> Option<Range<usize>> {
    let mut node = root.named_descendant_for_byte_range(bytes.start, bytes.end)?;
    loop {
        let range = node.byte_range();
        if range.start <= bytes.start && range.end >= bytes.end && range != *bytes {
            return Some(range);
        }
        node = named_parent(node)?;
    }
}

/// The first named child inside `bytes` of the smallest named node
/// covering them, going further down while that child is `bytes` itself;
/// with no such child, in the first injected layer inside `bytes`.
/// `None` when there is none or without a tree.
#[must_use]
pub fn shrink(syntax: &Syntax, bytes: Range<usize>) -> Option<Range<usize>> {
    let tree = syntax.tree()?;
    let at = tree.at(&bytes);
    let depth = at.first().map_or(0, crate::parse::LayerRef::depth);
    at.first()
        .and_then(|layer| shrink_in(layer.root, &bytes))
        .or_else(|| {
            tree.inside(&bytes)
                .filter(|layer| layer.depth() > depth)
                .find_map(|layer| {
                    shrink_in(layer.root, &bytes).or_else(|| {
                        let range = layer.root.byte_range();
                        let range = range.start.max(bytes.start)..range.end.min(bytes.end);
                        (range != bytes && !range.is_empty()).then_some(range)
                    })
                })
        })
}

fn shrink_in(root: Node<'_>, bytes: &Range<usize>) -> Option<Range<usize>> {
    let mut node = root.named_descendant_for_byte_range(bytes.start, bytes.end)?;
    loop {
        let child = {
            let mut cursor = node.walk();
            node.named_children(&mut cursor).find(|child| {
                child.start_byte() >= bytes.start
                    && child.end_byte() <= bytes.end
                    && child.start_byte() < child.end_byte()
            })?
        };
        if child.byte_range() != *bytes {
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
/// assignment around both. The innermost layer holding `bytes` with a
/// match gives it. `None` without a tree or a match.
#[must_use]
pub fn text_object(
    syntax: &Syntax,
    text: &Rope,
    object: TextObject,
    around: bool,
    bytes: Range<usize>,
) -> Option<Range<usize>> {
    let tree = syntax.tree()?;
    tree.at(&bytes)
        .into_iter()
        .find_map(|layer| text_object_in(layer.grammar, layer.root, text, object, around, &bytes))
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

/// A comment opened by one of the grammar's line comment markers, on one
/// line with only whitespace before it. A Lua long comment (`--[[`,
/// `--[==[`) is not one.
fn own_line_comment(text: &Rope, markers: &[&str], node: Node<'_>) -> bool {
    let start = node.start_byte();
    let end = node.end_byte();
    let Some(slice) = text.get_byte_slice(start..end) else {
        return false;
    };
    let marked = markers.iter().any(|marker| {
        slice.bytes().take(marker.len()).eq(marker.bytes())
            && !(*marker == "--" && long_bracket(slice.bytes().skip(2)))
    });
    let one_line = slice
        .bytes()
        .take(slice.len_bytes().saturating_sub(1))
        .all(|b| b != b'\n');
    let line_start = text.line_to_byte(text.byte_to_line(start));
    marked && one_line && (line_start..start).all(|at| matches!(text.byte(at), b' ' | b'\t'))
}

/// Whether the bytes open a Lua long bracket: `[`, any `=`, `[`.
fn long_bracket(mut bytes: impl Iterator<Item = u8>) -> bool {
    if bytes.next() != Some(b'[') {
        return false;
    }
    bytes.find(|&b| b != b'=') == Some(b'[')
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

    fn rust(marked: &str, which: TextObject, around: bool) -> Option<String> {
        object(Grammar::Rust, marked, which, around)
    }

    #[test]
    fn an_edited_tree_after_lone_crs_gives_a_fresh_parses_objects() {
        let (edited, fresh, text) = crate::fixtures::edited_after_lone_crs();
        let source = text.to_string();
        let b = source.find("b()").unwrap_or_default();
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

    #[test]
    #[allow(clippy::too_many_lines)]
    fn new_grammars_select_their_objects() {
        use TextObject::{Argument, Comment, Function, Key, Type, Value};
        let cases: [(Grammar, &str, TextObject, bool, &str); 46] = [
            (
                Grammar::Go,
                "func f(a int) {\n\tg(^a)\n}\n",
                Function,
                true,
                "[func f(a int) {\n\tg(a)\n}]\n",
            ),
            (
                Grammar::Go,
                "func f(a int) {\n\tg(^a)\n}\n",
                Function,
                false,
                "func f(a int) {\n\t[g(a)]\n}\n",
            ),
            (
                Grammar::Go,
                "func (p *P) M() {\n\t^x()\n}\n",
                Function,
                true,
                "[func (p *P) M() {\n\tx()\n}]\n",
            ),
            (
                Grammar::Go,
                "type P struct {\n\t^X int\n}\n",
                Type,
                false,
                "type P struct {\n\t[X int]\n}\n",
            ),
            (
                Grammar::Go,
                "type S interface {\n\t^A()\n}\n",
                Type,
                false,
                "type S interface {\n\t[A()]\n}\n",
            ),
            (
                Grammar::Go,
                "func f() {\n\tg(a, ^b)\n}\n",
                Argument,
                true,
                "func f() {\n\tg(a[, b])\n}\n",
            ),
            (
                Grammar::Go,
                "// a\n// ^b\nfunc f() {}\n",
                Comment,
                true,
                "[// a\n// b]\nfunc f() {}\n",
            ),
            (
                Grammar::Go,
                "func f() {\n\t^x := 1\n}\n",
                Key,
                false,
                "func f() {\n\t[x] := 1\n}\n",
            ),
            (
                Grammar::Go,
                "func f() {\n\tx := ^1\n}\n",
                Value,
                false,
                "func f() {\n\tx := [1]\n}\n",
            ),
            (
                Grammar::Python,
                "def f(a):\n    x = 1\n    return ^x\n",
                Function,
                true,
                "[def f(a):\n    x = 1\n    return x]\n",
            ),
            (
                Grammar::Python,
                "def f(a):\n    x = 1\n    return ^x\n",
                Function,
                false,
                "def f(a):\n    [x = 1\n    return x]\n",
            ),
            (
                Grammar::Python,
                "g = lambda a: ^a + 1\n",
                Function,
                false,
                "g = lambda a: [a + 1]\n",
            ),
            (
                Grammar::Python,
                "class A:\n    def f(self):\n        ^pass\n",
                Type,
                true,
                "[class A:\n    def f(self):\n        pass]\n",
            ),
            (
                Grammar::Python,
                "f(a, ^b)\n",
                Argument,
                false,
                "f(a, [b])\n",
            ),
            (
                Grammar::Python,
                "# a\n# ^b\nx = 1\n",
                Comment,
                true,
                "[# a\n# b]\nx = 1\n",
            ),
            (Grammar::Python, "^x = 1\n", Key, false, "[x] = 1\n"),
            (
                Grammar::Python,
                "d = {\"a\": ^1}\n",
                Value,
                false,
                "d = {\"a\": [1]}\n",
            ),
            (Grammar::Python, "f(a=^1)\n", Key, true, "f([a=]1)\n"),
            (
                Grammar::Lua,
                "function f(a)\n  return ^a\nend\n",
                Function,
                true,
                "[function f(a)\n  return a\nend]\n",
            ),
            (
                Grammar::Lua,
                "function f(a)\n  return ^a\nend\n",
                Function,
                false,
                "function f(a)\n  [return a]\nend\n",
            ),
            (
                Grammar::Lua,
                "local g = function() ^return 1 end\n",
                Function,
                true,
                "local g = [function() return 1 end]\n",
            ),
            (
                Grammar::Lua,
                "local M = {\n  ^a = 1,\n}\n",
                Type,
                true,
                "[local M = {\n  a = 1,\n}]\n",
            ),
            (
                Grammar::Lua,
                "local M = {\n  ^a = 1,\n}\n",
                Type,
                false,
                "local M = {\n  [a = 1,]\n}\n",
            ),
            (Grammar::Lua, "f(a, ^b)\n", Argument, true, "f(a[, b])\n"),
            (
                Grammar::Lua,
                "-- a\n-- ^b\nx = 1\n",
                Comment,
                true,
                "[-- a\n-- b]\nx = 1\n",
            ),
            (
                Grammar::Lua,
                "--[[ a ]]\n-- ^b\nx = 1\n",
                Comment,
                true,
                "--[[ a ]]\n[-- b]\nx = 1\n",
            ),
            (
                Grammar::Lua,
                "local t = { ^x = 1 }\n",
                Key,
                false,
                "local t = { [x] = 1 }\n",
            ),
            (Grammar::Lua, "x = ^1\n", Value, false, "x = [1]\n"),
            (
                Grammar::Php,
                "<?php\nfunction f($a) {\n    return ^$a;\n}\n",
                Function,
                false,
                "<?php\nfunction f($a) {\n    [return $a;]\n}\n",
            ),
            (
                Grammar::Php,
                "<?php\nclass A {\n    public function f() {\n        ^g();\n    }\n}\n",
                Function,
                true,
                "<?php\nclass A {\n    [public function f() {\n        g();\n    }]\n}\n",
            ),
            (
                Grammar::Php,
                "<?php\ninterface S {\n    ^public function f();\n}\n",
                Type,
                false,
                "<?php\ninterface S {\n    [public function f();]\n}\n",
            ),
            (
                Grammar::Php,
                "<?php\nf($a, ^$b);\n",
                Argument,
                false,
                "<?php\nf($a, [$b]);\n",
            ),
            (
                Grammar::Php,
                "<?php\n# a\n# ^b\n$x = 1;\n",
                Comment,
                true,
                "<?php\n[# a\n# b]\n$x = 1;\n",
            ),
            (
                Grammar::Php,
                "<?php\n$a = ['k' => ^1];\n",
                Value,
                false,
                "<?php\n$a = ['k' => [1]];\n",
            ),
            (
                Grammar::Php,
                "<?php\n^$x = 1;\n",
                Key,
                false,
                "<?php\n[$x] = 1;\n",
            ),
            (
                Grammar::Javascript,
                "function f(a) {\n  return ^a;\n}\n",
                Function,
                false,
                "function f(a) {\n  [return a;]\n}\n",
            ),
            (
                Grammar::Javascript,
                "const g = (a) => ^a + 1;\n",
                Function,
                true,
                "const g = [(a) => a + 1];\n",
            ),
            (
                Grammar::Javascript,
                "class A {\n  ^m() {}\n}\n",
                Type,
                false,
                "class A {\n  [m() {}]\n}\n",
            ),
            (
                Grammar::Javascript,
                "const o = { ^a: 1 };\n",
                Key,
                false,
                "const o = { [a]: 1 };\n",
            ),
            (
                Grammar::Javascript,
                "let x = ^1;\n",
                Value,
                true,
                "let x = [1;]\n",
            ),
            (
                Grammar::Typescript,
                "interface S {\n  ^a: number;\n}\n",
                Type,
                false,
                "interface S {\n  [a: number;]\n}\n",
            ),
            (
                Grammar::Typescript,
                "type T = ^{ a: number };\n",
                Type,
                false,
                "type T = { [a: number] };\n",
            ),
            (
                Grammar::Typescript,
                "function f<A, ^B>() {}\n",
                Argument,
                true,
                "function f<A[, B]>() {}\n",
            ),
            (
                Grammar::Typescript,
                "interface S {\n  ^a: number;\n}\n",
                Value,
                false,
                "interface S {\n  a: [number];\n}\n",
            ),
            (
                Grammar::Tsx,
                "const v = () => ^<div />;\n",
                Function,
                false,
                "const v = () => [<div />];\n",
            ),
            (
                Grammar::Tsx,
                "enum E {\n  ^A,\n}\n",
                Type,
                false,
                "enum E {\n  [A,]\n}\n",
            ),
        ];
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|&(grammar, marked, which, around, expected)| {
                let found = object(grammar, marked, which, around);
                (found.as_deref() != Some(expected))
                    .then(|| format!("{grammar} {which:?} around={around} {marked:?}: {found:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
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
    fn objects_in_injected_code_come_from_its_layer() {
        use TextObject::{Function, Key, Type, Value};
        let script = "<div>\n<script>\nfunction f() {\n  re^turn 1;\n}\n</script>\n</div>\n";
        assert_eq!(
            object(Grammar::Html, script, Function, false),
            Some(
                "<div>\n<script>\nfunction f() {\n  [return 1;]\n}\n</script>\n</div>\n".to_owned()
            )
        );
        assert_eq!(
            object(Grammar::Html, script, Function, true),
            Some(
                "<div>\n<script>\n[function f() {\n  return 1;\n}]\n</script>\n</div>\n".to_owned()
            )
        );
        assert_eq!(
            object(
                Grammar::Html,
                "<p><script>l^et a;</script></p>\n",
                Type,
                true
            ),
            Some("<p>[<script>let a;</script>]</p>\n".to_owned())
        );
        assert_eq!(
            object(
                Grammar::Html,
                "<style>.a { co^lor: red; }</style>\n",
                Key,
                false
            ),
            Some("<style>.a { [color]: red; }</style>\n".to_owned())
        );
        assert_eq!(
            object(Grammar::Html, "<a href=\"^x\">y</a>\n", Value, false),
            Some("<a href=[\"x\"]>y</a>\n".to_owned())
        );
        let component = "<template>\n  <a :href=\"lin^k\" @click=\"go\">x</a>\n</template>\n<script>\nexport default { methods: { go() { re^turn 1 } } }\n</script>\n";
        assert_eq!(
            object(
                Grammar::Vue,
                &component.replacen("re^turn", "return", 1),
                Value,
                false
            ),
            Some("<template>\n  <a :href=[\"link\"] @click=\"go\">x</a>\n</template>\n<script>\nexport default { methods: { go() { return 1 } } }\n</script>\n".to_owned())
        );
        assert_eq!(
            object(
                Grammar::Vue,
                &component.replacen("lin^k", "link", 1),
                Function,
                false
            ),
            Some("<template>\n  <a :href=\"link\" @click=\"go\">x</a>\n</template>\n<script>\nexport default { methods: { go() { [return 1] } } }\n</script>\n".to_owned())
        );
        let page = "<p>\n<?php function g() { re^turn 1; } ?>\n</p>\n";
        assert_eq!(
            object(Grammar::Php, page, Function, false),
            Some("<p>\n<?php function g() { [return 1;] } ?>\n</p>\n".to_owned())
        );
    }

    #[test]
    fn markdown_sections_and_comments() {
        use TextObject::{Comment, Function};
        let doc = "# A\n\ntext\n\n## B\n\nin ^b\n\n# C\n";
        assert_eq!(
            object(Grammar::Markdown, doc, Function, true),
            Some("# A\n\ntext\n\n[## B\n\nin b\n\n]# C\n".to_owned())
        );
        assert_eq!(object(Grammar::Markdown, doc, Function, false), None);
        assert_eq!(
            object(
                Grammar::Markdown,
                "# A\n\nte^xt\n\n```rust\nfn f() {}\n```\n",
                Function,
                true
            ),
            Some("[# A\n\ntext\n\n```rust\nfn f() {}\n```\n]".to_owned())
        );
        assert_eq!(
            object(
                Grammar::Markdown,
                "# A\n\n```rust\nfn f() { ^1 }\n```\n",
                Function,
                false
            ),
            Some("# A\n\n```rust\nfn f() { [1] }\n```\n".to_owned())
        );
        assert_eq!(
            object(
                Grammar::Markdown,
                "a\n\n<!-- n^ote -->\n\nb\n",
                Comment,
                true
            ),
            Some("a\n\n[<!-- note -->]\n\nb\n".to_owned())
        );
        assert_eq!(
            object(Grammar::Markdown, "a <!-- n^ote --> b\n", Comment, true),
            Some("a [<!-- note -->] b\n".to_owned())
        );
        assert_eq!(object(Grammar::Markdown, "a ^b\n", Comment, true), None);
    }

    #[test]
    fn expand_leaves_an_injected_root_for_its_host() {
        let source = "<p><script>a;</script></p>\n";
        let text = Rope::from_str(source);
        let syntax = syntax(Grammar::Html, &text);
        let a = source.find("a;").unwrap_or_default();
        let mut bytes = a..a + 1;
        let mut seen = Vec::new();
        while let Some(next) = expand(&syntax, bytes.clone()) {
            seen.push(&source[next.clone()]);
            bytes = next;
        }
        assert_eq!(
            seen,
            [
                "a;",
                "<script>a;</script>",
                "<p><script>a;</script></p>",
                "<p><script>a;</script></p>\n",
            ]
        );
    }

    #[test]
    fn shrink_goes_into_an_injected_layer() {
        let source = "<script>a; b;</script>\n";
        let text = Rope::from_str(source);
        let syntax = syntax(Grammar::Html, &text);
        let raw = source.find("a;").unwrap_or_default()..source.find("</").unwrap_or_default();
        assert_eq!(shrink(&syntax, raw).map(|r| &source[r]), Some("a;"));
        let tag = 0..source.find('\n').unwrap_or_default();
        assert_eq!(shrink(&syntax, tag).map(|r| &source[r]), Some("<script>"));
    }

    #[test]
    fn shrink_over_several_trees_goes_into_a_deeper_layer_inside() {
        let shrunk = |grammar, source: &'static str, bytes: Range<usize>| {
            let text = Rope::from_str(source);
            shrink(&syntax(grammar, &text), bytes).map(|r| &source[r])
        };
        let html = "<p>a</p>\n<script>a; b;</script>\n";
        assert_eq!(shrunk(Grammar::Html, html, 1..22), Some("a;"));
        let blank = "<p>a</p><script> </script>\n";
        assert_eq!(shrunk(Grammar::Html, blank, 1..17), None);
        let quote = "> a\n> b\n";
        assert_eq!(shrunk(Grammar::Markdown, quote, 1..7), Some("a\n> b"));
    }
}
