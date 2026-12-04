//! Schema reads, one module per engine: catalog queries with the names
//! as parameters.

pub(crate) mod mysql;
pub(crate) mod postgres;
pub(crate) mod sqlite;

use querion_db_protocol::{Catalog, Error, FromHelper, Names, Of, RunId, SchemaEntry, limited};

use crate::session::Mailbox;

/// What a schema read found.
pub(crate) enum Found {
    Entries(Vec<SchemaEntry>),
    Definition(String),
    Names(Names),
    Catalog(Catalog),
}

/// Ends `run` with what the read found or why it failed.
pub(crate) fn answer(mailbox: &Mailbox, run: RunId, found: Result<Found, Error>) {
    let message = match found {
        Ok(Found::Entries(entries)) => {
            let (entries, more) = limited(entries);
            FromHelper::Schema { run, entries, more }
        }
        Ok(Found::Definition(sql)) => FromHelper::Definition { run, sql },
        Ok(Found::Names(names)) => FromHelper::Names { run, names },
        Ok(Found::Catalog(catalog)) => FromHelper::Catalog { run, catalog },
        Err(error) => FromHelper::Failed {
            of: Of::Run(run),
            error,
        },
    };
    mailbox.end(run, &message);
}

/// `name` quoted as an identifier with `quote`, which is doubled inside.
pub(crate) fn quoted(name: &str, quote: char) -> String {
    let mut text = String::with_capacity(name.len() + 2);
    text.push(quote);
    for c in name.chars() {
        if c == quote {
            text.push(quote);
        }
        text.push(c);
    }
    text.push(quote);
    text
}

/// The trigger timing in a trigger's `CREATE` text: `before insert`.
/// Quoted names are left out, and the trigger's own name skipped.
pub(crate) fn trigger_timing(sql: &str) -> String {
    let mut plain = String::with_capacity(sql.len());
    let mut chars = sql.chars();
    while let Some(c) = chars.next() {
        let close = match c {
            '"' | '`' | '\'' => c,
            '[' => ']',
            _ => {
                plain.push(c.to_ascii_lowercase());
                continue;
            }
        };
        plain.push_str(" quoted ");
        for inside in chars.by_ref() {
            if inside == close {
                break;
            }
        }
    }
    let words: Vec<&str> = plain
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
        .filter(|word| !word.is_empty())
        .collect();
    let mut from = words
        .iter()
        .position(|word| *word == "trigger")
        .map_or(0, |at| at + 1);
    while words
        .get(from)
        .is_some_and(|word| matches!(*word, "if" | "not" | "exists"))
    {
        from += 1;
    }
    let rest = words.get(from + 1..).unwrap_or_default();
    let at = rest
        .iter()
        .position(|word| matches!(*word, "before" | "after" | "instead"));
    let timing = match at.map(|at| rest[at]) {
        Some("instead") => "instead of",
        Some(word) => word,
        None => "after",
    };
    let event = rest
        .iter()
        .skip(at.unwrap_or(0))
        .find(|word| matches!(**word, "insert" | "update" | "delete"))
        .copied()
        .unwrap_or_default();
    format!("{timing} {event}").trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_are_doubled() {
        assert_eq!(quoted("a\"b", '"'), "\"a\"\"b\"");
        assert_eq!(quoted("x`y", '`'), "`x``y`");
    }

    #[test]
    fn trigger_timing_is_read_from_its_text() {
        assert_eq!(
            trigger_timing("CREATE TRIGGER t BEFORE INSERT ON x BEGIN SELECT 1; END"),
            "before insert"
        );
        assert_eq!(
            trigger_timing("create trigger \"after\" instead of update on v begin end"),
            "instead of update"
        );
        assert_eq!(
            trigger_timing("CREATE TRIGGER t DELETE ON x BEGIN END"),
            "after delete"
        );
        assert_eq!(
            trigger_timing("CREATE TRIGGER IF NOT EXISTS before AFTER INSERT ON x BEGIN END"),
            "after insert"
        );
    }
}
