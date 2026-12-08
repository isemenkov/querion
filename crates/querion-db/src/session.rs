//! The sessions: a thread each, which owns its connection and takes its
//! messages from a mailbox. Cancels reach the driver from the reader
//! thread, past a session busy in it.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::panic::{self, AssertUnwindSafe};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use querion_db_protocol::{
    Access, Apply, AskId, Commit, Engine, Error, Export, FromHelper, KeyringItem, Of, RunId,
    SchemaRead, SessionId, Sql, Target, ToHelper, Transaction, Way, encode,
};

use crate::secret::Password;
use crate::secret::keyring::{Failure, Keyring};

const CLOSED: &str = "the connection is closed";

/// Sends frames to the writer thread.
#[derive(Debug, Clone)]
pub(crate) struct Out(Sender<Vec<u8>>);

impl Out {
    pub(crate) const fn new(frames: Sender<Vec<u8>>) -> Self {
        Self(frames)
    }

    /// A message too large for a frame becomes the failure of its run.
    pub(crate) fn send(&self, message: &FromHelper) {
        let frame = encode(message).or_else(|err| {
            let of = match message {
                FromHelper::Columns { run, .. }
                | FromHelper::Rows { run, .. }
                | FromHelper::Schema { run, .. }
                | FromHelper::Definition { run, .. }
                | FromHelper::Names { run, .. }
                | FromHelper::Catalog { run, .. }
                | FromHelper::Applied { run, .. }
                | FromHelper::Review { run, .. } => Of::Run(*run),
                _ => return Err(err),
            };
            encode(&FromHelper::Failed {
                of,
                error: Error::new(err.to_string()),
            })
        });
        match frame {
            // Closed only as the process ends.
            Ok(frame) => drop(self.0.send(frame)),
            Err(err) => eprintln!("{err}"),
        }
    }
}

/// What a session's thread is told.
#[derive(Debug)]
pub(crate) enum Mail {
    Execute {
        run: RunId,
        sql: Sql,
    },
    /// Read part of the schema.
    Schema {
        run: RunId,
        read: Box<SchemaRead>,
    },
    /// Write a query's rows to a file.
    Export {
        run: RunId,
        export: Box<Export>,
    },
    /// Apply changes of a table's rows.
    Apply {
        run: RunId,
        apply: Box<Apply>,
    },
    More(RunId),
    Cancel(RunId),
    CloseRun(RunId),
    /// How transactions end from now on.
    Commit(Commit),
    /// The connection went with its ssh tunnel, for this reason.
    Lose(String),
    Close,
}

type Interrupt = Box<dyn Fn() + Send>;

#[derive(Default)]
struct Busy {
    /// The run the driver works on now.
    run: Option<RunId>,
    interrupt: Option<Interrupt>,
    /// Runs to end before they start or go on.
    cancelled: BTreeSet<RunId>,
    closing: bool,
}

/// What a session's driver is busy with, and how to stop it.
#[derive(Clone, Default)]
pub(crate) struct Canceller(Arc<Mutex<Busy>>);

impl Canceller {
    fn lock(&self) -> MutexGuard<'_, Busy> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets how the driver is stopped.
    pub(crate) fn interrupt_with(&self, interrupt: impl Fn() + Send + 'static) {
        self.lock().interrupt = Some(Box::new(interrupt));
    }

    fn cancel(&self, run: RunId) {
        let mut busy = self.lock();
        busy.cancelled.insert(run);
        if busy.run == Some(run)
            && let Some(interrupt) = &busy.interrupt
        {
            interrupt();
        }
    }

    fn close(&self) {
        let mut busy = self.lock();
        busy.closing = true;
        if busy.run.is_some()
            && let Some(interrupt) = &busy.interrupt
        {
            interrupt();
        }
    }

    /// Runs the driver for `run`, `None` when it was cancelled before.
    pub(crate) fn busy<R>(&self, run: RunId, work: impl FnOnce() -> R) -> Option<R> {
        {
            let mut busy = self.lock();
            if busy.closing || busy.cancelled.contains(&run) {
                return None;
            }
            busy.run = Some(run);
        }
        let result = work();
        self.lock().run = None;
        Some(result)
    }

