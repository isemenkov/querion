use proptest::prelude::*;
use querion_sql::{Dialect, Kind, Token, statements, tokens};

fn lexed(sql: &str, dialect: Dialect) -> Vec<(Kind, &str)> {
    tokens(sql, dialect)
        .filter(Token::counts)
        .map(|token| (token.kind, &sql[token.range]))
        .collect()
}

fn postgres(sql: &str) -> Vec<(Kind, &str)> {
    lexed(sql, Dialect::Postgres)
}

fn sqlite(sql: &str) -> Vec<(Kind, &str)> {
    lexed(sql, Dialect::Sqlite)
}

fn mysql(sql: &str) -> Vec<(Kind, &str)> {
    lexed(sql, Dialect::Mysql)
}

/// Each text is one closed token of the kind.
fn one(dialect: Dialect, kind: Kind, texts: &[&str]) {
    for text in texts {
        let got: Vec<Token> = tokens(text, dialect).collect();
        assert_eq!(
            got,
            [Token {
                kind,
                range: 0..text.len(),
                closed: true,
            }],
            "{text}"
        );
    }
}

#[test]
fn postgres_strings() {
    one(
        Dialect::Postgres,
        Kind::String,
        &[
            "''",
            "'a;b'",
            "'it''s'",
            r"'\'",
            r"E'it\'s'",
            r"e'\\'",
            "E'\\é\\''",
            "B'01'",
            "x'ff'",
            "N'a'",
            "U&'d\\0061'",
            "'a'\n'b'",
            "'a'  -- ; '\n  'b'",
            "E'a'\r 'b\\''",
            "$$a;'b$$",
            "$a$ $$ $b$ $a$",
            "$é_1$;$é_1$",
            "$$$$",
        ],
    );
    assert_eq!(
        postgres("'a' 'b'"),
        [(Kind::String, "'a'"), (Kind::String, "'b'")]
    );
    assert_eq!(
        postgres("'a' /*\n*/ 'b'"),
        [(Kind::String, "'a'"), (Kind::String, "'b'")]
    );
    assert_eq!(
        postgres("a$$b$$"),
        [(Kind::Word, "a$$b$$")],
        "a dollar belongs to the word before it"
    );
    assert_eq!(
        postgres("$1$ $a"),
        [
            (Kind::Parameter, "$1$"),
            (Kind::Other, "$"),
            (Kind::Word, "a")
        ]
    );
    assert_eq!(
        postgres("$1a$x$1a$"),
        [(Kind::Parameter, "$1a$x$1a$")],
        "a tag does not start with a digit"
    );
}

#[test]
fn postgres_names_and_comments() {
    one(
        Dialect::Postgres,
        Kind::Name,
        &["\"a;b\"", "\"a\"\"b\"", "U&\"d\\0061\"", "\"\""],
    );
    one(Dialect::Postgres, Kind::Word, &["a", "_a1$", "Größe", "e"]);
    one(
        Dialect::Postgres,
        Kind::Comment,
        &["-- a;'", "--", "/* a */", "/* /* ; */ ' */", "/**/"],
    );
    assert_eq!(postgres("--a\rb"), [(Kind::Word, "b")]);
    assert_eq!(sqlite("--a\rb"), []);
}

#[test]
fn postgres_operators() {
    for (text, parts) in [
        ("a::int", vec!["a", "::", "int"]),
        ("a:=1", vec!["a", ":=", "1"]),
        ("a[1:2]", vec!["a", "[", "1", ":", "2", "]"]),
        ("1=-1", vec!["1", "=", "-", "1"]),
        ("1@-1", vec!["1", "@-", "1"]),
        ("a?b", vec!["a", "?", "b"]),
        ("a ?| b", vec!["a", "?|", "b"]),
        ("a#>>'{}'", vec!["a", "#>>", "'{}'"]),
        ("a*--b\nc", vec!["a", "*", "c"]),
        ("a+/*b*/c", vec!["a", "+", "c"]),
        ("a=>b", vec!["a", "=>", "b"]),
        ("1..10", vec!["1", "..", "10"]),
        ("+-", vec!["+", "-"]),
        ("\\d", vec!["\\", "d"]),
    ] {
        let got: Vec<&str> = postgres(text).into_iter().map(|(_, text)| text).collect();
        assert_eq!(got, parts, "{text}");
    }
}

