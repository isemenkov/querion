use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

const SCHEME: &[u8] = b"ssh://";

/// Whether a command line argument names an `ssh://` target rather than
/// a local file.
#[must_use]
pub fn is_target(arg: &[u8]) -> bool {
    arg.starts_with(SCHEME)
}

/// Where on the host a target points.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TargetPath {
    /// Relative to the remote home; empty for the home itself.
    Home(PathBuf),
    Absolute(PathBuf),
}

impl TargetPath {
    /// The path joined to `home` when it is relative to it.
    #[must_use]
    pub fn resolve(&self, home: &Path) -> PathBuf {
        match self {
            Self::Home(rest) if rest.as_os_str().is_empty() => home.to_path_buf(),
            Self::Home(rest) => home.join(rest),
            Self::Absolute(path) => path.clone(),
        }
    }
}

/// `ssh://[user@]host[:port][/path]`: `user` and `port` override
/// `ssh_config`, `host` may be an alias of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    pub path: TargetPath,
}

/// Why an argument is not a target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetError {
    NotSsh,
    NoHost,
    BadHost(String),
    BadUser(String),
    BadPort(String),
    BadEscape,
    Nul,
}

impl fmt::Display for TargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSsh => f.write_str("a target starts with ssh://"),
            Self::NoHost => f.write_str("the target names no host"),
            Self::BadHost(host) => write!(f, "{host:?} is not a host name"),
            Self::BadUser(user) => write!(f, "{user:?} is not a user name"),
            Self::BadPort(port) => write!(f, "{port:?} is not a port"),
            Self::BadEscape => f.write_str("the target has a bad % escape"),
            Self::Nul => f.write_str("the target path holds a NUL byte"),
        }
    }
}

impl Error for TargetError {}

impl Target {
    /// Parses `ssh://…`; the user and the path are percent-decoded, `/~`
    /// and `/~/…` are relative to the remote home, no path is the home.
    ///
    /// # Errors
    ///
    /// When `text` is not a target or a part of it is malformed.
    pub fn parse(text: &[u8]) -> Result<Self, TargetError> {
        let rest = text.strip_prefix(SCHEME).ok_or(TargetError::NotSsh)?;
        let split = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
        let (authority, path) = rest.split_at(split);
        let (user, host_port) = match authority.iter().rposition(|&b| b == b'@') {
            Some(at) => (Some(parse_user(&authority[..at])?), &authority[at + 1..]),
            None => (None, authority),
        };
        let (host, port) = split_host_port(host_port)?;
        Ok(Self {
            user,
            host,
            port,
            path: parse_path(path)?,
        })
    }

    /// `ssh://[user@]host[:port]`, the part that names the connection.
    #[must_use]
    pub fn authority(&self) -> String {
        let mut out = String::from("ssh://");
        if let Some(user) = &self.user {
            out.push_str(&encode(user.as_bytes(), USER_KEEP));
            out.push('@');
        }
        if self.host.contains(':') {
            out.push('[');
            out.push_str(&self.host);
            out.push(']');
        } else {
            out.push_str(&self.host);
        }
        if let Some(port) = self.port {
            out.push(':');
            out.push_str(&port.to_string());
        }
        out
    }

    /// The same connection pointing at `path`.
    #[must_use]
    pub fn with_path(&self, path: TargetPath) -> Self {
        Self {
            path,
            ..self.clone()
        }
    }

    /// The arguments before `ssh`'s destination: `-l user`, `-p port`.
    #[must_use]
    pub fn ssh_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(user) = &self.user {
            args.push("-l".to_owned());
            args.push(user.clone());
        }
        if let Some(port) = self.port {
            args.push("-p".to_owned());
            args.push(port.to_string());
        }
        args
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.authority())?;
        match &self.path {
            TargetPath::Home(rest) if rest.as_os_str().is_empty() => Ok(()),
            TargetPath::Home(rest) => {
                write!(f, "/~/{}", encode(rest.as_os_str().as_bytes(), PATH_KEEP))
            }
            TargetPath::Absolute(path) => {
                let bytes = path.as_os_str().as_bytes();
                let encoded = encode(bytes, PATH_KEEP);
                if bytes == b"/~" || bytes.starts_with(b"/~/") {
                    write!(f, "/%7E{}", &encoded[2..])
                } else {
                    f.write_str(&encoded)
                }
            }
        }
    }
}

