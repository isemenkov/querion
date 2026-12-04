//! The bounds of tokens against `sqlparser`'s, on SQL both take.

use proptest::prelude::*;
use querion_sql::{Dialect, Kind, Token, tokens};
use sqlparser::dialect::{MySqlDialect, PostgreSqlDialect, SQLiteDialect};
use sqlparser::tokenizer::{Location, Token as Parsed, Tokenizer};

fn select(values: &[&'static str]) -> impl Strategy<Value = String> + use<> {
    proptest::sample::select(values.to_vec()).prop_map(str::to_owned)
}

/// Comments stand after a space: `sqlparser` reads one right after an
/// operator as part of it.
fn space() -> impl Strategy<Value = String> {
    select(&[" ", "\n", "\t ", " /* a ; ' */ ", " -- b ' ;\n", "\r\n"])
}

fn sql(values: &[&'static str], operators: &[&'static str]) -> impl Strategy<Value = String> {
    let value = prop_oneof![
        select(values),
        "[a-z_][a-z0-9_]{0,6}",
        "'[a-zé ;\"$/*-]{0,6}'",
        "\"[a-zé ;'$/*-]{1,6}\"",
    ];
    proptest::collection::vec((value, space(), select(operators), space()), 0..20).prop_map(
        |parts| {
            parts
                .into_iter()
                .flat_map(|(value, a, operator, b)| [value, a, operator, b])
                .collect()
        },
    )
}

fn offset(sql: &str, at: Location) -> usize {
    let line = usize::try_from(at.line).unwrap_or(0);
    let column = usize::try_from(at.column).unwrap_or(0);
    let start: usize = sql.split_inclusive('\n').take(line - 1).map(str::len).sum();
    let chars = sql[start..].chars().take(column - 1);
    start + chars.map(char::len_utf8).sum::<usize>()
}

/// Its tokens' bounds, space and comments apart.
fn theirs(sql: &str, dialect: Dialect) -> Vec<(usize, usize)> {
    let postgres = PostgreSqlDialect {};
    let sqlite = SQLiteDialect {};
    let mysql = MySqlDialect {};
    let dialect: &dyn sqlparser::dialect::Dialect = match dialect {
        Dialect::Postgres => &postgres,
        Dialect::Sqlite => &sqlite,
        Dialect::Mysql => &mysql,
    };
    Tokenizer::new(dialect, sql)
        .tokenize_with_location()
        .unwrap_or_else(|err| panic!("{err}: {sql}"))
        .into_iter()
        .filter(|token| !matches!(token.token, Parsed::Whitespace(_)))
        .map(|token| {
            let span = token.span;
            (offset(sql, span.start), offset(sql, span.end))
        })
        .collect()
}

fn ours(sql: &str, dialect: Dialect) -> Vec<(usize, usize)> {
    tokens(sql, dialect)
        .filter(Token::counts)
        .map(|token| {
            assert!(token.closed, "{sql}");
            (token.range.start, token.range.end)
        })
        .collect()
}

const OPERATORS: [&str; 15] = [
    "=", "<>", "<=", ">=", "<", ">", "+", "-", "*", "/", "%", "||", ",", "(", ")",
];

proptest! {
    #[test]
    fn postgres_agrees(
        sql in sql(
            &["E'a\\'b;'", "$$a;'$$", "$a$ $$ ; $a$", "U&'a'", "x'ff'", "1", "1.5", "2e3", "$1", "''''"],
            &[OPERATORS.as_slice(), &["::", "->", "->>", "#>", "@>", "~*", ";", "[", "]"]].concat(),
        )
    ) {
        prop_assert_eq!(ours(&sql, Dialect::Postgres), theirs(&sql, Dialect::Postgres));
    }

    #[test]
    fn sqlite_agrees(
        sql in sql(
            &["x'ff'", "`a;``b`", "[a;b]", "1", "1.5", "2e3", "?1", "''''"],
            &[OPERATORS.as_slice(), &["->", "->>", "==", "!=", "<<", ";"]].concat(),
        )
    ) {
        prop_assert_eq!(ours(&sql, Dialect::Sqlite), theirs(&sql, Dialect::Sqlite));
    }

    #[test]
    fn mysql_agrees(
        sql in sql(
            &[r"'a\'b;'", r#""a\"b""#, "`a;``b`", "x'ff'", "1", "1.5", "2e3", "?", "''''", "@a", "@@b"],
            &[OPERATORS.as_slice(), &["->", "->>", "!=", "<<", "<=>", ":=", "&&", ";"]].concat(),
        )
    ) {
        prop_assert_eq!(ours(&sql, Dialect::Mysql), theirs(&sql, Dialect::Mysql));
    }
}

#[test]
fn the_oracle_is_asked() {
    let sql = "SELECT 'é', \"b\"\n FROM t -- c";
    let kinds: Vec<Kind> = tokens(sql, Dialect::Postgres)
        .filter(Token::counts)
        .map(|token| token.kind)
        .collect();
    assert_eq!(kinds.len(), 6);
    assert_eq!(theirs(sql, Dialect::Postgres), ours(sql, Dialect::Postgres));
}
