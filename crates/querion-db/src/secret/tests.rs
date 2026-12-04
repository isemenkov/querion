use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use querion_db_protocol::{
    Access, AskId, Framer, FromHelper, Of, RunId, SessionId, Sql, Target, ToHelper, decode, encode,
    encode_wiped,
};

use super::keyring::{Desktop, Keyring, Service};
use super::*;
use crate::session::{Mail, Out, Sessions};

const LIMIT: Duration = Duration::from_secs(10);
const SESSION: SessionId = SessionId(1);
/// What the fake server takes.
const RIGHT: &str = "hunter2-right";

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "querion-db-secret-{}-{}",
            process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
        Self(dir)
    }

    fn file(&self, name: &str, text: &str, mode: u32) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap_or_else(|err| panic!("{err}"));
        fs::set_permissions(&path, fs::Permissions::from_mode(mode))
            .unwrap_or_else(|err| panic!("{err}"));
        path
    }

    fn files(&self) -> Files {
        Files {
            home: Some(self.0.clone()),
            pgpass: None,
        }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn account() -> Account {
    Account {
        name: "shop".to_owned(),
        engine: Engine::Postgres,
        host: "db".to_owned(),
        port: 5432,
        user: "me".to_owned(),
        database: "shop".to_owned(),
        ssh: None,
        keyring: false,
        docker: None,
    }
}

fn password(text: &str) -> Password {
    Password::from(Zeroizing::new(text.as_bytes().to_vec()))
}

/// A server that wants a password, or none, and what it was tried with.
#[derive(Clone, Default)]
struct Server {
    open_to_all: bool,
    down: bool,
    tried: Arc<Mutex<Vec<Option<String>>>>,
}

impl Server {
    fn connect(&self, password: Option<&Password>) -> Result<((), String), Refused> {
        let text = password.map(Password::text);
        lock(&self.tried).push(text.clone());
        if self.down {
            return Err(Refused::Other(Error::new("connection refused")));
        }
        match text.as_deref() {
            Some(RIGHT) => {}
            _ if self.open_to_all => {}
            None => return Err(Refused::Password(Error::new("no password supplied"))),
            Some(_) => {
                return Err(Refused::Password(
                    Error::new("password authentication failed").with_code("28P01"),
                ));
            }
        }
        Ok(((), "Fake 1".to_owned()))
    }

    fn tried(&self) -> Vec<Option<String>> {
        lock(&self.tried).clone()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Kept {
    items: BTreeMap<KeyringItem, String>,
    failure: Option<Failure>,
    looked: usize,
}

/// A keyring in memory.
#[derive(Clone, Default)]
struct FakeKeyring {
    kept: Arc<Mutex<Kept>>,
    /// A call waits while it is held.
    gate: Arc<Mutex<()>>,
}

impl FakeKeyring {
    fn with(text: &str) -> Self {
        let keyring = Self::default();
        lock(&keyring.kept)
            .items
            .insert(account().item(), text.to_owned());
        keyring
    }

    fn failing(failure: Failure) -> Self {
        let keyring = Self::default();
        lock(&keyring.kept).failure = Some(failure);
        keyring
    }

    fn kept(&self) -> Vec<String> {
        lock(&self.kept).items.values().cloned().collect()
    }

    fn call(&self) -> Result<MutexGuard<'_, Kept>, Failure> {
        let mut kept = lock(&self.kept);
        kept.looked += 1;
        drop(kept);
        drop(lock(&self.gate));
        let kept = lock(&self.kept);
        match &kept.failure {
            Some(failure) => Err(failure.clone()),
            None => Ok(kept),
        }
    }
}

impl Service for FakeKeyring {
    fn find(&self, item: &KeyringItem) -> Result<Option<Password>, Failure> {
        Ok(self.call()?.items.get(item).map(|text| password(text)))
    }

    fn keep(&self, item: &KeyringItem, password: &Password) -> Result<(), Failure> {
        self.call()?.items.insert(item.clone(), password.text());
        Ok(())
    }

    fn has(&self, item: &KeyringItem) -> Result<bool, Failure> {
        Ok(self.call()?.items.contains_key(item))
    }

    fn list(&self) -> Result<Vec<KeyringItem>, Failure> {
        Ok(self.call()?.items.keys().cloned().collect())
    }

    fn forget(&self, item: &KeyringItem) -> Result<(), Failure> {
        self.call()?.items.remove(item);
        Ok(())
    }
}

fn serve(account: &Account, files: &Files, server: &Server, mailbox: &Mailbox) {
    let connect = |password: Option<&Password>| server.connect(password);
    let Some(opened) = open(account, files, mailbox, connect) else {
        return;
    };
    let ((), kept) = (opened.connection, opened.password);
    while let Some(mail) = mailbox.next() {
        if let Mail::Execute { run, .. } = mail {
            // What a reconnect would be given.
            let affected = kept.as_ref().map(|password| password.bytes().len() as u64);
            mailbox.end(
                run,
                &FromHelper::Done {
                    run,
                    affected,
                    elapsed_us: 0,
                },
            );
        }
    }
}

/// A helper whose sessions are all of one account.
struct Helper {
    take: Box<dyn FnMut(ToHelper)>,
    frames: Receiver<Vec<u8>>,
    server: Server,
}

impl Helper {
    fn new(account: Account, files: Files, server: &Server, keyring: &FakeKeyring) -> Self {
        let (sender, frames) = channel();
        let of = server.clone();
        let mut sessions = Sessions::new(
            Out::new(sender),
            Keyring::new(keyring.clone()),
            move |_: &Target, _: Access, mailbox: &Mailbox| serve(&account, &files, &of, mailbox),
        );
        let mut helper = Self {
            take: Box::new(move |message| sessions.take(message)),
            frames,
            server: server.clone(),
        };
        helper.open(SESSION);
        helper
    }

    fn open(&mut self, session: SessionId) {
        (self.take)(ToHelper::Open {
            session,
            target: Target::Sqlite { path: "x".into() },
            access: Access::default(),
        });
    }

    fn next(&self) -> FromHelper {
        next(&self.frames)
    }

    fn quiet(&self) {
        let got = self.frames.recv_timeout(Duration::from_millis(100));
        assert!(got.is_err(), "{got:?}");
    }

    /// The question asked next, of a prompt of this text.
    fn asked(&self, text: &str) -> AskId {
        match self.next() {
            FromHelper::Secret {
                ask,
                session: SESSION,
                prompt,
            } => {
                assert_eq!(prompt, text);
                ask
            }
            other => panic!("{other:?}"),
        }
    }

    fn answer(&mut self, ask: AskId, text: &str) {
        (self.take)(answer(ask, text));
    }

    fn opened(&self) {
        assert_eq!(self.next(), opened());
    }

    fn noticed(&self, text: &str) {
        assert_eq!(
            self.next(),
            FromHelper::Notice {
                session: SESSION,
                text: text.to_owned(),
            }
        );
    }

    fn failed(&self) -> Error {
        match self.next() {
            FromHelper::Failed {
                of: Of::Session(SESSION),
                error,
            } => error,
            other => panic!("{other:?}"),
        }
    }

    fn tried(&self, passwords: &[Option<&str>]) {
        let tried = self.server.tried();
        let tried: Vec<_> = tried.iter().map(Option::as_deref).collect();
        assert_eq!(tried, passwords);
    }

    /// A statement's answer: the length of the password the session has.
    fn kept_len(&mut self) -> Option<u64> {
        (self.take)(execute(1));
        match self.next() {
            FromHelper::Done { affected, .. } => affected,
            other => panic!("{other:?}"),
        }
    }
}

fn next(frames: &Receiver<Vec<u8>>) -> FromHelper {
    let frame = frames
        .recv_timeout(LIMIT)
        .unwrap_or_else(|err| panic!("{err}"));
    decode(&frame[4..]).unwrap_or_else(|err| panic!("{err}"))
}

fn answer(ask: AskId, text: &str) -> ToHelper {
    ToHelper::Answer {
        ask,
        answer: Some(Answer::new(Zeroizing::new(text.as_bytes().to_vec()))),
    }
}

fn execute(run: u64) -> ToHelper {
    ToHelper::Execute {
        session: SESSION,
        run: RunId(run),
        sql: Sql("select 1".to_owned()),
    }
}

fn opened() -> FromHelper {
    FromHelper::Opened {
        session: SESSION,
        server: "Fake 1".to_owned(),
    }
}

const PROMPT: &str = "password for me@shop: ";
const AGAIN: &str = "refused; password for me@shop: ";

fn pgpass(dir: &TestDir, text: &str) -> PathBuf {
    dir.file(".pgpass", &format!("db:5432:shop:me:{text}\n"), 0o600)
}

fn with_keyring() -> Account {
    Account {
        keyring: true,
        ..account()
    }
}

#[test]
fn the_password_file_alone_opens() {
    let dir = TestDir::new();
    pgpass(&dir, RIGHT);
    let mut helper = Helper::new(
        account(),
        dir.files(),
        &Server::default(),
        &FakeKeyring::default(),
    );
    helper.opened();
    assert_eq!(helper.kept_len(), Some(RIGHT.len() as u64));
    helper.tried(&[Some(RIGHT)]);
}

#[test]
fn the_keyring_alone_opens() {
    let dir = TestDir::new();
    let keyring = FakeKeyring::with(RIGHT);
    let mut helper = Helper::new(with_keyring(), dir.files(), &Server::default(), &keyring);
    helper.opened();
    assert_eq!(helper.kept_len(), Some(RIGHT.len() as u64));
    helper.tried(&[Some(RIGHT)]);
    helper.quiet();
}

#[test]
fn the_keyring_is_left_alone_unless_it_is_on() {
    let dir = TestDir::new();
    let keyring = FakeKeyring::with(RIGHT);
    let mut helper = Helper::new(account(), dir.files(), &Server::default(), &keyring);
    let ask = helper.asked(PROMPT);
    helper.answer(ask, RIGHT);
    helper.opened();
    helper.quiet();
    assert_eq!(lock(&keyring.kept).looked, 0);
}

#[test]
fn the_prompt_alone_opens_and_offers_the_keyring() {
    for keep in [true, false] {
        let dir = TestDir::new();
        let keyring = FakeKeyring::default();
        let mut helper = Helper::new(with_keyring(), dir.files(), &Server::default(), &keyring);
        let ask = helper.asked(PROMPT);
        helper.answer(ask, RIGHT);
        helper.opened();
        let FromHelper::Keep {
            ask,
            session: SESSION,
        } = helper.next()
        else {
            panic!("not asked");
        };
        assert_eq!(
            helper.kept_len(),
            Some(RIGHT.len() as u64),
            "works while the question is open"
        );
        (helper.take)(ToHelper::Kept { ask, keep });
        if keep {
            helper.noticed("the password is kept in the keyring");
            assert_eq!(keyring.kept(), [RIGHT]);
        } else {
            helper.quiet();
            assert_eq!(keyring.kept(), [""; 0]);
        }
        (helper.take)(ToHelper::Kept { ask, keep: true });
        helper.quiet();
        helper.tried(&[None, Some(RIGHT)]);
    }
}

#[test]
fn a_server_that_wants_none_is_not_asked_for_one() {
    let dir = TestDir::new();
    let server = Server {
        open_to_all: true,
        ..Server::default()
    };
    let mut helper = Helper::new(
        with_keyring(),
        dir.files(),
        &server,
        &FakeKeyring::default(),
    );
    helper.opened();
    assert_eq!(helper.kept_len(), None);
    helper.tried(&[None]);
}

#[test]
fn a_refused_password_falls_to_the_next_source() {
    let dir = TestDir::new();
    pgpass(&dir, "stale");
    let keyring = FakeKeyring::with("old");
    let mut helper = Helper::new(with_keyring(), dir.files(), &Server::default(), &keyring);
    let ask = helper.asked(AGAIN);
    helper.tried(&[Some("stale"), Some("old")]);
    helper.answer(ask, RIGHT);
    helper.opened();
    helper.noticed(
        "the server refused the password in ~/.pgpass; \
         the server refused the password in the keyring",
    );
    assert!(matches!(helper.next(), FromHelper::Keep { .. }));
    helper.tried(&[Some("stale"), Some("old"), Some(RIGHT)]);
}

#[test]
fn a_refused_password_is_never_tried_twice() {
    let dir = TestDir::new();
    pgpass(&dir, "stale");
    let keyring = FakeKeyring::with("stale");
    let mut helper = Helper::new(with_keyring(), dir.files(), &Server::default(), &keyring);
    for typed in ["stale", "wrong", "wrong"] {
        let ask = helper.asked(AGAIN);
        helper.answer(ask, typed);
    }
    assert_eq!(helper.failed().message, "password authentication failed");
    helper.tried(&[Some("stale"), Some("wrong")]);
}

#[test]
fn three_refusals_end_with_the_server_s_error() {
    let dir = TestDir::new();
    let mut helper = Helper::new(
        account(),
        dir.files(),
        &Server::default(),
        &FakeKeyring::default(),
    );
    for (prompt, typed) in [(PROMPT, "a"), (AGAIN, "b"), (AGAIN, "c")] {
        let ask = helper.asked(prompt);
        helper.answer(ask, typed);
    }
    let error = helper.failed();
    assert_eq!(error.message, "password authentication failed");
    assert_eq!(error.code.as_deref(), Some("28P01"));
    assert_eq!(error.hint, None);
    helper.tried(&[None, Some("a"), Some("b"), Some("c")]);
    helper.quiet();
}

#[test]
fn a_refused_question_cancels_the_open() {
    let dir = TestDir::new();
    let path = pgpass(&dir, "stale");
    fs::set_permissions(path, fs::Permissions::from_mode(0o644))
        .unwrap_or_else(|err| panic!("{err}"));
    let mut helper = Helper::new(
        account(),
        dir.files(),
        &Server::default(),
        &FakeKeyring::default(),
    );
    let ask = helper.asked(PROMPT);
    (helper.take)(ToHelper::Answer { ask, answer: None });
    let error = helper.failed();
    assert_eq!(error.message, "cancelled");
    assert_eq!(
        error.hint.as_deref(),
        Some("~/.pgpass is ignored: group or others have access to it; chmod 600 it")
    );
}

#[test]
fn another_error_asks_for_nothing() {
    let dir = TestDir::new();
    pgpass(&dir, RIGHT);
    let server = Server {
        down: true,
        ..Server::default()
    };
    let helper = Helper::new(account(), dir.files(), &server, &FakeKeyring::default());
    assert_eq!(helper.failed().message, "connection refused");
    helper.tried(&[Some(RIGHT)]);
}

#[test]
fn closing_a_session_drops_its_question() {
    let dir = TestDir::new();
    let mut helper = Helper::new(
        account(),
        dir.files(),
        &Server::default(),
        &FakeKeyring::default(),
    );
    let ask = helper.asked(PROMPT);
    (helper.take)(ToHelper::CloseSession { session: SESSION });
    helper.answer(ask, RIGHT);
    helper.quiet();
    helper.tried(&[None]);
}

#[test]
fn closing_a_session_does_not_wait_for_the_keyring() {
    let dir = TestDir::new();
    let keyring = FakeKeyring::default();
    let gate = Arc::clone(&keyring.gate);
    let held = lock(&gate);
    let server = Server::default();
    let mut helper = Helper::new(with_keyring(), dir.files(), &server, &keyring);
    (helper.take)(ToHelper::CloseSession { session: SESSION });
    drop(held);
    helper.quiet();
    helper.tried(&[]);
}

#[test]
fn a_statement_sent_while_a_question_is_open_runs_after_it() {
    let dir = TestDir::new();
    let mut helper = Helper::new(
        account(),
        dir.files(),
        &Server::default(),
        &FakeKeyring::default(),
    );
    let ask = helper.asked(PROMPT);
    (helper.take)(execute(7));
    helper.answer(AskId(ask.0 + 9), "nobody asked");
    helper.answer(ask, RIGHT);
    helper.opened();
    assert_eq!(
        helper.next(),
        FromHelper::Done {
            run: RunId(7),
            affected: Some(RIGHT.len() as u64),
            elapsed_us: 0,
        }
    );
}

#[test]
fn no_keyring_is_said_once() {
    let dir = TestDir::new();
    let keyring = FakeKeyring::failing(Failure::NoService);
    let mut helper = Helper::new(with_keyring(), dir.files(), &Server::default(), &keyring);
    let ask = helper.asked(PROMPT);
    helper.answer(ask, RIGHT);
    helper.opened();
    helper.noticed("no keyring is running");
    helper.quiet();
    helper.open(SESSION);
    let ask = helper.asked(PROMPT);
    helper.answer(ask, RIGHT);
    helper.opened();
    helper.quiet();
    (helper.take)(ToHelper::Passwords);
    assert_eq!(
        helper.next(),
        FromHelper::KeyringFailed {
            error: Error::new("no keyring is running"),
        }
    );
}

#[test]
fn a_keyring_left_locked_asks_for_the_password() {
    let dir = TestDir::new();
    let keyring = FakeKeyring::failing(Failure::Dismissed);
    let mut helper = Helper::new(with_keyring(), dir.files(), &Server::default(), &keyring);
    let ask = helper.asked(PROMPT);
    helper.answer(ask, RIGHT);
    helper.opened();
    let FromHelper::Keep { ask, .. } = helper.next() else {
        panic!("not asked");
    };
    (helper.take)(ToHelper::Kept { ask, keep: true });
    helper.noticed("the keyring stayed locked");
}

#[test]
fn kept_passwords_are_listed_and_forgotten() {
    let dir = TestDir::new();
    let keyring = FakeKeyring::with(RIGHT);
    let mut helper = Helper::new(account(), dir.files(), &Server::default(), &keyring);
    helper.asked(PROMPT);
    let item = account().item();
    assert_eq!(item.label, "Querion: shop");
    (helper.take)(ToHelper::Passwords);
    assert_eq!(
        helper.next(),
        FromHelper::Passwords {
            items: vec![item.clone()],
        }
    );
    (helper.take)(ToHelper::Forget { item: item.clone() });
    assert_eq!(helper.next(), FromHelper::Forgotten { item });
    assert_eq!(keyring.kept(), [""; 0]);
}

#[test]
fn a_password_given_is_stored_and_had_without_its_text() {
    let dir = TestDir::new();
    let keyring = FakeKeyring::default();
    let mut helper = Helper::new(account(), dir.files(), &Server::default(), &keyring);
    helper.asked(PROMPT);
    let item = account().item();
    (helper.take)(ToHelper::Has { item: item.clone() });
    assert_eq!(
        helper.next(),
        FromHelper::Has {
            item: item.clone(),
            kept: Some(false),
        }
    );
    (helper.take)(ToHelper::Store {
        item: item.clone(),
        password: Answer::new(Zeroizing::new(RIGHT.as_bytes().to_vec())),
    });
    assert_eq!(
        helper.next(),
        FromHelper::Stored {
            item: item.clone(),
            error: None,
        }
    );
    assert_eq!(keyring.kept(), [RIGHT]);
    (helper.take)(ToHelper::Has { item: item.clone() });
    assert_eq!(
        helper.next(),
        FromHelper::Has {
            item,
            kept: Some(true),
        }
    );
}

#[test]
fn a_store_without_a_keyring_says_why() {
    let dir = TestDir::new();
    let keyring = FakeKeyring::failing(Failure::NoService);
    let mut helper = Helper::new(account(), dir.files(), &Server::default(), &keyring);
    helper.asked(PROMPT);
    let item = account().item();
    (helper.take)(ToHelper::Store {
        item: item.clone(),
        password: Answer::new(Zeroizing::new(b"p".to_vec())),
    });
    assert_eq!(
        helper.next(),
        FromHelper::Stored {
            item: item.clone(),
            error: Some("no keyring is running".to_owned()),
        }
    );
    (helper.take)(ToHelper::Has { item: item.clone() });
    assert_eq!(helper.next(), FromHelper::Has { item, kept: None });
}

#[test]
fn the_same_address_behind_two_ssh_hosts_is_two_items() {
    let behind = |ssh: Option<&str>| {
        Account {
            ssh: ssh.map(str::to_owned),
            ..account()
        }
        .item()
    };
    assert_eq!(behind(None).ssh, "");
    assert_ne!(behind(None), behind(Some("a")));
    assert_ne!(behind(Some("a")), behind(Some("b")));
}

fn find(files: &Files, account: &Account) -> (Option<String>, Vec<String>) {
    let mut notices = Vec::new();
    let found = files.find(account, &mut notices);
    (found.map(|found| found.password.text()), notices)
}

#[test]
fn a_pgpass_others_have_access_to_is_ignored() {
    for (mode, used) in [
        (0o600, true),
        (0o400, true),
        (0o640, false),
        (0o644, false),
        (0o610, false),
    ] {
        let dir = TestDir::new();
        dir.file(".pgpass", "*:*:*:*:p", mode);
        let (found, notices) = find(&dir.files(), &account());
        assert_eq!(found.is_some(), used, "{mode:o}");
        assert_eq!(notices.is_empty(), used, "{mode:o}");
    }
}

#[test]
fn a_my_cnf_others_can_write_is_ignored_and_one_they_can_read_noticed() {
    let account = Account {
        engine: Engine::Mysql,
        ..account()
    };
    for (mode, used, notice) in [
        (0o600, true, None),
        (0o644, true, Some("others can read ~/.my.cnf; chmod 600 it")),
        (
            0o666,
            false,
            Some("~/.my.cnf is ignored: others can write it; chmod 600 it"),
        ),
    ] {
        let dir = TestDir::new();
        dir.file(".my.cnf", "[client]\npassword=p\n", mode);
        let (found, notices) = find(&dir.files(), &account);
        assert_eq!(found.is_some(), used, "{mode:o}");
        assert_eq!(notices.first().map(String::as_str), notice, "{mode:o}");
    }
    let dir = TestDir::new();
    dir.file(".my.cnf", "password=p\n", 0o600);
    assert_eq!(
        find(&dir.files(), &account),
        (
            None,
            vec!["~/.my.cnf is ignored: line 1 is wrong".to_owned()]
        )
    );
    dir.file(".my.cnf", "[client]\npassword=\n", 0o644);
    assert_eq!(find(&dir.files(), &account), (None, vec![]));
}

#[test]
fn pgpassfile_is_read_instead() {
    let dir = TestDir::new();
    dir.file(".pgpass", "*:*:*:*:home", 0o600);
    let path = dir.file("other", "*:*:*:*:other", 0o600);
    let files = Files {
        pgpass: Some(path),
        ..dir.files()
    };
    assert_eq!(find(&files, &account()).0.as_deref(), Some("other"));
    let missing = Files {
        pgpass: Some(dir.0.join("missing")),
        ..dir.files()
    };
    assert_eq!(find(&missing, &account()), (None, vec![]));
    assert_eq!(find(&Files::default(), &account()), (None, vec![]));
    let env = Files::from_env();
    assert_eq!(
        env.pgpass.as_deref(),
        std::env::var_os("PGPASSFILE").as_deref().map(Path::new)
    );
}

#[test]
fn what_is_no_regular_file_is_ignored() {
    let dir = TestDir::new();
    fs::create_dir(dir.0.join(".pgpass")).unwrap_or_else(|err| panic!("{err}"));
    let ignored = (None, vec!["~/.pgpass is ignored: not a file".to_owned()]);
    assert_eq!(find(&dir.files(), &account()), ignored);
    let pipe = dir.0.join("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status();
    assert!(made.is_ok_and(|status| status.success()));
    let files = Files {
        pgpass: Some(pipe.clone()),
        ..dir.files()
    };
    let notice = format!("{} is ignored: not a file", pipe.display());
    assert_eq!(find(&files, &account()), (None, vec![notice]));
}

#[test]
fn a_socket_directory_is_localhost_too() {
    let dir = TestDir::new();
    dir.file(
        ".pgpass",
        "localhost:*:*:*:local\n/srv/pg:*:*:*:own\n",
        0o600,
    );
    let at = |host: &str| {
        let account = Account {
            host: host.to_owned(),
            ..account()
        };
        find(&dir.files(), &account).0
    };
    for host in [
        "",
        "localhost",
        "/run/postgresql",
        "/var/run/postgresql",
        "/tmp",
    ] {
        assert_eq!(at(host).as_deref(), Some("local"), "{host}");
    }
    assert_eq!(at("/srv/pg").as_deref(), Some("own"));
    assert_eq!(at("/srv/other"), None);
}

#[test]
fn no_database_is_the_one_named_after_the_user() {
    let dir = TestDir::new();
    dir.file(".pgpass", "db:5432:me:me:p", 0o600);
    let account = Account {
        database: String::new(),
        ..account()
    };
    assert_eq!(find(&dir.files(), &account).0.as_deref(), Some("p"));
}

#[test]
fn a_local_entry_does_not_go_through_a_tunnel() {
    let dir = TestDir::new();
    dir.file(".pgpass", "*:*:*:*:p", 0o600);
    dir.file(".my.cnf", "[client]\npassword=p", 0o600);
    let at = |engine, host: &str, ssh: Option<&str>| {
        let account = Account {
            engine,
            host: host.to_owned(),
            ssh: ssh.map(str::to_owned),
            ..account()
        };
        find(&dir.files(), &account).0.is_some()
    };
    for host in [
        "",
        "localhost",
        "LocalHost",
        "127.0.0.1",
        "127.9.9.9",
        "::1",
        "[::1]",
        "::ffff:127.0.0.1",
        "/run/postgresql",
    ] {
        assert!(at(Engine::Postgres, host, None), "{host}");
        assert!(!at(Engine::Postgres, host, Some("box")), "{host}");
        assert!(at(Engine::Mysql, host, Some("box")), "{host}");
    }
    for host in ["db", "10.0.0.1", "localhost.example.com"] {
        assert!(at(Engine::Postgres, host, Some("box")), "{host}");
    }
}

#[test]
fn debug_shows_no_password() {
    assert_eq!(format!("{:?}", password("hunter2")), "Password(..)");
    let message = answer(AskId(1), "hunter2");
    assert!(!format!("{message:?}").contains("hunter2"));
}

const CHILD_ENV: &str = "QUERION_DB_TEST_SOCKET";
const CHILD_HOME: &str = "QUERION_DB_TEST_HOME";

/// The helper process of `nothing_of_a_password_is_written`: not a test
/// when run by itself.
#[test]
fn fake_helper_process() {
    let (Some(socket), Some(home)) = (std::env::var_os(CHILD_ENV), std::env::var_os(CHILD_HOME))
    else {
        return;
    };
    crate::hide_panic_messages();
    let mut stream = UnixStream::connect(socket).unwrap_or_else(|err| panic!("{err}"));
    let mut written = stream.try_clone().unwrap_or_else(|err| panic!("{err}"));
    let (sender, frames) = channel::<Vec<u8>>();
    thread::spawn(move || {
        for frame in frames {
            written.write_all(&frame).ok();
        }
    });
    let out = Out::new(sender);
    let files = Files {
        home: Some(home.into()),
        pgpass: None,
    };
    let server = Server::default();
    let sessions = Sessions::new(
        out.clone(),
        Keyring::new(FakeKeyring::with("hunter2-kept")),
        move |_: &Target, _: Access, mailbox: &Mailbox| {
            serve(&with_keyring(), &files, &server, mailbox);
            panic!("{}", RIGHT);
        },
    );
    let read = crate::read(&mut stream, &out, sessions);
    eprintln!("{read:?}");
}

#[test]
fn nothing_of_a_password_is_written() {
    let dir = TestDir::new();
    pgpass(&dir, "hunter2-file");
    let socket = dir.0.join("socket");
    let listener = UnixListener::bind(&socket).unwrap_or_else(|err| panic!("{err}"));
    let own = std::env::current_exe().unwrap_or_else(|err| panic!("{err}"));
    let child = Command::new(own)
        .args([
            "--exact",
            "secret::tests::fake_helper_process",
            "--nocapture",
        ])
        .env(CHILD_ENV, &socket)
        .env(CHILD_HOME, &dir.0)
        .env("RUST_BACKTRACE", "full")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|err| panic!("{err}"));
    let (mut stream, _) = listener.accept().unwrap_or_else(|err| panic!("{err}"));
    let (said, frames) = channel::<Vec<u8>>();
    let mut reader = stream.try_clone().unwrap_or_else(|err| panic!("{err}"));
    thread::spawn(move || frames_of(&mut reader, &said));
    let mut send = |message: &ToHelper| {
        let frame = encode_wiped(message).unwrap_or_else(|err| panic!("{err}"));
        stream
            .write_all(&frame)
            .unwrap_or_else(|err| panic!("{err}"));
    };
    let mut heard = String::new();
    let mut next = || {
        let frame = frames
            .recv_timeout(LIMIT)
            .unwrap_or_else(|err| panic!("{err}"));
        heard.push_str(&String::from_utf8_lossy(&frame));
        decode::<FromHelper>(&frame).unwrap_or_else(|err| panic!("{err}"))
    };
    send(&ToHelper::Hello {
        version: crate::VERSION.to_owned(),
    });
    assert!(matches!(next(), FromHelper::Hello { .. }));
    send(&ToHelper::Open {
        session: SESSION,
        target: Target::Sqlite { path: "x".into() },
        access: Access::default(),
    });
    for typed in ["hunter2-typed", RIGHT] {
        let FromHelper::Secret { ask, .. } = next() else {
            panic!("not asked");
        };
        send(&answer(ask, typed));
    }
    assert_eq!(next(), opened());
    assert!(matches!(next(), FromHelper::Notice { .. }));
    let FromHelper::Keep { ask, .. } = next() else {
        panic!("not offered");
    };
    send(&ToHelper::Kept { ask, keep: true });
    assert!(matches!(next(), FromHelper::Notice { .. }));
    send(&ToHelper::CloseSession { session: SESSION });
    assert!(matches!(next(), FromHelper::SessionClosed { .. }));
    // A message that is none, quoting a password.
    let mut junk = encode(&"hunter2-junk").unwrap_or_else(|err| panic!("{err}"));
    junk.extend_from_slice(b"hunter2-more");
    stream
        .write_all(&junk)
        .unwrap_or_else(|err| panic!("{err}"));
    let output = child
        .wait_with_output()
        .unwrap_or_else(|err| panic!("{err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("an unreadable message"), "{stderr}");
    for text in [&stdout, &stderr] {
        assert!(!text.contains("hunter2"), "{text}");
    }
    assert!(!heard.contains("hunter2"), "{heard}");
    assert!(!heard.contains("68756e74657232"), "{heard}");
}

fn frames_of(stream: &mut UnixStream, said: &Sender<Vec<u8>>) {
    let mut framer = Framer::new();
    let mut buffer = [0; 4096];
    while let Ok(n @ 1..) = stream.read(&mut buffer) {
        framer.feed(&buffer[..n]);
        while let Ok(Some(payload)) = framer.next_frame() {
            if said.send(payload).is_err() {
                return;
            }
        }
    }
}

/// Needs a desktop keyring; stores, finds and deletes one item of its own.
#[test]
#[ignore = "asks the desktop's keyring"]
fn the_desktop_s_keyring_keeps_finds_lists_and_forgets() {
    let item = KeyringItem {
        label: "Querion: test".to_owned(),
        host: format!("querion-test-{}", process::id()),
        ..account().item()
    };
    let ours = |items: Vec<KeyringItem>| items.into_iter().filter(|i| i.host == item.host).count();
    assert_eq!(Desktop.find(&item), Ok(None));
    for text in ["hunter2-é", "hunter2-\u{1}"] {
        assert_eq!(Desktop.keep(&item, &password(text)), Ok(()));
        assert_eq!(Desktop.find(&item), Ok(Some(password(text))));
        assert_eq!(Desktop.list().map(ours), Ok(1));
    }
    assert_eq!(Desktop.forget(&item), Ok(()));
    assert_eq!(Desktop.find(&item), Ok(None));
    assert_eq!(Desktop.list().map(ours), Ok(0));
}

#[test]
fn without_a_bus_there_is_no_keyring() {
    // The dev container has none.
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
        && std::env::var_os("XDG_RUNTIME_DIR").is_none()
    {
        assert_eq!(Desktop.list(), Err(Failure::NoService));
    }
}

#[test]
fn a_container_s_pgpass_line_is_its_own_name_never_localhost() {
    let dir = TestDir::new();
    dir.file(
        ".pgpass",
        "localhost:5432:*:me:local\ndb:5432:*:me:container\n",
        0o600,
    );
    let in_docker = |host: &str| Account {
        host: host.to_owned(),
        docker: Some(Container {
            name: "shop/db".to_owned(),
            context: None,
            password: true,
        }),
        ..account()
    };
    assert_eq!(
        find(&dir.files(), &in_docker("db")).0.as_deref(),
        Some("container")
    );
    assert_eq!(find(&dir.files(), &in_docker("localhost")).0, None);
}
