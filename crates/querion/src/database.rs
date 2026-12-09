//! The database helper: the program `querion-db` beside this one, started
//! on the first database opened and driven by one async task on the
//! workers. What it says goes to the editor; when it is lost, every
//! connection ends and the next open starts it again.

pub(crate) mod discover;
pub(crate) mod docker;
pub(crate) mod edit;
pub(crate) mod env;
pub(crate) mod relay;
pub(crate) mod tunnel;

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use log::{debug, warn};
use querion_config::{CommitMode, Connection, Engine, Place};
use querion_db_protocol::{
    Access, Answer, ClientCertificate, Commit, Docker, Error, FilePath, Framer, FromHelper,
    KeyringItem, Of, RunId, Server, SessionId, Target, TlsMode, ToHelper, Tunnel, decode,
    encode_wiped,
};
use querion_editor::{Editor, Request};
use smol::channel::{self, Receiver, Sender};
use smol::future::{self, FutureExt};
use smol::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::activity::{Guard, Loader};
use crate::database::docker::{DockerDone, Dockers};
use crate::database::tunnel::{Deliver, Effect, Remote, Route, TunnelDone, Tunnels};
use crate::groups::Groups;
use crate::groups::kill;
use crate::paths;
use crate::workers::{Spawner, Workers};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const PROGRAM: &str = "querion-db";
/// How long the helper may take to say its version.
const HELLO_WAIT: Duration = Duration::from_secs(10);
/// How long the helper's end is waited for, once its stdin is closed,
/// before its group is killed.
pub(crate) const EXIT_WAIT: Duration = Duration::from_millis(500);
/// How long the rest of a lost helper's stderr is waited for.
const STDERR_WAIT: Duration = Duration::from_millis(200);
const STDERR_LINE: usize = 1024;
const READ_CHUNK: usize = 64 * 1024;
/// Losses within this window count for the limit.
const LOSS_WINDOW: Duration = Duration::from_secs(60);
/// Losses that stop the helper from being started.
const LOSSES: usize = 3;

const LOST: &str = "the database helper stopped; connections closed";
const STOPPED: &str =
    "the database helper stopped 3 times in a minute; database_restart lets it start again";
const MISSING: &str = "querion-db is not installed beside querion";

/// A path of `databases.toml`, absolute or `~/…`.
fn config_path(path: &str, home: Option<&OsStr>) -> Result<PathBuf, String> {
    if path.starts_with('~') && home.is_none_or(|home| !Path::new(home).is_absolute()) {
        return Err(format!("{path}: HOME is not set"));
    }
    paths::typed(Path::new(path), home).map_err(|err| format!("{path}: {err}"))
}

/// What the helper opens for `connection`.
fn target(connection: &Connection, home: Option<&OsStr>) -> Result<Target, String> {
    let file = |path: &str| config_path(path, home).map(FilePath);
    Ok(match &connection.place {
        Place::Sqlite { path } => Target::Sqlite {
            path: config_path(path, home)?,
        },
        Place::Server(server) => {
            let engine = match server.engine {
                Engine::Postgres => Target::Postgres,
                Engine::Mysql => Target::Mysql,
            };
            engine(Server {
                name: connection.name.clone(),
                host: server.host.clone(),
                port: server.port,
                user: server.user.clone(),
                database: server.database.clone(),
                tls: server.tls.map(|tls| match tls {
                    querion_config::TlsMode::Off => TlsMode::Off,
                    querion_config::TlsMode::Prefer => TlsMode::Prefer,
                    querion_config::TlsMode::Require => TlsMode::Require,
                    querion_config::TlsMode::Verify => TlsMode::Verify,
                }),
                ca: server.ca.as_deref().map(file).transpose()?,
                client: server
                    .client
                    .as_ref()
                    .map(|client| {
                        Ok::<_, String>(ClientCertificate {
                            cert: file(&client.cert)?,
                            key: file(&client.key)?,
                        })
                    })
                    .transpose()?,
                keyring: server.keyring,
                tunnel: None,
                docker: server.docker.as_ref().map(|docker| Docker {
                    container: docker.container.to_string(),
                    context: docker.context.clone(),
                    ways: Vec::new(),
                    password: docker.password,
                    network: false,
                }),
            })
        }
    })
}