#[test]
fn numbers() {
    let both = [
        "0", "12", "1.5", "1.", ".5", "1e9", "1E-9", "1.5e+3", "0xFF", "1_000", "12abc", "0.5",
        "0e+5", "0_1",
    ];
    one(Dialect::Postgres, Kind::Number, &both);
    one(Dialect::Sqlite, Kind::Number, &both);
    one(Dialect::Mysql, Kind::Number, &both);
    one(Dialect::Postgres, Kind::Number, &["0b101", "0o17"]);
    one(Dialect::Postgres, Kind::Parameter, &["$1", "$12"]);
    assert_eq!(
        postgres("1e+a"),
        [
            (Kind::Number, "1e"),
            (Kind::Operator, "+"),
            (Kind::Word, "a")
        ]
    );
}

#[test]
fn sqlite_tokens() {
    one(
        Dialect::Sqlite,
        Kind::String,
        &["'a''b'", "x'00'", r"'\'", "'\n'"],
    );
    one(
        Dialect::Sqlite,
        Kind::Name,
        &["\"a\"\"b\"", "`a``b`", "[a;b'c]"],
    );
    one(
        Dialect::Sqlite,
        Kind::Parameter,
        &["?", "?12", ":a", "@a1", "$a", "#1", "$a::b"],
    );
    one(Dialect::Sqlite, Kind::Comment, &["/* /* */"]);
    let got: Vec<&str> = sqlite("a->>'$.b'!=c||d==e^1")
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    assert_eq!(
        got,
        [
            "a", "->>", "'$.b'", "!=", "c", "||", "d", "==", "e", "^", "1"
        ]
    );
    assert_eq!(
        sqlite("E'a'\n'b'"),
        [
            (Kind::Word, "E"),
            (Kind::String, "'a'"),
            (Kind::String, "'b'")
        ]
    );
    assert_eq!(sqlite(": a")[0], (Kind::Other, ":"));
    assert_eq!(sqlite(" $a::b::c"), [(Kind::Parameter, "$a::b::c")]);
}

#[test]
fn what_is_not_closed_runs_to_the_end() {
    for (dialect, sql, kind) in [
        (Dialect::Postgres, "'a;b", Kind::String),
        (Dialect::Postgres, "E'a\\", Kind::String),
        (Dialect::Postgres, "'a'\n'b", Kind::String),
        (Dialect::Postgres, "$$a", Kind::String),
        (Dialect::Postgres, "$a$ $", Kind::String),
        (Dialect::Postgres, "\"a", Kind::Name),
        (Dialect::Postgres, "/* /* */", Kind::Comment),
        (Dialect::Sqlite, "[a", Kind::Name),
        (Dialect::Sqlite, "`a", Kind::Name),
        (Dialect::Sqlite, "/* a", Kind::Comment),
        (Dialect::Mysql, r"'a\'", Kind::String),
        (Dialect::Mysql, "\"a", Kind::String),
        (Dialect::Mysql, "`a", Kind::Name),
        (Dialect::Mysql, "/* a", Kind::Comment),
    ] {
        let got: Vec<Token> = tokens(sql, dialect).collect();
        assert_eq!(
            got,
            [Token {
                kind,
                range: 0..sql.len(),
                closed: false,
            }],
            "{sql}"
        );
    }
}

#[test]
fn a_byte_order_mark_is_space() {
    for dialect in [Dialect::Postgres, Dialect::Sqlite, Dialect::Mysql] {
        assert_eq!(lexed("\u{feff}SELECT", dialect), [(Kind::Word, "SELECT")]);
    }
}

