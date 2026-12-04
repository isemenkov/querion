//! Where a session's password comes from: the engine's password file,
//! the keyring, else Querion asks for it.

pub(crate) mod keyring;
mod my_cnf;
mod pgpass;

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use querion_db_protocol::{Answer, Error, KeyringDocker, KeyringItem};
use zeroize::Zeroizing;

use crate::session::{Asked, Mailbox};
use keyring::Failure;

/// How often a password is asked for in one open.
const PROMPTS: usize = 3;
/// Bytes a password file has at most.
const FILE_LIMIT: u64 = 1024 * 1024;
/// Where libpq builds look for a server's socket.
const PG_SOCKET_DIRS: [&str; 3] = ["/run/postgresql", "/var/run/postgresql", "/tmp"];

/// A password: its `Debug` says nothing of it and its bytes are wiped
/// when dropped.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Password(Zeroizing<Vec<u8>>);

impl Password {
    /// Room for `capacity` bytes; `push` goes no further, as growing would
    /// leave a copy.
    fn with_capacity(capacity: usize) -> Self {
        Self(Zeroizing::new(Vec::with_capacity(capacity)))
    }

    fn push(&mut self, byte: u8) {
        debug_assert!(self.0.len() < self.0.capacity());
        self.0.push(byte);
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.0
    }

    fn is_set(&self) -> bool {
        !self.0.is_empty()
    }

    #[cfg(test)]
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0).into_owned()
    }
}

impl From<Zeroizing<Vec<u8>>> for Password {
    fn from(bytes: Zeroizing<Vec<u8>>) -> Self {
        Self(bytes)
    }
}

impl From<Answer> for Password {
    fn from(answer: Answer) -> Self {
        Self(answer.into_bytes())
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(..)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Engine {
    Postgres,
    Mysql,
}

impl Engine {
    const fn name(self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::Mysql => "mysql",
        }
    }
}

/// What a password is for.
#[derive(Debug, Clone)]
pub(crate) struct Account {
    /// The connection's.
    pub(crate) name: String,
    pub(crate) engine: Engine,
    /// A name, an address or the directory of a socket.
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) user: String,
    pub(crate) database: String,
    /// The ssh host `host` is seen from.
    pub(crate) ssh: Option<String>,
    /// Whether the keyring is looked in and offered.
    pub(crate) keyring: bool,
    /// The container the server runs in.
    pub(crate) docker: Option<Container>,
}

/// A server's container, as its connection names it.
#[derive(Debug, Clone)]
pub(crate) struct Container {
    /// The container or `project/service`.
    pub(crate) name: String,
    pub(crate) context: Option<String>,
    /// Whether its variables are asked for the password.
    pub(crate) password: bool,
}

impl Container {
    pub(crate) fn of(docker: Option<&querion_db_protocol::Docker>) -> Option<Self> {
        docker.map(|docker| Self {
            name: docker.container.clone(),
            context: docker.context.clone(),
            password: docker.password,
        })
    }
}

impl Account {
    /// A container's item has no host: its address changes, and a
    /// server elsewhere of the same name is another one.
    fn item(&self) -> KeyringItem {
        let (host, docker) = match &self.docker {
            Some(container) => (
                String::new(),
                Some(Box::new(KeyringDocker {
                    container: container.name.clone(),
                    context: container.context.clone().unwrap_or_default(),
                })),
            ),
            None => (self.host.clone(), None),
        };
        KeyringItem {
            label: format!("Querion: {}", self.name),
            engine: self.engine.name().to_owned(),
            host,
            port: self.port.to_string(),
            user: self.user.clone(),
            ssh: self.ssh.clone().unwrap_or_default(),
            docker,
        }
    }

    /// Whether `host` is the machine it is seen from.
    pub(crate) fn is_loopback(&self) -> bool {
        if self.docker.is_some() {
            return false;
        }
        let host = self.host.trim_start_matches('[').trim_end_matches(']');
        host.is_empty()
            || host.starts_with(['/', '@'])
            || host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.to_canonical().is_loopback())
    }
}