/// `server` reached through the forward at `socket` on `ssh`.
fn through(server: Server, ssh: &str, socket: PathBuf) -> Server {
    Server {
        tunnel: Some(Tunnel {
            ssh: ssh.to_owned(),
            socket,
        }),
        ..server
    }
}

/// The ssh host and server `connection` is reached through, if any.
fn route(connection: &Connection) -> Option<(Route, String)> {
    let Place::Server(server) = &connection.place else {
        return None;
    };
    if server.docker.is_some() {
        return None;
    }
    let ssh = server.ssh.clone()?;
    let target = server.ssh_target()?;
    let route = if server.host.starts_with('/') {
        Route {
            ssh: target,
            to: Remote::Socket(socket_path(server.engine, &server.host, server.port)),
        }
    } else {
        Route::tcp(target, server.host.clone(), server.port)
    };
    Some((route, ssh))
}

/// The socket file of a server whose `host` is a path: MySQL's file, or
/// libpq's `<dir>/.s.PGSQL.<port>` of PostgreSQL's directory.
fn socket_path(engine: Engine, host: &str, port: u16) -> String {
    match engine {
        Engine::Mysql => host.to_owned(),
        Engine::Postgres => format!("{}/.s.PGSQL.{port}", host.trim_end_matches('/')),
    }
}

fn deliver<T>(workers: &Workers<T>) -> Deliver
where
    T: From<DatabaseDone> + Send + 'static,
{
    let spawner = workers.spawner();
    Arc::new(move |done| spawner.deliver(T::from(DatabaseDone::Tunnel(done))))
}

fn deliver_docker<T>(workers: &Workers<T>) -> docker::Deliver
where
    T: From<DatabaseDone> + Send + 'static,
{
    let spawner = workers.spawner();
    Arc::new(move |done| spawner.deliver(T::from(DatabaseDone::Docker(done))))
}

/// What sessions of `connection` may do; a file opened by path is
/// read-write in manual commit mode.
fn access(connection: &Connection) -> Access {
    Access {
        read_only: connection.read_only,
        commit: match connection.commit {
            CommitMode::Manual => Commit::Manual,
            CommitMode::Auto => Commit::Auto,
        },
    }
}

/// How the helper's task ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ended {
    /// Its stdin was closed.
    Clean,
    Missing,
    NotStarted(String),
    /// The helper is of this other version.
    Version(String),
    Lost {
        reason: String,
        /// The last line of its stderr.
        stderr: Option<String>,
    },
}

/// What the helper's task tells the UI thread.
#[derive(Debug)]
pub(crate) enum DatabaseDone {
    Message {
        generation: u64,
        message: FromHelper,
    },
    Ended {
        generation: u64,
        ended: Ended,
    },
    Tunnel(TunnelDone),
    Docker(DockerDone),
}

/// The helper and what shows of its work.
#[derive(Debug)]
pub(crate) struct Database {
    groups: Groups,
    loader: Loader,
    /// The helper's path, for tests; else the one beside this program.
    program: Option<PathBuf>,
    /// Raised by each start.
    generation: u64,
    /// The running helper's, of `generation`.
    commands: Option<Sender<ToHelper>>,
    /// Tasks not ended yet, replaced ones too.
    tasks: usize,
    losses: Vec<Instant>,
    opening: BTreeMap<SessionId, Guard>,
    reading: BTreeMap<RunId, (SessionId, Guard)>,
    runs: BTreeMap<RunId, SessionId>,
    /// What waits for the keyring.
    keyring: VecDeque<Guard>,
    tunnels: Tunnels,
    dockers: Dockers,
}

impl Database {
    pub(crate) fn new(groups: Groups) -> Self {
        Self {
            tunnels: Tunnels::new(groups.clone()),
            dockers: Dockers::new(groups.clone()),
            groups,
            loader: Loader::default(),
            program: None,
            generation: 0,
            commands: None,
            tasks: 0,
            losses: Vec::new(),
            opening: BTreeMap::new(),
            reading: BTreeMap::new(),
            runs: BTreeMap::new(),
            keyring: VecDeque::new(),
        }
    }

