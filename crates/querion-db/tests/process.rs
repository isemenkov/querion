use std::time::Instant;

use querion_db_protocol::{FromHelper, MAX_FRAME, RunId, SessionId, ToHelper};

use crate::common::{Helper, LIMIT, SESSION, TestDir, VERSION, text};

const ENDLESS: &str =
    "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";

#[test]
fn another_version_is_answered_and_not_served() {
    let dir = TestDir::new();
    let path = dir.database("a.db", "CREATE TABLE t(x)");
    let mut helper = Helper::silent();
    helper.send(&ToHelper::Hello {
        version: "0.0.0".to_owned(),
    });
    assert_eq!(
        helper.next(),
        FromHelper::Hello {
            version: VERSION.to_owned()
        }
    );
    helper.open(SESSION, &path);
    helper.quiet();
    drop(helper.stdin.take());
    assert_eq!(helper.exit(), Some(0));
}

#[test]
fn a_stream_that_is_not_the_protocol_ends_the_process() {
    let mut helper = Helper::silent();
    helper.send(&ToHelper::More { run: RunId(1) });
    assert_eq!(helper.exit(), Some(2));
    let mut helper = Helper::new();
    let len = u32::try_from(MAX_FRAME + 1).unwrap_or(u32::MAX);
    helper.write(&len.to_be_bytes());
    assert_eq!(helper.exit(), Some(2));
    let mut helper = Helper::new();
    helper.write(&[0, 0, 0, 9]);
    helper.write(b"\"hunter2\"");
    assert_eq!(helper.exit(), Some(2));
    let stderr = helper.stderr();
    assert!(stderr.contains("unreadable"), "{stderr}");
    assert!(!stderr.contains("hunter2"), "{stderr}");
}

#[test]
fn the_end_of_stdin_ends_an_idle_and_a_busy_helper() {
    let mut idle = Helper::new();
    drop(idle.stdin.take());
    assert_eq!(idle.exit(), Some(0));
    let dir = TestDir::new();
    let mut busy = Helper::on(&dir.database("a.db", "CREATE TABLE t(x)"));
    busy.execute(ENDLESS);
    busy.quiet();
    let started = Instant::now();
    drop(busy.stdin.take());
    assert_eq!(busy.exit(), Some(0));
    assert!(started.elapsed() < LIMIT);
}

#[test]
fn sessions_work_at_the_same_time() {
    let dir = TestDir::new();
    let mut helper = Helper::on(&dir.database("a.db", "CREATE TABLE t(x)"));
    let other = SessionId(2);
    helper.open(
        other,
        &dir.database("b.db", "CREATE TABLE t(x); INSERT INTO t VALUES ('b')"),
    );
    assert!(matches!(
        helper.next(),
        FromHelper::Opened { session, .. } if session == other
    ));
    let busy = helper.execute(ENDLESS);
    let run = helper.execute_in(other, "SELECT x FROM t");
    helper.columns(run);
    assert_eq!(helper.rows(run), (vec![vec![text("b")]], false));
    helper.done(run);
    helper.send(&ToHelper::Cancel { run: busy });
    assert_eq!(helper.next(), FromHelper::Cancelled { run: busy });
}

#[test]
fn a_busy_session_closes_at_once() {
    let dir = TestDir::new();
    let path = dir.database("a.db", "CREATE TABLE t(x)");
    let mut helper = Helper::on(&path);
    let busy = helper.execute(ENDLESS);
    helper.quiet();
    helper.send(&ToHelper::CloseSession { session: SESSION });
    assert_eq!(helper.next(), FromHelper::Cancelled { run: busy });
    let late = helper.execute("SELECT 1");
    assert_eq!(
        helper.failed(querion_db_protocol::Of::Run(late)).message,
        "the connection is closed"
    );
}
