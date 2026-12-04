use std::ops::Range;

use querion_core::Rope;
use tree_sitter::Node;

use crate::grammar::Grammar;
use crate::parse::Tree;

/// What an import or re-export takes from its module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Imported {
    Default,
    Named(String),
    /// `* as name`.
    Namespace,
}

/// One binding an `import` statement makes, in bytes of the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    pub binding: String,
    pub imported: Imported,
    /// The module specifier, without its quotes.
    pub path: String,
    pub binding_bytes: Range<usize>,
    /// The specifier with its quotes.
    pub path_bytes: Range<usize>,
}

/// One entry of a `components: { … }` option: the name templates use
/// and the identifier it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    pub key: String,
    pub value: String,
}

/// The imports and registered components of a JavaScript or TypeScript
/// text, or of the `<script>` blocks of a Vue one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Script {
    pub imports: Vec<Import>,
    pub components: Vec<Registered>,
}

impl Script {
    /// The import a template tag names: through a `components:` key
    /// when one matches, else an import's own binding; names compare in
    /// any of `PascalCase`, `camelCase` and `kebab-case`.
    #[must_use]
    pub fn component(&self, tag: &str) -> Option<&Import> {
        let wanted = component_key(tag);
        let by_binding =
            |binding: &str| self.imports.iter().find(|import| import.binding == binding);
        match self
            .components
            .iter()
            .find(|entry| component_key(&entry.key) == wanted)
        {
            Some(entry) => by_binding(&entry.value),
            None => self
                .imports
                .iter()
                .find(|import| component_key(&import.binding) == wanted),
        }
    }

    /// The import whose binding holds `byte`, its end included.
    #[must_use]
    pub fn binding_at(&self, byte: usize) -> Option<&Import> {
        self.imports
            .iter()
            .find(|import| import.binding_bytes.start <= byte && byte <= import.binding_bytes.end)
    }

    /// The import whose specifier holds `byte`, its quotes included.
    #[must_use]
    pub fn path_at(&self, byte: usize) -> Option<&Import> {
        self.imports
            .iter()
            .find(|import| import.path_bytes.start <= byte && byte < import.path_bytes.end)
    }
}

/// A re-export of a JavaScript or TypeScript module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReExport {
    /// `export { imported as exported } from 'path'`.
    Named {
        exported: String,
        imported: Imported,
        path: String,
    },
    /// `export * from 'path'`.
    All { path: String },
}

/// What a JavaScript or TypeScript module exports, in text order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exports {
    pub reexports: Vec<ReExport>,
    /// Each name it declares and exports itself with the byte of its
    /// declaration, `default` at its `export default`.
    pub declared: Vec<(String, usize)>,
}

impl Exports {
    #[must_use]
    pub fn declared(&self, name: &str) -> Option<usize> {
        self.declared
            .iter()
            .find(|(declared, _)| declared == name)
            .map(|(_, byte)| *byte)
    }
}

