use crate::lexer::{Dialect, Kind, Token, tokens};

/// The first two words of a statement, after any `(` it starts with.
fn leading(sql: &str, dialect: Dialect) -> Vec<&str> {
    tokens(sql, dialect)
        .filter(Token::counts)
        .skip_while(|token| token.kind == Kind::Open)
        .take_while(|token| token.kind == Kind::Word)
        .take(2)
        .map(|token| &sql[token.range])
        .collect()
}

fn is(word: Option<&&str>, any: &[&str]) -> bool {
    word.is_some_and(|word| any.iter().any(|one| word.eq_ignore_ascii_case(one)))
}

/// Whether a statement begins, ends or marks a transaction itself, so
/// that none is begun for it.
#[must_use]
pub fn controls_transaction(sql: &str, dialect: Dialect) -> bool {
    match dialect {
        Dialect::Postgres => crate::action(sql) == crate::Action::Transaction,
        Dialect::Mysql => crate::mysql_action(sql) == crate::MysqlAction::Transaction,
        Dialect::Sqlite => is(
            leading(sql, dialect).first(),
            &["begin", "commit", "end", "rollback", "savepoint", "release"],
        ),
    }
}

/// Whether a statement ends the open transaction, without beginning
/// another: a commit or a rollback, not one to a savepoint.
#[must_use]
pub fn ends_transaction(sql: &str, dialect: Dialect) -> bool {
    let words = leading(sql, dialect);
    let (first, second) = (words.first(), words.get(1));
    is(first, &["commit", "end", "abort"]) || (is(first, &["rollback"]) && !is(second, &["to"]))
}

/// Whether a statement begins a transaction.
#[must_use]
pub fn begins_transaction(sql: &str, dialect: Dialect) -> bool {
    let words = leading(sql, dialect);
    let (first, second) = (words.first(), words.get(1));
    (is(first, &["begin"]) && !is(second, &["not"]))
        || (is(first, &["start"]) && is(second, &["transaction"]))
}