    /// Shows what runs in `loader`.
    pub(crate) fn set_loader(&mut self, loader: Loader) {
        self.tunnels.set_loader(loader.clone());
        self.dockers.set_loader(loader.clone());
        self.loader = loader;
    }

    /// Carries out the `Database…` requests; others are ignored.
    pub(crate) fn request<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        request: Request,
        home: Option<&OsStr>,
    ) where
        T: From<DatabaseDone> + Send + 'static,
    {
        let shown = self.loader.of(&request);
        match request {
            Request::DatabaseOpen {
                session,
                path,
                access,
            } => self.open_file(editor, workers, (session, access), &path, home, shown),
            Request::DatabaseConnect {
                session,
                connection,
            } => self.connect(editor, workers, session, &connection, home, shown),
            Request::DatabaseSetCommit { session, commit } => {
                self.send(ToHelper::SetCommit { session, commit });
            }
            Request::DatabaseRun { session, run, sql } => {
                let message = ToHelper::Execute { session, run, sql };
                self.start_run(editor, (session, run), message, shown);
            }
            Request::DatabaseExport {
                session,
                run,
                export,
            } => {
                let message = ToHelper::Export {
                    session,
                    run,
                    export,
                };
                self.start_run(editor, (session, run), message, shown);
            }
            request @ (Request::DatabaseApply { .. } | Request::DatabaseReview { .. }) => {
                self.changes(editor, workers, request, shown);
            }
            Request::DatabaseSchema { session, run, read } => {
                let message = ToHelper::Schema { session, run, read };
                self.start_run(editor, (session, run), message, shown);
            }
            Request::DatabaseMore { run } => {
                self.show_run(run, shown);
                self.send(ToHelper::More { run });
            }
            Request::DatabaseCancel { run } => {
                if self.tunnels.drop_run(run) | self.dockers.drop_run(run) {
                    self.forget_run(run);
                    editor.database_message(FromHelper::Cancelled { run });
                } else {
                    self.send(ToHelper::Cancel { run });
                }
            }
            Request::DatabaseCloseRun { run } => {
                self.forget_run(run);
                self.tunnels.drop_run(run);
                self.dockers.drop_run(run);
                self.send(ToHelper::CloseRun { run });
            }
            Request::DatabaseClose { session } => {
                self.forget_session(session);
                self.dockers.release(session, &mut self.tunnels);
                self.tunnels.release(session);
                self.send(ToHelper::CloseSession { session });
            }
            Request::DatabaseRestart => {
                self.forget_all();
                self.commands = None;
                self.losses.clear();
            }
            Request::DatabaseSshAnswer { ask, answer } => self.tunnels.answer(ask, answer),
            Request::DatabaseAnswer { ask, answer } => self.send(ToHelper::Answer {
                ask,
                answer: answer.map(|answer| Answer::new(answer.into_bytes())),
            }),
            Request::DatabaseKeep { ask, keep } => self.send(ToHelper::Kept { ask, keep }),
            Request::DatabasePasswords => {
                self.ask_keyring(editor, workers, ToHelper::Passwords, shown);
            }
            Request::DatabaseForget { item } => {
                self.ask_keyring(editor, workers, ToHelper::Forget { item }, shown);
            }
            Request::DatabaseStore { item, password } => {
                let password = Answer::new(password.into_bytes());
                self.store(editor, workers, item, password, shown);
            }
            Request::DatabaseHas { item } => {
                self.ask_keyring(editor, workers, ToHelper::Has { item }, shown);
            }
            request @ (Request::DatabaseDockerList { .. }
            | Request::DatabaseListening { .. }
            | Request::DatabaseDockerAccount { .. }) => self.docker_job(workers, request),
            _ => {}
        }
    }

    /// Changes of a grid applied, or shown as statements.
    fn changes<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        request: Request,
        shown: Option<Guard>,
    ) where
        T: From<DatabaseDone> + Send + 'static,
    {
        match request {
            Request::DatabaseApply {
                session,
                run,
                apply,
            } => {
                let message = ToHelper::Apply {
                    session,
                    run,
                    apply,
                };
                self.start_run(editor, (session, run), message, shown);
            }
            Request::DatabaseReview { run, engine, apply }
                if self.commands.is_some() || self.start(editor, workers) =>
            {
                self.send(ToHelper::Review { run, engine, apply });
            }
            _ => {}
        }
    }

    /// Opens `session` of `connection`, through its tunnel when it has
    /// one.
    fn open_file<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        (session, access): (SessionId, Access),
        path: &Path,
        home: Option<&OsStr>,
        shown: Option<Guard>,
    ) where
        T: From<DatabaseDone> + Send + 'static,
    {
        let path = match paths::typed(path, home) {
            Ok(path) => path,
            Err(err) => {
                editor.database_message(FromHelper::Failed {
                    of: Of::Session(session),
                    error: Error::new(err.to_string()),
                });
                return;
            }
        };
        if self.commands.is_none() && !self.start(editor, workers) {
            return;
        }
        self.opening.extend(shown.map(|guard| (session, guard)));
        self.send(ToHelper::Open {
            session,
            target: Target::Sqlite { path },
            access,
        });
    }

    fn connect<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        session: SessionId,
        connection: &Connection,
        home: Option<&OsStr>,
        shown: Option<Guard>,
    ) where
        T: From<DatabaseDone> + Send + 'static,
    {
        let route = route(connection);
        let target = target(connection, home).and_then(|target| {
            let Some((route, ssh)) = &route else {
                return Ok(target);
            };
            let socket = self.tunnels.socket(route)?;
            Ok(match target {
                Target::Postgres(server) => Target::Postgres(through(server, ssh, socket)),
                Target::Mysql(server) => Target::Mysql(through(server, ssh, socket)),
                sqlite @ Target::Sqlite { .. } => sqlite,
            })
        });
        let target = match target {
            Ok(target) => target,
            Err(message) => {
                editor.database_message(FromHelper::Failed {
                    of: Of::Session(session),
                    error: Error::new(message),
                });
                return;
            }
        };
        if self.commands.is_none() && !self.start(editor, workers) {
            return;
        }
        self.tunnels.deliver_with(|| deliver(workers));
        self.opening.extend(shown.map(|guard| (session, guard)));
        let access = access(connection);
        let open = ToHelper::Open {
            session,
            target,
            access,
        };
        if docker::of(connection).is_some() {
            self.dockers.deliver_with(|| deliver_docker(workers));
            let effects = self
                .dockers
                .open(session, connection, open, &mut self.tunnels);
            self.docker_effects(editor, effects);
            return;
        }
        match route {
            Some((route, _)) => {
                if let Some(open) = self.tunnels.open(session, vec![route], open) {
                    self.send(open);
                }
            }
            None => self.send(open),
        }
    }

    /// Keeps `password` in the keyring; without a helper the editor is
    /// told it was not kept.
    fn store<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        item: KeyringItem,
        password: Answer,
        shown: Option<Guard>,
    ) where
        T: From<DatabaseDone> + Send + 'static,
    {
        let store = ToHelper::Store {
            item: item.clone(),
            password,
        };
        if !self.ask_keyring(editor, workers, store, shown) {
            editor.database_message(FromHelper::Stored {
                item,
                error: Some("the database helper is not running".to_owned()),
            });
        }
    }

    /// Sends a keyring request, the helper started for it; false when
    /// it could not be.
    fn ask_keyring<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        message: ToHelper,
        shown: Option<Guard>,
    ) -> bool
    where
        T: From<DatabaseDone> + Send + 'static,
    {
        if self.commands.is_none() && !self.start(editor, workers) {
            return false;
        }
        self.keyring.extend(shown);
        self.send(message);
        true
    }

    fn start_run(
        &mut self,
        editor: &mut Editor,
        (session, run): (SessionId, RunId),
        message: ToHelper,
        shown: Option<Guard>,
    ) {
        self.runs.insert(run, session);
        self.show_run(run, shown);
        self.pass(editor, session, message);
    }

    fn show_run(&mut self, run: RunId, shown: Option<Guard>) {
        if let (Some(guard), Some(&session)) = (shown, self.runs.get(&run)) {
            self.reading.insert(run, (session, guard));
        }
    }

    fn forget_run(&mut self, run: RunId) {
        self.runs.remove(&run);
        self.reading.remove(&run);
    }

    fn forget_session(&mut self, session: SessionId) {
        self.opening.remove(&session);
        self.runs.retain(|_, of| *of != session);
        self.reading.retain(|_, (of, _)| *of != session);
    }

    fn forget_all(&mut self) {
        self.dockers.release_all(&mut self.tunnels);
        self.tunnels.release_all();
        self.opening.clear();
        self.runs.clear();
        self.reading.clear();
        self.keyring.clear();
    }

    /// Sends a message of `session`, held while its tunnel opens or its
    /// container is looked up.
    fn pass(&mut self, editor: &mut Editor, session: SessionId, message: ToHelper) {
        if self.dockers.has(session) {
            let effects = self.dockers.pass(session, message, &mut self.tunnels);
            self.docker_effects(editor, effects);
        } else if let Some(message) = self.tunnels.pass(session, message) {
            self.send(message);
        }
    }

    /// A listing or read of containers, here or on an ssh host.
    fn docker_job<T>(&mut self, workers: &Workers<T>, request: Request)
    where
        T: From<DatabaseDone> + Send + 'static,
    {
        self.dockers.deliver_with(|| deliver_docker(workers));
        self.tunnels.deliver_with(|| deliver(workers));
        let target = |ssh: Option<String>| {
            ssh.as_deref()
                .and_then(|ssh| querion_config::ssh_target(ssh).ok())
        };
        match request {
            Request::DatabaseDockerList { job, ssh } => {
                self.dockers.list(job, target(ssh), &mut self.tunnels);
            }
            Request::DatabaseListening { job, ssh } => {
                self.dockers.listening(job, target(ssh), &mut self.tunnels);
            }
            Request::DatabaseDockerAccount {
                job,
                id,
                engine,
                ssh,
            } => {
                self.dockers
                    .account(job, id, engine, target(ssh), &mut self.tunnels);
            }
            _ => {}
        }
    }

    /// Carries out what a docker event leads to.
    fn docker_effects(&mut self, editor: &mut Editor, effects: Vec<docker::Effect>) {
        for effect in effects {
            match effect {
                docker::Effect::Send(message) => self.send(message),
                docker::Effect::Say(message) => {
                    if self.commands.is_some() {
                        self.shown_by(&message);
                        editor.database_message(message);
                    }
                }
            }
        }
    }

    /// Carries out what a tunnel event leads to.
    fn tunnel(&mut self, editor: &mut Editor, done: TunnelDone) {
        for effect in self.tunnels.done(done) {
            match effect {
                Effect::Send(message) => self.send(message),
                Effect::Say(message) => {
                    if self.commands.is_some() {
                        self.shown_by(&message);
                        editor.database_message(message);
                    }
                }
                Effect::Lose { session, reason } => self.send(ToHelper::Lose { session, reason }),
                Effect::Ask {
                    attempt,
                    ask,
                    prompt,
                } => editor.database_ssh_ask(attempt, ask, prompt),
                Effect::QuestionsEnd(attempt) => editor.database_ssh_questions_end(attempt),
                Effect::MasterUp { target, ctl } => {
                    self.dockers.master_up(&target, &ctl, &mut self.tunnels);
                }
                Effect::MasterFailed { target, error } => {
                    let effects = self
                        .dockers
                        .master_failed(&target, &error, &mut self.tunnels);
                    self.docker_effects(editor, effects);
                }
            }
        }
    }

    /// Sends to the running helper; without one nothing it could answer
    /// is left.
    fn send(&self, message: ToHelper) {
        if let Some(commands) = &self.commands {
            commands.try_send(message).ok();
        }
    }

    /// Starts the helper; false, and a message, when it was lost too
    /// often.
    fn start<T>(&mut self, editor: &mut Editor, workers: &Workers<T>) -> bool
    where
        T: From<DatabaseDone> + Send + 'static,
    {
        if self.losses.len() >= LOSSES {
            editor.database_ended(STOPPED);
            return false;
        }
        let program = self.program.clone().or_else(|| {
            let own = std::env::current_exe().ok()?;
            Some(own.parent()?.join(PROGRAM))
        });
        let Some(program) = program else {
            editor.database_ended(MISSING);
            return false;
        };
        self.generation += 1;
        let generation = self.generation;
        let (commands, received) = channel::unbounded();
        self.commands = Some(commands);
        self.tasks += 1;
        let task = Task {
            program,
            generation,
            commands: received,
            events: workers.spawner(),
            groups: self.groups.clone(),
        };
        workers.spawn(task.run(), move |message| {
            T::from(DatabaseDone::Ended {
                generation,
                ended: Ended::NotStarted(message),
            })
        });
        true
    }

    /// Takes what the helper's task delivered.
    pub(crate) fn finished(&mut self, editor: &mut Editor, done: DatabaseDone, now: Instant) {
        match done {
            DatabaseDone::Message {
                generation,
                message,
            } => {
                if self.is_current(generation)
                    && let Some(message) = self.dockers.seen(message)
                {
                    let message = self.tunnels.seen(message);
                    self.shown_by(&message);
                    editor.database_message(message);
                }
            }
            DatabaseDone::Ended { generation, ended } => {
                self.tasks = self.tasks.saturating_sub(1);
                if self.is_current(generation) {
                    self.commands = None;
                    self.forget_all();
                    self.ended(editor, ended, now);
                }
            }
            DatabaseDone::Tunnel(done) => self.tunnel(editor, done),
            DatabaseDone::Docker(DockerDone::Listed { job, result }) => {
                self.dockers.job_done(job, &mut self.tunnels);
                editor.database_docker_listed(job, result);
            }
            DatabaseDone::Docker(DockerDone::Listening { job, result }) => {
                self.dockers.job_done(job, &mut self.tunnels);
                editor.database_listening(job, result);
            }
            DatabaseDone::Docker(DockerDone::Account { job, result }) => {
                self.dockers.job_done(job, &mut self.tunnels);
                editor.database_docker_account(job, result);
            }
            DatabaseDone::Docker(done) => {
                let effects = self.dockers.done(done, &mut self.tunnels);
                self.docker_effects(editor, effects);
            }
        }
    }

    const fn is_current(&self, generation: u64) -> bool {
        self.commands.is_some() && generation == self.generation
    }

    /// Ends what showed until `message`.
    fn shown_by(&mut self, message: &FromHelper) {
        match message {
            FromHelper::Opened { session, .. } | FromHelper::Lost { session, .. } => {
                drop(self.opening.remove(session));
            }
            FromHelper::Failed {
                of: Of::Session(session),
                ..
            }
            | FromHelper::SessionClosed { session, .. } => {
                self.forget_session(*session);
                self.dockers.release(*session, &mut self.tunnels);
                self.tunnels.release(*session);
            }
            FromHelper::Rows { run, .. } => drop(self.reading.remove(run)),
            FromHelper::Done { run, .. }
            | FromHelper::Exported { run, .. }
            | FromHelper::Schema { run, .. }
            | FromHelper::Definition { run, .. }
            | FromHelper::Names { run, .. }
            | FromHelper::Catalog { run, .. }
            | FromHelper::Cancelled { run }
            | FromHelper::RunClosed { run, .. }
            | FromHelper::Applied { run, .. }
            | FromHelper::NotApplied { run, .. }
            | FromHelper::Failed {
                of: Of::Run(run), ..
            } => self.forget_run(*run),
            // The keyring answers in the order it was asked.
            FromHelper::Passwords { .. }
            | FromHelper::Forgotten { .. }
            | FromHelper::KeyringFailed { .. }
            | FromHelper::Stored { .. }
            | FromHelper::Has { .. } => drop(self.keyring.pop_front()),
            FromHelper::Hello { .. }
            | FromHelper::Columns { .. }
            | FromHelper::Notice { .. }
            | FromHelper::State { .. }
            | FromHelper::Connecting { .. }
            | FromHelper::Secret { .. }
            | FromHelper::ContainerPassword { .. }
            | FromHelper::Exporting { .. }
            | FromHelper::Review { .. }
            | FromHelper::Keep { .. } => {}
        }
    }

    fn ended(&mut self, editor: &mut Editor, ended: Ended, now: Instant) {
        match ended {
            Ended::Clean => {}
            Ended::Missing => editor.database_ended(MISSING),
            Ended::NotStarted(why) => {
                warn!("cannot start {PROGRAM}: {why}");
                editor.database_ended(&format!("cannot start {PROGRAM}: {why}"));
            }
            Ended::Version(theirs) => {
                let message = format!(
                    "{PROGRAM} is version {theirs}, querion is {VERSION}; reinstall querion"
                );
                warn!("{message}");
                editor.database_ended(&message);
            }
            Ended::Lost { reason, stderr } => {
                match stderr {
                    Some(line) => warn!("{PROGRAM} stopped: {reason}: {line}"),
                    None => warn!("{PROGRAM} stopped: {reason}"),
                }
                self.losses
                    .retain(|&at| now.saturating_duration_since(at) <= LOSS_WINDOW);
                self.losses.push(now);
                editor.database_ended(LOST);
            }
        }
    }

    /// Closes the helper's stdin, which ends it, and the ssh tunnels.
    pub(crate) fn shutdown(&mut self) {
        self.forget_all();
        self.dockers.shutdown();
        self.tunnels.shutdown();
        self.commands = None;
    }

    /// Whether a helper's task has not ended.
    pub(crate) const fn running(&self) -> bool {
        self.tasks > 0
    }
}

