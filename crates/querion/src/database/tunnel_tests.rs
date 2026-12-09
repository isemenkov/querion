use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::process::Child;
use std::sync::mpsc::{Receiver, RecvTimeoutError};

use querion_db_protocol::{Access, Server, Sql, Target as Place};

use super::*;
use crate::test_dir::TestDir;

const LIMIT: Duration = Duration::from_secs(20);
const SSHD: &str = "/usr/sbin/sshd";

fn ok<T, E: fmt::Display>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|err| panic!("{err}"))
}

fn target(text: &str) -> Target {
    ok(Target::parse(text.as_bytes()))
}

#[test]
fn the_master_keeps_the_users_forwards_and_commands_out() {
    let ssh = Ssh {
        config: Some("/t/config".into()),
        ..Ssh::default()
    };
    let args = master_args(
        &ssh,
        &target("ssh://deploy@bastion:2222"),
        Path::new("/r/c.ctl"),
    );
    let args: Vec<&str> = args.iter().filter_map(|arg| arg.to_str()).collect();
    assert_eq!(
        args,
        [
            "-F",
            "/t/config",
            "-M",
            "-S",
            "/r/c.ctl",
            "-N",
            "-T",
            "-a",
            "-x",
            "-o",
            "ControlPersist=no",
            "-o",
            "ClearAllForwardings=yes",
            "-o",
            "RemoteCommand=none",
            "-o",
            "PermitLocalCommand=no",
            "-o",
            "ForkAfterAuthentication=no",
            "-o",
            "ConnectTimeout=15",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "-l",
            "deploy",
            "-p",
            "2222",
            "--",
            "bastion",
        ]
    );
    let control = control_args(
        Path::new("/r/c.ctl"),
        "bastion",
        &[OsStr::new("-O"), OsStr::new("check")],
    );
    let control: Vec<&str> = control.iter().filter_map(|arg| arg.to_str()).collect();
    assert_eq!(
        control,
        [
            "-F", "none", "-S", "/r/c.ctl", "-O", "check", "--", "bastion"
        ]
    );
}

fn tcp(host: &str, port: u16) -> Remote {
    Remote::Tcp {
        host: host.to_owned(),
        port,
    }
}

#[test]
fn a_forward_names_an_ipv6_address_in_brackets_and_a_socket_by_path() {
    let socket = Path::new("/r/db-1-2.sock");
    assert_eq!(
        forward_spec(socket, &tcp("db.internal", 5432)),
        OsString::from("/r/db-1-2.sock:db.internal:5432")
    );
    assert_eq!(
        forward_spec(socket, &tcp("::1", 3306)),
        OsString::from("/r/db-1-2.sock:[::1]:3306")
    );
    assert_eq!(
        forward_spec(socket, &tcp("[::1]", 3306)),
        OsString::from("/r/db-1-2.sock:[::1]:3306")
    );
    assert_eq!(
        forward_spec(
            socket,
            &Remote::Socket("/run/postgresql/.s.PGSQL.5432".to_owned())
        ),
        OsString::from("/r/db-1-2.sock:/run/postgresql/.s.PGSQL.5432")
    );
}

#[test]
fn ssh_s_channel_refusals_say_why_a_socket_was_not_reached() {
    let path = "/run/mysqld/mysqld.sock";
    assert_eq!(
        socket_failure(
            "db1",
            path,
            "channel 3: open failed: administratively prohibited: open failed"
        )
        .as_deref(),
        Some("db1 does not allow socket forwarding")
    );
    assert_eq!(
        socket_failure(
            "db1",
            path,
            "channel 2: open failed: connect failed: No such file or directory"
        )
        .as_deref(),
        Some("cannot connect to /run/mysqld/mysqld.sock through db1: No such file or directory")
    );
    assert_eq!(
        socket_failure(
            "db1",
            path,
            "channel 2: open failed: connect failed: open failed"
        )
        .as_deref(),
        Some(
            "cannot connect to /run/mysqld/mysqld.sock through db1: the socket is missing, \
             the ssh user may not open it, or db1 does not allow socket forwarding"
        )
    );
    assert_eq!(socket_failure("db1", path, "Authenticated to db1"), None);
}