/// Where the password files are.
#[derive(Debug, Clone, Default)]
pub(crate) struct Files {
    pub(crate) home: Option<PathBuf>,
    /// `$PGPASSFILE`.
    pub(crate) pgpass: Option<PathBuf>,
}

/// A password and the file it is in, as shown.
#[derive(Debug)]
struct Found {
    password: Password,
    place: String,
}

impl Files {
    pub(crate) fn from_env() -> Self {
        Self {
            home: std::env::home_dir().filter(|home| !home.as_os_str().is_empty()),
            pgpass: std::env::var_os("PGPASSFILE")
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
        }
    }

    /// The account's password in its engine's file; `notices` get why a
    /// file was not used, or should not be as it is.
    fn find(&self, account: &Account, notices: &mut Vec<String>) -> Option<Found> {
        let (path, place) = match (account.engine, &self.pgpass) {
            (Engine::Postgres, Some(path)) => (path.clone(), path.display().to_string()),
            (Engine::Postgres, None) => {
                (self.home.as_ref()?.join(".pgpass"), "~/.pgpass".to_owned())
            }
            (Engine::Mysql, _) => (self.home.as_ref()?.join(".my.cnf"), "~/.my.cnf".to_owned()),
        };
        // Its entries for localhost mean this machine's server.
        let local_name = account.docker.is_some() && account.host.eq_ignore_ascii_case("localhost");
        if account.engine == Engine::Postgres
            && ((account.ssh.is_some() && account.is_loopback()) || local_name)
        {
            return None;
        }
        let (file, mode) = match read(&path) {
            Ok(read) => read,
            Err(Unread::Missing) => return None,
            Err(Unread::Why(why)) => {
                notices.push(format!("{place} is ignored: {why}"));
                return None;
            }
        };
        let password = match account.engine {
            Engine::Postgres if mode & 0o077 != 0 => {
                notices.push(format!(
                    "{place} is ignored: group or others have access to it; chmod 600 it"
                ));
                return None;
            }
            Engine::Postgres => in_pgpass(&file, account),
            Engine::Mysql if mode & 0o002 != 0 => {
                notices.push(format!(
                    "{place} is ignored: others can write it; chmod 600 it"
                ));
                return None;
            }
            Engine::Mysql => match my_cnf::password(&file) {
                Ok(password) => {
                    if password.as_ref().is_some_and(Password::is_set) && mode & 0o077 != 0 {
                        notices.push(format!("others can read {place}; chmod 600 it"));
                    }
                    password
                }
                Err(my_cnf::BadLine(line)) => {
                    notices.push(format!("{place} is ignored: line {line} is wrong"));
                    return None;
                }
            },
        };
        password
            .filter(Password::is_set)
            .map(|password| Found { password, place })
    }
}

fn in_pgpass(file: &[u8], account: &Account) -> Option<Password> {
    let host = account.host.as_str();
    let hosts = if host.is_empty() {
        vec!["localhost"]
    } else if PG_SOCKET_DIRS.contains(&host) {
        vec!["localhost", host]
    } else {
        vec![host]
    };
    let database = if account.database.is_empty() {
        &account.user
    } else {
        &account.database
    };
    pgpass::password(
        file,
        &hosts,
        &account.port.to_string(),
        database,
        &account.user,
    )
}

#[derive(Debug)]
enum Unread {
    Missing,
    Why(String),
}

impl From<io::Error> for Unread {
    fn from(err: io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Self::Missing,
            _ => Self::Why(err.to_string()),
        }
    }
}

