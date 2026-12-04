mod bind;
mod dotenv;
mod edit;
mod url;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use toml::Spanned;
use toml::de::DeTable;

use crate::config::parse_toml;
use crate::docker::{self, Container, Docker};
use crate::error::{ConfigError, Location, line_of};

pub use bind::{Belongs, EntryPlace, Here, PROJECTS_MAX, ProjectEntry};
pub use dotenv::parse_env;
pub use edit::{DatabaseEdit, EditError};
pub use url::{Fill, FillEngine, parse_url};

/// Characters a connection's name has at most.
const NAME_MAX: usize = 64;
const POSTGRES_PORT: u16 = 5432;
const MYSQL_PORT: u16 = 3306;
const NO_TLS: &str = "a socket has no TLS";
/// Where `host` is on the ssh host when not given.
pub const SSH_HOST: &str = "127.0.0.1";

/// A `[connections.<name>]` of `databases.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub name: String,
    pub place: Place,
    pub read_only: bool,
    /// How the transactions of its sessions end at first.
    pub commit: CommitMode,
    /// The projects it belongs to; `None` for every project.
    pub projects: Option<Vec<ProjectEntry>>,
}

impl Connection {
    /// How it stands to the project `here`, `None` without a project.
    #[must_use]
    pub fn belongs(&self, here: Option<&Here<'_>>) -> Belongs {
        bind::belongs(self.projects.as_deref(), here)
    }
}

/// When a connection's transactions are committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommitMode {
    /// On `database_commit` only.
    #[default]
    Manual,
    /// Each statement by itself.
    Auto,
}

/// Where a connection's database is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Sqlite {
        /// Absolute, or under the home as `~/…`.
        path: String,
    },
    Server(Server),
}

