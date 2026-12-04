//! What Querion asks the `docker` command and reads from its answers, and
//! the ways into a container that follow from them. No process runs
//! here; the templates keep every answer to what is needed, so no
//! environment variable is printed that was not asked for.

use std::collections::BTreeMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::Deserialize;

/// The labels compose puts on the containers it makes.
pub const PROJECT_LABEL: &str = "com.docker.compose.project";
pub const SERVICE_LABEL: &str = "com.docker.compose.service";
pub const ONEOFF_LABEL: &str = "com.docker.compose.oneoff";
pub const WORKING_DIR_LABEL: &str = "com.docker.compose.project.working_dir";

/// Bytes a `_FILE` password has at most.
pub const SECRET_FILE_LIMIT: usize = 4096;

const NOT_A_DOCKER_NAME: &str =
    "a docker name has A-Z, a-z, 0-9, _, . and -, and starts with a letter or digit";

/// Whether `name` can be a container's, project's, service's or context's
/// name; such a name is never read as an option.
#[must_use]
pub fn is_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// Why `name` is not one, quoted.
#[must_use]
pub fn name_problem(name: &str) -> Option<String> {
    (!is_name(name)).then(|| format!("{name:?}: {NOT_A_DOCKER_NAME}"))
}

/// The container a connection is in.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Container {
    /// A container's name or id.
    Name(String),
    /// The container compose runs for `service` of `project`.
    Compose { project: String, service: String },
}

impl Container {
    /// `project/service` as `compose` takes it.
    ///
    /// # Errors
    ///
    /// Why it is not one.
    pub fn compose(text: &str) -> Result<Self, String> {
        let Some((project, service)) = text.split_once('/') else {
            return Err(format!("{text:?} is not project/service"));
        };
        for name in [project, service] {
            if let Some(problem) = name_problem(name) {
                return Err(problem);
            }
        }
        Ok(Self::Compose {
            project: project.to_owned(),
            service: service.to_owned(),
        })
    }

    /// The name the server is known by: the service, else the container.
    #[must_use]
    pub fn host(&self) -> &str {
        match self {
            Self::Name(name) => name,
            Self::Compose { service, .. } => service,
        }
    }
}

impl fmt::Display for Container {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => f.write_str(name),
            Self::Compose { project, service } => write!(f, "{project}/{service}"),
        }
    }
}

/// How a connection reaches its container.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Docker {
    pub container: Container,
    /// `None` for the docker command's own.
    pub context: Option<String>,
    /// Whether the container's variables give the password.
    pub password: bool,
}

/// `docker inspect --type container`'s template: what the lookup needs,
/// no variable. `Health` is read by `index`: docker's templates fail on a
/// missing key, and a container without a health check has none.
pub const INSPECT_FORMAT: &str = concat!(
    "{\"Id\":{{json .Id}},\"Name\":{{json .Name}},",
    "\"Status\":{{json .State.Status}},\"Pid\":{{json .State.Pid}},",
    "\"Health\":{{with index .State \"Health\"}}{{json .Status}}{{else}}\"\"{{end}},",
    "\"NetworkMode\":{{json .HostConfig.NetworkMode}},",
    "\"Networks\":{{json .NetworkSettings.Networks}},",
    "\"Ports\":{{json .NetworkSettings.Ports}},",
    "\"Labels\":{{json .Config.Labels}},\"Image\":{{json .Config.Image}}}"
);

/// `docker ps -a --no-trunc`'s template for a compose service's
/// containers, one line each.
pub const PS_FORMAT: &str = concat!(
    "{\"Id\":{{json .ID}},\"State\":{{json .State}},",
    "\"Oneoff\":{{json (.Label \"com.docker.compose.oneoff\")}}}"
);

