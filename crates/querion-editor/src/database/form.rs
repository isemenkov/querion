//! The form `database_add` and `database_edit` show: the fields of one
//! connection, each a picker row, checked as `databases.toml` is.

use querion_config::discover::{Listen, Listener};
use querion_config::docker::{Container, Running};
use querion_config::{
    CommitMode, Connection, ConnectionColor, Databases, Engine, Fill, FillEngine, KeyProblem,
    KeyValue, Place, TlsMode,
};

use crate::picker::{self, CellStyle, Item, Target};
use crate::question::Answer;

/// A field of the connection form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConnectionField {
    Name,
    Engine,
    Path,
    Host,
    /// MySQL's socket file, in place of the host.
    Socket,
    Port,
    /// The container the server runs in, by name or id.
    Docker,
    /// The container, by compose project and service.
    Compose,
    DockerContext,
    /// Whether the container's variables give the password.
    DockerPassword,
    /// The ssh host the host and port are seen from.
    Ssh,
    User,
    Database,
    Tls,
    Ca,
    ClientCert,
    ClientKey,
    /// Whether the password is asked or kept in the keyring.
    Password,
    ReadOnly,
    Commit,
    /// The connection's name and rows are drawn in, its grids tinted.
    Color,
}

impl ConnectionField {
    /// As `databases.toml` names its key.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Engine => "engine",
            Self::Path => "path",
            Self::Host => "host",
            Self::Socket => "socket",
            Self::Port => "port",
            Self::Docker => "docker",
            Self::Compose => "compose",
            Self::DockerContext => "docker-context",
            Self::DockerPassword => "docker-password",
            Self::Ssh => "ssh",
            Self::User => "user",
            Self::Database => "database",
            Self::Tls => "tls",
            Self::Ca => "ca",
            Self::ClientCert => "client-cert",
            Self::ClientKey => "client-key",
            Self::Password => "password",
            Self::ReadOnly => "read-only",
            Self::Commit => "commit",
            Self::Color => "color",
        }
    }

    fn of_key(key: &str) -> Self {
        if key == "keyring" {
            return Self::Password;
        }
        ALL.into_iter()
            .find(|field| field.key() == key)
            .unwrap_or(Self::Name)
    }
}

const ALL: [ConnectionField; 21] = [
    ConnectionField::Name,
    ConnectionField::Engine,
    ConnectionField::Path,
    ConnectionField::Host,
    ConnectionField::Socket,
    ConnectionField::Port,
    ConnectionField::Docker,
    ConnectionField::Compose,
    ConnectionField::DockerContext,
    ConnectionField::DockerPassword,
    ConnectionField::Ssh,
    ConnectionField::User,
    ConnectionField::Database,
    ConnectionField::Tls,
    ConnectionField::Ca,
    ConnectionField::ClientCert,
    ConnectionField::ClientKey,
    ConnectionField::Password,
    ConnectionField::ReadOnly,
    ConnectionField::Commit,
    ConnectionField::Color,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FormEngine {
    Postgres,
    Mysql,
    Sqlite,
}

impl FormEngine {
    const fn name(self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::Mysql => "mysql",
            Self::Sqlite => "sqlite",
        }
    }

    const fn next(self) -> Self {
        match self {
            Self::Postgres => Self::Mysql,
            Self::Mysql => Self::Sqlite,
            Self::Sqlite => Self::Postgres,
        }
    }

    const fn of(engine: FillEngine) -> Self {
        match engine {
            FillEngine::Postgres => Self::Postgres,
            FillEngine::Mysql => Self::Mysql,
            FillEngine::Sqlite => Self::Sqlite,
        }
    }

    const fn server(self) -> Option<Engine> {
        match self {
            Self::Postgres => Some(Engine::Postgres),
            Self::Mysql => Some(Engine::Mysql),
            Self::Sqlite => None,
        }
    }
}

