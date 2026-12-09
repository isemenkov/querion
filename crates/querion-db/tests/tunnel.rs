//! Servers reached through an ssh forward from a Unix socket, as Querion
//! opens one: a private `sshd` that lets this user in with a key.

use std::fs;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use querion_db_protocol::{
    Answer, FilePath, FromHelper, Of, Server, Target, TlsMode, ToHelper, Tunnel,
};

use crate::common::{Helper, SESSION, TestDir, text};
use crate::server::{Mysql, MysqlSetup, Postgres, SUPERUSER, Setup, certificates};

const SSHD: &str = "/usr/sbin/sshd";
const LIMIT: Duration = Duration::from_secs(20);
const PASSWORD: &str = "s3cret";
const HBA: &str = "local all all trust\nhost all all 127.0.0.1/32 trust\n";

fn ok<T, E: std::fmt::Display>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|err| panic!("{err}"))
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

/// An `sshd` and an `ssh -N -L` through it to a port of 127.0.0.1 or a
/// socket.
struct Forward {
    _dir: TestDir,
    sshd: Child,
    ssh: Option<Child>,
    socket: PathBuf,
}

impl Forward {
    fn to(port: u16) -> Self {
        Self::with_remote(&format!("127.0.0.1:{port}"))
    }

    /// A forward to the socket `path` of the ssh host.
    fn to_socket(path: &str) -> Self {
        Self::with_remote(path)
    }