/// `docker ps --no-trunc`'s template for the picker, one line each.
pub const LIST_FORMAT: &str = concat!(
    "{\"Id\":{{json .ID}},\"Names\":{{json .Names}},\"Image\":{{json .Image}},",
    "\"Ports\":{{json .Ports}},\"Status\":{{json .Status}},",
    "\"Project\":{{json (.Label \"com.docker.compose.project\")}},",
    "\"Service\":{{json (.Label \"com.docker.compose.service\")}},",
    "\"WorkingDir\":{{json (.Label \"com.docker.compose.project.working_dir\")}}}"
);

/// `docker network inspect`'s template, one line per network.
pub const NETWORK_FORMAT: &str = concat!(
    "{\"Id\":{{json .Id}},\"Driver\":{{json .Driver}},",
    "\"Bridge\":{{json (index .Options \"com.docker.network.bridge.name\")}}}"
);

/// `docker context inspect`'s template.
pub const CONTEXT_FORMAT: &str = concat!(
    "{\"Name\":{{json .Name}},\"Host\":{{json .Endpoints.docker.Host}},",
    "\"Tls\":{{if .TLSMaterial}}true{{else}}false{{end}}}"
);

/// `docker info`'s template: whether the daemon runs rootless.
pub const INFO_FORMAT: &str = "{{json .SecurityOptions}}";

/// The variables of the official images that name a user or database,
/// read for a connection from the picker.
pub const ACCOUNT_VARIABLES: [&str; 6] = [
    "POSTGRES_USER",
    "POSTGRES_DB",
    "MYSQL_USER",
    "MYSQL_DATABASE",
    "MARIADB_USER",
    "MARIADB_DATABASE",
];

/// The variables that hold a password, with the user each is for, in
/// the order they are looked at; each may also be given as `<name>_FILE`.
const PASSWORDS: [(&str, Password); 5] = [
    (
        "POSTGRES_PASSWORD",
        Password::Named("POSTGRES_USER", "postgres"),
    ),
    ("MYSQL_PASSWORD", Password::Named("MYSQL_USER", "")),
    ("MARIADB_PASSWORD", Password::Named("MARIADB_USER", "")),
    ("MYSQL_ROOT_PASSWORD", Password::Root),
    ("MARIADB_ROOT_PASSWORD", Password::Root),
];

#[derive(Debug, Clone, Copy)]
enum Password {
    /// The user in this variable, else this default; an empty default
    /// is no user.
    Named(&'static str, &'static str),
    Root,
}

/// A template that prints the variables named in `values` whole and
/// those in `names` by name only, each on a line as JSON.
#[must_use]
pub fn variables_format(values: &[&str], names: &[&str]) -> String {
    let test = |list: &[&str]| {
        let tests: Vec<String> = list
            .iter()
            .map(|name| format!("(eq (index (split . \"=\") 0) \"{name}\")"))
            .collect();
        match tests.len() {
            0 => "false".to_owned(),
            1 => tests[0].clone(),
            _ => format!("(or {})", tests.join(" ")),
        }
    };
    format!(
        "{{{{range .Config.Env}}}}{{{{if {}}}}}{{{{json .}}}}{{{{println}}}}{{{{else if {}}}}}{{{{json (index (split . \"=\") 0)}}}}{{{{println}}}}{{{{end}}}}{{{{end}}}}",
        test(values),
        test(names)
    )
}

/// A template that prints the one variable `name` whole, unquoted.
#[must_use]
pub fn variable_format(name: &str) -> String {
    format!(
        "{{{{range .Config.Env}}}}{{{{if eq (index (split . \"=\") 0) \"{name}\"}}}}{{{{.}}}}{{{{end}}}}{{{{end}}}}"
    )
}

/// What `variables_format` printed: the values by name, and the names
/// printed alone with `None`.
#[must_use]
pub fn parse_variables(text: &str) -> BTreeMap<String, Option<String>> {
    let mut found = BTreeMap::new();
    for line in text.lines() {
        let Ok(entry) = serde_json::from_str::<String>(line) else {
            continue;
        };
        match entry.split_once('=') {
            Some((name, value)) => found.insert(name.to_owned(), Some(value.to_owned())),
            None => found.insert(entry, None),
        };
    }
    found
}

