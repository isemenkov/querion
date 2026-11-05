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

    const fn highlights_source(self) -> &'static str {
        match self {
            Self::Json => JSON_HIGHLIGHTS,
            Self::Rust => tree_sitter_rust::HIGHLIGHTS_QUERY,
            Self::Toml => TOML_HIGHLIGHTS,
        }
    }

    /// The highlight query, compiled on first use; `Err` with the
    /// compiler's message when it does not compile for the grammar.
    ///
    /// # Errors
    ///
    /// The query error as text.
    pub fn highlight_query(self) -> Result<&'static Query, &'static str> {
        static QUERIES: [OnceLock<Result<Query, String>>; 3] =
            [OnceLock::new(), OnceLock::new(), OnceLock::new()];
        QUERIES[self as usize]
            .get_or_init(|| {
                Query::new(&self.language(), self.highlights_source()).map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(String::as_str)
    }

    /// The query's capture names, which `Highlight`s index; empty when it
    /// does not compile.
    #[must_use]
    pub fn highlight_names(self) -> &'static [&'static str] {
        self.highlight_query().map_or(&[], Query::capture_names)
    }
}

impl fmt::Display for Grammar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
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
            assert_eq!(grammar.highlight_query().err(), None, "{grammar}");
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
}