impl Place {
    /// The engine as `engine` names it.
    #[must_use]
    pub const fn engine(&self) -> &'static str {
        match self {
            Self::Sqlite { .. } => "sqlite",
            Self::Server(server) => server.engine.name(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub engine: Engine,
    /// A name, an address or a socket: PostgreSQL's directory, MySQL's
    /// file.
    pub host: String,
    pub port: u16,
    pub user: String,
    /// `None` for the server's default, the user's name.
    pub database: Option<String>,
    /// `None` for the default of its host.
    pub tls: Option<TlsMode>,
    /// Paths, each absolute or under the home as `~/…`.
    pub ca: Option<String>,
    pub client: Option<ClientCertificate>,
    /// Whether passwords are looked for in the keyring and offered to it.
    pub keyring: bool,
    /// The ssh host `host` and `port` are seen from, as written: `host`,
    /// `user@host` or `ssh://[user@]host[:port]`.
    pub ssh: Option<String>,
    /// The container the server runs in; `host` is its service's or its
    /// own name then, and `port` the container's.
    pub docker: Option<Box<Docker>>,
}

impl Server {
    /// The ssh target the server is reached through.
    #[must_use]
    pub fn ssh_target(&self) -> Option<querion_remote::Target> {
        self.ssh.as_deref().and_then(|text| ssh_target(text).ok())
    }
}

/// The target of an `ssh` value: `host`, `user@host` or
/// `ssh://[user@]host[:port]`, without a path.
///
/// # Errors
///
/// Why it is not one.
pub fn ssh_target(text: &str) -> Result<querion_remote::Target, String> {
    const SCHEME: &str = "ssh://";
    let full = if text.starts_with(SCHEME) {
        text.to_owned()
    } else {
        format!("{SCHEME}{text}")
    };
    if full[SCHEME.len()..].contains('/') {
        return Err(format!(
            "{text:?} has a path; use host, user@host or ssh://[user@]host[:port]"
        ));
    }
    querion_remote::Target::parse(full.as_bytes()).map_err(|err| format!("{text:?}: {err}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientCertificate {
    pub cert: String,
    pub key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Postgres,
    /// MySQL or MariaDB.
    Mysql,
}

impl Engine {
    /// As `engine` names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::Mysql => "mysql",
        }
    }

    /// The port without a `port` key.
    #[must_use]
    pub const fn default_port(self) -> u16 {
        match self {
            Self::Postgres => POSTGRES_PORT,
            Self::Mysql => MYSQL_PORT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsMode {
    Off,
    /// Encrypted when the server can, unchecked.
    Prefer,
    /// Encrypted, unchecked.
    Require,
    /// Encrypted, the server's certificate and name checked.
    Verify,
}

impl TlsMode {
    /// As `tls` names it.
    #[must_use]
    pub fn name(self) -> &'static str {
        TLS_MODES
            .iter()
            .find(|(_, mode)| *mode == self)
            .map_or("off", |(name, _)| name)
    }
}

const TLS_MODES: [(&str, TlsMode); 4] = [
    ("off", TlsMode::Off),
    ("prefer", TlsMode::Prefer),
    ("require", TlsMode::Require),
    ("verify", TlsMode::Verify),
];

/// The connections of `databases.toml`, in file order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Databases {
    connections: Vec<Connection>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    connections: BTreeMap<Spanned<String>, Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Entry {
    engine: Spanned<String>,
    path: Option<Spanned<String>>,
    host: Option<Spanned<String>>,
    socket: Option<Spanned<String>>,
    port: Option<Spanned<i64>>,
    user: Option<Spanned<String>>,
    database: Option<Spanned<String>>,
    tls: Option<Spanned<String>>,
    ca: Option<Spanned<String>>,
    client_cert: Option<Spanned<String>>,
    client_key: Option<Spanned<String>>,
    keyring: Option<Spanned<bool>>,
    ssh: Option<Spanned<String>>,
    docker: Option<Spanned<String>>,
    compose: Option<Spanned<String>>,
    docker_context: Option<Spanned<String>>,
    docker_password: Option<Spanned<bool>>,
    #[serde(default)]
    read_only: bool,
    commit: Option<Spanned<String>>,
    projects: Option<Spanned<Vec<Spanned<String>>>>,
}

/// The entry of one connection being checked.
struct Check {
    /// Where the connection's name is.
    at: usize,
    /// Where its `ssh` is.
    ssh_at: Option<usize>,
    problems: Vec<Problem>,
}

/// A bad key of one connection, at `at` in its source.
struct Problem {
    at: usize,
    key: &'static str,
    /// The key is missing; `text` is empty then.
    missing: bool,
    text: String,
}

impl Problem {
    /// The message of `databases.toml` for connection `name`.
    fn message(&self, name: &str) -> String {
        if self.missing {
            format!("connections.{name}: {} is missing", self.key)
        } else {
            format!("connections.{name}.{}: {}", self.key, self.text)
        }
    }
}

/// What is wrong with one key of a connection checked alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyProblem {
    /// `name` for the connection's name.
    pub key: &'static str,
    pub text: String,
}

/// A value of a connection's key, checked alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyValue {
    Text(String),
    Number(i64),
    Flag(bool),
    List(Vec<String>),
}

impl Check {
    /// Connection `name` of `entry`, whose name is at `at`; else its
    /// name and problems.
    fn connection(
        name: String,
        mut entry: Entry,
        at: usize,
    ) -> Result<Connection, (String, Vec<Problem>)> {
        let mut check = Self {
            at,
            ssh_at: None,
            problems: Vec::new(),
        };
        let read_only = entry.read_only;
        let commit = check.commit(entry.commit.take());
        let projects = check.projects(entry.projects.take());
        let place = check.place(entry);
        match place {
            Some(place) if check.problems.is_empty() => Ok(Connection {
                name,
                place,
                read_only,
                commit,
                projects,
            }),
            _ => Err((name, check.problems)),
        }
    }

    fn key_error(&mut self, key: &'static str, offset: usize, message: &str) {
        self.problems.push(Problem {
            at: offset,
            key,
            missing: false,
            text: message.to_owned(),
        });
    }

    fn not_for<T>(&mut self, key: &'static str, value: Option<&Spanned<T>>, engine: &str) {
        if let Some(value) = value {
            self.key_error(
                key,
                value.span().start,
                &format!("not for engine {engine:?}"),
            );
        }
    }

    /// Whether a key that has to be there is.
    fn needs(&mut self, key: &'static str, value: Option<&Spanned<String>>) {
        if value.is_none() {
            self.problems.push(Problem {
                at: self.at,
                key,
                missing: true,
                text: String::new(),
            });
        }
    }

    fn text(&mut self, key: &'static str, value: Option<Spanned<String>>) -> Option<String> {
        let value = value?;
        let at = value.span().start;
        let value = value.into_inner();
        if value.is_empty() {
            self.key_error(key, at, "empty");
            None
        } else if value.chars().any(char::is_control) {
            self.key_error(key, at, "has a control character");
            None
        } else {
            Some(value)
        }
    }

    fn file(&mut self, key: &'static str, value: Option<Spanned<String>>) -> Option<String> {
        let at = value.as_ref()?.span().start;
        let value = self.text(key, value)?;
        if value.starts_with('/') || value.starts_with("~/") {
            return Some(value);
        }
        self.key_error(key, at, "not a path from / or ~/");
        None
    }

    fn commit(&mut self, value: Option<Spanned<String>>) -> CommitMode {
        let Some(value) = value else {
            return CommitMode::default();
        };
        match value.get_ref().as_str() {
            "manual" => CommitMode::Manual,
            "auto" => CommitMode::Auto,
            other => {
                let message = format!("{other:?} is not a mode, use manual or auto");
                self.key_error("commit", value.span().start, &message);
                CommitMode::default()
            }
        }
    }

    fn projects(
        &mut self,
        value: Option<Spanned<Vec<Spanned<String>>>>,
    ) -> Option<Vec<ProjectEntry>> {
        let value = value?;
        let at = value.span().start;
        let written = value.into_inner();
        if written.len() > PROJECTS_MAX {
            let message = format!("more than {PROJECTS_MAX} projects");
            self.key_error("projects", at, &message);
            return Some(Vec::new());
        }
        let mut entries = Vec::with_capacity(written.len());
        for one in written {
            let at = one.span().start;
            match ProjectEntry::parse(one.get_ref()) {
                Ok(entry) => entries.push(entry),
                Err(why) => self.key_error("projects", at, &format!("{:?} {why}", one.get_ref())),
            }
        }
        Some(entries)
    }

    fn place(&mut self, entry: Entry) -> Option<Place> {
        let engine_at = entry.engine.span().start;
        match entry.engine.get_ref().as_str() {
            "sqlite" => Some(self.sqlite(entry)),
            "postgres" => {
                self.not_for("socket", entry.socket.as_ref(), "postgres");
                Some(Place::Server(self.server(
                    entry,
                    Engine::Postgres,
                    POSTGRES_PORT,
                )))
            }
            "mysql" => Some(Place::Server(self.mysql(entry))),
            other => {
                let message = format!("{other:?} is not an engine, use mysql, postgres or sqlite");
                self.key_error("engine", engine_at, &message);
                None
            }
        }
    }

    fn sqlite(&mut self, entry: Entry) -> Place {
        const ENGINE: &str = "sqlite";
        for (key, value) in [
            ("host", &entry.host),
            ("socket", &entry.socket),
            ("user", &entry.user),
            ("database", &entry.database),
            ("tls", &entry.tls),
            ("ca", &entry.ca),
            ("client-cert", &entry.client_cert),
            ("client-key", &entry.client_key),
        ] {
            self.not_for(key, value.as_ref(), ENGINE);
        }
        self.not_for("port", entry.port.as_ref(), ENGINE);
        self.not_for("keyring", entry.keyring.as_ref(), ENGINE);
        self.not_for("ssh", entry.ssh.as_ref(), ENGINE);
        self.not_for("docker", entry.docker.as_ref(), ENGINE);
        self.not_for("compose", entry.compose.as_ref(), ENGINE);
        self.not_for("docker-context", entry.docker_context.as_ref(), ENGINE);
        self.not_for("docker-password", entry.docker_password.as_ref(), ENGINE);
        self.needs("path", entry.path.as_ref());
        Place::Sqlite {
            path: self.file("path", entry.path).unwrap_or_default(),
        }
    }

    /// A socket's path takes the place of the host.
    fn mysql(&mut self, mut entry: Entry) -> Server {
        if let Some(host) = &entry.host
            && host.get_ref().starts_with('/')
        {
            self.key_error("host", host.span().start, "a socket is given as socket");
        }
        if let Some(socket) = entry.socket.take() {
            let at = socket.span().start;
            if let Some(key) = docker_key(&entry) {
                self.key_error("socket", at, &format!("not used with {key}"));
                return self.server(entry, Engine::Mysql, MYSQL_PORT);
            }
            if let Some(ssh) = &entry.ssh {
                self.key_error("ssh", ssh.span().start, "not used with socket");
            }
            if entry.host.is_some() {
                self.key_error("socket", at, "not used with host");
            } else if !socket.get_ref().starts_with('/') {
                self.key_error("socket", at, "not a path from /");
            }
            if let Some(port) = &entry.port {
                self.key_error("port", port.span().start, "not used with socket");
            }
            entry.host.get_or_insert(socket);
        }
        self.server(entry, Engine::Mysql, MYSQL_PORT)
    }

    fn server(&mut self, mut entry: Entry, engine: Engine, default_port: u16) -> Server {
        self.not_for("path", entry.path.as_ref(), engine.name());
        let docker = self.docker(&mut entry);
        let ssh_given = entry.ssh.is_some();
        let ssh = self.ssh(entry.ssh.take());
        self.needs("user", entry.user.as_ref());
        let host = match (&docker, entry.host) {
            (Some(docker), _) => docker.container.host().to_owned(),
            (None, None) if ssh_given => SSH_HOST.to_owned(),
            (None, host) => self.text("host", host).unwrap_or_default(),
        };
        if ssh.is_some()
            && host.starts_with('/')
            && engine == Engine::Postgres
            && let Some(at) = self.ssh_at
        {
            self.key_error("ssh", at, "not used with a socket");
        }
        let port = entry.port.map_or(default_port, |port| {
            let number = u16::try_from(*port.get_ref()).unwrap_or(0);
            if number == 0 {
                let message = format!("{} is not a port", port.get_ref());
                self.key_error("port", port.span().start, &message);
            }
            number
        });
        let user = self.text("user", entry.user).unwrap_or_default();
        let database = self.text("database", entry.database);
        let tls = entry.tls.and_then(|tls| {
            let mode = TLS_MODES
                .iter()
                .find(|(name, _)| name == tls.get_ref())
                .map(|(_, mode)| *mode);
            let at = tls.span().start;
            match mode {
                None => {
                    let message = format!(
                        "{:?} is not a mode, use off, prefer, require or verify",
                        tls.get_ref()
                    );
                    self.key_error("tls", at, &message);
                }
                Some(TlsMode::Require | TlsMode::Verify) if host.starts_with('/') => {
                    self.key_error("tls", at, NO_TLS);
                }
                Some(_) => {}
            }
            mode
        });
        if host.starts_with('/') {
            for (key, value) in [("ca", &entry.ca), ("client-cert", &entry.client_cert)] {
                if let Some(value) = value {
                    self.key_error(key, value.span().start, NO_TLS);
                }
            }
        }
        if let Some(ca) = &entry.ca
            && tls.is_some_and(|tls| tls != TlsMode::Verify)
        {
            let message = "used with tls = \"verify\" only";
            self.key_error("ca", ca.span().start, message);
        }
        let ca = self.file("ca", entry.ca);
        for (key, value, other) in [
            ("client-cert", &entry.client_cert, &entry.client_key),
            ("client-key", &entry.client_key, &entry.client_cert),
        ] {
            let Some(value) = value else {
                continue;
            };
            let at = value.span().start;
            if other.is_none() {
                let message = match key {
                    "client-cert" => "client-key is missing",
                    _ => "client-cert is missing",
                };
                self.key_error(key, at, message);
            }
            if tls == Some(TlsMode::Off) {
                self.key_error(key, at, "not used with tls = \"off\"");
            }
        }
        let cert = self.file("client-cert", entry.client_cert);
        let key = self.file("client-key", entry.client_key);
        Server {
            engine,
            host,
            port,
            user,
            database,
            tls,
            ca,
            client: cert
                .zip(key)
                .map(|(cert, key)| ClientCertificate { cert, key }),
            keyring: entry.keyring.is_some_and(Spanned::into_inner),
            ssh,
            docker: docker.map(Box::new),
        }
    }

    /// The container of `docker` or `compose`, with the keys that go
    /// with them; `host` is taken out of `entry` when one is given, and
    /// needed without them unless `ssh` is.
    fn docker(&mut self, entry: &mut Entry) -> Option<Docker> {
        let key = docker_key(entry);
        let Some(key) = key else {
            if entry.ssh.is_none() {
                self.needs("host", entry.host.as_ref());
            }
            if let Some(value) = &entry.docker_context {
                self.key_error("docker-context", value.span().start, ONLY_WITH_DOCKER);
            }
            if let Some(value) = &entry.docker_password {
                self.key_error("docker-password", value.span().start, ONLY_WITH_DOCKER);
            }
            return None;
        };
        if let (Some(_), Some(compose)) = (&entry.docker, &entry.compose) {
            self.key_error("compose", compose.span().start, "not used with docker");
        }
        if let Some(host) = entry.host.take() {
            self.key_error("host", host.span().start, &format!("not used with {key}"));
        }
        let container = if let Some(name) = entry.docker.take() {
            let at = name.span().start;
            let name = self.text("docker", Some(name))?;
            if let Some(problem) = docker::name_problem(&name) {
                self.key_error("docker", at, &problem);
                return None;
            }
            entry.compose = None;
            Container::Name(name)
        } else {
            let compose = entry.compose.take()?;
            let at = compose.span().start;
            let text = self.text("compose", Some(compose))?;
            match Container::compose(&text) {
                Ok(container) => container,
                Err(why) => {
                    self.key_error("compose", at, &why);
                    return None;
                }
            }
        };
        let context = match entry.docker_context.take() {
            None => None,
            Some(value) => {
                let at = value.span().start;
                let name = self.text("docker-context", Some(value))?;
                if let Some(problem) = docker::name_problem(&name) {
                    self.key_error("docker-context", at, &problem);
                    return None;
                }
                Some(name)
            }
        };
        Some(Docker {
            container,
            context,
            password: entry.docker_password.take().is_none_or(Spanned::into_inner),
        })
    }

    fn ssh(&mut self, value: Option<Spanned<String>>) -> Option<String> {
        let at = value.as_ref()?.span().start;
        self.ssh_at = Some(at);
        let text = self.text("ssh", value)?;
        match ssh_target(&text) {
            Ok(_) => Some(text),
            Err(why) => {
                self.key_error("ssh", at, &why);
                None
            }
        }
    }
}

const ONLY_WITH_DOCKER: &str = "used with docker or compose only";

/// The key that puts the connection in a container, when one does.
const fn docker_key(entry: &Entry) -> Option<&'static str> {
    if entry.docker.is_some() {
        Some("docker")
    } else if entry.compose.is_some() {
        Some("compose")
    } else {
        None
    }
}

const NOT_A_NAME: &str =
    "a name has 1 to 64 of A-Z, a-z, 0-9, _, . and -, and does not start with . or -";

fn is_name(name: &str) -> bool {
    (1..=NAME_MAX).contains(&name.len())
        && !name.starts_with(['.', '-'])
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// Where a connection has a `password` key, with the connection's name.
fn passwords(source: &str) -> Vec<(String, usize)> {
    let Ok(root) = DeTable::parse(source) else {
        return Vec::new();
    };
    let Some(connections) = root
        .get_ref()
        .get("connections")
        .and_then(|value| value.get_ref().as_table())
    else {
        return Vec::new();
    };
    let mut found: Vec<(String, usize)> = connections
        .iter()
        .filter_map(|(name, entry)| {
            let (key, _) = entry.get_ref().as_table()?.get_key_value("password")?;
            Some((name.get_ref().to_string(), key.span().start))
        })
        .collect();
    found.sort_by_key(|(_, at)| *at);
    found
}

impl Databases {
    /// `file` only labels the errors.
    ///
    /// # Errors
    ///
    /// A syntax error, unknown key or value of a wrong type alone, or
    /// every `password` key, otherwise every bad name and value. The file
    /// is rejected whole.
    pub fn parse(source: &str, file: &Path) -> Result<Self, Vec<ConfigError>> {
        let labelled: Arc<Path> = Arc::from(file);
        let locate = |offset: usize| Location {
            file: Arc::clone(&labelled),
            line: line_of(source, offset),
        };
        let passwords = passwords(source);
        if !passwords.is_empty() {
            return Err(passwords
                .into_iter()
                .map(|(name, at)| {
                    ConfigError::at(
                        &locate(at),
                        format!(
                            "connections.{name}: passwords are not kept in config; use ~/.pgpass or ~/.my.cnf, the keyring or the prompt"
                        ),
                    )
                })
                .collect());
        }
        let parsed: File = parse_toml(source, file).map_err(|error| vec![error])?;
        let mut entries: Vec<(Spanned<String>, Entry)> = parsed.connections.into_iter().collect();
        entries.sort_by_key(|(name, _)| name.span().start);
        let mut errors = Vec::new();
        let mut connections = Vec::new();
        for (name, entry) in entries {
            let at = name.span().start;
            let name = name.into_inner();
            if !is_name(&name) {
                errors.push(ConfigError::at(
                    &locate(at),
                    format!("connections.{name:?}: {NOT_A_NAME}"),
                ));
                continue;
            }
            match Check::connection(name, entry, at) {
                Ok(connection) => connections.push(connection),
                Err((name, problems)) => {
                    errors.extend(problems.iter().map(|problem| {
                        ConfigError::at(&locate(problem.at), problem.message(&name))
                    }));
                }
            }
        }
        if errors.is_empty() {
            Ok(Self { connections })
        } else {
            Err(errors)
        }
    }

    /// Connection `name` with `keys` as `databases.toml` would have them,
    /// checked by the same rules.
    ///
    /// # Errors
    ///
    /// Every problem, by key.
    pub fn check(
        name: &str,
        keys: &[(&'static str, KeyValue)],
    ) -> Result<Connection, Vec<KeyProblem>> {
        if !is_name(name) {
            return Err(vec![KeyProblem {
                key: "name",
                text: NOT_A_NAME.to_owned(),
            }]);
        }
        let mut table = toml_edit::DocumentMut::new();
        for (key, value) in keys {
            let value = match value {
                KeyValue::Text(text) => toml_edit::Value::from(text.as_str()),
                KeyValue::Number(number) => toml_edit::Value::from(*number),
                KeyValue::Flag(flag) => toml_edit::Value::from(*flag),
                KeyValue::List(list) => {
                    toml_edit::Value::Array(list.iter().map(String::as_str).collect())
                }
            };
            table.insert(key, toml_edit::Item::Value(value));
        }
        let entry: Entry = toml::from_str(&table.to_string()).map_err(|err| {
            vec![KeyProblem {
                key: "name",
                text: err.message().to_owned(),
            }]
        })?;
        Check::connection(name.to_owned(), entry, 0).map_err(|(_, problems)| {
            problems
                .into_iter()
                .map(|problem| KeyProblem {
                    key: problem.key,
                    text: if problem.missing {
                        "missing".to_owned()
                    } else {
                        problem.text
                    },
                })
                .collect()
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = &Connection> {
        self.connections.iter()
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Connection> {
        self.iter().find(|connection| connection.name == name)
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.connections.is_empty()
    }

    /// Expands `~` in the local `projects` with `home` and takes the real
    /// path of each directory from `canonical`, `None` when it is gone.
    pub fn resolve(&mut self, home: Option<&Path>, canonical: &dyn Fn(&Path) -> Option<PathBuf>) {
        let entries = self
            .connections
            .iter_mut()
            .filter_map(|connection| connection.projects.as_mut())
            .flatten();
        for entry in entries {
            entry.resolve(home, canonical);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "/c/querion/databases.toml";

    fn parse(source: &str) -> Databases {
        Databases::parse(source, Path::new(FILE)).unwrap_or_else(|errors| panic!("{errors:?}"))
    }

    fn errors(source: &str) -> Vec<String> {
        match Databases::parse(source, Path::new(FILE)) {
            Ok(parsed) => panic!("{parsed:?}"),
            Err(errors) => errors
                .iter()
                .map(|error| {
                    let text = error.to_string();
                    text.strip_prefix(FILE).map(str::to_owned).unwrap_or(text)
                })
                .collect(),
        }
    }

    fn postgres(rest: &str) -> String {
        format!("[connections.a]\nengine = \"postgres\"\nhost = \"db\"\nuser = \"me\"\n{rest}\n")
    }

    #[test]
    fn every_key_is_read() {
        let databases = parse(
            "[connections.shop]\n\
             engine = \"postgres\"\n\
             host = \"db.example.com\"\n\
             port = 5433\n\
             user = \"shop\"\n\
             database = \"shop_db\"\n\
             tls = \"verify\"\n\
             ca = \"~/certs/ca.pem\"\n\
             client-cert = \"~/certs/me.pem\"\n\
             client-key = \"/certs/me.key\"\n\
             read-only = true\n\
             keyring = true\n\
             commit = \"auto\"\n\
             [connections.file]\n\
             engine = \"sqlite\"\n\
             path = \"~/a.db\"\n",
        );
        let got: Vec<&Connection> = databases.iter().collect();
        assert_eq!(
            got,
            [
                &Connection {
                    name: "shop".to_owned(),
                    place: Place::Server(Server {
                        engine: Engine::Postgres,
                        host: "db.example.com".to_owned(),
                        port: 5433,
                        user: "shop".to_owned(),
                        database: Some("shop_db".to_owned()),
                        tls: Some(TlsMode::Verify),
                        ca: Some("~/certs/ca.pem".to_owned()),
                        client: Some(ClientCertificate {
                            cert: "~/certs/me.pem".to_owned(),
                            key: "/certs/me.key".to_owned(),
                        }),
                        keyring: true,
                        ssh: None,
                        docker: None,
                    }),
                    read_only: true,
                    commit: CommitMode::Auto,
                    projects: None,
                },
                &Connection {
                    name: "file".to_owned(),
                    place: Place::Sqlite {
                        path: "~/a.db".to_owned(),
                    },
                    read_only: false,
                    commit: CommitMode::Manual,
                    projects: None,
                },
            ]
        );
        assert_eq!(
            databases.get("shop").map(|c| c.place.engine()),
            Some("postgres")
        );
        assert_eq!(
            databases.get("file").map(|c| c.place.engine()),
            Some("sqlite")
        );
        assert_eq!(databases.get("other"), None);
        assert!(!databases.is_empty());
    }

    #[test]
    fn the_rest_has_defaults() {
        let databases = parse(&postgres(""));
        let Some(Place::Server(server)) = databases.get("a").map(|c| &c.place) else {
            panic!("no server");
        };
        assert_eq!(
            *server,
            Server {
                engine: Engine::Postgres,
                host: "db".to_owned(),
                port: 5432,
                user: "me".to_owned(),
                database: None,
                tls: None,
                ca: None,
                client: None,
                keyring: false,
                ssh: None,
                docker: None,
            }
        );
        assert!(parse("").is_empty());
        assert!(parse("# nothing\n[connections]\n").is_empty());
    }

    #[test]
    fn every_tls_mode_has_its_name() {
        for (name, mode) in TLS_MODES {
            let databases = parse(&postgres(&format!("tls = {name:?}")));
            let Some(Place::Server(server)) = databases.get("a").map(|c| &c.place) else {
                panic!("no server");
            };
            assert_eq!(server.tls, Some(mode), "{name}");
        }
        assert_eq!(
            errors(&postgres("tls = \"verify-full\"")),
            [
                ":5: connections.a.tls: \"verify-full\" is not a mode, use off, prefer, require or verify"
            ]
        );
    }

    #[test]
    fn the_commit_mode_is_manual_or_auto() {
        let commit = |rest: &str| parse(&postgres(rest)).get("a").map(|c| c.commit);
        assert_eq!(commit(""), Some(CommitMode::Manual));
        assert_eq!(commit("commit = \"manual\""), Some(CommitMode::Manual));
        assert_eq!(commit("commit = \"auto\""), Some(CommitMode::Auto));
        assert_eq!(
            errors(&postgres("commit = \"on\"")),
            [":5: connections.a.commit: \"on\" is not a mode, use manual or auto"]
        );
    }

    #[test]
    fn names_are_file_names() {
        let long = "a".repeat(64);
        for name in ["a", "A_1.b-c", "1", "_", long.as_str()] {
            let source = format!("[connections.\"{name}\"]\nengine = \"sqlite\"\npath = \"/a\"\n");
            assert!(parse(&source).get(name).is_some(), "{name}");
        }
        let longer = "a".repeat(65);
        for name in [
            "",
            "../x",
            "a/b",
            ".a",
            "-a",
            "a b",
            "ä",
            "a\\u0000",
            longer.as_str(),
        ] {
            let source = format!("[connections.\"{name}\"]\nengine = \"sqlite\"\npath = \"/a\"\n");
            let got = errors(&source);
            assert_eq!(got.len(), 1, "{name}");
            assert!(got[0].starts_with(":1: connections."), "{}", got[0]);
            assert!(got[0].contains("a name has 1 to 64 of"), "{}", got[0]);
        }
    }

    #[test]
    fn a_password_is_refused_and_not_shown() {
        for value in ["\"hunter2\"", "5", "{ a = \"hunter2\" }"] {
            let got = errors(&postgres(&format!("password = {value}")));
            assert_eq!(
                got,
                [
                    ":5: connections.a: passwords are not kept in config; use ~/.pgpass or ~/.my.cnf, the keyring or the prompt"
                ]
            );
        }
        let two = "[connections.b]\npassword = 1\n[connections.a]\npassword = 2\n";
        let got = errors(two);
        assert_eq!(got.len(), 2);
        assert!(got[0].starts_with(":2: connections.b: "), "{}", got[0]);
        assert!(got[1].starts_with(":4: connections.a: "), "{}", got[1]);
    }

    #[test]
    fn unknown_keys_are_errors() {
        let got = errors(&postgres("hots = \"x\""));
        assert_eq!(got.len(), 1);
        assert!(
            got[0].starts_with(":5: connections.a: unknown field `hots`, expected one of"),
            "{}",
            got[0]
        );
        assert!(!got[0].contains("`password`"), "{}", got[0]);
        let got = errors("[connection.a]\nengine = \"sqlite\"\n");
        assert!(got[0].starts_with(":1: unknown field `connection`"));
    }

    #[test]
    fn every_bad_value_is_named() {
        assert_eq!(
            errors(
                "[connections.a]\n\
                 engine = \"oracle\"\n\
                 [connections.b]\n\
                 engine = \"postgres\"\n\
                 host = \"\"\n\
                 port = 70000\n\
                 user = \"a\\nb\"\n\
                 [connections.c]\n\
                 engine = \"postgres\"\n\
                 port = 0\n\
                 path = \"/x\"\n"
            ),
            [
                ":2: connections.a.engine: \"oracle\" is not an engine, use mysql, postgres or sqlite",
                ":5: connections.b.host: empty",
                ":6: connections.b.port: 70000 is not a port",
                ":7: connections.b.user: has a control character",
                ":11: connections.c.path: not for engine \"postgres\"",
                ":8: connections.c: host is missing",
                ":8: connections.c: user is missing",
                ":10: connections.c.port: 0 is not a port",
            ]
        );
        let got = errors("[connections.a]\nhost = \"x\"\n");
        assert!(got[0].contains("missing field `engine`"), "{}", got[0]);
        let got = errors(&postgres("port = -1"));
        assert_eq!(got, [":5: connections.a.port: -1 is not a port"]);
    }

    #[test]
    fn sqlite_takes_a_path_alone() {
        assert_eq!(
            errors(
                "[connections.a]\nengine = \"sqlite\"\nhost = \"x\"\nport = 1\nkeyring = false\n"
            ),
            [
                ":3: connections.a.host: not for engine \"sqlite\"",
                ":4: connections.a.port: not for engine \"sqlite\"",
                ":5: connections.a.keyring: not for engine \"sqlite\"",
                ":1: connections.a: path is missing",
            ]
        );
        assert_eq!(
            errors("[connections.a]\nengine = \"sqlite\"\npath = \"a.db\"\n"),
            [":3: connections.a.path: not a path from / or ~/"]
        );
    }

    #[test]
    fn ssh_takes_a_host_and_the_host_defaults_to_its_loopback() {
        let databases = parse(
            "[connections.a]\nengine = \"postgres\"\nssh = \"bastion\"\nuser = \"me\"\n\
             [connections.b]\nengine = \"mysql\"\nssh = \"ssh://deploy@bastion:2222\"\n\
             host = \"db.internal\"\nuser = \"me\"\n\
             [connections.c]\nengine = \"postgres\"\nssh = \"deploy@bastion\"\nhost = \"db\"\nuser = \"me\"\n",
        );
        let server = |name| match databases.get(name).map(|c| &c.place) {
            Some(Place::Server(server)) => server.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(server("a").host, SSH_HOST);
        assert_eq!(server("a").ssh.as_deref(), Some("bastion"));
        let b = server("b")
            .ssh_target()
            .unwrap_or_else(|| panic!("no target"));
        assert_eq!(
            (b.user.as_deref(), b.host.as_str(), b.port),
            (Some("deploy"), "bastion", Some(2222))
        );
        assert_eq!(server("b").host, "db.internal");
        let c = server("c")
            .ssh_target()
            .unwrap_or_else(|| panic!("no target"));
        assert_eq!(
            (c.user.as_deref(), c.host.as_str()),
            (Some("deploy"), "bastion")
        );
    }

    #[test]
    fn ssh_is_refused_with_a_path_a_socket_or_sqlite() {
        assert_eq!(
            errors(&postgres("ssh = \"ssh://h/srv\"")),
            [
                ":5: connections.a.ssh: \"ssh://h/srv\" has a path; use host, user@host or ssh://[user@]host[:port]"
            ]
        );
        assert_eq!(
            errors(&postgres("ssh = \"h:x\"")),
            [":5: connections.a.ssh: \"h:x\": \"x\" is not a port"]
        );
        assert_eq!(
            errors(
                "[connections.a]\nengine = \"postgres\"\nhost = \"/run/postgresql\"\nuser = \"me\"\nssh = \"h\"\n"
            ),
            [":5: connections.a.ssh: not used with a socket"]
        );
        assert_eq!(
            errors(
                "[connections.a]\nengine = \"mysql\"\nsocket = \"/run/m.sock\"\nuser = \"me\"\nssh = \"h\"\n"
            ),
            [":5: connections.a.ssh: not used with socket"]
        );
        assert_eq!(
            errors("[connections.a]\nengine = \"sqlite\"\npath = \"/a.db\"\nssh = \"h\"\n"),
            [":4: connections.a.ssh: not for engine \"sqlite\""]
        );
    }

    #[test]
    fn mysql_has_its_port_and_a_socket_file() {
        let databases = parse(
            "[connections.a]\nengine = \"mysql\"\nhost = \"db\"\nuser = \"me\"\n\
             [connections.b]\nengine = \"mysql\"\nsocket = \"/run/mysqld/mysqld.sock\"\n\
             user = \"me\"\nread-only = true\n",
        );
        let server = |name| match databases.get(name).map(|c| &c.place) {
            Some(Place::Server(server)) => server.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            (server("a").engine, server("a").port),
            (Engine::Mysql, 3306)
        );
        assert_eq!(server("b").host, "/run/mysqld/mysqld.sock");
        assert_eq!(databases.get("a").map(|c| c.place.engine()), Some("mysql"));
        let mysql =
            |rest: &str| format!("[connections.a]\nengine = \"mysql\"\nuser = \"me\"\n{rest}\n");
        assert_eq!(
            errors(&mysql("host = \"/run/mysqld\"")),
            [":4: connections.a.host: a socket is given as socket"]
        );
        assert_eq!(
            errors(&mysql("host = \"db\"\nsocket = \"/s\"")),
            [":5: connections.a.socket: not used with host"]
        );
        assert_eq!(
            errors(&mysql("socket = \"s.sock\"\nport = 3307")),
            [
                ":4: connections.a.socket: not a path from /",
                ":5: connections.a.port: not used with socket",
            ]
        );
        assert_eq!(
            errors(&mysql("socket = \"/s\"\ntls = \"require\"")),
            [":5: connections.a.tls: a socket has no TLS"]
        );
        assert_eq!(errors(&mysql("")), [":1: connections.a: host is missing"]);
        assert_eq!(
            errors(&postgres("socket = \"/s\"")),
            [":5: connections.a.socket: not for engine \"postgres\""]
        );
    }

    #[test]
    fn tls_files_fit_the_mode() {
        assert_eq!(
            errors(&postgres("tls = \"require\"\nca = \"/ca\"")),
            [":6: connections.a.ca: used with tls = \"verify\" only"]
        );
        assert_eq!(
            errors(&postgres("client-cert = \"/c\"")),
            [":5: connections.a.client-cert: client-key is missing"]
        );
        assert_eq!(
            errors(&postgres("client-key = \"/c\"")),
            [":5: connections.a.client-key: client-cert is missing"]
        );
        assert_eq!(
            errors(&postgres(
                "tls = \"off\"\nclient-cert = \"/c\"\nclient-key = \"/k\""
            )),
            [
                ":6: connections.a.client-cert: not used with tls = \"off\"",
                ":7: connections.a.client-key: not used with tls = \"off\"",
            ]
        );
        assert_eq!(
            errors(
                "[connections.a]\nengine = \"postgres\"\nhost = \"/run\"\nuser = \"me\"\ntls = \"verify\"\n"
            ),
            [":5: connections.a.tls: a socket has no TLS"]
        );
        assert_eq!(
            errors(
                "[connections.a]\nengine = \"postgres\"\nhost = \"/run\"\nuser = \"me\"\nca = \"/ca\"\n"
            ),
            [":5: connections.a.ca: a socket has no TLS"]
        );
        for fine in ["tls = \"off\"", "tls = \"prefer\"", ""] {
            parse(&format!(
                "[connections.a]\nengine = \"postgres\"\nhost = \"/run\"\nuser = \"me\"\n{fine}\n"
            ));
        }
        parse(&postgres("ca = \"~/ca\""));
    }

    #[test]
    fn projects_bind_a_connection() {
        let databases = parse(&postgres(
            "projects = [\"~/code/shop\", \"/srv/a\", \"ssh://deploy@example.com/srv/shop\"]\n\
             [connections.none]\nengine = \"sqlite\"\npath = \"/a\"\nprojects = []",
        ));
        let written = |name: &str| {
            databases
                .get(name)
                .and_then(|c| c.projects.as_ref())
                .map(|entries| {
                    entries
                        .iter()
                        .map(|entry| entry.written.as_str())
                        .collect::<Vec<_>>()
                })
        };
        assert_eq!(
            written("a"),
            Some(vec![
                "~/code/shop",
                "/srv/a",
                "ssh://deploy@example.com/srv/shop"
            ])
        );
        assert_eq!(written("none"), Some(Vec::new()));
        assert_eq!(
            parse(&postgres("")).get("a").map(|c| c.projects.is_none()),
            Some(true)
        );
    }

    #[test]
    fn projects_are_resolved_against_the_home() {
        let mut databases = parse(&postgres("projects = [\"~/shop\", \"/gone\"]"));
        databases.resolve(Some(Path::new("/home/me")), &|path| {
            (path == Path::new("/home/me/shop")).then(|| PathBuf::from("/data/shop"))
        });
        let here = |root| Here {
            authority: None,
            root: Path::new(root),
            home: None,
        };
        let belongs = |root| databases.get("a").map(|c| c.belongs(Some(&here(root))));
        assert_eq!(belongs("/home/me/shop"), Some(Belongs::Project));
        assert_eq!(belongs("/data/shop/x"), Some(Belongs::Project));
        assert_eq!(belongs("/gone"), Some(Belongs::Project));
        assert_eq!(belongs("/elsewhere"), Some(Belongs::Other));
    }

    #[test]
    fn bad_projects_name_line_and_key() {
        assert_eq!(
            errors(&postgres(
                "projects = [\n  \"/a\",\n  \"shop\",\n  \"ssh://h\",\n]"
            )),
            [
                ":7: connections.a.projects: \"shop\" is not a directory from / or ~/, or an ssh:// target",
                ":8: connections.a.projects: \"ssh://h\" is a target without a path",
            ]
        );
        let many: Vec<String> = (0..=PROJECTS_MAX).map(|n| format!("\"/p{n}\"")).collect();
        assert_eq!(
            errors(&postgres(&format!("projects = [{}]", many.join(", ")))),
            [":5: connections.a.projects: more than 64 projects"]
        );
        let got = errors(&postgres("projects = \"/a\""));
        assert!(
            got[0].starts_with(":5: connections.a.projects: invalid type"),
            "{}",
            got[0]
        );
    }

    #[test]
    fn a_container_takes_the_place_of_the_host() {
        let databases = parse(
            "[connections.a]\nengine = \"postgres\"\ndocker = \"shop-db-1\"\nuser = \"shop\"\n\
             [connections.b]\nengine = \"mysql\"\ncompose = \"shop/db\"\nport = 3307\nuser = \"me\"\n\
             docker-context = \"far\"\ndocker-password = false\nssh = \"deploy@example.com\"\n",
        );
        let server = |name| match databases.get(name).map(|c| &c.place) {
            Some(Place::Server(server)) => server.clone(),
            other => panic!("{other:?}"),
        };
        let a = server("a");
        assert_eq!((a.host.as_str(), a.port), ("shop-db-1", 5432));
        assert_eq!(
            a.docker.as_deref(),
            Some(&Docker {
                container: Container::Name("shop-db-1".to_owned()),
                context: None,
                password: true,
            })
        );
        let b = server("b");
        assert_eq!((b.host.as_str(), b.port), ("db", 3307));
        assert_eq!(
            b.docker.as_deref(),
            Some(&Docker {
                container: Container::Compose {
                    project: "shop".to_owned(),
                    service: "db".to_owned(),
                },
                context: Some("far".to_owned()),
                password: false,
            })
        );
        assert_eq!(b.ssh.as_deref(), Some("deploy@example.com"));
    }

    #[test]
    fn a_container_refuses_a_host_a_socket_and_sqlite() {
        let pg =
            |rest: &str| format!("[connections.a]\nengine = \"postgres\"\nuser = \"me\"\n{rest}\n");
        assert_eq!(
            errors(&pg("docker = \"a\"\ncompose = \"p/s\"")),
            [":5: connections.a.compose: not used with docker"]
        );
        assert_eq!(
            errors(&pg("compose = \"p/s\"\nhost = \"db\"")),
            [":5: connections.a.host: not used with compose"]
        );
        assert_eq!(
            errors(
                "[connections.a]\nengine = \"mysql\"\nuser = \"me\"\ndocker = \"a\"\nsocket = \"/s\"\n"
            ),
            [":5: connections.a.socket: not used with docker"]
        );
        assert_eq!(
            errors(
                "[connections.a]\nengine = \"sqlite\"\npath = \"/a\"\ndocker = \"a\"\ndocker-password = true\n"
            ),
            [
                ":4: connections.a.docker: not for engine \"sqlite\"",
                ":5: connections.a.docker-password: not for engine \"sqlite\"",
            ]
        );
        assert_eq!(
            errors(&postgres(
                "docker-context = \"far\"\ndocker-password = false"
            )),
            [
                ":5: connections.a.docker-context: used with docker or compose only",
                ":6: connections.a.docker-password: used with docker or compose only",
            ]
        );
    }

    #[test]
    fn container_and_context_names_are_never_options() {
        let pg =
            |rest: &str| format!("[connections.a]\nengine = \"postgres\"\nuser = \"me\"\n{rest}\n");
        for bad in ["-H", "a;b", "ä", ".a"] {
            let got = errors(&pg(&format!("docker = {bad:?}")));
            assert_eq!(got.len(), 1, "{bad}");
            assert!(
                got[0].starts_with(":4: connections.a.docker: "),
                "{}",
                got[0]
            );
            let got = errors(&pg(&format!("docker = \"a\"\ndocker-context = {bad:?}")));
            assert!(
                got[0].starts_with(":5: connections.a.docker-context: "),
                "{}",
                got[0]
            );
            let got = errors(&pg(&format!("compose = \"p/{bad}\"")));
            assert!(
                got[0].starts_with(":4: connections.a.compose: "),
                "{}",
                got[0]
            );
        }
        assert_eq!(
            errors(&pg("docker = \"\"")),
            [":4: connections.a.docker: empty"]
        );
        assert_eq!(
            errors(&pg("compose = \"shop\"")),
            [":4: connections.a.compose: \"shop\" is not project/service"]
        );
    }

    fn text(value: &str) -> KeyValue {
        KeyValue::Text(value.to_owned())
    }

    fn checked(
        name: &str,
        keys: &[(&'static str, KeyValue)],
    ) -> Result<Connection, Vec<(&'static str, String)>> {
        Databases::check(name, keys).map_err(|problems| {
            problems
                .into_iter()
                .map(|problem| (problem.key, problem.text))
                .collect()
        })
    }

    #[test]
    fn a_connection_checked_alone_is_read_as_the_file_would_be() {
        let keys = [
            ("engine", text("mysql")),
            ("socket", text("/run/mysqld.sock")),
            ("user", text("me")),
            ("read-only", KeyValue::Flag(true)),
            ("projects", KeyValue::List(vec!["~/shop".to_owned()])),
        ];
        let connection = checked("shop", &keys).unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(connection.name, "shop");
        assert!(connection.read_only);
        assert!(matches!(
            &connection.place,
            Place::Server(Server { engine: Engine::Mysql, host, port: 3306, .. }) if host == "/run/mysqld.sock"
        ));
        assert_eq!(connection.projects.map(|entries| entries.len()), Some(1));
    }

    #[test]
    fn a_connection_checked_alone_names_its_bad_keys() {
        let keys = [
            ("engine", text("postgres")),
            ("port", KeyValue::Number(70000)),
            ("tls", text("require")),
            ("ca", text("ca.pem")),
        ];
        assert_eq!(
            checked("a", &keys),
            Err(vec![
                ("host", "missing".to_owned()),
                ("user", "missing".to_owned()),
                ("port", "70000 is not a port".to_owned()),
                ("ca", "used with tls = \"verify\" only".to_owned()),
                ("ca", "not a path from / or ~/".to_owned()),
            ])
        );
        assert_eq!(
            checked("-a", &keys),
            Err(vec![("name", NOT_A_NAME.to_owned())])
        );
        assert!(NOT_A_NAME.contains(&NAME_MAX.to_string()));
    }
}
