//! The SFTP session over one `ssh` child, and the client that starts,
//! loses and starts it again. Every call blocks; callers are blocking
//! jobs. Requests are pipelined: any thread sends, the reader thread
//! hands each reply to its sender by id.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use log::{debug, info, warn};
use querion_editor::Answer;
use querion_remote::{
    Extensions, Framer, MAX_PACKET, Reply, Request, Status, StatusCode, Target, decode_reply,
    decode_version, encode_init, encode_request, parse_limits,
};
use rustix::process::{Pid, Signal, Uid, kill_process_group};

use crate::activity::Loader;
use crate::askpass::{self, Server};
use crate::lsp::Groups;

/// Requests in flight on one connection at most.
pub(crate) const IN_FLIGHT: usize = 64;
/// Read and write sizes without `limits@openssh.com`.
const DEFAULT_CHUNK: u32 = 32 * 1024;
/// How long requests may be out with nothing received before the host
/// counts as not answering.
pub(crate) const SILENCE: Duration = Duration::from_secs(5);
/// What a read or write packet leaves for its header.
const HEADER_ROOM: usize = 1024;

/// What the window shows of the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    Connecting,
    Connected,
    /// It broke: the message, `connection to <host> lost`.
    Lost(String),
    /// Connecting failed: the one-line reason.
    Failed(String),
}

pub(crate) type Events = Arc<dyn Fn(State) + Send + Sync>;
pub(crate) type Ask = Arc<dyn Fn(String) -> Receiver<Option<Answer>> + Send + Sync>;

/// Where ssh's questions go: Querion's own binary as `SSH_ASKPASS`, a
/// socket per attempt in `sockets`, answered by `ask`.
#[derive(Clone)]
pub(crate) struct Asker {
    pub(crate) program: PathBuf,
    pub(crate) sockets: PathBuf,
    pub(crate) uid: Uid,
    pub(crate) ask: Ask,
}

/// How a connection's process starts: `ssh … sftp` for a target, or a
/// plain `sftp-server` in tests.
#[derive(Debug, Clone)]
pub(crate) struct Spawn {
    pub(crate) program: OsString,
    pub(crate) args: Vec<OsString>,
}

impl Spawn {
    /// `ssh -s -T` with keep-alives, the target's user and port, and the
    /// `sftp` subsystem of its host.
    pub(crate) fn ssh(target: &Target) -> Self {
        let mut args: Vec<OsString> = ["-s", "-T"]
            .into_iter()
            .chain([
                "-o",
                "ConnectTimeout=15",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
            ])
            .map(OsString::from)
            .collect();
        args.extend(target.ssh_args().into_iter().map(OsString::from));
        args.push("--".into());
        args.push(target.host.clone().into());
        args.push("sftp".into());
        Self {
            program: "ssh".into(),
            args,
        }
    }
}

/// The replies waiting and the requests in flight of one session.
struct Pending {
    waiting: HashMap<u32, Sender<io::Result<Reply>>>,
    lost: Option<String>,
}

struct Shared {
    /// What the times below count from.
    epoch: Instant,
    /// When something was last received, in milliseconds.
    received: AtomicU64,
    /// Since when requests are out, in milliseconds; `NONE_OUT` without.
    out: AtomicU64,
    pending: Mutex<Pending>,
    free: Condvar,
    host: String,
    /// Runs once, when the connection breaks while in use.
    on_lost: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// No request is out.
const NONE_OUT: u64 = u64::MAX;

impl Shared {
    fn millis(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(NONE_OUT - 1)
    }

    fn heard(&self) {
        self.received.store(self.millis(), Ordering::Release);
    }

    /// Since when requests are out and nothing came, once that is
    /// `SILENCE` long at `now`.
    fn silent_since(&self, now: Instant) -> Option<Instant> {
        let out = self.out.load(Ordering::Acquire);
        if out == NONE_OUT {
            return None;
        }
        let received = self.received.load(Ordering::Acquire);
        let since = self.epoch + Duration::from_millis(out.max(received));
        (now.saturating_duration_since(since) >= SILENCE).then_some(since)
    }

