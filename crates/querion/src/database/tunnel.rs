//! The ssh tunnels of database connections: a private OpenSSH master per
//! ssh target, on it a forward from a Unix socket per server, shared by
//! every session and closed `IDLE` after the last one ends. The state
//! lives on the UI thread; ssh is run and waited for on threads.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use log::{info, warn};
use querion_db_protocol::{Error, FromHelper, Of, RunId, SessionId, ToHelper};
use querion_editor::Answer;
use querion_remote::Target;
use rustix::process::{Pid, Signal};

use crate::activity::{Guard, Loader};
use crate::groups::Groups;
use crate::ssh::{self, Asker};

/// How long a master without sessions is kept open.
pub(crate) const IDLE: Duration = Duration::from_secs(30);
/// How often a starting master is looked at.
const POLL: Duration = Duration::from_millis(50);
/// How long `ssh -O` may take.
const CONTROL_WAIT: Duration = Duration::from_secs(10);
/// `sun_path` holds 108 bytes, its NUL among them.
const SOCKET_PATH_MAX: usize = 107;
/// ssh binds the control socket under its path and `.` and 16 random
/// characters first.
const CONTROL_SUFFIX: usize = 17;
const PREFIX: &str = "db-";

/// How ssh is run: the system's, or another program and config in tests.
#[derive(Debug, Clone)]
pub(crate) struct Ssh {
    pub(crate) program: OsString,
    /// An `ssh_config` in place of the user's.
    pub(crate) config: Option<PathBuf>,
    /// The askpass program; Querion's own binary without one.
    pub(crate) askpass: Option<PathBuf>,
}

impl Default for Ssh {
    fn default() -> Self {
        Self {
            program: "ssh".into(),
            config: None,
            askpass: None,
        }
    }
}

/// Where a forward leads on its ssh host.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Remote {
    Tcp {
        host: String,
        port: u16,
    },
    /// A Unix socket's path.
    Socket(String),
}

impl fmt::Display for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp { host, port } => write!(f, "{host}, port {port}"),
            Self::Socket(path) => f.write_str(path),
        }
    }
}

/// A server reached through an ssh host, as seen from there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Route {
    pub(crate) ssh: Target,
    pub(crate) to: Remote,
}

impl Route {
    pub(crate) fn tcp(ssh: Target, host: String, port: u16) -> Self {
        Self {
            ssh,
            to: Remote::Tcp { host, port },
        }
    }

    fn server(&self) -> Remote {
        self.to.clone()
    }
}

/// What the threads of the tunnels tell the UI thread.
#[derive(Debug)]
pub(crate) enum TunnelDone {
    /// ssh of attempt `attempt` asks `prompt`.
    Ask {
        attempt: u64,
        prompt: String,
        reply: Sender<Option<Answer>>,
    },
    /// The master of attempt `attempt` is ready, with its process group,
    /// or why it is not.
    Opened {
        target: Target,
        attempt: u64,
        result: Result<i32, String>,
    },
    Forwarded {
        target: Target,
        attempt: u64,
        server: Remote,
        result: Result<(), String>,
    },
    /// The master ended, with ssh's last line.
    Ended {
        target: Target,
        attempt: u64,
        last: String,
    },
    /// `IDLE` passed since the master's sessions ended.
    Idle { target: Target, idle: u64 },
}

/// What keeps a master open besides forwards: a session looking its
/// container up, or a listing of containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Holder {
    Session(SessionId),
    Job(u64),
}

/// The attempt the questions of docker's own ssh are asked under.
const DOCKER_QUESTIONS: u64 = u64::MAX;

/// What the database side does after a tunnel event.
#[derive(Debug)]
pub(crate) enum Effect {
    /// The master of `target` stands, for its holders.
    MasterUp {
        target: Target,
        ctl: PathBuf,
    },
    /// The master of `target` did not open, for its holders.
    MasterFailed {
        target: Target,
        error: String,
    },
    Send(ToHelper),
    /// Told to the editor as if the helper said it.
    Say(FromHelper),
    /// The session lost its connection with its master.
    Lose {
        session: SessionId,
        reason: String,
    },
    Ask {
        attempt: u64,
        ask: u64,
        prompt: String,
    },
    QuestionsEnd(u64),
}

pub(crate) type Deliver = Arc<dyn Fn(TunnelDone) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Down,
    Opening,
    Up,
}

/// A forward and the sessions that use it.
struct Forward {
    socket: PathBuf,
    way: Way,
    users: BTreeSet<SessionId>,
    /// Messages of its sessions held until it stands.
    waiting: Vec<(SessionId, ToHelper)>,
}

