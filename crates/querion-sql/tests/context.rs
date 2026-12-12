use std::fmt::Write as _;

use proptest::prelude::*;
use querion_sql::{
    Context, Dialect, Output, Place, Relation, Source, context, quote_name, same_name,
};

use crate::lexer::text;

/// The context at the `|` of `marked`, which is taken out.
fn at(marked: &str, dialect: Dialect) -> Context {
    let cursor = marked
        .find('|')
        .unwrap_or_else(|| panic!("no cursor in {marked}"));
    let sql = marked.replacen('|', "", 1);
    context(&sql, dialect, cursor)
}

fn pg(marked: &str) -> Context {
    at(marked, Dialect::Postgres)
}

fn place(marked: &str) -> Place {
    pg(marked).place
}

/// Each source as `alias=name` or `name`, with its depth when not 0.
fn sources(context: &Context) -> Vec<String> {
    context
        .sources
        .iter()
        .map(|source| {
            let name = match &source.relation {
                Relation::Table(parts) => parts.join("."),
                Relation::Derived { name, .. } => format!("({})", name.as_deref().unwrap_or("")),
            };
            let mut text = match &source.alias {
                Some(alias) => format!("{alias}={name}"),
                None => name,
            };
            if source.depth > 0 {
                write!(text, "@{}", source.depth).ok();
            }
            text
        })
        .collect()
}

fn derived(source: &Source) -> Vec<Output> {
    match &source.relation {
        Relation::Derived { columns, .. } => columns.clone(),
        Relation::Table(_) => Vec::new(),
    }
}

fn expr() -> Place {
    Place::Expression { join: None }
}

fn member(qualifier: &[&str], table: bool) -> Place {
    Place::Member {
        qualifier: qualifier.iter().map(|&part| part.to_owned()).collect(),
        table,
    }
}

fn name(name: &str) -> Output {
    Output::Name(name.to_owned())
}

#[test]
fn every_clause_has_its_place() {
    assert_eq!(place("|"), Place::Keyword);
    assert_eq!(place("SEL|"), Place::Keyword);
    assert_eq!(place("SELECT |"), expr());
    assert_eq!(place("SELECT a, |"), expr());
    assert_eq!(place("SELECT a FROM |"), Place::Table);
    assert_eq!(place("SELECT a FROM t|"), Place::Table);
    assert_eq!(place("SELECT a FROM t, |"), Place::Table);
    assert_eq!(place("SELECT a FROM t |"), Place::Keyword);
    assert_eq!(place("SELECT a FROM t x |"), Place::Keyword);
    assert_eq!(place("SELECT a FROM t AS |"), Place::Nothing);
    assert_eq!(place("SELECT a AS |"), Place::Nothing);
    assert_eq!(place("SELECT a FROM t JOIN |"), Place::Table);
    assert_eq!(place("SELECT a FROM t LEFT OUTER JOIN |"), Place::Table);
    assert_eq!(place("SELECT a FROM t WHERE |"), expr());
    assert_eq!(place("SELECT a FROM t WHERE a = 1 AND |"), expr());
    assert_eq!(place("SELECT a FROM t GROUP BY |"), expr());
    assert_eq!(place("SELECT a FROM t ORDER BY a, |"), expr());
    assert_eq!(place("INSERT INTO |"), Place::Table);
    assert_eq!(place("INSERT INTO t VALUES (|"), expr());
    assert_eq!(place("UPDATE |"), Place::Table);
    assert_eq!(place("UPDATE t SET |"), expr());
    assert_eq!(place("DELETE FROM |"), Place::Table);
    assert_eq!(place("DELETE FROM t USING |"), Place::Table);
    assert_eq!(place("TRUNCATE |"), Place::Table);
    assert_eq!(place("TABLE |"), Place::Table);
    assert_eq!(place("CREATE INDEX i ON |"), Place::Table);
    assert_eq!(place("SELECT a FROM t WHERE a IS DISTINCT FROM |"), expr());
    assert_eq!(place("SELECT extract(year FROM |"), expr());
    assert_eq!(place("SELECT 1; |"), Place::Keyword);
    assert_eq!(place("SELECT 1 |; SELECT 2"), expr());
}

