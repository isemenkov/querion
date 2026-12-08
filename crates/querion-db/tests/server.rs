//! A PostgreSQL server of a test's own, on a socket in its own directory
//! and a port of 127.0.0.1, copied from a cluster made once per run:
//! nextest runs each test in a process of its own.

use std::fmt::Write as _;
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use querion_db_protocol::Server;

pub(crate) const SUPERUSER: &str = "postgres";
/// Where Debian installs each major version.
const VERSIONS: &str = "/usr/lib/postgresql";
/// Raised when the template is made differently.
const TEMPLATE: &str = "querion-db-postgres-template-1";
const TRUST: &str = "local all all trust\nhost all all 127.0.0.1/32 scram-sha-256\n";

fn bin_dir() -> PathBuf {
    let entries = fs::read_dir(VERSIONS)
        .unwrap_or_else(|err| panic!("PostgreSQL is not installed in {VERSIONS}: {err}"));
    let mut found: Vec<(u32, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let version = entry.file_name().to_str()?.parse().ok()?;
            let bin = entry.path().join("bin");
            bin.join("postgres").exists().then_some((version, bin))
        })
        .collect();
    found.sort();
    found
        .pop()
        .map_or_else(|| panic!("no PostgreSQL in {VERSIONS}"), |(_, bin)| bin)
}

fn checked(command: &mut Command) -> Output {
    let output = command
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|err| panic!("{command:?}: {err}"));
    assert!(
        output.status.success(),
        "{command:?}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn unique(prefix: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ))
}

/// The cluster each server is copied from. Processes that find none make
/// one each; the first renamed into place is kept.
fn template(bin: &Path) -> PathBuf {
    let dir = std::env::temp_dir().join(TEMPLATE);
    if dir.exists() {
        return dir;
    }
    let building = unique("querion-db-postgres-building");
    checked(
        Command::new(bin.join("initdb"))
            .arg("-D")
            .arg(&building)
            .args(["-U", SUPERUSER, "--auth=trust", "--no-locale", "-E", "UTF8"])
            .args(["--no-sync", "--no-instructions"]),
    );
    if fs::rename(&building, &dir).is_err() {
        fs::remove_dir_all(&building).ok();
    }
    dir
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map_or_else(|err| panic!("{err}"), |address| address.port())
}

/// What a server is started with besides the defaults.
#[derive(Debug, Clone)]
pub(crate) struct Setup {
    pub(crate) hba: String,
    /// The server's certificate, its key and the CA it checks clients'
    /// certificates by.
    pub(crate) tls: Option<(PathBuf, PathBuf, PathBuf)>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            hba: TRUST.to_owned(),
            tls: None,
        }
    }
}

pub(crate) struct Postgres {
    bin: PathBuf,
    root: PathBuf,
    data: PathBuf,
    pub(crate) port: u16,
}

impl Postgres {
    pub(crate) fn start() -> Self {
        Self::with(&Setup::default())
    }

    pub(crate) fn with(setup: &Setup) -> Self {
        let bin = bin_dir();
        let template = template(&bin);
        let root = unique("querion-db-postgres");
        let data = root.join("data");
        fs::create_dir_all(&root).unwrap_or_else(|err| panic!("{err}"));
        checked(Command::new("cp").arg("-a").arg(&template).arg(&data));
        fs::write(data.join("pg_hba.conf"), &setup.hba).unwrap_or_else(|err| panic!("{err}"));
        let mut conf = format!(
            "\nunix_socket_directories = '{}'\nlisten_addresses = '127.0.0.1'\n\
             fsync = off\nsynchronous_commit = off\nfull_page_writes = off\n\
             max_connections = 20\nshared_buffers = 16MB\n",
            root.display()
        );
        if let Some((cert, key, ca)) = &setup.tls {
            writeln!(
                conf,
                "ssl = on\nssl_cert_file = '{}'\nssl_key_file = '{}'\nssl_ca_file = '{}'",
                cert.display(),
                key.display(),
                ca.display()
            )
            .ok();
        }
        let path = data.join("postgresql.conf");
        let mut text = fs::read_to_string(&path).unwrap_or_else(|err| panic!("{err}"));
        text.push_str(&conf);
        let mut last = String::new();
        for _ in 0..3 {
            let port = free_port();
            fs::write(&path, format!("{text}port = {port}\n"))
                .unwrap_or_else(|err| panic!("{err}"));
            let started = Command::new(bin.join("pg_ctl"))
                .arg("-D")
                .arg(&data)
                .arg("-l")
                .arg(root.join("log"))
                .args(["-w", "-t", "30", "start"])
                .stdin(Stdio::null())
                .output()
                .unwrap_or_else(|err| panic!("{err}"));
            if started.status.success() {
                return Self {
                    bin,
                    root,
                    data,
                    port,
                };
            }
            last = fs::read_to_string(root.join("log")).unwrap_or_default();
        }
        panic!("PostgreSQL did not start: {last}");
    }

