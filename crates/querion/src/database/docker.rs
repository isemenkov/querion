//! Databases in Docker containers. The `docker` command, run here or on
//! an ssh host through its tunnel's master, looks the container up at
//! every connect: names outlive ids, addresses and published ports. The
//! ways in follow from what it says (`querion_config::docker`), the relay
//! of `relay.rs` last. The state lives on the UI thread; docker runs on
//! threads.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use log::{debug, info};
use querion_config::discover::Listener;
use querion_config::docker::{
    self as parse, CONTEXT_FORMAT, Container, Context, Facts, INFO_FORMAT, INSPECT_FORMAT,
    Inspected, LIST_FORMAT, NETWORK_FORMAT, PS_FORMAT, PasswordSource, Pick, Running,
};
use querion_config::{Connection, Engine, Place};
use querion_db_protocol::{
    Address, Answer, AskId, Error, FromHelper, Of, SessionId, Target, ToHelper, Way,
};
use querion_remote::Target as SshTarget;
use zeroize::Zeroizing;

use super::relay::Relay;
use super::tunnel::{Holder, Route, Tunnels};
use crate::activity::{Guard, Loader};
use crate::groups::Groups;
use crate::groups::kill;
use crate::ssh::{self, Asker};

/// How long a lookup may take.
pub(crate) const LOOKUP_WAIT: Duration = Duration::from_secs(15);
/// Bytes of docker's output read at most.
const OUTPUT_LIMIT: usize = 1024 * 1024;
const STARTING: &str = "the container is still starting";

/// Words quoted for a POSIX shell.
pub(crate) fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// An ssh master docker's commands run through.
#[derive(Debug, Clone)]
pub(crate) struct Remote {
    pub(crate) ssh: OsString,
    pub(crate) ctl: PathBuf,
    pub(crate) host: String,
}

/// How docker is run: here, or on an ssh host.
#[derive(Clone)]
pub(crate) struct Runner {
    pub(crate) program: OsString,
    pub(crate) context: Option<String>,
    pub(crate) remote: Option<Remote>,
    /// Answers the questions of an `ssh://` context's ssh.
    pub(crate) asker: Option<Asker>,
}

impl std::fmt::Debug for Runner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runner")
            .field("program", &self.program)
            .field("context", &self.context)
            .field("remote", &self.remote)
            .finish_non_exhaustive()
    }
}

/// What a docker command gave.
#[derive(Debug)]
pub(crate) struct Output {
    pub(crate) ok: bool,
    pub(crate) stdout: Zeroizing<Vec<u8>>,
    /// Its last line on stderr that is not empty.
    pub(crate) last: String,
}

impl Output {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

/// Why docker gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failed {
    /// No docker where it runs.
    Missing,
    TimedOut,
    Other(String),
}

impl Runner {
    /// `docker` and its words, with the context.
    pub(crate) fn words(&self, args: &[&str]) -> Vec<OsString> {
        let mut words: Vec<OsString> = Vec::new();
        if let Some(context) = &self.context {
            words.push("--context".into());
            words.push(context.into());
        }
        words.extend(args.iter().map(OsString::from));
        words
    }

    /// The command that runs docker with `args`; through ssh every word is
    /// quoted for the remote shell.
    pub(crate) fn command(&self, args: &[&str]) -> Command {
        match &self.remote {
            None => {
                let mut command = Command::new(&self.program);
                command.args(self.words(args));
                command
            }
            Some(remote) => {
                let mut line = quote(&self.program.to_string_lossy());
                for word in self.words(args) {
                    line.push(' ');
                    line.push_str(&quote(&word.to_string_lossy()));
                }
                remote_command(remote, &line)
            }
        }
    }

    /// A shell script run where docker runs.
    pub(crate) fn shell(&self, script: &str) -> Command {
        match &self.remote {
            None => {
                let mut command = Command::new("sh");
                command.args(["-c", script]);
                command
            }
            Some(remote) => remote_command(remote, &format!("sh -c {}", quote(script))),
        }
    }

    /// Where it runs, for messages: ` on <host>` through ssh.
    fn on(&self) -> String {
        self.remote
            .as_ref()
            .map_or_else(String::new, |remote| format!(" on {}", remote.host))
    }

    /// Runs docker with `args` until `deadline`.
    pub(crate) fn run(
        &self,
        args: &[&str],
        deadline: Instant,
        groups: &Groups,
    ) -> Result<Output, Failed> {
        let command = self.command(args);
        self.run_command(command, (deadline, OUTPUT_LIMIT), groups)
    }

