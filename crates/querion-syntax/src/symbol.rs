use std::ops::Range;

use querion_core::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, QueryCursor};

use crate::grammar::{Grammar, QueryKind};
use crate::parse::Tree;

/// The LSP `SymbolKind` names in snake case, kind `n` at `n - 1`; a
/// `symbols.scm` captures a definition as `@symbol.<name>`.
pub const SYMBOL_KINDS: [&str; 26] = [
    "file",
    "module",
    "namespace",
    "package",
    "class",
    "method",
    "property",
    "field",
    "constructor",
    "enum",
    "interface",
    "function",
    "variable",
    "constant",
    "string",
    "number",
    "boolean",
    "array",
    "object",
    "key",
    "null",
    "enum_member",
    "struct",
    "event",
    "operator",
    "type_parameter",
];

/// The chars a detail keeps at most.
pub const DETAIL_CHARS: usize = 120;

/// The children whose start ends a definition's detail.
const BODIES: [&str; 4] = [
    "block",
    "column_definitions",
    "function_body",
    "procedure_body",
];

/// Values whose text is a pair's detail.
const SCALARS: [&str; 13] = [
    "string",
    "number",
    "true",
    "false",
    "null",
    "integer",
    "float",
    "boolean",
    "offset_date_time",
    "local_date_time",
    "local_date",
    "local_time",
    "quoted_key",
];

/// A definition the grammar's symbols query found, in bytes of the
/// text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxSymbol {
    pub name: String,
    /// An LSP `SymbolKind`.
    pub kind: u32,
    pub detail: Option<String>,
    /// The definition.
    pub range: Range<usize>,
    /// Its name.
    pub selection: Range<usize>,
    pub children: Vec<SyntaxSymbol>,
}

/// The kind number of `@symbol.<name>`.
#[must_use]
pub fn symbol_kind(capture: &str) -> Option<u32> {
    let name = capture.strip_prefix("symbol.")?;
    let at = SYMBOL_KINDS.iter().position(|kind| *kind == name)?;
    u32::try_from(at + 1).ok()
}

/// The outline of `text` from its tree and `grammar`'s symbols query,
/// with each injected layer's from its own grammar's: each definition
/// inside the smallest one holding it, in text order. Two patterns
/// giving one definition: the later one in the query wins, a deeper
/// layer over its host. Empty without a query; a tree with errors still
/// gives the definitions that parsed.
#[must_use]
pub fn symbols(grammar: Grammar, tree: &Tree, text: &Rope) -> Vec<SyntaxSymbol> {
    let mut found: Vec<((u8, usize), SyntaxSymbol)> = Vec::new();
    for layer in tree.all() {
        let grammar = if layer.layer.is_none() {
            grammar
        } else {
            layer.grammar
        };
        definitions(grammar, layer.root, text, layer.depth(), &mut found);
    }
    found.sort_by(|(a_order, a), (b_order, b)| {
        a.range
            .start
            .cmp(&b.range.start)
            .then(b.range.end.cmp(&a.range.end))
            .then(b_order.cmp(a_order))
    });
    found.dedup_by(|later, kept| later.1.range == kept.1.range);
    let found = found.into_iter().map(|(_, symbol)| symbol).collect();
    nest(found)
}

fn definitions(
    grammar: Grammar,
    root: Node<'_>,
    text: &Rope,
    depth: u8,
    found: &mut Vec<((u8, usize), SyntaxSymbol)>,
) {
    let Ok(query) = grammar.query(QueryKind::Symbols) else {
        return;
    };
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let source = |node: Node<'_>| {
        text.get_byte_slice(node.byte_range())
            .into_iter()
            .flat_map(|slice| slice.chunks())
            .map(str::as_bytes)
    };
    let mut matches = cursor.matches(query, root, source);
    while let Some(found_match) = matches.next() {
        let mut definition = None;
        let mut name = None;
        for capture in found_match.captures() {
            let capture_name = names[capture.index as usize];
            if capture_name == "name" {
                name = Some(capture.node);
            } else if let Some(kind) = symbol_kind(capture_name) {
                definition = Some((capture.node, kind));
            }
        }
        let (Some((node, kind)), Some(name)) = (definition, name) else {
            continue;
        };
        found.push((
            (depth, found_match.pattern_index),
            symbol(node, kind, name, text),
        ));
    }
}

