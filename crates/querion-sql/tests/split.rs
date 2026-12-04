use querion_sql::{Dialect, statements};

fn split(sql: &str, dialect: Dialect) -> Vec<&str> {
    statements(sql, dialect)
        .into_iter()
        .map(|statement| &sql[statement.range])
        .collect()
}

#[test]
fn statements_end_at_semicolons_outside_everything() {
    for dialect in [Dialect::Postgres, Dialect::Sqlite, Dialect::Mysql] {
        assert_eq!(
            split(
                " -- a;\n SELECT ';' ; /* ; */ ;; SELECT \";\" -- b;\n FROM t /* c */ ",
                dialect
            ),
            ["SELECT ';'", "SELECT \";\" -- b;\n FROM t"]
        );
        assert_eq!(split("", dialect), [""; 0]);
        assert_eq!(split(" ; -- a", dialect), [""; 0]);
    }
}

#[test]
fn the_keyword_is_the_first_word() {
    let keyword = |sql: &'static str| {
        statements(sql, Dialect::Postgres)[0]
            .keyword
            .clone()
            .map(|range| &sql[range])
    };
    assert_eq!(keyword("/* a */ select 1"), Some("select"));
    assert_eq!(keyword("((values (1)))"), Some("values"));
    assert_eq!(keyword("'a' b"), None);
    assert_eq!(keyword("(1 a"), None);
}

#[test]
fn postgres_parentheses_hold_semicolons() {
    assert_eq!(
        split(
            "CREATE RULE r AS ON INSERT TO t DO (SELECT 1; SELECT 2); SELECT 3) ; SELECT 4",
            Dialect::Postgres
        ),
        [
            "CREATE RULE r AS ON INSERT TO t DO (SELECT 1; SELECT 2)",
            "SELECT 3)",
            "SELECT 4"
        ]
    );
    assert_eq!(
        split("SELECT (1; SELECT 2", Dialect::Postgres),
        ["SELECT (1; SELECT 2"]
    );
    assert_eq!(
        split("SELECT (1; SELECT 2", Dialect::Sqlite),
        ["SELECT (1", "SELECT 2"]
    );
}

#[test]
fn postgres_routine_bodies_hold_semicolons() {
    for create in [
        "CREATE FUNCTION",
        "create or replace function",
        "CREATE PROCEDURE",
        "CREATE OR REPLACE PROCEDURE",
    ] {
        let routine =
            format!("{create} f() BEGIN ATOMIC SELECT CASE WHEN true THEN 1 END; SELECT 2; END");
        assert_eq!(
            split(&format!("{routine}; SELECT 3"), Dialect::Postgres),
            [routine.as_str(), "SELECT 3"]
        );
    }
    for plain in [
        "CREATE VIEW BEGIN",
        "BEGIN",
        "CREATE OR FUNCTION BEGIN",
        "CREATE OR ALTER FUNCTION BEGIN",
        "DROP FUNCTION BEGIN",
        "CREATE FUNCTION f(BEGIN)",
        "CREATE FUNCTION f() CASE",
    ] {
        let sql = format!("{plain}; SELECT 3");
        assert_eq!(split(&sql, Dialect::Postgres), [plain, "SELECT 3"]);
    }
    let body = "DO $$ BEGIN PERFORM 1; END $$";
    assert_eq!(
        split(&format!("{body}; SELECT 3"), Dialect::Postgres),
        [body, "SELECT 3"]
    );
}

#[test]
fn sqlite_triggers_hold_semicolons() {
    for create in [
        "CREATE TRIGGER",
        "create temp trigger",
        "CREATE TEMPORARY TRIGGER",
        "EXPLAIN CREATE TRIGGER",
        "EXPLAIN QUERY PLAN CREATE TRIGGER",
    ] {
        let trigger = format!(
            "{create} a AFTER INSERT ON t BEGIN SELECT CASE 1 WHEN 1 THEN 2 END; SELECT 2; END"
        );
        assert_eq!(
            split(&format!("{trigger}; SELECT 3"), Dialect::Sqlite),
            [trigger.as_str(), "SELECT 3"]
        );
    }
    assert_eq!(
        split(
            "CREATE TRIGGER a BEGIN SELECT 1; END x; ; END; SELECT 2",
            Dialect::Sqlite
        ),
        ["CREATE TRIGGER a BEGIN SELECT 1; END x; ; END", "SELECT 2"]
    );
    assert_eq!(
        split(
            "CREATE TRIGGER a BEGIN SELECT 1; x; END; SELECT 2",
            Dialect::Sqlite
        ),
        ["CREATE TRIGGER a BEGIN SELECT 1; x; END", "SELECT 2"]
    );
    for plain in [
        "CREATE TABLE trigger",
        "DROP TRIGGER a",
        "EXPLAIN SELECT 1",
        "CREATE TEMP TABLE a",
        "END",
        "CREATE \"trigger\" a",
    ] {
        let sql = format!("{plain}; SELECT 3");
        assert_eq!(split(&sql, Dialect::Sqlite), [plain, "SELECT 3"]);
    }
}

#[test]
fn mysql_routines_are_written_under_a_delimiter() {
    let body = "CREATE PROCEDURE p() BEGIN SELECT 1; SELECT ';'; END";
    let sql = format!("DELIMITER //\n{body} //\nCALL p()//\nDELIMITER ;\nSELECT 2; SELECT 3");
    assert_eq!(
        split(&sql, Dialect::Mysql),
        [body, "CALL p()", "SELECT 2", "SELECT 3"]
    );
    assert_eq!(
        split("CREATE PROCEDURE p() BEGIN SELECT 1; END", Dialect::Mysql),
        ["CREATE PROCEDURE p() BEGIN SELECT 1", "END"],
        "as the mysql client does without one"
    );
    let dump = "/*!50003 CREATE PROCEDURE p() BEGIN SELECT 1; END */";
    assert_eq!(
        split(
            &format!("DELIMITER ;;\n{dump};;\nDELIMITER ;"),
            Dialect::Mysql
        ),
        [dump]
    );
    assert_eq!(
        split("SELECT 1 # ;\n, 2 -- ;\n; SELECT `;`", Dialect::Mysql),
        ["SELECT 1 # ;\n, 2", "SELECT `;`"]
    );
}