/// The value `variable_format` printed for `name`: the line `name=value`
/// with docker's line break dropped.
#[must_use]
pub fn variable_value<'a>(printed: &'a [u8], name: &str) -> Option<&'a [u8]> {
    let printed = printed.strip_suffix(b"\n").unwrap_or(printed);
    printed
        .strip_prefix(name.as_bytes())
        .and_then(|rest| rest.strip_prefix(b"="))
}

/// Where the container's password for `user` is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasswordSource {
    /// In this variable.
    Variable(String),
    /// In the file this variable names.
    File(String),
}

/// The variables that may hold the password and those that name users,
/// to be read with `variables_format`.
#[must_use]
pub fn password_variables(engine: crate::Engine) -> (Vec<&'static str>, Vec<String>) {
    let users = match engine {
        crate::Engine::Postgres => vec!["POSTGRES_USER"],
        crate::Engine::Mysql => vec!["MYSQL_USER", "MARIADB_USER"],
    };
    let mut names = Vec::new();
    for (name, _) in PASSWORDS.iter().filter(|(name, _)| is_of(engine, name)) {
        names.push((*name).to_owned());
        names.push(format!("{name}_FILE"));
    }
    (users, names)
}

fn is_of(engine: crate::Engine, name: &str) -> bool {
    match engine {
        crate::Engine::Postgres => name.starts_with("POSTGRES_"),
        crate::Engine::Mysql => name.starts_with("MYSQL_") || name.starts_with("MARIADB_"),
    }
}

/// The source of `user`'s password among `variables`, as read with
/// `password_variables`: only one made for that user.
#[must_use]
pub fn password_source(
    engine: crate::Engine,
    user: &str,
    variables: &BTreeMap<String, Option<String>>,
) -> Option<PasswordSource> {
    PASSWORDS
        .iter()
        .filter(|(name, _)| is_of(engine, name))
        .find_map(|(name, password)| {
            let for_user = match password {
                Password::Root => "root".to_owned(),
                Password::Named(variable, default) => variables
                    .get(*variable)
                    .and_then(Clone::clone)
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| (*default).to_owned()),
            };
            if for_user.is_empty() || for_user != user {
                return None;
            }
            let file = format!("{name}_FILE");
            if variables.contains_key(*name) {
                Some(PasswordSource::Variable((*name).to_owned()))
            } else if variables.contains_key(&file) {
                Some(PasswordSource::File(file))
            } else {
                None
            }
        })
}

/// A `_FILE` variable's path, refused unless absolute and plain.
///
/// # Errors
///
/// Why it is not used.
pub fn secret_path(path: &str) -> Result<&str, String> {
    if !path.starts_with('/') {
        return Err(format!("{path:?} is not an absolute path"));
    }
    if path.chars().any(char::is_control) {
        return Err("the path has a control character".to_owned());
    }
    Ok(path)
}

/// The password in a `_FILE`'s bytes: one final line break dropped.
///
/// # Errors
///
/// The file is over `SECRET_FILE_LIMIT`.
pub fn secret_of_file(bytes: &[u8]) -> Result<&[u8], String> {
    if bytes.len() > SECRET_FILE_LIMIT {
        return Err(format!("it is over {SECRET_FILE_LIMIT} bytes"));
    }
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    Ok(bytes.strip_suffix(b"\r").unwrap_or(bytes))
}

/// A container as `INSPECT_FORMAT` gives it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Inspected {
    pub id: String,
    pub name: String,
    pub status: String,
    pub pid: i64,
    pub health: String,
    pub network_mode: String,
    #[serde(default, deserialize_with = "null_map")]
    pub networks: BTreeMap<String, Endpoint>,
    #[serde(default, deserialize_with = "null_map")]
    pub ports: BTreeMap<String, Option<Vec<Binding>>>,
    #[serde(default, deserialize_with = "null_map")]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub image: String,
}

/// A network the container is on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct Endpoint {
    #[serde(rename = "NetworkID")]
    pub network_id: String,
    #[serde(rename = "IPAddress")]
    pub ip_address: String,
    #[serde(rename = "GlobalIPv6Address")]
    pub global_ipv6_address: String,
}

