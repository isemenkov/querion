use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::thread;

use querion_config::{Key, KeyCode, Modifiers};
use querion_db_protocol::{AskId, Cell, Class, Column, KeyringItem, Sql, encode};
use querion_editor::{Invocation, KeyPress};

use super::*;
use crate::activity::tests::Recorder;
use crate::test_dir::TestDir;

const LIMIT: Duration = Duration::from_secs(10);

struct Fixture {
    dir: TestDir,
    editor: Editor,
    workers: Workers<DatabaseDone>,
    database: Database,
    /// Every message shown, one after another.
    said: Vec<String>,
    now: Instant,
}

impl Fixture {
    fn new() -> Self {
        let dir = TestDir::new("database");
        let mut editor = Editor::with_builtin_commands();
        editor.set_working_dir(dir.path().to_path_buf());
        editor.take_requests();
        let mut database = Database::new(Groups::default());
        database.program = Some(dir.path().join(PROGRAM));
        Self {
            dir,
            editor,
            workers: Workers::new(2, std::sync::Arc::new(|| {})).unwrap_or_else(|e| panic!("{e}")),
            database,
            said: Vec::new(),
            now: Instant::now(),
        }
    }

    /// A helper that says `messages`, each in answer to one message it
    /// reads, its hello first, then does `rest`. Each start adds a line
    /// to the file `starts`.
    fn helper(&self, messages: &[FromHelper], rest: &str) {
        let dir = self.dir.path().display();
        for (n, message) in messages.iter().enumerate() {
            let frame = encode(message).unwrap_or_else(|e| panic!("{e}"));
            fs::write(self.dir.path().join(n.to_string()), frame).unwrap_or_else(|e| panic!("{e}"));
        }
        let script = format!(
            r#"#!/bin/sh
cd "{dir}"
echo start >> starts
recv() {{
  set -- $(dd bs=1 count=4 2>/dev/null | od -An -tu1)
  [ $# -eq 4 ] || exit 0
  dd bs=1 count=$(($1 * 16777216 + $2 * 65536 + $3 * 256 + $4)) >> received 2>/dev/null
  echo >> received
}}
n=0
while [ $n -lt {count} ]; do
  recv
  cat $n
  n=$((n + 1))
done
{rest}
"#,
            count = messages.len()
        );
        let path = self.dir.path().join(PROGRAM);
        fs::write(&path, script).unwrap_or_else(|e| panic!("{e}"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|e| panic!("{e}"));
    }

    fn file(&self, name: &str) -> String {
        fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }

    fn starts(&self) -> usize {
        self.file("starts").lines().count()
    }

    fn request(&mut self, request: Request) {
        self.database
            .request(&mut self.editor, &self.workers, request, None);
    }

    fn run(&mut self, command: &str) {
        self.editor
            .run(command, Invocation::new(Instant::now()))
            .unwrap_or_else(|e| panic!("{e}"));
        self.requests();
    }

    /// A prompt of `command` answered with `line`.
    fn answer(&mut self, command: &str, line: &str) {
        self.run(command);
        for c in line.chars() {
            let key = Key::new(KeyCode::Char(c), Modifiers::NONE);
            self.key(&KeyPress {
                key,
                fallback: None,
                text: Some(c.to_string()),
            });
        }
        self.key(&KeyPress::new(Key::new(KeyCode::Enter, Modifiers::NONE)));
        self.requests();
    }

    fn key(&mut self, press: &KeyPress) {
        self.editor
            .key(press, Instant::now())
            .unwrap_or_else(|e| panic!("{e}"));
    }

    fn requests(&mut self) {
        for request in self.editor.take_requests() {
            self.request(request);
        }
    }

    fn take(&mut self) {
        for done in self.workers.take() {
            self.editor.set_message("");
            self.database.finished(&mut self.editor, done, self.now);
            if let Some(message) = self.editor.message().filter(|said| !said.is_empty()) {
                self.said.push(message.to_owned());
            }
        }
        self.requests();
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + LIMIT;
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; said {:?}",
                self.said
            );
            self.take();
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn until_said(&mut self, message: &str) {
        self.until(message, |f| f.said.iter().any(|said| said == message));
    }

    fn until_idle(&mut self) {
        self.until("the helper's end", |f| !f.database.running());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.database.shutdown();
        self.database.groups.kill_all();
    }
}

fn hello() -> FromHelper {
    FromHelper::Hello {
        version: VERSION.to_owned(),
    }
}

fn opened(session: u64) -> FromHelper {
    FromHelper::Opened {
        session: SessionId(session),
        server: "SQLite 3".to_owned(),
    }
}

fn columns() -> FromHelper {
    FromHelper::Columns {
        run: RunId(1),
        columns: vec![Column::new("x", "", Class::Number, None)],
    }
}

const WAIT: &str = "cat > /dev/null";

fn open(path: &Path, session: u64) -> Request {
    Request::DatabaseOpen {
        session: SessionId(session),
        path: path.to_path_buf(),
        access: Access::default(),
    }
}

#[test]
fn nothing_runs_before_the_first_open() {
    let mut f = Fixture::new();
    f.helper(&[hello()], WAIT);
    for command in [
        "database_statement",
        "database_more",
        "database_cancel",
        "database_disconnect",
        "database_restart",
    ] {
        f.run(command);
    }
    assert!(!f.database.running());
    assert_eq!(f.starts(), 0);
    f.answer("database_open", "a.db");
    f.until("a start", |f| f.starts() == 1);
    assert_eq!(f.database.groups.pids().len(), 1);
}

#[test]
fn a_missing_helper_says_so() {
    let mut f = Fixture::new();
    f.answer("database_open", "a.db");
    f.until_said("querion-db is not installed beside querion");
    f.until_idle();
    assert_eq!(f.database.losses.len(), 0);
    f.helper(&[hello(), opened(2)], WAIT);
    f.answer("database_open", "a.db");
    f.until_said("opened a.db, SQLite 3");
}

#[test]
fn another_version_says_both_and_gets_no_request() {
    let mut f = Fixture::new();
    f.helper(
        &[FromHelper::Hello {
            version: "0.0.1".to_owned(),
        }],
        "recv; exit 0",
    );
    f.answer("database_open", "a.db");
    f.until_said(&format!(
        "querion-db is version 0.0.1, querion is {VERSION}; reinstall querion"
    ));
    f.until_idle();
    assert!(
        !f.file("received").contains("Open"),
        "{}",
        f.file("received")
    );
    assert_eq!(f.database.losses.len(), 0);
    assert_eq!(f.database.groups.pids(), Vec::<i32>::new());
}

#[test]
fn a_statement_goes_there_and_its_result_comes_back() {
    let mut f = Fixture::new();
    let rows = FromHelper::Rows {
        run: RunId(1),
        rows: vec![vec![Cell::text(b"7")]],
        more: true,
    };
    f.helper(&[hello(), opened(1), columns(), rows], WAIT);
    let path = f.dir.path().join("a.db").display().to_string();
    f.answer("database_open", &path);
    f.until_said("opened a.db, SQLite 3");
    f.answer("database_statement", "select 7");
    f.request(Request::DatabaseCancel { run: RunId(1) });
    f.until("the result", |f| {
        f.editor
            .database_grid(f.editor.focused_view().document())
            .is_some()
    });
    let received = f.file("received");
    assert!(
        received.contains(&format!(r#""path":"{path}""#)),
        "{received}"
    );
    assert!(received.contains(r#""sql":"select 7""#), "{received}");
    let document = f.editor.focused_view().document();
    assert!(
        f.editor
            .document(document)
            .is_ok_and(|doc| *doc.text() == "  7")
    );
}

#[test]
fn a_lost_helper_is_one_message_and_starts_again() {
    let mut f = Fixture::new();
    f.helper(
        &[hello(), opened(1), columns()],
        "echo first >&2; echo last >&2; exit 3",
    );
    f.answer("database_open", "a.db");
    f.until_said("opened a.db, SQLite 3");
    let view = f.editor.focused();
    let insert = querion_core::Transaction::new(
        querion_core::ChangeSet::from_edits(0, [querion_core::Edit::insert(0, "kept")])
            .unwrap_or_else(|e| panic!("{e}")),
    );
    f.editor
        .apply(view, &insert, Instant::now())
        .unwrap_or_else(|e| panic!("{e}"));
    f.answer("database_statement", "select 1");
    f.until_said("the database helper stopped; connections closed");
    f.until_idle();
    assert_eq!(
        f.said,
        [
            "opened a.db, SQLite 3",
            "the database helper stopped; connections closed"
        ]
    );
    let document = f.editor.focused_view().document();
    assert!(
        f.editor
            .document(document)
            .is_ok_and(|doc| *doc.text() == "kept")
    );
    assert_eq!(f.editor.undo(view), Ok(true));
    f.run("database_statement");
    assert!(f.editor.prompt().is_none());
    f.helper(&[hello(), opened(2)], WAIT);
    f.said.clear();
    f.answer("database_open", "a.db");
    f.until_said("opened a.db, SQLite 3");
    assert_eq!(f.starts(), 2);
}

#[test]
fn a_killed_helper_says_its_last_line() {
    let mut f = Fixture::new();
    f.helper(&[hello()], "echo first >&2; echo last >&2; exit 3");
    f.request(open(Path::new("/a"), 1));
    let mut ended = None;
    let deadline = Instant::now() + LIMIT;
    while ended.is_none() && Instant::now() < deadline {
        ended = f.workers.take().into_iter().find_map(|done| match done {
            DatabaseDone::Ended { ended, .. } => Some(ended),
            DatabaseDone::Message { .. } | DatabaseDone::Tunnel(_) | DatabaseDone::Docker(_) => {
                None
            }
        });
        thread::sleep(Duration::from_millis(5));
    }
    let Some(Ended::Lost { reason, stderr }) = ended else {
        panic!("{ended:?}");
    };
    assert!(reason.contains("exit status: 3"), "{reason}");
    assert_eq!(stderr.as_deref(), Some("last"));
}

#[test]
fn a_helper_that_talks_nonsense_is_lost() {
    for nonsense in [
        r"printf '\377\377\377\377'",
        r"printf '\0\0\0\002{}'",
        "echo x; exit 0",
    ] {
        let mut f = Fixture::new();
        f.helper(&[hello()], &format!("{nonsense}\n{WAIT}"));
        f.answer("database_open", "a.db");
        f.until_said("the database helper stopped; connections closed");
        f.until_idle();
    }
}

#[test]
fn three_losses_in_a_minute_stop_it_until_a_restart() {
    let mut f = Fixture::new();
    f.helper(&[hello()], "exit 1");
    for n in 1..=LOSSES {
        f.answer("database_open", "a.db");
        f.until("a loss", |f| f.database.losses.len() == n);
        f.until_idle();
    }
    f.now += LOSS_WINDOW * 2;
    f.answer("database_open", "a.db");
    assert_eq!(f.editor.message(), Some(STOPPED));
    assert_eq!(f.starts(), LOSSES);
    f.run("database_restart");
    f.answer("database_open", "a.db");
    f.until("a start", |f| f.starts() == LOSSES + 1);
}

#[test]
fn losses_further_apart_do_not_stop_it() {
    let mut f = Fixture::new();
    f.helper(&[hello()], "exit 1");
    for n in 1..=LOSSES + 1 {
        f.answer("database_open", "a.db");
        f.until("a start", |f| f.starts() == n);
        f.until_idle();
        f.now += LOSS_WINDOW;
    }
}

#[test]
fn messages_of_a_replaced_helper_are_dropped() {
    let mut f = Fixture::new();
    f.helper(&[hello()], WAIT);
    f.answer("database_open", "a.db");
    f.run("database_restart");
    f.answer("database_open", "b.db");
    let message = f.editor.message().map(str::to_owned);
    f.database.finished(
        &mut f.editor,
        DatabaseDone::Message {
            generation: 1,
            message: opened(2),
        },
        f.now,
    );
    f.database.finished(
        &mut f.editor,
        DatabaseDone::Ended {
            generation: 1,
            ended: Ended::Lost {
                reason: String::new(),
                stderr: None,
            },
        },
        f.now,
    );
    assert_eq!(f.editor.message().map(str::to_owned), message);
    assert!(f.database.commands.is_some());
    f.database.finished(
        &mut f.editor,
        DatabaseDone::Message {
            generation: 2,
            message: opened(2),
        },
        f.now,
    );
    assert_eq!(f.editor.message(), Some("opened b.db, SQLite 3"));
}

#[test]
fn closing_its_stdin_ends_it_and_a_deaf_one_is_killed() {
    for rest in [WAIT, "trap '' TERM HUP; sleep 60"] {
        let mut f = Fixture::new();
        f.helper(&[hello(), opened(1)], rest);
        f.answer("database_open", "a.db");
        f.until_said("opened a.db, SQLite 3");
        f.said.clear();
        f.database.shutdown();
        f.until_idle();
        assert_eq!(f.database.groups.pids(), Vec::<i32>::new());
        assert!(f.said.is_empty(), "{:?}", f.said);
    }
}

#[test]
fn what_is_waited_for_shows_and_ends() {
    let mut f = Fixture::new();
    let (loader, recorder) = Recorder::new();
    f.database.set_loader(loader);
    let done = FromHelper::Done {
        run: RunId(1),
        affected: None,
        elapsed_us: 1,
    };
    f.helper(&[hello(), opened(1), done], "recv; exit 1");
    f.answer("database_open", "dir/a.db");
    f.until_said("opened a.db, SQLite 3");
    f.answer("database_statement", "begin");
    f.until_said("done in 1 µs");
    assert_eq!(recorder.said(), ["opening a.db", "running the statement"]);
    assert_eq!(recorder.running(), Vec::<String>::new());
    f.answer("database_statement", "select 1");
    f.until_idle();
    assert_eq!(recorder.running(), Vec::<String>::new());
}

#[test]
fn a_path_that_cannot_be_is_a_failed_open() {
    let mut f = Fixture::new();
    f.editor.take_requests();
    f.request(open(Path::new(""), 1));
    assert!(!f.database.running());
}

#[test]
fn no_message_shows_a_statement_in_debug() {
    let sent = ToHelper::Execute {
        session: SessionId(1),
        run: RunId(1),
        sql: Sql("hunter2".to_owned()),
    };
    assert!(!format!("{sent:?}").contains("hunter2"));
}

/// The helper built above this test, when the whole workspace was.
#[test]
fn the_real_helper_reads_a_file_and_its_loss_is_one_message() {
    let own = std::env::current_exe().unwrap_or_else(|e| panic!("{e}"));
    let built = own.ancestors().map(|dir| dir.join(PROGRAM));
    let Some(program) = built.into_iter().find(|path| path.is_file()) else {
        eprintln!("skipped: no {PROGRAM} beside the tests");
        return;
    };
    let mut f = Fixture::new();
    f.database.program = Some(program);
    // An empty file is a database without tables.
    fs::write(f.dir.path().join("a.db"), "").unwrap_or_else(|e| panic!("{e}"));
    let path = f.dir.path().join("a.db").display().to_string();
    f.answer("database_open", &path);
    f.until("the open", |f| {
        f.said
            .iter()
            .any(|said| said.starts_with("opened a.db, SQLite 3"))
    });
    f.answer(
        "database_statement",
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n LIMIT 201",
    );
    f.until("the last page, read as the view nears it", |f| {
        f.said.iter().any(|said| said.starts_with("201 rows in "))
    });
    let result = f.editor.focused_view().document();
    f.answer(
        "database_statement",
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n",
    );
    thread::sleep(Duration::from_millis(50));
    f.run("database_cancel");
    f.until_said("the statement was cancelled");
    f.answer(
        "database_statement",
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n",
    );
    f.said.clear();
    f.database.groups.kill_all();
    f.until_idle();
    assert_eq!(f.said, ["the database helper stopped; connections closed"]);
    assert!(
        f.editor
            .document(result)
            .is_ok_and(|doc| doc.text().len_lines() == 201)
    );
}

/// Every line logged in this process, at any level.
struct Lines;

static LINES: Mutex<String> = Mutex::new(String::new());

impl log::Log for Lines {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        use std::fmt::Write as _;

        let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
        writeln!(lines, "{}", record.args()).ok();
    }

    fn flush(&self) {}
}

fn secret(ask: u64) -> FromHelper {
    FromHelper::Secret {
        ask: AskId(ask),
        session: SessionId(1),
        prompt: "password for me@shop: ".to_owned(),
    }
}

#[test]
fn a_password_goes_to_the_helper_and_nowhere_else() {
    log::set_logger(&Lines).unwrap_or_else(|e| panic!("{e}"));
    log::set_max_level(log::LevelFilter::Trace);
    let mut f = Fixture::new();
    f.helper(&[hello(), secret(7)], "echo started >&2; recv; exit 3");
    f.answer("database_open", "a.db");
    f.until("the question", |f| f.editor.prompt().is_some());
    for c in "hunter2\u{e9}".chars() {
        f.key(&KeyPress {
            key: Key::new(KeyCode::Char(c), Modifiers::NONE),
            fallback: None,
            text: Some(c.to_string()),
        });
    }
    f.key(&KeyPress::new(Key::new(KeyCode::Enter, Modifiers::NONE)));
    f.requests();
    f.until_said("the database helper stopped; connections closed");
    f.until_idle();
    let received = f.file("received");
    assert!(
        received.contains(r#"{"Answer":{"ask":7,"answer":"68756e74657232c3a9"}}"#),
        "{received}"
    );
    let lines = LINES.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert!(lines.contains("started"), "{lines}");
    for text in [lines, format!("{:?}", f.said)] {
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("68756e74657232"), "{text}");
    }
}

#[test]
fn a_question_s_end_lets_the_open_end() {
    let mut f = Fixture::new();
    let keep = FromHelper::Keep {
        ask: AskId(8),
        session: SessionId(1),
    };
    f.helper(&[hello(), secret(7), keep], WAIT);
    f.answer("database_open", "a.db");
    f.until("the question", |f| f.editor.prompt().is_some());
    f.key(&KeyPress::new(Key::new(KeyCode::Esc, Modifiers::NONE)));
    f.requests();
    f.until("the next question", |f| f.editor.prompt().is_some());
    f.request(Request::DatabaseKeep {
        ask: AskId(8),
        keep: true,
    });
    f.request(Request::DatabaseClose {
        session: SessionId(1),
    });
    f.database.shutdown();
    f.until_idle();
    let received = f.file("received");
    assert!(
        received.contains(r#"{"Answer":{"ask":7,"answer":null}}"#),
        "{received}"
    );
}

#[test]
fn the_keyring_s_passwords_start_the_helper_and_show() {
    let mut f = Fixture::new();
    let (loader, recorder) = Recorder::new();
    f.database.set_loader(loader);
    let item = KeyringItem {
        label: "Querion: shop".to_owned(),
        ..KeyringItem::default()
    };
    f.helper(
        &[
            hello(),
            FromHelper::Passwords {
                items: vec![item.clone()],
            },
            FromHelper::Forgotten { item },
        ],
        WAIT,
    );
    f.run("database_forget_password");
    f.until("the picker", |f| f.editor.picker().is_some());
    assert_eq!(recorder.running(), Vec::<String>::new());
    f.key(&KeyPress::new(Key::new(KeyCode::Enter, Modifiers::NONE)));
    f.key(&KeyPress {
        key: Key::new(KeyCode::Char('y'), Modifiers::NONE),
        fallback: None,
        text: Some("y".to_owned()),
    });
    f.requests();
    f.until_said("forgot the password of shop");
    assert_eq!(
        recorder.said(),
        ["asking the keyring", "asking the keyring"]
    );
    assert_eq!(recorder.running(), Vec::<String>::new());
    assert!(f.file("received").contains(r#"{"Forget":{"item":"#));
}

#[test]
fn a_password_stored_goes_to_the_helper_wiped_and_in_hex() {
    let mut f = Fixture::new();
    let (loader, recorder) = Recorder::new();
    f.database.set_loader(loader);
    let item = KeyringItem {
        label: "Querion: shop".to_owned(),
        ..KeyringItem::default()
    };
    f.helper(
        &[
            hello(),
            FromHelper::Has {
                item: item.clone(),
                kept: Some(false),
            },
            FromHelper::Stored {
                item: item.clone(),
                error: None,
            },
        ],
        WAIT,
    );
    f.request(Request::DatabaseHas { item: item.clone() });
    f.request(Request::DatabaseStore {
        item,
        password: querion_editor::Answer::new("hunter2".to_owned()),
    });
    f.until("the keyring's answers", |f| {
        f.file("received").contains("Store") && recorder.running().is_empty()
    });
    let received = f.file("received");
    assert!(received.contains(r#"{"Has":{"item":"#), "{received}");
    assert!(
        received.contains(r#""password":"68756e74657232""#),
        "{received}"
    );
    assert!(!received.contains("hunter2"));
    assert_eq!(
        recorder.said(),
        ["asking the keyring", "asking the keyring"]
    );
}

#[test]
fn connections_become_targets_with_their_files_under_home() {
    let parsed = querion_config::Databases::parse(
        "[connections.shop]\n\
         engine = \"postgres\"\n\
         host = \"/run/postgresql\"\n\
         user = \"me\"\n\
         [connections.far]\n\
         engine = \"postgres\"\n\
         host = \"db\"\n\
         port = 6432\n\
         user = \"me\"\n\
         database = \"shop\"\n\
         tls = \"verify\"\n\
         ca = \"~/ca.pem\"\n\
         client-cert = \"/c/me.pem\"\n\
         client-key = \"~/me.key\"\n\
         keyring = true\n\
         [connections.local]\n\
         engine = \"sqlite\"\n\
         path = \"~/a.db\"\n\
         [connections.maria]\n\
         engine = \"mysql\"\n\
         socket = \"/run/mysqld/mysqld.sock\"\n\
         user = \"me\"\n",
        Path::new("/c/databases.toml"),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    let home = Some(OsStr::new("/home/u"));
    let of = |name: &str| {
        let connection = parsed.get(name).unwrap_or_else(|| panic!("{name}"));
        target(connection, home)
    };
    let file = |path: &str| Some(FilePath(PathBuf::from(path)));
    assert_eq!(
        of("shop"),
        Ok(Target::Postgres(Server {
            name: "shop".to_owned(),
            host: "/run/postgresql".to_owned(),
            port: 5432,
            user: "me".to_owned(),
            database: None,
            tls: None,
            ca: None,
            client: None,
            keyring: false,
            tunnel: None,
            docker: None,
        }))
    );
    assert_eq!(
        of("far"),
        Ok(Target::Postgres(Server {
            name: "far".to_owned(),
            host: "db".to_owned(),
            port: 6432,
            user: "me".to_owned(),
            database: Some("shop".to_owned()),
            tls: Some(TlsMode::Verify),
            ca: file("/home/u/ca.pem"),
            client: Some(ClientCertificate {
                cert: FilePath(PathBuf::from("/c/me.pem")),
                key: FilePath(PathBuf::from("/home/u/me.key")),
            }),
            keyring: true,
            tunnel: None,
            docker: None,
        }))
    );
    assert_eq!(
        of("maria"),
        Ok(Target::Mysql(Server {
            name: "maria".to_owned(),
            host: "/run/mysqld/mysqld.sock".to_owned(),
            port: 3306,
            user: "me".to_owned(),
            database: None,
            tls: None,
            ca: None,
            client: None,
            keyring: false,
            tunnel: None,
            docker: None,
        }))
    );
    assert_eq!(
        of("local"),
        Ok(Target::Sqlite {
            path: PathBuf::from("/home/u/a.db"),
        })
    );
    let local = parsed.get("local").unwrap_or_else(|| panic!("local"));
    assert_eq!(
        target(local, None),
        Err("~/a.db: HOME is not set".to_owned())
    );
}

#[test]
fn a_socket_behind_ssh_is_forwarded_to_its_file() {
    let databases = ok_parse(
        "[connections.p]\nengine = \"postgres\"\nhost = \"/run/postgresql/\"\nport = 5433\n\
         user = \"me\"\nssh = \"deploy@db1\"\n\
         [connections.m]\nengine = \"mysql\"\nsocket = \"/run/mysqld/mysqld.sock\"\n\
         user = \"me\"\nssh = \"db1\"\n\
         [connections.t]\nengine = \"postgres\"\nuser = \"me\"\nssh = \"db1\"\n",
    );
    let to = |name: &str| {
        let connection = databases.get(name).unwrap_or_else(|| panic!("no {name}"));
        route(connection).map(|(route, ssh)| (route.to, ssh))
    };
    assert_eq!(
        to("p"),
        Some((
            Remote::Socket("/run/postgresql/.s.PGSQL.5433".to_owned()),
            "deploy@db1".to_owned()
        ))
    );
    assert_eq!(
        to("m"),
        Some((
            Remote::Socket("/run/mysqld/mysqld.sock".to_owned()),
            "db1".to_owned()
        ))
    );
    assert_eq!(
        to("t"),
        Some((
            Remote::Tcp {
                host: "127.0.0.1".to_owned(),
                port: 5432
            },
            "db1".to_owned()
        ))
    );
}

fn ok_parse(text: &str) -> querion_config::Databases {
    querion_config::Databases::parse(text, Path::new("databases.toml"))
        .unwrap_or_else(|errors| panic!("{errors:?}"))
}