/// The file's bytes and mode.
fn read(path: &Path) -> Result<(Zeroizing<Vec<u8>>, u32), Unread> {
    // Opening a pipe would wait for its writer.
    if !fs::metadata(path)?.is_file() {
        return Err(Unread::Why("not a file".to_owned()));
    }
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > FILE_LIMIT {
        return Err(Unread::Why("it is over 1 MiB".to_owned()));
    }
    let len = usize::try_from(meta.len()).unwrap_or(0);
    let mut bytes = Zeroizing::new(vec![0; len]);
    let mut filled = 0;
    while filled < len {
        match file.read(&mut bytes[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err.into()),
        }
    }
    bytes.truncate(filled);
    Ok((bytes, meta.permissions().mode()))
}

/// Why an engine did not connect.
#[derive(Debug)]
pub(crate) enum Refused {
    /// The server wants a password, or another one.
    Password(Error),
    Other(Error),
}

/// A connection and the password it was opened with, kept while the
/// session lives.
#[derive(Debug)]
pub(crate) struct Opened<T> {
    pub(crate) connection: T,
    pub(crate) password: Option<Password>,
}

/// The connection, its server, its password and whether that may be
/// kept in the keyring.
type WithPassword<T> = (T, String, Option<Password>, bool);

/// How an open ended without a connection.
enum Stop {
    /// The session closes.
    Closed,
    Failed(Error),
}

struct Opening<'a, F> {
    account: &'a Account,
    files: &'a Files,
    mailbox: &'a Mailbox,
    /// What the session was opened with before.
    kept: Option<&'a Password>,
    connect: F,
    refused: Vec<Password>,
    /// Whether no password was tried.
    tried_none: bool,
    error: Option<Error>,
    notices: Vec<String>,
}

impl<T, F> Opening<'_, F>
where
    F: FnMut(Option<&Password>) -> Result<(T, String), Refused>,
{
    /// Connects with `password` unless it was refused before.
    fn attempt(&mut self, password: Option<&Password>) -> Result<Option<(T, String)>, Stop> {
        if password.is_some_and(|password| self.refused.contains(password))
            || (password.is_none() && self.tried_none)
        {
            return Ok(None);
        }
        self.tried_none |= password.is_none();
        match (self.connect)(password) {
            Ok(connected) => Ok(Some(connected)),
            Err(Refused::Other(error)) => Err(Stop::Failed(error)),
            Err(Refused::Password(error)) => {
                self.refused.extend(password.cloned());
                self.error = Some(error);
                Ok(None)
            }
        }
    }

    /// The connection, its server, its password and whether that may be
    /// kept in the keyring.
    fn open(&mut self) -> Result<(T, String, Option<Password>, bool), Stop> {
        if let Some(kept) = self.kept
            && let Some((connection, server)) = self.attempt(Some(kept))?
        {
            return Ok((connection, server, Some(kept.clone()), false));
        }
        if let Some(opened) = self.with_container_password()? {
            return Ok(opened);
        }
        if let Some(found) = self.files.find(self.account, &mut self.notices) {
            if let Some((connection, server)) = self.attempt(Some(&found.password))? {
                return Ok((connection, server, Some(found.password), false));
            }
            self.notices.push(format!(
                "the server refused the password in {}",
                found.place
            ));
        }
        let mut keyring = self.account.keyring;
        if keyring {
            match self.mailbox.find_kept(self.account.item()) {
                None => return Err(Stop::Closed),
                Some(Ok(None) | Err(Failure::Dismissed)) => {}
                Some(Ok(Some(password))) => {
                    if let Some((connection, server)) = self.attempt(Some(&password))? {
                        return Ok((connection, server, Some(password), false));
                    }
                    self.notices
                        .push("the server refused the password in the keyring".to_owned());
                }
                Some(Err(failure)) => {
                    keyring = failure != Failure::NoService;
                    self.notices.extend(self.mailbox.keyring().say(&failure));
                }
            }
        }
        // The server may want none.
        if self.refused.is_empty()
            && let Some((connection, server)) = self.attempt(None)?
        {
            return Ok((connection, server, None, false));
        }
        for _ in 0..PROMPTS {
            let again = if self.refused.is_empty() {
                ""
            } else {
                "refused; "
            };
            let prompt = format!(
                "{again}password for {}@{}: ",
                self.account.user, self.account.name
            );
            let password = match self.mailbox.ask(prompt) {
                Asked::Answer(password) => password,
                Asked::Refused => return Err(Stop::Failed(Error::new("cancelled"))),
                Asked::Closed => return Err(Stop::Closed),
            };
            if let Some((connection, server)) = self.attempt(Some(&password))? {
                return Ok((connection, server, Some(password), keyring));
            }
        }
        Err(Stop::Failed(self.error.take().unwrap_or_default()))
    }

    /// Without a password first, as the container's is read only when
    /// the server wants one; then that one.
    fn with_container_password(&mut self) -> Result<Option<WithPassword<T>>, Stop> {
        if !self
            .account
            .docker
            .as_ref()
            .is_some_and(|container| container.password)
        {
            return Ok(None);
        }
        if let Some((connection, server)) = self.attempt(None)? {
            return Ok(Some((connection, server, None, false)));
        }
        let password = match self.mailbox.container_password(&self.account.user) {
            Asked::Answer(password) if password.is_set() => password,
            Asked::Answer(_) | Asked::Refused => return Ok(None),
            Asked::Closed => return Err(Stop::Closed),
        };
        if let Some((connection, server)) = self.attempt(Some(&password))? {
            return Ok(Some((connection, server, Some(password), false)));
        }
        self.notices
            .push("the server refused the container's password".to_owned());
        Ok(None)
    }
}