fn symbol(node: Node<'_>, kind: u32, name: Node<'_>, text: &Rope) -> SyntaxSymbol {
    let raw = folded(&slice(text, name.byte_range()));
    let shown = match name.kind() {
        "string" => raw
            .strip_prefix('"')
            .and_then(|raw| raw.strip_suffix('"'))
            .map_or(raw.clone(), str::to_owned),
        _ => raw,
    };
    SyntaxSymbol {
        name: shown,
        kind,
        detail: detail(node, name, text),
        range: node.byte_range(),
        selection: name.byte_range(),
        children: Vec::new(),
    }
}

/// The definition's text after its name up to its body, or the value's
/// text of a pair whose value is a scalar; none for a TOML table or an
/// SQL view, whose text after its name is the keyword `AS`.
fn detail(node: Node<'_>, name: Node<'_>, text: &Rope) -> Option<String> {
    let raw = match node.kind() {
        "table" | "table_array_element" | "create_view" | "create_materialized_view" => {
            return None;
        }
        "pair" => {
            let last = node.named_child_count().checked_sub(1)?;
            let value = node.named_child(u32::try_from(last).ok()?)?;
            if value.id() == name.id() || !SCALARS.contains(&value.kind()) {
                return None;
            }
            slice(text, value.byte_range())
        }
        _ => {
            let mut cursor = node.walk();
            let end = node
                .named_children(&mut cursor)
                .find(|child| {
                    child.start_byte() >= name.end_byte() && BODIES.contains(&child.kind())
                })
                .map_or(node.end_byte(), |body| body.start_byte());
            slice(text, name.end_byte()..end.max(name.end_byte()))
        }
    };
    let line = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let line = folded(line);
    let line = line.trim_end_matches([';', ',', ':']).trim_end();
    if line.is_empty() {
        return None;
    }
    Some(line.chars().take(DETAIL_CHARS).collect())
}

fn slice(text: &Rope, bytes: Range<usize>) -> String {
    text.get_byte_slice(bytes)
        .map_or_default(|slice| slice.to_string())
}