/// Every value of the form, those of other engines too, so switching
/// back finds them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Values {
    name: String,
    engine: FormEngine,
    path: String,
    host: String,
    socket: String,
    port: String,
    docker: String,
    compose: String,
    docker_context: String,
    docker_password: bool,
    ssh: String,
    user: String,
    database: String,
    tls: Option<TlsMode>,
    ca: String,
    client_cert: String,
    client_key: String,
    read_only: bool,
    commit: CommitMode,
    /// As typed, empty for none.
    color: String,
    keyring: bool,
    /// Given in the form, by typing, a URL, `.env` or a test; sent to
    /// the keyring on save and nowhere else.
    password: Option<Answer>,
}

impl Values {
    fn of(connection: &Connection) -> Self {
        let mut values = Self {
            name: connection.name.clone(),
            engine: FormEngine::Sqlite,
            path: String::new(),
            host: String::new(),
            socket: String::new(),
            port: String::new(),
            docker: String::new(),
            compose: String::new(),
            docker_context: String::new(),
            docker_password: true,
            ssh: String::new(),
            user: String::new(),
            database: String::new(),
            tls: None,
            ca: String::new(),
            client_cert: String::new(),
            client_key: String::new(),
            read_only: connection.read_only,
            commit: connection.commit,
            color: connection.color.map_or_default(|color| color.to_string()),
            keyring: false,
            password: None,
        };
        match &connection.place {
            Place::Sqlite { path } => values.path.clone_from(path),
            Place::Server(server) => {
                values.engine = match server.engine {
                    Engine::Postgres => FormEngine::Postgres,
                    Engine::Mysql => FormEngine::Mysql,
                };
                if let Some(docker) = &server.docker {
                    match &docker.container {
                        Container::Name(name) => values.docker.clone_from(name),
                        compose @ Container::Compose { .. } => values.compose = compose.to_string(),
                    }
                    values.docker_context = docker.context.clone().unwrap_or_default();
                    values.docker_password = docker.password;
                    if server.port != server.engine.default_port() {
                        values.port = server.port.to_string();
                    }
                } else if server.engine == Engine::Mysql && server.host.starts_with('/') {
                    values.socket.clone_from(&server.host);
                } else {
                    values.host.clone_from(&server.host);
                    if server.port != server.engine.default_port() {
                        values.port = server.port.to_string();
                    }
                }
                values.ssh = server.ssh.clone().unwrap_or_default();
                values.user.clone_from(&server.user);
                values.database = server.database.clone().unwrap_or_default();
                values.tls = server.tls;
                values.ca = server.ca.clone().unwrap_or_default();
                if let Some(client) = &server.client {
                    values.client_cert.clone_from(&client.cert);
                    values.client_key.clone_from(&client.key);
                }
                values.keyring = server.keyring;
            }
        }
        values
    }

    fn text(&self, field: ConnectionField) -> Option<&String> {
        Some(match field {
            ConnectionField::Name => &self.name,
            ConnectionField::Path => &self.path,
            ConnectionField::Host => &self.host,
            ConnectionField::Socket => &self.socket,
            ConnectionField::Port => &self.port,
            ConnectionField::Docker => &self.docker,
            ConnectionField::Compose => &self.compose,
            ConnectionField::DockerContext => &self.docker_context,
            ConnectionField::Ssh => &self.ssh,
            ConnectionField::User => &self.user,
            ConnectionField::Database => &self.database,
            ConnectionField::Ca => &self.ca,
            ConnectionField::ClientCert => &self.client_cert,
            ConnectionField::ClientKey => &self.client_key,
            ConnectionField::Color => &self.color,
            ConnectionField::Engine
            | ConnectionField::Tls
            | ConnectionField::Password
            | ConnectionField::DockerPassword
            | ConnectionField::ReadOnly
            | ConnectionField::Commit => return None,
        })
    }

    /// Whether the server is in a container.
    fn in_docker(&self) -> bool {
        !self.docker.is_empty() || !self.compose.is_empty()
    }