/// One helper process and the pipes to it.
struct Task<T> {
    program: PathBuf,
    generation: u64,
    commands: Receiver<ToHelper>,
    events: Spawner<T>,
    groups: Groups,
}

enum Step {
    Frame(Option<Result<Vec<u8>, String>>),
    Command(Option<Box<ToHelper>>),
}

/// How the talk with the helper ended.
enum Talked {
    /// The commands ended.
    Closed,
    /// Its output ended.
    Over,
    Version(String),
}

impl<T: From<DatabaseDone> + Send + 'static> Task<T> {
    async fn run(self) -> T {
        let ended = self.serve().await;
        T::from(DatabaseDone::Ended {
            generation: self.generation,
            ended,
        })
    }

    async fn serve(&self) -> Ended {
        let mut command = std::process::Command::new(&self.program);
        command.process_group(0);
        let mut command = smol::process::Command::from(command);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ended::Missing,
            Err(err) => return Ended::NotStarted(err.to_string()),
        };
        let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
        self.groups.add(pid);
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            kill(pid);
            self.groups.remove(pid);
            return Ended::NotStarted("no pipes to it".to_owned());
        };
        let last = Mutex::new(None);
        let mut errors = BufReader::new(stderr).split(b'\n');
        let (frames, received) = channel::unbounded();
        let talked = {
            let io = async {
                future::zip(read_frames(stdout, frames), read_errors(&mut errors, &last)).await;
                future::pending().await
            };
            self.talk(stdin, received).or(io).await
        };
        let exit = async { Some(child.status().await) };
        let status = exit.or(after(EXIT_WAIT)).await;
        kill(pid);
        self.groups.remove(pid);
        let status = match status {
            Some(Ok(status)) => status.to_string(),
            Some(Err(err)) => err.to_string(),
            None => "did not exit".to_owned(),
        };
        let reason = match talked {
            Ok(Talked::Closed) => return Ended::Clean,
            Ok(Talked::Version(theirs)) => return Ended::Version(theirs),
            Ok(Talked::Over) => status,
            Err(err) => format!("{err}; {status}"),
        };
        read_errors(&mut errors, &last)
            .or(async {
                smol::Timer::after(STDERR_WAIT).await;
            })
            .await;
        Ended::Lost {
            reason,
            stderr: last.into_inner().unwrap_or_else(PoisonError::into_inner),
        }
    }

    /// Querion's side until the commands or the helper's output end; the
    /// helper's stdin is closed with it.
    async fn talk(
        &self,
        mut stdin: smol::process::ChildStdin,
        frames: Receiver<Result<Vec<u8>, String>>,
    ) -> Result<Talked, String> {
        let hello = ToHelper::Hello {
            version: VERSION.to_owned(),
        };
        write(
            &mut stdin,
            &encode_wiped(&hello).map_err(|err| err.to_string())?,
        )
        .await?;
        let answer = async { Some(frames.recv().await) };
        let first = match answer.or(after(HELLO_WAIT)).await {
            Some(Ok(frame)) => decode(&frame?).map_err(|err| err.to_string())?,
            Some(Err(_)) => return Ok(Talked::Over),
            None => return Err("did not say its version".to_owned()),
        };
        match first {
            FromHelper::Hello { version } if version == VERSION => {}
            FromHelper::Hello { version } => return Ok(Talked::Version(version)),
            _ => return Err("did not say its version".to_owned()),
        }
        loop {
            let frame = async { Step::Frame(frames.recv().await.ok()) };
            let command = async { Step::Command(self.commands.recv().await.ok().map(Box::new)) };
            match frame.or(command).await {
                Step::Frame(None) => return Ok(Talked::Over),
                Step::Frame(Some(frame)) => {
                    let message = decode(&frame?).map_err(|err| err.to_string())?;
                    self.deliver(message);
                }
                Step::Command(None) => return Ok(Talked::Closed),
                Step::Command(Some(command)) => match encode_wiped(&*command) {
                    Ok(frame) => write(&mut stdin, &frame).await?,
                    Err(_) => {
                        if let ToHelper::Execute { run, .. } = *command {
                            self.deliver(FromHelper::Failed {
                                of: Of::Run(run),
                                error: Error::new("the statement is too large"),
                            });
                        }
                    }
                },
            }
        }
    }

    fn deliver(&self, message: FromHelper) {
        self.events.deliver(T::from(DatabaseDone::Message {
            generation: self.generation,
            message,
        }));
    }
}