enum State {
    Down,
    Opening {
        attempt: u64,
        _shown: Guard,
    },
    Up {
        attempt: u64,
        pid: i32,
    },
    /// Told to exit.
    Closing {
        attempt: u64,
        pid: i32,
    },
}

struct Master {
    ctl: PathBuf,
    state: State,
    forwards: HashMap<Remote, Forward>,
    /// The last line of its ssh's stderr.
    last: Arc<Mutex<String>>,
    holders: BTreeSet<Holder>,
    /// Raised whenever a session starts or the idle wait begins anew.
    idle: u64,
}

impl Master {
    fn users(&self) -> usize {
        self.forwards
            .values()
            .map(|forward| forward.users.len())
            .sum::<usize>()
            + self.holders.len()
    }

    const fn attempt(&self) -> Option<u64> {
        match self.state {
            State::Down => None,
            State::Opening { attempt, .. }
            | State::Up { attempt, .. }
            | State::Closing { attempt, .. } => Some(attempt),
        }
    }

    fn remove_files(&self) {
        fs::remove_file(&self.ctl).ok();
        for forward in self.forwards.values() {
            fs::remove_file(&forward.socket).ok();
        }
    }
}

/// Every tunnel and what waits for them.
pub(crate) struct Tunnels {
    ssh: Ssh,
    /// How long a master without sessions stays.
    idle_wait: Duration,
    groups: Groups,
    loader: Loader,
    deliver: Option<Deliver>,
    /// The runtime dir the sockets go in, once made.
    dir: Option<PathBuf>,
    masters: HashMap<Target, Master>,
    sessions: BTreeMap<SessionId, Vec<Route>>,
    /// The last line of a session's master when it opened, so that only
    /// what ssh says since is its reason to fail.
    marks: BTreeMap<SessionId, String>,
    asks: BTreeMap<u64, (u64, Sender<Option<Answer>>)>,
    next_file: u64,
    next_attempt: u64,
    next_ask: u64,
    swept: bool,
}

impl fmt::Debug for Tunnels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tunnels")
            .field("masters", &self.masters.len())
            .field("sessions", &self.sessions)
            .finish_non_exhaustive()
    }
}

