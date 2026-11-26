use crate::lexer::{Dialect, Kind, Token, tokens};

/// What a MySQL statement is, as far as its words tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MysqlAction {
    /// Begins or ends a transaction, or commits as it locks tables.
    Transaction,
    /// Sets how transactions are begun and ended.
    Mode,
    /// Starts with an executable comment, which the server may read as
    /// anything.
    Executable,
    Other,
}

/// The variables that change how transactions begin and end.
const MODES: [&str; 4] = [
    "autocommit",
    "completion_type",
    "transaction_read_only",
    "tx_read_only",
];

#[must_use]
pub fn mysql_action(sql: &str) -> MysqlAction {
    let counted: Vec<Token> = tokens(sql, Dialect::Mysql).filter(Token::counts).collect();
    if counted
        .first()
        .is_some_and(|token| token.kind == Kind::Executable)
    {
        return MysqlAction::Executable;
    }
    let words: Vec<(&str, usize)> = counted
        .iter()
        .skip_while(|token| token.kind == Kind::Open)
        .filter(|token| matches!(token.kind, Kind::Word | Kind::Name | Kind::Parameter))
        .map(|token| (name(&sql[token.range.clone()]), token.range.end))
        .collect();
    let is = |at: usize, any: &[&str]| {
        words
            .get(at)
            .is_some_and(|(word, _)| any.iter().any(|one| word.eq_ignore_ascii_case(one)))
    };
    if is(
        0,
        &[
            "begin",
            "start",
            "commit",
            "rollback",
            "savepoint",
            "release",
            "xa",
            "lock",
            "unlock",
        ],
    ) {
        return MysqlAction::Transaction;
    }
    if !is(0, &["set"]) {
        return MysqlAction::Other;
    }
    if is(1, &["statement"]) {
        // MariaDB's `SET STATEMENT … FOR <statement>`.
        let statement = (2..words.len()).find(|&at| is(at, &["for"]));
        return match statement {
            _ if (2..words.len()).any(|at| is(at, &MODES)) => MysqlAction::Mode,
            Some(at) => mysql_action(&sql[words[at].1..]),
            None => MysqlAction::Other,
        };
    }
    let scoped = usize::from(is(
        1,
        &["global", "session", "local", "persist", "persist_only"],
    ));
    if is(1 + scoped, &["transaction"]) || (1..words.len()).any(|at| is(at, &MODES)) {
        MysqlAction::Mode
    } else {
        MysqlAction::Other
    }
}

/// A name without its quotes, a variable without its `@`s and scope.
fn name(text: &str) -> &str {
    let text = text.trim_start_matches('@');
    let text = text.rsplit('.').next().unwrap_or(text);
    text.trim_matches(['`', '\'', '"'])
}