    /// Whether `run`, not ended yet, was cancelled.
    pub(crate) fn was_cancelled(&self, run: RunId) -> bool {
        self.lock().cancelled.contains(&run)
    }

    pub(crate) fn is_closing(&self) -> bool {
        self.lock().closing
    }

    /// The run ended: nothing cancels it any more.
    fn forget(&self, run: RunId) {
        self.lock().cancelled.remove(&run);
    }
}

/// All a session's thread is sent; its engine sees the mail alone.
enum Post {
    Mail(Mail),
    Answer {
        ask: AskId,
        password: Option<Password>,
    },
    Kept {
        ask: AskId,
        keep: bool,
    },
    Found {
        ask: AskId,
        found: Result<Option<Password>, Failure>,
    },
}

type Wake = Box<dyn Fn() + Send>;

/// The way to a session's thread.
struct PostBox {
    post: Sender<Post>,
    /// Called after each post, for a thread that waits for more than post.
    wake: Mutex<Option<Wake>>,
}

impl PostBox {
    fn send(&self, post: Post) -> bool {
        let sent = self.post.send(post).is_ok();
        let wake = self.wake.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(wake) = &*wake {
            wake();
        }
        sent
    }
}

#[derive(Default)]
struct Waiting {
    last: u64,
    by: BTreeMap<AskId, Weak<PostBox>>,
}

/// The questions waiting for an answer, and the sessions they are of.
#[derive(Clone, Default)]
struct Asks(Arc<Mutex<Waiting>>);

impl Asks {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, to: &Weak<PostBox>) -> AskId {
        let mut waiting = self.lock();
        waiting.by.retain(|_, to| to.strong_count() > 0);
        waiting.last += 1;
        let ask = AskId(waiting.last);
        waiting.by.insert(ask, Weak::clone(to));
        ask
    }

    /// Sends what answers `ask` to its session; nothing once that closed.
    fn answer(&self, ask: AskId, post: Post) {
        let to = self.lock().by.remove(&ask);
        if let Some(to) = to.and_then(|to| to.upgrade()) {
            to.send(post);
        }
    }
}

/// How a password asked for was answered.
pub(crate) enum Asked {
    Answer(Password),
    /// The user will not say.
    Refused,
    /// The session closes.
    Closed,
}

/// A password offered to the keyring.
struct Offer {
    ask: AskId,
    item: KeyringItem,
    password: Password,
}

/// The ways into a session's container, when Querion looked them up anew.
type Ways = Arc<Mutex<Option<Vec<Way>>>>;

/// A session thread's side: its mail, its answers and its canceller.
pub(crate) struct Mailbox {
    session: SessionId,
    ways: Ways,
    mail: Receiver<Post>,
    own: Weak<PostBox>,
    /// What came while an answer was waited for.
    held: RefCell<VecDeque<Mail>>,
    asks: Asks,
    offer: RefCell<Option<Offer>>,
    keyring: Keyring,
    out: Out,
    canceller: Canceller,
    /// What Querion was last told of the transaction and the commit mode.
    told: Cell<(Transaction, Commit)>,
}

impl Mailbox {
    pub(crate) const fn canceller(&self) -> &Canceller {
        &self.canceller
    }

    /// Connected, at first or anew: no transaction is open.
    pub(crate) fn opened(&self, server: String) {
        let (_, commit) = self.told.get();
        self.told.set((Transaction::Idle, commit));
        self.out.send(&FromHelper::Opened {
            session: self.session,
            server,
        });
    }

    /// The session did not open; its thread ends.
    pub(crate) fn not_opened(&self, error: Error) {
        self.out.send(&FromHelper::Failed {
            of: Of::Session(self.session),
            error,
        });
    }

    pub(crate) fn send(&self, message: &FromHelper) {
        self.out.send(message);
    }

