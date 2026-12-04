use crate::lexer::{Dialect, Kind, Token, tokens};

/// What a MySQL statement is, as far as its words tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MysqlAction {
    /// Begins or ends a transaction, or commits as it locks tables.
    Transaction,
    /// Sets how transactions are begun: their isolation or whether they
    /// are read-only.
    Mode,
    /// Sets whether statements commit by themselves, or what a commit
    /// does after.
    Autocommit,
    /// Starts with an executable comment, which the server may read as
    /// anything.
    Executable,
    Other,
}

/// The variables that change how transactions begin.
const MODES: [&str; 2] = ["transaction_read_only", "tx_read_only"];
/// The variables that change how transactions end.
const ENDINGS: [&str; 2] = ["autocommit", "completion_type"];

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
    let sets = |any: &[&str]| (1..words.len()).any(|at| is(at, any));
    if is(1, &["statement"]) {
        // MariaDB's `SET STATEMENT … FOR <statement>`.
        let statement = (2..words.len()).find(|&at| is(at, &["for"]));
        return match statement {
            _ if sets(&ENDINGS) => MysqlAction::Autocommit,
            _ if sets(&MODES) => MysqlAction::Mode,
            Some(at) => mysql_action(&sql[words[at].1..]),
            None => MysqlAction::Other,
        };
    }
    let scoped = usize::from(is(
        1,
        &["global", "session", "local", "persist", "persist_only"],
    ));
    if sets(&ENDINGS) {
        MysqlAction::Autocommit
    } else if is(1 + scoped, &["transaction"]) || sets(&MODES) {
        MysqlAction::Mode
    } else {
        MysqlAction::Other
    }
}

/// Whether a MySQL statement commits the open transaction before it
/// runs, as the server's list of implicit commits has it.
#[must_use]
pub fn mysql_commits(sql: &str) -> bool {
    let words: Vec<&str> = tokens(sql, Dialect::Mysql)
        .filter(Token::counts)
        .skip_while(|token| token.kind == Kind::Open)
        .filter(|token| token.kind == Kind::Word)
        .take(2)
        .map(|token| &sql[token.range])
        .collect();
    let is = |at: usize, any: &[&str]| {
        words
            .get(at)
            .is_some_and(|word| any.iter().any(|one| word.eq_ignore_ascii_case(one)))
    };
    if is(
        0,
        &[
            "alter",
            "rename",
            "truncate",
            "install",
            "uninstall",
            "grant",
            "revoke",
            "flush",
            "analyze",
            "cache",
            "check",
            "optimize",
            "repair",
            "change",
            "begin",
        ],
    ) {
        return true;
    }
    if is(0, &["create", "drop"]) {
        return !is(1, &["temporary"]);
    }
    if is(0, &["start"]) {
        return is(1, &["transaction", "replica", "slave", "group_replication"]);
    }
    if is(0, &["stop"]) {
        return is(1, &["replica", "slave", "group_replication"]);
    }
    if is(0, &["lock", "unlock"]) {
        return is(1, &["table", "tables"]);
    }
    if is(0, &["load"]) {
        return is(1, &["index"]);
    }
    if is(0, &["reset"]) {
        return !is(1, &["persist"]);
    }
    is(0, &["set"]) && is(1, &["password"])
}

/// A name without its quotes, a variable without its `@`s and scope.
fn name(text: &str) -> &str {
    let text = text.trim_start_matches('@');
    let text = text.rsplit('.').next().unwrap_or(text);
    text.trim_matches(['`', '\'', '"'])
}
