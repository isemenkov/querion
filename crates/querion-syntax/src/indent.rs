use querion_core::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, Query, QueryCursor};

use crate::grammar::{Grammar, QueryKind};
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

/// Where a line placed after the line holding `byte` belongs, from the
/// grammar's `indents.scm`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LineIndent {
    /// Outside every indent node: column 0.
    Top,
    /// Inside an indent node or after a block header.
    In {
        /// The line whose indentation the line starts from.
        base_line: usize,
        /// Indent units added to it.
        levels: u8,
        /// The text of the node's closing delimiter; a line starting with
        /// it takes one level less. `None` after a header.
        closer: Option<String>,
    },
}

/// As `indent_for_newline` for a whole line placed after the one holding
/// `byte` (asked at that line's content end): `Top` outside every indent
/// node of a grammar whose blocks all have delimiters. `None` inside an
/// `@indent.ignore` node, without a tree, and outside every indent node
/// of a grammar with `@indent.after` headers, whose blocks the indentation
/// alone ends.
#[must_use]
pub fn indent_for_line(syntax: &Syntax, text: &Rope, byte: usize) -> Option<LineIndent> {
    let tree = syntax.tree()?;
    let byte = byte.min(text.len_bytes());
    for layer in tree.at(&(byte..byte)) {
        match indent_in(layer.grammar, layer.root, text, byte) {
            Decided::Indent(indent, closer) => {
                return Some(LineIndent::In {
                    base_line: indent.base_line,
                    levels: indent.levels,
                    closer: closer
                        .and_then(|range| text.get_byte_slice(range))
                        .map(|slice| slice.to_string())
                        .filter(|closer| !closer.is_empty()),
                });
            }
            Decided::Ignored | Decided::Outside { headers: true } => return None,
            Decided::Outside { headers: false } => {}
        }
    }
    Some(LineIndent::Top)
}

/// The indentation of a line break inserted at `byte`: one level more
/// than the line of the innermost `@indent` node whose opening delimiter
/// ends at or before `byte` and whose closing one starts at or after it.
/// When only spaces and tabs lie between `byte` and the closing delimiter
/// the delimiter moves to the base indentation: on the new line itself
/// (no level added) when nothing but them comes before `byte` on its
/// line, else on a line after it.
///
/// A header ending in an `@indent.after` node (Python's `:`, Lua's
/// `then` in a block not closed yet), with only spaces and tabs between
/// it and `byte` and nothing but them or a comment after `byte` on the
/// line, indents one level from the line its statement starts on (the
/// node's own line inside an `ERROR`), unless an `@indent` node inside
/// that statement applies first.
///
/// An `@indent.tag` node (an HTML element) is an `@indent` node whose
/// delimiters are its first and last children, its start and end tags.
///
/// The innermost layer holding `byte` decides; outside every indent node
/// of it, the layer around it does. `None` inside an `@indent.ignore`
/// node (strings, comments), outside every indent node, or without a
/// tree.
#[must_use]
pub fn indent_for_newline(syntax: &Syntax, text: &Rope, byte: usize) -> Option<Indent> {
    let tree = syntax.tree()?;
    let byte = byte.min(text.len_bytes());
    for layer in tree.at(&(byte..byte)) {
        match indent_in(layer.grammar, layer.root, text, byte) {
            Decided::Indent(indent, _) => return Some(indent),
            Decided::Ignored => return None,
            Decided::Outside { .. } => {}
        }
    }
    None
}

/// What one layer says about a line break.
enum Decided {
    /// With the byte range of the node's closing delimiter.
    Indent(Indent, Option<std::ops::Range<usize>>),
    Ignored,
    /// `headers` when the grammar has `@indent.after` nodes.
    Outside {
        headers: bool,
    },
}