    /// The message that ends `run`.
    pub(crate) fn end(&self, run: RunId, message: &FromHelper) {
        self.canceller.forget(run);
        self.out.send(message);
    }

    pub(crate) fn notice(&self, text: String) {
        self.notices().send(text);
    }

    /// Tells Querion the transaction and the commit mode when either changed.
    pub(crate) fn state(&self, transaction: Transaction, commit: Commit) {
        if self.told.replace((transaction, commit)) != (transaction, commit) {
            self.out.send(&FromHelper::State {
                session: self.session,
                transaction,
                commit,
            });
        }
    }

    /// The transaction Querion was last told of.
    pub(crate) fn transaction(&self) -> Transaction {
        self.told.get().0
    }

    pub(crate) fn notices(&self) -> Notices {
        Notices {
            session: self.session,
            out: self.out.clone(),
        }
    }

    /// The server is gone, and with it any transaction.
    pub(crate) fn lost(&self, reason: String) {
        let (_, commit) = self.told.get();
        self.told.set((Transaction::Idle, commit));
        self.out.send(&FromHelper::Lost {
            session: self.session,
            reason,
        });
    }

    pub(crate) fn connecting(&self) {
        self.out.send(&FromHelper::Connecting {
            session: self.session,
        });
    }

    /// The session ends on its own; its thread ends after.
    pub(crate) fn closed(&self, reason: String) {
        self.out.send(&FromHelper::SessionClosed {
            session: self.session,
            reason,
        });
    }