    /// Runs `command` until `deadline`, at most `limit` bytes of each
    /// output read.
    pub(crate) fn run_command(
        &self,
        mut command: Command,
        (deadline, limit): (Instant, usize),
        groups: &Groups,
    ) -> Result<Output, Failed> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let askpass = match (&self.asker, &self.remote) {
            (Some(asker), None) => ssh::ask_through(asker, &mut command),
            _ => None,
        };
        let mut child = command.spawn().map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => Failed::Missing,
            _ => Failed::Other(err.to_string()),
        })?;
        let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
        groups.add(pid);
        let stdout = child.stdout.take().map(|pipe| {
            thread::spawn(move || {
                let mut bytes = Zeroizing::new(Vec::new());
                pipe.take(limit as u64).read_to_end(&mut bytes).ok();
                bytes
            })
        });
        let stderr = child.stderr.take().map(|pipe| {
            thread::spawn(move || {
                let mut text = String::new();
                pipe.take(limit as u64).read_to_string(&mut text).ok();
                text
            })
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                _ => break None,
            }
        };
        kill(pid);
        child.wait().ok();
        groups.remove(pid);
        drop(askpass);
        let stdout = stdout
            .and_then(|thread| thread.join().ok())
            .unwrap_or_default();
        let stderr = stderr
            .and_then(|thread| thread.join().ok())
            .unwrap_or_default();
        let Some(status) = status else {
            return Err(Failed::TimedOut);
        };
        let last = stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_owned();
        for line in stderr.lines().filter(|line| !line.trim().is_empty()) {
            debug!("docker: {}", line.trim());
        }
        // A remote shell says 127 when docker is not there.
        if self.remote.is_some() && status.code() == Some(127) && stdout.is_empty() {
            return Err(Failed::Missing);
        }
        Ok(Output {
            ok: status.success(),
            stdout,
            last,
        })
    }

    /// Why docker failed, as said after `<name>: `.
    fn failed(&self, failed: Failed) -> String {
        match failed {
            Failed::Missing => format!("docker is not installed{}", self.on()),
            Failed::TimedOut => format!("docker did not answer in {}s", LOOKUP_WAIT.as_secs()),
            Failed::Other(why) => format!("cannot run docker{}: {why}", self.on()),
        }
    }

    /// The output of a command that has to succeed, else docker's last
    /// line.
    fn answer(&self, args: &[&str], deadline: Instant, groups: &Groups) -> Result<Output, String> {
        let output = self
            .run(args, deadline, groups)
            .map_err(|failed| self.failed(failed))?;
        if output.ok {
            Ok(output)
        } else if output.last.is_empty() {
            Err(format!("docker{} failed", self.on()))
        } else {
            Err(output.last.clone())
        }
    }
}

fn remote_command(remote: &Remote, line: &str) -> Command {
    let mut command = Command::new(&remote.ssh);
    command
        .args(["-F", "none", "-S"])
        .arg(&remote.ctl)
        .args(["-T", "-o", "BatchMode=yes", "--"])
        .arg(&remote.host)
        .arg(line);
    command
}

/// A container found, and the ways into it.
#[derive(Debug, Clone)]
pub(crate) struct Found {
    /// The full id.
    pub(crate) id: String,
    pub(crate) ways: Vec<parse::Way>,
    /// Its health check said `starting`.
    pub(crate) starting: bool,
    /// Docker's own traffic crosses a network unencrypted.
    pub(crate) network: bool,
}

/// What the lookup asks: the container of `docker` and its server's
/// `port`.
#[derive(Debug, Clone)]
pub(crate) struct Lookup {
    pub(crate) container: Container,
    pub(crate) port: u16,
}

/// Finds the container and the ways into it.
///
/// # Errors
///
/// Why it cannot be connected to, as said after `<name>: `.
pub(crate) fn look_up(runner: &Runner, lookup: &Lookup, groups: &Groups) -> Result<Found, String> {
    let deadline = Instant::now() + LOOKUP_WAIT;
    let shown = lookup.container.to_string();
    let context = context(runner, deadline, groups)?;
    let name = match &lookup.container {
        Container::Name(name) => name.clone(),
        Container::Compose { project, service } => {
            let project_filter = format!("label={}={project}", parse::PROJECT_LABEL);
            let service_filter = format!("label={}={service}", parse::SERVICE_LABEL);
            let args = [
                "ps",
                "-a",
                "--no-trunc",
                "--filter",
                &project_filter,
                "--filter",
                &service_filter,
                "--format",
                PS_FORMAT,
            ];
            let output = runner.answer(&args, deadline, groups)?;
            match parse::pick_service(&parse::parse_ps(&output.text())) {
                Pick::Id(id) => id,
                Pick::None => return Err(format!("no container {shown}")),
                Pick::Many(count) => {
                    return Err(format!("{count} containers of {shown}; set docker"));
                }
            }
        }
    };
    let args = [
        "inspect",
        "--type",
        "container",
        "--format",
        INSPECT_FORMAT,
        "--",
        &name,
    ];
    let output = runner
        .run(&args, deadline, groups)
        .map_err(|failed| runner.failed(failed))?;
    if !output.ok {
        let lower = output.last.to_ascii_lowercase();
        if lower.contains("no such container") || lower.contains("no such object") {
            return Err(format!("no container {shown}"));
        }
        return Err(output.last);
    }
    let inspected = parse::parse_inspect(&output.text())?;
    if let Some(why) = parse::not_running(&inspected, &shown) {
        return Err(why);
    }
    let local = context.as_ref().is_some_and(Context::is_unix)
        && is_here(runner, &inspected, deadline, groups);
    let rootless = local && {
        runner
            .run(&["info", "--format", INFO_FORMAT], deadline, groups)
            .is_ok_and(|output| parse::is_rootless(&output.text()))
    };
    let interfaces = if local && !rootless {
        interfaces(runner, &inspected, deadline, groups)
    } else {
        BTreeMap::new()
    };
    let ways = parse::ways(&Facts {
        inspected: &inspected,
        port: lookup.port,
        local,
        rootless,
        interfaces: &interfaces,
    });
    let tls_env = runner.remote.is_none()
        && std::env::var_os("DOCKER_TLS_VERIFY").is_some_and(|value| !value.is_empty());
    Ok(Found {
        id: inspected.id.clone(),
        ways,
        starting: inspected.health == "starting",
        network: context
            .as_ref()
            .is_some_and(|context| context.is_plain_network(tls_env)),
    })
}