/// Where a container's port is published.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Binding {
    #[serde(default)]
    pub host_ip: String,
    #[serde(default)]
    pub host_port: String,
}

fn null_map<'de, D, K, V>(deserializer: D) -> Result<BTreeMap<K, V>, D::Error>
where
    D: serde::Deserializer<'de>,
    K: Deserialize<'de> + Ord,
    V: Deserialize<'de>,
{
    Ok(Option::<BTreeMap<K, V>>::deserialize(deserializer)?.unwrap_or_default())
}

/// The first line docker printed that is not empty.
fn first_line(text: &str) -> &str {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
}

/// What `INSPECT_FORMAT` printed.
///
/// # Errors
///
/// It is not that.
pub fn parse_inspect(text: &str) -> Result<Inspected, String> {
    serde_json::from_str(first_line(text)).map_err(|err| format!("docker inspect: {err}"))
}

/// A container of a compose service as `PS_FORMAT` gives it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Listed {
    pub id: String,
    pub state: String,
    #[serde(default)]
    pub oneoff: String,
}

/// The lines of `PS_FORMAT`; lines that are not one are skipped.
#[must_use]
pub fn parse_ps(text: &str) -> Vec<Listed> {
    text.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// Why a container cannot be connected to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Id(String),
    None,
    Many(usize),
}

/// The container of a compose service among `listed`: not one of
/// `compose run`, a running one before stopped ones.
#[must_use]
pub fn pick_service(listed: &[Listed]) -> Pick {
    let service: Vec<&Listed> = listed
        .iter()
        .filter(|one| !one.oneoff.eq_ignore_ascii_case("true"))
        .collect();
    let running: Vec<&Listed> = service
        .iter()
        .copied()
        .filter(|one| one.state == "running")
        .collect();
    match (running.as_slice(), service.as_slice()) {
        ([one], _) | ([], [one]) => Pick::Id(one.id.clone()),
        ([], []) => Pick::None,
        ([], many) | (many, _) => Pick::Many(many.len()),
    }
}

/// Why `inspected` cannot be connected to, as said after `<name>: `.
#[must_use]
pub fn not_running(inspected: &Inspected, shown: &str) -> Option<String> {
    match inspected.status.as_str() {
        "running" => None,
        "paused" => Some(format!("container {shown} is paused")),
        "restarting" => Some(format!("container {shown} is restarting")),
        _ => Some(format!("container {shown} is not running")),
    }
}

/// A network as `NETWORK_FORMAT` gives it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Network {
    pub id: String,
    pub driver: String,
    #[serde(default)]
    pub bridge: String,
}

impl Network {
    /// The interface of a bridge network on the daemon's machine.
    #[must_use]
    pub fn interface(&self) -> Option<String> {
        if self.driver != "bridge" {
            return None;
        }
        if !self.bridge.is_empty() && self.bridge != "<no value>" {
            return Some(self.bridge.clone());
        }
        let short = self.id.get(..12)?;
        Some(format!("br-{short}"))
    }
}

/// The lines of `NETWORK_FORMAT`.
#[must_use]
pub fn parse_networks(text: &str) -> Vec<Network> {
    text.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// A docker context as `CONTEXT_FORMAT` gives it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Context {
    pub name: String,
    pub host: String,
    #[serde(default)]
    pub tls: bool,
}

impl Context {
    /// Whether the daemon is reached by a socket of this machine.
    #[must_use]
    pub fn is_unix(&self) -> bool {
        self.host.starts_with("unix://")
    }

    /// Whether docker's own traffic crosses a network unencrypted.
    #[must_use]
    pub fn is_plain_network(&self, tls_env: bool) -> bool {
        self.host.starts_with("tcp://") && !self.tls && !tls_env
    }
}

/// What `CONTEXT_FORMAT` printed.
///
/// # Errors
///
/// It is not that.
pub fn parse_context(text: &str) -> Result<Context, String> {
    serde_json::from_str(first_line(text)).map_err(|err| format!("docker context inspect: {err}"))
}