    fn text_mut(&mut self, field: ConnectionField) -> Option<&mut String> {
        Some(match field {
            ConnectionField::Name => &mut self.name,
            ConnectionField::Path => &mut self.path,
            ConnectionField::Host => &mut self.host,
            ConnectionField::Socket => &mut self.socket,
            ConnectionField::Port => &mut self.port,
            ConnectionField::Docker => &mut self.docker,
            ConnectionField::Compose => &mut self.compose,
            ConnectionField::DockerContext => &mut self.docker_context,
            ConnectionField::Ssh => &mut self.ssh,
            ConnectionField::User => &mut self.user,
            ConnectionField::Database => &mut self.database,
            ConnectionField::Ca => &mut self.ca,
            ConnectionField::ClientCert => &mut self.client_cert,
            ConnectionField::ClientKey => &mut self.client_key,
            ConnectionField::Color => &mut self.color,
            ConnectionField::Engine
            | ConnectionField::Tls
            | ConnectionField::Password
            | ConnectionField::DockerPassword
            | ConnectionField::ReadOnly
            | ConnectionField::Commit => return None,
        })
    }
}

/// The values of one connection being added or changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Form {
    /// The connection changed, `None` for a new one.
    original: Option<String>,
    initial: Values,
    values: Values,
    /// The row selected when the form is shown again.
    pub(crate) field: ConnectionField,
    /// Whether it is being written into `databases.toml`, or its
    /// password into the keyring first.
    pub(crate) saving: bool,
    /// Whether the keyring has a password for the connection changed;
    /// `None` until it answered or when it did not.
    pub(crate) kept: Option<bool>,
    /// The session testing its values.
    pub(crate) testing: Option<querion_db_protocol::SessionId>,
}

impl Form {
    /// A new PostgreSQL connection named `name`.
    pub(crate) fn new(name: String) -> Self {
        let values = Values {
            name,
            engine: FormEngine::Postgres,
            path: String::new(),
            host: String::new(),
            socket: String::new(),
            port: String::new(),
            docker: String::new(),
            compose: String::new(),
            docker_context: String::new(),
            docker_password: true,
            ssh: String::new(),
            user: String::new(),
            database: String::new(),
            tls: None,
            ca: String::new(),
            client_cert: String::new(),
            client_key: String::new(),
            read_only: false,
            commit: CommitMode::Manual,
            color: String::new(),
            keyring: false,
            password: None,
        };
        Self {
            original: None,
            initial: values.clone(),
            values,
            field: ConnectionField::Host,
            saving: false,
            kept: None,
            testing: None,
        }
    }

    /// `connection`, not in `databases.toml` yet, to add.
    pub(crate) fn adding(connection: &Connection) -> Self {
        let mut form = Self::of(connection);
        form.original = None;
        form.initial = Self::new(String::new()).values;
        form.field = ConnectionField::Name;
        form
    }

    /// The container `compose` names in place of the host.
    pub(crate) fn set_compose(&mut self, compose: &str) {
        compose.clone_into(&mut self.values.compose);
        self.values.host.clear();
        self.values.docker.clear();
    }

    /// The host as typed, imported or filled.
    pub(crate) fn host(&self) -> &str {
        &self.values.host
    }

    /// The ssh host as typed, empty for this machine.
    pub(crate) fn ssh(&self) -> &str {
        &self.values.ssh
    }

    /// Takes the engine and place of a server found listening; the name,
    /// account, ssh host and the other engine's values stay.
    pub(crate) fn take_listener(&mut self, listener: &Listener) {
        let values = &mut self.values;
        values.engine = match listener.engine {
            Engine::Postgres => FormEngine::Postgres,
            Engine::Mysql => FormEngine::Mysql,
        };
        values.docker.clear();
        values.compose.clear();
        values.docker_context.clear();
        let port = |port: u16| {
            if port == listener.engine.default_port() {
                String::new()
            } else {
                port.to_string()
            }
        };
        match &listener.at {
            Listen::Directory { path, port: at } => {
                values.host.clone_from(path);
                values.socket.clear();
                values.port = port(*at);
            }
            Listen::Socket(path) => {
                values.host.clear();
                values.socket.clone_from(path);
                values.port.clear();
            }
            Listen::Tcp { host, port: at } => {
                values.host.clone_from(host);
                values.socket.clear();
                values.port = port(*at);
            }
        }
        if !matches!(listener.at, Listen::Tcp { .. }) {
            values.tls = None;
            values.ca.clear();
            values.client_cert.clear();
            values.client_key.clear();
        }
        self.field = ConnectionField::Host;
    }