/// The context docker uses; `None` when it does not say.
fn context(runner: &Runner, deadline: Instant, groups: &Groups) -> Result<Option<Context>, String> {
    let mut args = vec!["context", "inspect", "--format", CONTEXT_FORMAT];
    let named;
    if let Some(context) = &runner.context {
        named = context.clone();
        args.push("--");
        args.push(&named);
    }
    let without = Runner {
        context: None,
        ..runner.clone()
    };
    match without.run(&args, deadline, groups) {
        Ok(output) if output.ok => Ok(parse::parse_context(&output.text()).ok()),
        Ok(output) if runner.context.is_some() => Err(output.last),
        Ok(_) => Ok(None),
        Err(failed) => Err(runner.failed(failed)),
    }
}

/// Whether the container's process is one of this machine's, or the ssh
/// host's: its id is in the cgroup of its pid there.
fn is_here(runner: &Runner, inspected: &Inspected, deadline: Instant, groups: &Groups) -> bool {
    if inspected.pid <= 0 {
        return false;
    }
    let path = format!("/proc/{}/cgroup", inspected.pid);
    let cgroup = if runner.remote.is_none() {
        fs::read_to_string(&path).unwrap_or_default()
    } else {
        runner
            .run_command(
                runner.shell(&format!("cat {}", quote(&path))),
                (deadline, OUTPUT_LIMIT),
                groups,
            )
            .map_or_else(|_| String::new(), |output| output.text())
    };
    parse::cgroup_names(&cgroup, &inspected.id)
}

/// Whether the interface of each of the container's bridge networks
/// exists where docker runs, by network id.
fn interfaces(
    runner: &Runner,
    inspected: &Inspected,
    deadline: Instant,
    groups: &Groups,
) -> BTreeMap<String, bool> {
    let ids: BTreeSet<&str> = inspected
        .networks
        .values()
        .map(|endpoint| endpoint.network_id.as_str())
        .filter(|id| parse::is_name(id))
        .collect();
    if ids.is_empty() {
        return BTreeMap::new();
    }
    let mut args = vec!["network", "inspect", "--format", NETWORK_FORMAT, "--"];
    args.extend(ids.iter().copied());
    let Ok(output) = runner.run(&args, deadline, groups) else {
        return BTreeMap::new();
    };
    let named: Vec<(String, String)> = parse::parse_networks(&output.text())
        .into_iter()
        .filter_map(|network| Some((network.id.clone(), network.interface()?)))
        .collect();
    let exists: BTreeSet<String> = if runner.remote.is_none() {
        named
            .iter()
            .filter(|(_, interface)| Path::new("/sys/class/net").join(interface).exists())
            .map(|(_, interface)| interface.clone())
            .collect()
    } else {
        let mut script = String::from("for i in");
        for (_, interface) in &named {
            script.push(' ');
            script.push_str(&quote(interface));
        }
        script.push_str("; do [ -e \"/sys/class/net/$i\" ] && echo \"$i\"; done; true");
        runner
            .run_command(runner.shell(&script), (deadline, OUTPUT_LIMIT), groups)
            .map_or_else(
                |_| BTreeSet::new(),
                |output| output.text().lines().map(str::to_owned).collect(),
            )
    };
    named
        .into_iter()
        .map(|(id, interface)| (id, exists.contains(&interface)))
        .collect()
}

