use std::ops::Range;

use querion_core::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, QueryCursor};

use crate::grammar::Grammar;
use crate::parse::Syntax;

/// Lines longer than this many bytes get no highlights: the query takes
/// about 0.4 µs per byte of one dense line, 1.7 ms at 4 KiB, about what
/// 200 lines of code take.
pub const HIGHLIGHT_LINE_LIMIT: usize = 4 * 1024;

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
/// overlapping, cut to `bytes`. Where captures of one tree overlap the
/// smaller node wins; for one range the later pattern of the query wins,
/// as in `tree-sitter-highlight`. An injected layer paints over its host
/// inside its ranges. Precedence goes by the whole nodes, so a byte's
/// highlight does not depend on `bytes`. Empty without a tree.
#[must_use]
pub fn highlights(syntax: &Syntax, text: &Rope, bytes: Range<usize>) -> Vec<Span> {
    let Some(tree) = syntax.tree() else {
        return Vec::new();
    };
    let bytes = bytes.start.min(text.len_bytes())..bytes.end.min(text.len_bytes());
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut painted: Vec<Option<Highlight>> = vec![None; bytes.len()];
    let mut captures: Vec<(Range<usize>, usize, u32)> = Vec::new();
    let mut cursor = QueryCursor::new();
    for layer in tree.over(&bytes) {
        let Ok(query) = layer.grammar.highlight_query() else {
            continue;
        };
        let clips: Vec<Range<usize>> = layer
            .clips(&bytes)
            .into_iter()
            .filter(|clip| !clip.is_empty())
            .collect();
        let (Some(first), Some(last)) = (clips.first(), clips.last()) else {
            continue;
        };
        captures.clear();
        cursor.set_byte_range(first.start..last.end);
        let source = |node: Node<'_>| {
            text.get_byte_slice(node.byte_range())
                .into_iter()
                .flat_map(|slice| slice.chunks())
                .map(str::as_bytes)
        };
        let mut matches = cursor.matches(query, layer.root, source);
        while let Some(found) = matches.next() {
            for capture in found.captures() {
                let node = capture.node.byte_range();
                if node.start < last.end && first.start < node.end {
                    captures.push((node, found.pattern_index, capture.index));
                }
            }
        }
        captures.sort_unstable_by(|a, b| {
            (a.0.start.cmp(&b.0.start))
                .then(b.0.end.cmp(&a.0.end))
                .then(a.1.cmp(&b.1))
        });
        for (node, _, index) in &captures {
            let highlight = Some(Highlight {
                grammar: layer.grammar,
                index: *index,
            });
            let from = clips.partition_point(|clip| clip.end <= node.start);
            for clip in clips[from..]
                .iter()
                .take_while(|clip| clip.start < node.end)
            {
                let start = node.start.max(clip.start) - bytes.start;
                let end = node.end.min(clip.end) - bytes.start;
                if start < end {
                    painted[start..end].fill(highlight);
                }
            }
        }
    }
    spans(&painted, bytes.start)
}