#[test]
fn a_dot_asks_for_the_members_of_what_is_before_it() {
    assert_eq!(place("SELECT u.| FROM users u"), member(&["u"], false));
    assert_eq!(place("SELECT u.na| FROM users u"), member(&["u"], false));
    assert_eq!(place("SELECT s.t.| FROM s.t"), member(&["s", "t"], false));
    assert_eq!(place("SELECT * FROM public.|"), member(&["public"], true));
    assert_eq!(
        place("SELECT * FROM \"My Schema\".|"),
        member(&["My Schema"], true)
    );
    assert_eq!(place("SELECT (a).| FROM t"), Place::Nothing);
    assert_eq!(place("SELECT U.| FROM users u"), member(&["u"], false));
    assert_eq!(
        at("SELECT U.| FROM users u", Dialect::Mysql).place,
        member(&["U"], false)
    );
}

#[test]
fn strings_comments_and_numbers_offer_nothing() {
    for marked in [
        "SELECT 'a|'",
        "SELECT 'a|",
        "SELECT a -- b|",
        "SELECT a -- b\n, /* c| */",
        "SELECT a /* c|",
        "SELECT 12|",
        "SELECT $1|",
        "SELECT \"a|",
        "SELECT \"a|b\"",
        "SELECT $$ a|",
    ] {
        assert_eq!(place(marked), Place::Nothing, "{marked}");
    }
    assert_eq!(at("SELECT a # b|", Dialect::Mysql).place, Place::Nothing);
    assert_eq!(at("SELECT `a|", Dialect::Mysql).place, Place::Nothing);
    assert_eq!(place("SELECT 'a' |"), expr());
    assert_eq!(place("SELECT a /* b */ |"), expr());
    assert_eq!(place("SELECT a -- b\n|"), expr());
}

#[test]
fn the_word_runs_to_the_cursor() {
    let context = pg("SELECT na|me FROM t");
    assert_eq!(context.word, 7..9);
    assert_eq!(pg("SELECT |").word, 7..7);
    assert_eq!(pg("SELECT a.|").word, 9..9);
}

#[test]
fn aliases_name_their_tables() {
    let context = pg("SELECT | FROM users u JOIN orders AS o ON true, \"Line Items\" li");
    assert_eq!(sources(&context), ["u=users", "o=orders", "li=Line Items"]);
    assert_eq!(context.sources[0].name(), Some("u"));
    let context = pg("SELECT | FROM public.users, s.t");
    assert_eq!(sources(&context), ["public.users", "s.t"]);
    assert_eq!(context.sources[1].name(), Some("t"));
    assert_eq!(sources(&pg("UPDATE users u SET |")), ["u=users"]);
    assert_eq!(sources(&pg("DELETE FROM users WHERE |")), ["users"]);
    assert_eq!(sources(&pg("SELECT | FROM Users U")), ["u=users"]);
    assert_eq!(
        sources(&at("SELECT | FROM Users U", Dialect::Sqlite)),
        ["U=Users"]
    );
    assert_eq!(
        sources(&at("SELECT | FROM `my db`.`my table` m", Dialect::Mysql)),
        ["m=my db.my table"]
    );
    assert_eq!(
        sources(&at("SELECT | FROM [a b] c", Dialect::Sqlite)),
        ["c=a b"]
    );
    assert_eq!(sources(&pg("SELECT | FROM a NATURAL JOIN b")), ["a", "b"]);
    assert_eq!(
        sources(&at(
            "SELECT | FROM a FORCE INDEX (i) JOIN b",
            Dialect::Mysql
        )),
        ["a", "b"]
    );
}

#[test]
fn an_unfinished_statement_gives_what_is_there() {
    assert_eq!(sources(&pg("SELECT | FROM users u JOIN")), ["u=users"]);
    assert_eq!(
        sources(&pg("SELECT | FROM users u JOIN orders o ON")),
        ["u=users", "o=orders"]
    );
    assert_eq!(
        sources(&pg("SELECT u.| FROM users u WHERE (a")),
        ["u=users"]
    );
    assert_eq!(
        sources(&pg("SELECT a FROM t WHERE x IN (SELECT |")),
        ["t@1"]
    );
}

