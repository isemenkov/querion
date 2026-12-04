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

const METHOD: u32 = 6;
const FUNCTION: u32 = 12;

/// The chars a detail keeps at most.
pub const DETAIL_CHARS: usize = 120;

/// The children whose start ends a definition's detail.
const BODIES: [&str; 16] = [
    "block",
    "field_declaration_list",
    "enum_variant_list",
    "declaration_list",
    "statement_block",
    "class_body",
    "compound_statement",
    "enum_declaration_list",
    "interface_body",
    "enum_body",
    "struct_type",
    "interface_type",
    "keyframe_block_list",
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
/// gives the definitions that parsed. A Markdown outline is its headings
/// alone: the code in its fences is examples.
#[must_use]
pub fn symbols(grammar: Grammar, tree: &Tree, text: &Rope) -> Vec<SyntaxSymbol> {
    let mut found: Vec<((u8, usize), SyntaxSymbol)> = Vec::new();
    let layers = if grammar == Grammar::Markdown {
        1
    } else {
        usize::MAX
    };
    for layer in tree.all().take(layers) {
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
    let kind = if kind == FUNCTION && (has_self(node) || in_python_class(node)) {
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

/// A Python `def` directly in a class body, decorated or not.
fn in_python_class(node: Node<'_>) -> bool {
    if node.kind() != "function_definition" {
        return false;
    }
    let mut parent = node.parent();
    if parent.is_some_and(|parent| parent.kind() == "decorated_definition") {
        parent = parent.and_then(|parent| parent.parent());
    }
    parent.is_some_and(|block| {
        block.kind() == "block"
            && block
                .parent()
                .is_some_and(|class| class.kind() == "class_definition")
    })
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
/// text of a pair whose value is a scalar, or a markup element's start
/// tag inside its brackets unless that is the name alone; none for an
/// impl, a macro's rules, a TOML table, a Markdown heading or an SQL
/// view, whose text after its name is the keyword `AS`.
fn detail(node: Node<'_>, name: Node<'_>, text: &Rope) -> Option<String> {
    let raw = match node.kind() {
        "impl_item"
        | "macro_definition"
        | "table"
        | "table_array_element"
        | "section"
        | "setext_heading"
        | "create_view"
        | "create_materialized_view" => {
            return None;
        }
        "element" | "template_element" | "script_element" | "style_element" => {
            let tag = node
                .named_child(0)
                .filter(|tag| tag.kind() == "start_tag")?;
            let inner = slice(text, tag.byte_range());
            let inner = inner.strip_prefix('<').unwrap_or(&inner);
            let inner = folded(inner.strip_suffix('>').unwrap_or(inner));
            if inner == slice(text, name.byte_range()) {
                return None;
            }
            inner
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
    fn every_capture_is_a_known_kind_the_name_or_a_predicate_one() {
        for grammar in GRAMMARS {
            let query = grammar.query(QueryKind::Symbols);
            let names = query.map_or(&[][..], tree_sitter::Query::capture_names);
            assert!(
                names.contains(&"name") || grammar == Grammar::MarkdownInline,
                "{grammar}"
            );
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
    #[allow(clippy::too_many_lines)]
    fn new_grammars_outline_their_fixtures() {
        use crate::fixtures::{GO, JAVASCRIPT, LUA, PHP, PYTHON, TSX, TYPESCRIPT};
        let cases: [(Grammar, &str, &[&str]); 7] = [
            (
                Grammar::Go,
                GO,
                &[
                    "14 Limit | = 10",
                    "13 count | int = 0",
                    "23 Point",
                    "  8 X | int",
                    "  8 Y | int",
                    "11 Shape",
                    "  6 Area | () float64",
                    "6 Move | (dx int, dy int)",
                    "12 New | (x int) *Point",
                ],
            ),
            (
                Grammar::Javascript,
                JAVASCRIPT,
                &[
                    "13 LIMIT | = 10",
                    "5 Point",
                    "  9 constructor | (x, y)",
                    "  6 move | (dx)",
                    "12 area | (shape)",
                    "  12 double | = (a) => a * 2",
                    "13 point | = { x: 1, y: 2 }",
                    "12 View | = () => <div className=\"view\">{point.x}</div>",
                ],
            ),
            (
                Grammar::Lua,
                LUA,
                &[
                    "19 M | = {}",
                    "12 M.area | (w, h)",
                    "6 M:scale | (factor)",
                    "19 point | = { x = 1, y = 2.5 }",
                    "12 double | = function(a)",
                ],
            ),
            (
                Grammar::Php,
                PHP,
                &[
                    "3 App\\Shapes",
                    "11 Shape",
                    "  6 area | (): float",
                    "5 Point | implements Shape",
                    "  14 LIMIT | = 10",
                    "  7 $x | = 0",
                    "  9 __construct | (int $x)",
                    "  6 area | (): float",
                    "12 make | (int $x): Point",
                ],
            ),
            (
                Grammar::Python,
                PYTHON,
                &[
                    "14 LIMIT | = 10",
                    "5 Point",
                    "  6 __init__ | (self, x: int, y: int) -> None",
                    "  6 move | (self, dx, dy=1)",
                    "12 area | (shape)",
                ],
            ),
            (
                Grammar::Tsx,
                TSX,
                &[
                    "11 Props",
                    "  7 title | : string",
                    "12 label | (props: Props): string",
                    "12 View | = (props: Props) => <div className=\"view\">{label(props)}</div>",
                ],
            ),
            (
                Grammar::Typescript,
                TYPESCRIPT,
                &[
                    "13 LIMIT | : number = 10",
                    "11 Shape",
                    "  6 area | (): number",
                    "26 Size | = { width: number; height: number }",
                    "  7 width | : number",
                    "  7 height | : number",
                    "10 Color",
                    "  22 Red",
                    "  22 Green",
                    "5 Point | implements Shape",
                    "  7 x | : number",
                    "  9 constructor | (x: number)",
                    "  6 area | (): number",
                    "12 make | (x: number, size?: Size): Point",
                    "  12 double | = (a: number): number => a * 2",
                ],
            ),
        ];
        for (grammar, source, expected) in cases {
            assert_eq!(outline(grammar, source), expected, "{grammar}");
        }
    }

    #[test]
    fn injected_layers_add_their_outline() {
        assert_eq!(
            outline(Grammar::Php, crate::fixtures::PHP_PAGE),
            [
                "12 title | (string $name): string",
                "2 script",
                "  12 greet | (who)",
            ]
        );
        assert_eq!(
            outline(Grammar::Html, crate::fixtures::HTML),
            [
                "2 style",
                "  5 .card",
                "2 script | script type=\"application/json\"",
                "  16 limit | 3",
                "8 main | div id=\"main\" class=\"list\" style=\"padding: 2px; color: red\"",
                "2 script",
                "  12 area | (w, h)",
                "  13 label | = \"size\"",
                "2 script | script type=\"text/x-template\"",
            ]
        );
        assert_eq!(
            outline(Grammar::Vue, crate::fixtures::VUE_OPTIONS),
            [
                "2 template",
                "2 script | script type=\"text/ecmascript-6\"",
                "  6 total | ()",
                "  6 drop | (index)",
                "2 style | style lang=\"scss\" scoped",
                "  5 .cart",
                "    5 &.empty",
            ]
        );
        assert_eq!(
            outline(Grammar::Vue, crate::fixtures::VUE_SETUP),
            [
                "2 script | script setup lang=\"ts\"",
                "  11 Props",
                "    7 label | : string",
                "  13 props | = defineProps<Props>()",
                "  13 count | = ref<number>(0)",
                "  13 doubled | = computed(() => count.value * 2)",
                "  12 bump | (step: number): void",
                "2 template",
                "2 style",
                "  5 button",
            ]
        );
        assert_eq!(
            outline(Grammar::Markdown, crate::fixtures::MARKDOWN),
            [
                "15 Querion *editor*",
                "  15 Install",
                "    15 Code",
                "      15 Setext heading",
            ]
        );
        assert_eq!(
            outline(Grammar::Css, crate::fixtures::CSS),
            ["5 :root", "5 .card > a:hover, #main", "5 .card", "2 spin",]
        );
        assert_eq!(
            outline(Grammar::Scss, crate::fixtures::SCSS),
            [
                "12 card | ($pad)",
                "12 double | ($n)",
                "5 .list",
                "  5 &:hover",
                "  5 .item-#{$gap}",
            ]
        );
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