    /// What the server logged.
    pub(crate) fn log(&self) -> String {
        fs::read_to_string(self.root.join("log")).unwrap_or_default()
    }

    /// The directory of its socket.
    pub(crate) fn socket(&self) -> String {
        self.root.display().to_string()
    }

    /// `sql` run by psql as the superuser: its rows, each a line with
    /// fields apart by `\x1f`, null as `NULL`.
    pub(crate) fn psql(&self, sql: &str) -> String {
        let output = checked(
            Command::new(self.bin.join("psql"))
                .args(["-X", "-q", "-A", "-t", "-v", "ON_ERROR_STOP=1"])
                .args(["-F", "\u{1f}", "-P", "null=NULL"])
                .arg("-h")
                .arg(&self.root)
                .args([
                    "-p",
                    &self.port.to_string(),
                    "-U",
                    SUPERUSER,
                    "-d",
                    "postgres",
                ])
                .args(["-c", sql]),
        );
        String::from_utf8(output.stdout).unwrap_or_else(|err| panic!("{err}"))
    }

    /// How the helper connects as `user` on the socket.
    pub(crate) fn server(&self, user: &str) -> Server {
        Server {
            name: "pg".to_owned(),
            host: self.socket(),
            port: self.port,
            user: user.to_owned(),
            database: Some("postgres".to_owned()),
            tls: None,
            ca: None,
            client: None,
            keyring: false,
            tunnel: None,
            docker: None,
        }
    }

    /// How the helper connects as `user` over TCP to `host`.
    pub(crate) fn tcp(&self, host: &str, user: &str) -> Server {
        Server {
            host: host.to_owned(),
            ..self.server(user)
        }
    }
}