#[test]
fn an_on_right_after_a_join_names_the_joined_table() {
    assert_eq!(
        place("SELECT * FROM users u JOIN orders o ON |"),
        Place::Expression { join: Some(1) }
    );
    assert_eq!(
        place("SELECT * FROM a, b JOIN c ON |"),
        Place::Expression { join: Some(2) }
    );
    assert_eq!(
        place("SELECT * FROM users u JOIN orders o ON o.id = u.id AND |"),
        expr()
    );
    assert_eq!(place("SELECT * FROM a JOIN b USING (|"), expr());
}

#[test]
fn an_insert_column_list_knows_what_is_listed() {
    assert_eq!(
        place("INSERT INTO users (|"),
        Place::Columns {
            table: 0,
            listed: Vec::new()
        }
    );
    assert_eq!(
        place("INSERT INTO users (name, \"Email\", |) VALUES (1, 2)"),
        Place::Columns {
            table: 0,
            listed: vec!["name".to_owned(), "Email".to_owned()]
        }
    );
    assert_eq!(
        place("INSERT INTO s.users(id, na|"),
        Place::Columns {
            table: 0,
            listed: vec!["id".to_owned()]
        }
    );
    assert_eq!(
        place("WITH x AS (SELECT 1) INSERT INTO t AS a (|"),
        Place::Columns {
            table: 0,
            listed: Vec::new()
        }
    );
    assert_eq!(place("INSERT INTO users (a) VALUES (|"), expr());
}

#[test]
fn nested_queries_see_their_own_tables_first_then_the_outer_ones() {
    let context = pg("SELECT * FROM a WHERE EXISTS (SELECT 1 FROM b WHERE b.x = | )");
    assert_eq!(sources(&context), ["b", "a@1"]);
    assert_eq!(context.place, expr());
    let context = pg("SELECT (SELECT | FROM c) FROM a x");
    assert_eq!(sources(&context), ["c", "x=a@1"]);
    let context = pg("SELECT | FROM a WHERE EXISTS (SELECT 1 FROM b)");
    assert_eq!(sources(&context), ["a"]);
    let context = pg("SELECT * FROM a WHERE x IN (SELECT y FROM b WHERE z IN (SELECT | FROM c))");
    assert_eq!(sources(&context), ["c", "b@1", "a@2"]);
}

#[test]
fn subqueries_give_their_plain_columns() {
    let context =
        pg("SELECT | FROM (SELECT a, t.b, c + 1 AS d, count(*) n, c + 1, *, t.* FROM t) s");
    assert_eq!(sources(&context), ["s=()"]);
    assert_eq!(
        derived(&context.sources[0]),
        [
            name("a"),
            name("b"),
            name("d"),
            name("n"),
            Output::All(None),
            Output::All(Some("t".to_owned()))
        ]
    );
    let Relation::Derived { sources: inner, .. } = &context.sources[0].relation else {
        panic!("not derived");
    };
    assert_eq!(inner.len(), 1);
    let context = pg("SELECT | FROM (SELECT DISTINCT a, CASE WHEN x THEN 1 END FROM t) AS s(p, q)");
    assert_eq!(derived(&context.sources[0]), [name("p"), name("q")]);
    let context = pg("SELECT | FROM (SELECT a FROM t UNION SELECT b FROM u) s");
    assert_eq!(derived(&context.sources[0]), [name("a")]);
    assert_eq!(place("SELECT * FROM (|"), Place::Table);
    assert_eq!(sources(&pg("SELECT * FROM a, (SELECT | FROM b) s")), ["b"]);
    assert_eq!(
        sources(&pg("SELECT * FROM a, LATERAL (SELECT | FROM b) s")),
        ["b", "a@1"]
    );
    assert_eq!(place("SELECT * FROM (SELECT | FROM t) s"), expr());
}

#[test]
fn ctes_are_sources_with_their_columns() {
    let context =
        pg("WITH a AS (SELECT x, y FROM t), b (p) AS (SELECT 1) SELECT | FROM a JOIN b ON true");
    assert_eq!(sources(&context), ["(a)", "(b)"]);
    assert_eq!(derived(&context.sources[0]), [name("x"), name("y")]);
    assert_eq!(derived(&context.sources[1]), [name("p")]);
    assert_eq!(context.ctes, ["a", "b"]);
    assert_eq!(context.sources[0].name(), Some("a"));
    let context = pg("WITH RECURSIVE a AS MATERIALIZED (SELECT 1 AS z) SELECT * FROM |");
    assert_eq!(context.place, Place::Table);
    assert_eq!(context.ctes, ["a"]);
    let context = pg("WITH RECURSIVE a AS (SELECT | FROM t) SELECT * FROM a");
    assert_eq!(sources(&context), ["t"]);
    assert_eq!(context.ctes, ["a"]);
    assert_eq!(place("WITH |"), Place::Nothing);
    assert_eq!(place("WITH a |"), Place::Keyword);
    assert_eq!(place("WITH a (|"), Place::Nothing);
    let context = pg("WITH a AS (SELECT 1 x) SELECT | FROM \"A\"");
    assert_eq!(sources(&context), ["A"]);
}