/// Whether `INFO_FORMAT`'s answer names a rootless daemon.
#[must_use]
pub fn is_rootless(text: &str) -> bool {
    serde_json::from_str::<Option<Vec<String>>>(first_line(text))
        .ok()
        .flatten()
        .unwrap_or_default()
        .iter()
        .any(|option| option.split(',').any(|part| part == "name=rootless"))
}

/// Whether a `/proc/<pid>/cgroup` names the container `id`, full.
#[must_use]
pub fn cgroup_names(cgroup: &str, id: &str) -> bool {
    id.len() == 64
        && id.bytes().all(|byte| byte.is_ascii_hexdigit())
        && cgroup.lines().any(|line| line.contains(id))
}

/// What is known of the daemon and the container that decides the ways
/// in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts<'a> {
    pub inspected: &'a Inspected,
    /// The container's port the server listens on.
    pub port: u16,
    /// The daemon runs on the machine the connection starts from, proved
    /// by the container's id in its `/proc`.
    pub local: bool,
    pub rootless: bool,
    /// The interfaces of `inspected`'s networks that exist on that
    /// machine, by network id.
    pub interfaces: &'a BTreeMap<String, bool>,
}

/// One way into the container, tried in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    /// The port on loopback: host networking.
    Loopback(u16),
    /// The container's address on a bridge network.
    Address(IpAddr, u16),
    /// The port as published.
    Published(IpAddr, u16),
    /// `docker exec` to the port inside.
    Relay(u16),
}

impl Way {
    /// As logged.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Loopback(port) => format!("host network, port {port}"),
            Self::Address(ip, port) => format!("container address {ip}, port {port}"),
            Self::Published(ip, port) => format!("published port {ip}, port {port}"),
            Self::Relay(port) => format!("docker exec relay to port {port}"),
        }
    }

    /// The address and port, for the ways that have one.
    #[must_use]
    pub const fn address(&self) -> Option<(IpAddr, u16)> {
        match *self {
            Self::Loopback(port) => Some((IpAddr::V4(Ipv4Addr::LOCALHOST), port)),
            Self::Address(ip, port) | Self::Published(ip, port) => Some((ip, port)),
            Self::Relay(_) => None,
        }
    }
}

/// The ways into the container, the relay last.
#[must_use]
pub fn ways(facts: &Facts<'_>) -> Vec<Way> {
    let inspected = facts.inspected;
    let port = facts.port;
    let mut ways = Vec::new();
    if facts.local {
        if inspected.network_mode == "host" {
            ways.push(Way::Loopback(port));
        }
        if !facts.rootless {
            let networks = inspected.networks.values().filter(|endpoint| {
                facts
                    .interfaces
                    .get(&endpoint.network_id)
                    .copied()
                    .unwrap_or(false)
            });
            let mut v4 = Vec::new();
            let mut v6 = Vec::new();
            for endpoint in networks {
                if let Ok(ip) = endpoint.ip_address.parse::<Ipv4Addr>() {
                    v4.push(Way::Address(IpAddr::V4(ip), port));
                }
                if let Ok(ip) = endpoint.global_ipv6_address.parse::<Ipv6Addr>() {
                    v6.push(Way::Address(IpAddr::V6(ip), port));
                }
            }
            ways.extend(v4);
            ways.extend(v6);
        }
        for binding in published(inspected, port) {
            if !ways.contains(&binding) {
                ways.push(binding);
            }
        }
    }
    ways.push(Way::Relay(port));
    ways
}

