use glyph_sql::{Action, action};

fn all(of: Action, statements: &[&str]) {
    for sql in statements {
        assert_eq!(action(sql), of, "{sql}");
    }
}

#[test]
fn queries_get_a_cursor() {
    all(
        Action::Query,
        &[
            "SELECT 1",
            "select 1;",
            "/* a */ -- b\n SeLeCt 1",
            "(SELECT 1) UNION (SELECT 2)",
            "((SELECT 1))",
            "VALUES (1), (2)",
            "TABLE t",
            "WITH a AS (SELECT 1) SELECT * FROM a",
            "(WITH a AS (SELECT 1) TABLE a)",
            "SELECT * FROM t FOR UPDATE",
            "SELECT * FROM t FOR NO KEY UPDATE",
            "SELECT 'into', \"delete\", $$ update $$ -- insert",
        ],
    );
}

#[test]
fn what_changes_data_does_not() {
    all(
        Action::Other,
        &[
            "SELECT 1 INTO t",
            "(SELECT 1 INTO t)",
            "WITH a AS (DELETE FROM t RETURNING *) SELECT * FROM a",
            "WITH a AS NOT MATERIALIZED (UPDATE t SET b = 1 RETURNING *) TABLE a",
            "WITH a AS (SELECT 1) INSERT INTO t TABLE a",
            "WITH a AS (SELECT 1) MERGE INTO t USING a ON true WHEN MATCHED THEN DO NOTHING",
            "INSERT INTO t VALUES (1) RETURNING *",
            "UPDATE t SET a = 1",
            "DELETE FROM t",
            "EXPLAIN SELECT 1",
            "SHOW all",
            "SET a = 1",
            "DO $$ BEGIN COMMIT; END $$",
            "CALL p()",
            "FETCH 1 FROM c",
            "EXECUTE p",
            "",
            "-- SELECT",
            "\"select\" 1",
            "'select'",
            "(",
            "1",
        ],
    );
}

#[test]
fn transaction_control_is_told_by_its_first_word() {
    all(
        Action::Transaction,
        &[
            "BEGIN",
            "begin read write",
            "/* */ START TRANSACTION",
            "COMMIT",
            "COMMIT PREPARED 'a'",
            "END",
            "ROLLBACK",
            "ROLLBACK TO a",
            "ABORT",
            "SAVEPOINT a",
            "RELEASE a",
            "PREPARE /* */ TRANSACTION 'a'",
        ],
    );
    all(
        Action::Other,
        &[
            "PREPARE a AS SELECT 1",
            "PREPARE \"transaction\" AS SELECT 1",
            "\"commit\"",
        ],
    );
}

#[test]
fn copy_and_deallocate_all_are_told() {
    all(
        Action::Copy,
        &["COPY t TO STDOUT", "copy (SELECT 1) TO '/tmp/a'"],
    );
    all(
        Action::Deallocate,
        &["DEALLOCATE ALL", "deallocate prepare all", "DISCARD ALL"],
    );
    all(
        Action::Other,
        &["DEALLOCATE a", "DEALLOCATE \"all\"", "DISCARD PLANS"],
    );
}