    fn lock(&self) -> MutexGuard<'_, Pending> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Fails every waiting request, the first time; `report` runs
    /// `on_lost` then, which a session dropped on purpose does not.
    fn lose(&self, report: bool) {
        let mut pending = self.lock();
        if pending.lost.is_some() {
            return;
        }
        let message = format!("connection to {} lost", self.host);
        for (_, sender) in pending.waiting.drain() {
            sender.send(Err(lost(&message))).ok();
        }
        self.out.store(NONE_OUT, Ordering::Release);
        pending.lost = Some(message);
        drop(pending);
        self.free.notify_all();
        let on_lost = self
            .on_lost
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if report && let Some(on_lost) = on_lost {
            info!("connection to {} lost", self.host);
            on_lost();
        }
    }
}

fn lost(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, message.to_owned())
}

/// A reply to come.
#[derive(Debug)]
pub(crate) struct Ticket(Receiver<io::Result<Reply>>, String);

impl Ticket {
    pub(crate) fn wait(self) -> io::Result<Reply> {
        self.0.recv().unwrap_or_else(|_| Err(lost(&self.1)))
    }

    /// The reply, which must be a status of success.
    pub(crate) fn ok(self) -> io::Result<()> {
        match self.wait()? {
            Reply::Status(Status {
                code: StatusCode::Ok,
                ..
            }) => Ok(()),
            other => Err(unexpected(other)),
        }
    }
}

/// A reply of the wrong kind: a failed status as its error, else an
/// error naming the protocol.
pub(crate) fn unexpected(reply: Reply) -> io::Error {
    match reply {
        Reply::Status(status) => status.into_error(),
        _ => io::Error::new(io::ErrorKind::InvalidData, "unexpected sftp reply"),
    }
}

/// One running `ssh` with an SFTP session on its pipes.
pub(crate) struct Session {
    stdin: Mutex<ChildStdin>,
    shared: Arc<Shared>,
    next: AtomicU32,
    pid: i32,
    child: Mutex<Child>,
    groups: Groups,
    pub(crate) extensions: Extensions,
    pub(crate) read_size: u32,
    pub(crate) write_size: u32,
    /// The remote home, where relative paths start.
    pub(crate) home: PathBuf,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("pid", &self.pid)
            .field("extensions", &self.extensions)
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Starts `spawn`, says hello and reads the server's limits and the
    /// home directory. `on_lost` runs once when the connection breaks.
    fn start(
        spawn: &Spawn,
        host: &str,
        asker: Option<&Asker>,
        groups: Groups,
        on_lost: Box<dyn FnOnce() + Send>,
    ) -> Result<Self, String> {
        let mut command = Command::new(&spawn.program);
        command
            .args(&spawn.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let server = asker.and_then(|asker| ask_through(asker, &mut command));
        let mut child = command.spawn().map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => format!("{} not found", spawn.program.to_string_lossy()),
            _ => format!("cannot start {}: {err}", spawn.program.to_string_lossy()),
        })?;
        let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
        groups.add(pid);
        let fail = |child: &mut Child, groups: &Groups| {
            kill(pid);
            child.wait().ok();
            groups.remove(pid);
        };
        let (Some(mut stdin), Some(mut stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            fail(&mut child, &groups);
            return Err("ssh has no pipes".to_owned());
        };
        let (last_line, stderr_thread) = read_stderr(stderr);
        let mut framer = Framer::new();
        let hello = stdin
            .write_all(&encode_init())
            .and_then(|()| stdin.flush())
            .and_then(|()| read_packet(&mut stdout, &mut framer, || ()));
        drop(server);
        let version = hello.ok().flatten().map(|payload| decode_version(&payload));
        let extensions = match version {
            Some(Ok((_, extensions))) => extensions,
            other => {
                fail(&mut child, &groups);
                if let Some(thread) = stderr_thread {
                    thread.join().ok();
                }
                let line = last_line.lock().map_or_default(|line| line.clone());
                return Err(match other {
                    Some(Err(err)) => format!("cannot connect to {host}: {err}"),
                    _ => connect_error(host, &line),
                });
            }
        };
        let shared = Arc::new(Shared {
            epoch: Instant::now(),
            received: AtomicU64::new(0),
            out: AtomicU64::new(NONE_OUT),
            pending: Mutex::new(Pending {
                waiting: HashMap::new(),
                lost: None,
            }),
            free: Condvar::new(),
            host: host.to_owned(),
            on_lost: Mutex::new(Some(on_lost)),
        });
        start_reader(stdout, framer, Arc::clone(&shared))?;
        let mut session = Self {
            stdin: Mutex::new(stdin),
            shared,
            next: AtomicU32::new(1),
            pid,
            child: Mutex::new(child),
            groups,
            extensions,
            read_size: DEFAULT_CHUNK,
            write_size: DEFAULT_CHUNK,
            home: PathBuf::from("/"),
        };
        if extensions.limits {
            session.read_limits(host)?;
        }
        session.home = session
            .realpath(Path::new("."))
            .map_err(|err| format!("cannot connect to {host}: {err}"))?;
        Ok(session)
    }

