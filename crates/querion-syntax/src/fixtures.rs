use crate::grammar::Grammar;

pub(crate) const SQL_POSTGRES: &str = include_str!("../tests/fixtures/sql/postgres.sql");
pub(crate) const SQL_MYSQL: &str = include_str!("../tests/fixtures/sql/mysql.sql");
pub(crate) const SQL_SQLITE: &str = include_str!("../tests/fixtures/sql/sqlite.sql");

/// The fixture of each grammar that has one.
pub(crate) const SAMPLES: [(Grammar, &str); 3] = [
    (Grammar::Sql, SQL_POSTGRES),
    (Grammar::Sql, SQL_MYSQL),
    (Grammar::Sql, SQL_SQLITE),
];

/// The byte of the `nth` occurrence of `needle` in `source` that is not
/// part of a longer word.
pub(crate) fn find(source: &str, needle: &str, nth: usize) -> usize {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let bounded = |at: usize| {
        let before = source[..at].chars().next_back();
        let after = source[at + needle.len()..].chars().next();
        (!word(needle.chars().next()) || !word(before))
            && (!word(needle.chars().next_back()) || !word(after))
    };
    source
        .match_indices(needle)
        .map(|(at, _)| at)
        .filter(|&at| bounded(at))
        .nth(nth)
        .unwrap_or_else(|| panic!("no {needle:?} #{nth}"))
}

/// A syntax whose tree was edited, not parsed again, by deleting the
/// three lone `\r`s of `LONE_CRS`, one holding a fresh parse of the text
/// after, and that text.
pub(crate) const LONE_CRS: &str = "\r\r\rcreate table t (\n    a int,\n    b text\n);\n";

pub(crate) fn edited_after_lone_crs() -> (crate::Syntax, crate::Syntax, querion_core::Rope) {
    let before = querion_core::Rope::from_str(LONE_CRS);
    let changes =
        querion_core::ChangeSet::from_edits(before.len_chars(), [querion_core::Edit::delete(0, 3)])
            .unwrap_or_else(|err| panic!("{err}"));
    let mut after = before.clone();
    changes
        .apply(&mut after)
        .unwrap_or_else(|err| panic!("{err}"));
    let parsed = |text| crate::parse(Grammar::Sql, text, None).unwrap_or_else(|| panic!("no tree"));
    let mut edited = crate::Syntax::new(Grammar::Sql);
    edited.set_tree(parsed(&before));
    edited.edit(&crate::input_edits(&changes, &before, edited.tree()));
    let mut fresh = crate::Syntax::new(Grammar::Sql);
    fresh.set_tree(parsed(&after));
    (edited, fresh, after)
}