#[test]
fn unions_read_each_branch() {
    let context = pg("SELECT a FROM t UNION ALL SELECT | FROM u");
    assert_eq!(sources(&context), ["t", "u"]);
}

#[test]
fn names_compare_and_quote_as_the_engine_does() {
    assert!(same_name(Dialect::Postgres, "users", "users"));
    assert!(!same_name(Dialect::Postgres, "users", "Users"));
    assert!(same_name(Dialect::Mysql, "users", "Users"));
    assert!(same_name(Dialect::Sqlite, "USERS", "users"));
    assert_eq!(quote_name("users", Dialect::Postgres, false), "users");
    assert_eq!(quote_name("Users", Dialect::Postgres, false), "\"Users\"");
    assert_eq!(quote_name("user", Dialect::Postgres, true), "\"user\"");
    assert_eq!(quote_name("a\"b", Dialect::Postgres, false), "\"a\"\"b\"");
    assert_eq!(quote_name("Users", Dialect::Mysql, false), "Users");
    assert_eq!(quote_name("my`t", Dialect::Mysql, false), "`my``t`");
    assert_eq!(quote_name("1st", Dialect::Sqlite, false), "\"1st\"");
    assert_eq!(quote_name("", Dialect::Sqlite, false), "\"\"");
}

#[test]
fn mysql_and_sqlite_read_the_same_clauses() {
    for dialect in [Dialect::Mysql, Dialect::Sqlite] {
        assert_eq!(at("SELECT | FROM t", dialect).place, expr());
        assert_eq!(at("SELECT * FROM |", dialect).place, Place::Table);
        assert_eq!(
            sources(&at("SELECT | FROM t a JOIN u b ON a.x = b.x", dialect)),
            ["a=t", "b=u"]
        );
    }
    assert_eq!(
        at("DELIMITER //\nSELECT * FROM |//", Dialect::Mysql).place,
        Place::Table
    );
    assert_eq!(at("SELECT 1// SELECT |", Dialect::Mysql).place, expr());
}

fn ctes(context: &Context) -> Vec<&str> {
    context.ctes.iter().map(String::as_str).collect()
}

fn columns(listed: &[&str]) -> Place {
    Place::Columns {
        table: 0,
        listed: listed.iter().map(|&name| name.to_owned()).collect(),
    }
}

#[test]
fn distinct_on_stays_in_the_select_list() {
    assert_eq!(place("SELECT DISTINCT ON (a) b, | FROM t"), expr());
    let context =
        pg("SELECT | FROM (SELECT DISTINCT ON (x) t.a, b + c, CASE WHEN y THEN 1 END FROM t) s");
    assert_eq!(sources(&context), ["s=()"]);
    assert_eq!(derived(&context.sources[0]), [name("a")]);
    let Relation::Derived { sources: inner, .. } = &context.sources[0].relation else {
        panic!("not derived");
    };
    assert_eq!(inner.len(), 1);
    assert_eq!(
        place("SELECT * FROM a JOIN b ON a.x IS DISTINCT FROM |"),
        expr()
    );
}

#[test]
fn explain_reads_the_statement_it_explains() {
    let context = pg("EXPLAIN WITH a AS (SELECT 1 x) SELECT | FROM a");
    assert_eq!(sources(&context), ["(a)"]);
    assert_eq!(ctes(&context), ["a"]);
    let context = pg("EXPLAIN (ANALYZE, VERBOSE) WITH a AS (SELECT 1 x) SELECT | FROM a");
    assert_eq!(ctes(&context), ["a"]);
    assert_eq!(place("EXPLAIN INSERT INTO t (|"), columns(&[]));
    assert_eq!(
        place("EXPLAIN ANALYZE VERBOSE DELETE FROM a USING |"),
        Place::Table
    );
    assert_eq!(
        at("EXPLAIN QUERY PLAN INSERT INTO t (|", Dialect::Sqlite).place,
        columns(&[])
    );
    assert_eq!(
        at("EXPLAIN FORMAT=TREE DELETE FROM a USING |", Dialect::Mysql).place,
        Place::Table
    );
    assert_eq!(place("EXPLAIN |"), Place::Keyword);
    assert_eq!(place("EXPLAIN SELECT * FROM |"), Place::Table);
}