    /// Sets what is called after each post: the mail is then looked at
    /// with `look`.
    pub(crate) fn wake_with(&self, wake: impl Fn() + Send + 'static) {
        if let Some(own) = self.own.upgrade() {
            *own.wake.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(wake));
        }
    }

    pub(crate) const fn keyring(&self) -> &Keyring {
        &self.keyring
    }

    /// Has Querion ask for a password.
    pub(crate) fn ask(&self, prompt: String) -> Asked {
        let ask = self.asks.add(&self.own);
        self.out.send(&FromHelper::Secret {
            ask,
            session: self.session,
            prompt,
        });
        self.answer_to(ask)
    }

    /// The password the container's variables give `user`; `Refused`
    /// without one.
    pub(crate) fn container_password(&self, user: &str) -> Asked {
        let ask = self.asks.add(&self.own);
        self.out.send(&FromHelper::ContainerPassword {
            ask,
            session: self.session,
            user: user.to_owned(),
        });
        self.answer_to(ask)
    }

    /// The ways into the container Querion last looked up, if it did since
    /// the session opened.
    pub(crate) fn ways(&self) -> Option<Vec<Way>> {
        self.ways
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn answer_to(&self, ask: AskId) -> Asked {
        loop {
            match self.wait() {
                None => return Asked::Closed,
                Some(Post::Answer { ask: of, password }) if of == ask => {
                    return password.map_or(Asked::Refused, Asked::Answer);
                }
                Some(post) => self.settle(&post),
            }
        }
    }

    /// The password the keyring has, `None` when the session closes.
    pub(crate) fn find_kept(&self, item: KeyringItem) -> Option<Result<Option<Password>, Failure>> {
        let ask = self.asks.add(&self.own);
        let asks = self.asks.clone();
        self.keyring.run(move |service| {
            let found = service.find(&item);
            asks.answer(ask, Post::Found { ask, found });
        });
        loop {
            match self.wait()? {
                Post::Found { ask: of, found } if of == ask => return Some(found),
                post => self.settle(&post),
            }
        }
    }

    /// Asks whether to keep the password in the keyring; the answer is
    /// taken as it comes, between the mail.
    pub(crate) fn offer_to_keep(&self, item: KeyringItem, password: Password) {
        let ask = self.asks.add(&self.own);
        *self.offer.borrow_mut() = Some(Offer {
            ask,
            item,
            password,
        });
        self.out.send(&FromHelper::Keep {
            ask,
            session: self.session,
        });
    }

    /// The next post besides mail, which is held; `None` when the session
    /// closes.
    fn wait(&self) -> Option<Post> {
        loop {
            match self.mail.recv().ok()? {
                Post::Mail(Mail::Close) => return None,
                Post::Mail(mail) => self.held.borrow_mut().push_back(mail),
                post => return Some(post),
            }
        }
    }

    /// Takes post no engine waits for.
    fn settle(&self, post: &Post) {
        let &Post::Kept { ask, keep } = post else {
            return;
        };
        let offer = self.offer.borrow_mut().take_if(|offer| offer.ask == ask);
        let Some(Offer { item, password, .. }) = offer.filter(|_| keep) else {
            return;
        };
        let (session, out) = (self.session, self.out.clone());
        self.keyring.run(move |service| {
            let text = match service.keep(&item, &password) {
                Ok(()) => "the password is kept in the keyring".to_owned(),
                Err(failure) => failure.to_string(),
            };
            out.send(&FromHelper::Notice { session, text });
        });
    }

    /// The next message, `None` when the session closes.
    pub(crate) fn next(&self) -> Option<Mail> {
        if let Some(mail) = self.next_held() {
            return Some(mail);
        }
        loop {
            match self.mail.recv().ok()? {
                Post::Mail(Mail::Close) => return None,
                Post::Mail(mail) => return Some(mail),
                post => self.settle(&post),
            }
        }
    }

    /// As `next`, or `Err` once `until` has passed.
    pub(crate) fn next_until(&self, until: Instant) -> Result<Option<Mail>, Idle> {
        if let Some(mail) = self.next_held() {
            return Ok(Some(mail));
        }
        loop {
            let wait = until.saturating_duration_since(Instant::now());
            match self.mail.recv_timeout(wait) {
                Ok(Post::Mail(Mail::Close)) | Err(RecvTimeoutError::Disconnected) => {
                    return Ok(None);
                }
                Ok(Post::Mail(mail)) => return Ok(Some(mail)),
                Ok(post) => self.settle(&post),
                Err(RecvTimeoutError::Timeout) => return Err(Idle),
            }
        }
    }

    /// The message that is there, without waiting.
    pub(crate) fn look(&self) -> Look {
        if let Some(mail) = self.next_held() {
            return Look::Mail(mail);
        }
        loop {
            match self.mail.try_recv() {
                Ok(Post::Mail(Mail::Close)) | Err(TryRecvError::Disconnected) => {
                    return Look::Closed;
                }
                Ok(Post::Mail(mail)) => return Look::Mail(mail),
                Ok(post) => self.settle(&post),
                Err(TryRecvError::Empty) => return Look::Nothing,
            }
        }
    }

    fn next_held(&self) -> Option<Mail> {
        self.held.borrow_mut().pop_front()
    }
}

/// Sends a session's notices.
#[derive(Debug, Clone)]
pub(crate) struct Notices {
    session: SessionId,
    out: Out,
}

impl Notices {
    pub(crate) fn send(&self, text: String) {
        self.out.send(&FromHelper::Notice {
            session: self.session,
            text,
        });
    }
}

/// What the mailbox has.
pub(crate) enum Look {
    Mail(Mail),
    Nothing,
    /// The session closes.
    Closed,
}

/// No message came in time.
#[derive(Debug)]
pub(crate) struct Idle;

struct Handle {
    post: Arc<PostBox>,
    canceller: Canceller,
    ways: Ways,
}

impl Handle {
    fn send(&self, mail: Mail) -> bool {
        self.post.send(Post::Mail(mail))
    }
}

/// Every session, kept by the reader thread.
pub(crate) struct Sessions<S> {
    out: Out,
    serve: S,
    keyring: Keyring,
    asks: Asks,
    open: BTreeMap<SessionId, Handle>,
    runs: BTreeMap<RunId, SessionId>,
}