impl Tunnels {
    pub(crate) fn new(groups: Groups) -> Self {
        Self {
            ssh: Ssh::default(),
            idle_wait: IDLE,
            groups,
            loader: Loader::default(),
            deliver: None,
            dir: None,
            masters: HashMap::new(),
            sessions: BTreeMap::new(),
            marks: BTreeMap::new(),
            asks: BTreeMap::new(),
            next_file: 0,
            next_attempt: 0,
            next_ask: 0,
            swept: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn with(groups: Groups, ssh: Ssh, dir: PathBuf, idle_wait: Duration) -> Self {
        Self {
            ssh,
            dir: Some(dir),
            idle_wait,
            ..Self::new(groups)
        }
    }

    pub(crate) fn set_loader(&mut self, loader: Loader) {
        self.loader = loader;
    }

    /// Where events go; the first one given stays.
    pub(crate) fn deliver_with(&mut self, deliver: impl FnOnce() -> Deliver) {
        if self.deliver.is_none() {
            self.deliver = Some(deliver());
        }
    }

    /// Whether the session's connection goes through a tunnel.
    #[cfg(test)]
    pub(crate) fn has(&self, session: SessionId) -> bool {
        self.sessions.contains_key(&session)
    }

    /// The socket `route`'s forward listens on, made known before it
    /// stands.
    ///
    /// # Errors
    ///
    /// No directory for it, or its path is too long for a socket.
    pub(crate) fn socket(&mut self, route: &Route) -> Result<PathBuf, String> {
        if let Remote::Socket(path) = &route.to
            && path.contains(':')
        {
            return Err(format!(
                "{path}: ssh cannot forward to a socket whose path has a ':'"
            ));
        }
        let dir = self.dir()?;
        if let Some(forward) = self
            .masters
            .get(&route.ssh)
            .and_then(|master| master.forwards.get(&route.server()))
        {
            return Ok(forward.socket.clone());
        }
        let socket = self.file(&dir, "sock")?;
        self.master(&route.ssh)?;
        let Some(master) = self.masters.get_mut(&route.ssh) else {
            return Err(too_long(&dir));
        };
        master.forwards.insert(
            route.server(),
            Forward {
                socket: socket.clone(),
                way: Way::Down,
                users: BTreeSet::new(),
                waiting: Vec::new(),
            },
        );
        Ok(socket)
    }

    /// The master of `target`, made known.
    fn master(&mut self, target: &Target) -> Result<(), String> {
        if self.masters.contains_key(target) {
            return Ok(());
        }
        let dir = self.dir()?;
        let ctl = self.file(&dir, "ctl")?;
        if ctl.as_os_str().len() + CONTROL_SUFFIX > SOCKET_PATH_MAX {
            return Err(too_long(&dir));
        }
        self.masters.insert(
            target.clone(),
            Master {
                ctl,
                state: State::Down,
                forwards: HashMap::new(),
                last: Arc::default(),
                holders: BTreeSet::new(),
                idle: 0,
            },
        );
        Ok(())
    }

    /// A new socket path of the runtime dir, named and swept as the
    /// tunnels' are.
    ///
    /// # Errors
    ///
    /// No directory for it, or its path is too long for a socket.
    pub(crate) fn fresh_socket(&mut self) -> Result<PathBuf, String> {
        let dir = self.dir()?;
        self.file(&dir, "sock")
    }

    /// The ssh program masters run with.
    pub(crate) fn ssh_program(&self) -> OsString {
        self.ssh.program.clone()
    }

    /// The control socket of the standing master of `target`.
    pub(crate) fn ctl(&self, target: &Target) -> Option<PathBuf> {
        let master = self.masters.get(target)?;
        matches!(master.state, State::Up { .. }).then(|| master.ctl.clone())
    }

    /// Keeps the master of `target` open for `holder`: its control socket
    /// when it stands, else `None` and it opens, `Effect::MasterUp` or
    /// `MasterFailed` following.
    ///
    /// # Errors
    ///
    /// No directory for its socket.
    pub(crate) fn hold(
        &mut self,
        holder: Holder,
        target: &Target,
    ) -> Result<Option<PathBuf>, String> {
        self.master(target)?;
        let Some(master) = self.masters.get_mut(target) else {
            return Ok(None);
        };
        master.holders.insert(holder);
        master.idle += 1;
        match master.state {
            State::Up { .. } => Ok(Some(master.ctl.clone())),
            State::Down => {
                self.start(target);
                Ok(None)
            }
            State::Opening { .. } | State::Closing { .. } => Ok(None),
        }
    }

    /// `holder` no longer needs its masters.
    pub(crate) fn unhold(&mut self, holder: Holder) {
        let held: Vec<Target> = self
            .masters
            .iter_mut()
            .filter_map(|(target, master)| master.holders.remove(&holder).then(|| target.clone()))
            .collect();
        for target in held {
            self.unused(&target);
        }
    }

    /// An askpass for docker's own ssh, as an `ssh://` context runs it.
    pub(crate) fn job_asker(&mut self) -> Option<Asker> {
        let deliver = self.deliver.clone()?;
        self.dir().ok()?;
        self.asker(DOCKER_QUESTIONS, &deliver)
    }

    fn dir(&mut self) -> Result<PathBuf, String> {
        if let Some(dir) = &self.dir {
            return Ok(dir.clone());
        }
        let runtime = std::env::var_os("XDG_RUNTIME_DIR");
        let dir = crate::askpass::socket_dir(runtime.as_deref(), rustix::process::getuid())
            .map_err(|err| format!("no directory for ssh tunnels: {err}"))?;
        self.dir = Some(dir.clone());
        Ok(dir)
    }

    fn file(&mut self, dir: &Path, kind: &str) -> Result<PathBuf, String> {
        if !self.swept {
            self.swept = true;
            let removed = sweep(dir, std::process::id(), alive);
            if removed > 0 {
                info!("removed {removed} ssh tunnel files of ended Querions");
            }
        }
        self.next_file += 1;
        let path = dir.join(format!(
            "{PREFIX}{}-{}.{kind}",
            std::process::id(),
            self.next_file
        ));
        if path.as_os_str().len() > SOCKET_PATH_MAX || path.as_os_str().as_bytes().contains(&b':') {
            return Err(too_long(dir));
        }
        Ok(path)
    }

    /// `message` of `session` on `route`: given back to be sent now when
    /// its forward stands, else held while it opens.
    pub(crate) fn open(
        &mut self,
        session: SessionId,
        routes: Vec<Route>,
        message: ToHelper,
    ) -> Option<ToHelper> {
        for route in &routes {
            if let Some(master) = self.masters.get_mut(&route.ssh) {
                if matches!(route.to, Remote::Socket(_)) {
                    let last = master.last.lock().map_or_default(|line| line.clone());
                    self.marks.insert(session, last);
                }
                master.idle += 1;
                if let Some(forward) = master.forwards.get_mut(&route.server()) {
                    forward.users.insert(session);
                }
            }
        }
        self.sessions.insert(session, routes);
        self.pass(session, message)
    }

    /// `message` of a session: given back to be sent now, unless one of
    /// the session's forwards is down, which opens it and holds the
    /// message; once it stands the message is passed again.
    pub(crate) fn pass(&mut self, session: SessionId, message: ToHelper) -> Option<ToHelper> {
        let Some(routes) = self.sessions.get(&session).cloned() else {
            return Some(message);
        };
        let down = routes.into_iter().find(|route| {
            self.masters.get(&route.ssh).is_some_and(|master| {
                let up = matches!(master.state, State::Up { .. });
                master
                    .forwards
                    .get(&route.server())
                    .is_some_and(|forward| !(up && forward.way == Way::Up))
            })
        });
        let Some(route) = down else {
            return Some(message);
        };
        let Some(master) = self.masters.get_mut(&route.ssh) else {
            return Some(message);
        };
        let Some(forward) = master.forwards.get_mut(&route.server()) else {
            return Some(message);
        };
        forward.waiting.push((session, message));
        if forward.way == Way::Down {
            forward.way = Way::Opening;
            match master.state {
                State::Down => self.start(&route.ssh),
                State::Up { attempt, .. } => {
                    self.forward(&route.ssh, attempt, &route.server());
                }
                State::Opening { .. } | State::Closing { .. } => {}
            }
        }
        None
    }

    /// `message` of the helper, a failed open through a socket forward
    /// given the reason ssh closed it, when ssh said one.
    pub(crate) fn seen(&self, message: FromHelper) -> FromHelper {
        let FromHelper::Failed {
            of: Of::Session(session),
            error,
        } = &message
        else {
            return message;
        };
        if error.code.is_some() {
            return message;
        }
        let (Some(routes), Some(mark)) = (self.sessions.get(session), self.marks.get(session))
        else {
            return message;
        };
        let reason = routes.iter().find_map(|route| {
            let Remote::Socket(path) = &route.to else {
                return None;
            };
            let last = self
                .masters
                .get(&route.ssh)?
                .last
                .lock()
                .map_or_default(|line| line.clone());
            if last == *mark {
                return None;
            }
            socket_failure(&route.ssh.host, path, &last)
        });
        match reason {
            Some(reason) => FromHelper::Failed {
                of: Of::Session(*session),
                error: Error::new(reason),
            },
            None => message,
        }
    }

    /// Drops the held run `run`; whether one was held.
    pub(crate) fn drop_run(&mut self, run: RunId) -> bool {
        let mut found = false;
        for forward in self.forwards_mut() {
            forward.waiting.retain(|(_, message)| {
                let of = matches!(message,
                    ToHelper::Execute { run: of, .. } | ToHelper::Schema { run: of, .. } if *of == run);
                found |= of;
                !of
            });
        }
        found
    }

    fn forwards_mut(&mut self) -> impl Iterator<Item = &mut Forward> {
        self.masters
            .values_mut()
            .flat_map(|master| master.forwards.values_mut())
    }

    /// The session ended: what it held is dropped, and its master closes
    /// `IDLE` after its last session.
    pub(crate) fn release(&mut self, session: SessionId) {
        self.release_routes(session);
        self.unhold(Holder::Session(session));
    }

    /// The session's forwards are no longer its own, its holds stay.
    pub(crate) fn release_routes(&mut self, session: SessionId) {
        self.marks.remove(&session);
        let Some(routes) = self.sessions.remove(&session) else {
            return;
        };
        for route in routes {
            let Some(master) = self.masters.get_mut(&route.ssh) else {
                continue;
            };
            if let Some(forward) = master.forwards.get_mut(&route.server()) {
                forward.users.remove(&session);
                forward.waiting.retain(|(of, _)| *of != session);
            }
            self.unused(&route.ssh);
        }
    }

    /// Every session ended, with the helper.
    pub(crate) fn release_all(&mut self) {
        let sessions: Vec<SessionId> = self.sessions.keys().copied().collect();
        for session in sessions {
            self.release(session);
        }
        let holders: BTreeSet<Holder> = self
            .masters
            .values()
            .flat_map(|master| master.holders.iter().copied())
            .collect();
        for holder in holders {
            self.unhold(holder);
        }
    }

    /// A master without sessions: a standing one waits `IDLE`, one down
    /// is forgotten.
    fn unused(&mut self, target: &Target) {
        let Some(master) = self.masters.get_mut(target) else {
            return;
        };
        if master.users() > 0 {
            return;
        }
        match master.state {
            State::Down => {
                if let Some(master) = self.masters.remove(target) {
                    master.remove_files();
                }
            }
            State::Up { .. } => {
                master.idle += 1;
                let idle = master.idle;
                if let Some(deliver) = self.deliver.clone() {
                    let (target, wait) = (target.clone(), self.idle_wait);
                    let wait = move || {
                        thread::sleep(wait);
                        deliver(TunnelDone::Idle { target, idle });
                    };
                    thread::Builder::new()
                        .name("querion-tunnel-idle".to_owned())
                        .spawn(wait)
                        .ok();
                }
            }
            State::Opening { .. } | State::Closing { .. } => {}
        }
    }

    /// The answer to question `ask`.
    pub(crate) fn answer(&mut self, ask: u64, answer: Option<Answer>) {
        if let Some((_, reply)) = self.asks.remove(&ask) {
            reply.send(answer).ok();
        }
    }

    fn end_questions(&mut self, attempt: u64, effects: &mut Vec<Effect>) {
        let before = self.asks.len();
        self.asks.retain(|_, (of, _)| *of != attempt);
        if before != self.asks.len() {
            effects.push(Effect::QuestionsEnd(attempt));
        }
    }

    /// Takes what a thread delivered.
    pub(crate) fn done(&mut self, done: TunnelDone) -> Vec<Effect> {
        let mut effects = Vec::new();
        match done {
            TunnelDone::Ask {
                attempt,
                prompt,
                reply,
            } => {
                let live = attempt == DOCKER_QUESTIONS
                    || self.masters.values().any(
                        |master| matches!(master.state, State::Opening { attempt: of, .. } if of == attempt),
                    );
                if live {
                    self.next_ask += 1;
                    self.asks.insert(self.next_ask, (attempt, reply));
                    effects.push(Effect::Ask {
                        attempt,
                        ask: self.next_ask,
                        prompt,
                    });
                } else {
                    reply.send(None).ok();
                }
            }
            TunnelDone::Opened {
                target,
                attempt,
                result,
            } => self.opened(&target, attempt, result, &mut effects),
            TunnelDone::Forwarded {
                target,
                attempt,
                server,
                result,
            } => self.forwarded(&target, attempt, &server, result, &mut effects),
            TunnelDone::Ended {
                target,
                attempt,
                last,
            } => self.ended(&target, attempt, &last, &mut effects),
            TunnelDone::Idle { target, idle } => self.idle(&target, idle),
        }
        effects
    }

    fn opened(
        &mut self,
        target: &Target,
        attempt: u64,
        result: Result<i32, String>,
        effects: &mut Vec<Effect>,
    ) {
        self.end_questions(attempt, effects);
        let Some(master) = self.masters.get_mut(target) else {
            return;
        };
        if master.attempt() != Some(attempt) {
            return;
        }
        match result {
            Ok(pid) => {
                info!("ssh tunnel to {} open", target.host);
                master.state = State::Up { attempt, pid };
                if !master.holders.is_empty() {
                    effects.push(Effect::MasterUp {
                        target: target.clone(),
                        ctl: master.ctl.clone(),
                    });
                }
                let opening: Vec<Remote> = master
                    .forwards
                    .iter()
                    .filter(|(_, forward)| forward.way == Way::Opening)
                    .map(|(server, _)| server.clone())
                    .collect();
                for server in opening {
                    self.forward(target, attempt, &server);
                }
                self.unused(target);
            }
            Err(error) => {
                warn!("{error}");
                master.state = State::Down;
                if !master.holders.is_empty() {
                    effects.push(Effect::MasterFailed {
                        target: target.clone(),
                        error: error.clone(),
                    });
                }
                let mut failed = Vec::new();
                for forward in master.forwards.values_mut() {
                    forward.way = Way::Down;
                    failed.append(&mut forward.waiting);
                }
                self.fail(failed, &error, effects);
            }
        }
    }

    fn forwarded(
        &mut self,
        target: &Target,
        attempt: u64,
        server: &Remote,
        result: Result<(), String>,
        effects: &mut Vec<Effect>,
    ) {
        let Some(master) = self.masters.get_mut(target) else {
            return;
        };
        if !matches!(master.state, State::Up { attempt: of, .. } if of == attempt) {
            return;
        }
        let Some(forward) = master.forwards.get_mut(server) else {
            return;
        };
        let waiting = std::mem::take(&mut forward.waiting);
        match result {
            Ok(()) => {
                forward.way = Way::Up;
                for (session, message) in waiting {
                    if let Some(message) = self.pass(session, message) {
                        effects.push(Effect::Send(message));
                    }
                }
            }
            Err(error) => {
                warn!("{error}");
                forward.way = Way::Down;
                self.fail(waiting, &error, effects);
            }
        }
    }

    fn ended(&mut self, target: &Target, attempt: u64, last: &str, effects: &mut Vec<Effect>) {
        let Some(master) = self.masters.get_mut(target) else {
            return;
        };
        if master.attempt() != Some(attempt) {
            return;
        }
        let closing = matches!(master.state, State::Closing { .. });
        master.state = State::Down;
        master.remove_files();
        let reason = if last.is_empty() {
            format!("the ssh connection to {} ended", target.host)
        } else {
            format!("the ssh connection to {} ended: {last}", target.host)
        };
        if !closing {
            warn!("{reason}");
        }
        let mut held = false;
        let waiting: BTreeSet<SessionId> = master
            .forwards
            .values()
            .flat_map(|forward| forward.waiting.iter().map(|(session, _)| *session))
            .collect();
        let mut told = BTreeSet::new();
        for forward in master.forwards.values_mut() {
            forward.way = Way::Down;
            for session in &forward.users {
                if !waiting.contains(session) && told.insert(*session) {
                    effects.push(Effect::Lose {
                        session: *session,
                        reason: reason.clone(),
                    });
                }
            }
            held |= !forward.waiting.is_empty();
        }
        if held {
            for forward in master.forwards.values_mut() {
                if !forward.waiting.is_empty() {
                    forward.way = Way::Opening;
                }
            }
            self.start(target);
        } else {
            self.unused(target);
        }
    }

    fn idle(&mut self, target: &Target, idle: u64) {
        let Some(master) = self.masters.get_mut(target) else {
            return;
        };
        let State::Up { attempt, pid } = master.state else {
            return;
        };
        if master.idle != idle || master.users() > 0 {
            return;
        }
        info!("closing the unused ssh tunnel to {}", target.host);
        master.state = State::Closing { attempt, pid };
        let (ssh, ctl, host) = (self.ssh.clone(), master.ctl.clone(), target.host.clone());
        let close = move || {
            if control(&ssh, &ctl, &host, &[OsStr::new("-O"), OsStr::new("exit")]).is_err() {
                kill(pid);
            }
        };
        thread::Builder::new()
            .name("querion-tunnel-close".to_owned())
            .spawn(close)
            .ok();
    }

    /// The held messages fail with `error`: opens and runs say so, the
    /// sessions of opens end.
    fn fail(&mut self, held: Vec<(SessionId, ToHelper)>, error: &str, effects: &mut Vec<Effect>) {
        for (_, message) in held {
            let of = match message {
                ToHelper::Open { session, .. } => {
                    self.release(session);
                    Of::Session(session)
                }
                ToHelper::Execute { run, .. } | ToHelper::Schema { run, .. } => Of::Run(run),
                _ => continue,
            };
            effects.push(Effect::Say(FromHelper::Failed {
                of,
                error: Error::new(error),
            }));
        }
    }

    /// Starts the master of `target` on a thread of its own.
    fn start(&mut self, target: &Target) {
        let Some(deliver) = self.deliver.clone() else {
            return;
        };
        self.next_attempt += 1;
        let attempt = self.next_attempt;
        let asker = self.asker(attempt, &deliver);
        let shown = self.loader.start(format!("connecting to {}", target.host));
        let Some(master) = self.masters.get_mut(target) else {
            return;
        };
        info!("opening an ssh tunnel to {}", target.host);
        master.state = State::Opening {
            attempt,
            _shown: shown,
        };
        let job = Opening {
            ssh: self.ssh.clone(),
            target: target.clone(),
            ctl: master.ctl.clone(),
            last: Arc::clone(&master.last),
            asker,
            groups: self.groups.clone(),
            attempt,
            deliver,
        };
        let started = thread::Builder::new()
            .name("querion-tunnel".to_owned())
            .spawn(move || job.run());
        if let (Err(err), Some(deliver)) = (started, self.deliver.clone()) {
            deliver(TunnelDone::Opened {
                target: target.clone(),
                attempt,
                result: Err(format!("cannot start a thread: {err}")),
            });
        }
    }

    fn asker(&self, attempt: u64, deliver: &Deliver) -> Option<Asker> {
        let program = match &self.ssh.askpass {
            Some(program) => program.clone(),
            None => std::env::current_exe().ok()?,
        };
        let sockets = self.dir.clone()?;
        let deliver = Arc::clone(deliver);
        Some(Asker {
            program,
            sockets,
            uid: rustix::process::getuid(),
            ask: Arc::new(move |prompt| {
                let (reply, answer) = mpsc::channel();
                deliver(TunnelDone::Ask {
                    attempt,
                    prompt,
                    reply,
                });
                answer
            }),
        })
    }

    /// Asks the standing master of `target` for the forward to `server`.
    fn forward(&self, target: &Target, attempt: u64, server: &Remote) {
        let (Some(deliver), Some(master)) = (self.deliver.clone(), self.masters.get(target)) else {
            return;
        };
        let Some(forward) = master.forwards.get(server) else {
            return;
        };
        let (ssh, ctl, socket) = (self.ssh.clone(), master.ctl.clone(), forward.socket.clone());
        let (target, server) = (target.clone(), server.clone());
        let work = move || {
            let result = open_forward(&ssh, &ctl, &target.host, &socket, &server);
            deliver(TunnelDone::Forwarded {
                target,
                attempt,
                server,
                result,
            });
        };
        thread::Builder::new()
            .name("querion-tunnel-forward".to_owned())
            .spawn(work)
            .ok();
    }

    /// Querion quits: every master is killed and its files removed.
    pub(crate) fn shutdown(&mut self) {
        for (_, master) in self.masters.drain() {
            if let State::Up { pid, .. } | State::Closing { pid, .. } = master.state {
                kill(pid);
            }
            master.remove_files();
        }
        self.sessions.clear();
        self.marks.clear();
        for (_, (_, reply)) in std::mem::take(&mut self.asks) {
            reply.send(None).ok();
        }
    }
}

fn too_long(dir: &Path) -> String {
    format!(
        "{} is too long a path for ssh tunnel sockets; set XDG_RUNTIME_DIR to a shorter one",
        dir.display()
    )
}

/// The arguments of the master of `target` with control socket `ctl`.
pub(crate) fn master_args(ssh: &Ssh, target: &Target, ctl: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    if let Some(config) = &ssh.config {
        args.push("-F".into());
        args.push(config.into());
    }
    args.extend(["-M", "-S"].map(OsString::from));
    args.push(ctl.into());
    args.extend(["-N", "-T", "-a", "-x"].map(OsString::from));
    for option in [
        "ControlPersist=no",
        "ClearAllForwardings=yes",
        "RemoteCommand=none",
        "PermitLocalCommand=no",
        "ForkAfterAuthentication=no",
        "ConnectTimeout=15",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
    ] {
        args.push("-o".into());
        args.push(option.into());
    }
    args.extend(target.ssh_args().into_iter().map(OsString::from));
    args.push("--".into());
    args.push(target.host.clone().into());
    args
}

/// The arguments of `ssh -O` on the master at `ctl`, the user's config
/// not read.
pub(crate) fn control_args(ctl: &Path, host: &str, operation: &[&OsStr]) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-F", "none", "-S"].map(OsString::from).into();
    args.push(ctl.into());
    args.extend(operation.iter().map(|arg| (*arg).to_owned()));
    args.push("--".into());
    args.push(host.into());
    args
}

/// `-L`'s value: `socket` to `remote`, an IPv6 address in brackets.
pub(crate) fn forward_spec(socket: &Path, remote: &Remote) -> OsString {
    let mut spec = socket.as_os_str().to_owned();
    match remote {
        Remote::Tcp { host, port } => {
            let host = if host.contains(':') && !host.starts_with('[') {
                format!("[{host}]")
            } else {
                host.clone()
            };
            spec.push(format!(":{host}:{port}"));
        }
        Remote::Socket(path) => spec.push(format!(":{path}")),
    }
    spec
}

/// Why ssh closed a connection to the socket `path` on `ssh`, from the
/// master's line `channel N: open failed: <reason>`; `None` for another
/// line.
pub(crate) fn socket_failure(ssh: &str, path: &str, line: &str) -> Option<String> {
    let (_, reason) = line.split_once("open failed: ")?;
    if reason.contains("administratively prohibited") {
        return Some(format!("{ssh} does not allow socket forwarding"));
    }
    let reason = reason.strip_prefix("connect failed: ").unwrap_or(reason);
    // sshd gives this one reason whether the socket is missing, not open
    // to the user, or socket forwarding is off (AllowStreamLocalForwarding).
    if reason == "open failed" {
        return Some(format!(
            "cannot connect to {path} through {ssh}: the socket is missing, \
             the ssh user may not open it, or {ssh} does not allow socket forwarding"
        ));
    }
    Some(format!("cannot connect to {path} through {ssh}: {reason}"))
}

/// Runs `ssh -O` with `operation`; `Err` with ssh's last line.
fn control(ssh: &Ssh, ctl: &Path, host: &str, operation: &[&OsStr]) -> Result<(), String> {
    let mut child = Command::new(&ssh.program)
        .args(control_args(ctl, host, operation))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("cannot start ssh: {err}"))?;
    let deadline = Instant::now() + CONTROL_WAIT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                child.kill().ok();
                child.wait().ok();
                return Err("ssh did not answer".to_owned());
            }
        }
    };
    let mut text = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        stderr.read_to_string(&mut text).ok();
    }
    if status.success() {
        Ok(())
    } else {
        let line = text.lines().rev().find(|line| !line.trim().is_empty());
        Err(line.map_or_else(|| status.to_string(), |line| line.trim().to_owned()))
    }
}

