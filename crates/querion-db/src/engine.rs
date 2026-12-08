//! What the PostgreSQL and MySQL sessions share: the runtime and wakers
//! a session is served on, its account, and the loop that hands it mail.

use std::sync::Arc;
use std::time::Duration;

use querion_db_protocol::{Access, Apply, Commit, Error, Export, RunId, SchemaRead, Server, Sql};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::Notify;

use crate::answers::After;
use crate::secret::{Account, Container, Engine, Files};
use crate::session::{Mail, Mailbox};

/// What a session is made with.
pub(crate) struct Start<'a> {
    pub(crate) server: &'a Server,
    pub(crate) access: Access,
    pub(crate) account: Account,
    pub(crate) files: Files,
    pub(crate) mailbox: &'a Mailbox,
    pub(crate) runtime: Runtime,
    /// Told of each post.
    pub(crate) posted: Arc<Notify>,
    /// Told when the running statement is to stop.
    pub(crate) stopped: Arc<Notify>,
    pub(crate) idle: Duration,
}

/// What ends a session's wait between statements.
pub(crate) enum Event {
    Mail(Mail),
    Closed,
    Idle,
    Lost(String),
}

/// A session on a database server, served by `serve_with`.
pub(crate) trait ServerSession<'a>: Sized {
    const ENGINE: Engine;

    fn start(start: Start<'a>) -> Self;
    /// False when it did not open.
    fn open(&mut self) -> bool;
    /// The next mail, or what else ends the wait for it.
    fn next_event(&mut self) -> Event;
    fn execute(&mut self, run: RunId, sql: &Sql) -> After;
    /// False when the session is to close.
    fn schema(&mut self, run: RunId, read: &SchemaRead) -> bool;
    fn export(&mut self, run: RunId, export: &Export) -> After;
    fn apply(&mut self, run: RunId, apply: &Apply) -> After;
    fn set_commit(&mut self, to: Commit);
    fn is_live(&self) -> bool;
    fn lose(&mut self, reason: String);
    /// Says goodbye to the server.
    fn close(&mut self);
}

/// Opens a session on `server` and serves its mail until it closes.
pub(crate) fn serve_with<'a, S: ServerSession<'a>>(
    server: &'a Server,
    access: Access,
    mailbox: &'a Mailbox,
    files: Files,
    idle: Duration,
) {
    let runtime = match Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(err) => return mailbox.not_opened(Error::new(err.to_string())),
    };
    let posted = Arc::new(Notify::new());
    let wake = Arc::clone(&posted);
    mailbox.wake_with(move || wake.notify_one());
    let stopped = Arc::new(Notify::new());
    let stop = Arc::clone(&stopped);
    mailbox
        .canceller()
        .interrupt_with(move || stop.notify_one());
    let mut session = S::start(Start {
        server,
        access,
        account: account(server, S::ENGINE),
        files,
        mailbox,
        runtime,
        posted,
        stopped,
        idle,
    });
    if session.open() {
        serve(&mut session);
        session.close();
    }
}

fn serve<'a, S: ServerSession<'a>>(session: &mut S) {
    let mut next = None;
    loop {
        let event = next
            .take()
            .map_or_else(|| session.next_event(), Event::Mail);
        let after = match event {
            Event::Mail(Mail::Execute { run, sql }) => session.execute(run, &sql),
            Event::Mail(Mail::Schema { run, read }) => {
                if session.schema(run, &read) {
                    After::Next
                } else {
                    After::Close
                }
            }
            Event::Mail(Mail::Export { run, export }) => session.export(run, &export),
            Event::Mail(Mail::Apply { run, apply }) => session.apply(run, &apply),
            Event::Mail(Mail::Commit(to)) => {
                session.set_commit(to);
                After::Next
            }
            Event::Mail(Mail::Lose(reason)) if session.is_live() => {
                session.lose(reason);
                After::Next
            }
            Event::Mail(_) | Event::Idle => After::Next,
            Event::Lost(reason) => {
                session.lose(reason);
                After::Next
            }
            Event::Closed => After::Close,
        };
        match after {
            After::Next => {}
            After::Take(mail) => next = Some(mail),
            After::Close => return,
        }
    }
}

