//! Connection URLs as libpq, MySQL and the frameworks write them, read
//! into the values of a connection.

use std::fmt;

use zeroize::Zeroizing;

use super::TlsMode;

/// The engine a URL or `.env` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillEngine {
    Postgres,
    Mysql,
    Sqlite,
}

/// Values read from a URL or `.env`; `None` where it says nothing.
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Fill {
    pub engine: Option<FillEngine>,
    pub host: Option<String>,
    /// MySQL's socket file.
    pub socket: Option<String>,
    pub port: Option<String>,
    pub user: Option<String>,
    pub database: Option<String>,
    /// A SQLite file as written, relative to the project when not
    /// absolute.
    pub path: Option<String>,
    pub tls: Option<TlsMode>,
    pub password: Option<Zeroizing<String>>,
    /// What was not taken, or taken differently, to be said.
    pub notes: Vec<String>,
}

impl fmt::Debug for Fill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fill")
            .field("engine", &self.engine)
            .field("host", &self.host)
            .field("socket", &self.socket)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("database", &self.database)
            .field("path", &self.path)
            .field("tls", &self.tls)
            .field("password", &self.password.as_ref().map(|_| ".."))
            .field("notes", &self.notes)
            .finish()
    }
}

/// Bytes a URL has at most.
const URL_MAX: usize = 64 * 1024;

/// Reads a connection URL: `postgres`, `postgresql`, `mysql`, `mariadb`
/// and `sqlite`. The user information ends at the last `@`, so a
/// password may hold `#`, `/` and `@` unescaped.
///
/// # Errors
///
/// What makes it no connection URL, without its text.
pub fn parse_url(url: &str) -> Result<Fill, String> {
    let url = url.trim();
    if url.len() > URL_MAX {
        return Err("the URL is over 64 KiB".to_owned());
    }
    let Some((scheme, rest)) = url.split_once(':') else {
        return Err("not a URL: it has no scheme".to_owned());
    };
    let engine = match scheme.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" => FillEngine::Postgres,
        "mysql" | "mariadb" | "mysql2" => FillEngine::Mysql,
        "sqlite" | "sqlite3" => return sqlite(rest),
        _ => {
            return Err(
                "the URL's scheme is not taken; postgres, mysql, mariadb and sqlite are".to_owned(),
            );
        }
    };
    let Some(rest) = rest.strip_prefix("//") else {
        return Err("not a URL: its scheme is not followed by //".to_owned());
    };
    let mut fill = Fill {
        engine: Some(engine),
        ..Fill::default()
    };
    let (userinfo, rest) = match rest.rfind('@') {
        Some(at) => (Some(&rest[..at]), &rest[at + 1..]),
        None => (None, rest),
    };
    if let Some(userinfo) = userinfo {
        let (user, password) = match userinfo.split_once(':') {
            Some((user, password)) => (user, Some(password)),
            None => (userinfo, None),
        };
        fill.user = non_empty(decode(user)?);
        if let Some(password) = password {
            let password = decode_secret(password)?;
            fill.password = (!password.is_empty()).then_some(password);
        }
    }
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (hosts, rest) = rest.split_at(end);
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    hostspec(&mut fill, engine, hosts)?;
    if let Some(database) = path.strip_prefix('/') {
        fill.database = non_empty(decode(database)?);
    }
    if let Some(query) = query {
        parameters(&mut fill, engine, query)?;
    }
    Ok(fill)
}

fn sqlite(rest: &str) -> Result<Fill, String> {
    let rest = rest.split_once('?').map_or(rest, |(path, _)| path);
    let path = match rest.strip_prefix("//") {
        Some(path) if path.starts_with('/') => path,
        Some(path) => path.strip_prefix("localhost").unwrap_or(path),
        None => rest,
    };
    let path = decode(path)?;
    if path.is_empty() || path == ":memory:" {
        return Err("the URL names no SQLite file".to_owned());
    }
    Ok(Fill {
        engine: Some(FillEngine::Sqlite),
        path: Some(path),
        ..Fill::default()
    })
}

