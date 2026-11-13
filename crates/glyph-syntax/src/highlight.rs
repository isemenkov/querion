use std::ops::Range;

use glyph_core::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, QueryCursor};

use crate::grammar::Grammar;
use crate::parse::Syntax;

/// Lines longer than this many bytes get no highlights: the query takes
/// about 0.4 µs per byte of one dense line, 1.7 ms at 4 KiB, about what
/// 200 lines of code take.
pub const HIGHLIGHT_LINE_LIMIT: usize = 4 * 1024;

const UNPAINTED: u32 = u32::MAX;

/// A capture name of a grammar's highlight query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Highlight {
    grammar: Grammar,
    index: u32,
}

impl Highlight {
    /// Dotted, most general part first, such as `function.method`.
    #[must_use]
    pub fn name(self) -> &'static str {
        self.grammar
            .highlight_names()
            .get(self.index as usize)
            .copied()
            .unwrap_or_default()
    }
}

/// Bytes of the text drawn as one highlight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub bytes: Range<usize>,
    pub highlight: Highlight,
}

/// The highlights of `bytes` from the syntax's tree, sorted and not
/// overlapping, cut to `bytes`. Where captures overlap the smaller node
/// wins; for one range the later pattern of the query wins, as in
/// `tree-sitter-highlight`. Empty without a tree.
#[must_use]
pub fn highlights(syntax: &Syntax, text: &Rope, bytes: Range<usize>) -> Vec<Span> {
    let grammar = syntax.grammar();
    let (Some(tree), Ok(query)) = (syntax.tree(), grammar.highlight_query()) else {
        return Vec::new();
    };
    let bytes = bytes.start.min(text.len_bytes())..bytes.end.min(text.len_bytes());
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(bytes.clone());
    let source = |node: Node<'_>| {
        text.get_byte_slice(node.byte_range())
            .into_iter()
            .flat_map(|slice| slice.chunks())
            .map(str::as_bytes)
    };
    let mut captures: Vec<(usize, usize, usize, u32)> = Vec::new();
    let mut matches = cursor.matches(query, tree.tree.root_node(), source);
    while let Some(found) = matches.next() {
        for capture in found.captures() {
            let start = capture.node.start_byte().max(bytes.start);
            let end = capture.node.end_byte().min(bytes.end);
            if start < end {
                captures.push((start, end, found.pattern_index, capture.index));
            }
        }
    }
    captures.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    let mut painted = vec![UNPAINTED; bytes.len()];
    for &(start, end, _, index) in &captures {
        painted[start - bytes.start..end - bytes.start].fill(index);
    }
    spans(grammar, &painted, bytes.start)
}