fn spans(painted: &[Option<Highlight>], offset: usize) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let mut start = 0;
    for run in painted.chunk_by(|a, b| a == b) {
        let at = start;
        start += run.len();
        if let Some(highlight) = run[0] {
            spans.push(Span {
                bytes: offset + at..offset + at + run.len(),
                highlight,
            });
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    const SQL_SAMPLE: &str = "select a, 'b' from t where c = 1; -- d\n";
    const TOML_SAMPLE: &str = "# c\n[a.b]\nk = \"v\"\nn = 1\nt = true\n";
    const JSON_SAMPLE: &str = "{\"a\": [1, null, \"x\\t\"]}";
    const STRING_OVER_LINES: &str = "select f('x\ny\nz')\nfrom t;\n";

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
    fn sql_sample() {
        assert_eq!(
            all(Grammar::Sql, SQL_SAMPLE),
            pairs(&[
                ("select", "keyword"),
                ("a", "property"),
                (",", "punctuation.delimiter"),
                ("'b'", "string"),
                ("from", "keyword"),
                ("t", "type"),
                ("where", "keyword"),
                ("c", "property"),
                ("=", "operator"),
                ("1", "number"),
                (";", "punctuation.delimiter"),
                ("-- d", "comment"),
            ])
        );
    }

    #[test]
    fn toml_sample() {
        assert_eq!(
            all(Grammar::Toml, TOML_SAMPLE),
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
            all(Grammar::Json, JSON_SAMPLE),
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
    fn last_pattern_wins_for_one_node() {
        let found = all(Grammar::Sql, "select 'a', 1;\n");
        let found: Vec<_> = found
            .into_iter()
            .filter(|(text, _)| text == "'a'" || text == "1")
            .collect();
        assert_eq!(found, pairs(&[("'a'", "string"), ("1", "number")]));
    }

    #[test]
    fn byte_range_clips_the_spans() {
        let source = "select a from t;\n";
        assert_eq!(
            named(Grammar::Sql, source, 1..9),
            pairs(&[("elect", "keyword"), ("a", "property")])
        );
        assert_eq!(named(Grammar::Sql, source, 5..5), []);
        assert_eq!(named(Grammar::Sql, source, 100..200), []);
    }

    #[test]
    fn predicates_read_nodes_split_across_chunks() {
        let number = "1234567890".repeat(12);
        let source = format!("select {number};\n");
        let text = Rope::from_str(&source);
        assert!(text.chunks().count() > 1);
        let found = all(Grammar::Sql, &source);
        assert!(found.contains(&(number, "number")), "{found:?}");
    }

    #[test]
    fn a_line_inside_two_nodes_starting_above_keeps_its_colors() {
        let line = "select f('x\n".len().."select f('x\ny\n".len();
        let expected = pairs(&[("y\n", "string")]);
        assert_eq!(
            named(Grammar::Sql, STRING_OVER_LINES, line.clone()),
            expected
        );
        assert_eq!(
            named(Grammar::Sql, STRING_OVER_LINES, 0..line.end),
            pairs(&[
                ("select", "keyword"),
                ("f", "function.call"),
                ("(", "punctuation.bracket"),
                ("'x\ny\n", "string"),
            ])
        );
        let whole = all(Grammar::Sql, STRING_OVER_LINES);
        assert!(
            whole.contains(&("'x\ny\nz'".to_owned(), "string")),
            "{whole:?}"
        );
    }

    #[test]
    fn every_line_alone_matches_the_whole_text() {
        let samples = [
            (Grammar::Sql, SQL_SAMPLE),
            (Grammar::Sql, STRING_OVER_LINES),
            (Grammar::Toml, TOML_SAMPLE),
            (Grammar::Json, JSON_SAMPLE),
            (
                Grammar::Json,
                "{\n  \"a\": [\n    1,\n    \"x\\t\"\n  ]\n}\n",
            ),
            (Grammar::Sql, crate::fixtures::SQL_POSTGRES),
        ];
        for (grammar, source) in samples {
            let text = Rope::from_str(source);
            let syntax = syntax(grammar, &text);
            let whole = highlights(&syntax, &text, 0..text.len_bytes());
            for line in 0..text.len_lines() {
                let bytes = text.line_to_byte(line)..text.line_to_byte(line + 1);
                let cut: Vec<Span> = whole
                    .iter()
                    .filter_map(|span| {
                        let start = span.bytes.start.max(bytes.start);
                        let end = span.bytes.end.min(bytes.end);
                        (start < end).then_some(Span {
                            bytes: start..end,
                            highlight: span.highlight,
                        })
                    })
                    .collect();
                assert_eq!(
                    highlights(&syntax, &text, bytes.clone()),
                    cut,
                    "{grammar:?} line {line} of {source:?}"
                );
            }
        }
    }

    #[test]
    fn the_line_limit_is_4_kib() {
        assert_eq!(HIGHLIGHT_LINE_LIMIT, 4096);
    }

    #[test]
    fn no_tree_no_highlights() {
        let text = Rope::from_str("select 1;");
        assert_eq!(highlights(&Syntax::new(Grammar::Sql), &text, 0..9), []);
    }

    /// The highlight name on the `nth` `needle` of the source, which one
    /// span must cover whole.
    fn on(grammar: Grammar, source: &str, needle: &str, nth: usize) -> &'static str {
        let at = crate::fixtures::find(source, needle, nth);
        let text = Rope::from_str(source);
        highlights(&syntax(grammar, &text), &text, 0..source.len())
            .into_iter()
            .find(|span| span.bytes.start <= at && at + needle.len() <= span.bytes.end)
            .map_or("", |span| span.highlight.name())
    }

    /// A grammar, its source and tokens: text, occurrence, capture name.
    type Tokens = (
        Grammar,
        &'static str,
        &'static [(&'static str, usize, &'static str)],
    );

    #[test]
    fn sql_captures_its_tokens_in_three_dialects() {
        use crate::fixtures::{SQL_MYSQL, SQL_POSTGRES, SQL_SQLITE};
        const GAPS: &str = include_str!("../tests/fixtures/sql/gaps.sql");
        let cases: [Tokens; 4] = [
            (
                Grammar::Sql,
                SQL_POSTGRES,
                &[
                    ("-- Shapes schema", 0, "comment"),
                    ("/* Scales an area */", 0, "comment"),
                    ("CREATE", 0, "keyword"),
                    ("PRIMARY", 0, "keyword"),
                    ("shapes", 0, "type"),
                    ("id", 0, "property"),
                    ("bigint", 0, "type.builtin"),
                    ("varchar", 0, "type.builtin"),
                    ("40", 0, "number"),
                    ("NULL", 0, "constant.builtin"),
                    ("'square'", 0, "string"),
                    ("1.5", 0, "number"),
                    ("scale", 0, "function"),
                    ("factor", 0, "variable.parameter"),
                    ("integer", 0, "type.builtin"),
                    ("$$", 0, "string.special"),
                    ("BEGIN", 0, "keyword"),
                    ("plpgsql", 0, ""),
                    ("touch", 0, "function.call"),
                    ("$tag$it's$tag$", 0, "string"),
                    ("'it''s'", 0, "string"),
                    ("true", 0, "constant.builtin"),
                    ("CASE", 0, "keyword"),
                    ("count", 0, "function.call"),
                    ("$1", 0, "variable.parameter"),
                    ("now", 0, "function.call"),
                    ("scale", 1, "function.call"),
                    ("=", 0, "operator"),
                ],
            ),
            (
                Grammar::Sql,
                SQL_MYSQL,
                &[
                    ("`orders`", 0, "type"),
                    ("`id`", 0, "property"),
                    ("unsigned", 0, "type.builtin"),
                    ("AUTO_INCREMENT", 0, "keyword"),
                    ("ENGINE", 0, "keyword"),
                    ("sum", 0, "function.call"),
                    ("?", 0, "variable.parameter"),
                    ("\"%rush%\"", 0, "string"),
                    ("OFFSET", 0, "keyword"),
                ],
            ),
            (
                Grammar::Sql,
                SQL_SQLITE,
                &[
                    ("INTEGER", 0, "type.builtin"),
                    ("TEXT", 0, "type.builtin"),
                    ("BOOLEAN", 0, "type.builtin"),
                    ("FALSE", 0, "constant.builtin"),
                    ("open_notes", 0, "type"),
                    ("BEGIN", 0, "keyword"),
                    ("'%todo%'", 0, "string"),
                ],
            ),
            (
                Grammar::Sql,
                GAPS,
                &[
                    ("CREATE", 0, "keyword"),
                    ("DELETE", 0, "keyword"),
                    ("`total`", 0, "property"),
                    ("'still'", 0, "string"),
                    ("notes", 0, "type"),
                    ("TRIGGER", 0, "keyword"),
                    ("TRUE", 0, "constant.builtin"),
                ],
            ),
        ];
        let wrong: Vec<String> = cases
            .iter()
            .flat_map(|&(grammar, source, expected)| {
                expected.iter().filter_map(move |&(needle, nth, name)| {
                    let found = on(grammar, source, needle, nth);
                    (found != name).then(|| format!("{grammar}: {needle} #{nth} is {found:?}"))
                })
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