#[test]
fn a_socket_path_with_a_colon_is_refused() {
    let dir = TestDir::new("tunnel-colon");
    let mut tunnels = Tunnels::with(Groups::default(), Ssh::default(), dir.path().into(), IDLE);
    let route = Route {
        ssh: target("ssh://h"),
        to: Remote::Socket("/run/a:b.sock".to_owned()),
    };
    let error = tunnels.socket(&route).err().unwrap_or_default();
    assert_eq!(
        error,
        "/run/a:b.sock: ssh cannot forward to a socket whose path has a ':'"
    );
}

#[test]
fn files_of_ended_querions_are_swept_and_others_kept() {
    let dir = TestDir::new("tunnel-sweep");
    for name in [
        "db-10-1.ctl",
        "db-10-2.sock",
        "db-20-1.sock",
        "db-30-1.sock",
        "db-x-1.sock",
        "db-10-1.ctl.AbCdEfGhIjKlMnOp",
        "askpass-ssh-10-1",
    ] {
        ok(fs::write(dir.path().join(name), ""));
    }
    let removed = sweep(dir.path(), 30, |pid| pid == 20);
    assert_eq!(removed, 2);
    let mut left: Vec<String> = ok(fs::read_dir(dir.path()))
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [
            "askpass-ssh-10-1",
            "db-10-1.ctl.AbCdEfGhIjKlMnOp",
            "db-20-1.sock",
            "db-30-1.sock",
            "db-x-1.sock"
        ]
    );
}

#[test]
fn a_dir_too_long_for_a_socket_is_refused() {
    let long = PathBuf::from(format!("/{}", "d".repeat(95)));
    let mut tunnels = Tunnels::with(Groups::default(), Ssh::default(), long, IDLE);
    let route = Route::tcp(target("ssh://h"), "127.0.0.1".to_owned(), 5432);
    let error = tunnels.socket(&route).err().unwrap_or_default();
    assert!(error.contains("too long a path"), "{error}");
}

/// A private `sshd` on a port of 127.0.0.1 that lets this user in with
/// a key, and an `ssh_config` that reaches it as `t`.
struct Sshd {
    dir: TestDir,
    child: Option<Child>,
    port: u16,
    config: PathBuf,
}

fn free_port() -> u16 {
    ok(ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))).local_addr()).port()
}

fn keygen(path: &Path) {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(path)
        .stdin(Stdio::null())
        .status();
    assert!(ok(status).success(), "ssh-keygen failed");
}

impl Sshd {
    fn start(name: &str) -> Self {
        Self::start_with(name, "")
    }

