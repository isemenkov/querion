use glyph_core::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, Query, QueryCursor};

use crate::grammar::QueryKind;
use crate::parse::Syntax;

/// How to indent a line opened at a byte, from the grammar's
/// `indents.scm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Indent {
    /// The line whose indentation the new line starts from.
    pub base_line: usize,
    /// Indent units added to it.
    pub levels: u8,
    /// Only spaces and tabs lie between the byte and the closing
    /// delimiter, which then goes on a line of its own at the base line's
    /// indentation.
    pub closing_on_next: bool,
}

/// The indentation of a line break inserted at `byte`: one level more
/// than the line of the innermost `@indent` node whose opening delimiter
/// ends at or before `byte` and whose closing one starts at or after it.
/// When only spaces and tabs lie between `byte` and the closing delimiter
/// the delimiter moves to the base indentation: on the new line itself
/// (no level added) when nothing but them comes before `byte` on its
/// line, else on a line after it.
/// `None` inside an `@indent.ignore` node (strings, comments), outside
/// every indent node, or without a tree.
#[must_use]
pub fn indent_for_newline(syntax: &Syntax, text: &Rope, byte: usize) -> Option<Indent> {
    let tree = syntax.tree()?;
    let query = syntax.grammar().query(QueryKind::Indents).ok()?;
    let indent = query.capture_index_for_name("indent")?;
    let ignore = query.capture_index_for_name("indent.ignore");
    let byte = byte.min(text.len_bytes());
    let mut cursor = QueryCursor::new();
    cursor.set_max_start_depth(Some(0));
    let mut at = tree.tree.root_node().descendant_for_byte_range(byte, byte);
    while let Some(node) = at {
        let captured = captures_on(&mut cursor, query, node, text);
        let inside = node.start_byte() < byte && byte < node.end_byte();
        if inside && captured.iter().any(|&index| Some(index) == ignore) {
            return None;
        }
        if captured.contains(&indent)
            && let Some(found) = delimited(text, node, byte)
        {
            return Some(found);
        }
        at = node.parent();
    }
    None
}

/// The capture indices the query puts on `node` itself.
fn captures_on(cursor: &mut QueryCursor, query: &Query, node: Node<'_>, text: &Rope) -> Vec<u32> {
    let source = |node: Node<'_>| {
        text.get_byte_slice(node.byte_range())
            .into_iter()
            .flat_map(|slice| slice.chunks())
            .map(str::as_bytes)
    };
    let mut found = Vec::new();
    let mut matches = cursor.matches(query, node, source);
    while let Some(m) = matches.next() {
        found.extend(
            m.captures()
                .iter()
                .filter(|capture| capture.node == node)
                .map(|capture| capture.index),
        );
    }
    found
}