    /// Takes the engine and container of `running`, listed in docker's
    /// `context`; the name, account and ssh host stay.
    pub(crate) fn take_container(
        &mut self,
        running: &Running,
        engine: Engine,
        context: Option<&str>,
    ) {
        let values = &mut self.values;
        values.engine = match engine {
            Engine::Postgres => FormEngine::Postgres,
            Engine::Mysql => FormEngine::Mysql,
        };
        values.host.clear();
        values.socket.clear();
        values.port.clear();
        values.docker.clear();
        values.compose.clear();
        match running.container() {
            Container::Name(name) => values.docker = name,
            compose @ Container::Compose { .. } => values.compose = compose.to_string(),
        }
        context
            .unwrap_or_default()
            .clone_into(&mut values.docker_context);
        self.field = if values.docker.is_empty() {
            ConnectionField::Compose
        } else {
            ConnectionField::Docker
        };
    }

    /// `connection` to change.
    pub(crate) fn of(connection: &Connection) -> Self {
        let values = Values::of(connection);
        Self {
            original: Some(connection.name.clone()),
            initial: values.clone(),
            values,
            field: ConnectionField::Name,
            saving: false,
            kept: None,
            testing: None,
        }
    }

    /// The connection changed, `None` for a new one.
    pub(crate) fn original(&self) -> Option<&str> {
        self.original.as_deref()
    }

    pub(crate) fn name(&self) -> &str {
        &self.values.name
    }

    /// Whether its connection is of a server, which has a password.
    pub(crate) fn is_server(&self) -> bool {
        self.values.engine != FormEngine::Sqlite
    }

    /// Whether the password is kept in the keyring.
    pub(crate) const fn keyring(&self) -> bool {
        self.values.keyring
    }

    /// Whether the connection changed kept its password in the keyring.
    pub(crate) const fn keyring_before(&self) -> bool {
        self.initial.keyring
    }

    pub(crate) fn set_keyring(&mut self, keyring: bool) {
        self.values.keyring = keyring;
    }

    /// The password given in the form.
    pub(crate) const fn password(&self) -> Option<&Answer> {
        self.values.password.as_ref()
    }

    /// Gives the password, `None` dropping the one given.
    pub(crate) fn give_password(&mut self, password: Option<Answer>) {
        self.values.password = password;
    }

    /// Takes the values `fill` has: the engine, and for a server its
    /// whole place and account, those it does not name emptied, the ssh
    /// host kept. A SQLite file not absolute is taken in `root`.
    pub(crate) fn fill(&mut self, fill: &Fill, root: Option<&str>) {
        let values = &mut self.values;
        if let Some(engine) = fill.engine {
            values.engine = FormEngine::of(engine);
        }
        if values.engine == FormEngine::Sqlite {
            if let Some(path) = &fill.path {
                values.path = in_root(path, root);
            }
            self.field = ConnectionField::Path;
            return;
        }
        let text = |value: &Option<String>| value.clone().unwrap_or_default();
        values.host = text(&fill.host);
        values.socket = text(&fill.socket);
        values.port = text(&fill.port);
        values.user = text(&fill.user);
        values.database = text(&fill.database);
        let socket = !values.socket.is_empty() || values.host.starts_with('/');
        if fill.tls.is_some() {
            values.tls = fill.tls;
        } else if socket {
            values.tls = None;
        }
        if socket {
            values.ca.clear();
            values.client_cert.clear();
            values.client_key.clear();
        }
        values.password = fill
            .password
            .as_ref()
            .map(|password| Answer::new(password.as_str().to_owned()));
        self.field = ConnectionField::Host;
    }