    /// An sshd whose config has `more` too.
    fn start_with(name: &str, more: &str) -> Self {
        assert!(
            Path::new(SSHD).exists(),
            "{SSHD} is not installed; rebuild the dev image"
        );
        let dir = TestDir::new(name);
        let root = dir.path();
        ok(fs::set_permissions(root, fs::Permissions::from_mode(0o700)));
        keygen(&root.join("host"));
        keygen(&root.join("user"));
        keygen(&root.join("stranger"));
        ok(fs::copy(root.join("user.pub"), root.join("authorized")));
        let host_key = ok(fs::read_to_string(root.join("host.pub")));
        let port = free_port();
        ok(fs::write(
            root.join("known"),
            format!("[127.0.0.1]:{port} {host_key}"),
        ));
        ok(fs::write(
            root.join("sshd_config"),
            format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {r}/host\n\
                 AuthorizedKeysFile {r}/authorized\nPidFile {r}/sshd.pid\nStrictModes no\n\
                 UsePAM no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n\
                 AllowTcpForwarding yes\n{more}",
                r = root.display()
            ),
        ));
        let config = root.join("ssh_config");
        let mut sshd = Self {
            dir,
            child: None,
            port,
            config,
        };
        sshd.client("user", "known", "");
        sshd.run();
        sshd
    }

    fn run(&mut self) {
        let root = self.dir.path();
        let mut command = Command::new(SSHD);
        command
            .args(["-D", "-e", "-f"])
            .arg(root.join("sshd_config"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(ok(fs::File::create(root.join("sshd.log"))))
            .process_group(0);
        self.child = Some(ok(command.spawn()));
        let deadline = Instant::now() + LIMIT;
        while std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).is_err() {
            assert!(Instant::now() < deadline, "sshd did not start");
            thread::sleep(POLL);
        }
    }

    /// The client's config: key `key`, known hosts `known`, and `more`.
    fn client(&self, key: &str, known: &str, more: &str) {
        let root = self.dir.path();
        ok(fs::write(
            &self.config,
            format!(
                "Host t\n  HostName 127.0.0.1\n  Port {}\n  IdentityFile {r}/{key}\n  \
                 IdentitiesOnly yes\n  UserKnownHostsFile {r}/{known}\n  \
                 GlobalKnownHostsFile /dev/null\n  StrictHostKeyChecking ask\n  \
                 PasswordAuthentication no\n  KbdInteractiveAuthentication no\n{more}",
                self.port,
                r = root.display()
            ),
        ));
    }

    /// Kills sshd and every connection it serves, which are its
    /// descendants in sessions of their own.
    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
            for pid in descendants(pid) {
                if let Some(pid) = Pid::from_raw(pid) {
                    rustix::process::kill_process(pid, Signal::KILL).ok();
                }
            }
            kill(pid);
            child.wait().ok();
        }
    }

    /// The askpass stand-in that answers every question with `answer`
    /// through Querion's socket, as Querion's own binary does.
    fn askpass(&self) -> PathBuf {
        let path = self.dir.path().join("askpass");
        ok(fs::write(
            &path,
            br#"#!/usr/bin/env python3
import os, socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(os.environ["QUERION_ASKPASS"])
s.sendall(sys.argv[1].encode())
s.shutdown(socket.SHUT_WR)
reply = b""
while chunk := s.recv(4096):
    reply += chunk
if reply[:1] != b"\x01":
    sys.exit(1)
sys.stdout.write(reply[1:].decode() + "\n")
"#,
        ));
        ok(fs::set_permissions(
            &path,
            fs::Permissions::from_mode(0o755),
        ));
        path
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The processes below `root`, read from `/proc`.
fn descendants(root: i32) -> Vec<i32> {
    let parents: Vec<(i32, i32)> = ok(fs::read_dir("/proc"))
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
            let stat = fs::read_to_string(entry.path().join("stat")).ok()?;
            let parent = stat
                .rsplit_once(')')?
                .1
                .split_whitespace()
                .nth(1)?
                .parse()
                .ok()?;
            Some((pid, parent))
        })
        .collect();
    let mut found = vec![root];
    let mut at = 0;
    while at < found.len() {
        let of = found[at];
        found.extend(
            parents
                .iter()
                .filter(|(_, parent)| *parent == of)
                .map(|(pid, _)| *pid),
        );
        at += 1;
    }
    found.remove(0);
    found
}

/// A server that greets each connection with `hello` and closes it.
fn greeter() -> u16 {
    let listener = ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)));
    let port = ok(listener.local_addr()).port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            stream.write_all(b"hello").ok();
        }
    });
    port
}

/// A server on a Unix socket at `path` that greets each connection with
/// `hello` and closes it.
fn socket_greeter(path: &Path) {
    let listener = ok(std::os::unix::net::UnixListener::bind(path));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            stream.write_all(b"hello").ok();
        }
    });
}

/// Tunnels as the database side drives them, with what they did.
struct Fixture {
    sshd: Sshd,
    tunnels: Tunnels,
    events: Receiver<TunnelDone>,
    sent: Vec<ToHelper>,
    said: Vec<FromHelper>,
    lost: Vec<(SessionId, String)>,
    asked: Vec<String>,
    /// The answer every question gets.
    answer: Option<&'static str>,
    masters_up: Vec<Result<PathBuf, String>>,
    groups: Groups,
}

impl Fixture {
    fn new(name: &str) -> Self {
        Self::with(name, Duration::from_millis(300))
    }

    fn with(name: &str, idle: Duration) -> Self {
        Self::of(Sshd::start(name), idle)
    }

