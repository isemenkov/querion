use super::item::Column;

/// A query word matching one column: `%<name>:<text>`, or `!%<name>:<text>`
/// negated. `atom` is the text as `nucleo` parses one word, `!` first
/// when negated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Filter {
    pub(crate) cell: usize,
    pub(crate) atom: String,
}

/// A query split into the words matched against the matched cells and
/// the field filters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Parsed<'a> {
    Words {
        rest: std::borrow::Cow<'a, str>,
        filters: Vec<Filter>,
    },
    /// A filter names a column the kind has not.
    Unknown(String),
}

/// The query's words, split at whitespace not escaped by `\`, as
/// `nucleo` splits them.
fn words(query: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut start = None;
    let mut escaped = false;
    for (at, c) in query.char_indices() {
        if c.is_whitespace() && !escaped {
            if let Some(from) = start.take() {
                words.push(&query[from..at]);
            }
        } else if start.is_none() {
            start = Some(at);
        }
        escaped = c == '\\' && !escaped;
    }
    if let Some(from) = start {
        words.push(&query[from..]);
    }
    words
}

/// The column name and text of a filter word, and whether it is negated.
fn filter_word(word: &str) -> Option<(&str, &str, bool)> {
    let (negated, word) = match word.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, word),
    };
    let field = word.strip_prefix('%')?;
    let (name, text) = field.split_once(':').unwrap_or((field, ""));
    Some((name, text, negated))
}

/// Splits `query` into its plain words and its field filters on
/// `columns`; a word `\%…` is the plain word `%…`.
pub(crate) fn parse<'a>(query: &'a str, columns: &[Column]) -> Parsed<'a> {
    if !query.contains('%') {
        return Parsed::Words {
            rest: query.into(),
            filters: Vec::new(),
        };
    }
    let mut rest: Vec<&str> = Vec::new();
    let mut filters = Vec::new();
    for word in words(query) {
        if let Some(plain) = word.strip_prefix('\\').filter(|w| w.starts_with('%')) {
            rest.push(plain);
            continue;
        }
        let Some((name, text, negated)) = filter_word(word) else {
            rest.push(word);
            continue;
        };
        let Some(cell) = columns.iter().position(|column| column.name == Some(name)) else {
            return Parsed::Unknown(name.to_owned());
        };
        if text.is_empty() {
            continue;
        }
        let atom = if negated {
            format!("!{text}")
        } else {
            text.to_owned()
        };
        filters.push(Filter { cell, atom });
    }
    Parsed::Words {
        rest: rest.join(" ").into(),
        filters,
    }
}

/// What the count says for a filter naming no column of `columns`.
#[must_use]
pub fn unknown_column(query: &str, columns: &[Column]) -> Option<String> {
    let Parsed::Unknown(name) = parse(query, columns) else {
        return None;
    };
    let names: Vec<&str> = columns.iter().filter_map(|column| column.name).collect();
    Some(format!(
        "unknown column %{name}, columns: {}",
        names.join(", ")
    ))
}

/// Whether a filter word of `query` may still name another column as
/// typing goes on: one without its `:` yet.
pub(crate) fn open_name(query: &str) -> bool {
    words(query).into_iter().any(|word| {
        let word = word.strip_prefix('!').unwrap_or(word);
        word.starts_with('%') && !word.contains(':')
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picker::item::Cut;

    fn columns() -> [Column; 3] {
        [
            Column::path().named("path"),
            Column::up_to(4),
            Column::fill(Cut::Right).named("text"),
        ]
    }

    fn words_of(query: &str) -> (String, Vec<(usize, String)>) {
        match parse(query, &columns()) {
            Parsed::Words { rest, filters } => (
                rest.into_owned(),
                filters
                    .into_iter()
                    .map(|filter| (filter.cell, filter.atom))
                    .collect(),
            ),
            Parsed::Unknown(name) => (format!("unknown {name}"), Vec::new()),
        }
    }

    #[test]
    fn filter_words_name_a_column() {
        assert_eq!(
            words_of("fn %path:src"),
            ("fn".to_owned(), vec![(0, "src".to_owned())])
        );
        assert_eq!(
            words_of("!%path:test %text:'rank$ x"),
            (
                "x".to_owned(),
                vec![(0, "!test".to_owned()), (2, "'rank$".to_owned())]
            )
        );
        assert_eq!(words_of("%path: a"), ("a".to_owned(), Vec::new()));
        assert_eq!(words_of("%path"), (String::new(), Vec::new()));
        assert_eq!(
            words_of("plain query"),
            ("plain query".to_owned(), Vec::new())
        );
    }

    #[test]
    fn escapes_keep_plain_words() {
        assert_eq!(
            words_of("\\%path:x a"),
            ("%path:x a".to_owned(), Vec::new())
        );
        assert_eq!(
            words_of("a\\ b %text:c"),
            ("a\\ b".to_owned(), vec![(2, "c".to_owned())])
        );
    }

    #[test]
    fn an_unknown_column_matches_nothing_and_says_which_exist() {
        assert_eq!(words_of("a %foo:x"), ("unknown foo".to_owned(), Vec::new()));
        assert_eq!(
            unknown_column("%foo:x", &columns()).as_deref(),
            Some("unknown column %foo, columns: path, text")
        );
        assert_eq!(unknown_column("%path:x", &columns()), None);
        assert_eq!(unknown_column("plain", &columns()), None);
    }

    #[test]
    fn a_name_without_its_colon_is_open() {
        assert!(open_name("a %pa"));
        assert!(open_name("!%pa"));
        assert!(!open_name("a %path:x"));
        assert!(!open_name("plain"));
    }
}