/// Runs of whitespace as one space, trimmed.
#[must_use]
pub fn folded(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Sorted by start, longer first: each symbol into the last one open
/// that holds it.
fn nest(sorted: Vec<SyntaxSymbol>) -> Vec<SyntaxSymbol> {
    let mut roots: Vec<SyntaxSymbol> = Vec::new();
    let mut open: Vec<SyntaxSymbol> = Vec::new();
    let close = |open: &mut Vec<SyntaxSymbol>, roots: &mut Vec<SyntaxSymbol>| {
        if let Some(done) = open.pop() {
            match open.last_mut() {
                Some(parent) => parent.children.push(done),
                None => roots.push(done),
            }
        }
    };
    for symbol in sorted {
        while open.last().is_some_and(|top| {
            !(top.range.start <= symbol.range.start && symbol.range.end <= top.range.end)
        }) {
            close(&mut open, &mut roots);
        }
        open.push(symbol);
    }
    while !open.is_empty() {
        close(&mut open, &mut roots);
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::GRAMMARS;
    use crate::parse::parse;

    fn parsed(grammar: Grammar, text: &Rope) -> Vec<SyntaxSymbol> {
        parse(grammar, text, None).map_or_default(|tree| symbols(grammar, &tree, text))
    }

    fn outline(grammar: Grammar, source: &str) -> Vec<String> {
        let text = Rope::from_str(source);
        let mut out = Vec::new();
        walk(&parsed(grammar, &text), 0, &text, &mut out);
        out
    }

    fn walk(symbols: &[SyntaxSymbol], depth: usize, text: &Rope, out: &mut Vec<String>) {
        for symbol in symbols {
            let name = folded(&text.byte_slice(symbol.selection.clone()).to_string());
            assert!(
                symbol.name.contains(name.trim_matches('"')),
                "{} {name}",
                symbol.name
            );
            let mut row = format!("{}{} {}", "  ".repeat(depth), symbol.kind, symbol.name);
            if let Some(detail) = &symbol.detail {
                row.push_str(" | ");
                row.push_str(detail);
            }
            out.push(row);
            walk(&symbol.children, depth + 1, text, out);
        }
    }

    #[test]
    fn json_pairs_nest_and_show_scalar_values() {
        let source = r#"{
  "name": "querion",
  "nested": {"deep": {"n": 1.5}, "flag": true},
  "list": [{"inside": null}, 2],
  "": false,
  "esc\"aped": "a
b"
}"#;
        assert_eq!(
            outline(Grammar::Json, source),
            [
                "15 name | \"querion\"",
                "19 nested",
                "  19 deep",
                "    16 n | 1.5",
                "  17 flag | true",
                "18 list",
                "  21 inside | null",
                "17  | false",
                "15 esc\\\"aped | \"a",
            ]
        );
    }

    #[test]
    fn toml_tables_are_siblings_holding_their_pairs() {
        let source = r#"top = 1
[package]
name = "querion"
edition.workspace = true
[dependencies.serde]
features = ["derive"]
opts = { a = 1 }
[[bin]]
when = 1979-05-27
"quoted key" = 'x'
"#;
        assert_eq!(
            outline(Grammar::Toml, source),
            [
                "16 top | 1",
                "19 package",
                "  15 name | \"querion\"",
                "  17 edition.workspace | true",
                "19 dependencies.serde",
                "  18 features",
                "  19 opts",
                "    16 a | 1",
                "18 bin",
                "  15 when | 1979-05-27",
                "  15 \"quoted key\" | 'x'",
            ]
        );
    }

    #[test]
    fn a_file_with_errors_still_gives_what_parsed() {
        let rows = outline(
            Grammar::Sql,
            "create table good (a int);\ncreate table (\ncreate table after (x int);\n",
        );
        assert!(rows.contains(&"23 good".to_owned()), "{rows:?}");
        assert!(rows.iter().any(|row| row.contains("after")), "{rows:?}");
    }

    #[test]
    fn details_keep_their_first_line_folded_and_cut() {
        let long = format!(
            "create table t (\n    x int default ({}1)\n);\n",
            "1 +   ".repeat(100)
        );
        let rows = outline(Grammar::Sql, &long);
        let detail = rows[1].split(" | ").nth(1).unwrap_or_default();
        assert_eq!(detail.chars().count(), DETAIL_CHARS);
        assert!(detail.starts_with("int default (1 + 1 + 1 +"), "{detail}");
    }

    #[test]
    fn every_capture_is_a_known_kind_the_name_or_a_predicate_one() {
        for grammar in GRAMMARS {
            let query = grammar.query(QueryKind::Symbols);
            let names = query.map_or(&[][..], tree_sitter::Query::capture_names);
            assert!(names.contains(&"name"), "{grammar}");
            for name in names {
                assert!(
                    *name == "name" || symbol_kind(name).is_some() || name.starts_with('_'),
                    "{grammar}: {name}"
                );
            }
        }
        assert_eq!(symbol_kind("symbol.file"), Some(1));
        assert_eq!(symbol_kind("symbol.type_parameter"), Some(26));
        assert_eq!(symbol_kind("symbol.nope"), None);
        assert_eq!(symbol_kind("function"), None);
    }

    #[test]
    fn sql_outlines_tables_views_routines_triggers_and_indexes() {
        assert_eq!(
            outline(Grammar::Sql, crate::fixtures::SQL_POSTGRES),
            [
                "23 shapes",
                "  8 id | bigint PRIMARY KEY",
                "  8 name | varchar(40) NOT NULL DEFAULT 'square'",
                "  8 area | numeric(10, 2)",
                "  8 created | timestamp",
                "11 big_shapes",
                "20 shapes_name | ON shapes (name)",
                "12 scale | (area numeric, factor integer) RETURNS numeric",
                "24 shapes_touch | BEFORE UPDATE ON shapes",
            ]
        );
        assert_eq!(
            outline(Grammar::Sql, crate::fixtures::SQL_MYSQL),
            [
                "23 `orders`",
                "  8 `id` | int unsigned NOT NULL AUTO_INCREMENT",
                "  8 `total` | decimal(10, 2) DEFAULT 0",
                "  8 `note` | text",
                "20 `orders_total` | ON `orders` (`total`)",
            ]
        );
        assert_eq!(
            outline(Grammar::Sql, crate::fixtures::SQL_SQLITE),
            [
                "23 notes",
                "  8 id | INTEGER PRIMARY KEY",
                "  8 body | TEXT NOT NULL",
                "  8 done | BOOLEAN DEFAULT FALSE",
                "11 open_notes",
            ]
        );
    }
}