/// `host[:port]`, `[v6]:port`, or the first of several.
fn hostspec(fill: &mut Fill, engine: FillEngine, hosts: &str) -> Result<(), String> {
    let mut all = hosts.split(',');
    let first = all.next().unwrap_or_default();
    if all.next().is_some() {
        fill.notes.push("only the first host is taken".to_owned());
    }
    let (host, port) = if let Some(v6) = first.strip_prefix('[') {
        let Some((address, after)) = v6.split_once(']') else {
            return Err("an IPv6 host has no closing ]".to_owned());
        };
        let port = match after.strip_prefix(':') {
            Some(port) => Some(port),
            None if after.is_empty() => None,
            None => return Err("a host is followed by more than its port".to_owned()),
        };
        (address.to_owned(), port)
    } else {
        match first.rsplit_once(':') {
            Some((host, port)) => (decode(host)?, Some(port)),
            None => (decode(first)?, None),
        }
    };
    if let Some(port) = port.filter(|port| !port.is_empty()) {
        fill.port = Some(port_of(port)?);
    }
    set_host(fill, engine, host);
    Ok(())
}

/// A path is a socket: PostgreSQL's directory is its host, MySQL's file
/// its `socket`.
fn set_host(fill: &mut Fill, engine: FillEngine, host: String) {
    if host.is_empty() {
        return;
    }
    if host.starts_with('/') && engine == FillEngine::Mysql {
        fill.socket = Some(host);
        fill.host = None;
    } else {
        fill.host = Some(host);
    }
}

fn parameters(fill: &mut Fill, engine: FillEngine, query: &str) -> Result<(), String> {
    let mut skipped = Vec::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = decode(key)?;
        match key.as_str() {
            "sslmode" | "ssl-mode" | "ssl_mode" | "sslMode" => {
                let value = decode(value)?;
                tls(fill, &value)?;
            }
            "host" => {
                let host = decode(value)?;
                set_host(fill, engine, host);
            }
            "socket" if engine == FillEngine::Mysql => fill.socket = non_empty(decode(value)?),
            "port" => {
                fill.port = Some(port_of(&decode(value)?)?);
            }
            "user" => fill.user = non_empty(decode(value)?),
            "password" => {
                let password = decode_secret(value)?;
                fill.password = (!password.is_empty()).then_some(password);
            }
            "dbname" => fill.database = non_empty(decode(value)?),
            _ => skipped.push(printable(&key)),
        }
    }
    if !skipped.is_empty() {
        fill.notes
            .push(format!("not taken: {}", skipped.join(", ")));
    }
    Ok(())
}

/// libpq's `sslmode` and MySQL's `ssl-mode`, in either's spelling.
fn tls(fill: &mut Fill, value: &str) -> Result<(), String> {
    let mode = match value.to_ascii_lowercase().replace('_', "-").as_str() {
        "disable" | "disabled" => TlsMode::Off,
        "allow" | "prefer" | "preferred" => TlsMode::Prefer,
        "require" | "required" => TlsMode::Require,
        "verify-ca" => {
            fill.notes
                .push("verify-ca is taken as verify, which checks the name too".to_owned());
            TlsMode::Verify
        }
        "verify-full" | "verify-identity" => TlsMode::Verify,
        _ => return Err("the URL's sslmode is none Querion knows".to_owned()),
    };
    fill.tls = Some(mode);
    Ok(())
}

/// A port, said wrong without its text, which may be a password's.
fn port_of(text: &str) -> Result<String, String> {
    match text.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port.to_string()),
        _ => Err("the URL's port is not a port".to_owned()),
    }
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// The text with `%XX` decoded.
fn decode(text: &str) -> Result<String, String> {
    let bytes = decode_bytes(text)?;
    String::from_utf8(bytes).map_err(|_| "a value is not UTF-8 once decoded".to_owned())
}

/// As `decode`, every copy wiped.
fn decode_secret(text: &str) -> Result<Zeroizing<String>, String> {
    let bytes = Zeroizing::new(decode_bytes(text)?);
    match std::str::from_utf8(&bytes) {
        Ok(text) => Ok(Zeroizing::new(text.to_owned())),
        Err(_) => Err("the password is not UTF-8 once decoded".to_owned()),
    }
}

fn decode_bytes(text: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        if byte == b'%' {
            let digit = |at: usize| after.get(at).and_then(|c| char::from(*c).to_digit(16));
            let (Some(high), Some(low)) = (digit(0), digit(1)) else {
                return Err("a % is not followed by two hexadecimal digits".to_owned());
            };
            bytes.push(u8::try_from(high * 16 + low).unwrap_or(0));
            rest = &after[2..];
        } else {
            bytes.push(byte);
            rest = after;
        }
    }
    Ok(bytes)
}

/// What an error may quote of the URL: short, one line.
fn printable(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(40)
        .collect();
    text
}

#[cfg(test)]
#[path = "url_tests.rs"]
mod tests;