    fn of(sshd: Sshd, idle: Duration) -> Self {
        let sockets = sshd.dir.path().join("run");
        ok(fs::create_dir(&sockets));
        ok(fs::set_permissions(
            &sockets,
            fs::Permissions::from_mode(0o700),
        ));
        let ssh = Ssh {
            program: "ssh".into(),
            config: Some(sshd.config.clone()),
            askpass: Some(sshd.askpass()),
        };
        let groups = Groups::default();
        let mut tunnels = Tunnels::with(groups.clone(), ssh, sockets, idle);
        let (events, received) = mpsc::channel();
        let events = Mutex::new(events);
        tunnels.deliver_with(|| {
            Arc::new(move |done| {
                events.lock().map(|events| events.send(done).ok()).ok();
            })
        });
        Self {
            sshd,
            tunnels,
            events: received,
            sent: Vec::new(),
            said: Vec::new(),
            lost: Vec::new(),
            asked: Vec::new(),
            answer: None,
            masters_up: Vec::new(),
            groups,
        }
    }

    fn route(port: u16) -> Route {
        Route::tcp(target("ssh://t"), "127.0.0.1".to_owned(), port)
    }

    /// Opens session `session` to `port`; the socket it is to use.
    fn open(&mut self, session: u64, port: u16) -> PathBuf {
        self.open_route(session, Self::route(port))
    }

    /// Opens session `session` on `route`; the socket it is to use.
    fn open_route(&mut self, session: u64, route: Route) -> PathBuf {
        let socket = ok(self.tunnels.socket(&route));
        let open = ToHelper::Open {
            session: SessionId(session),
            target: Place::Postgres(Server {
                name: "a".to_owned(),
                host: "127.0.0.1".to_owned(),
                port: 5432,
                user: "me".to_owned(),
                database: None,
                tls: None,
                ca: None,
                client: None,
                keyring: false,
                tunnel: None,
                docker: None,
            }),
            access: Access::default(),
        };
        if let Some(open) = self.tunnels.open(SessionId(session), vec![route], open) {
            self.sent.push(open);
        }
        socket
    }

    fn take(&mut self, done: TunnelDone) {
        for effect in self.tunnels.done(done) {
            match effect {
                Effect::Send(message) => self.sent.push(message),
                Effect::Say(message) => self.said.push(message),
                Effect::Lose { session, reason } => self.lost.push((session, reason)),
                Effect::Ask { ask, prompt, .. } => {
                    self.asked.push(prompt);
                    let answer = self.answer.map(|answer| Answer::new(answer.to_owned()));
                    self.tunnels.answer(ask, answer);
                }
                Effect::QuestionsEnd(_) => {}
                Effect::MasterUp { ctl, .. } => self.masters_up.push(Ok(ctl)),
                Effect::MasterFailed { error, .. } => self.masters_up.push(Err(error)),
            }
        }
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + LIMIT;
        while !done(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(event) => self.take(event),
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                    let log = fs::read_to_string(self.sshd.dir.path().join("sshd.log"));
                    panic!("no {what}; sshd: {}", log.unwrap_or_default());
                }
            }
        }
    }

    fn masters(&self) -> usize {
        self.tunnels.masters.len()
    }

    fn sockets(&self) -> Vec<String> {
        let mut names: Vec<String> = ok(fs::read_dir(self.sshd.dir.path().join("run")))
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.starts_with(PREFIX))
            .collect();
        names.sort();
        names
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.tunnels.shutdown();
    }
}

fn greeting(socket: &Path) -> Vec<u8> {
    let mut stream = ok(UnixStream::connect(socket));
    let mut got = Vec::new();
    stream.read_to_end(&mut got).ok();
    got
}

#[test]
fn a_forward_reaches_the_server_through_a_private_socket() {
    let mut fixture = Fixture::new("tunnel-forward");
    let port = greeter();
    let socket = fixture.open(1, port);
    assert!(fixture.sent.is_empty(), "held until the forward stands");
    fixture.until("open sent", |f| !f.sent.is_empty());
    assert!(matches!(fixture.sent[0], ToHelper::Open { .. }));
    assert_eq!(greeting(&socket), b"hello");
    let mode = ok(fs::metadata(&socket)).permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    fixture.tunnels.shutdown();
    assert!(fixture.sockets().is_empty(), "{:?}", fixture.sockets());
}