impl<S: Fn(&Target, Access, &Mailbox) + Clone + Send + 'static> Sessions<S> {
    /// `serve` opens a target and answers its mailbox until it closes, on
    /// a thread of its own.
    pub(crate) fn new(out: Out, keyring: Keyring, serve: S) -> Self {
        Self {
            out,
            serve,
            keyring,
            asks: Asks::default(),
            open: BTreeMap::new(),
            runs: BTreeMap::new(),
        }
    }

    pub(crate) fn take(&mut self, message: ToHelper) {
        match message {
            ToHelper::Hello { .. } => {}
            ToHelper::Open {
                session,
                target,
                access,
            } => self.open(session, target, access),
            ToHelper::Execute { session, run, sql } => {
                self.start_run(session, run, Mail::Execute { run, sql });
            }
            ToHelper::Schema { session, run, read } => {
                let read = Box::new(read);
                self.start_run(session, run, Mail::Schema { run, read });
            }
            ToHelper::Export {
                session,
                run,
                export,
            } => {
                let export = Box::new(export);
                self.start_run(session, run, Mail::Export { run, export });
            }
            ToHelper::Apply {
                session,
                run,
                apply,
            } => self.start_run(session, run, Mail::Apply { run, apply }),
            ToHelper::Review { run, engine, apply } => self.review(run, engine, &apply),
            ToHelper::More { run } => self.tell(run, Mail::More(run)),
            ToHelper::Cancel { run } => {
                self.cancel(run);
                self.tell(run, Mail::Cancel(run));
            }
            ToHelper::CloseRun { run } => {
                self.cancel(run);
                self.tell(run, Mail::CloseRun(run));
                self.runs.remove(&run);
            }
            ToHelper::CloseSession { session } => {
                self.runs.retain(|_, of| *of != session);
                if let Some(handle) = self.open.remove(&session) {
                    handle.canceller.close();
                    handle.send(Mail::Close);
                }
            }
            ToHelper::SetCommit { session, commit } => {
                if let Some(handle) = self.open.get(&session) {
                    handle.send(Mail::Commit(commit));
                }
            }
            ToHelper::Lose { session, reason } => {
                if let Some(handle) = self.open.get(&session) {
                    handle.send(Mail::Lose(reason));
                }
            }
            ToHelper::Ways { session, ways } => {
                if let Some(handle) = self.open.get(&session) {
                    *handle.ways.lock().unwrap_or_else(PoisonError::into_inner) = Some(ways);
                }
            }
            ToHelper::Answer { ask, answer } => {
                let password = answer.map(Password::from);
                self.asks.answer(ask, Post::Answer { ask, password });
            }
            ToHelper::Kept { ask, keep } => self.asks.answer(ask, Post::Kept { ask, keep }),
            keyring @ (ToHelper::Passwords
            | ToHelper::Forget { .. }
            | ToHelper::Store { .. }
            | ToHelper::Has { .. }) => self.ask_keyring(keyring),
        }
    }

    /// What is asked of the keyring, answered from its thread.
    fn ask_keyring(&self, message: ToHelper) {
        match message {
            ToHelper::Passwords => {
                let out = self.out.clone();
                self.keyring.run(move |service| {
                    out.send(&match service.list() {
                        Ok(items) => FromHelper::Passwords { items },
                        Err(failure) => keyring_failed(&failure),
                    });
                });
            }
            ToHelper::Forget { item } => {
                let out = self.out.clone();
                self.keyring.run(move |service| {
                    out.send(&match service.forget(&item) {
                        Ok(()) => FromHelper::Forgotten { item },
                        Err(failure) => keyring_failed(&failure),
                    });
                });
            }
            ToHelper::Store { item, password } => {
                let password = Password::from(password);
                let out = self.out.clone();
                self.keyring.run(move |service| {
                    let error = service
                        .keep(&item, &password)
                        .err()
                        .map(|failure| failure.to_string());
                    out.send(&FromHelper::Stored { item, error });
                });
            }
            ToHelper::Has { item } => {
                let out = self.out.clone();
                self.keyring.run(move |service| {
                    let kept = service.has(&item).ok();
                    out.send(&FromHelper::Has { item, kept });
                });
            }
            _ => {}
        }
    }

    /// The statements of changes, built here: they need no session.
    fn review(&self, run: RunId, engine: Engine, apply: &Apply) {
        self.out.send(&match crate::apply::review(engine, apply) {
            Ok(sql) => FromHelper::Review { run, sql },
            Err(error) => FromHelper::Failed {
                of: Of::Run(run),
                error,
            },
        });
    }

    /// Sends a run's first mail; it fails when the session is not open.
    fn start_run(&mut self, session: SessionId, run: RunId, mail: Mail) {
        let sent = self
            .open
            .get(&session)
            .is_some_and(|handle| handle.send(mail));
        if sent {
            self.runs.insert(run, session);
        } else {
            self.out.send(&FromHelper::Failed {
                of: Of::Run(run),
                error: Error::new(CLOSED),
            });
        }
    }

    fn handle(&self, run: RunId) -> Option<&Handle> {
        self.open.get(self.runs.get(&run)?)
    }

    fn cancel(&self, run: RunId) {
        if let Some(handle) = self.handle(run) {
            handle.canceller.cancel(run);
        }
    }

    fn tell(&self, run: RunId, mail: Mail) {
        if let Some(handle) = self.handle(run) {
            handle.send(mail);
        }
    }

    fn open(&mut self, session: SessionId, target: Target, access: Access) {
        let (sender, mail) = channel();
        let post = Arc::new(PostBox {
            post: sender,
            wake: Mutex::default(),
        });
        let canceller = Canceller::default();
        let ways = Ways::default();
        let mailbox = Mailbox {
            session,
            ways: Arc::clone(&ways),
            mail,
            own: Arc::downgrade(&post),
            held: RefCell::default(),
            asks: self.asks.clone(),
            offer: RefCell::default(),
            keyring: self.keyring.clone(),
            out: self.out.clone(),
            canceller: canceller.clone(),
            told: Cell::new((Transaction::Idle, access.commit)),
        };
        let serve = self.serve.clone();
        let started = thread::Builder::new()
            .name("session".to_owned())
            .spawn(move || {
                let served =
                    panic::catch_unwind(AssertUnwindSafe(|| serve(&target, access, &mailbox)));
                if served.is_err() {
                    mailbox.send(&FromHelper::SessionClosed {
                        session,
                        reason: "the database driver failed".to_owned(),
                    });
                }
            });
        match started {
            Ok(_) => {
                self.open.insert(
                    session,
                    Handle {
                        post,
                        canceller,
                        ways,
                    },
                );
            }
            Err(err) => self.out.send(&FromHelper::Failed {
                of: Of::Session(session),
                error: Error::new(format!("cannot start a thread: {err}")),
            }),
        }
    }
}

