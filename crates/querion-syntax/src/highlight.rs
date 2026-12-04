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

    const RUST_SAMPLE: &str = "fn main() {\n    let s = \"a\\n\"; // c\n    foo.bar(1);\n}\n";
    const TOML_SAMPLE: &str = "# c\n[a.b]\nk = \"v\"\nn = 1\nt = true\n";
    const JSON_SAMPLE: &str = "{\"a\": [1, null, \"x\\t\"]}";
    const ATTRIBUTE_OVER_STRING: &str = "#[doc = \"x\ny\nz\"]\nstruct S;\n";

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
            all(Grammar::Rust, RUST_SAMPLE),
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
                ("bar", "function.method.call"),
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
            pairs(&[("Some", "function.call"), ("MAX", "constructor")])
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
    fn a_line_inside_two_nodes_starting_above_keeps_its_colors() {
        let line = "#[doc = \"x\n".len().."#[doc = \"x\ny\n".len();
        let expected = pairs(&[("y\n", "string")]);
        assert_eq!(
            named(Grammar::Rust, ATTRIBUTE_OVER_STRING, line.clone()),
            expected
        );
        assert_eq!(
            named(Grammar::Rust, ATTRIBUTE_OVER_STRING, 0..line.end),
            pairs(&[
                ("#", "attribute"),
                ("[", "punctuation.bracket"),
                ("doc = ", "attribute"),
                ("\"x\ny\n", "string"),
            ])
        );
        let whole = all(Grammar::Rust, ATTRIBUTE_OVER_STRING);
        assert!(
            whole.contains(&("\"x\ny\nz\"".to_owned(), "string")),
            "{whole:?}"
        );
    }

    #[test]
    fn every_line_alone_matches_the_whole_text() {
        let samples = [
            (Grammar::Rust, RUST_SAMPLE),
            (Grammar::Rust, ATTRIBUTE_OVER_STRING),
            (Grammar::Rust, "#[derive(Debug)]\nstruct S;\n"),
            (Grammar::Toml, TOML_SAMPLE),
            (Grammar::Json, JSON_SAMPLE),
            (
                Grammar::Json,
                "{\n  \"a\": [\n    1,\n    \"x\\t\"\n  ]\n}\n",
            ),
            (Grammar::Php, crate::fixtures::PHP_PAGE),
            (Grammar::Html, crate::fixtures::HTML),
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
        let text = Rope::from_str("fn a() {}");
        assert_eq!(highlights(&Syntax::new(Grammar::Rust), &text, 0..9), []);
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
    #[allow(clippy::too_many_lines)]
    fn new_grammars_capture_their_tokens() {
        use crate::fixtures::{GO, JAVASCRIPT, LUA, PHP, PYTHON, TSX, TYPESCRIPT};
        let cases: [Tokens; 7] = [
            (
                Grammar::Go,
                GO,
                &[
                    ("func", 0, "keyword"),
                    ("package", 0, "keyword"),
                    ("\"moved\"", 0, "string"),
                    ("// Package", 0, "comment"),
                    ("Move", 0, "function.method"),
                    ("New", 0, "function"),
                    ("Println", 0, "function.method.call"),
                    ("Point", 0, "type"),
                    ("float64", 0, "type.builtin"),
                    ("X", 1, "property"),
                    ("X", 2, "property"),
                    ("1.5", 0, "number"),
                    ("Limit", 0, "constant"),
                    ("dx", 0, "variable.parameter"),
                    ("shapes", 1, "module"),
                ],
            ),
            (
                Grammar::Python,
                PYTHON,
                &[
                    ("class", 0, "keyword"),
                    ("def", 0, "keyword"),
                    ("\"log\"", 0, "string"),
                    ("# Shapes", 0, "comment"),
                    ("__init__", 0, "function"),
                    ("area", 0, "function"),
                    ("sqrt", 0, "function.method.call"),
                    ("open", 0, "function.builtin"),
                    ("Point", 0, "type"),
                    ("int", 0, "type"),
                    ("x", 1, "property"),
                    ("1.5", 0, "number"),
                    ("LIMIT", 0, "constant"),
                    ("self", 0, "variable.builtin"),
                    ("dx", 0, "variable.parameter"),
                ],
            ),
            (
                Grammar::Lua,
                LUA,
                &[
                    ("local", 0, "keyword"),
                    ("then", 0, "keyword"),
                    ("end", 0, "keyword"),
                    ("\"area\"", 0, "string"),
                    ("-- Shapes", 0, "comment"),
                    ("area", 0, "function"),
                    ("scale", 0, "function.method"),
                    ("double", 0, "function"),
                    ("print", 0, "function.builtin"),
                    ("area", 2, "function.call"),
                    ("size", 0, "property"),
                    ("x", 1, "property"),
                    ("2.5", 0, "number"),
                    ("w", 0, "variable.parameter"),
                    ("self", 0, "variable.builtin"),
                ],
            ),
            (
                Grammar::Php,
                PHP,
                &[
                    ("<?php", 0, "tag"),
                    ("function", 0, "keyword"),
                    ("\"made\"", 0, "string"),
                    ("// Shapes", 0, "comment"),
                    ("area", 0, "function.method"),
                    ("make", 0, "function"),
                    ("Shape", 0, "type"),
                    ("Point", 0, "type"),
                    ("int", 0, "type.builtin"),
                    ("x", 0, "property"),
                    ("1.5", 0, "number"),
                    ("LIMIT", 0, "constant"),
                    ("x", 1, "variable.parameter"),
                    ("App", 0, "module"),
                ],
            ),
            (
                Grammar::Javascript,
                JAVASCRIPT,
                &[
                    ("class", 0, "keyword"),
                    ("const", 0, "keyword"),
                    ("\"./math\"", 0, "string"),
                    ("// Shapes", 0, "comment"),
                    ("area", 0, "function"),
                    ("move", 0, "function.method"),
                    ("sqrt", 1, "function.call"),
                    ("View", 0, "function"),
                    ("Point", 0, "type"),
                    ("size", 0, "property"),
                    ("2.5", 0, "number"),
                    ("LIMIT", 0, "constant"),
                    ("dx", 0, "variable.parameter"),
                    ("div", 0, "tag"),
                    ("className", 0, "attribute"),
                ],
            ),
            (
                Grammar::Typescript,
                TYPESCRIPT,
                &[
                    ("interface", 0, "keyword"),
                    ("class", 0, "keyword"),
                    ("\"./math\"", 0, "string"),
                    ("// Shapes", 0, "comment"),
                    ("make", 0, "function"),
                    ("area", 0, "function.method"),
                    ("area", 1, "function.method"),
                    ("double", 0, "function"),
                    ("Shape", 0, "type"),
                    ("Point", 0, "type"),
                    ("Size", 0, "type"),
                    ("Color", 0, "type"),
                    ("number", 0, "type.builtin"),
                    ("width", 0, "property"),
                    ("2.5", 0, "number"),
                    ("LIMIT", 0, "constant"),
                    ("Red", 0, "constant"),
                    ("size", 0, "variable.parameter"),
                ],
            ),
            (
                Grammar::Tsx,
                TSX,
                &[
                    ("interface", 0, "keyword"),
                    ("\"view\"", 0, "string"),
                    ("// A view", 0, "comment"),
                    ("label", 0, "function"),
                    ("View", 0, "function"),
                    ("trim", 0, "function.method.call"),
                    ("Props", 0, "type"),
                    ("string", 0, "type.builtin"),
                    ("title", 1, "property"),
                    ("props", 0, "variable.parameter"),
                    ("div", 0, "tag"),
                    ("className", 0, "attribute"),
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

    #[test]
    #[allow(clippy::too_many_lines)]
    fn calls_are_apart_from_definitions() {
        let cases: [Tokens; 10] = [
            (
                Grammar::Rust,
                "fn f() {}\nimpl S { fn m(&self) {} }\nfn g(s: S) { f(); a::f(); s.m(); f::<u8>(); s.m::<u8>(); }\n",
                &[
                    ("f", 0, "function"),
                    ("m", 0, "function"),
                    ("f", 1, "function.call"),
                    ("f", 2, "function.call"),
                    ("m", 1, "function.method.call"),
                    ("f", 3, "function.call"),
                    ("m", 2, "function.method.call"),
                ],
            ),
            (
                Grammar::Go,
                "package p\nfunc f() {}\nfunc (s S) m() {}\nfunc g(s S) { f(); s.m(); len(s) }\n",
                &[
                    ("f", 0, "function"),
                    ("m", 0, "function.method"),
                    ("f", 1, "function.call"),
                    ("m", 1, "function.method.call"),
                    ("len", 0, "function.builtin"),
                ],
            ),
            (
                Grammar::Python,
                "def f():\n    pass\nf()\ns.m()\nprint(s)\n",
                &[
                    ("f", 0, "function"),
                    ("f", 1, "function.call"),
                    ("m", 0, "function.method.call"),
                    ("print", 0, "function.builtin"),
                ],
            ),
            (
                Grammar::Lua,
                "function f() end\nfunction M:m() end\nf()\nM.f()\nM:m()\nprint(f)\n",
                &[
                    ("f", 0, "function"),
                    ("m", 0, "function.method"),
                    ("f", 1, "function.call"),
                    ("f", 2, "function.call"),
                    ("m", 1, "function.method.call"),
                    ("print", 0, "function.builtin"),
                ],
            ),
            (
                Grammar::Php,
                "<?php\nfunction f() {}\nclass S { function m() {} }\nf(); \\a\\f(); $s->m(); $s?->m(); S::m();\n",
                &[
                    ("f", 0, "function"),
                    ("m", 0, "function.method"),
                    ("f", 1, "function.call"),
                    ("f", 2, "function.call"),
                    ("m", 1, "function.method.call"),
                    ("m", 2, "function.method.call"),
                    ("m", 3, "function.method.call"),
                ],
            ),
            (
                Grammar::Javascript,
                "function f() {}\nclass S { m() {} }\nf(); s.m(); new Foo(); Bar(); require(\"x\");\n",
                &[
                    ("f", 0, "function"),
                    ("m", 0, "function.method"),
                    ("f", 1, "function.call"),
                    ("m", 1, "function.method.call"),
                    ("Foo", 0, "constructor"),
                    ("Bar", 0, "constructor"),
                    ("require", 0, "function.builtin"),
                ],
            ),
            (
                Grammar::Typescript,
                "function f(): void {}\nclass S { m(): void {} }\nf(); s.m();\n",
                &[
                    ("f", 0, "function"),
                    ("m", 0, "function.method"),
                    ("f", 1, "function.call"),
                    ("m", 1, "function.method.call"),
                ],
            ),
            (
                Grammar::Tsx,
                "function f(): void {}\nconst v = <p>{f()}{s.m()}</p>;\n",
                &[
                    ("f", 0, "function"),
                    ("f", 1, "function.call"),
                    ("m", 0, "function.method.call"),
                ],
            ),
            (
                Grammar::Css,
                "a { color: rgb(0, 0, 0); }\n",
                &[("rgb", 0, "function.call")],
            ),
            (
                Grammar::Scss,
                "@mixin m() {}\n@function f($n) { @return $n; }\na { @include m; width: f(1px); }\n",
                &[
                    ("m", 0, "function"),
                    ("f", 0, "function"),
                    ("m", 1, "function.call"),
                    ("f", 1, "function.call"),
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

    #[test]
    fn injected_code_takes_the_colors_of_its_language() {
        use crate::fixtures::{HTML, PHP_PAGE};
        let cases: [Tokens; 2] = [
            (
                Grammar::Php,
                PHP_PAGE,
                &[
                    ("function", 0, "keyword"),
                    ("title", 0, "function"),
                    ("<?php", 0, "tag"),
                    ("h1", 0, "tag"),
                    ("class", 0, "attribute"),
                    ("function", 1, "keyword"),
                    ("greet", 0, "function"),
                    ("\"hello \"", 0, "string"),
                    ("who", 0, "variable.parameter"),
                ],
            ),
            (
                Grammar::Html,
                HTML,
                &[
                    ("DOCTYPE", 0, "constant"),
                    ("&amp;", 0, "escape"),
                    ("<!-- The list -->", 0, "comment"),
                    ("div", 0, "tag"),
                    ("card", 0, "property"),
                    ("color", 0, "property"),
                    ("\"limit\"", 0, "string.special.key"),
                    ("padding", 0, "property"),
                    ("function", 0, "keyword"),
                    ("area", 0, "function"),
                    ("\"size\"", 0, "string"),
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
        let text = Rope::from_str(HTML);
        let at = crate::fixtures::find(HTML, "{{ plain }}", 0);
        let plain = highlights(&syntax(Grammar::Html, &text), &text, at..at + 11);
        assert_eq!(plain, []);
    }

    #[test]
    fn vue_blocks_take_the_colors_of_their_languages() {
        use crate::fixtures::{VUE_OPTIONS, VUE_SETUP};
        let cases: [Tokens; 2] = [
            (
                Grammar::Vue,
                VUE_OPTIONS,
                &[
                    ("template", 0, "tag"),
                    ("cart-line", 0, "tag"),
                    ("class", 0, "attribute"),
                    ("\"cart\"", 0, "string"),
                    ("<!-- Lines -->", 0, "comment"),
                    ("v-for", 0, "attribute"),
                    ("item", 0, "variable"),
                    ("in", 0, "keyword"),
                    ("@", 0, "punctuation.special"),
                    ("remove", 0, "attribute"),
                    ("drop", 0, "function.call"),
                    ("{{", 0, "punctuation.special"),
                    ("toFixed", 0, "function.method.call"),
                    ("prevent", 0, "attribute"),
                    ("#", 0, "punctuation.special"),
                    ("import", 0, "keyword"),
                    ("'Cart'", 0, "string"),
                    ("total", 2, "function.method"),
                    ("padding", 0, "property"),
                ],
            ),
            (
                Grammar::Vue,
                VUE_SETUP,
                &[
                    ("interface", 0, "keyword"),
                    ("string", 0, "type.builtin"),
                    ("defineProps", 0, "function.call"),
                    ("bump", 0, "function"),
                    ("number", 1, "type.builtin"),
                    ("label", 1, "property"),
                    ("doubled", 1, "variable"),
                    ("color", 0, "property"),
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

    #[test]
    fn markdown_takes_markup_colors_and_fences_their_languages() {
        use crate::fixtures::{MARKDOWN, find};
        use crate::inject::LanguageNames;
        let names = LanguageNames::new([
            ("ts".to_owned(), Grammar::Typescript),
            ("py".to_owned(), Grammar::Python),
        ]);
        let text = Rope::from_str(MARKDOWN);
        let mut syntax = Syntax::new(Grammar::Markdown);
        let Some(tree) = crate::parse::parse_with(Grammar::Markdown, &text, None, &names) else {
            panic!("no tree");
        };
        assert!(!tree.has_error());
        syntax.set_tree(tree);
        let spans = highlights(&syntax, &text, 0..MARKDOWN.len());
        let on = |needle: &str, nth: usize| {
            let at = find(MARKDOWN, needle, nth);
            spans
                .iter()
                .find(|span| span.bytes.start <= at && at + needle.len() <= span.bytes.end)
                .map_or("", |span| span.highlight.name())
        };
        let expected: &[(&str, usize, &str)] = &[
            ("# Querion ", 0, "markup.heading.1"),
            ("editor", 0, "markup.italic"),
            ("## Install", 0, "markup.heading.2"),
            ("Code", 0, "markup.heading.3"),
            ("Setext heading", 0, "markup.heading.2"),
            ("--------------", 0, "markup.heading.2"),
            ("fast", 0, "markup.strong"),
            ("code spans", 0, "markup.raw"),
            ("old", 0, "markup.strikethrough"),
            ("link", 0, "markup.link.text"),
            ("https://example.com", 0, "markup.link.url"),
            ("\"Home\"", 0, "string"),
            ("the guide", 0, "markup.link.text"),
            ("guide", 1, "markup.link.label"),
            ("https://example.org", 0, "markup.link.url"),
            ("\\*", 0, "escape"),
            ("&amp;", 0, "escape"),
            ("1.", 0, "markup.list"),
            ("-", 0, "markup.list"),
            ("[ ]", 0, "markup.list.unchecked"),
            ("[x]", 0, "markup.list.checked"),
            ("text", 1, "markup.italic"),
            ("spans two lines", 0, "markup.quote"),
            ("```", 0, "punctuation.delimiter"),
            ("rust", 0, "label"),
            ("fn", 0, "keyword"),
            ("main", 0, "function"),
            ("\"hi\"", 0, "string"),
            ("const", 0, "keyword"),
            ("number", 0, "type.builtin"),
            ("def", 0, "keyword"),
            ("greet", 0, "function"),
            ("let", 0, "keyword"),
            ("true", 0, "constant.builtin"),
            ("1", 1, "number"),
            ("plain fence", 0, "markup.raw.block"),
            ("indented code", 0, "markup.raw.block"),
            ("Key", 0, "markup.heading"),
            ("one", 0, "markup.italic"),
            ("kbd", 0, "tag"),
            ("<!-- A comment -->", 0, "comment"),
            ("div", 0, "tag"),
            ("logo", 0, "markup.link.text"),
            ("logo.png", 0, "markup.link.url"),
            ("***", 0, "punctuation.special"),
            ("https://example.com/guide", 0, "markup.link.url"),
            ("title", 0, "property"),
        ];
        let wrong: Vec<String> = expected
            .iter()
            .filter_map(|&(needle, nth, name)| {
                let found = on(needle, nth);
                (found != name).then(|| format!("{needle} #{nth} is {found:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert_eq!(on("plain", 0), "markup.raw.block");
    }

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

    #[test]
    fn style_sheets_capture_their_tokens() {
        use crate::fixtures::{CSS, SCSS};
        let cases: [Tokens; 2] = [
            (
                Grammar::Css,
                CSS,
                &[
                    ("/* Cards */", 0, "comment"),
                    ("@import", 0, "keyword"),
                    ("--gap", 0, "variable"),
                    ("card", 0, "property"),
                    ("a", 0, "tag"),
                    ("hover", 0, "attribute"),
                    ("main", 0, "property"),
                    ("ff0000", 0, "string.special"),
                    ("!important", 0, "keyword"),
                    ("calc", 0, "function.call"),
                    ("spin", 0, "constant"),
                    ("from", 0, "keyword"),
                ],
            ),
            (
                Grammar::Scss,
                SCSS,
                &[
                    ("// Theme", 0, "comment"),
                    ("@use", 0, "keyword"),
                    ("@mixin", 0, "keyword"),
                    ("card", 0, "function"),
                    ("$pad", 0, "variable.parameter"),
                    ("double", 0, "function"),
                    ("double", 1, "function.call"),
                    ("@return", 0, "keyword"),
                    ("@include", 0, "keyword"),
                    ("card", 1, "function.call"),
                    ("list", 0, "property"),
                    ("&", 0, "tag"),
                    ("#{", 0, "punctuation.bracket"),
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