    /// Takes the server's read and write sizes, capped to what a packet
    /// holds.
    fn read_limits(&mut self, host: &str) -> Result<(), String> {
        let cap = u32::try_from(MAX_PACKET - HEADER_ROOM).unwrap_or(u32::MAX);
        match self.call(&Request::Limits) {
            Ok(Reply::Extended(data)) => match parse_limits(&data) {
                Ok(limits) => {
                    let size = |n: u64| u32::try_from(n).unwrap_or(u32::MAX).min(cap);
                    if limits.read > 0 {
                        self.read_size = size(limits.read);
                    }
                    if limits.write > 0 {
                        self.write_size = size(limits.write);
                    }
                }
                Err(err) => warn!("{host}: bad sftp limits: {err}"),
            },
            Ok(other) => warn!("{host}: no sftp limits: {}", unexpected(other)),
            Err(err) => return Err(format!("cannot connect to {host}: {err}")),
        }
        Ok(())
    }

    /// Sends `request`; its reply comes through the ticket. Waits while
    /// `IN_FLIGHT` requests are out.
    pub(crate) fn send(&self, request: &Request) -> io::Result<Ticket> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::channel();
        {
            let mut pending = self.shared.lock();
            while pending.lost.is_none() && pending.waiting.len() >= IN_FLIGHT {
                pending = self
                    .shared
                    .free
                    .wait(pending)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            if let Some(message) = &pending.lost {
                return Err(lost(message));
            }
            if pending.waiting.is_empty() {
                self.shared
                    .out
                    .store(self.shared.millis(), Ordering::Release);
            }
            pending.waiting.insert(id, sender);
        }
        let packet = encode_request(id, request);
        let written = {
            let mut stdin = self
                .stdin
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            stdin.write_all(&packet).and_then(|()| stdin.flush())
        };
        if let Err(err) = written {
            debug!("sftp write failed: {err}");
            self.shared.lose(true);
        }
        Ok(Ticket(
            receiver,
            format!("connection to {} lost", self.shared.host),
        ))
    }

    pub(crate) fn call(&self, request: &Request) -> io::Result<Reply> {
        self.send(request)?.wait()
    }

    fn silent_since(&self, now: Instant) -> Option<Instant> {
        self.shared.silent_since(now)
    }

    pub(crate) fn is_lost(&self) -> bool {
        self.shared.lock().lost.is_some()
    }

    /// The canonical form of `path`, symlinks followed.
    pub(crate) fn realpath(&self, path: &Path) -> io::Result<PathBuf> {
        match self.call(&Request::Realpath { path: bytes(path) })? {
            Reply::Name(mut entries) if entries.len() == 1 => {
                Ok(path_of(std::mem::take(&mut entries[0].name)))
            }
            other => Err(unexpected(other)),
        }
    }

    /// Ends the connection: the process is killed and waiting requests
    /// fail.
    #[cfg(test)]
    pub(crate) fn close(&self) {
        kill(self.pid);
        self.shared.lose(true);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        kill(self.pid);
        self.shared.lose(false);
        if let Ok(mut child) = self.child.lock() {
            child.wait().ok();
        }
        self.groups.remove(self.pid);
    }
}

pub(crate) fn bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

pub(crate) fn path_of(bytes: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(OsString::from_vec(bytes))
}

fn kill(pid: i32) {
    if let Some(pid) = Pid::from_raw(pid) {
        kill_process_group(pid, Signal::KILL).ok();
    }
}