/// `name` lowercased without `-` and `_`, as a component name compares.
#[must_use]
pub fn component_key(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '-' && *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

/// The imports and `components:` entries of `tree`'s scripts: its own
/// tree for JavaScript or TypeScript, the trees injected into its
/// `<script>` blocks for Vue.
#[must_use]
pub fn script(tree: &Tree, text: &Rope) -> Script {
    let mut found = Script::default();
    for program in programs(tree) {
        read_program(program, text, &mut found);
    }
    found
}

/// The exports of a JavaScript or TypeScript tree.
#[must_use]
pub fn exports(tree: &Tree, text: &Rope) -> Exports {
    let mut found = Exports::default();
    let Some(program) = programs(tree).into_iter().next() else {
        return found;
    };
    let mut cursor = program.walk();
    let statements: Vec<Node<'_>> = program.named_children(&mut cursor).collect();
    for statement in &statements {
        if statement.kind() == "export_statement" {
            read_export(*statement, &statements, text, &mut found);
        }
    }
    found
}

/// The component name of the tag whose name holds `byte` in a Vue
/// tree's template: start, self-closing or end tag, not an HTML or SVG
/// element or one of Vue's own.
#[must_use]
pub fn component_tag_at(tree: &Tree, text: &Rope, byte: usize) -> Option<String> {
    let root = tree.all().next()?;
    if root.grammar != Grammar::Vue {
        return None;
    }
    let node = root.root.descendant_for_byte_range(byte, byte)?;
    if node.kind() != "tag_name" {
        return None;
    }
    let tag = node.parent()?;
    if !matches!(tag.kind(), "start_tag" | "self_closing_tag" | "end_tag") {
        return None;
    }
    let element = tag.parent()?;
    if element.kind() != "element" {
        return None;
    }
    let mut up = element.parent();
    while let Some(parent) = up {
        if parent.kind() == "template_element" {
            let name = slice(text, node.byte_range());
            return (!NATIVE_TAGS.contains(&name.as_str())).then_some(name);
        }
        up = parent.parent();
    }
    None
}

fn programs(tree: &Tree) -> Vec<Node<'_>> {
    let scripts = |grammar| {
        matches!(
            grammar,
            Grammar::Javascript | Grammar::Typescript | Grammar::Tsx
        )
    };
    let mut layers = tree.all();
    let Some(own) = layers.next() else {
        return Vec::new();
    };
    if scripts(own.grammar) {
        return vec![own.root];
    }
    if own.grammar != Grammar::Vue {
        return Vec::new();
    }
    let mut cursor = own.root.walk();
    let blocks: Vec<Range<usize>> = own
        .root
        .named_children(&mut cursor)
        .filter(|node| node.kind() == "script_element")
        .filter_map(|node| {
            let mut cursor = node.walk();
            let raw = node
                .named_children(&mut cursor)
                .find(|child| child.kind() == "raw_text");
            raw.map(|raw| raw.byte_range())
        })
        .collect();
    blocks
        .iter()
        .flat_map(|block| {
            tree.inside(block)
                .filter(|layer| layer.depth() == 1 && scripts(layer.grammar))
                .map(|layer| layer.root)
                .collect::<Vec<_>>()
        })
        .collect()
}

fn read_program(program: Node<'_>, text: &Rope, found: &mut Script) {
    let mut cursor = program.walk();
    for statement in program.named_children(&mut cursor) {
        match statement.kind() {
            "import_statement" => read_import(statement, text, &mut found.imports),
            "export_statement" => {
                if let Some(value) = statement.child_by_field_name("value") {
                    read_options(value, text, &mut found.components);
                }
            }
            _ => {}
        }
    }
}

fn read_import(statement: Node<'_>, text: &Rope, imports: &mut Vec<Import>) {
    let Some((path, path_bytes)) = source(statement, text) else {
        return;
    };
    let mut cursor = statement.walk();
    let Some(clause) = statement
        .named_children(&mut cursor)
        .find(|child| child.kind() == "import_clause")
    else {
        return;
    };
    let mut push = |binding: Node<'_>, imported: Imported| {
        imports.push(Import {
            binding: slice(text, binding.byte_range()),
            imported,
            path: path.clone(),
            binding_bytes: binding.byte_range(),
            path_bytes: path_bytes.clone(),
        });
    };
    let mut cursor = clause.walk();
    for part in clause.named_children(&mut cursor) {
        match part.kind() {
            "identifier" => push(part, Imported::Default),
            "namespace_import" => {
                let mut cursor = part.walk();
                if let Some(name) = part
                    .named_children(&mut cursor)
                    .find(|child| child.kind() == "identifier")
                {
                    push(name, Imported::Namespace);
                }
            }
            "named_imports" => {
                let mut cursor = part.walk();
                for specifier in part
                    .named_children(&mut cursor)
                    .filter(|child| child.kind() == "import_specifier")
                {
                    let Some(name) = specifier.child_by_field_name("name") else {
                        continue;
                    };
                    let binding = specifier.child_by_field_name("alias").unwrap_or(name);
                    push(binding, imported(&slice(text, name.byte_range())));
                }
            }
            _ => {}
        }
    }
}

