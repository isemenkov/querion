use std::fmt;
use std::sync::OnceLock;

use tree_sitter::{Language, Query};

/// A grammar compiled into the binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Grammar {
    Json,
    Rust,
    Toml,
}

pub const GRAMMARS: [Grammar; 3] = [Grammar::Json, Grammar::Rust, Grammar::Toml];

const JSON_HIGHLIGHTS: &str = include_str!("../queries/json/highlights.scm");
const TOML_HIGHLIGHTS: &str = include_str!("../queries/toml/highlights.scm");
const JSON_TEXTOBJECTS: &str = include_str!("../queries/json/textobjects.scm");
const RUST_TEXTOBJECTS: &str = include_str!("../queries/rust/textobjects.scm");
const TOML_TEXTOBJECTS: &str = include_str!("../queries/toml/textobjects.scm");
const JSON_INDENTS: &str = include_str!("../queries/json/indents.scm");
const RUST_INDENTS: &str = include_str!("../queries/rust/indents.scm");
const TOML_INDENTS: &str = include_str!("../queries/toml/indents.scm");
const JSON_SYMBOLS: &str = include_str!("../queries/json/symbols.scm");
const RUST_SYMBOLS: &str = include_str!("../queries/rust/symbols.scm");
const TOML_SYMBOLS: &str = include_str!("../queries/toml/symbols.scm");
const JSON_BLOCKS: &str = include_str!("../queries/json/blocks.scm");
const RUST_BLOCKS: &str = include_str!("../queries/rust/blocks.scm");
const TOML_BLOCKS: &str = include_str!("../queries/toml/blocks.scm");

/// What a query of a grammar is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueryKind {
    Highlights,
    TextObjects,
    Indents,
    Symbols,
    Blocks,
}

const KINDS: usize = 5;

type Compiled = OnceLock<Result<Query, String>>;

impl Grammar {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Rust => "rust",
            Self::Toml => "toml",
        }
    }

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        GRAMMARS.into_iter().find(|grammar| grammar.name() == name)
    }

    #[must_use]
    pub fn language(self) -> Language {
        match self {
            Self::Json => tree_sitter_json::LANGUAGE.into(),
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
        }
    }

    const fn source(self, kind: QueryKind) -> &'static str {
        match (kind, self) {
            (QueryKind::Highlights, Self::Json) => JSON_HIGHLIGHTS,
            (QueryKind::Highlights, Self::Rust) => tree_sitter_rust::HIGHLIGHTS_QUERY,
            (QueryKind::Highlights, Self::Toml) => TOML_HIGHLIGHTS,
            (QueryKind::TextObjects, Self::Json) => JSON_TEXTOBJECTS,
            (QueryKind::TextObjects, Self::Rust) => RUST_TEXTOBJECTS,
            (QueryKind::TextObjects, Self::Toml) => TOML_TEXTOBJECTS,
            (QueryKind::Indents, Self::Json) => JSON_INDENTS,
            (QueryKind::Indents, Self::Rust) => RUST_INDENTS,
            (QueryKind::Indents, Self::Toml) => TOML_INDENTS,
            (QueryKind::Symbols, Self::Json) => JSON_SYMBOLS,
            (QueryKind::Symbols, Self::Rust) => RUST_SYMBOLS,
            (QueryKind::Symbols, Self::Toml) => TOML_SYMBOLS,
            (QueryKind::Blocks, Self::Json) => JSON_BLOCKS,
            (QueryKind::Blocks, Self::Rust) => RUST_BLOCKS,
            (QueryKind::Blocks, Self::Toml) => TOML_BLOCKS,
        }
    }

    /// The query of `kind`, compiled on first use; `Err` with the
    /// compiler's message when it does not compile for the grammar.
    pub(crate) fn query(self, kind: QueryKind) -> Result<&'static Query, &'static str> {
        static QUERIES: [[Compiled; GRAMMARS.len()]; KINDS] =
            [const { [const { OnceLock::new() }; GRAMMARS.len()] }; KINDS];
        QUERIES[kind as usize][self as usize]
            .get_or_init(|| {
                Query::new(&self.language(), self.source(kind)).map_err(|e| e.to_string())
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
            for name in block_kind_names(self.source(QueryKind::Blocks)) {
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
                    name.split('.').all(
                        |part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase())
                    ),
                    "{grammar}: {name}"
                );
            }
        }
        assert!(Grammar::Rust.highlight_names().contains(&"function.method"));
        assert!(Grammar::Toml.highlight_names().contains(&"property"));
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
            assert!(
                names(QueryKind::TextObjects).contains(&"comment.around"),
                "{grammar}"
            );
            assert_eq!(
                names(QueryKind::Indents),
                ["indent", "indent.ignore"],
                "{grammar}"
            );
            assert_eq!(names(QueryKind::Blocks), ["block"], "{grammar}");
            let source = grammar.source(QueryKind::Blocks);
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
            assert_eq!(
                grammar.block_kinds().iter().filter(|&&on| on).count(),
                kinds.len(),
                "{grammar}"
            );
        }
        let rust = Grammar::Rust.query(QueryKind::TextObjects);
        let rust = rust.map_or(&[][..], Query::capture_names);
        assert_eq!(rust.len(), objects.len());
    }
}
