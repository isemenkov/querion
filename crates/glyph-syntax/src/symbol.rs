use std::ops::Range;

use glyph_core::Rope;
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

const METHOD: u32 = 6;
const FUNCTION: u32 = 12;

/// The chars a detail keeps at most.
pub const DETAIL_CHARS: usize = 120;

/// The children whose start ends a definition's detail.
const BODIES: [&str; 4] = [
    "block",
    "field_declaration_list",
    "enum_variant_list",
    "declaration_list",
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

/// The outline of `text` from its tree and `grammar`'s symbols query:
/// each definition inside the smallest one holding it, in text order.
/// Empty without a query; a tree with errors still gives the
/// definitions that parsed.
#[must_use]
pub fn symbols(grammar: Grammar, tree: &Tree, text: &Rope) -> Vec<SyntaxSymbol> {
    let Ok(query) = grammar.query(QueryKind::Symbols) else {
        return Vec::new();
    };
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let source = |node: Node<'_>| {
        text.get_byte_slice(node.byte_range())
            .into_iter()
            .flat_map(|slice| slice.chunks())
            .map(str::as_bytes)
    };
    let mut found: Vec<SyntaxSymbol> = Vec::new();
    let mut matches = cursor.matches(query, tree.tree.root_node(), source);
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
        if found
            .last()
            .is_some_and(|last| last.range == node.byte_range())
        {
            continue;
        }
        found.push(symbol(node, kind, name, text));
    }
    found.sort_by(|a, b| {
        a.range
            .start
            .cmp(&b.range.start)
            .then(b.range.end.cmp(&a.range.end))
    });
    nest(found)
}