fn indent_in(grammar: Grammar, root: Node<'_>, text: &Rope, byte: usize) -> Decided {
    let Ok(query) = grammar.query(QueryKind::Indents) else {
        return Decided::Outside { headers: false };
    };
    let indent = query.capture_index_for_name("indent");
    let tag = query.capture_index_for_name("indent.tag");
    let ignore = query.capture_index_for_name("indent.ignore");
    let mut cursor = QueryCursor::new();
    cursor.set_max_start_depth(Some(0));
    let after_index = query.capture_index_for_name("indent.after");
    let header =
        after_index.and_then(|after| header_before(&mut cursor, query, after, root, text, byte));
    let after = header.map_or(
        Decided::Outside {
            headers: after_index.is_some(),
        },
        |(_, base_line)| {
            Decided::Indent(
                Indent {
                    base_line,
                    levels: 1,
                    closing_on_next: false,
                },
                None,
            )
        },
    );
    let mut at = root.descendant_for_byte_range(byte, byte);
    while let Some(node) = at {
        let captured = captures_on(&mut cursor, query, node, text);
        let has = |index: Option<u32>| index.is_some_and(|index| captured.contains(&index));
        let inside = node.start_byte() < byte && byte < node.end_byte();
        if inside && has(ignore) {
            return Decided::Ignored;
        }
        let tagged = has(tag);
        if (tagged || has(indent))
            && let Some((found, closer)) = delimited(text, node, byte, tagged)
        {
            let header_inside = header.is_some_and(|(statement, _)| {
                statement.id() != node.id()
                    && node.start_byte() <= statement.start_byte()
                    && statement.end_byte() <= node.end_byte()
            });
            return if header_inside {
                after
            } else {
                Decided::Indent(found, closer)
            };
        }
        at = node.parent();
    }
    after
}

/// The statement of the `@indent.after` node ending the text before
/// `byte` on its line, and the line the indentation starts from; `None`
/// when other text than a comment follows `byte` on the line.
fn header_before<'tree>(
    cursor: &mut QueryCursor,
    query: &Query,
    after: u32,
    root: Node<'tree>,
    text: &Rope,
    byte: usize,
) -> Option<(Node<'tree>, usize)> {
    let line = text.byte_to_line(byte);
    let line_start = text.line_to_byte(line);
    let line_end = line_start + text.line(line).len_bytes();
    let blank = |b: u8| b == b' ' || b == b'\t';
    let mut end = byte;
    while end > line_start && blank(text.byte(end - 1)) {
        end -= 1;
    }
    if end == line_start {
        return None;
    }
    let mut rest = byte;
    while rest < line_end && blank(text.byte(rest)) {
        rest += 1;
    }
    let comment_at = |at: usize| {
        let mut node = root.descendant_for_byte_range(at, at + 1);
        while let Some(found) = node.filter(|node| node.start_byte() == at) {
            if found.is_extra() {
                return true;
            }
            node = found.parent();
        }
        false
    };
    let rest_is_comment =
        rest == line_end || matches!(text.byte(rest), b'\n' | b'\r') || comment_at(rest);
    if !rest_is_comment {
        return None;
    }
    let mut node = root.descendant_for_byte_range(end - 1, end)?;
    while node.end_byte() == end {
        let statement = node.parent()?;
        if captures_in(cursor, query, statement, node, text).contains(&after) {
            let base = if statement.is_error() {
                node
            } else {
                statement
            };
            return Some((statement, text.byte_to_line(base.start_byte())));
        }
        node = statement;
    }
    None
}

/// The capture indices the query puts on `node` itself.
fn captures_on(cursor: &mut QueryCursor, query: &Query, node: Node<'_>, text: &Rope) -> Vec<u32> {
    captures_in(cursor, query, node, node, text)
}

/// The capture indices that patterns matching at `at` put on `node`.
fn captures_in(
    cursor: &mut QueryCursor,
    query: &Query,
    at: Node<'_>,
    node: Node<'_>,
    text: &Rope,
) -> Vec<u32> {
    let source = |node: Node<'_>| {
        text.get_byte_slice(node.byte_range())
            .into_iter()
            .flat_map(|slice| slice.chunks())
            .map(str::as_bytes)
    };
    let mut found = Vec::new();
    let mut matches = cursor.matches(query, at, source);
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