fn spans(grammar: Grammar, painted: &[u32], offset: usize) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let mut start = 0;
    for (at, run) in painted.chunk_by(|a, b| a == b).map(|run| {
        let at = start;
        start += run.len();
        (at, run)
    }) {
        if run[0] != UNPAINTED {
            spans.push(Span {
                bytes: offset + at..offset + at + run.len(),
                highlight: Highlight {
                    grammar,
                    index: run[0],
                },
            });
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn syntax(grammar: Grammar, text: &Rope) -> Syntax {
        let mut syntax = Syntax::new(grammar);
        if let Some(tree) = parse(grammar, text, None) {
            syntax.set_tree(tree);
        }
        syntax
    }

    fn named(grammar: Grammar, source: &str, bytes: Range<usize>) -> Vec<(String, &'static str)> {
        let text = Rope::from_str(source);
        highlights(&syntax(grammar, &text), &text, bytes)
            .into_iter()
            .map(|span| (source[span.bytes].to_owned(), span.highlight.name()))
            .collect()
    }

    fn all(grammar: Grammar, source: &str) -> Vec<(String, &'static str)> {
        named(grammar, source, 0..source.len())
    }

    fn pairs(list: &[(&str, &'static str)]) -> Vec<(String, &'static str)> {
        list.iter()
            .map(|&(text, name)| (text.to_owned(), name))
            .collect()
    }

    #[test]
    fn rust_sample() {
        assert_eq!(
            all(
                Grammar::Rust,
                "fn main() {\n    let s = \"a\\n\"; // c\n    foo.bar(1);\n}\n"
            ),
            pairs(&[
                ("fn", "keyword"),
                ("main", "function"),
                ("()", "punctuation.bracket"),
                ("{", "punctuation.bracket"),
                ("let", "keyword"),
                ("\"a", "string"),
                ("\\n", "escape"),
                ("\"", "string"),
                (";", "punctuation.delimiter"),
                ("// c", "comment"),
                (".", "punctuation.delimiter"),
                ("bar", "function.method"),
                ("(", "punctuation.bracket"),
                ("1", "constant.builtin"),
                (")", "punctuation.bracket"),
                (";", "punctuation.delimiter"),
                ("}", "punctuation.bracket"),
            ])
        );
    }

    #[test]
    fn toml_sample() {
        assert_eq!(
            all(Grammar::Toml, "# c\n[a.b]\nk = \"v\"\nn = 1\nt = true\n"),
            pairs(&[
                ("# c", "comment"),
                ("[", "punctuation.bracket"),
                ("a", "type"),
                (".", "punctuation.delimiter"),
                ("b", "type"),
                ("]", "punctuation.bracket"),
                ("k", "property"),
                ("=", "operator"),
                ("\"v\"", "string"),
                ("n", "property"),
                ("=", "operator"),
                ("1", "number"),
                ("t", "property"),
                ("=", "operator"),
                ("true", "constant.builtin"),
            ])
        );
    }

    #[test]
    fn json_sample() {
        assert_eq!(
            all(Grammar::Json, "{\"a\": [1, null, \"x\\t\"]}"),
            pairs(&[
                ("\"a\"", "string.special.key"),
                ("1", "number"),
                ("null", "constant.builtin"),
                ("\"x", "string"),
                ("\\t", "escape"),
                ("\"", "string"),
            ])
        );
    }

    #[test]
    fn inner_node_beats_its_parent() {
        let source = "#[derive(Debug)]\nstruct S;\n";
        let found = all(Grammar::Rust, source);
        assert_eq!(
            found,
            pairs(&[
                ("#", "attribute"),
                ("[", "punctuation.bracket"),
                ("derive", "attribute"),
                ("(", "punctuation.bracket"),
                ("Debug", "constructor"),
                (")]", "punctuation.bracket"),
                ("struct", "keyword"),
                ("S", "type"),
                (";", "punctuation.delimiter"),
            ])
        );
    }

    #[test]
    fn last_pattern_wins_for_one_node() {
        let found = all(Grammar::Rust, "fn f() { Some(x); MAX; }\n");
        let found: Vec<_> = found
            .into_iter()
            .filter(|(text, _)| text == "Some" || text == "MAX")
            .collect();
        assert_eq!(
            found,
            pairs(&[("Some", "function"), ("MAX", "constructor")])
        );
    }

    #[test]
    fn byte_range_clips_the_spans() {
        let source = "fn main() {}\n";
        assert_eq!(
            named(Grammar::Rust, source, 1..5),
            pairs(&[("n", "keyword"), ("ma", "function")])
        );
        assert_eq!(named(Grammar::Rust, source, 5..5), []);
        assert_eq!(named(Grammar::Rust, source, 100..200), []);
    }

    #[test]
    fn predicates_read_nodes_split_across_chunks() {
        let name = "Abcdefghijklmnopqrstuvwxyz".repeat(4);
        let source = format!("fn f() {{ {name}; }}\n");
        let text = Rope::from_str(&source);
        assert!(text.chunks().count() > 1);
        let found = all(Grammar::Rust, &source);
        assert!(found.contains(&(name, "constructor")), "{found:?}");
    }

    #[test]
    fn the_line_limit_is_4_kib() {
        assert_eq!(HIGHLIGHT_LINE_LIMIT, 4096);
    }

    #[test]
    fn no_tree_no_highlights() {
        let text = Rope::from_str("fn a() {}");
        assert_eq!(highlights(&Syntax::new(Grammar::Rust), &text, 0..9), []);
    }
}
