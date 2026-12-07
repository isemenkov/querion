use std::sync::mpsc::{Receiver, channel};

use querion_db_protocol::{Access, FromHelper, RunId, SessionId, Sql, Target, ToHelper, decode};

use super::*;
use crate::secret::keyring::{Desktop, Keyring};
use crate::session::{Out, Sessions};

use crate::test_server as server;

const LIMIT: Duration = Duration::from_secs(20);
const SESSION: SessionId = SessionId(1);
const RUN: RunId = RunId(1);

fn got(frames: &Receiver<Vec<u8>>) -> FromHelper {
    let frame = frames
        .recv_timeout(LIMIT)
        .unwrap_or_else(|err| panic!("{err}"));
    decode(&frame[4..]).unwrap_or_else(|err| panic!("{err}"))
}

#[test]
fn a_result_not_read_on_is_closed_with_its_transaction() {
    let postgres = server::Postgres::start();
    let (sender, frames) = channel();
    let serve = |target: &Target, access: Access, mailbox: &Mailbox| {
        if let Target::Postgres(server) = target {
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
        target: Target::Postgres(postgres.server(server::SUPERUSER)),
        access: Access {
            read_only: true,
            ..Access::default()
        },
    });
    assert!(matches!(got(&frames), FromHelper::Opened { .. }));
    sessions.take(ToHelper::Execute {
        session: SESSION,
        run: RUN,
        sql: Sql("SELECT i FROM generate_series(1, 450) AS i".to_owned()),
    });
    assert!(matches!(got(&frames), FromHelper::Columns { .. }));
    assert!(matches!(got(&frames), FromHelper::Rows { more: true, .. }));
    assert_eq!(
        got(&frames),
        FromHelper::RunClosed {
            run: RUN,
            reason: "the result was closed after 5 minutes".to_owned(),
        }
    );
    let idle =
        postgres.psql("SELECT state FROM pg_stat_activity WHERE application_name = 'querion'");
    assert_eq!(idle, "idle\n", "no transaction is left open");
}