const USER_KEEP: &[u8] = b"-._~!$&'()*+,;=";
const PATH_KEEP: &[u8] = b"-._~!$&'()*+,;=:@/";
const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn encode(bytes: &[u8], keep: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || keep.contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0xf)]));
        }
    }
    out
}

fn decode(bytes: &[u8]) -> Result<Vec<u8>, TargetError> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = bytes.get(at + 1..at + 3).ok_or(TargetError::BadEscape)?;
            let hex = std::str::from_utf8(hex).map_err(|_| TargetError::BadEscape)?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| TargetError::BadEscape)?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    Ok(out)
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn parse_user(bytes: &[u8]) -> Result<String, TargetError> {
    let user = String::from_utf8(decode(bytes)?).map_err(|_| TargetError::BadUser(lossy(bytes)))?;
    if user.is_empty() || user.starts_with('-') || user.chars().any(char::is_control) {
        return Err(TargetError::BadUser(user));
    }
    Ok(user)
}

fn split_host_port(bytes: &[u8]) -> Result<(String, Option<u16>), TargetError> {
    let (host, port) = if let Some(inner) = bytes.strip_prefix(b"[") {
        let close = inner
            .iter()
            .position(|&b| b == b']')
            .ok_or_else(|| TargetError::BadHost(lossy(bytes)))?;
        let after = &inner[close + 1..];
        let port = match after {
            [] => None,
            [b':', port @ ..] => Some(port),
            _ => return Err(TargetError::BadHost(lossy(bytes))),
        };
        let host = &inner[..close];
        if host.is_empty()
            || !host
                .iter()
                .all(|&b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return Err(TargetError::BadHost(lossy(bytes)));
        }
        (host, port)
    } else {
        match bytes.iter().position(|&b| b == b':') {
            Some(colon) => (&bytes[..colon], Some(&bytes[colon + 1..])),
            None => (bytes, None),
        }
    };
    if host.is_empty() {
        return Err(TargetError::NoHost);
    }
    let host = std::str::from_utf8(host).map_err(|_| TargetError::BadHost(lossy(host)))?;
    let bad =
        |c: char| c.is_control() || c.is_whitespace() || matches!(c, '/' | '@' | '%' | '[' | ']');
    if host.starts_with('-') || host.chars().any(bad) {
        return Err(TargetError::BadHost(host.to_owned()));
    }
    let port = port.map(parse_port).transpose()?;
    Ok((host.to_owned(), port))
}

fn parse_port(bytes: &[u8]) -> Result<u16, TargetError> {
    let bad = || TargetError::BadPort(lossy(bytes));
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return Err(bad());
    }
    match std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
    {
        Some(0) | None => Err(bad()),
        Some(port) => Ok(port),
    }
}

fn parse_path(bytes: &[u8]) -> Result<TargetPath, TargetError> {
    if bytes.is_empty() || bytes == b"/~" {
        return Ok(TargetPath::Home(PathBuf::new()));
    }
    if let Some(rest) = bytes.strip_prefix(b"/~/") {
        return Ok(TargetPath::Home(to_path(rest)?));
    }
    Ok(TargetPath::Absolute(to_path(bytes)?))
}

fn to_path(bytes: &[u8]) -> Result<PathBuf, TargetError> {
    let decoded = decode(bytes)?;
    if decoded.contains(&0) {
        return Err(TargetError::Nul);
    }
    Ok(PathBuf::from(OsString::from_vec(decoded)))
}