#[test]
fn sessions_share_the_master_and_a_statement_passes_at_once() {
    let mut fixture = Fixture::new("tunnel-share");
    let (one, two) = (greeter(), greeter());
    let first = fixture.open(1, one);
    fixture.until("first open", |f| f.sent.len() == 1);
    let same = fixture.open(2, one);
    assert_eq!(first, same);
    assert_eq!(fixture.sent.len(), 2, "the forward stands already");
    let other = fixture.open(3, two);
    assert_ne!(first, other);
    fixture.until("third open", |f| f.sent.len() == 3);
    assert_eq!(fixture.masters(), 1);
    let run = ToHelper::Execute {
        session: SessionId(1),
        run: RunId(1),
        sql: Sql("select 1".to_owned()),
    };
    assert!(fixture.tunnels.pass(SessionId(1), run).is_some());
    assert_eq!(greeting(&other), b"hello");
    assert_eq!(fixture.sockets().len(), 3, "{:?}", fixture.sockets());
}

#[test]
fn a_holder_opens_the_master_and_keeps_it_until_unheld() {
    let mut fixture = Fixture::new("tunnel-hold");
    let ssh = Fixture::route(1).ssh;
    let held = ok(fixture.tunnels.hold(Holder::Job(1), &ssh));
    assert_eq!(held, None, "the master opens first");
    assert_eq!(fixture.tunnels.ctl(&ssh), None);
    fixture.until("the master", |f| !f.masters_up.is_empty());
    let Some(Ok(ctl)) = fixture.masters_up.first().cloned() else {
        panic!("{:?}", fixture.masters_up);
    };
    assert_eq!(fixture.tunnels.ctl(&ssh), Some(ctl.clone()));
    assert_eq!(
        ok(fixture.tunnels.hold(Holder::Session(SessionId(2)), &ssh)),
        Some(ctl)
    );
    fixture.tunnels.unhold(Holder::Job(1));
    fixture.tunnels.release(SessionId(2));
    fixture.until("the master's end", |f| f.masters() == 0);
    assert_eq!(fixture.masters_up.len(), 1);
    assert_eq!(fixture.groups.pids(), Vec::<i32>::new());
}

#[test]
fn a_session_of_several_forwards_waits_for_them_all() {
    let mut fixture = Fixture::new("tunnel-routes");
    let (one, two) = (Fixture::route(greeter()), Fixture::route(greeter()));
    let first = ok(fixture.tunnels.socket(&one));
    let second = ok(fixture.tunnels.socket(&two));
    let open = ToHelper::Execute {
        session: SessionId(1),
        run: RunId(1),
        sql: Sql("select 1".to_owned()),
    };
    let passed = fixture.tunnels.open(SessionId(1), vec![one, two], open);
    assert!(passed.is_none(), "held until both forwards stand");
    fixture.until("the statement", |f| f.sent.len() == 1);
    assert_eq!(greeting(&first), b"hello");
    assert_eq!(greeting(&second), b"hello");
    fixture.tunnels.release_routes(SessionId(1));
    fixture.until("the master's end", |f| f.masters() == 0);
    assert!(fixture.lost.is_empty(), "{:?}", fixture.lost);
}

#[test]
fn the_last_session_s_end_closes_the_master_after_a_while() {
    let mut fixture = Fixture::new("tunnel-idle");
    let port = greeter();
    fixture.open(1, port);
    fixture.open(2, port);
    fixture.until("opens", |f| f.sent.len() == 2);
    fixture.tunnels.release(SessionId(1));
    fixture.tunnels.release(SessionId(2));
    fixture.open(3, port);
    assert_eq!(fixture.sent.len(), 3, "a new session keeps it");
    fixture.tunnels.release(SessionId(3));
    fixture.until("the master's end", |f| f.masters() == 0);
    assert!(fixture.lost.is_empty(), "{:?}", fixture.lost);
    assert!(fixture.sockets().is_empty(), "{:?}", fixture.sockets());
    assert_eq!(fixture.groups.pids(), Vec::<i32>::new());
}