/// The password the container's variables give `user` of `engine`;
/// `Ok(None)` without one. Only the variable wanted is printed.
///
/// # Errors
///
/// Why it could not be read.
pub(crate) fn container_password(
    runner: &Runner,
    id: &str,
    engine: Engine,
    user: &str,
    groups: &Groups,
) -> Result<Option<Answer>, String> {
    let deadline = Instant::now() + LOOKUP_WAIT;
    let (users, names) = parse::password_variables(engine);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let format = parse::variables_format(&users, &names);
    let args = [
        "inspect",
        "--type",
        "container",
        "--format",
        &format,
        "--",
        id,
    ];
    let found = parse::parse_variables(&runner.answer(&args, deadline, groups)?.text());
    let Some(source) = parse::password_source(engine, user, &found) else {
        return Ok(None);
    };
    let (PasswordSource::Variable(name) | PasswordSource::File(name)) = &source;
    let format = parse::variable_format(name);
    let args = [
        "inspect",
        "--type",
        "container",
        "--format",
        &format,
        "--",
        id,
    ];
    let output = runner.answer(&args, deadline, groups)?;
    let Some(value) = parse::variable_value(&output.stdout, name) else {
        return Ok(None);
    };
    let bytes = match source {
        PasswordSource::Variable(_) => Zeroizing::new(value.to_vec()),
        PasswordSource::File(_) => {
            let path = std::str::from_utf8(value)
                .map_err(|_| format!("{name} is not a path"))
                .and_then(|path| parse::secret_path(path).map_err(|why| format!("{name}: {why}")))?
                .to_owned();
            let args = ["exec", id, "cat", "--", &path];
            let output = runner.answer(&args, deadline, groups)?;
            let secret =
                parse::secret_of_file(&output.stdout).map_err(|why| format!("{path}: {why}"))?;
            Zeroizing::new(secret.to_vec())
        }
    };
    Ok(Some(Answer::new(bytes)))
}

/// The user and database a container's variables name for `engine`.
///
/// # Errors
///
/// Why they could not be read.
pub(crate) fn account(
    runner: &Runner,
    id: &str,
    engine: Engine,
    groups: &Groups,
) -> Result<(Option<String>, Option<String>), String> {
    let deadline = Instant::now() + LOOKUP_WAIT;
    let format = parse::variables_format(&parse::ACCOUNT_VARIABLES, &[]);
    let args = [
        "inspect",
        "--type",
        "container",
        "--format",
        &format,
        "--",
        id,
    ];
    let output = runner.answer(&args, deadline, groups)?;
    Ok(parse::account(
        engine,
        &parse::parse_variables(&output.text()),
    ))
}

/// The running containers that hold a database, and the context when
/// its daemon is not on this machine's socket.
///
/// # Errors
///
/// Why docker gave no list.
pub(crate) fn list(
    runner: &Runner,
    groups: &Groups,
) -> Result<(Vec<Running>, Option<String>), String> {
    let deadline = Instant::now() + LOOKUP_WAIT;
    let context = context(runner, deadline, groups)?;
    let output = runner.answer(
        &["ps", "--no-trunc", "--format", LIST_FORMAT],
        deadline,
        groups,
    )?;
    let running = parse::parse_list(&output.text())
        .into_iter()
        .filter(|running| running.engine().is_some())
        .collect();
    let elsewhere = context
        .filter(|context| !context.is_unix())
        .map(|context| context.name);
    Ok((running, elsewhere))
}

/// What docker's threads tell the UI thread.
#[derive(Debug)]
pub(crate) enum DockerDone {
    Looked {
        session: SessionId,
        lookup: u64,
        result: Result<Found, String>,
    },
    Password {
        session: SessionId,
        ask: AskId,
        result: Result<Option<Answer>, String>,
    },
    Listed {
        job: u64,
        result: Result<(Vec<Running>, Option<String>), String>,
    },
    Account {
        job: u64,
        result: Result<(Option<String>, Option<String>), String>,
    },
    Listening {
        job: u64,
        result: Result<Vec<Listener>, String>,
    },
}

pub(crate) type Deliver = Arc<dyn Fn(DockerDone) + Send + Sync>;

/// What the database side does after a docker event.
#[derive(Debug)]
pub(crate) enum Effect {
    Send(ToHelper),
    /// Told to the editor as if the helper said it.
    Say(FromHelper),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waits for its ssh master.
    Master,
    Looking,
    Ready,
    /// Lost: the next message looks it up again.
    Stale,
}

/// A session of a connection in a container.
struct Session {
    name: String,
    engine: Engine,
    lookup: Lookup,
    context: Option<String>,
    ssh: Option<SshTarget>,
    phase: Phase,
    /// Its messages held while it is looked up; its `Open` first.
    held: Vec<ToHelper>,
    found: Option<Found>,
    /// How docker ran for what was found.
    runner: Option<Runner>,
    relay: Option<Relay>,
    /// Raised by each lookup.
    attempt: u64,
    shown: Option<Guard>,
}

/// A listing or a picked container's account, waiting for its master.
struct Job {
    kind: JobKind,
    ssh: SshTarget,
}

enum JobKind {
    List,
    Account {
        id: String,
        engine: Engine,
    },
    /// The servers listening where docker runs.
    Listening,
}

impl JobKind {
    /// The answer of job `job` that could not run for `why`.
    fn failed(&self, job: u64, why: String) -> DockerDone {
        match self {
            Self::List => DockerDone::Listed {
                job,
                result: Err(why),
            },
            Self::Account { .. } => DockerDone::Account {
                job,
                result: Err(why),
            },
            Self::Listening => DockerDone::Listening {
                job,
                result: Err(why),
            },
        }
    }
}