fn delimited(text: &Rope, node: Node<'_>, byte: usize) -> Option<Indent> {
    let count = node.child_count();
    if count < 2 {
        return None;
    }
    let open = node.child(0)?;
    let close = node.child(count - 1)?;
    if open.is_named() || close.is_named() || open.end_byte() > byte || close.start_byte() < byte {
        return None;
    }
    let blank = |from: usize, to: usize| {
        text.get_byte_slice(from..to)
            .is_some_and(|gap| gap.bytes().all(|b| b == b' ' || b == b'\t'))
    };
    let closing_follows = !close.is_missing() && blank(byte, close.start_byte());
    let line_start = text.line_to_byte(text.byte_to_line(byte));
    let first_on_line = blank(line_start, byte);
    Some(Indent {
        base_line: text.byte_to_line(open.start_byte()),
        levels: u8::from(!(closing_follows && first_on_line)),
        closing_on_next: closing_follows && !first_on_line,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unnecessary_wraps)]

    use super::*;
    use crate::grammar::Grammar;
    use crate::parse::parse;

    fn indent(grammar: Grammar, marked: &str) -> Option<Indent> {
        let byte = marked.find('|').unwrap_or_default();
        let source = marked.replacen('|', "", 1);
        indent_in(grammar, &Rope::from_str(&source), byte)
    }

    fn indent_in(grammar: Grammar, text: &Rope, byte: usize) -> Option<Indent> {
        let mut syntax = Syntax::new(grammar);
        if let Some(tree) = parse(grammar, text, None) {
            syntax.set_tree(tree);
        }
        indent_for_newline(&syntax, text, byte)
    }

    const fn at(base_line: usize, closing_on_next: bool) -> Option<Indent> {
        Some(Indent {
            base_line,
            levels: 1,
            closing_on_next,
        })
    }

    const fn closing(base_line: usize) -> Option<Indent> {
        Some(Indent {
            base_line,
            levels: 0,
            closing_on_next: false,
        })
    }

    #[test]
    fn rust_blocks_and_lists() {
        let rust = |marked| indent(Grammar::Rust, marked);
        assert_eq!(rust("fn f() {|\n    a();\n}\n"), at(0, false));
        assert_eq!(rust("fn f() {\n    a();|\n}\n"), at(0, false));
        assert_eq!(rust("fn f() {|}\n"), at(0, true));
        assert_eq!(rust("fn f() {| }\n"), at(0, true));
        assert_eq!(rust("fn f() {|a}\n"), at(0, false));
        assert_eq!(rust("fn f() {\n    a();\n|}\n"), closing(0));
        assert_eq!(rust("fn f() {\n    a();\n  |  }\n"), closing(0));
        assert_eq!(
            rust("fn f() {\n    if x {\n        a();|\n    }\n}\n"),
            at(1, false)
        );
        assert_eq!(rust("fn f() {\n    g(|a, b);\n}\n"), at(1, false));
        assert_eq!(rust("fn f() {\n    g(a, b|);\n}\n"), at(1, true));
        assert_eq!(rust("struct S {|\n}\n"), at(0, false));
        assert_eq!(rust("fn f() {\n    match x {|\n    }\n}\n"), at(1, false));
        assert_eq!(rust("use a::{|b};\n"), at(0, false));
        assert_eq!(rust("fn f() {\n    vec![|1];\n}\n"), at(1, false));
    }

    #[test]
    fn nothing_at_top_level_or_inside_strings_and_comments() {
        let rust = |marked| indent(Grammar::Rust, marked);
        assert_eq!(rust("fn f() {}|\n"), None);
        assert_eq!(rust("|fn f() {}\n"), None);
        assert_eq!(rust("fn f() {\n    let s = \"a|b\";\n}\n"), None);
        assert_eq!(rust("fn f() {\n    // a|b\n}\n"), None);
        assert_eq!(rust("fn f() {\n    /* a|b */\n}\n"), None);
        assert_eq!(rust("fn f() {\n    // ab|\n}\n"), at(0, false));
        let no_tree = indent_for_newline(&Syntax::new(Grammar::Rust), &Rope::from_str("{}"), 1);
        assert_eq!(no_tree, None);
    }

    #[test]
    fn json_and_toml() {
        let json = |marked| indent(Grammar::Json, marked);
        assert_eq!(json("{|}"), at(0, true));
        assert_eq!(json("{\n  \"a\": [|1, 2]\n}"), at(1, false));
        assert_eq!(json("{\"a\": \"x|y\"}"), None);
        let toml = |marked| indent(Grammar::Toml, marked);
        assert_eq!(toml("a = [|\n  1,\n]\n"), at(0, false));
        assert_eq!(toml("t = { a = 1,| b = 2 }\n"), at(0, false));
        assert_eq!(toml("a = 1|\n"), None);
        assert_eq!(toml("a = \"x|y\"\n"), None);
    }

    #[test]
    fn ignored_nodes_end_at_their_delimiters() {
        let rust = |marked| indent(Grammar::Rust, marked);
        assert_eq!(rust("fn f() {\n    let s = |\"ab\";\n}\n"), at(0, false));
        assert_eq!(rust("fn f() {\n    |/* a */\n}\n"), at(0, false));
    }

    #[test]
    fn only_bracket_delimiters_open_an_indent() {
        let rust = |marked| indent(Grammar::Rust, marked);
        assert_eq!(rust("fn f() {\n    let S {| a } = s;\n}\n"), at(0, false));
        assert_eq!(rust("fn f() {\n    g |(a);\n}\n"), at(0, false));
    }

    #[test]
    fn positions_across_rope_chunks() {
        let body = "    let abcdefghijklmnop = 1;\n".repeat(20);
        let source = format!("fn f() {{\n{body}    g(1, 2);\n}}\n");
        let text = Rope::from_str(&source);
        assert!(text.chunks().count() > 1);
        let paren = source.rfind('(').unwrap_or_default() + 1;
        let line = text.byte_to_line(paren);
        assert_eq!(indent_in(Grammar::Rust, &text, paren), at(line, false));
        let close = source.rfind('}').unwrap_or_default();
        assert_eq!(indent_in(Grammar::Rust, &text, close), closing(0));
        assert_eq!(indent_in(Grammar::Rust, &text, close - 1), at(0, false));
    }
}