#[test]
fn a_wrong_key_fails_the_open_with_ssh_s_last_line() {
    let mut fixture = Fixture::new("tunnel-key");
    fixture.sshd.client("stranger", "known", "");
    fixture.open(1, greeter());
    fixture.until("the failure", |f| !f.said.is_empty());
    let FromHelper::Failed {
        of: Of::Session(SessionId(1)),
        error,
    } = &fixture.said[0]
    else {
        panic!("{:?}", fixture.said);
    };
    assert!(
        error.message.starts_with("cannot connect to t: ")
            && error.message.contains("Permission denied"),
        "{}",
        error.message
    );
    assert_eq!(fixture.sent, []);
    assert!(!fixture.tunnels.has(SessionId(1)));
    assert_eq!(fixture.masters(), 0);
    assert!(fixture.sockets().is_empty(), "{:?}", fixture.sockets());
}

#[test]
fn an_unknown_host_key_is_asked_and_a_refusal_fails_the_open() {
    let mut fixture = Fixture::new("tunnel-host-key");
    ok(fs::write(fixture.sshd.dir.path().join("empty"), ""));
    fixture.sshd.client("user", "empty", "");
    fixture.open(1, greeter());
    fixture.until("the failure", |f| !f.said.is_empty());
    assert!(
        fixture
            .asked
            .iter()
            .any(|prompt| prompt.contains("continue connecting")),
        "{:?}",
        fixture.asked
    );
    assert_eq!(fixture.sent, []);
    let known = fs::read_to_string(fixture.sshd.dir.path().join("empty"));
    assert_eq!(known.ok().as_deref(), Some(""));
}

#[test]
fn a_port_that_refuses_still_forwards_and_closes_each_connection() {
    let mut fixture = Fixture::new("tunnel-refused");
    let socket = fixture.open(1, free_port());
    fixture.until("open sent", |f| !f.sent.is_empty());
    assert_eq!(greeting(&socket), b"");
}

#[test]
fn a_killed_sshd_loses_the_sessions_and_the_next_statement_opens_again() {
    let mut fixture = Fixture::new("tunnel-killed");
    let port = greeter();
    let socket = fixture.open(1, port);
    fixture.until("open sent", |f| f.sent.len() == 1);
    fixture.sshd.kill();
    fixture.until("the loss", |f| !f.lost.is_empty());
    assert_eq!(fixture.lost[0].0, SessionId(1));
    assert!(
        fixture.lost[0]
            .1
            .starts_with("the ssh connection to t ended"),
        "{}",
        fixture.lost[0].1
    );
    assert!(!socket.exists());
    fixture.sshd.run();
    let run = ToHelper::Execute {
        session: SessionId(1),
        run: RunId(7),
        sql: Sql("select 1".to_owned()),
    };
    assert!(fixture.tunnels.pass(SessionId(1), run).is_none());
    fixture.until("the statement sent", |f| f.sent.len() == 2);
    assert!(matches!(
        fixture.sent[1],
        ToHelper::Execute { run: RunId(7), .. }
    ));
    assert_eq!(greeting(&socket), b"hello");
}

#[test]
fn a_statement_whose_tunnel_cannot_open_fails_alone() {
    let mut fixture = Fixture::new("tunnel-reopen");
    fixture.open(1, greeter());
    fixture.until("open sent", |f| f.sent.len() == 1);
    fixture.sshd.kill();
    fixture.until("the loss", |f| !f.lost.is_empty());
    let run = ToHelper::Execute {
        session: SessionId(1),
        run: RunId(7),
        sql: Sql("select 1".to_owned()),
    };
    assert!(fixture.tunnels.pass(SessionId(1), run).is_none());
    fixture.until("the failure", |f| !f.said.is_empty());
    assert!(
        matches!(&fixture.said[0], FromHelper::Failed { of: Of::Run(RunId(7)), error } if error.message.starts_with("cannot connect to t")),
        "{:?}",
        fixture.said
    );
    assert!(fixture.tunnels.has(SessionId(1)), "the session stays, lost");
}

