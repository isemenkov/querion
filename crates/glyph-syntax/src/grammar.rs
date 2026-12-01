use std::fmt;
use std::sync::OnceLock;

use tree_sitter::{Language, Query};

/// A grammar compiled into the binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Grammar {
    Css,
    Go,
    Html,
    Javascript,
    Json,
    Lua,
    Markdown,
    MarkdownInline,
    Php,
    Python,
    Rust,
    Scss,
    Sql,
    Toml,
    Tsx,
    Typescript,
    Vue,
}

pub const GRAMMARS: [Grammar; 17] = [
    Grammar::Css,
    Grammar::Go,
    Grammar::Html,
    Grammar::Javascript,
    Grammar::Json,
    Grammar::Lua,
    Grammar::Markdown,
    Grammar::MarkdownInline,
    Grammar::Php,
    Grammar::Python,
    Grammar::Rust,
    Grammar::Scss,
    Grammar::Sql,
    Grammar::Toml,
    Grammar::Tsx,
    Grammar::Typescript,
    Grammar::Vue,
];

macro_rules! scm {
    ($dir:literal, $file:literal) => {
        include_str!(concat!("../queries/", $dir, "/", $file, ".scm"))
    };
}

macro_rules! queries {
    ($dir:literal) => {
        Queries {
            highlights: &[scm!($dir, "highlights")],
            textobjects: &[scm!($dir, "textobjects")],
            indents: &[scm!($dir, "indents")],
            symbols: &[scm!($dir, "symbols")],
            blocks: &[scm!($dir, "blocks")],
            injections: &[],
        }
    };
}

/// A grammar's queries, each the concatenation of its parts; in a
/// highlight query later parts win over earlier ones. No parts: the
/// grammar has none of that kind.
struct Queries {
    highlights: &'static [&'static str],
    textobjects: &'static [&'static str],
    indents: &'static [&'static str],
    symbols: &'static [&'static str],
    blocks: &'static [&'static str],
    injections: &'static [&'static str],
}

const CSS: Queries = Queries {
    highlights: &[tree_sitter_css::HIGHLIGHTS_QUERY, scm!("css", "highlights")],
    ..queries!("css")
};
const GO: Queries = queries!("go");
const HTML: Queries = Queries {
    highlights: &[
        tree_sitter_html::HIGHLIGHTS_QUERY,
        scm!("html", "highlights"),
    ],
    injections: &[scm!("html", "injections")],
    ..queries!("html")
};
const JAVASCRIPT: Queries = Queries {
    highlights: &[
        tree_sitter_javascript::HIGHLIGHT_QUERY,
        tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
        scm!("ecma", "highlights"),
        scm!("javascript", "highlights"),
    ],
    textobjects: &[
        scm!("ecma", "textobjects"),
        scm!("javascript", "textobjects"),
    ],
    indents: &[scm!("ecma", "indents"), scm!("jsx", "indents")],
    symbols: &[scm!("javascript", "symbols")],
    blocks: &[scm!("ecma", "blocks"), scm!("jsx", "blocks")],
    injections: &[],
};
const JSON: Queries = queries!("json");
const LUA: Queries = queries!("lua");
const MARKDOWN: Queries = Queries {
    highlights: &[scm!("markdown", "highlights")],
    textobjects: &[scm!("markdown", "textobjects")],
    indents: &[],
    symbols: &[scm!("markdown", "symbols")],
    blocks: &[scm!("markdown", "blocks")],
    injections: &[scm!("markdown", "injections")],
};
const MARKDOWN_INLINE: Queries = Queries {
    highlights: &[scm!("markdown_inline", "highlights")],
    textobjects: &[],
    indents: &[],
    symbols: &[],
    blocks: &[],
    injections: &[scm!("markdown_inline", "injections")],
};
const PHP: Queries = Queries {
    highlights: &[tree_sitter_php::HIGHLIGHTS_QUERY, scm!("php", "highlights")],
    injections: &[scm!("php", "injections")],
    ..queries!("php")
};
const PYTHON: Queries = queries!("python");
const RUST: Queries = Queries {
    highlights: &[
        tree_sitter_rust::HIGHLIGHTS_QUERY,
        scm!("rust", "highlights"),
    ],
    textobjects: &[scm!("rust", "textobjects")],
    indents: &[scm!("rust", "indents")],
    symbols: &[scm!("rust", "symbols")],
    blocks: &[scm!("rust", "blocks")],
    injections: &[],
};
const SCSS: Queries = Queries {
    highlights: &[
        tree_sitter_css::HIGHLIGHTS_QUERY,
        scm!("scss", "highlights"),
    ],
    textobjects: &[scm!("css", "textobjects"), scm!("scss", "textobjects")],
    indents: &[scm!("css", "indents"), scm!("scss", "indents")],
    symbols: &[scm!("css", "symbols"), scm!("scss", "symbols")],
    blocks: &[scm!("css", "blocks"), scm!("scss", "blocks")],
    injections: &[],
};
const SQL: Queries = queries!("sql");
const TOML: Queries = queries!("toml");
const TYPESCRIPT: Queries = Queries {
    highlights: &[
        tree_sitter_javascript::HIGHLIGHT_QUERY,
        tree_sitter_typescript::HIGHLIGHTS_QUERY,
        scm!("ecma", "highlights"),
        scm!("typescript", "highlights"),
    ],
    textobjects: &[
        scm!("ecma", "textobjects"),
        scm!("typescript", "textobjects"),
    ],
    indents: &[scm!("ecma", "indents"), scm!("typescript", "indents")],
    symbols: &[scm!("typescript", "symbols")],
    blocks: &[scm!("ecma", "blocks"), scm!("typescript", "blocks")],
    injections: &[],
};
const TSX: Queries = Queries {
    highlights: &[
        tree_sitter_javascript::HIGHLIGHT_QUERY,
        tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
        tree_sitter_typescript::HIGHLIGHTS_QUERY,
        scm!("ecma", "highlights"),
        scm!("typescript", "highlights"),
    ],
    indents: &[
        scm!("ecma", "indents"),
        scm!("typescript", "indents"),
        scm!("jsx", "indents"),
    ],
    blocks: &[
        scm!("ecma", "blocks"),
        scm!("typescript", "blocks"),
        scm!("jsx", "blocks"),
    ],
    ..TYPESCRIPT
};