    /// Whether a value differs from what the form was opened with.
    pub(crate) fn is_changed(&self) -> bool {
        self.values != self.initial
    }

    /// The picker's title.
    pub(crate) fn title(&self) -> String {
        match &self.original {
            None => "New connection".to_owned(),
            Some(name) => format!("Connection {name}"),
        }
    }

    /// The fields of its engine, in order.
    pub(crate) fn fields(&self) -> Vec<ConnectionField> {
        use ConnectionField as F;
        let mut fields = vec![F::Name, F::Engine];
        match self.values.engine {
            FormEngine::Sqlite => fields.push(F::Path),
            FormEngine::Postgres => fields.extend([F::Host, F::Port, F::Docker, F::Compose]),
            FormEngine::Mysql => {
                fields.extend([F::Host, F::Socket, F::Port, F::Docker, F::Compose]);
            }
        }
        if self.values.engine != FormEngine::Sqlite {
            if self.values.in_docker() {
                fields.extend([F::DockerContext, F::DockerPassword]);
            }
            fields.push(F::Ssh);
        }
        if self.values.engine != FormEngine::Sqlite {
            fields.extend([
                F::User,
                F::Database,
                F::Tls,
                F::Ca,
                F::ClientCert,
                F::ClientKey,
                F::Password,
            ]);
        }
        fields.extend([F::ReadOnly, F::Commit, F::Color]);
        fields
    }

    /// Steps the value of a choice field; `false` for another field.
    pub(crate) fn step(&mut self, field: ConnectionField) -> bool {
        let values = &mut self.values;
        match field {
            ConnectionField::Engine => values.engine = values.engine.next(),
            ConnectionField::Tls => {
                values.tls = match values.tls {
                    None => Some(TlsMode::Off),
                    Some(TlsMode::Off) => Some(TlsMode::Prefer),
                    Some(TlsMode::Prefer) => Some(TlsMode::Require),
                    Some(TlsMode::Require) => Some(TlsMode::Verify),
                    Some(TlsMode::Verify) => None,
                };
            }
            ConnectionField::Password => values.keyring = !values.keyring,
            ConnectionField::DockerPassword => values.docker_password = !values.docker_password,
            ConnectionField::ReadOnly => values.read_only = !values.read_only,
            ConnectionField::Commit => {
                values.commit = match values.commit {
                    CommitMode::Manual => CommitMode::Auto,
                    CommitMode::Auto => CommitMode::Manual,
                };
            }
            _ => return false,
        }
        self.field = field;
        true
    }

    /// The prompt's label for typing the value of `field`.
    pub(crate) fn label(field: ConnectionField) -> String {
        format!("{}: ", field.key())
    }

    /// The text the prompt for `field` starts with.
    pub(crate) fn input(&self, field: ConnectionField) -> String {
        self.values.text(field).cloned().unwrap_or_default()
    }

    /// Takes `text` typed for `field`, trimmed.
    pub(crate) fn set(&mut self, field: ConnectionField, text: &str) {
        let text = text.trim();
        if let Some(value) = self.values.text_mut(field) {
            text.clone_into(value);
        }
        self.field = field;
    }