/// Opens a session's connection with `connect`, which is given the
/// passwords found one after another and gives the connection and the
/// server's name. Querion is told how it went; `None` ends the session.
pub(crate) fn open<T>(
    account: &Account,
    files: &Files,
    mailbox: &Mailbox,
    connect: impl FnMut(Option<&Password>) -> Result<(T, String), Refused>,
) -> Option<Opened<T>> {
    match find(account, files, mailbox, None, connect) {
        Ok(opened) => Some(opened),
        Err(Stop::Closed) => None,
        Err(Stop::Failed(error)) => {
            mailbox.not_opened(error);
            None
        }
    }
}

/// As `open`, for a session that was open with the password `kept`, which
/// is tried first. `None` when the session closes meanwhile.
///
/// # Errors
///
/// Why it is not open again, which Querion is not told.
pub(crate) fn reopen<T>(
    account: &Account,
    files: &Files,
    mailbox: &Mailbox,
    kept: Option<&Password>,
    connect: impl FnMut(Option<&Password>) -> Result<(T, String), Refused>,
) -> Result<Option<Opened<T>>, Error> {
    match find(account, files, mailbox, kept, connect) {
        Ok(opened) => Ok(Some(opened)),
        Err(Stop::Closed) => Ok(None),
        Err(Stop::Failed(error)) => Err(error),
    }
}

fn find<T>(
    account: &Account,
    files: &Files,
    mailbox: &Mailbox,
    kept: Option<&Password>,
    connect: impl FnMut(Option<&Password>) -> Result<(T, String), Refused>,
) -> Result<Opened<T>, Stop> {
    let mut opening = Opening {
        account,
        files,
        mailbox,
        kept,
        connect,
        refused: Vec::new(),
        tried_none: false,
        error: None,
        notices: Vec::new(),
    };
    let opened = opening.open();
    let notices = opening.notices.join("; ");
    match opened {
        Ok((connection, server, password, keep)) => {
            mailbox.opened(server);
            if !notices.is_empty() {
                mailbox.notice(notices);
            }
            if let (true, Some(password)) = (keep, &password) {
                mailbox.offer_to_keep(account.item(), password.clone());
            }
            Ok(Opened {
                connection,
                password,
            })
        }
        Err(Stop::Failed(mut error)) => {
            if !notices.is_empty() {
                error.hint.get_or_insert(notices);
            }
            Err(Stop::Failed(error))
        }
        Err(Stop::Closed) => Err(Stop::Closed),
    }
}

#[cfg(test)]
mod tests;