    fn with_remote(remote: &str) -> Self {
        assert!(
            Path::new(SSHD).exists(),
            "{SSHD} is not installed; rebuild the dev image"
        );
        let dir = TestDir::new();
        let root = dir.path().to_path_buf();
        ok(fs::set_permissions(
            &root,
            fs::Permissions::from_mode(0o700),
        ));
        keygen(&root.join("host"));
        keygen(&root.join("user"));
        ok(fs::copy(root.join("user.pub"), root.join("authorized")));
        let ssh_port = free_port();
        let host_key = ok(fs::read_to_string(root.join("host.pub")));
        ok(fs::write(
            root.join("known"),
            format!("[127.0.0.1]:{ssh_port} {host_key}"),
        ));
        ok(fs::write(
            root.join("sshd_config"),
            format!(
                "Port {ssh_port}\nListenAddress 127.0.0.1\nHostKey {r}/host\n\
                 AuthorizedKeysFile {r}/authorized\nPidFile {r}/sshd.pid\nStrictModes no\n\
                 UsePAM no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n\
                 AllowTcpForwarding yes\n",
                r = root.display()
            ),
        ));
        let sshd = ok(Command::new(SSHD)
            .args(["-D", "-e", "-f"])
            .arg(root.join("sshd_config"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn());
        let deadline = Instant::now() + LIMIT;
        while TcpStream::connect((Ipv4Addr::LOCALHOST, ssh_port)).is_err() {
            assert!(Instant::now() < deadline, "sshd did not start");
            thread::sleep(Duration::from_millis(50));
        }
        let socket = root.join("db.sock");
        let ssh = ok(Command::new("ssh")
            .args([
                "-F",
                "none",
                "-N",
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "IdentitiesOnly=yes",
            ])
            .args([
                "-o",
                "ExitOnForwardFailure=yes",
                "-o",
                "StreamLocalBindMask=0177",
            ])
            .arg("-o")
            .arg(format!(
                "UserKnownHostsFile={}",
                root.join("known").display()
            ))
            .arg("-i")
            .arg(root.join("user"))
            .args(["-p", &ssh_port.to_string()])
            .arg("-L")
            .arg(format!("{}:{remote}", socket.display()))
            .arg("127.0.0.1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn());
        while !socket.exists() {
            assert!(Instant::now() < deadline, "the forward did not open");
            thread::sleep(Duration::from_millis(50));
        }
        Self {
            _dir: dir,
            sshd,
            ssh: Some(ssh),
            socket,
        }
    }

    fn tunnel(&self) -> Tunnel {
        Tunnel {
            ssh: "bastion".to_owned(),
            socket: self.socket.clone(),
        }
    }

    /// Ends the ssh, which closes the connections through it.
    fn cut(&mut self) {
        if let Some(mut ssh) = self.ssh.take() {
            ssh.kill().ok();
            ssh.wait().ok();
        }
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.cut();
        self.sshd.kill().ok();
        self.sshd.wait().ok();
    }
}

fn helper_in(home: &Path) -> Helper {
    Helper::with(|command| {
        command.env("HOME", home).env_remove("PGPASSFILE");
    })
}

/// The greeting of the session `server` opened, the password answered
/// when asked; the failure else.
fn open(helper: &mut Helper, target: Target) -> Result<String, String> {
    helper.open_target(SESSION, target);
    loop {
        match helper.next() {
            FromHelper::Opened { server, .. } => return Ok(server),
            FromHelper::Failed { error, .. } => return Err(error.message),
            FromHelper::Secret { ask, .. } => helper.send(&ToHelper::Answer {
                ask,
                answer: Some(Answer::new(zeroize::Zeroizing::new(
                    PASSWORD.as_bytes().to_vec(),
                ))),
            }),
            FromHelper::Notice { .. } | FromHelper::Keep { .. } => {}
            other => panic!("{other:?}"),
        }
    }
}

fn postgres_tls() -> (TestDir, Postgres) {
    let files = TestDir::new();
    let made = certificates(files.path(), "cert");
    let postgres = Postgres::with(&Setup {
        hba: HBA.to_owned(),
        tls: Some((made[1].clone(), made[2].clone(), made[0].clone())),
    });
    (files, postgres)
}

#[test]
fn postgres_through_ssh_checks_its_certificate_against_host() {
    let (files, postgres) = postgres_tls();
    let forward = Forward::to(postgres.port);
    let home = TestDir::new();
    let ca = Some(FilePath(files.path().join("ca.pem")));
    let server = |host: &str| Server {
        host: host.to_owned(),
        tls: Some(TlsMode::Verify),
        ca: ca.clone(),
        tunnel: Some(forward.tunnel()),
        docker: None,
        ..postgres.tcp("127.0.0.1", SUPERUSER)
    };
    let mut helper = helper_in(home.path());
    let greeting = ok(open(&mut helper, Target::Postgres(server("localhost"))));
    assert!(
        greeting.starts_with("PostgreSQL 1") && greeting.ends_with(", TLS"),
        "{greeting}"
    );
    let (_, rows) = helper.select("SELECT 2");
    assert_eq!(rows, [[text("2")]]);
    let mut helper = helper_in(home.path());
    let refused = open(&mut helper, Target::Postgres(server("db.example")))
        .err()
        .unwrap_or_default();
    assert!(refused.contains("certificate"), "{refused}");
}

#[test]
fn a_port_closed_behind_the_tunnel_names_host_port_and_ssh() {
    let mut forward = Forward::to(free_port());
    let home = TestDir::new();
    let postgres = Postgres::start();
    let mut helper = helper_in(home.path());
    let server = Server {
        tunnel: Some(forward.tunnel()),
        docker: None,
        ..postgres.tcp("127.0.0.1", SUPERUSER)
    };
    let error = open(&mut helper, Target::Postgres(server.clone()))
        .err()
        .unwrap_or_default();
    let port = server.port;
    assert!(
        error.starts_with(&format!(
            "cannot connect to 127.0.0.1, port {port} through bastion: "
        )),
        "{error}"
    );
    forward.cut();
    let mut helper = helper_in(home.path());
    let error = open(&mut helper, Target::Postgres(server))
        .err()
        .unwrap_or_default();
    assert!(error.contains("through bastion"), "{error}");
}

#[test]
fn a_session_lost_with_its_tunnel_connects_on_its_next_statement() {
    let postgres = Postgres::with(&Setup {
        hba: HBA.to_owned(),
        tls: None,
    });
    let forward = Forward::to(postgres.port);
    let home = TestDir::new();
    let mut helper = helper_in(home.path());
    let server = Server {
        tunnel: Some(forward.tunnel()),
        docker: None,
        ..postgres.tcp("127.0.0.1", SUPERUSER)
    };
    let greeting = ok(open(&mut helper, Target::Postgres(server)));
    assert!(!greeting.ends_with("TLS"), "{greeting}");
    let reason = "the ssh connection to bastion ended".to_owned();
    helper.send(&ToHelper::Lose {
        session: SESSION,
        reason: reason.clone(),
    });
    assert_eq!(
        helper.next(),
        FromHelper::Lost {
            session: SESSION,
            reason
        }
    );
    let run = helper.execute("SELECT 5");
    assert_eq!(helper.next(), FromHelper::Connecting { session: SESSION });
    assert!(matches!(helper.next(), FromHelper::Opened { .. }));
    let _ = helper.columns(run);
    assert_eq!(helper.rows(run).0, [[text("5")]]);
}

#[test]
fn a_statement_running_when_ssh_ends_loses_the_session() {
    let postgres = Postgres::with(&Setup {
        hba: HBA.to_owned(),
        tls: None,
    });
    let mut forward = Forward::to(postgres.port);
    let home = TestDir::new();
    let mut helper = helper_in(home.path());
    let server = Server {
        tunnel: Some(forward.tunnel()),
        docker: None,
        ..postgres.tcp("127.0.0.1", SUPERUSER)
    };
    ok(open(&mut helper, Target::Postgres(server)));
    let run = helper.execute("SELECT pg_sleep(30)");
    thread::sleep(Duration::from_millis(300));
    let started = Instant::now();
    forward.cut();
    let mut ended = false;
    while !ended {
        match helper.next() {
            FromHelper::Failed { of, .. } => assert_eq!(of, Of::Run(run)),
            FromHelper::Lost { session, .. } => {
                assert_eq!(session, SESSION);
                ended = true;
            }
            FromHelper::Columns { .. } | FromHelper::State { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn mariadb_through_ssh_has_tls_named_for_host_and_stops_statements() {
    let files = TestDir::new();
    let made = certificates(files.path(), "cert");
    let my = Mysql::with(&MysqlSetup {
        tls: Some((made[1].clone(), made[2].clone(), made[0].clone())),
    });
    let user = my.user("tunnel", PASSWORD, "");
    let forward = Forward::to(my.port);
    let home = TestDir::new();
    let server = |host: &str, tls| Server {
        host: host.to_owned(),
        tls,
        ca: (tls == Some(TlsMode::Verify)).then(|| FilePath(made[0].clone())),
        tunnel: Some(forward.tunnel()),
        docker: None,
        ..my.tcp("127.0.0.1", &user)
    };
    let mut helper = helper_in(home.path());
    let greeting = ok(open(
        &mut helper,
        Target::Mysql(server("localhost", Some(TlsMode::Verify))),
    ));
    assert!(greeting.ends_with(", TLS"), "{greeting}");
    let (_, rows) = helper.select("SHOW SESSION STATUS LIKE 'Ssl_version'");
    assert!(
        matches!(&rows[0][1], querion_db_protocol::Cell::Text { text, .. } if text.starts_with("TLS"))
    );
    let run = helper.execute("SELECT SLEEP(60)");
    thread::sleep(Duration::from_millis(300));
    helper.send(&ToHelper::Cancel { run });
    let started = Instant::now();
    loop {
        match helper.next() {
            FromHelper::Cancelled { run: of } => {
                assert_eq!(of, run);
                break;
            }
            FromHelper::Columns { .. } | FromHelper::State { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    assert!(started.elapsed() < Duration::from_secs(20));
    let (_, rows) = helper.select("SELECT 3");
    assert_eq!(rows, [[text("3")]]);
    let mut helper = helper_in(home.path());
    let refused = open(
        &mut helper,
        Target::Mysql(server("db.example", Some(TlsMode::Verify))),
    )
    .err()
    .unwrap_or_default();
    assert!(refused.to_lowercase().contains("certificate"), "{refused}");
    let mut helper = helper_in(home.path());
    let plain = ok(open(
        &mut helper,
        Target::Mysql(server("127.0.0.1", Some(TlsMode::Off))),
    ));
    assert!(!plain.ends_with("TLS"), "{plain}");
}

#[test]
fn postgres_through_ssh_reaches_its_socket_directory_without_tls() {
    let postgres = Postgres::with(&Setup {
        hba: HBA.to_owned(),
        tls: None,
    });
    let forward = Forward::to_socket(&format!("{}/.s.PGSQL.{}", postgres.socket(), postgres.port));
    let home = TestDir::new();
    let server = Server {
        tunnel: Some(forward.tunnel()),
        ..postgres.server(SUPERUSER)
    };
    let mut helper = helper_in(home.path());
    let greeting = ok(open(&mut helper, Target::Postgres(server)));
    assert!(
        greeting.starts_with("PostgreSQL 1") && !greeting.ends_with("TLS"),
        "{greeting}"
    );
    let (_, rows) = helper.select("SELECT 7");
    assert_eq!(rows, [[text("7")]]);
}

#[test]
fn mariadb_through_ssh_reaches_its_socket_file() {
    let my = Mysql::start();
    if !my.is_mariadb() {
        return;
    }
    let path = my.server("root").host;
    let user = my.user("tunnel", PASSWORD, "");
    let forward = Forward::to_socket(&path);
    let home = TestDir::new();
    let server = Server {
        tunnel: Some(forward.tunnel()),
        ..my.server(&user)
    };
    let mut helper = helper_in(home.path());
    let greeting = ok(open(&mut helper, Target::Mysql(server)));
    assert!(
        greeting.starts_with("MariaDB") && !greeting.ends_with("TLS"),
        "{greeting}"
    );
    let (_, rows) = helper.select("SELECT 8");
    assert_eq!(rows, [[text("8")]]);
}

#[test]
fn a_missing_socket_behind_the_tunnel_names_it_and_ssh() {
    let dir = TestDir::new();
    let path = dir.path().join("mysqld.sock").display().to_string();
    let forward = Forward::to_socket(&path);
    let home = TestDir::new();
    let server = Server {
        name: "my".to_owned(),
        host: path.clone(),
        port: 3306,
        user: "me".to_owned(),
        database: None,
        tls: None,
        ca: None,
        client: None,
        keyring: false,
        tunnel: Some(forward.tunnel()),
        docker: None,
    };
    let mut helper = helper_in(home.path());
    let error = open(&mut helper, Target::Mysql(server))
        .err()
        .unwrap_or_default();
    assert!(
        error.starts_with(&format!("cannot connect to {path} through bastion: ")),
        "{error}"
    );
}
