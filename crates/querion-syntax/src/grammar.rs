use std::fmt;
use std::sync::OnceLock;

use tree_sitter::{Language, Query};

/// A grammar compiled into the binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Grammar {
    Json,
    Sql,
    Toml,
}

pub const GRAMMARS: [Grammar; 3] = [Grammar::Json, Grammar::Sql, Grammar::Toml];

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

const JSON: Queries = queries!("json");
const SQL: Queries = queries!("sql");
const TOML: Queries = queries!("toml");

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
            Self::Json => "json",
            Self::Sql => "sql",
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
            Self::Sql => tree_sitter_sequel::LANGUAGE.into(),
            Self::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
        }
    }

    /// The markers that open a line comment.
    #[must_use]
    pub const fn line_comments(self) -> &'static [&'static str] {
        match self {
            Self::Json => &["//"],
            Self::Sql => &["--"],
            Self::Toml => &["#"],
        }
    }

    const fn queries(self) -> &'static Queries {
        match self {
            Self::Json => &JSON,
            Self::Sql => &SQL,
            Self::Toml => &TOML,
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
        assert_eq!(Grammar::from_name("Sql"), None);
        assert_eq!(Grammar::from_name(""), None);
        assert!(GRAMMARS.is_sorted());
    }

    #[test]
    fn has_blocks_follows_the_blocks_file() {
        for grammar in GRAMMARS {
            assert!(grammar.has_blocks(), "{grammar}");
        }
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
        assert!(Grammar::Sql.highlight_names().contains(&"keyword"));
        assert!(Grammar::Toml.highlight_names().contains(&"property"));
    }

    #[test]
    fn every_grammar_has_every_query_kind() {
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
            assert_eq!(missing, [], "{grammar}");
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
    }
}