#[test]
fn the_users_own_config_opens_no_forward_and_no_master() {
    let mut fixture = Fixture::new("tunnel-config");
    let taken = ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)));
    let taken_port = ok(taken.local_addr()).port();
    let own_ctl = fixture.sshd.dir.path().join("own-%C");
    let free = free_port();
    fixture.sshd.client(
        "user",
        "known",
        &format!(
            "  ControlMaster auto\n  ControlPath {}\n  RemoteCommand false\n  \
             LocalForward 127.0.0.1:{taken_port} 127.0.0.1:1\n  \
             LocalForward 127.0.0.1:{free} 127.0.0.1:1\n  ExitOnForwardFailure yes\n",
            own_ctl.display()
        ),
    );
    let socket = fixture.open(1, greeter());
    fixture.until("open sent", |f| f.sent.len() == 1);
    assert_eq!(greeting(&socket), b"hello");
    assert!(
        std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, free)).is_err(),
        "the config's LocalForward is not opened"
    );
    let own: Vec<_> = ok(fs::read_dir(fixture.sshd.dir.path()))
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("own-"))
        .collect();
    assert!(own.is_empty(), "the config's ControlPath is not used");
    drop(taken);
}

fn socket_route(path: &Path) -> Route {
    Route {
        ssh: target("ssh://t"),
        to: Remote::Socket(path.display().to_string()),
    }
}

/// What the helper's failed open of session 1 becomes, once ssh said
/// why it closed the connection.
fn failure_said(fixture: &Fixture) -> String {
    let failed = || FromHelper::Failed {
        of: Of::Session(SessionId(1)),
        error: Error::new("cannot connect: connection closed"),
    };
    let deadline = Instant::now() + LIMIT;
    loop {
        if let FromHelper::Failed { error, .. } = fixture.tunnels.seen(failed())
            && error.message != "cannot connect: connection closed"
        {
            return error.message;
        }
        assert!(Instant::now() < deadline, "ssh said nothing");
        thread::sleep(POLL);
    }
}

#[test]
fn a_socket_on_the_ssh_host_is_forwarded_and_shared() {
    let mut fixture = Fixture::new("tunnel-socket");
    let remote = fixture.sshd.dir.path().join("server.sock");
    socket_greeter(&remote);
    let socket = fixture.open_route(1, socket_route(&remote));
    fixture.until("open sent", |f| f.sent.len() == 1);
    assert_eq!(greeting(&socket), b"hello");
    let same = fixture.open_route(2, socket_route(&remote));
    assert_eq!(same, socket);
    assert_eq!(fixture.sent.len(), 2, "the forward stands already");
    assert_eq!(greeting(&socket), b"hello");
}

#[test]
fn a_missing_socket_on_the_ssh_host_fails_the_open_with_ssh_s_reason() {
    let mut fixture = Fixture::new("tunnel-no-socket");
    let remote = fixture.sshd.dir.path().join("missing.sock");
    let socket = fixture.open_route(1, socket_route(&remote));
    fixture.until("open sent", |f| f.sent.len() == 1);
    assert_eq!(greeting(&socket), b"");
    let message = failure_said(&fixture);
    assert!(
        message.starts_with(&format!(
            "cannot connect to {} through t: ",
            remote.display()
        )),
        "{message}"
    );
    let server = FromHelper::Failed {
        of: Of::Session(SessionId(1)),
        error: Error {
            code: Some("28P01".to_owned()),
            ..Error::new("password authentication failed")
        },
    };
    assert_eq!(fixture.tunnels.seen(server.clone()), server);
}

#[test]
fn a_host_that_forbids_socket_forwarding_says_so() {
    let sshd = Sshd::start_with("tunnel-socket-forbidden", "AllowStreamLocalForwarding no\n");
    let mut fixture = Fixture::of(sshd, Duration::from_millis(300));
    let remote = fixture.sshd.dir.path().join("server.sock");
    socket_greeter(&remote);
    let socket = fixture.open_route(1, socket_route(&remote));
    fixture.until("open sent", |f| f.sent.len() == 1);
    assert_eq!(greeting(&socket), b"");
    let message = failure_said(&fixture);
    assert!(
        message.ends_with("or t does not allow socket forwarding"),
        "{message}"
    );
}