/// The indentation inside `node` between its first and last children,
/// which are tokens, or with `tag` any nodes, and the byte range of the
/// last child unless the parser made it up.
fn delimited(
    text: &Rope,
    node: Node<'_>,
    byte: usize,
    tag: bool,
) -> Option<(Indent, Option<std::ops::Range<usize>>)> {
    let count = node.child_count();
    if count < 2 {
        return None;
    }
    let open = node.child(0)?;
    let close = node.child(count - 1)?;
    if (!tag && (open.is_named() || close.is_named()))
        || open.end_byte() > byte
        || close.start_byte() < byte
    {
        return None;
    }
    let blank = |from: usize, to: usize| {
        text.get_byte_slice(from..to)
            .is_some_and(|gap| gap.bytes().all(|b| b == b' ' || b == b'\t'))
    };
    let closing_follows = !close.is_missing() && blank(byte, close.start_byte());
    let line_start = text.line_to_byte(text.byte_to_line(byte));
    let first_on_line = blank(line_start, byte);
    let indent = Indent {
        base_line: text.byte_to_line(open.start_byte()),
        levels: u8::from(!(closing_follows && first_on_line)),
        closing_on_next: closing_follows && !first_on_line,
    };
    Some((indent, (!close.is_missing()).then(|| close.byte_range())))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unnecessary_wraps)]

    use super::*;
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
    fn an_edited_tree_after_lone_crs_indents_as_a_fresh_parse() {
        let (edited, fresh, text) = crate::fixtures::edited_after_lone_crs();
        let byte = text.to_string().find("();").unwrap_or_default() + 3;
        assert_eq!(indent_for_newline(&edited, &text, byte), at(0, false));
        assert_eq!(indent_for_newline(&fresh, &text, byte), at(0, false));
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

    #[test]
    fn python_block_headers_indent_after_their_colon() {
        let python = |marked| indent(Grammar::Python, marked);
        assert_eq!(python("def f():|\n"), at(0, false));
        assert_eq!(python("class A:\n    def f(self):|\n"), at(1, false));
        assert_eq!(python("if x:\n    a()\nelse:|\n"), at(2, false));
        assert_eq!(python("if x:\n    a()\nelif y:|\n"), at(2, false));
        assert_eq!(python("for a in b:|\n"), at(0, false));
        assert_eq!(python("while x:|\n"), at(0, false));
        assert_eq!(python("with open(a) as f:|\n"), at(0, false));
        assert_eq!(
            python("try:|\n    a()\nexcept E:\n    pass\n"),
            at(0, false)
        );
        assert_eq!(python("def f(\n    a,\n):|\n    pass\n"), at(0, false));
        assert_eq!(python("def f():|  # c\n"), at(0, false));
        assert_eq!(python("def f():  |\n"), at(0, false));
        assert_eq!(python("def f(): pass|\n"), None);
        assert_eq!(python("def f():| pass\n"), None);
        assert_eq!(python("def f():\n    x = 1|\n"), None);
        assert_eq!(python("x = {\"a\": 1}|\n"), None);
        assert_eq!(python("s = \"a:|b\"\n"), None);
        assert_eq!(python("# a:|\n"), None);
        assert_eq!(python("f(|a, b)\n"), at(0, false));
        assert_eq!(python("x = [|]\n"), at(0, true));
        assert_eq!(python("def f():\n    g(|)\n"), at(1, true));
    }

    #[test]
    fn a_header_reads_only_its_own_line() {
        let python = |marked| indent(Grammar::Python, marked);
        assert_eq!(python("|def f():\n"), None);
        assert_eq!(python("def f():|"), at(0, false));
    }

    #[test]
    fn a_header_inside_a_delimited_node_indents_from_its_own_line() {
        let lua = |marked| indent(Grammar::Lua, marked);
        assert_eq!(lua("t = {\n  if x then|\n}\n"), at(1, false));
        assert_eq!(lua("f(\n  if x then|\n)\n"), at(1, false));
    }

    #[test]
    fn sql_parens_case_and_begin_blocks() {
        let sql = |marked| indent(Grammar::Sql, marked);
        assert_eq!(sql("CREATE TABLE t (|\n    a int\n);\n"), at(0, false));
        assert_eq!(sql("CREATE TABLE t (a int|);\n"), at(0, true));
        assert_eq!(
            sql("CREATE TABLE t (\n    a int,|\n    b int\n);\n"),
            at(0, false)
        );
        assert_eq!(sql("CREATE TABLE t (\n    a int\n|);\n"), closing(0));
        assert_eq!(sql("CREATE TABLE t (|\n"), at(0, false));
        assert_eq!(
            sql("SELECT a FROM t WHERE a IN (|\n    SELECT b FROM u\n);\n"),
            at(0, false)
        );
        assert_eq!(sql("INSERT INTO t VALUES (|1, 2);\n"), at(0, false));
        assert_eq!(sql("SELECT f(|\n"), at(0, false));
        assert_eq!(
            sql("SELECT\n    CASE|\n        WHEN a THEN 1\n    END;\n"),
            at(1, false)
        );
        assert_eq!(sql("SELECT CASE WHEN a THEN 1|\nEND;\n"), at(0, false));
        assert_eq!(sql("SELECT CASE|\n"), at(0, false));
        assert_eq!(sql("BEGIN;|\nDELETE FROM t;\nEND;\n"), at(0, false));
        assert_eq!(sql("BEGIN;\nDELETE FROM t;\n|END;\n"), closing(0));
        assert_eq!(
            sql(
                "CREATE FUNCTION f() RETURNS int AS $$\nBEGIN|\n    RETURN 1;\nEND;\n$$ LANGUAGE sql;\n"
            ),
            at(0, false)
        );
        assert_eq!(
            sql("CREATE PROCEDURE p() BEGIN ATOMIC|\n    DELETE FROM t;\nEND;\n"),
            at(0, false)
        );
        assert_eq!(sql("SELECT 1;|\n"), None);
        assert_eq!(sql("-- (|\n"), None);
        assert_eq!(sql("SELECT '(|';\n"), None);
    }

    #[test]
    fn lua_keyword_blocks() {
        let lua = |marked| indent(Grammar::Lua, marked);
        assert_eq!(lua("function f()|\nend\n"), at(0, false));
        assert_eq!(lua("function f()|end\n"), at(0, true));
        assert_eq!(lua("function f()\n  a()\n|end\n"), closing(0));
        assert_eq!(lua("if x then|\n  a()\nend\n"), at(0, false));
        assert_eq!(lua("if x then\n  a()\nelse|\n  b()\nend\n"), at(0, false));
        assert_eq!(lua("for i = 1, 3 do|\nend\n"), at(0, false));
        assert_eq!(lua("while x do|\nend\n"), at(0, false));
        assert_eq!(lua("do|\nend\n"), at(0, false));
        assert_eq!(lua("local g = function()|\nend\n"), at(0, false));
        assert_eq!(lua("repeat|\n  a()\nuntil x\n"), at(0, false));
        assert_eq!(lua("local t = {|\n}\n"), at(0, false));
        assert_eq!(lua("function f()|\n"), at(0, false));
        assert_eq!(lua("if x then|\n"), at(0, false));
        assert_eq!(lua("for i = 1, 3 do|\n"), at(0, false));
        assert_eq!(lua("local t = {|\n"), at(0, false));
        assert_eq!(lua("repeat|\n"), at(0, false));
        assert_eq!(lua("function f()\n  if x then|\n"), at(1, false));
        assert_eq!(lua("x = 1|\n"), None);
        assert_eq!(lua("-- then|\n"), None);
        assert_eq!(lua("s = \"do|\"\n"), None);
    }

    #[test]
    fn brace_languages() {
        let go = |marked| indent(Grammar::Go, marked);
        assert_eq!(go("func f() {|\n}\n"), at(0, false));
        assert_eq!(go("type S struct {|}\n"), at(0, true));
        assert_eq!(go("type S interface {|\n}\n"), at(0, false));
        assert_eq!(go("func f() {\n\tswitch x {|\n\t}\n}\n"), at(1, false));
        assert_eq!(go("import (|\n)\n"), at(0, false));
        assert_eq!(go("func f() {\n\ts := \"{|\"\n}\n"), None);
        let js = |marked| indent(Grammar::Javascript, marked);
        assert_eq!(js("function f() {|}\n"), at(0, true));
        assert_eq!(js("const o = {|\n};\n"), at(0, false));
        assert_eq!(js("const v = <div>{|a}</div>;\n"), at(0, false));
        assert_eq!(js("const s = `a{|`;\n"), None);
        let ts = |marked| indent(Grammar::Typescript, marked);
        assert_eq!(ts("interface S {|\n}\n"), at(0, false));
        assert_eq!(ts("enum E {|}\n"), at(0, true));
        let tsx = |marked| indent(Grammar::Tsx, marked);
        assert_eq!(tsx("const v = <div>{|a}</div>;\n"), at(0, false));
        assert_eq!(tsx("type T = {|\n};\n"), at(0, false));
        let php = |marked| indent(Grammar::Php, marked);
        assert_eq!(php("<?php\nfunction f() {|\n}\n"), at(1, false));
        assert_eq!(php("<?php\n$a = [|1];\n"), at(1, false));
        assert_eq!(php("<?php\nclass A {|}\n"), at(1, true));
        assert_eq!(php("<?php\n$s = \"{|\";\n"), None);
    }

    #[test]
    fn html_tags_and_injected_blocks() {
        let html = |marked| indent(Grammar::Html, marked);
        assert_eq!(html("<div>|</div>\n"), at(0, true));
        assert_eq!(html("<ul>\n  <li>a</li>|\n</ul>\n"), at(0, false));
        assert_eq!(html("<ul>\n  <li>a</li>\n|</ul>\n"), closing(0));
        assert_eq!(html("<p>a|"), None);
        assert_eq!(html("<!-- a| -->\n"), None);
        let style = "<style>\n  .a {|}\n</style>\n";
        assert_eq!(html(style), at(1, true));
        assert_eq!(html("<style>\n  .a {}|\n</style>\n"), at(0, false));
        assert_eq!(html("<script>\nf(\"a|\");\n</script>\n"), None);
        assert_eq!(
            indent(
                Grammar::Php,
                "<div>\n<script>\nif (a) {|}\n</script>\n</div>\n"
            ),
            at(2, true)
        );
    }

    #[test]
    fn vue_indents_its_template_and_keeps_blocks_flush() {
        let vue = |marked| indent(Grammar::Vue, marked);
        assert_eq!(vue("<template>|</template>\n"), at(0, true));
        assert_eq!(
            vue("<template>\n  <div>|</div>\n</template>\n"),
            at(1, true)
        );
        assert_eq!(
            vue("<script>\nexport default {|}\n</script>\n"),
            at(1, true)
        );
        assert_eq!(
            vue("<style lang=\"scss\">\n.a {|}\n</style>\n"),
            at(1, true)
        );
        assert_eq!(vue("<script>|\nconst a = 1\n</script>\n"), None);
    }

    fn line(grammar: Grammar, marked: &str) -> Option<LineIndent> {
        let byte = marked.find('|').unwrap_or_default();
        let source = marked.replacen('|', "", 1);
        let text = Rope::from_str(&source);
        let mut syntax = Syntax::new(grammar);
        if let Some(tree) = parse(grammar, &text, None) {
            syntax.set_tree(tree);
        }
        indent_for_line(&syntax, &text, byte)
    }

    fn inside(base_line: usize, closer: Option<&str>) -> Option<LineIndent> {
        Some(LineIndent::In {
            base_line,
            levels: 1,
            closer: closer.map(str::to_owned),
        })
    }

    #[test]
    fn lines_at_top_level_inside_blocks_strings_and_comments() {
        let rust = |marked| line(Grammar::Rust, marked);
        assert_eq!(rust("fn f() {}|\nfn g() {}\n"), Some(LineIndent::Top));
        assert_eq!(rust("|"), Some(LineIndent::Top));
        assert_eq!(rust("fn f() {|\n    a();\n}\n"), inside(0, Some("}")));
        assert_eq!(
            rust("fn f() {\n    if x {\n        a();|\n    }\n}\n"),
            inside(1, Some("}"))
        );
        assert_eq!(
            rust("fn f() {\n    g(\n        a,|\n    );\n}\n"),
            inside(1, Some(")"))
        );
        assert_eq!(rust("const S: &str = \"a|\nb\";\n"), None);
        assert_eq!(rust("/* a|\nb */\n"), None);
        let no_tree = indent_for_line(&Syntax::new(Grammar::Rust), &Rope::from_str("{}"), 1);
        assert_eq!(no_tree, None);
        let json = |marked| line(Grammar::Json, marked);
        assert_eq!(json("{\n  \"a\": 1,|\n  \"b\": 2\n}"), inside(0, Some("}")));
    }

    #[test]
    fn lines_of_languages_with_headers() {
        let python = |marked| line(Grammar::Python, marked);
        assert_eq!(python("def f():|\n    pass\n"), inside(0, None));
        assert_eq!(python("def f():\n    x = 1|\n"), None);
        assert_eq!(python("x = 1|\n"), None);
        assert_eq!(python("f(\n    a,|\n)\n"), inside(0, Some(")")));
    }

    #[test]
    fn style_sheets() {
        let css = |marked| indent(Grammar::Css, marked);
        assert_eq!(css(".a {|}\n"), at(0, true));
        assert_eq!(css(".a {\n  b: c;|\n}\n"), at(0, false));
        assert_eq!(css("@media (a) {\n  .b {|}\n}\n"), at(1, true));
        assert_eq!(css("a { b: \"c|\"; }\n"), None);
        assert_eq!(indent(Grammar::Scss, "@mixin m($a,|) {}\n"), at(0, true));
    }
}