/// Logs ssh's stderr and keeps its last line, the reason a connection
/// that fails gives.
pub(crate) fn read_stderr(
    stderr: ChildStderr,
) -> (Arc<Mutex<String>>, Option<thread::JoinHandle<()>>) {
    let last_line = Arc::new(Mutex::new(String::new()));
    let kept = Arc::clone(&last_line);
    let thread = thread::Builder::new()
        .name("querion-ssh-stderr".to_owned())
        .spawn(move || {
            for line in BufReader::new(stderr).split(b'\n') {
                let Ok(line) = line else { break };
                let line = String::from_utf8_lossy(&line).trim().to_owned();
                if !line.is_empty() {
                    debug!("ssh: {line}");
                    if let Ok(mut last) = kept.lock() {
                        *last = line;
                    }
                }
            }
        })
        .ok();
    (last_line, thread)
}

/// What a connection that ended before the hello says, from ssh's last
/// line on stderr.
fn connect_error(host: &str, line: &str) -> String {
    if line.contains("subsystem request failed") {
        format!("{host} has no sftp subsystem")
    } else {
        ssh_failure(host, line)
    }
}

/// What an ssh that ended before it connected says, from its last line
/// on stderr.
pub(crate) fn ssh_failure(host: &str, line: &str) -> String {
    if line.contains("ssh_askpass") || line.contains("read_passphrase") {
        format!("cannot connect to {host}: ssh cannot ask here; it needs OpenSSH 8.4 or newer")
    } else if line.is_empty() {
        format!("cannot connect to {host}: ssh exited")
    } else {
        format!("cannot connect to {host}: {line}")
    }
}

/// Points ssh's askpass at a new socket answered by `asker`; none when
/// the socket cannot be made.
pub(crate) fn ask_through(asker: &Asker, command: &mut Command) -> Option<Server> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = asker
        .sockets
        .join(format!("askpass-ssh-{}-{n}", std::process::id()));
    let ask = Arc::clone(&asker.ask);
    match Server::start(path, asker.uid, move |prompt| ask(prompt)) {
        Ok(server) => {
            command
                .env("SSH_ASKPASS", &asker.program)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env(askpass::SOCKET_ENV, server.path());
            Some(server)
        }
        Err(err) => {
            warn!("no askpass socket, ssh cannot ask: {err}");
            None
        }
    }
}

/// The next packet, `heard` run on everything received.
fn read_packet(
    stdout: &mut ChildStdout,
    framer: &mut Framer,
    heard: impl Fn(),
) -> io::Result<Option<Vec<u8>>> {
    let mut buf = vec![0; 64 * 1024];
    loop {
        if let Some(packet) = framer.next_packet().map_err(io::Error::other)? {
            return Ok(Some(packet));
        }
        match stdout.read(&mut buf)? {
            0 => return Ok(None),
            n => {
                heard();
                framer.feed(&buf[..n]);
            }
        }
    }
}

fn start_reader(
    mut stdout: ChildStdout,
    mut framer: Framer,
    shared: Arc<Shared>,
) -> Result<(), String> {
    thread::Builder::new()
        .name("querion-sftp".to_owned())
        .spawn(move || {
            loop {
                match read_packet(&mut stdout, &mut framer, || shared.heard()) {
                    Ok(Some(payload)) => match decode_reply(&payload) {
                        Ok((id, reply)) => {
                            let sender = {
                                let mut pending = shared.lock();
                                let sender = pending.waiting.remove(&id);
                                if pending.waiting.is_empty() {
                                    shared.out.store(NONE_OUT, Ordering::Release);
                                }
                                sender
                            };
                            shared.free.notify_one();
                            match sender {
                                Some(sender) => {
                                    sender.send(Ok(reply)).ok();
                                }
                                None => debug!("sftp reply to no request {id}"),
                            }
                        }
                        Err(err) => {
                            warn!("{}: {err}", shared.host);
                            break;
                        }
                    },
                    Ok(None) => break,
                    Err(err) => {
                        debug!("sftp read failed: {err}");
                        break;
                    }
                }
            }
            shared.lose(true);
        })
        .map(drop)
        .map_err(|err| format!("cannot start the sftp reader: {err}"))
}

enum Conn {
    /// Not connected; `retry` lets the next request connect, else
    /// `error` is the answer until a reconnect.
    Idle {
        retry: bool,
        error: Option<String>,
    },
    Connecting,
    Up(Arc<Session>),
}