const VUE: Queries = Queries {
    injections: &[scm!("vue", "injections")],
    ..queries!("vue")
};

/// What a query of a grammar is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueryKind {
    Highlights,
    TextObjects,
    Indents,
    Symbols,
    Blocks,
    Injections,
}

const KINDS: usize = 6;

type Compiled = OnceLock<Result<Query, String>>;

impl Grammar {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Css => "css",
            Self::Go => "go",
            Self::Html => "html",
            Self::Javascript => "javascript",
            Self::Json => "json",
            Self::Lua => "lua",
            Self::Markdown => "markdown",
            Self::MarkdownInline => "markdown_inline",
            Self::Php => "php",
            Self::Python => "python",
            Self::Rust => "rust",
            Self::Scss => "scss",
            Self::Sql => "sql",
            Self::Toml => "toml",
            Self::Tsx => "tsx",
            Self::Typescript => "typescript",
            Self::Vue => "vue",
        }
    }

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        GRAMMARS.into_iter().find(|grammar| grammar.name() == name)
    }

    /// Whether only injections use it: no file is parsed with it.
    #[must_use]
    pub const fn injected_only(self) -> bool {
        matches!(self, Self::MarkdownInline)
    }

    /// Whether a layer of it reparses from its old tree. The inline
    /// Markdown scanner may pair emphasis delimiters otherwise from an
    /// old tree than a fresh parse does; its layers are one paragraph.
    pub(crate) const fn reparses_from_old(self) -> bool {
        !matches!(self, Self::MarkdownInline)
    }

    #[must_use]
    pub fn language(self) -> Language {
        match self {
            Self::Css => tree_sitter_css::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::Html => tree_sitter_html::LANGUAGE.into(),
            Self::Javascript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Json => tree_sitter_json::LANGUAGE.into(),
            Self::Lua => tree_sitter_lua::LANGUAGE.into(),
            Self::Markdown => tree_sitter_md::LANGUAGE.into(),
            Self::MarkdownInline => tree_sitter_md::INLINE_LANGUAGE.into(),
            Self::Php => tree_sitter_php::LANGUAGE_PHP.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Scss => tree_sitter_scss::language(),
            Self::Sql => tree_sitter_sequel::LANGUAGE.into(),
            Self::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::Typescript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Vue => tree_sitter_vue_next::LANGUAGE.into(),
        }
    }

    /// The markers that open a line comment.
    #[must_use]
    pub const fn line_comments(self) -> &'static [&'static str] {
        match self {
            Self::Go
            | Self::Javascript
            | Self::Json
            | Self::Rust
            | Self::Scss
            | Self::Tsx
            | Self::Typescript => &["//"],
            Self::Lua | Self::Sql => &["--"],
            Self::Php => &["//", "#"],
            Self::Python | Self::Toml => &["#"],
            Self::Css | Self::Html | Self::Markdown | Self::MarkdownInline | Self::Vue => &[],
        }
    }

    const fn queries(self) -> &'static Queries {
        match self {
            Self::Css => &CSS,
            Self::Go => &GO,
            Self::Html => &HTML,
            Self::Javascript => &JAVASCRIPT,
            Self::Json => &JSON,
            Self::Lua => &LUA,
            Self::Markdown => &MARKDOWN,
            Self::MarkdownInline => &MARKDOWN_INLINE,
            Self::Php => &PHP,
            Self::Python => &PYTHON,
            Self::Rust => &RUST,
            Self::Scss => &SCSS,
            Self::Sql => &SQL,
            Self::Toml => &TOML,
            Self::Tsx => &TSX,
            Self::Typescript => &TYPESCRIPT,
            Self::Vue => &VUE,
        }
    }

    const fn parts(self, kind: QueryKind) -> &'static [&'static str] {
        let queries = self.queries();
        match kind {
            QueryKind::Highlights => queries.highlights,
            QueryKind::TextObjects => queries.textobjects,
            QueryKind::Indents => queries.indents,
            QueryKind::Symbols => queries.symbols,
            QueryKind::Blocks => queries.blocks,
            QueryKind::Injections => queries.injections,
        }
    }

    /// The query of `kind`, compiled on first use; `Err` with the
    /// compiler's message when it does not compile for the grammar.
    pub(crate) fn query(self, kind: QueryKind) -> Result<&'static Query, &'static str> {
        static QUERIES: [[Compiled; GRAMMARS.len()]; KINDS] =
            [const { [const { OnceLock::new() }; GRAMMARS.len()] }; KINDS];
        QUERIES[kind as usize][self as usize]
            .get_or_init(|| {
                Query::new(&self.language(), &self.parts(kind).join("\n"))
                    .map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(String::as_str)
    }

    /// Whether the grammar's `blocks.scm` names a node kind.
    #[must_use]
    pub fn has_blocks(self) -> bool {
        self.block_kinds().contains(&true)
    }

    /// Which node kind ids `blocks.scm` names, indexed by kind id. The
    /// file is a list of named node kinds captured as `@block`, read
    /// as kinds rather than run as a query: a query cursor costs about
    /// 3 µs per line, ten times a walk of the same nodes.
    pub(crate) fn block_kinds(self) -> &'static [bool] {
        static KINDS: [OnceLock<Vec<bool>>; GRAMMARS.len()] =
            [const { OnceLock::new() }; GRAMMARS.len()];
        KINDS[self as usize].get_or_init(|| {
            let language = self.language();
            let mut kinds = vec![false; language.node_kind_count()];
            for name in self
                .parts(QueryKind::Blocks)
                .iter()
                .flat_map(|part| block_kind_names(part))
            {
                let id = usize::from(language.id_for_node_kind(name, true));
                if id != 0
                    && let Some(kind) = kinds.get_mut(id)
                {
                    *kind = true;
                }
            }
            kinds
        })
    }

    /// The highlight query, compiled on first use; `Err` with the
    /// compiler's message when it does not compile for the grammar.
    ///
    /// # Errors
    ///
    /// The query error as text.
    pub fn highlight_query(self) -> Result<&'static Query, &'static str> {
        self.query(QueryKind::Highlights)
    }

    /// The query's capture names, which `Highlight`s index; empty when it
    /// does not compile.
    #[must_use]
    pub fn highlight_names(self) -> &'static [&'static str] {
        self.highlight_query().map_or(&[], Query::capture_names)
    }
}