#[test]
fn mysql_strings_names_and_comments() {
    one(
        Dialect::Mysql,
        Kind::String,
        &[
            "'it''s'",
            r"'it\'s'",
            r#""a\"b""#,
            "\"a\"\"b\"",
            "'a;b'",
            r"'\\'",
            "x'ff'",
            "B'01'",
            r"N'\''",
        ],
    );
    one(Dialect::Mysql, Kind::Name, &["`a;b`", "`a``b`", "``"]);
    one(
        Dialect::Mysql,
        Kind::Comment,
        &["# a;'", "-- a;'", "--", "--\ta", "/* a */", "/*+ hint */"],
    );
    one(
        Dialect::Mysql,
        Kind::Parameter,
        &[
            "?",
            "@a",
            "@a$1",
            "@@b",
            "@@session.sql_mode",
            "@'a b'",
            "@`a`",
        ],
    );
    assert_eq!(
        mysql("--1"),
        [
            (Kind::Operator, "-"),
            (Kind::Operator, "-"),
            (Kind::Number, "1")
        ],
        "a comment needs a space after its dashes"
    );
    assert_eq!(mysql("a -- b\nc"), [(Kind::Word, "a"), (Kind::Word, "c")]);
    assert_eq!(mysql("'a' 'b'").len(), 2);
}

#[test]
fn mysql_operators() {
    for (text, parts) in [
        ("a<=>b", vec!["a", "<=>", "b"]),
        ("a->>'$.b'", vec!["a", "->>", "'$.b'"]),
        ("@a:=1", vec!["@a", ":=", "1"]),
        ("a&&b||c", vec!["a", "&&", "b", "||", "c"]),
        ("1=-1", vec!["1", "=", "-", "1"]),
        ("a!=b", vec!["a", "!=", "b"]),
        ("0x1F", vec!["0x1F"]),
        ("0b101", vec!["0b101"]),
    ] {
        let got: Vec<&str> = mysql(text).into_iter().map(|(_, text)| text).collect();
        assert_eq!(got, parts, "{text}");
    }
    assert_eq!(
        mysql("a:b.c"),
        [
            (Kind::Word, "a"),
            (Kind::Other, ":"),
            (Kind::Word, "b"),
            (Kind::Other, "."),
            (Kind::Word, "c")
        ]
    );
}

#[test]
fn mysql_executable_comments_hold_sql() {
    assert_eq!(
        mysql("/*!50003 CREATE */ /*M!100100 a */ /*!b*/"),
        [
            (Kind::Executable, "/*!50003"),
            (Kind::Word, "CREATE"),
            (Kind::Executable, "*/"),
            (Kind::Executable, "/*M!100100"),
            (Kind::Word, "a"),
            (Kind::Executable, "*/"),
            (Kind::Executable, "/*!"),
            (Kind::Word, "b"),
            (Kind::Executable, "*/"),
        ]
    );
    assert_eq!(
        mysql("/*!40101 SET a = ';' */;"),
        [
            (Kind::Executable, "/*!40101"),
            (Kind::Word, "SET"),
            (Kind::Word, "a"),
            (Kind::Operator, "="),
            (Kind::String, "';'"),
            (Kind::Executable, "*/"),
            (Kind::Semicolon, ";"),
        ]
    );
    assert_eq!(
        mysql("/*! a /*! b */ c */"),
        [
            (Kind::Executable, "/*!"),
            (Kind::Word, "a"),
            (Kind::Word, "c"),
            (Kind::Executable, "*/"),
        ],
        "a comment in an executable one does not nest"
    );
    assert_eq!(
        mysql("a */"),
        [
            (Kind::Word, "a"),
            (Kind::Operator, "*"),
            (Kind::Operator, "/")
        ]
    );
}

#[test]
fn mysql_delimiter_is_a_command_of_the_client() {
    let sql = "DELIMITER //\nSELECT 1; SELECT 2//\n delimiter ;\nSELECT 3;";
    assert_eq!(
        mysql(sql),
        [
            (Kind::Command, "DELIMITER //"),
            (Kind::Word, "SELECT"),
            (Kind::Number, "1"),
            (Kind::Other, ";"),
            (Kind::Word, "SELECT"),
            (Kind::Number, "2"),
            (Kind::Semicolon, "//"),
            (Kind::Command, "delimiter ;"),
            (Kind::Word, "SELECT"),
            (Kind::Number, "3"),
            (Kind::Semicolon, ";"),
        ]
    );
    for plain in [
        "SELECT 1 DELIMITER //",
        "SELECT 1;DELIMITER //",
        "SELECT 1\nDELIMITER //",
        "DELIMITER\n//",
        "DELIMITER ",
        "`DELIMITER` //",
        "delimiters //",
    ] {
        let kinds: Vec<Kind> = mysql(plain).into_iter().map(|(kind, _)| kind).collect();
        assert!(!kinds.contains(&Kind::Command), "{plain}");
    }
    assert_eq!(
        mysql("DELIMITER $$ and the rest\r\nSELECT 'a$$' $$"),
        [
            (Kind::Command, "DELIMITER $$ and the rest\r"),
            (Kind::Word, "SELECT"),
            (Kind::String, "'a$$'"),
            (Kind::Semicolon, "$$"),
        ]
    );
    assert_eq!(
        lexed("DELIMITER //", Dialect::Postgres)[0],
        (Kind::Word, "DELIMITER")
    );
}