async fn after<R>(wait: Duration) -> Option<R> {
    smol::Timer::after(wait).await;
    None
}

async fn write(stdin: &mut smol::process::ChildStdin, frame: &[u8]) -> Result<(), String> {
    let written = async {
        stdin.write_all(frame).await?;
        stdin.flush().await
    };
    written
        .await
        .map_err(|err| format!("cannot write to it: {err}"))
}

async fn read_frames(
    mut stdout: smol::process::ChildStdout,
    frames: Sender<Result<Vec<u8>, String>>,
) {
    let mut cutter = Framer::new();
    let mut buffer = vec![0; READ_CHUNK];
    while let Ok(n @ 1..) = stdout.read(&mut buffer).await {
        cutter.feed(&buffer[..n]);
        loop {
            match cutter.next_frame() {
                Ok(Some(frame)) => {
                    if frames.send(Ok(frame)).await.is_err() {
                        return;
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    frames.send(Err(err.to_string())).await.ok();
                    return;
                }
            }
        }
    }
}

/// The helper's stderr lines into the log, the last one kept.
async fn read_errors(
    errors: &mut smol::io::Split<BufReader<smol::process::ChildStderr>>,
    last: &Mutex<Option<String>>,
) {
    while let Some(Ok(line)) = smol::stream::StreamExt::next(errors).await {
        let line = &line[..line.len().min(STDERR_LINE)];
        let line = String::from_utf8_lossy(line).trim_end().to_owned();
        debug!(target: "querion::database", "{PROGRAM}: {line}");
        *last.lock().unwrap_or_else(PoisonError::into_inner) = Some(line);
    }
}

#[cfg(test)]
mod tests;