/// The ways into a container made ready.
struct Opened {
    ways: Vec<Way>,
    routes: Vec<Route>,
    relay: Option<Relay>,
}

/// Every session of a connection in a container.
pub(crate) struct Dockers {
    program: OsString,
    groups: Groups,
    loader: Loader,
    deliver: Option<Deliver>,
    sessions: BTreeMap<SessionId, Session>,
    jobs: BTreeMap<u64, Job>,
}

impl std::fmt::Debug for Dockers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dockers")
            .field("sessions", &self.sessions.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// The container a connection is in, with what its sessions need.
pub(crate) fn of(
    connection: &Connection,
) -> Option<(&querion_config::docker::Docker, Engine, u16)> {
    let Place::Server(server) = &connection.place else {
        return None;
    };
    Some((server.docker.as_ref()?, server.engine, server.port))
}

impl Dockers {
    pub(crate) fn new(groups: Groups) -> Self {
        Self {
            program: "docker".into(),
            groups,
            loader: Loader::default(),
            deliver: None,
            sessions: BTreeMap::new(),
            jobs: BTreeMap::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_program(groups: Groups, program: OsString) -> Self {
        Self {
            program,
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

    /// Whether `session` is of a connection in a container.
    pub(crate) fn has(&self, session: SessionId) -> bool {
        self.sessions.contains_key(&session)
    }

    /// Opens `session` of `connection`: `open` is held while the
    /// container is looked up.
    pub(crate) fn open(
        &mut self,
        session: SessionId,
        connection: &Connection,
        open: ToHelper,
        tunnels: &mut Tunnels,
    ) -> Vec<Effect> {
        let Some((docker, engine, port)) = of(connection) else {
            return vec![Effect::Send(open)];
        };
        let ssh = match &connection.place {
            Place::Server(server) => server.ssh_target(),
            Place::Sqlite { .. } => None,
        };
        self.sessions.insert(
            session,
            Session {
                name: connection.name.clone(),
                engine,
                lookup: Lookup {
                    container: docker.container.clone(),
                    port,
                },
                context: docker.context.clone(),
                ssh,
                phase: Phase::Looking,
                held: vec![open],
                found: None,
                runner: None,
                relay: None,
                attempt: 0,
                shown: None,
            },
        );
        self.start(session, tunnels)
    }

    /// Looks the session's container up, once its master stands.
    fn start(&mut self, session: SessionId, tunnels: &mut Tunnels) -> Vec<Effect> {
        let Some(entry) = self.sessions.get_mut(&session) else {
            return Vec::new();
        };
        entry.shown = Some(
            self.loader
                .start(format!("looking up {}", entry.lookup.container)),
        );
        let remote = match &entry.ssh {
            None => None,
            Some(target) => match tunnels.hold(Holder::Session(session), target) {
                Ok(Some(ctl)) => Some(Remote {
                    ssh: tunnels.ssh_program(),
                    ctl,
                    host: target.host.clone(),
                }),
                Ok(None) => {
                    entry.phase = Phase::Master;
                    return Vec::new();
                }
                Err(why) => return self.fail(session, &why),
            },
        };
        self.look_up(session, remote, tunnels);
        Vec::new()
    }

    fn runner(
        &self,
        context: Option<String>,
        remote: Option<Remote>,
        tunnels: &mut Tunnels,
    ) -> Runner {
        let asker = if remote.is_none() {
            tunnels.job_asker()
        } else {
            None
        };
        Runner {
            program: self.program.clone(),
            context,
            remote,
            asker,
        }
    }

    fn look_up(&mut self, session: SessionId, remote: Option<Remote>, tunnels: &mut Tunnels) {
        let Some(deliver) = self.deliver.clone() else {
            return;
        };
        let groups = self.groups.clone();
        let Some(entry) = self.sessions.get(&session) else {
            return;
        };
        let runner = self.runner(entry.context.clone(), remote, tunnels);
        let lookup = entry.lookup.clone();
        let Some(entry) = self.sessions.get_mut(&session) else {
            return;
        };
        entry.attempt += 1;
        entry.phase = Phase::Looking;
        let attempt = entry.attempt;
        let work = move || {
            let result = look_up(&runner, &lookup, &groups);
            deliver(DockerDone::Looked {
                session,
                lookup: attempt,
                result,
            });
        };
        thread::Builder::new()
            .name("querion-docker".to_owned())
            .spawn(work)
            .ok();
    }

    /// The master of `target` stands: what waited for it goes on.
    pub(crate) fn master_up(&mut self, target: &SshTarget, ctl: &Path, tunnels: &mut Tunnels) {
        let waiting: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|(_, entry)| entry.phase == Phase::Master && entry.ssh.as_ref() == Some(target))
            .map(|(session, _)| *session)
            .collect();
        for session in waiting {
            let remote = Remote {
                ssh: tunnels.ssh_program(),
                ctl: ctl.to_owned(),
                host: target.host.clone(),
            };
            self.look_up(session, Some(remote), tunnels);
        }
        let jobs: Vec<u64> = self
            .jobs
            .iter()
            .filter(|(_, job)| &job.ssh == target)
            .map(|(job, _)| *job)
            .collect();
        for id in jobs {
            if let Some(job) = self.jobs.remove(&id) {
                let remote = Remote {
                    ssh: tunnels.ssh_program(),
                    ctl: ctl.to_owned(),
                    host: target.host.clone(),
                };
                self.run_job(id, job.kind, Some(remote), tunnels);
            }
        }
    }

    /// The master of `target` did not open.
    pub(crate) fn master_failed(
        &mut self,
        target: &SshTarget,
        error: &str,
        tunnels: &mut Tunnels,
    ) -> Vec<Effect> {
        let waiting: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|(_, entry)| entry.phase == Phase::Master && entry.ssh.as_ref() == Some(target))
            .map(|(session, _)| *session)
            .collect();
        let mut effects = Vec::new();
        for session in waiting {
            tunnels.unhold(Holder::Session(session));
            effects.extend(self.fail(session, error));
        }
        let jobs: Vec<u64> = self
            .jobs
            .iter()
            .filter(|(_, job)| &job.ssh == target)
            .map(|(job, _)| *job)
            .collect();
        for id in jobs {
            tunnels.unhold(Holder::Job(id));
            if let (Some(job), Some(deliver)) = (self.jobs.remove(&id), &self.deliver) {
                deliver(job.kind.failed(id, error.to_owned()));
            }
        }
        effects
    }

    /// The held messages of `session` fail with `why`: an open ends it.
    fn fail(&mut self, session: SessionId, why: &str) -> Vec<Effect> {
        let Some(entry) = self.sessions.get_mut(&session) else {
            return Vec::new();
        };
        entry.shown = None;
        entry.phase = Phase::Stale;
        let error = Error::new(format!("{}: {why}", entry.name));
        let mut effects = Vec::new();
        let mut ended = false;
        for message in std::mem::take(&mut entry.held) {
            let of = match message {
                ToHelper::Open { .. } => {
                    ended = true;
                    Of::Session(session)
                }
                ToHelper::Execute { run, .. } | ToHelper::Schema { run, .. } => Of::Run(run),
                _ => continue,
            };
            effects.push(Effect::Say(FromHelper::Failed {
                of,
                error: error.clone(),
            }));
        }
        if ended {
            self.sessions.remove(&session);
        }
        effects
    }

    /// Takes what a thread delivered.
    pub(crate) fn done(&mut self, done: DockerDone, tunnels: &mut Tunnels) -> Vec<Effect> {
        match done {
            DockerDone::Looked {
                session,
                lookup,
                result,
            } => {
                let current = self
                    .sessions
                    .get(&session)
                    .is_some_and(|entry| entry.attempt == lookup && entry.phase == Phase::Looking);
                if !current {
                    return Vec::new();
                }
                match result {
                    Ok(found) => self.found(session, found, tunnels),
                    Err(why) => {
                        info!("{why}");
                        self.fail(session, &why)
                    }
                }
            }
            DockerDone::Password {
                session,
                ask,
                result,
            } => {
                let answer = match result {
                    Ok(answer) => answer,
                    Err(why) => {
                        let mut effects = Vec::new();
                        if let Some(entry) = self.sessions.get(&session) {
                            effects.push(Effect::Say(FromHelper::Notice {
                                session,
                                text: format!(
                                    "{}: the container's password was not read: {why}",
                                    entry.name
                                ),
                            }));
                        }
                        effects.push(Effect::Send(ToHelper::Answer { ask, answer: None }));
                        return effects;
                    }
                };
                vec![Effect::Send(ToHelper::Answer { ask, answer })]
            }
            DockerDone::Listed { .. }
            | DockerDone::Account { .. }
            | DockerDone::Listening { .. } => Vec::new(),
        }
    }

    /// The ways of a container found, and the held messages sent on them.
    fn found(&mut self, session: SessionId, found: Found, tunnels: &mut Tunnels) -> Vec<Effect> {
        let Some(entry) = self.sessions.get(&session) else {
            return Vec::new();
        };
        let remote = match &entry.ssh {
            None => None,
            Some(target) => match tunnels.ctl(target) {
                Some(ctl) => Some(Remote {
                    ssh: tunnels.ssh_program(),
                    ctl,
                    host: target.host.clone(),
                }),
                None => {
                    return self.fail(
                        session,
                        &format!("the ssh connection to {} ended", target.host),
                    );
                }
            },
        };
        let runner = self.runner(entry.context.clone(), remote, tunnels);
        let shown = entry.lookup.container.to_string();
        let ssh = entry.ssh.clone();
        let opened = self.open_ways(&found, &runner, &shown, ssh.as_ref(), tunnels);
        let Some(entry) = self.sessions.get_mut(&session) else {
            return Vec::new();
        };
        if opened.ways.is_empty() {
            return self.fail(session, "no way into the container");
        }
        entry.relay = opened.relay;
        entry.runner = Some(runner);
        entry.shown = None;
        entry.phase = Phase::Ready;
        let network = found.network;
        entry.found = Some(found);
        let mut held = std::mem::take(&mut entry.held);
        match held.first_mut() {
            Some(ToHelper::Open {
                target: Target::Postgres(server) | Target::Mysql(server),
                ..
            }) => {
                if let Some(docker) = &mut server.docker {
                    docker.ways = opened.ways;
                    docker.network = network;
                }
            }
            _ => held.insert(
                0,
                ToHelper::Ways {
                    session,
                    ways: opened.ways,
                },
            ),
        }
        tunnels.release_routes(session);
        let mut effects = Vec::new();
        if opened.routes.is_empty() {
            effects.extend(held.into_iter().map(Effect::Send));
        } else {
            let mut held = held.into_iter();
            if let Some(first) = held.next()
                && let Some(first) = tunnels.open(session, opened.routes, first)
            {
                effects.push(Effect::Send(first));
            }
            for message in held {
                if let Some(message) = tunnels.pass(session, message) {
                    effects.push(Effect::Send(message));
                }
            }
        }
        effects
    }

    /// The protocol's ways for those `found` names: through ssh each a
    /// forward, the relay a socket of its own.
    fn open_ways(
        &self,
        found: &Found,
        runner: &Runner,
        shown: &str,
        ssh: Option<&SshTarget>,
        tunnels: &mut Tunnels,
    ) -> Opened {
        let mut ways = Vec::new();
        let mut routes = Vec::new();
        let mut relay = None;
        for way in &found.ways {
            let label = way.label();
            let address = match (way, ssh) {
                (parse::Way::Relay(port), _) => {
                    let started = tunnels.fresh_socket().and_then(|path| {
                        Relay::start(
                            path,
                            runner.clone(),
                            found.id.clone(),
                            *port,
                            shown.to_owned(),
                            self.groups.clone(),
                        )
                        .map_err(|err| format!("cannot start the docker relay: {err}"))
                    });
                    match started {
                        Ok(started) => {
                            let address = Address::Unix(started.path().to_owned());
                            relay = Some(started);
                            address
                        }
                        Err(why) => {
                            info!("{why}");
                            continue;
                        }
                    }
                }
                (way, Some(target)) => {
                    let Some((ip, port)) = way.address() else {
                        continue;
                    };
                    let route = Route::tcp(target.clone(), ip.to_string(), port);
                    match tunnels.socket(&route) {
                        Ok(path) => {
                            routes.push(route);
                            Address::Unix(path)
                        }
                        Err(why) => {
                            info!("{why}");
                            continue;
                        }
                    }
                }
                (way, None) => {
                    let Some((ip, port)) = way.address() else {
                        continue;
                    };
                    Address::Tcp {
                        host: ip.to_string(),
                        port,
                    }
                }
            };
            ways.push(Way { label, address });
        }
        Opened {
            ways,
            routes,
            relay,
        }
    }

    /// `message` of `session`, to be sent now, or held while its
    /// container is looked up again.
    pub(crate) fn pass(
        &mut self,
        session: SessionId,
        message: ToHelper,
        tunnels: &mut Tunnels,
    ) -> Vec<Effect> {
        let Some(entry) = self.sessions.get_mut(&session) else {
            return vec![Effect::Send(message)];
        };
        match entry.phase {
            Phase::Ready => {
                if entry.ssh.is_some() {
                    tunnels
                        .pass(session, message)
                        .map(Effect::Send)
                        .into_iter()
                        .collect()
                } else {
                    vec![Effect::Send(message)]
                }
            }
            Phase::Master | Phase::Looking => {
                entry.held.push(message);
                Vec::new()
            }
            Phase::Stale => {
                entry.held.push(message);
                self.start(session, tunnels)
            }
        }
    }

    /// Drops the held run `run`; whether one was held.
    pub(crate) fn drop_run(&mut self, run: querion_db_protocol::RunId) -> bool {
        let mut found = false;
        for entry in self.sessions.values_mut() {
            entry.held.retain(|message| {
                let of = matches!(message,
                    ToHelper::Execute { run: of, .. } | ToHelper::Schema { run: of, .. } if *of == run);
                found |= of;
                !of
            });
        }
        found
    }

    /// Looks at what the helper said of a session in a container: `None`
    /// for what is answered here.
    pub(crate) fn seen(&mut self, message: FromHelper) -> Option<FromHelper> {
        match message {
            FromHelper::Lost {
                session,
                ref reason,
            } => {
                if let Some(entry) = self.sessions.get_mut(&session)
                    && entry.phase == Phase::Ready
                {
                    debug!(
                        "{}: {reason}; looked up again before the next statement",
                        entry.name
                    );
                    entry.phase = Phase::Stale;
                }
                Some(message)
            }
            FromHelper::Failed {
                of: Of::Session(session),
                mut error,
            } => {
                if let Some(entry) = self.sessions.get(&session) {
                    if let Some(why) = entry.relay.as_ref().and_then(Relay::failure) {
                        error = Error::new(format!("{}: {why}", entry.name));
                    } else if entry.found.as_ref().is_some_and(|found| found.starting) {
                        error.message = format!("{}; {STARTING}", error.message);
                    }
                }
                Some(FromHelper::Failed {
                    of: Of::Session(session),
                    error,
                })
            }
            FromHelper::ContainerPassword { ask, session, user } => {
                self.read_password(session, ask, user);
                None
            }
            message => Some(message),
        }
    }

    fn read_password(&self, session: SessionId, ask: AskId, user: String) {
        let Some(deliver) = self.deliver.clone() else {
            return;
        };
        let entry = self.sessions.get(&session);
        let id = entry.and_then(|entry| entry.found.as_ref().map(|found| found.id.clone()));
        let (Some(entry), Some(id)) = (entry, id) else {
            deliver(DockerDone::Password {
                session,
                ask,
                result: Ok(None),
            });
            return;
        };
        let Some(runner) = entry.runner.clone() else {
            deliver(DockerDone::Password {
                session,
                ask,
                result: Ok(None),
            });
            return;
        };
        let (engine, groups) = (entry.engine, self.groups.clone());
        let work = move || {
            let result = container_password(&runner, &id, engine, &user, &groups);
            deliver(DockerDone::Password {
                session,
                ask,
                result,
            });
        };
        thread::Builder::new()
            .name("querion-docker-password".to_owned())
            .spawn(work)
            .ok();
    }

    /// The session ended: its relay stops and its master may close.
    pub(crate) fn release(&mut self, session: SessionId, tunnels: &mut Tunnels) {
        if self.sessions.remove(&session).is_some() {
            tunnels.unhold(Holder::Session(session));
        }
    }

    pub(crate) fn release_all(&mut self, tunnels: &mut Tunnels) {
        let sessions: Vec<SessionId> = self.sessions.keys().copied().collect();
        for session in sessions {
            self.release(session, tunnels);
        }
    }

    /// Lists the running containers that hold a database, on `ssh` when
    /// given; `DockerDone::Listed` says what was found.
    pub(crate) fn list(&mut self, job: u64, ssh: Option<SshTarget>, tunnels: &mut Tunnels) {
        self.job(job, JobKind::List, ssh, tunnels);
    }

    /// Finds the servers listening on `ssh` when given, else here;
    /// `DockerDone::Listening` says what was found.
    pub(crate) fn listening(&mut self, job: u64, ssh: Option<SshTarget>, tunnels: &mut Tunnels) {
        self.job(job, JobKind::Listening, ssh, tunnels);
    }

    /// Reads the user and database the variables of container `id` name.
    pub(crate) fn account(
        &mut self,
        job: u64,
        id: String,
        engine: Engine,
        ssh: Option<SshTarget>,
        tunnels: &mut Tunnels,
    ) {
        self.job(job, JobKind::Account { id, engine }, ssh, tunnels);
    }

    fn job(&mut self, job: u64, kind: JobKind, ssh: Option<SshTarget>, tunnels: &mut Tunnels) {
        let Some(target) = ssh else {
            self.run_job(job, kind, None, tunnels);
            return;
        };
        match tunnels.hold(Holder::Job(job), &target) {
            Ok(Some(ctl)) => {
                let remote = Remote {
                    ssh: tunnels.ssh_program(),
                    ctl,
                    host: target.host.clone(),
                };
                self.run_job(job, kind, Some(remote), tunnels);
            }
            Ok(None) => {
                self.jobs.insert(job, Job { kind, ssh: target });
            }
            Err(why) => {
                if let Some(deliver) = &self.deliver {
                    deliver(kind.failed(job, why));
                }
            }
        }
    }

    fn run_job(&self, job: u64, kind: JobKind, remote: Option<Remote>, tunnels: &mut Tunnels) {
        let Some(deliver) = self.deliver.clone() else {
            return;
        };
        let runner = self.runner(None, remote, tunnels);
        let groups = self.groups.clone();
        let work = move || {
            deliver(match kind {
                JobKind::List => DockerDone::Listed {
                    job,
                    result: list(&runner, &groups),
                },
                JobKind::Account { id, engine } => DockerDone::Account {
                    job,
                    result: account(&runner, &id, engine, &groups),
                },
                JobKind::Listening => DockerDone::Listening {
                    job,
                    result: super::discover::listening(&runner, &groups),
                },
            });
        };
        thread::Builder::new()
            .name("querion-docker-list".to_owned())
            .spawn(work)
            .ok();
    }

    /// A job ended: its master may close.
    pub(crate) fn job_done(&mut self, job: u64, tunnels: &mut Tunnels) {
        self.jobs.remove(&job);
        tunnels.unhold(Holder::Job(job));
    }

    /// Querion quits: every relay stops.
    pub(crate) fn shutdown(&mut self) {
        self.sessions.clear();
        self.jobs.clear();
    }
}

#[cfg(test)]
#[path = "docker_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "docker_live.rs"]
mod live;