    /// The keys the form's values are written with; a port that is no
    /// number is a problem already.
    fn keys(&self) -> Result<Vec<(&'static str, KeyValue)>, KeyProblem> {
        let values = &self.values;
        let mut keys = vec![("engine", KeyValue::Text(values.engine.name().to_owned()))];
        let mut text = |key: &'static str, value: &str| {
            if !value.is_empty() {
                keys.push((key, KeyValue::Text(value.to_owned())));
            }
        };
        match values.engine {
            FormEngine::Sqlite => text("path", &values.path),
            FormEngine::Postgres | FormEngine::Mysql => {
                text("host", &values.host);
                if values.engine == FormEngine::Mysql {
                    text("socket", &values.socket);
                }
                text("docker", &values.docker);
                text("compose", &values.compose);
                text("docker-context", &values.docker_context);
                text("ssh", &values.ssh);
                text("user", &values.user);
                text("database", &values.database);
                text("tls", values.tls.map_or("", TlsMode::name));
                text("ca", &values.ca);
                text("client-cert", &values.client_cert);
                text("client-key", &values.client_key);
            }
        }
        if values.engine != FormEngine::Sqlite && !values.port.is_empty() {
            let port = values.port.parse::<i64>().map_err(|_| KeyProblem {
                key: "port",
                text: format!("{} is not a port", values.port),
            })?;
            keys.push(("port", KeyValue::Number(port)));
        }
        if values.keyring && values.engine != FormEngine::Sqlite {
            keys.push(("keyring", KeyValue::Flag(true)));
        }
        if !values.docker_password && values.engine != FormEngine::Sqlite && values.in_docker() {
            keys.push(("docker-password", KeyValue::Flag(false)));
        }
        if values.read_only {
            keys.push(("read-only", KeyValue::Flag(true)));
        }
        if values.commit == CommitMode::Auto {
            keys.push(("commit", KeyValue::Text("auto".to_owned())));
        }
        if !values.color.is_empty() {
            keys.push(("color", KeyValue::Text(values.color.clone())));
        }
        Ok(keys)
    }

    /// The connection the values make, checked as `databases.toml` is,
    /// whatever other connections are named.
    pub(crate) fn connection(&self) -> Result<Connection, Vec<Problem>> {
        self.check(&Databases::default())
    }

    /// The connection the values make, checked as `databases.toml` is
    /// and against the names of `others`.
    pub(crate) fn check(&self, others: &Databases) -> Result<Connection, Vec<Problem>> {
        let taken = others.get(&self.values.name).is_some()
            && self.original.as_deref() != Some(self.values.name.as_str());
        let checked = self
            .keys()
            .map_err(|problem| vec![problem])
            .and_then(|keys| Databases::check(&self.values.name, &keys));
        let mut problems: Vec<Problem> = match &checked {
            Ok(_) => Vec::new(),
            Err(problems) => problems
                .iter()
                .map(|problem| Problem {
                    field: ConnectionField::of_key(problem.key),
                    text: problem.text.clone(),
                })
                .collect(),
        };
        if taken {
            problems.insert(
                0,
                Problem {
                    field: ConnectionField::Name,
                    text: format!("{} is taken", self.values.name),
                },
            );
        }
        match checked {
            Ok(connection) if problems.is_empty() => Ok(connection),
            _ => Err(problems),
        }
    }

    /// The picker rows: each field with its value, or the default an
    /// empty one means, and its first problem.
    pub(crate) fn items(&self, problems: &[Problem]) -> picker::Items {
        self.fields()
            .into_iter()
            .map(|field| {
                let (value, style) = self.shown(field);
                let problem = problems
                    .iter()
                    .find(|problem| problem.field == field)
                    .map_or("", |problem| problem.text.as_str());
                Item::new(
                    [
                        picker::Cell::matched(field.key()),
                        picker::Cell::new(value, style, true),
                        picker::Cell::new(problem, CellStyle::Error, false),
                    ],
                    Target::FormField(field),
                )
            })
            .collect()
    }

    /// The value drawn for `field`: dim when it is the default.
    fn shown(&self, field: ConnectionField) -> (String, CellStyle) {
        let values = &self.values;
        let yes_no = |on: bool| if on { "yes" } else { "no" };
        let dim = |text: &str| (text.to_owned(), CellStyle::Dim);
        let socket = values.engine == FormEngine::Mysql && !values.socket.is_empty();
        match field {
            ConnectionField::Engine => (values.engine.name().to_owned(), CellStyle::Normal),
            ConnectionField::Tls => values.tls.map_or_else(
                || dim("verify; prefer for this machine"),
                |tls| (tls.name().to_owned(), CellStyle::Normal),
            ),
            ConnectionField::Password => {
                let mut text = if values.keyring {
                    "keep in the keyring".to_owned()
                } else {
                    "ask".to_owned()
                };
                let kept = self.kept.filter(|_| values.keyring && self.initial.keyring);
                match (&values.password, kept) {
                    (Some(_), _) => text.push_str("; given"),
                    (None, Some(true)) => text.push_str("; one is kept"),
                    (None, Some(false)) => text.push_str("; none is kept"),
                    (None, None) => {}
                }
                (text, CellStyle::Normal)
            }
            ConnectionField::DockerPassword => {
                if values.docker_password {
                    dim("read from the container's variables")
                } else {
                    ("not read".to_owned(), CellStyle::Normal)
                }
            }
            ConnectionField::ReadOnly => (yes_no(values.read_only).to_owned(), CellStyle::Normal),
            ConnectionField::Commit => match values.commit {
                CommitMode::Manual => ("manual".to_owned(), CellStyle::Normal),
                CommitMode::Auto => ("auto".to_owned(), CellStyle::Normal),
            },
            ConnectionField::Color => match ConnectionColor::parse(&values.color) {
                _ if values.color.is_empty() => dim("none"),
                Ok(color) => {
                    let [red, green, blue, _] = color.rgb.0;
                    (
                        format!("█ {}", super::one_line(&values.color)),
                        CellStyle::Swatch([red, green, blue]),
                    )
                }
                Err(_) => (super::one_line(&values.color), CellStyle::Normal),
            },
            _ => {
                let text = values.text(field).map_or("", String::as_str);
                if !text.is_empty() {
                    return (super::one_line(text), CellStyle::Normal);
                }
                let default = match field {
                    ConnectionField::Port if socket => "",
                    ConnectionField::Port => {
                        let port = values.engine.server().map_or(0, Engine::default_port);
                        if values.in_docker() {
                            return dim(&format!("{port} in the container"));
                        }
                        return dim(&port.to_string());
                    }
                    ConnectionField::Socket if values.engine == FormEngine::Mysql => "none",
                    ConnectionField::Host if values.in_docker() => "the container",
                    ConnectionField::Host if !values.ssh.is_empty() => querion_config::SSH_HOST,
                    ConnectionField::DockerContext => "docker's own",
                    ConnectionField::Ssh => "none, this machine",
                    ConnectionField::Database => "the user's name",
                    ConnectionField::Ca => "the system's",
                    ConnectionField::Docker
                    | ConnectionField::Compose
                    | ConnectionField::ClientCert
                    | ConnectionField::ClientKey => "none",
                    _ => "",
                };
                dim(default)
            }
        }
    }
}

/// What is wrong with a field's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Problem {
    pub(crate) field: ConnectionField,
    pub(crate) text: String,
}

/// `path` as a connection's file: one not absolute nor under the home
/// is taken in `root`.
fn in_root(path: &str, root: Option<&str>) -> String {
    match root {
        Some(root) if !path.starts_with('/') && !path.starts_with("~/") => {
            let relative = path.trim_start_matches("./");
            format!("{}/{relative}", root.trim_end_matches('/'))
        }
        _ => path.to_owned(),
    }
}

/// The first name of `base`, `base-2`, `base-3`, … that no connection of
/// `databases` has, made a name: what a name may not hold becomes `-`.
pub(crate) fn free_name(base: &str, databases: &Databases) -> String {
    let mut name: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = name.trim_start_matches(['.', '-']).len();
    name.drain(..name.len() - trimmed);
    name.truncate(56);
    if name.is_empty() {
        name.push_str("db");
    }
    if databases.get(&name).is_none() {
        return name;
    }
    (2..=databases.iter().count() + 2)
        .map(|n| format!("{name}-{n}"))
        .find(|candidate| databases.get(candidate).is_none())
        .unwrap_or(name)
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