fn symbol(node: Node<'_>, kind: u32, name: Node<'_>, text: &Rope) -> SyntaxSymbol {
    let kind = if kind == FUNCTION && has_self(node) {
        METHOD
    } else {
        kind
    };
    let shown = if node.kind() == "impl_item" {
        impl_name(node, text)
    } else {
        let raw = folded(&slice(text, name.byte_range()));
        match name.kind() {
            "string" => raw
                .strip_prefix('"')
                .and_then(|raw| raw.strip_suffix('"'))
                .map_or(raw.clone(), str::to_owned),
            _ => raw,
        }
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

fn has_self(node: Node<'_>) -> bool {
    let Some(parameters) = node.child_by_field_name("parameters") else {
        return false;
    };
    let mut cursor = parameters.walk();
    parameters
        .named_children(&mut cursor)
        .any(|child| child.kind() == "self_parameter")
}

/// `impl Trait for Type` or `impl Type`, without the impl's generics,
/// as rust-analyzer names it.
fn impl_name(node: Node<'_>, text: &Rope) -> String {
    let of = |field| {
        node.child_by_field_name(field)
            .map(|child| folded(&slice(text, child.byte_range())))
    };
    let ty = of("type").unwrap_or_default();
    match of("trait") {
        Some(name) => format!("impl {name} for {ty}"),
        None => format!("impl {ty}"),
    }
}

/// The definition's text after its name up to its body, or the value's
/// text of a pair whose value is a scalar; none for an impl, a macro's
/// rules or a TOML table.
fn detail(node: Node<'_>, name: Node<'_>, text: &Rope) -> Option<String> {
    let raw = match node.kind() {
        "impl_item" | "macro_definition" | "table" | "table_array_element" => return None,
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
    let line = line.trim_end_matches([';', ',']).trim_end();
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
            let name = text.byte_slice(symbol.selection.clone()).to_string();
            assert!(
                symbol.name.contains(name.trim_matches('"')) || symbol.name.starts_with("impl"),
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

    const RUST: &str = r#"mod outer {
    mod inner {
        pub struct Tuple(u8, u16);
        struct Unit;
    }
    union U { a: u32, b: f32 }
    enum E { A, B(u8), C { x: i32 } }
}
trait T {
    type Assoc;
    const C: u8;
    fn sig(&self) -> u8;
    fn assoc() -> Self;
}
impl<X: Clone> T for Vec<X> where X: Copy {
    type Assoc = u8;
    const C: u8 = 1;
    fn sig(&self) -> u8 { 0 }
    fn assoc() -> Self { Vec::new() }
}
impl<'a> outer::Unit {}
pub struct Point<T> {
    pub x: T,
    y: Mode,
}
static S: &str = "s";
const K: [u8; 2] = [1, 2];
type Alias<T> = Vec<T>;
macro_rules! mac { () => {}; }
fn old(a: u8,
       b: u8) -> u8 { a }
"#;

    #[test]
    fn rust_outlines_as_rust_analyzer_does() {
        assert_eq!(
            outline(Grammar::Rust, RUST),
            [
                "2 outer",
                "  2 inner",
                "    23 Tuple | (u8, u16)",
                "    23 Unit",
                "  23 U",
                "    8 a | : u32",
                "    8 b | : f32",
                "  10 E",
                "    22 A",
                "    22 B | (u8)",
                "    22 C",
                "      8 x | : i32",
                "11 T",
                "  26 Assoc",
                "  14 C | : u8",
                "  6 sig | (&self) -> u8",
                "  12 assoc | () -> Self",
                "19 impl T for Vec<X>",
                "  26 Assoc | = u8",
                "  14 C | : u8 = 1",
                "  6 sig | (&self) -> u8",
                "  12 assoc | () -> Self",
                "19 impl outer::Unit",
                "23 Point | <T>",
                "  8 x | : T",
                "  8 y | : Mode",
                "14 S | : &str = \"s\"",
                "14 K | : [u8; 2] = [1, 2]",
                "26 Alias | <T> = Vec<T>",
                "12 mac",
                "12 old | (a: u8",
            ]
        );
    }

    #[test]
    fn an_impl_is_selected_by_its_type() {
        let text = Rope::from_str("impl<X> Tr for Ty<X> {}\n");
        let found = parsed(Grammar::Rust, &text);
        assert_eq!(found.len(), 1);
        assert_eq!(text.byte_slice(found[0].selection.clone()), "Ty<X>");
        assert_eq!(found[0].range, 0..23);
    }

    #[test]
    fn json_pairs_nest_and_show_scalar_values() {
        let source = r#"{
  "name": "glyph",
  "nested": {"deep": {"n": 1.5}, "flag": true},
  "list": [{"inside": null}, 2],
  "": false,
  "esc\"aped": "a
b"
}"#;
        assert_eq!(
            outline(Grammar::Json, source),
            [
                "15 name | \"glyph\"",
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
name = "glyph"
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
                "  15 name | \"glyph\"",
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
            Grammar::Rust,
            "fn good() {}\nstruct {\nfn after(x: u8) {}\n",
        );
        assert!(rows.contains(&"12 good | ()".to_owned()), "{rows:?}");
        assert!(rows.iter().any(|row| row.contains("after")), "{rows:?}");
    }

    #[test]
    fn details_keep_their_first_line_folded_and_cut() {
        let long = format!("const X: [u8; 3] = [{}];\n", "1,   ".repeat(100));
        let rows = outline(Grammar::Rust, &long);
        let detail = rows[0].split(" | ").nth(1).unwrap_or_default();
        assert_eq!(detail.chars().count(), DETAIL_CHARS);
        assert!(detail.starts_with(": [u8; 3] = [1, 1, 1,"), "{detail}");
    }

    #[test]
    fn every_capture_is_a_known_kind_or_the_name() {
        for grammar in GRAMMARS {
            let query = grammar.query(QueryKind::Symbols);
            let names = query.map_or(&[][..], tree_sitter::Query::capture_names);
            assert!(names.contains(&"name"), "{grammar}");
            for name in names {
                assert!(
                    *name == "name" || symbol_kind(name).is_some(),
                    "{grammar}: {name}"
                );
            }
        }
        assert_eq!(symbol_kind("symbol.file"), Some(1));
        assert_eq!(symbol_kind("symbol.type_parameter"), Some(26));
        assert_eq!(symbol_kind("symbol.nope"), None);
        assert_eq!(symbol_kind("function"), None);
    }
}
