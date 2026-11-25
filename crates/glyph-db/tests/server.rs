//! A PostgreSQL server of a test's own, on a socket in its own directory
//! and a port of 127.0.0.1, copied from a cluster made once per run:
//! nextest runs each test in a process of its own.

use std::fmt::Write as _;
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use glyph_db_protocol::Server;

pub(crate) const SUPERUSER: &str = "postgres";
/// Where Debian installs each major version.
const VERSIONS: &str = "/usr/lib/postgresql";
/// Raised when the template is made differently.
const TEMPLATE: &str = "glyph-db-postgres-template-1";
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
    let building = unique("glyph-db-postgres-building");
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
        let root = unique("glyph-db-postgres");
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
        "/CN=glyph test CA",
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