fn open_forward(
    ssh: &Ssh,
    ctl: &Path,
    ssh_host: &str,
    socket: &Path,
    remote: &Remote,
) -> Result<(), String> {
    let spec = forward_spec(socket, remote);
    let operation = [
        OsStr::new("-o"),
        OsStr::new("StreamLocalBindMask=0177"),
        OsStr::new("-o"),
        OsStr::new("StreamLocalBindUnlink=yes"),
        OsStr::new("-O"),
        OsStr::new("forward"),
        OsStr::new("-L"),
        spec.as_os_str(),
    ];
    control(ssh, ctl, ssh_host, &operation)
        .map_err(|line| format!("cannot forward to {remote} on {ssh_host}: {line}"))
}

fn kill(pid: i32) {
    if let Some(pid) = Pid::from_raw(pid) {
        rustix::process::kill_process_group(pid, Signal::KILL).ok();
    }
}

/// Whether process `pid` runs.
fn alive(pid: i32) -> bool {
    Pid::from_raw(pid).is_some_and(|pid| {
        !matches!(
            rustix::process::test_kill_process(pid),
            Err(rustix::io::Errno::SRCH)
        )
    })
}

/// Removes the sockets of tunnels in `dir` whose Querion, named in their
/// file name, ended; gives how many.
pub(crate) fn sweep(dir: &Path, own: u32, alive: impl Fn(i32) -> bool) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(owner) else {
            continue;
        };
        if pid != own
            && !alive(i32::try_from(pid).unwrap_or(i32::MAX))
            && fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// The process a tunnel file `db-<pid>-<n>.ctl` or `.sock` is of.