fn account(server: &Server, engine: Engine) -> Account {
    Account {
        name: server.name.clone(),
        engine,
        host: server.host.clone(),
        port: server.port,
        user: server.user.clone(),
        database: server.database.clone().unwrap_or_default(),
        ssh: server.tunnel.as_ref().map(|tunnel| tunnel.ssh.clone()),
        keyring: server.keyring,
        docker: Container::of(server.docker.as_ref()),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, channel};

    use querion_db_protocol::{Format, FromHelper, SessionId, Target, ToHelper, decode};

    use super::*;
    use crate::secret::keyring::{Desktop, Keyring};
    use crate::session::{Out, Sessions};

    const SESSION: SessionId = SessionId(1);
    const LIMIT: Duration = Duration::from_secs(20);

    /// A session that tells each call as a notice; a server named
    /// `refuses` does not open, `take` hands back a commit change,
    /// `close` ends the session, `idle` and `lost <reason>` are the next
    /// event after the mailbox's, and a read of system schemas closes.
    struct Fake<'a> {
        mailbox: &'a Mailbox,
        name: String,
        live: bool,
        script: VecDeque<Event>,
    }

    impl Fake<'_> {
        fn tell(&self, text: impl Into<String>) {
            self.mailbox.notice(text.into());
        }
    }

    impl<'a> ServerSession<'a> for Fake<'a> {
        const ENGINE: Engine = Engine::Postgres;

        fn start(start: Start<'a>) -> Self {
            Fake {
                mailbox: start.mailbox,
                name: start.account.name,
                live: true,
                script: VecDeque::new(),
            }
        }

        fn open(&mut self) -> bool {
            if self.name == "refuses" {
                self.mailbox.not_opened(Error::new("refused"));
                return false;
            }
            self.mailbox.opened(self.name.clone());
            true
        }

        fn next_event(&mut self) -> Event {
            self.script
                .pop_front()
                .unwrap_or_else(|| self.mailbox.next().map_or(Event::Closed, Event::Mail))
        }

        fn execute(&mut self, _: RunId, sql: &Sql) -> After {
            self.tell(format!("execute {}", sql.0));
            match sql.0.as_str() {
                "take" => After::Take(Mail::Commit(Commit::Manual)),
                "close" => After::Close,
                "idle" => {
                    self.script.push_back(Event::Idle);
                    After::Next
                }
                other => {
                    if let Some(reason) = other.strip_prefix("lost ") {
                        self.script.push_back(Event::Lost(reason.to_owned()));
                    }
                    After::Next
                }
            }
        }

        fn schema(&mut self, _: RunId, read: &SchemaRead) -> bool {
            self.tell("schema");
            !matches!(read, SchemaRead::Schemas { system: true })
        }

        fn export(&mut self, _: RunId, export: &Export) -> After {
            self.tell(format!("export {}", export.sql.0));
            After::Next
        }

        fn apply(&mut self, _: RunId, apply: &Apply) -> After {
            self.tell(format!("apply {}", apply.table.name));
            After::Next
        }

        fn set_commit(&mut self, to: Commit) {
            self.tell(format!("commit {to:?}"));
        }

        fn is_live(&self) -> bool {
            self.live
        }

        fn lose(&mut self, reason: String) {
            self.live = false;
            self.tell(format!("lose {reason}"));
        }

        fn close(&mut self) {
            self.tell("close");
        }
    }

    fn sessions(
        frames: &mut Option<Receiver<Vec<u8>>>,
    ) -> Sessions<impl Fn(&Target, Access, &Mailbox) + Clone + Send + 'static> {
        let (sender, receiver) = channel();
        *frames = Some(receiver);
        let serve = |target: &Target, access: Access, mailbox: &Mailbox| {
            if let Target::Postgres(server) = target {
                serve_with::<Fake<'_>>(server, access, mailbox, Files::default(), LIMIT);
            }
        };
        Sessions::new(Out::new(sender), Keyring::new(Desktop), serve)
    }

    fn got(frames: &Receiver<Vec<u8>>) -> FromHelper {
        let frame = frames
            .recv_timeout(LIMIT)
            .unwrap_or_else(|err| panic!("{err}"));
        decode(&frame[4..]).unwrap_or_else(|err| panic!("{err}"))
    }

    fn notice(frames: &Receiver<Vec<u8>>) -> String {
        match got(frames) {
            FromHelper::Notice { text, .. } => text,
            other => panic!("not a notice: {other:?}"),
        }
    }

    fn open(
        sessions: &mut Sessions<impl Fn(&Target, Access, &Mailbox) + Clone + Send + 'static>,
        name: &str,
    ) {
        sessions.take(ToHelper::Open {
            session: SESSION,
            target: Target::Postgres(Server {
                name: name.to_owned(),
                host: "localhost".to_owned(),
                port: 5432,
                user: "fake".to_owned(),
                database: None,
                tls: None,
                ca: None,
                client: None,
                keyring: false,
                tunnel: None,
                docker: None,
            }),
            access: Access::default(),
        });
    }

    fn execute(
        sessions: &mut Sessions<impl Fn(&Target, Access, &Mailbox) + Clone + Send + 'static>,
        sql: &str,
    ) {
        sessions.take(ToHelper::Execute {
            session: SESSION,
            run: RunId(1),
            sql: Sql(sql.to_owned()),
        });
    }

    fn schema(
        sessions: &mut Sessions<impl Fn(&Target, Access, &Mailbox) + Clone + Send + 'static>,
        system: bool,
    ) {
        sessions.take(ToHelper::Schema {
            session: SESSION,
            run: RunId(1),
            read: SchemaRead::Schemas { system },
        });
    }

    #[test]
    fn mail_is_served_in_order_until_the_session_closes() {
        let mut frames = None;
        let mut sessions = sessions(&mut frames);
        let frames = frames.unwrap_or_else(|| panic!("no frames"));
        open(&mut sessions, "fake");
        assert!(matches!(got(&frames), FromHelper::Opened { .. }));
        execute(&mut sessions, "select 1");
        assert_eq!(notice(&frames), "execute select 1");
        execute(&mut sessions, "take");
        assert_eq!(notice(&frames), "execute take");
        assert_eq!(notice(&frames), "commit Manual");
        sessions.take(ToHelper::Lose {
            session: SESSION,
            reason: "tunnel".to_owned(),
        });
        assert_eq!(notice(&frames), "lose tunnel");
        sessions.take(ToHelper::Lose {
            session: SESSION,
            reason: "again".to_owned(),
        });
        sessions.take(ToHelper::CloseSession { session: SESSION });
        assert_eq!(notice(&frames), "close");
    }

    #[test]
    fn a_statement_can_end_the_session() {
        let mut frames = None;
        let mut sessions = sessions(&mut frames);
        let frames = frames.unwrap_or_else(|| panic!("no frames"));
        open(&mut sessions, "fake");
        assert!(matches!(got(&frames), FromHelper::Opened { .. }));
        execute(&mut sessions, "close");
        assert_eq!(notice(&frames), "execute close");
        assert_eq!(notice(&frames), "close");
    }

    #[test]
    fn a_session_that_does_not_open_is_not_served() {
        let mut frames = None;
        let mut sessions = sessions(&mut frames);
        let frames = frames.unwrap_or_else(|| panic!("no frames"));
        open(&mut sessions, "refuses");
        assert!(matches!(got(&frames), FromHelper::Failed { .. }));
        execute(&mut sessions, "select 1");
        let served = frames
            .recv_timeout(Duration::from_millis(500))
            .ok()
            .and_then(|frame| decode(&frame[4..]).ok());
        assert!(
            !matches!(served, Some(FromHelper::Notice { .. })),
            "{served:?}"
        );
    }

    #[test]
    fn an_idle_wait_leaves_the_session_serving() {
        let mut frames = None;
        let mut sessions = sessions(&mut frames);
        let frames = frames.unwrap_or_else(|| panic!("no frames"));
        open(&mut sessions, "fake");
        assert!(matches!(got(&frames), FromHelper::Opened { .. }));
        execute(&mut sessions, "idle");
        assert_eq!(notice(&frames), "execute idle");
        execute(&mut sessions, "select 2");
        assert_eq!(notice(&frames), "execute select 2");
        sessions.take(ToHelper::Lose {
            session: SESSION,
            reason: "tunnel".to_owned(),
        });
        assert_eq!(notice(&frames), "lose tunnel");
        sessions.take(ToHelper::CloseSession { session: SESSION });
        assert_eq!(notice(&frames), "close");
    }

    #[test]
    fn a_connection_lost_while_waiting_loses_the_session_once() {
        let mut frames = None;
        let mut sessions = sessions(&mut frames);
        let frames = frames.unwrap_or_else(|| panic!("no frames"));
        open(&mut sessions, "fake");
        assert!(matches!(got(&frames), FromHelper::Opened { .. }));
        execute(&mut sessions, "lost reset by peer");
        assert_eq!(notice(&frames), "execute lost reset by peer");
        assert_eq!(notice(&frames), "lose reset by peer");
        sessions.take(ToHelper::Lose {
            session: SESSION,
            reason: "tunnel".to_owned(),
        });
        execute(&mut sessions, "select 3");
        assert_eq!(notice(&frames), "execute select 3");
        sessions.take(ToHelper::CloseSession { session: SESSION });
        assert_eq!(notice(&frames), "close");
    }

    #[test]
    fn schema_reads_and_exports_are_served_and_a_read_can_end_the_session() {
        let mut frames = None;
        let mut sessions = sessions(&mut frames);
        let frames = frames.unwrap_or_else(|| panic!("no frames"));
        open(&mut sessions, "fake");
        assert!(matches!(got(&frames), FromHelper::Opened { .. }));
        schema(&mut sessions, false);
        assert_eq!(notice(&frames), "schema");
        sessions.take(ToHelper::Export {
            session: SESSION,
            run: RunId(1),
            export: Export {
                sql: Sql("select 4".to_owned()),
                format: Format::Csv,
                path: PathBuf::from("/nowhere/rows.csv"),
                replace: false,
                table: None,
            },
        });
        assert_eq!(notice(&frames), "export select 4");
        schema(&mut sessions, true);
        assert_eq!(notice(&frames), "schema");
        assert_eq!(notice(&frames), "close");
    }
}