/// The node kinds a `blocks.scm` names: every `(kind)` in it.
fn block_kind_names(source: &str) -> impl Iterator<Item = &str> {
    source
        .split('(')
        .skip(1)
        .filter_map(|part| part.split_once(')').map(|(name, _)| name.trim()))
}

impl fmt::Display for Grammar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use tree_sitter::Parser;

    use super::*;

    #[test]
    fn names_round_trip_and_are_sorted() {
        for grammar in GRAMMARS {
            assert_eq!(Grammar::from_name(grammar.name()), Some(grammar));
            assert_eq!(grammar.to_string(), grammar.name());
        }
        assert_eq!(Grammar::from_name("Rust"), None);
        assert_eq!(Grammar::from_name(""), None);
        assert!(GRAMMARS.is_sorted());
    }

    #[test]
    fn inline_markdown_is_only_injected_and_reparses_fresh() {
        assert!(Grammar::MarkdownInline.injected_only());
        assert!(!Grammar::MarkdownInline.reparses_from_old());
        assert!(!Grammar::Rust.injected_only());
        assert!(Grammar::Rust.reparses_from_old());
    }

    #[test]
    fn has_blocks_follows_the_blocks_file() {
        assert!(Grammar::Rust.has_blocks());
        assert!(!Grammar::MarkdownInline.has_blocks());
    }

    #[test]
    fn every_grammar_loads_and_its_query_compiles() {
        for grammar in GRAMMARS {
            let mut parser = Parser::new();
            assert_eq!(
                parser.set_language(&grammar.language()),
                Ok(()),
                "{grammar}"
            );
            for kind in [
                QueryKind::Highlights,
                QueryKind::TextObjects,
                QueryKind::Indents,
                QueryKind::Symbols,
                QueryKind::Blocks,
                QueryKind::Injections,
            ] {
                assert_eq!(grammar.query(kind).err(), None, "{grammar} {kind:?}");
            }
            assert!(!grammar.highlight_names().is_empty(), "{grammar}");
        }
    }

    #[test]
    fn capture_names_are_dotted_highlight_names() {
        for grammar in GRAMMARS {
            for name in grammar.highlight_names() {
                assert!(
                    name.split('.').all(|part| !part.is_empty()
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
                        && name.starts_with(|c: char| c.is_ascii_lowercase()),
                    "{grammar}: {name}"
                );
            }
        }
        assert!(Grammar::Rust.highlight_names().contains(&"function.method"));
        assert!(Grammar::Toml.highlight_names().contains(&"property"));
        assert!(
            Grammar::Markdown
                .highlight_names()
                .contains(&"markup.heading.1")
        );
    }

    #[test]
    fn only_the_markdown_grammars_lack_query_kinds() {
        for grammar in GRAMMARS {
            let missing: Vec<QueryKind> = [
                QueryKind::TextObjects,
                QueryKind::Indents,
                QueryKind::Symbols,
                QueryKind::Blocks,
            ]
            .into_iter()
            .filter(|&kind| grammar.parts(kind).is_empty())
            .collect();
            let expected: &[QueryKind] = match grammar {
                Grammar::Markdown => &[QueryKind::Indents],
                Grammar::MarkdownInline => &[
                    QueryKind::TextObjects,
                    QueryKind::Indents,
                    QueryKind::Symbols,
                    QueryKind::Blocks,
                ],
                _ => &[],
            };
            assert_eq!(missing, expected, "{grammar}");
        }
    }

    #[test]
    fn text_object_and_indent_queries_use_the_documented_captures() {
        let objects = [
            "function.inside",
            "function.around",
            "type.inside",
            "type.around",
            "parameter.inside",
            "comment.inside",
            "comment.around",
            "key.inside",
            "key.around",
            "value.inside",
            "value.around",
        ];
        for grammar in GRAMMARS {
            let names = |kind| grammar.query(kind).map_or(&[][..], Query::capture_names);
            for name in names(QueryKind::TextObjects) {
                assert!(objects.contains(name), "{grammar}: {name}");
            }
            let has = |kind| !grammar.parts(kind).is_empty();
            assert!(
                !has(QueryKind::TextObjects)
                    || names(QueryKind::TextObjects).contains(&"comment.around"),
                "{grammar}"
            );
            let indents = names(QueryKind::Indents);
            assert!(
                !has(QueryKind::Indents)
                    || indents.contains(&"indent")
                    || indents.contains(&"indent.tag"),
                "{grammar}"
            );
            for name in indents {
                assert!(
                    ["indent", "indent.tag", "indent.ignore", "indent.after"].contains(name),
                    "{grammar}: {name}"
                );
            }
            if has(QueryKind::Blocks) {
                assert_eq!(names(QueryKind::Blocks), ["block"], "{grammar}");
            }
            let mut all: Vec<&str> = Vec::new();
            for source in grammar.parts(QueryKind::Blocks) {
                let kinds: Vec<&str> = block_kind_names(source).collect();
                assert!(!kinds.is_empty(), "{grammar}");
                for kind in &kinds {
                    assert!(
                        kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                            && grammar.language().id_for_node_kind(kind, true) != 0,
                        "{grammar}: {kind}"
                    );
                }
                let plain: String = source.split_whitespace().collect();
                let wrapped = |suffix: &str| {
                    kinds.iter().fold(String::new(), |mut out, k| {
                        let _ = write!(out, "({k}){suffix}");
                        out
                    })
                };
                let listed = format!("[{}]@block", wrapped(""));
                let single = wrapped("@block");
                assert!(plain == listed || plain == single, "{grammar}: {source}");
                all.extend(kinds);
            }
            all.sort_unstable();
            all.dedup();
            assert_eq!(
                grammar.block_kinds().iter().filter(|&&on| on).count(),
                all.len(),
                "{grammar}"
            );
        }
        for grammar in GRAMMARS {
            let injections = grammar.query(QueryKind::Injections);
            for name in injections.map_or(&[][..], Query::capture_names) {
                assert!(
                    ["injection.content", "injection.language"].contains(name)
                        || name.starts_with('_'),
                    "{grammar}: {name}"
                );
            }
        }
        let rust = Grammar::Rust.query(QueryKind::TextObjects);
        let rust = rust.map_or(&[][..], Query::capture_names);
        assert_eq!(rust.len(), objects.len());
    }
}