/// The `components:` entries of a component's options object, given
/// as the `export default` value itself or as the first argument of a
/// call such as `defineComponent({ … })` or `Vue.extend({ … })`.
fn read_options(value: Node<'_>, text: &Rope, components: &mut Vec<Registered>) {
    let options = match value.kind() {
        "object" => value,
        "call_expression" => {
            let Some(first) = value
                .child_by_field_name("arguments")
                .and_then(|arguments| {
                    let mut cursor = arguments.walk();
                    arguments.named_children(&mut cursor).next()
                })
            else {
                return;
            };
            if first.kind() != "object" {
                return;
            }
            first
        }
        _ => return,
    };
    let mut cursor = options.walk();
    for pair in options
        .named_children(&mut cursor)
        .filter(|child| child.kind() == "pair")
    {
        let (Some(key), Some(value)) = (
            pair.child_by_field_name("key"),
            pair.child_by_field_name("value"),
        ) else {
            continue;
        };
        if key_name(key, text).as_deref() != Some("components") || value.kind() != "object" {
            continue;
        }
        let mut cursor = value.walk();
        for entry in value.named_children(&mut cursor) {
            match entry.kind() {
                "shorthand_property_identifier" => {
                    let name = slice(text, entry.byte_range());
                    components.push(Registered {
                        key: name.clone(),
                        value: name,
                    });
                }
                "pair" => {
                    let (Some(key), Some(value)) = (
                        entry
                            .child_by_field_name("key")
                            .and_then(|key| key_name(key, text)),
                        entry.child_by_field_name("value"),
                    ) else {
                        continue;
                    };
                    if value.kind() == "identifier" {
                        components.push(Registered {
                            key,
                            value: slice(text, value.byte_range()),
                        });
                    }
                }
                _ => {}
            }
        }
    }
}

fn read_export(statement: Node<'_>, statements: &[Node<'_>], text: &Rope, found: &mut Exports) {
    let from = source(statement, text).map(|(path, _)| path);
    let mut cursor = statement.walk();
    let children: Vec<Node<'_>> = statement.children(&mut cursor).collect();
    if children.iter().any(|child| child.kind() == "default") {
        found
            .declared
            .push(("default".to_owned(), statement.start_byte()));
        return;
    }
    if let Some(declaration) = statement.child_by_field_name("declaration") {
        for (name, byte) in declared_names(declaration, text) {
            found.declared.push((name, byte));
        }
        return;
    }
    let clause = children
        .iter()
        .find(|child| child.kind() == "export_clause");
    match (clause, from) {
        (Some(clause), Some(path)) => {
            let mut cursor = clause.walk();
            for specifier in clause
                .named_children(&mut cursor)
                .filter(|child| child.kind() == "export_specifier")
            {
                let (name, exported) = specifier_names(specifier, text);
                found.reexports.push(ReExport::Named {
                    exported,
                    imported: imported(&name),
                    path: path.clone(),
                });
            }
        }
        (Some(clause), None) => {
            let mut cursor = clause.walk();
            for specifier in clause
                .named_children(&mut cursor)
                .filter(|child| child.kind() == "export_specifier")
            {
                let (local, exported) = specifier_names(specifier, text);
                let byte = statements
                    .iter()
                    .flat_map(|statement| declared_names(*statement, text))
                    .find(|(name, _)| *name == local)
                    .map_or(specifier.start_byte(), |(_, byte)| byte);
                found.declared.push((exported, byte));
            }
        }
        (None, Some(path)) => {
            let namespace = children
                .iter()
                .find(|child| child.kind() == "namespace_export");
            match namespace {
                Some(namespace) => {
                    let mut cursor = namespace.walk();
                    let names: Vec<Node<'_>> = namespace.named_children(&mut cursor).collect();
                    if let Some(name) = names.first() {
                        found.reexports.push(ReExport::Named {
                            exported: slice(text, name.byte_range()),
                            imported: Imported::Namespace,
                            path,
                        });
                    }
                }
                None => found.reexports.push(ReExport::All { path }),
            }
        }
        (None, None) => {}
    }
}

/// The name a specifier takes and the one it gives. JavaScript's
/// grammar leaves the `name` field out for `default`.
fn specifier_names(specifier: Node<'_>, text: &Rope) -> (String, String) {
    let name = specifier.child_by_field_name("name").map_or_else(
        || {
            let mut cursor = specifier.walk();
            specifier
                .children(&mut cursor)
                .next()
                .map_or_else(String::new, |first| slice(text, first.byte_range()))
        },
        |name| slice(text, name.byte_range()),
    );
    let exported = specifier
        .child_by_field_name("alias")
        .map_or_else(|| name.clone(), |alias| slice(text, alias.byte_range()));
    (unquoted(&name), unquoted(&exported))
}