#[test]
fn with_opens_ctes_where_the_engines_take_them() {
    let context = pg("INSERT INTO t WITH a AS (SELECT 1 x) SELECT | FROM a");
    assert_eq!(sources(&context), ["t", "(a)"]);
    assert_eq!(ctes(&context), ["a"]);
    let context = pg("INSERT INTO t (p) WITH a AS (SELECT 1 x) SELECT | FROM a");
    assert_eq!(sources(&context), ["t", "(a)"]);
    let context = pg("CREATE TABLE n AS WITH a AS (SELECT 1 x) SELECT | FROM a");
    assert_eq!(sources(&context), ["n", "(a)"]);
    assert_eq!(ctes(&context), ["a"]);
    let context = pg("CREATE VIEW v AS WITH a AS (SELECT 1 x) SELECT | FROM a");
    assert_eq!(sources(&context), ["(a)"]);
    assert_eq!(ctes(&context), ["a"]);
    let context = pg("SELECT | FROM unnest(b) WITH ORDINALITY AS u");
    assert_eq!(sources(&context), ["u=unnest"]);
    let context = pg("SELECT | FROM unnest(b) WITH ORDINALITY u");
    assert_eq!(sources(&context), ["u=unnest"]);
    assert_eq!(sources(&pg("SELECT | FROM t ordinality")), ["ordinality=t"]);
    assert_eq!(place("CREATE TABLE t (a int) WITH |"), Place::Keyword);
    assert_eq!(
        at("SELECT a FROM t GROUP BY a WITH ROLLUP |", Dialect::Mysql).place,
        expr()
    );
    assert_eq!(
        at(
            "INSERT INTO t SELECT a FROM u GROUP BY a WITH ROLLUP |",
            Dialect::Mysql
        )
        .place,
        expr()
    );
    assert_eq!(
        ctes(&pg("SELECT 1 x WITH a AS (SELECT 1) SELECT | FROM a")),
        Vec::<&str>::new()
    );
}

#[test]
fn a_join_word_after_a_table_asks_for_its_join() {
    for word in ["LEFT", "INNER", "FULL", "NATURAL", "CROSS", "LEFT OUTER"] {
        let marked = format!("SELECT * FROM t {word} |");
        assert_eq!(place(&marked), Place::Keyword, "{marked}");
        let marked = format!("SELECT * FROM t x {word} |");
        assert_eq!(place(&marked), Place::Keyword, "{marked}");
    }
    assert_eq!(
        sources(&pg("SELECT | FROM a LEFT JOIN b ON true")),
        ["a", "b"]
    );
    assert_eq!(place("SELECT * FROM t LEFT JOIN |"), Place::Table);
    assert_eq!(place("SELECT left(|"), expr());
    assert_eq!(place("SELECT * FROM t WHERE x = left(|"), expr());
    assert_eq!(place("SELECT * FROM t JOIN u ON x = left(|"), expr());
}

#[test]
fn queries_in_nested_groups_see_the_outer_ones() {
    let context = pg("SELECT * FROM a WHERE (x = 1 AND y IN (SELECT | FROM b))");
    assert_eq!(sources(&context), ["b", "a@1"]);
    assert_eq!(context.place, expr());
    assert_eq!(place("SELECT * FROM (| SELECT 1) s"), Place::Keyword);
    assert_eq!(
        place("SELECT * FROM (SELECT a FROM t) s (|"),
        Place::Nothing
    );
    assert_eq!(place("SELECT a INTO b (|"), expr());
}

