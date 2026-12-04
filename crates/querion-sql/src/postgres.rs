use crate::lexer::{Dialect, Kind, Token, tokens};

/// What a PostgreSQL statement is, as far as its words tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// A query a cursor can be declared for.
    Query,
    /// Begins or ends a transaction or a savepoint.
    Transaction,
    /// Sends or takes data besides its result.
    Copy,
    /// Forgets every prepared statement.
    Deallocate,
    Other,
}

#[must_use]
pub fn action(sql: &str) -> Action {
    let mut words = tokens(sql, Dialect::Postgres)
        .filter(Token::counts)
        .skip_while(|token| token.kind == Kind::Open)
        .map(|token| (token.kind, &sql[token.range]));
    let Some((Kind::Word, first)) = words.next() else {
        return Action::Other;
    };
    let mut words = words.map(|(kind, text)| (kind == Kind::Word).then_some(text));
    let is = |word: &str, any: &[&str]| any.iter().any(|one| word.eq_ignore_ascii_case(one));
    if is(
        first,
        &[
            "begin",
            "start",
            "commit",
            "end",
            "rollback",
            "abort",
            "savepoint",
            "release",
        ],
    ) {
        return Action::Transaction;
    }
    let second = words.next().flatten();
    let third = words.next().flatten();
    let has = |word: Option<&str>, what: &str| word.is_some_and(|word| is(word, &[what]));
    if is(first, &["prepare"]) && has(second, "transaction") {
        return Action::Transaction;
    }
    if is(first, &["copy"]) {
        return Action::Copy;
    }
    if is(first, &["deallocate"])
        && (has(second, "all") || (has(second, "prepare") && has(third, "all")))
    {
        return Action::Deallocate;
    }
    if is(first, &["discard"]) {
        return if has(second, "all") {
            Action::Deallocate
        } else {
            Action::Other
        };
    }
    if is(first, &["values", "table", "select", "with"]) && !changes_data(sql) {
        Action::Query
    } else {
        Action::Other
    }
}

/// Whether a word of a query makes it more than one: `INTO` a new table,
/// or a part that changes rows. A column may be named as the latter, so
/// this errs to true.
fn changes_data(sql: &str) -> bool {
    let mut before = "";
    tokens(sql, Dialect::Postgres)
        .filter(|token| token.kind == Kind::Word)
        .any(|token| {
            let word = &sql[token.range];
            let is = |what: &str| word.eq_ignore_ascii_case(what);
            let locks = before.eq_ignore_ascii_case("for") || before.eq_ignore_ascii_case("key");
            before = word;
            is("into") || is("insert") || is("delete") || is("merge") || (is("update") && !locks)
        })
}