fn keyring_failed(failure: &Failure) -> FromHelper {
    FromHelper::KeyringFailed {
        error: Error::new(failure.to_string()),
    }
}

/// When a result waiting for `More` since now is closed.
pub(crate) fn idle_deadline() -> Instant {
    Instant::now() + IDLE
}

/// How long a result waits for `More`.
pub(crate) const IDLE: Duration = Duration::from_secs(300);

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use querion_db_protocol::decode;

    use super::*;
    use crate::secret::keyring::Desktop;

    const LIMIT: Duration = Duration::from_secs(10);

    fn target(name: &str) -> Target {
        Target::Sqlite { path: name.into() }
    }

    /// Opens, then panics at the first statement of the target `panics`
    /// and answers those of any other.
    fn serve(target: &Target, _: Access, mailbox: &Mailbox) {
        let Target::Sqlite { path } = target else {
            return;
        };
        mailbox.opened(path.display().to_string());
        while let Some(mail) = mailbox.next() {
            let Mail::Execute { run, .. } = mail else {
                continue;
            };
            assert!(!path.ends_with("panics"), "hunter2");
            mailbox.end(
                run,
                &FromHelper::Done {
                    run,
                    affected: None,
                    elapsed_us: 0,
                },
            );
        }
    }

    fn got(frames: &Receiver<Vec<u8>>) -> FromHelper {
        let frame = frames
            .recv_timeout(LIMIT)
            .unwrap_or_else(|err| panic!("{err}"));
        decode(&frame[4..]).unwrap_or_else(|err| panic!("{err}"))
    }

    fn execute(session: u64, run: u64) -> ToHelper {
        ToHelper::Execute {
            session: SessionId(session),
            run: RunId(run),
            sql: Sql("select 1".to_owned()),
        }
    }

    #[test]
    fn a_panicking_session_leaves_the_others() {
        let (sender, frames) = channel();
        let mut sessions = Sessions::new(Out::new(sender), Keyring::new(Desktop), serve);
        for (id, name) in [(1, "panics"), (2, "works")] {
            sessions.take(ToHelper::Open {
                session: SessionId(id),
                target: target(name),
                access: Access::default(),
            });
            assert_eq!(
                got(&frames),
                FromHelper::Opened {
                    session: SessionId(id),
                    server: name.to_owned(),
                }
            );
        }
        sessions.take(execute(1, 1));
        assert_eq!(
            got(&frames),
            FromHelper::SessionClosed {
                session: SessionId(1),
                reason: "the database driver failed".to_owned(),
            }
        );
        sessions.take(execute(2, 2));
        assert_eq!(
            got(&frames),
            FromHelper::Done {
                run: RunId(2),
                affected: None,
                elapsed_us: 0,
            }
        );
        let deadline = Instant::now() + LIMIT;
        loop {
            sessions.take(execute(1, 3));
            match frames.recv_timeout(Duration::from_millis(50)) {
                Ok(frame) => {
                    assert_eq!(
                        decode(&frame[4..]),
                        Ok(FromHelper::Failed {
                            of: Of::Run(RunId(3)),
                            error: Error::new(CLOSED),
                        })
                    );
                    break;
                }
                Err(_) => assert!(Instant::now() < deadline, "the mailbox stayed open"),
            }
        }
    }

    #[test]
    fn a_statement_of_an_unknown_session_fails() {
        let (sender, frames) = channel();
        let mut sessions = Sessions::new(Out::new(sender), Keyring::new(Desktop), serve);
        sessions.take(execute(1, 1));
        assert_eq!(
            got(&frames),
            FromHelper::Failed {
                of: Of::Run(RunId(1)),
                error: Error::new(CLOSED),
            }
        );
    }

    #[test]
    fn only_the_busy_run_is_interrupted() {
        let canceller = Canceller::default();
        let interrupts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&interrupts);
        canceller.interrupt_with(move || {
            counted.fetch_add(1, Ordering::AcqRel);
        });
        let count = || interrupts.load(Ordering::Acquire);
        canceller.cancel(RunId(1));
        assert_eq!(count(), 0, "idle");
        assert_eq!(canceller.busy(RunId(1), || ()), None, "cancelled before");
        let during = canceller.busy(RunId(2), || {
            canceller.cancel(RunId(3));
            assert_eq!(count(), 0, "another run");
            canceller.cancel(RunId(2));
            count()
        });
        assert_eq!(during, Some(1));
        canceller.forget(RunId(1));
        assert_eq!(canceller.busy(RunId(1), || ()), Some(()));
        let closing = canceller.busy(RunId(4), || {
            canceller.close();
            count()
        });
        assert_eq!(closing, Some(2));
        assert_eq!(canceller.busy(RunId(5), || ()), None, "closing");
        canceller.close();
        assert_eq!(count(), 2, "idle close");
    }

    #[test]
    fn a_message_too_large_fails_its_run() {
        let (sender, frames) = channel();
        let out = Out::new(sender);
        out.send(&FromHelper::Rows {
            run: RunId(9),
            rows: vec![vec![querion_db_protocol::Cell::Text {
                text: "\u{1}".repeat(querion_db_protocol::MAX_FRAME / 6),
                full: None,
            }]],
            more: false,
        });
        let FromHelper::Failed { of, error } = got(&frames) else {
            panic!("not failed");
        };
        assert_eq!(of, Of::Run(RunId(9)));
        assert!(error.message.contains("is over"), "{}", error.message);
    }
}
