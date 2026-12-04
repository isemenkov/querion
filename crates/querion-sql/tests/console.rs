use querion_sql::{
    Dialect, begins_transaction, controls_transaction, ends_transaction, mysql_commits,
    statement_at, statements_in,
};

/// The statement a cursor at `|` runs, `|` taken out of the text.
fn at(marked: &str, dialect: Dialect) -> Option<String> {
    let cursor = marked
        .find('|')
        .unwrap_or_else(|| panic!("no cursor in {marked}"));
    let sql = marked.replacen('|', "", 1);
    statement_at(&sql, dialect, cursor).map(|statement| sql[statement.range].to_owned())
}

#[test]
fn the_cursor_runs_the_statement_it_is_in_or_after() {
    let all = [Dialect::Postgres, Dialect::Sqlite, Dialect::Mysql];
    for dialect in all {
        assert_eq!(
            at("SEL|ECT 1; SELECT 2", dialect).as_deref(),
            Some("SELECT 1")
        );
        assert_eq!(
            at("|SELECT 1; SELECT 2", dialect).as_deref(),
            Some("SELECT 1")
        );
        assert_eq!(
            at("SELECT 1|; SELECT 2", dialect).as_deref(),
            Some("SELECT 1")
        );
        assert_eq!(
            at("SELECT 1;| SELECT 2", dialect).as_deref(),
            Some("SELECT 1")
        );
        assert_eq!(
            at("SELECT 1; |SELECT 2", dialect).as_deref(),
            Some("SELECT 2")
        );
        assert_eq!(at("SELECT 1|", dialect).as_deref(), Some("SELECT 1"));
        assert_eq!(
            at("SELECT 1;\n|\nSELECT 2", dialect).as_deref(),
            Some("SELECT 2"),
            "between lines, the next"
        );
        assert_eq!(
            at("SELECT 1;\n-- the |second\nSELECT 2", dialect).as_deref(),
            Some("SELECT 2"),
            "in a comment before it"
        );
        assert_eq!(
            at("SELECT 1; -- a |note\nSELECT 2", dialect).as_deref(),
            Some("SELECT 1"),
            "a comment on its line"
        );
        assert_eq!(at("SELECT 1;\n|", dialect), None, "after the last");
        assert_eq!(at("|", dialect), None);
        assert_eq!(
            at("SELECT 'a;|b'; SELECT 2", dialect).as_deref(),
            Some("SELECT 'a;b'")
        );
    }
}

#[test]
fn bodies_are_one_statement() {
    assert_eq!(
        at(
            "CREATE FUNCTION f() RETURNS int AS $$ SELECT 1;| $$ LANGUAGE sql; SELECT 2",
            Dialect::Postgres
        )
        .as_deref(),
        Some("CREATE FUNCTION f() RETURNS int AS $$ SELECT 1; $$ LANGUAGE sql")
    );
    assert_eq!(
        at(
            "CREATE TRIGGER t AFTER INSERT ON a BEGIN DELETE FROM b;| END; SELECT 1",
            Dialect::Sqlite
        )
        .as_deref(),
        Some("CREATE TRIGGER t AFTER INSERT ON a BEGIN DELETE FROM b; END")
    );
    let routine = "CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END";
    assert_eq!(
        at(
            &format!("DELIMITER //\n{routine}|\n//\nDELIMITER ;\nSELECT 3;"),
            Dialect::Mysql
        )
        .as_deref(),
        Some(routine)
    );
    assert_eq!(
        at(
            &format!("DELIMITER //\n{routine}\n//\nDELIMITER ;\nSEL|ECT 3;"),
            Dialect::Mysql
        )
        .as_deref(),
        Some("SELECT 3")
    );
}

#[test]
fn a_selection_runs_its_parts_of_statements() {
    let sql = "SELECT 1;\nSELECT (SELECT 2) AS x;  \n  SELECT 3";
    let parts = |from: &str, to: &str| {
        let start = sql.find(from).unwrap_or_else(|| panic!("{from}"));
        let end = sql.rfind(to).unwrap_or_else(|| panic!("{to}")) + to.len();
        statements_in(sql, Dialect::Postgres, start..end)
            .into_iter()
            .map(|range| &sql[range])
            .collect::<Vec<_>>()
    };
    assert_eq!(
        parts("SELECT 1", "SELECT 3"),
        ["SELECT 1", "SELECT (SELECT 2) AS x", "SELECT 3"]
    );
    assert_eq!(parts("SELECT 2", "SELECT 2"), ["SELECT 2"]);
    assert_eq!(parts("1;", "x;  \n"), ["1", "SELECT (SELECT 2) AS x"]);
    assert_eq!(parts(" AS", "x;"), ["AS x"]);
    assert_eq!(statements_in(sql, Dialect::Postgres, 8..10), []);
}

#[test]
fn what_controls_and_ends_transactions() {
    for (sql, dialect) in [
        ("BEGIN", Dialect::Sqlite),
        ("end transaction", Dialect::Sqlite),
        ("SAVEPOINT a", Dialect::Sqlite),
        ("start transaction", Dialect::Postgres),
        ("PREPARE TRANSACTION 'x'", Dialect::Postgres),
        ("LOCK TABLES t READ", Dialect::Mysql),
    ] {
        assert!(controls_transaction(sql, dialect), "{sql}");
    }
    for (sql, dialect) in [
        ("SELECT 1", Dialect::Sqlite),
        ("LOCK TABLE t", Dialect::Postgres),
        ("'begin'", Dialect::Sqlite),
    ] {
        assert!(!controls_transaction(sql, dialect), "{sql}");
    }
    for sql in ["COMMIT", "rollback work", "END"] {
        assert!(ends_transaction(sql, Dialect::Mysql), "{sql}");
    }
    for sql in ["ROLLBACK TO SAVEPOINT a", "rollback to a", "SELECT 1"] {
        assert!(!ends_transaction(sql, Dialect::Mysql), "{sql}");
    }
    for sql in ["BEGIN", "begin work", "START TRANSACTION READ WRITE"] {
        assert!(begins_transaction(sql, Dialect::Mysql), "{sql}");
    }
    for sql in ["BEGIN NOT ATOMIC SELECT 1; END", "START REPLICA", "COMMIT"] {
        assert!(!begins_transaction(sql, Dialect::Mysql), "{sql}");
    }
}

#[test]
fn mysql_statements_that_commit_first() {
    for sql in [
        "CREATE TABLE t (a int)",
        "create index i on t (a)",
        "DROP TABLE t",
        "ALTER TABLE t ADD b int",
        "RENAME TABLE a TO b",
        "TRUNCATE t",
        "GRANT SELECT ON t TO u",
        "BEGIN",
        "START TRANSACTION",
        "LOCK TABLES t WRITE",
        "UNLOCK TABLES",
        "ANALYZE TABLE t",
        "FLUSH PRIVILEGES",
        "LOAD INDEX INTO CACHE t",
        "SET PASSWORD = 'x'",
        "RESET MASTER",
        "START REPLICA",
    ] {
        assert!(mysql_commits(sql), "{sql}");
    }
    for sql in [
        "CREATE TEMPORARY TABLE t (a int)",
        "DROP TEMPORARY TABLE t",
        "INSERT INTO t VALUES (1)",
        "SELECT 'create'",
        "LOAD DATA INFILE 'x' INTO TABLE t",
        "LOCK INSTANCE FOR BACKUP",
        "RESET PERSIST",
        "SET @a = 1",
        "COMMIT",
    ] {
        assert!(!mysql_commits(sql), "{sql}");
    }
}