#[test]
fn cte_lists_need_their_as() {
    assert_eq!(place("WITH a SELECT |"), expr());
    assert_eq!(place("WITH a AS SELECT |"), expr());
    assert_eq!(
        place("WITH x AS MATERIALIZED (SELECT 1) INSERT INTO t (|"),
        columns(&[])
    );
    assert_eq!(
        place("WITH x AS NOT MATERIALIZED (SELECT 1) INSERT INTO t (a, |"),
        columns(&["a"])
    );
}

#[test]
fn some_words_only_count_where_a_table_goes() {
    assert_eq!(sources(&pg("SELECT | FROM ONLY t")), ["t"]);
    for word in ["only", "lateral"] {
        let marked = format!("SELECT | FROM t {word}");
        assert_eq!(
            sources(&at(&marked, Dialect::Sqlite)),
            [format!("{word}=t")],
            "{marked}"
        );
    }
    assert_eq!(
        at(
            "INSERT INTO t (a) VALUES (1) ON DUPLICATE KEY UPDATE |",
            Dialect::Mysql
        )
        .place,
        expr()
    );
    assert_eq!(place("DROP TABLE a, |"), Place::Table);
    assert_eq!(place("SELECT a FROM t ORDER BY a DESC, |"), expr());
    assert_eq!(place("SELECT a FROM t ORDER BY a ASC, b DESC, |"), expr());
}

#[test]
fn only_the_first_select_gives_columns() {
    let context = pg("SELECT | FROM (SELECT a FROM t SELECT b FROM u) s");
    assert_eq!(derived(&context.sources[0]), [name("a")]);
}

#[test]
fn select_items_give_a_column_only_when_plain() {
    let outputs = |sql: &str| derived(&pg(sql).sources[0]);
    assert_eq!(
        outputs("SELECT | FROM (SELECT DISTINCT t.a, b FROM t) s"),
        [name("a"), name("b")]
    );
    assert_eq!(
        outputs("SELECT | FROM (SELECT ALL a FROM t) s"),
        [name("a")]
    );
    assert_eq!(
        outputs("SELECT | FROM (SELECT DISTINCT * FROM t) s"),
        [Output::All(None)]
    );
    assert_eq!(
        outputs("SELECT | FROM (SELECT a + b, x + *, CASE WHEN y THEN 1 END FROM t) s"),
        []
    );
}

#[test]
fn a_cursor_right_after_a_string_or_comment_is_past_it() {
    assert_eq!(place("SELECT 'a'|"), expr());
    assert_eq!(place("SELECT a /* b */|"), expr());
    assert_eq!(place("SELECT \"a\"|"), expr());
}

#[test]
fn quoted_names_lose_their_quotes() {
    assert_eq!(sources(&pg("SELECT | FROM \"a\"\"b\"")), ["a\"b"]);
    assert_eq!(quote_name("user_id2", Dialect::Postgres, false), "user_id2");
    assert_eq!(place("INSERT INTO t (a, (b), |"), columns(&["a"]));
    assert_eq!(
        place("INSERT INTO t (a, ((b), c), d, |"),
        columns(&["a", "d"])
    );
}

proptest! {
    #[test]
    fn cut_statements_never_panic(sql in text(), cut in any::<prop::sample::Index>()) {
        for dialect in [Dialect::Postgres, Dialect::Sqlite, Dialect::Mysql] {
            let at = cut.index(sql.len() + 1);
            let context = context(&sql, dialect, at);
            prop_assert!(context.word.end <= sql.len());
            prop_assert!(context.word.start <= context.word.end);
        }
    }

    #[test]
    fn statements_cut_anywhere_never_panic(cut in 0..400usize) {
        let sql = "WITH a (x) AS MATERIALIZED (SELECT t.x, count(*) n FROM s.t t \
            LEFT JOIN u ON u.id = t.id WHERE t.y IN (SELECT y FROM v) GROUP BY 1) \
            INSERT INTO w AS z (p, q) SELECT a.*, 'it''s' FROM a JOIN (SELECT 1) b(c) \
            USING (x) ON CONFLICT (p) DO UPDATE SET q = excluded.q RETURNING *; \
            UPDATE x SET y = (SELECT 1 FROM z WHERE z.a = x.a) FROM q WHERE q.b = x.b";
        let at = cut.min(sql.len());
        for dialect in [Dialect::Postgres, Dialect::Sqlite, Dialect::Mysql] {
            let _ = context(&sql[..at], dialect, at);
            let _ = context(sql, dialect, at);
        }
    }
}
