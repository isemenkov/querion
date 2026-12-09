//! The database servers listening on a Linux host, read from
//! `/proc/net/tcp`, `/proc/net/tcp6` and `/proc/net/unix`: what the
//! connection form offers to fill itself from.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::Engine;

/// The script that prints the three files, each after its marker line;
/// a file that cannot be read prints nothing after its marker.
pub const SCRIPT: &str = "for f in tcp tcp6 unix; do echo \"#querion $f\"; \
                          cat /proc/net/$f 2>/dev/null; done";

/// What starts each file's marker line.
pub const MARKER: &str = "#querion ";
const LISTEN: &str = "0A";
/// `__SO_ACCEPTCON`: a socket that listens.
const ACCEPTING: u32 = 0x0001_0000;
const POSTGRES_SOCKET: &str = ".s.PGSQL.";
const MYSQL_SOCKETS: [&str; 3] = ["mysqld.sock", "mysql.sock", "mariadb.sock"];
const POSTGRES_PORTS: std::ops::RangeInclusive<u16> = 5432..=5439;
const MYSQL_PORTS: std::ops::RangeInclusive<u16> = 3306..=3307;

/// A server found listening.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Listener {
    pub engine: Engine,
    pub at: Listen,
}

/// Where a server listens, as a connection on that host reaches it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Listen {
    /// PostgreSQL's socket directory and port, as `host` and `port`.
    Directory {
        path: String,
        port: u16,
    },
    /// MySQL's socket file.
    Socket(String),
    Tcp {
        host: String,
        port: u16,
    },
}

impl fmt::Display for Listen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Directory { path, port } => write!(f, "socket {path}, port {port}"),
            Self::Socket(path) => write!(f, "socket {path}"),
            Self::Tcp { host, port } if host.contains(':') => write!(f, "[{host}]:{port}"),
            Self::Tcp { host, port } => write!(f, "{host}:{port}"),
        }
    }
}

/// Why no servers were read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// The output has no marker: the script did not run.
    NotRun,
    /// None of the files was there.
    NoProcNet,
}

/// What `SCRIPT` printed: the servers found by engine, sockets first.
///
/// # Errors
///
/// Why there were none to read.
pub fn parse(output: &str) -> Result<Vec<Listener>, Unread> {
    let mut sections: [Option<String>; 3] = Default::default();
    let mut current: Option<usize> = None;
    let mut marked = false;
    for line in output.lines() {
        if let Some(name) = line.strip_prefix(MARKER) {
            marked = true;
            current = ["tcp", "tcp6", "unix"]
                .iter()
                .position(|file| *file == name.trim());
            continue;
        }
        if let Some(at) = current {
            let text = sections[at].get_or_insert_with(String::new);
            text.push_str(line);
            text.push('\n');
        }
    }
    if !marked {
        return Err(Unread::NotRun);
    }
    if sections.iter().all(Option::is_none) {
        return Err(Unread::NoProcNet);
    }
    let [tcp, tcp6, unix] = sections.map(Option::unwrap_or_default);
    Ok(listeners(&tcp, &tcp6, &unix))
}

/// The servers of the three files' texts, de-duplicated and sorted.
#[must_use]
pub fn listeners(tcp: &str, tcp6: &str, unix: &str) -> Vec<Listener> {
    let mut found: Vec<Listener> = unix_listening(unix)
        .iter()
        .filter_map(|path| of_socket(path))
        .collect();
    let mut ports: Vec<(IpAddr, u16)> = tcp_listening(tcp);
    ports.extend(tcp_listening(tcp6));
    let v4_local: Vec<u16> = ports
        .iter()
        .filter(|(address, _)| address.is_ipv4() && is_local(address))
        .map(|(_, port)| *port)
        .collect();
    for (address, port) in ports {
        let Some(engine) = port_engine(port) else {
            continue;
        };
        // A server on both stacks is one: 127.0.0.1 stands for it.
        if address.is_ipv6() && is_local(&address) && v4_local.contains(&port) {
            continue;
        }
        let host = if is_local(&address) {
            match address {
                IpAddr::V4(_) => Ipv4Addr::LOCALHOST.to_string(),
                IpAddr::V6(_) => Ipv6Addr::LOCALHOST.to_string(),
            }
        } else {
            address.to_string()
        };
        found.push(Listener {
            engine,
            at: Listen::Tcp { host, port },
        });
    }
    found.sort();
    found.dedup();
    found
}

fn is_local(address: &IpAddr) -> bool {
    address.is_unspecified() || address.is_loopback()
}

fn port_engine(port: u16) -> Option<Engine> {
    if POSTGRES_PORTS.contains(&port) {
        Some(Engine::Postgres)
    } else if MYSQL_PORTS.contains(&port) {
        Some(Engine::Mysql)
    } else {
        None
    }
}

/// The server a listening socket at `path` is, by its file name.
fn of_socket(path: &str) -> Option<Listener> {
    let (dir, name) = path.rsplit_once('/')?;
    if let Some(port) = name.strip_prefix(POSTGRES_SOCKET) {
        let port = port.parse::<u16>().ok().filter(|port| *port != 0)?;
        let path = if dir.is_empty() { "/" } else { dir };
        return Some(Listener {
            engine: Engine::Postgres,
            at: Listen::Directory {
                path: path.to_owned(),
                port,
            },
        });
    }
    MYSQL_SOCKETS.contains(&name).then(|| Listener {
        engine: Engine::Mysql,
        at: Listen::Socket(path.to_owned()),
    })
}

/// The addresses and ports `/proc/net/tcp` or `tcp6` has listening;
/// lines that are not entries are skipped.
#[must_use]
pub fn tcp_listening(text: &str) -> Vec<(IpAddr, u16)> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            fields.next()?.strip_suffix(':')?;
            let local = fields.next()?;
            fields.next()?;
            if fields.next()? != LISTEN {
                return None;
            }
            let (address, port) = local.split_once(':')?;
            let port = u16::from_str_radix(port, 16).ok()?;
            Some((hex_address(address)?, port))
        })
        .collect()
}

/// An address as the kernel prints it: each 32-bit word of the address
/// in network byte order, printed as a number of this little-endian
/// host.
fn hex_address(text: &str) -> Option<IpAddr> {
    if !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let words: Option<Vec<[u8; 4]>> = text
        .as_bytes()
        .chunks(8)
        .map(|word| {
            let word = std::str::from_utf8(word)
                .ok()
                .filter(|word| word.len() == 8)?;
            u32::from_str_radix(word, 16).ok().map(u32::to_le_bytes)
        })
        .collect();
    let bytes: Vec<u8> = words?.concat();
    match bytes.len() {
        4 => <[u8; 4]>::try_from(bytes).ok().map(IpAddr::from),
        16 => <[u8; 16]>::try_from(bytes)
            .ok()
            .map(|bytes| Ipv6Addr::from(bytes).to_canonical()),
        _ => None,
    }
}

/// The paths of the sockets `/proc/net/unix` has listening; abstract
/// and unnamed ones are skipped.
#[must_use]
pub fn unix_listening(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let mut rest = line;
            let mut fields = [""; 7];
            for field in &mut fields {
                let trimmed = rest.trim_start();
                let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
                (*field, rest) = trimmed.split_at(end);
            }
            fields[0].strip_suffix(':')?;
            let flags = u32::from_str_radix(fields[3], 16).ok()?;
            let path = rest.trim();
            (flags & ACCEPTING != 0 && path.starts_with('/')).then(|| path.to_owned())
        })
        .collect()
}

#[cfg(test)]
#[path = "discover_tests.rs"]
mod tests;
