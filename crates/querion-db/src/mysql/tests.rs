use std::sync::mpsc::{Receiver, channel};

use querion_db_protocol::{
    Access, Answer, FromHelper, RunId, SessionId, Sql, Target, ToHelper, decode,
};

use super::*;
use crate::secret::keyring::{Desktop, Keyring};
use crate::session::{Out, Sessions};

use crate::test_server as server;

const LIMIT: Duration = Duration::from_secs(20);
const SESSION: SessionId = SessionId(1);
const PASSWORD: &str = "s3cret";

fn got(frames: &Receiver<Vec<u8>>) -> FromHelper {
    let frame = frames
        .recv_timeout(LIMIT)
        .unwrap_or_else(|err| panic!("{err}"));
    decode(&frame[4..]).unwrap_or_else(|err| panic!("{err}"))
}

#[test]
fn a_result_not_read_on_is_stopped_and_its_transaction_ended() {
    let my = server::Mysql::start();
    let user = my.user("idle", PASSWORD, "");
    let (sender, frames) = channel();
    let serve = |target: &Target, access: Access, mailbox: &Mailbox| {
        if let Target::Mysql(server) = target {
            serve_with::<Session<'_>>(
                server,
                access,
                mailbox,
                Files::default(),
                Duration::from_millis(300),
            );
        }
    };
    let mut sessions = Sessions::new(Out::new(sender), Keyring::new(Desktop), serve);
    sessions.take(ToHelper::Open {
        session: SESSION,
        target: Target::Mysql(my.server(&user)),
        access: Access {
            read_only: true,
            ..Access::default()
        },
    });
    let FromHelper::Secret { ask, .. } = got(&frames) else {
        panic!("no question");
    };
    sessions.take(ToHelper::Answer {
        ask,
        answer: Some(Answer::new(zeroize::Zeroizing::new(
            PASSWORD.as_bytes().to_vec(),
        ))),
    });
    assert!(matches!(got(&frames), FromHelper::Opened { .. }));
    for run in [RunId(1), RunId(2)] {
        sessions.take(ToHelper::Execute {
            session: SESSION,
            run,
            sql: Sql(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n \
                 WHERE i < 1000) SELECT a.i FROM n a, n b"
                    .to_owned(),
            ),
        });
        assert!(matches!(got(&frames), FromHelper::Columns { .. }));
        assert!(matches!(got(&frames), FromHelper::Rows { more: true, .. }));
        assert_eq!(
            got(&frames),
            FromHelper::RunClosed {
                run,
                reason: "the result was closed after 5 minutes".to_owned(),
            }
        );
    }
    let open = my.value(&format!(
        "SELECT COUNT(*) FROM information_schema.innodb_trx t \
         JOIN information_schema.processlist p ON p.id = t.trx_mysql_thread_id \
         WHERE p.user = '{user}'"
    ));
    assert_eq!(open.as_deref(), Some("0"), "no transaction is left open");
}
