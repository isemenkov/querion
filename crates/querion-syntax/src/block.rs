use std::ops::Range;

use querion_core::Rope;

use crate::parse::Syntax;

/// The nodes of the kinds the grammar's `blocks.scm` names that overlap
/// `bytes` and span two or more lines, the ones enclosing `bytes`
/// included, each without the whitespace at its end; sorted by start,
/// the longer first on one start, without repeats. Empty without a
/// tree. Only the multi-line nodes overlapping `bytes` are walked into,
/// as a node on one line holds no block.
#[must_use]
pub fn code_blocks(syntax: &Syntax, text: &Rope, bytes: Range<usize>) -> Vec<Range<usize>> {
    let Some(tree) = syntax.tree() else {
        return Vec::new();
    };
    let kinds = syntax.grammar().block_kinds();
    let len = text.len_bytes();
    let bytes = bytes.start.min(len)..bytes.end.min(len);
    let overlaps = |range: &Range<usize>| {
        range.start < bytes.end.max(bytes.start + 1) && bytes.start < range.end
    };
    let mut blocks = Vec::new();
    let mut cursor = tree.root.walk();
    loop {
        let node = cursor.node();
        let range = node.byte_range();
        if overlaps(&range) && node.end_position().row > node.start_position().row {
            if node.is_named()
                && kinds
                    .get(usize::from(node.kind_id()))
                    .copied()
                    .unwrap_or(false)
                && let Some(range) = multi_line(text, range)
            {
                blocks.push(range);
            }
            if cursor.goto_first_child_for_byte(bytes.start).is_some() {
                continue;
            }
        }
        loop {
            if cursor.goto_next_sibling()
                && cursor.node().start_byte() < bytes.end.max(bytes.start + 1)
            {
                break;
            }
            if !cursor.goto_parent() {
                blocks.sort_unstable_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
                blocks.dedup();
                return blocks;
            }
        }
    }
}