pub(crate) fn dialect() -> impl Strategy<Value = Dialect> {
    prop_oneof![
        Just(Dialect::Postgres),
        Just(Dialect::Sqlite),
        Just(Dialect::Mysql)
    ]
}

/// Text of the pieces that matter, in any order.
pub(crate) fn text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        any::<char>().prop_map(String::from),
        proptest::sample::select(vec![
            "'",
            "''",
            "\"",
            "`",
            "[",
            "]",
            "$",
            "$$",
            "$a$",
            "E'",
            "U&'",
            "U&\"",
            "x'",
            "\\",
            "--",
            "/*",
            "*/",
            "\n",
            "\r",
            " ",
            ";",
            "(",
            ")",
            ":",
            "::",
            ".",
            "..",
            "1",
            "1e",
            "+",
            "-",
            "@",
            "?",
            "a",
            "é",
            "\u{feff}",
            "CREATE ",
            "OR ",
            "REPLACE ",
            "FUNCTION ",
            "TRIGGER ",
            "TEMP ",
            "BEGIN ",
            "CASE ",
            "END",
            "EXPLAIN ",
            "SELECT ",
            "INTO ",
            "#",
            "-- ",
            "/*!",
            "/*!50003 ",
            "/*M!",
            "DELIMITER ",
            "//",
            "@@",
        ])
        .prop_map(str::to_owned),
    ];
    proptest::collection::vec(piece, 0..60).prop_map(|pieces| pieces.concat())
}

proptest! {
    #[test]
    fn tokens_cover_the_text_in_order(sql in text(), dialect in dialect()) {
        let mut at = 0;
        for token in tokens(&sql, dialect) {
            prop_assert_eq!(token.range.start, at);
            prop_assert!(token.range.end > at);
            prop_assert!(sql.is_char_boundary(token.range.end));
            at = token.range.end;
            prop_assert!(token.closed || at == sql.len());
        }
        prop_assert_eq!(at, sql.len());
    }

    #[test]
    fn statements_are_in_order_and_hold_every_token(sql in text(), dialect in dialect()) {
        let found = statements(&sql, dialect);
        let mut at = 0;
        for statement in &found {
            prop_assert!(statement.range.start >= at);
            prop_assert!(statement.range.end > statement.range.start);
            at = statement.range.end;
            if let Some(keyword) = &statement.keyword {
                prop_assert!(statement.range.start <= keyword.start);
                prop_assert!(keyword.end <= statement.range.end);
            }
        }
        for token in tokens(&sql, dialect).filter(Token::counts) {
            let inside = found.iter().any(|statement| {
                statement.range.start <= token.range.start
                    && token.range.end <= statement.range.end
            });
            prop_assert!(inside || matches!(token.kind, Kind::Semicolon | Kind::Command));
        }
    }

    #[test]
    fn statements_joined_are_the_same_statements(sql in text(), dialect in dialect()) {
        let texts = |sql: &str| -> Vec<String> {
            statements(sql, dialect)
                .into_iter()
                .map(|statement| sql[statement.range].to_owned())
                .collect()
        };
        // Joined, the statements lose the delimiters `DELIMITER` set.
        prop_assume!(
            dialect != Dialect::Mysql || !sql.to_ascii_lowercase().contains("delimiter")
        );
        let once = texts(&sql);
        // MySQL's `--` before space or the end is a comment, so the
        // semicolon follows right after a statement, and the last one ends
        // otherwise.
        let joined = if dialect == Dialect::Mysql {
            prop_assume!(!once.last().is_some_and(|last| last.ends_with("--")));
            once.join(";\n")
        } else {
            once.join("\n;\n")
        };
        // A byte order mark counts as space at the start alone.
        prop_assert_eq!(texts(&format!("\n{joined}")), once);
    }
}