/// The connection of a remote Querion: started on first use, started once
/// more after a loss, and again on `reconnect`.
pub(crate) struct Client {
    host: String,
    spawn: Spawn,
    asker: Option<Asker>,
    groups: Groups,
    events: Events,
    loader: Loader,
    conn: Mutex<Conn>,
    changed: Condvar,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl Client {
    pub(crate) fn new(
        host: String,
        spawn: Spawn,
        asker: Option<Asker>,
        groups: Groups,
        events: Events,
        loader: Loader,
    ) -> Arc<Self> {
        Arc::new(Self {
            host,
            spawn,
            asker,
            groups,
            events,
            loader,
            conn: Mutex::new(Conn::Idle {
                retry: true,
                error: None,
            }),
            changed: Condvar::new(),
        })
    }

    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    fn lock(&self) -> MutexGuard<'_, Conn> {
        self.conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The live session: the one running, the one another thread is
    /// starting, or a new one when retrying is allowed.
    ///
    /// # Errors
    ///
    /// Why there is no connection.
    pub(crate) fn session(self: &Arc<Self>) -> io::Result<Arc<Session>> {
        let mut conn = self.lock();
        loop {
            match &*conn {
                Conn::Up(session) if !session.is_lost() => return Ok(Arc::clone(session)),
                Conn::Up(_) => {
                    *conn = Conn::Idle {
                        retry: true,
                        error: Some(format!("connection to {} lost", self.host)),
                    };
                }
                Conn::Connecting => {
                    conn = self
                        .changed
                        .wait(conn)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                Conn::Idle {
                    retry: false,
                    error,
                } => {
                    let message = error
                        .clone()
                        .unwrap_or_else(|| format!("not connected to {}", self.host));
                    return Err(io::Error::new(io::ErrorKind::NotConnected, message));
                }
                Conn::Idle { retry: true, .. } => {
                    *conn = Conn::Connecting;
                    drop(conn);
                    return self.connect();
                }
            }
        }
    }

    fn connect(self: &Arc<Self>) -> io::Result<Arc<Session>> {
        info!("connecting to {}", self.host);
        let _shown = self.loader.start(format!("connecting to {}", self.host));
        (self.events)(State::Connecting);
        let weak = Arc::downgrade(self);
        let on_lost = Box::new(move || {
            if let Some(client) = weak.upgrade() {
                let message = format!("connection to {} lost", client.host);
                {
                    let mut conn = client.lock();
                    if matches!(&*conn, Conn::Up(session) if session.is_lost()) {
                        *conn = Conn::Idle {
                            retry: true,
                            error: Some(message.clone()),
                        };
                    }
                }
                (client.events)(State::Lost(message));
            }
        });
        let started = Session::start(
            &self.spawn,
            &self.host,
            self.asker.as_ref(),
            self.groups.clone(),
            on_lost,
        );
        let mut conn = self.lock();
        let result = match started {
            Ok(session) => {
                let session = Arc::new(session);
                *conn = Conn::Up(Arc::clone(&session));
                info!("connected to {}", self.host);
                (self.events)(State::Connected);
                Ok(session)
            }
            Err(message) => {
                warn!("{message}");
                *conn = Conn::Idle {
                    retry: false,
                    error: Some(message.clone()),
                };
                (self.events)(State::Failed(message.clone()));
                Err(io::Error::new(io::ErrorKind::NotConnected, message))
            }
        };
        drop(conn);
        self.changed.notify_all();
        result
    }

    /// Since when the host does not answer: requests are out and nothing
    /// came for `SILENCE` at `now`.
    pub(crate) fn silent_since(&self, now: Instant) -> Option<Instant> {
        match &*self.lock() {
            Conn::Up(session) => session.silent_since(now),
            Conn::Idle { .. } | Conn::Connecting => None,
        }
    }

    /// Lets the next request connect again; false while connected or
    /// connecting.
    pub(crate) fn allow_retry(&self) -> bool {
        let mut conn = self.lock();
        match &mut *conn {
            Conn::Up(session) if !session.is_lost() => false,
            Conn::Connecting => false,
            Conn::Up(_) => {
                *conn = Conn::Idle {
                    retry: true,
                    error: None,
                };
                true
            }
            Conn::Idle { retry, .. } => {
                *retry = true;
                true
            }
        }
    }

    /// Ends the connection, as a loss does.
    #[cfg(test)]
    pub(crate) fn drop_connection(&self) {
        let session = match &*self.lock() {
            Conn::Up(session) => Some(Arc::clone(session)),
            Conn::Idle { .. } | Conn::Connecting => None,
        };
        if let Some(session) = session {
            session.close();
        }
    }
}