/// `range` without the whitespace at its end, when it still reaches
/// past its first line: a TOML table ends after the blank lines below
/// its last key.
fn multi_line(text: &Rope, range: Range<usize>) -> Option<Range<usize>> {
    let first = text.byte_to_line(range.start);
    let mut end = range.end;
    while end > range.start && text.byte(end - 1).is_ascii_whitespace() {
        end -= 1;
    }
    (end > range.start && text.byte_to_line(end - 1) > first).then_some(range.start..end)
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;
    use crate::grammar::{Grammar, QueryKind};
    use crate::parse::parse;

    fn syntax(grammar: Grammar, text: &Rope) -> Syntax {
        let mut syntax = Syntax::new(grammar);
        if let Some(tree) = parse(grammar, text, None) {
            syntax.set_tree(tree);
        }
        syntax
    }

    fn lines(grammar: Grammar, source: &str, bytes: Range<usize>) -> Vec<(usize, usize)> {
        let text = Rope::from_str(source);
        code_blocks(&syntax(grammar, &text), &text, bytes)
            .into_iter()
            .map(|range| {
                (
                    text.byte_to_line(range.start),
                    text.byte_to_line(range.end - 1),
                )
            })
            .collect()
    }

    fn all(grammar: Grammar, source: &str) -> Vec<(usize, usize)> {
        lines(grammar, source, 0..source.len())
    }

    fn queried(grammar: Grammar, text: &Rope, bytes: Range<usize>) -> Vec<Range<usize>> {
        use streaming_iterator::StreamingIterator;
        let syntax = syntax(grammar, text);
        let (Some(tree), Ok(query)) = (syntax.tree(), grammar.query(QueryKind::Blocks)) else {
            return Vec::new();
        };
        let mut cursor = tree_sitter::QueryCursor::new();
        cursor.set_byte_range(bytes.start..bytes.end.max(bytes.start + 1));
        let mut found = Vec::new();
        let mut matches = cursor.matches(query, tree.root.root_node(), &[][..]);
        while let Some(m) = matches.next() {
            for capture in m.captures() {
                let range = capture.node.byte_range();
                if range.start < bytes.end.max(bytes.start + 1) && bytes.start < range.end {
                    found.extend(multi_line(text, range));
                }
            }
        }
        found.sort_unstable_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
        found.dedup();
        found
    }

    #[test]
    fn the_walk_finds_what_the_blocks_query_matches() {
        let samples = [
            (Grammar::Rust, include_str!("parse.rs")),
            (
                Grammar::Json,
                "{\n  \"a\": [\n    1,\n    {\"b\": [\n      2\n    ]}\n  ]\n}\n",
            ),
            (
                Grammar::Toml,
                "a = 1\n[t]\nx = [\n  1,\n]\n\n[[u]]\ny = { z = 2 }\nw = 3\n",
            ),
        ];
        for (grammar, source) in samples.into_iter().chain(crate::fixtures::SAMPLES) {
            let text = Rope::from_str(source);
            let syntax = syntax(grammar, &text);
            let lines = text.len_lines();
            for from in (0..lines).step_by(7) {
                for to in [from, from + 1, from + 9, lines] {
                    let to = to.min(lines);
                    let bytes = text.line_to_byte(from)..text.line_to_byte(to);
                    assert_eq!(
                        code_blocks(&syntax, &text, bytes.clone()),
                        queried(grammar, &text, bytes.clone()),
                        "{grammar} {bytes:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn nested_rust_blocks_nest() {
        let source = "fn f(x: u8) {\n    if x > 1 {\n        match x {\n            2 => {}\n            _ => {}\n        }\n    }\n}\n";
        assert_eq!(all(Grammar::Rust, source), [(0, 7), (1, 6), (2, 5)]);
    }

    #[test]
    fn single_line_blocks_are_left_out() {
        assert_eq!(all(Grammar::Rust, "fn f() { g(1, 2); }\nfn h() {}\n"), []);
        assert_eq!(all(Grammar::Rust, ""), []);
    }

    #[test]
    fn a_closure_in_a_call_gives_two_ranges_on_the_same_lines() {
        let source = "fn f() {\n    g(|x| {\n        x\n    });\n}\n";
        assert_eq!(all(Grammar::Rust, source), [(0, 4), (1, 3), (1, 3)]);
    }

    #[test]
    fn else_gives_two_siblings_meeting_on_one_line() {
        let source = "fn f() {\n    if a {\n        b();\n    } else {\n        c();\n    }\n}\n";
        assert_eq!(all(Grammar::Rust, source), [(0, 6), (1, 3), (3, 5)]);
    }

    #[test]
    fn a_range_inside_a_long_function_gives_the_function_too() {
        let body = (0..200).fold(String::new(), |mut out, n| {
            let _ = writeln!(out, "    let v{n} = {n};");
            out
        });
        let source = format!("mod m {{\nfn f() {{\n{body}    g(\n        1,\n    );\n}}\n}}\n");
        let text = Rope::from_str(&source);
        let from = text.line_to_byte(100);
        let to = text.line_to_byte(205);
        assert_eq!(
            lines(Grammar::Rust, &source, from..to),
            [(0, 206), (1, 205), (202, 204)]
        );
        assert_eq!(
            lines(Grammar::Rust, &source, from..from + 1),
            [(0, 206), (1, 205)]
        );
    }

    #[test]
    fn json_objects_and_arrays_are_blocks() {
        let source = "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {\"c\": 1}\n}\n";
        assert_eq!(all(Grammar::Json, source), [(0, 6), (1, 4)]);
    }

    #[test]
    fn toml_tables_run_from_their_header_to_their_last_key() {
        let source = "top = 1\n\n[a]\nx = 1\ny = [\n  1,\n]\nz = { w = 1 }\n\n[[b]]\nk = 2\n";
        assert_eq!(all(Grammar::Toml, source), [(2, 7), (4, 6), (9, 10)]);
    }

    #[test]
    fn new_grammars_box_their_bodies() {
        let python = "class A:\n    def f(self):\n        if x:\n            a()\n        else:\n            b()\n";
        assert_eq!(all(Grammar::Python, python), [(0, 5), (1, 5), (2, 5)]);
        let lua = "function f()\n  for i = 1, 2 do\n    a()\n  end\nend\n";
        assert_eq!(all(Grammar::Lua, lua), [(0, 4), (1, 3)]);
        let go = "type P struct {\n\tX int\n}\n\nfunc f() {\n\tg(\n\t\t1,\n\t)\n}\n";
        assert_eq!(all(Grammar::Go, go), [(0, 2), (4, 8), (5, 7)]);
        let tsx = "interface P {\n  a: number;\n}\nconst v = (\n  <div>\n    {a}\n  </div>\n);\n";
        assert_eq!(all(Grammar::Tsx, tsx), [(0, 2), (4, 6)]);
        let php = "<?php\nclass A {\n    function f() {\n        g();\n    }\n}\n";
        assert_eq!(all(Grammar::Php, php), [(1, 5), (2, 4)]);
    }
}
