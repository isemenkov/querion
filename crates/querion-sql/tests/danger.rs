use querion_sql::{Danger, Dialect, danger};

const ALL: [Dialect; 3] = [Dialect::Postgres, Dialect::Sqlite, Dialect::Mysql];

fn each(sql: &str) -> Option<Danger> {
    let found = danger(sql, ALL[0]);
    for dialect in ALL {
        assert_eq!(danger(sql, dialect), found, "{sql} in {dialect:?}");
    }
    found
}

#[test]
fn writes_to_every_row_are_dangers() {
    for (sql, found) in [
        ("UPDATE t SET a = 1", Danger::UpdateAll),
        ("update t set a = 1", Danger::UpdateAll),
        ("DELETE FROM t", Danger::DeleteAll),
        ("delete /* all */ from t", Danger::DeleteAll),
        (
            "UPDATE t SET a = (SELECT b FROM u WHERE u.id = 1)",
            Danger::UpdateAll,
        ),
        (
            "WITH gone AS (DELETE FROM t RETURNING *) SELECT * FROM gone WHERE true",
            Danger::DeleteAll,
        ),
        (
            "WITH x AS (SELECT 1 WHERE true) UPDATE t SET a = 1",
            Danger::UpdateAll,
        ),
        ("DROP TABLE t", Danger::Drop),
        ("drop index i", Danger::Drop),
        ("TRUNCATE t", Danger::Truncate),
        ("ALTER TABLE t DROP COLUMN a", Danger::AlterDrop),
        (
            "alter table t alter column a drop default",
            Danger::AlterDrop,
        ),
        (
            "ALTER TABLE t ADD c int DEFAULT (1), DROP d",
            Danger::AlterDrop,
        ),
    ] {
        assert_eq!(each(sql), Some(found), "{sql}");
    }
}

#[test]
fn bounded_writes_and_other_updates_ask_nothing() {
    for sql in [
        "UPDATE t SET a = 1 WHERE id = 2",
        "DELETE FROM t WHERE id IN (SELECT id FROM u)",
        "DELETE FROM t WHERE (a = 1) OR b IN (SELECT 1)",
        "DELETE FROM t USING u WHERE t.id = u.id",
        "DELETE t1, t2 FROM t1 JOIN t2 ON t1.id = t2.id WHERE t1.a = 1",
        "WITH gone AS (DELETE FROM t WHERE a = 1 RETURNING *) SELECT * FROM gone",
        "SELECT * FROM t FOR UPDATE",
        "SELECT * FROM t FOR NO KEY UPDATE SKIP LOCKED",
        "INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET a = 2",
        "INSERT INTO t VALUES (1) ON DUPLICATE KEY UPDATE a = 2",
        "CREATE TABLE t (a int REFERENCES u ON DELETE CASCADE ON UPDATE SET NULL)",
        "CREATE TRIGGER x BEFORE INSERT OR UPDATE OF a ON t FOR EACH ROW EXECUTE FUNCTION f()",
        "CREATE TRIGGER x AFTER DELETE ON t BEGIN DELETE FROM u WHERE u.id = old.id; END",
        "GRANT SELECT, UPDATE, DELETE ON t TO u",
        "REVOKE UPDATE ON t FROM u",
        "GRANT DROP ON t TO u",
        "MERGE INTO t USING u ON t.id = u.id WHEN MATCHED THEN UPDATE SET a = 1",
        "SELECT 'DELETE FROM t', \"update\"",
        "-- DELETE FROM t\nSELECT 1",
        "SELECT 1",
        "",
    ] {
        assert_eq!(each(sql), None, "{sql}");
    }
}

#[test]
fn a_mysql_comment_needs_its_space() {
    assert_eq!(
        danger("SELECT 1 --DELETE FROM t", Dialect::Mysql),
        Some(Danger::DeleteAll)
    );
    assert_eq!(danger("SELECT 1 -- DELETE FROM t", Dialect::Mysql), None);
    assert_eq!(danger("SELECT 1 # DELETE FROM t", Dialect::Mysql), None);
}