fn owner(name: &str) -> Option<u32> {
    let rest = name.strip_prefix(PREFIX)?;
    let stem = rest
        .strip_suffix(".sock")
        .or_else(|| rest.strip_suffix(".ctl"))?;
    let (pid, n) = stem.split_once('-')?;
    n.parse::<u64>().ok()?;
    pid.parse().ok()
}

/// The master being started on its thread.
struct Opening {
    ssh: Ssh,
    target: Target,
    ctl: PathBuf,
    last: Arc<Mutex<String>>,
    asker: Option<Asker>,
    groups: Groups,
    attempt: u64,
    deliver: Deliver,
}

/// A started master and what reads its stderr.
struct Started {
    child: Child,
    pid: i32,
    last: Arc<Mutex<String>>,
    stderr: Option<JoinHandle<()>>,
}

impl Opening {
    /// Starts the master, says how that went, then waits for its end and
    /// says that too.
    fn run(self) {
        let started = self.start();
        let (target, attempt) = (self.target.clone(), self.attempt);
        let mut started = match started {
            Ok(started) => started,
            Err(error) => {
                (self.deliver)(TunnelDone::Opened {
                    target,
                    attempt,
                    result: Err(error),
                });
                return;
            }
        };
        (self.deliver)(TunnelDone::Opened {
            target: target.clone(),
            attempt,
            result: Ok(started.pid),
        });
        started.child.wait().ok();
        if let Some(thread) = started.stderr.take() {
            thread.join().ok();
        }
        kill(started.pid);
        self.groups.remove(started.pid);
        let last = started.last.lock().map_or_default(|line| line.clone());
        info!("ssh tunnel to {} ended", target.host);
        (self.deliver)(TunnelDone::Ended {
            target,
            attempt,
            last,
        });
    }