/// Where `port` of the container is published: `0.0.0.0` and `::`
/// through loopback.
fn published(inspected: &Inspected, port: u16) -> Vec<Way> {
    let Some(Some(bindings)) = inspected.ports.get(&format!("{port}/tcp")) else {
        return Vec::new();
    };
    let mut ways = Vec::new();
    for binding in bindings {
        let Ok(host_port) = binding.host_port.parse::<u16>() else {
            continue;
        };
        let ip = binding
            .host_ip
            .trim_start_matches('[')
            .trim_end_matches(']');
        let ip = match ip {
            "" | "0.0.0.0" => IpAddr::V4(Ipv4Addr::LOCALHOST),
            "::" => IpAddr::V6(Ipv6Addr::LOCALHOST),
            other => match other.parse() {
                Ok(ip) => ip,
                Err(_) => continue,
            },
        };
        let way = Way::Published(ip, host_port);
        if !ways.contains(&way) {
            ways.push(way);
        }
    }
    ways
}

/// A running container as `LIST_FORMAT` gives it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Running {
    pub id: String,
    pub names: String,
    pub image: String,
    #[serde(default)]
    pub ports: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub working_dir: String,
}

impl Running {
    /// Its first name.
    #[must_use]
    pub fn name(&self) -> &str {
        self.names.split(',').next().unwrap_or(&self.names)
    }

    /// The engine of its database: by image, else by a port of the
    /// container.
    #[must_use]
    pub fn engine(&self) -> Option<crate::Engine> {
        image_engine(&self.image).or_else(|| {
            let has = |port: u16| {
                self.ports
                    .split(',')
                    .any(|part| part.trim().ends_with(&format!("{port}/tcp")))
            };
            if has(crate::Engine::Postgres.default_port()) {
                Some(crate::Engine::Postgres)
            } else if has(crate::Engine::Mysql.default_port()) {
                Some(crate::Engine::Mysql)
            } else {
                None
            }
        })
    }

    /// Its health as `ps` says it, empty without a check.
    #[must_use]
    pub fn health(&self) -> &str {
        let Some(start) = self.status.rfind('(') else {
            return "";
        };
        let inner = self.status[start + 1..].trim_end_matches(')');
        inner.strip_prefix("health: ").unwrap_or(inner)
    }

    /// The container as a connection names it: by compose service when
    /// it has the labels.
    #[must_use]
    pub fn container(&self) -> Container {
        if is_name(&self.project) && is_name(&self.service) {
            Container::Compose {
                project: self.project.clone(),
                service: self.service.clone(),
            }
        } else {
            Container::Name(self.name().to_owned())
        }
    }
}

/// The engine an image is of, by its repository's last part.
#[must_use]
pub fn image_engine(image: &str) -> Option<crate::Engine> {
    let path = image.split('@').next().unwrap_or(image);
    let last = path.rsplit('/').next().unwrap_or(path);
    let repository = last.split(':').next().unwrap_or(last);
    let repository = repository.to_ascii_lowercase();
    if ["postgres", "postgis", "timescaledb", "pgvector"]
        .iter()
        .any(|name| repository.starts_with(name))
    {
        Some(crate::Engine::Postgres)
    } else if ["mysql", "mariadb", "percona"]
        .iter()
        .any(|name| repository.starts_with(name))
    {
        Some(crate::Engine::Mysql)
    } else {
        None
    }
}

/// The lines of `LIST_FORMAT`.
#[must_use]
pub fn parse_list(text: &str) -> Vec<Running> {
    text.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// The user and database a picked container's variables name for
/// `engine`.
#[must_use]
pub fn account(
    engine: crate::Engine,
    variables: &BTreeMap<String, Option<String>>,
) -> (Option<String>, Option<String>) {
    let value = |name: &str| {
        variables
            .get(name)
            .and_then(Clone::clone)
            .filter(|value| !value.is_empty())
    };
    match engine {
        crate::Engine::Postgres => (
            Some(value("POSTGRES_USER").unwrap_or_else(|| "postgres".to_owned())),
            value("POSTGRES_DB"),
        ),
        crate::Engine::Mysql => (
            value("MYSQL_USER").or_else(|| value("MARIADB_USER")),
            value("MYSQL_DATABASE").or_else(|| value("MARIADB_DATABASE")),
        ),
    }
}

#[cfg(test)]
#[path = "docker_tests.rs"]
mod tests;