impl Drop for Postgres {
    fn drop(&mut self) {
        Command::new(self.bin.join("pg_ctl"))
            .arg("-D")
            .arg(&self.data)
            .args(["-m", "immediate", "-w", "stop"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok();
        fs::remove_dir_all(&self.root).ok();
    }
}

/// A CA, a server certificate for `localhost` signed by it and a client
/// certificate for `user`, made in `dir`: `(ca, server cert, server key,
/// client cert, client key)`.
pub(crate) fn certificates(dir: &Path, user: &str) -> [PathBuf; 5] {
    let at = |name: &str| dir.join(name);
    let openssl = |args: &[&str]| {
        checked(Command::new("openssl").current_dir(dir).args(args));
    };
    openssl(&[
        "req",
        "-x509",
        "-newkey",
        "ec",
        "-pkeyopt",
        "ec_paramgen_curve:prime256v1",
        "-nodes",
        "-keyout",
        "ca.key",
        "-out",
        "ca.pem",
        "-days",
        "2",
        "-subj",
        "/CN=querion test CA",
    ]);
    for (name, subject, extension) in [
        ("server", "/CN=localhost", "subjectAltName=DNS:localhost"),
        (
            "client",
            &*format!("/CN={user}"),
            "extendedKeyUsage=clientAuth",
        ),
    ] {
        let key = format!("{name}.key");
        let csr = format!("{name}.csr");
        let pem = format!("{name}.pem");
        let extensions = format!("{name}.ext");
        fs::write(at(&extensions), format!("{extension}\n")).unwrap_or_else(|err| panic!("{err}"));
        openssl(&[
            "req",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-nodes",
            "-keyout",
            &key,
            "-out",
            &csr,
            "-subj",
            subject,
        ]);
        openssl(&[
            "x509",
            "-req",
            "-in",
            &csr,
            "-CA",
            "ca.pem",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-out",
            &pem,
            "-days",
            "2",
            "-extfile",
            &extensions,
        ]);
    }
    for key in ["server.key", "client.key"] {
        let mut permissions = fs::metadata(at(key))
            .unwrap_or_else(|err| panic!("{err}"))
            .permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o600);
        fs::set_permissions(at(key), permissions).unwrap_or_else(|err| panic!("{err}"));
    }
    [
        at("ca.pem"),
        at("server.pem"),
        at("server.key"),
        at("client.pem"),
        at("client.key"),
    ]
}

/// A MySQL user's or database's name of a test's own, as a server of
/// `make test-mysql` is shared.
fn own_name(prefix: &str) -> String {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    format!(
        "{prefix}_{}_{}",
        process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// Where Debian installs MariaDB's server.
const MARIADBD: &str = "/usr/sbin/mariadbd";
/// Raised when the template is made differently.
const MARIADB_TEMPLATE: &str = "querion-db-mariadb-template-1";
/// Small, and without Linux AIO, whose contexts many servers side by side
/// run out of.
const MARIADB_OPTIONS: [&str; 4] = [
    "--innodb-use-native-aio=0",
    "--innodb-buffer-pool-size=16M",
    "--innodb-log-file-size=8M",
    "--skip-log-bin",
];
/// What `make test-mysql` sets: the host and port of its MySQL, and the
/// password of its `root`.
const MYSQL_ADDRESS: &str = "QUERION_TEST_MYSQL";
const MYSQL_PASSWORD: &str = "QUERION_TEST_MYSQL_PASSWORD";

/// The data directory each MariaDB is copied from, made as `template`.
fn mariadb_template() -> PathBuf {
    let dir = std::env::temp_dir().join(MARIADB_TEMPLATE);
    if dir.exists() {
        return dir;
    }
    // Many made at once fail.
    let lock = fs::File::create(std::env::temp_dir().join(format!("{MARIADB_TEMPLATE}.lock")))
        .unwrap_or_else(|err| panic!("{err}"));
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive)
        .unwrap_or_else(|err| panic!("{err}"));
    if dir.exists() {
        return dir;
    }
    let building = unique("querion-db-mariadb-building");
    checked(
        Command::new("mariadb-install-db")
            .arg("--no-defaults")
            .arg(format!("--datadir={}", building.display()))
            .args(["--auth-root-authentication-method=normal", "--skip-test-db"])
            .args(MARIADB_OPTIONS),
    );
    if fs::rename(&building, &dir).is_err() {
        fs::remove_dir_all(&building).ok();
    }
    dir
}

/// What a MariaDB is started with besides the defaults.
#[derive(Debug, Clone, Default)]
pub(crate) struct MysqlSetup {
    /// The server's certificate, its key and the CA it checks clients'
    /// certificates by.
    pub(crate) tls: Option<(PathBuf, PathBuf, PathBuf)>,
}

/// A MySQL server: a MariaDB of a test's own on a socket in its own
/// directory and a port of 127.0.0.1, or the MySQL `make test-mysql`
/// starts, shared, in which the test has a database of its own.
pub(crate) struct Mysql {
    child: Option<process::Child>,
    root: Option<PathBuf>,
    /// The socket, of a MariaDB.
    socket: Option<String>,
    /// The host of TCP connections.
    pub(crate) host: String,
    pub(crate) port: u16,
    password: Option<String>,
    pub(crate) database: String,
    users: std::sync::Mutex<Vec<String>>,
}

impl Mysql {
    pub(crate) fn start() -> Self {
        Self::with(&MysqlSetup::default())
    }

    pub(crate) fn with(setup: &MysqlSetup) -> Self {
        let template = mariadb_template();
        let root = unique("querion-db-mariadb");
        let data = root.join("data");
        fs::create_dir_all(&root).unwrap_or_else(|err| panic!("{err}"));
        checked(Command::new("cp").arg("-a").arg(&template).arg(&data));
        let socket = root.join("sock").display().to_string();
        let mut last = String::new();
        for _ in 0..3 {
            let port = free_port();
            let mut command = Command::new(MARIADBD);
            command
                .arg("--no-defaults")
                .arg(format!("--datadir={}", data.display()))
                .arg(format!("--socket={socket}"))
                .arg(format!("--port={port}"))
                .arg(format!("--pid-file={}", root.join("pid").display()))
                .arg(format!("--log-error={}", root.join("log").display()))
                .args(MARIADB_OPTIONS)
                .args(["--bind-address=127.0.0.1", "--max-connections=40"]);
            match &setup.tls {
                Some((cert, key, ca)) => {
                    command
                        .arg(format!("--ssl-cert={}", cert.display()))
                        .arg(format!("--ssl-key={}", key.display()))
                        .arg(format!("--ssl-ca={}", ca.display()));
                }
                None => {
                    command.arg("--skip-ssl");
                }
            }
            let mut child = command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap_or_else(|err| panic!("{MARIADBD}: {err}"));
            let mut server = Self {
                child: None,
                root: Some(root.clone()),
                socket: Some(socket.clone()),
                host: "127.0.0.1".to_owned(),
                port,
                password: None,
                database: "querion".to_owned(),
                users: std::sync::Mutex::default(),
            };
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while std::time::Instant::now() < deadline {
                if let Ok(Some(_)) = child.try_wait() {
                    break;
                }
                if server
                    .try_admin("CREATE DATABASE IF NOT EXISTS querion")
                    .is_ok()
                {
                    server.child = Some(child);
                    server.admin("DELETE FROM mysql.global_priv WHERE User = ''");
                    server.admin("FLUSH PRIVILEGES");
                    server.admin("INSTALL SONAME 'auth_ed25519'");
                    return server;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            child.kill().ok();
            child.wait().ok();
            server.root = None;
            last = fs::read_to_string(root.join("log")).unwrap_or_default();
        }
        fs::remove_dir_all(&root).ok();
        panic!("MariaDB did not start: {last}");
    }

    /// The MySQL of `make test-mysql`.
    pub(crate) fn remote() -> Self {
        let address = std::env::var(MYSQL_ADDRESS)
            .unwrap_or_else(|_| panic!("{MYSQL_ADDRESS} is not set: run make test-mysql"));
        let (host, port) = address
            .rsplit_once(':')
            .unwrap_or_else(|| panic!("{MYSQL_ADDRESS}: not host:port"));
        let server = Self {
            child: None,
            root: None,
            socket: None,
            host: host.to_owned(),
            port: port.parse().unwrap_or_else(|err| panic!("{err}")),
            password: std::env::var(MYSQL_PASSWORD).ok(),
            database: own_name("querion"),
            users: std::sync::Mutex::default(),
        };
        server.admin(&format!("CREATE DATABASE {}", server.database));
        server
    }

    pub(crate) const fn is_mariadb(&self) -> bool {
        self.socket.is_some()
    }

    fn admin_opts(&self) -> mysql_async::Opts {
        let builder = mysql_async::OptsBuilder::default()
            .user(Some("root"))
            .pass(self.password.clone())
            .prefer_socket(false);
        let builder = match &self.socket {
            Some(socket) => builder.socket(Some(socket.as_str())),
            None => builder
                .ip_or_hostname(self.host.as_str())
                .tcp_port(self.port)
                .ssl_opts(Some(
                    mysql_async::SslOpts::default().with_danger_accept_invalid_certs(true),
                )),
        };
        builder.into()
    }

    fn try_admin(&self, sql: &str) -> Result<Vec<Vec<Option<String>>>, mysql_async::Error> {
        use mysql_async::prelude::Queryable;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap_or_else(|err| panic!("{err}"));
        runtime.block_on(async {
            let mut conn = mysql_async::Conn::new(self.admin_opts()).await?;
            let rows: Vec<mysql_async::Row> = conn.query(sql).await?;
            conn.disconnect().await.ok();
            Ok(rows
                .into_iter()
                .map(|row| {
                    (0..row.len())
                        .map(|n| match row.as_ref(n) {
                            None | Some(mysql_async::Value::NULL) => None,
                            Some(mysql_async::Value::Bytes(bytes)) => {
                                Some(String::from_utf8_lossy(bytes).into_owned())
                            }
                            Some(value) => Some(value.as_sql(false)),
                        })
                        .collect()
                })
                .collect())
        })
    }

    /// `sql` run as `root`: the rows of its last result.
    pub(crate) fn admin(&self, sql: &str) -> Vec<Vec<Option<String>>> {
        self.try_admin(sql)
            .unwrap_or_else(|err| panic!("{err}: {sql}"))
    }

    /// The one value `sql` gives.
    pub(crate) fn value(&self, sql: &str) -> Option<String> {
        let rows = self.admin(sql);
        assert_eq!(rows.len(), 1, "{sql}");
        rows[0][0].clone()
    }

    /// A user of the test's own with `password` and every privilege on
    /// its database; its name.
    pub(crate) fn user(&self, prefix: &str, password: &str, plugin: &str) -> String {
        let user = own_name(prefix);
        let identified = if plugin.is_empty() {
            format!("IDENTIFIED BY '{password}'")
        } else if self.is_mariadb() {
            format!("IDENTIFIED VIA {plugin} USING PASSWORD('{password}')")
        } else {
            format!("IDENTIFIED WITH {plugin} BY '{password}'")
        };
        self.admin(&format!("CREATE USER '{user}'@'%' {identified}"));
        self.admin(&format!("GRANT ALL ON {}.* TO '{user}'@'%'", self.database));
        self.users
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(user.clone());
        user
    }

    /// `sql` run by the `mariadb` client as `root`, its rows as it prints
    /// them: a line each, fields apart by tabs.
    pub(crate) fn client(&self, sql: &str) -> Vec<u8> {
        let socket = self
            .socket
            .as_deref()
            .unwrap_or_else(|| panic!("not MariaDB"));
        let output = checked(
            Command::new("mariadb")
                .args([
                    "--no-defaults",
                    "--skip-ssl",
                    "--batch",
                    "--raw",
                    "--skip-column-names",
                ])
                .args(["-S", socket, "-u", "root", &self.database, "-e", sql]),
        );
        output.stdout
    }

    /// How the helper connects as `user`: on the socket of a MariaDB,
    /// over TCP to MySQL.
    pub(crate) fn server(&self, user: &str) -> Server {
        Server {
            name: "my".to_owned(),
            host: self.socket.clone().unwrap_or_else(|| self.host.clone()),
            port: self.port,
            user: user.to_owned(),
            database: Some(self.database.clone()),
            tls: self
                .socket
                .is_none()
                .then_some(querion_db_protocol::TlsMode::Require),
            ca: None,
            client: None,
            keyring: false,
            tunnel: None,
            docker: None,
        }
    }

    /// How the helper connects as `user` over TCP to `host`.
    pub(crate) fn tcp(&self, host: &str, user: &str) -> Server {
        Server {
            host: host.to_owned(),
            tls: None,
            ..self.server(user)
        }
    }
}

impl Drop for Mysql {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            child.kill().ok();
            child.wait().ok();
        }
        if let Some(root) = self.root.take() {
            fs::remove_dir_all(root).ok();
        }
        if self.socket.is_none() {
            let users = std::mem::take(
                &mut *self
                    .users
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            for user in users {
                self.try_admin(&format!("DROP USER '{user}'@'%'")).ok();
            }
            self.try_admin(&format!("DROP DATABASE {}", self.database))
                .ok();
        }
    }
}