    /// The master, once its control socket answers; `Err` with ssh's
    /// last line when it ended before.
    fn start(&self) -> Result<Started, String> {
        let mut command = Command::new(&self.ssh.program);
        command
            .args(master_args(&self.ssh, &self.target, &self.ctl))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0);
        let askpass = self
            .asker
            .as_ref()
            .and_then(|asker| ssh::ask_through(asker, &mut command));
        let mut child = command
            .spawn()
            .map_err(|err| format!("cannot start ssh: {err}"))?;
        let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
        self.groups.add(pid);
        if let Ok(mut last) = self.last.lock() {
            last.clear();
        }
        let last = Arc::clone(&self.last);
        let stderr = child
            .stderr
            .take()
            .and_then(|pipe| ssh::read_stderr(pipe, Arc::clone(&last)));
        loop {
            if !matches!(child.try_wait(), Ok(None)) {
                kill(pid);
                child.wait().ok();
                if let Some(thread) = stderr {
                    thread.join().ok();
                }
                self.groups.remove(pid);
                fs::remove_file(&self.ctl).ok();
                let line = last.lock().map_or_default(|line| line.clone());
                return Err(ssh::ssh_failure(&self.target.host, &line));
            }
            let check = [OsStr::new("-O"), OsStr::new("check")];
            if self.ctl.exists() && control(&self.ssh, &self.ctl, &self.target.host, &check).is_ok()
            {
                break;
            }
            thread::sleep(POLL);
        }
        drop(askpass);
        Ok(Started {
            child,
            pid,
            last,
            stderr,
        })
    }
}

#[cfg(test)]
#[path = "tunnel_tests.rs"]
mod tests;