/// The names a top-level declaration makes, each with its name's byte.
fn declared_names(declaration: Node<'_>, text: &Rope) -> Vec<(String, usize)> {
    match declaration.kind() {
        "lexical_declaration" | "variable_declaration" => {
            let mut cursor = declaration.walk();
            declaration
                .named_children(&mut cursor)
                .filter(|child| child.kind() == "variable_declarator")
                .filter_map(|declarator| declarator.child_by_field_name("name"))
                .filter(|name| name.kind() == "identifier")
                .map(|name| (slice(text, name.byte_range()), name.start_byte()))
                .collect()
        }
        "function_declaration"
        | "generator_function_declaration"
        | "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "type_alias_declaration"
        | "enum_declaration" => declaration
            .child_by_field_name("name")
            .map_or_default(|name| vec![(slice(text, name.byte_range()), name.start_byte())]),
        _ => Vec::new(),
    }
}

fn source(statement: Node<'_>, text: &Rope) -> Option<(String, Range<usize>)> {
    let string = statement.child_by_field_name("source")?;
    let quoted = slice(text, string.byte_range());
    Some((unquoted(&quoted), string.byte_range()))
}

fn key_name(key: Node<'_>, text: &Rope) -> Option<String> {
    match key.kind() {
        "property_identifier" => Some(slice(text, key.byte_range())),
        "string" => Some(unquoted(&slice(text, key.byte_range()))),
        _ => None,
    }
}

fn imported(name: &str) -> Imported {
    if name == "default" {
        Imported::Default
    } else {
        Imported::Named(name.to_owned())
    }
}

fn unquoted(text: &str) -> String {
    let inner = text
        .strip_prefix(['"', '\''])
        .and_then(|rest| rest.strip_suffix(['"', '\'']));
    inner.unwrap_or(text).to_owned()
}

fn slice(text: &Rope, bytes: Range<usize>) -> String {
    text.get_byte_slice(bytes)
        .map_or_default(|slice| slice.to_string())
}

/// HTML and SVG elements and Vue's own, never a component of the
/// script.
const NATIVE_TAGS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "bdi",
    "bdo",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "map",
    "mark",
    "menu",
    "meta",
    "meter",
    "nav",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "param",
    "picture",
    "pre",
    "progress",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "script",
    "search",
    "section",
    "select",
    "slot",
    "small",
    "source",
    "span",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
    "svg",
    "circle",
    "clipPath",
    "defs",
    "desc",
    "ellipse",
    "filter",
    "foreignObject",
    "g",
    "image",
    "line",
    "linearGradient",
    "marker",
    "mask",
    "path",
    "pattern",
    "polygon",
    "polyline",
    "radialGradient",
    "rect",
    "stop",
    "symbol",
    "text",
    "textPath",
    "tspan",
    "use",
    "view",
    "component",
    "transition",
    "transition-group",
    "keep-alive",
    "teleport",
    "suspense",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{BARREL, VUE_COMPONENTS, VUE_OPTIONS, VUE_SETUP, find};

    fn parsed(grammar: Grammar, source: &str) -> (Tree, Rope) {
        let text = Rope::from_str(source);
        let tree = crate::parse(grammar, &text, None).unwrap_or_else(|| panic!("no tree"));
        (tree, text)
    }

    fn tag(source: &str, needle: &str, nth: usize) -> Option<String> {
        let (tree, text) = parsed(Grammar::Vue, source);
        component_tag_at(&tree, &text, find(source, needle, nth) + 1)
    }

    #[test]
    fn a_component_tag_is_found_in_start_self_closing_and_end_tags() {
        assert_eq!(
            tag(VUE_COMPONENTS, "UserAccountBalance", 0).as_deref(),
            Some("UserAccountBalance")
        );
        assert_eq!(
            tag(VUE_COMPONENTS, "account-balance-skeleton", 0).as_deref(),
            Some("account-balance-skeleton")
        );
        assert_eq!(
            tag(VUE_COMPONENTS, "account-balance-skeleton", 1).as_deref(),
            Some("account-balance-skeleton")
        );
        assert_eq!(
            tag(VUE_OPTIONS, "cart-line", 0).as_deref(),
            Some("cart-line")
        );
    }

    #[test]
    fn html_elements_attributes_and_the_script_are_no_component_tag() {
        assert_eq!(tag(VUE_COMPONENTS, "div", 0), None);
        assert_eq!(tag(VUE_COMPONENTS, "button", 0), None);
        assert_eq!(tag(VUE_COMPONENTS, "hidden", 0), None);
        assert_eq!(tag(VUE_COMPONENTS, "UserAccountBalance", 1), None);
        assert_eq!(tag(VUE_OPTIONS, "template", 1), None);
    }

    #[test]
    fn imports_and_components_of_an_options_api_script() {
        let (tree, text) = parsed(Grammar::Vue, VUE_COMPONENTS);
        let found = script(&tree, &text);
        let imports: Vec<(&str, &Imported, &str)> = found
            .imports
            .iter()
            .map(|import| {
                (
                    import.binding.as_str(),
                    &import.imported,
                    import.path.as_str(),
                )
            })
            .collect();
        let named = |name: &str| Imported::Named(name.to_owned());
        assert_eq!(
            imports,
            [
                ("mapGetters", &named("mapGetters"), "vuex"),
                (
                    "AccountBalanceSkeleton",
                    &Imported::Default,
                    "./skeleton.vue"
                ),
                (
                    "UserAccountBalance",
                    &Imported::Default,
                    "../user-account-balance"
                ),
                ("Divider", &named("Divider"), "@/shared/ui/divider"),
                ("SideLink", &named("Link"), "./links"),
                ("Other", &named("Other"), "./links"),
                ("formatters", &Imported::Namespace, "@/shared/lib/format"),
            ]
        );
        let first = &found.imports[2];
        assert_eq!(
            first.binding_bytes.start,
            find(VUE_COMPONENTS, "UserAccountBalance", 1)
        );
        assert_eq!(
            first.path_bytes.start,
            find(VUE_COMPONENTS, "'../user-account-balance'", 0)
        );
        let registered: Vec<(&str, &str)> = found
            .components
            .iter()
            .map(|entry| (entry.key.as_str(), entry.value.as_str()))
            .collect();
        assert_eq!(
            registered,
            [
                ("UserAccountBalance", "UserAccountBalance"),
                ("AccountBalanceSkeleton", "AccountBalanceSkeleton"),
                ("Divider", "Divider"),
                ("side-link", "Other"),
            ]
        );
    }

    #[test]
    fn a_tag_finds_its_import_through_components_in_any_case() {
        let (tree, text) = parsed(Grammar::Vue, VUE_COMPONENTS);
        let found = script(&tree, &text);
        let path = |tag: &str| found.component(tag).map(|import| import.path.as_str());
        assert_eq!(path("account-balance-skeleton"), Some("./skeleton.vue"));
        assert_eq!(path("userAccountBalance"), Some("../user-account-balance"));
        assert_eq!(path("SideLink"), Some("./links"));
        assert_eq!(
            found
                .component("SideLink")
                .map(|import| import.binding.as_str()),
            Some("Other")
        );
        assert_eq!(path("Missing"), None);
    }

    #[test]
    fn without_components_a_tag_matches_an_import_binding() {
        let source = "<template>\n  <user-card />\n</template>\n<script setup>\nimport UserCard from '@/user-card';\n</script>\n";
        let (tree, text) = parsed(Grammar::Vue, source);
        let found = script(&tree, &text);
        assert_eq!(
            found
                .component("user-card")
                .map(|import| import.path.as_str()),
            Some("@/user-card")
        );
        let at = find(source, "UserCard", 0);
        assert_eq!(
            found
                .binding_at(at + 8)
                .map(|import| import.binding.as_str()),
            Some("UserCard")
        );
        assert_eq!(
            found
                .path_at(find(source, "'@/user-card'", 0))
                .map(|import| import.binding.as_str()),
            Some("UserCard")
        );
        assert_eq!(found.path_at(at), None);
    }

    #[test]
    fn a_typescript_setup_script_and_template_expressions() {
        let (tree, text) = parsed(Grammar::Vue, VUE_SETUP);
        let found = script(&tree, &text);
        let bindings: Vec<&str> = found
            .imports
            .iter()
            .map(|import| import.binding.as_str())
            .collect();
        assert_eq!(bindings, ["computed", "ref"]);
        assert_eq!(found.components, []);
    }

    #[test]
    fn a_define_component_call_registers_its_components() {
        let source = "<script lang=\"ts\">\nimport A from './a.vue';\nexport default defineComponent({ components: { Alpha: A } });\n</script>\n";
        let (tree, text) = parsed(Grammar::Vue, source);
        assert_eq!(
            script(&tree, &text).components,
            [Registered {
                key: "Alpha".to_owned(),
                value: "A".to_owned(),
            }]
        );
    }

    #[test]
    fn a_barrel_gives_each_re_export_form_and_its_own_declarations() {
        for grammar in [Grammar::Javascript, Grammar::Typescript] {
            let (tree, text) = parsed(grammar, BARREL);
            let found = exports(&tree, &text);
            let named = |exported: &str, imported: Imported, path: &str| ReExport::Named {
                exported: exported.to_owned(),
                imported,
                path: path.to_owned(),
            };
            assert_eq!(
                found.reexports,
                [
                    named("Divider", Imported::Default, "./divider"),
                    named("Button", Imported::Named("Button".to_owned()), "./button"),
                    named("Card", Imported::Named("Base".to_owned()), "./card"),
                    ReExport::All {
                        path: "./icons".to_owned()
                    },
                    named("format", Imported::Namespace, "./format"),
                ],
                "{grammar}"
            );
            let local = find(BARREL, "local", 0);
            assert_eq!(
                found.declared,
                [
                    ("local".to_owned(), local),
                    ("renamed".to_owned(), local),
                    ("Size".to_owned(), find(BARREL, "Size", 0)),
                    ("makeTheme".to_owned(), find(BARREL, "makeTheme", 0)),
                    ("Theme".to_owned(), find(BARREL, "Theme", 0)),
                    ("default".to_owned(), find(BARREL, "export default", 0)),
                ],
                "{grammar}"
            );
        }
    }

    #[test]
    fn an_element_outside_the_template_is_no_component_tag() {
        let source = "<docs><Foo></Foo></docs>\n<template><Bar /></template>\n";
        assert_eq!(tag(source, "Foo", 0), None);
        assert_eq!(tag(source, "Bar", 0).as_deref(), Some("Bar"));
    }

    #[test]
    fn only_the_components_option_registers_components() {
        let source =
            "<script>\nexport default { props: { Foo }, components: Bar, data: 1 };\n</script>\n";
        let (tree, text) = parsed(Grammar::Vue, source);
        assert_eq!(script(&tree, &text).components, []);
    }

    #[test]
    fn bindings_and_paths_are_found_by_their_bytes() {
        let source = "import a from 'x';\nimport b from 'y';\n";
        let (tree, text) = parsed(Grammar::Javascript, source);
        let found = script(&tree, &text);
        let binding = |byte| found.binding_at(byte).map(|import| import.binding.as_str());
        let b = find(source, "b", 0);
        assert_eq!(binding(b), Some("b"));
        assert_eq!(binding(b + 1), Some("b"));
        assert_eq!(binding(b + 2), None);
        let path = |byte| found.path_at(byte).map(|import| import.path.as_str());
        let quote = find(source, "'y'", 0);
        assert_eq!(path(quote), Some("y"));
        assert_eq!(path(quote + 2), Some("y"));
        assert_eq!(path(quote + 3), None);
    }

    #[test]
    fn a_declared_name_gives_the_byte_of_its_declaration() {
        let found = Exports {
            reexports: Vec::new(),
            declared: vec![("b".to_owned(), 7), ("a".to_owned(), 12)],
        };
        assert_eq!(found.declared("a"), Some(12));
        assert_eq!(found.declared("b"), Some(7));
        assert_eq!(found.declared("c"), None);
    }

    #[test]
    fn component_keys_ignore_case_and_dashes() {
        assert_eq!(component_key("UserAccountBalance"), "useraccountbalance");
        assert_eq!(component_key("user-account-balance"), "useraccountbalance");
        assert_eq!(component_key("userAccount_balance"), "useraccountbalance");
    }
}
