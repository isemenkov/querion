//! A port of 127.0.0.1 that leads to an ssh tunnel's socket or a way
//! into a container, for the MySQL driver: it runs no TLS over a Unix
//! socket and sends passwords over one in clear. Only connections of
//! this process are taken.

use std::fs;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

/// Takes connections while it lives; those taken go on until either end
/// closes.
pub(crate) struct Bridge {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// Where a bridge's connections go.
#[derive(Debug, Clone)]
pub(crate) enum Dial {
    Unix(PathBuf),
    Tcp(SocketAddr),
}

impl Dial {
    fn connect(&self) -> io::Result<Stream> {
        Ok(match self {
            Self::Unix(path) => Stream::Unix(UnixStream::connect(path)?),
            Self::Tcp(address) => {
                let stream = TcpStream::connect(address)?;
                stream.set_nodelay(true)?;
                Stream::Tcp(stream)
            }
        })
    }
}

/// A connection made, blocking.
#[derive(Debug)]
pub(crate) enum Stream {
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Stream {
    fn try_clone(&self) -> io::Result<Self> {
        Ok(match self {
            Self::Unix(stream) => Self::Unix(stream.try_clone()?),
            Self::Tcp(stream) => Self::Tcp(stream.try_clone()?),
        })
    }

    fn shutdown_write(&self) {
        match self {
            Self::Unix(stream) => stream.shutdown(Shutdown::Write).ok(),
            Self::Tcp(stream) => stream.shutdown(Shutdown::Write).ok(),
        };
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Unix(stream) => stream.read(buf),
            Self::Tcp(stream) => stream.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Unix(stream) => stream.write(buf),
            Self::Tcp(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Unix(stream) => stream.flush(),
            Self::Tcp(stream) => stream.flush(),
        }
    }
}

impl Bridge {
    /// Listens on a free port of 127.0.0.1 for connections to `socket`.
    ///
    /// # Errors
    ///
    /// No port, or no thread.
    pub(crate) fn open(socket: PathBuf) -> io::Result<Self> {
        Self::to(Dial::Unix(socket), None)
    }

    /// Listens on a free port of 127.0.0.1 for connections to `dial`; the
    /// first one taken gets `first`, already made, when given.
    ///
    /// # Errors
    ///
    /// No port, or no thread.
    pub(crate) fn to(dial: Dial, first: Option<Stream>) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("querion-db-bridge".to_owned())
            .spawn(move || {
                let mut first = first;
                for stream in listener.incoming() {
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    if is_own(&stream) {
                        let made = first.take().map_or_else(|| dial.connect(), Ok);
                        if let Ok(made) = made {
                            pipe(stream, made);
                        }
                    } else {
                        eprintln!(
                            "refused a connection to the ssh tunnel's port from another process"
                        );
                    }
                }
            })?;
        Ok(Self {
            port,
            stop,
            thread: Some(thread),
        })
    }

    pub(crate) const fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).ok();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

/// Copies both ways between `tcp` and `other`.
fn pipe(tcp: TcpStream, other: Stream) {
    let (Ok(from_tcp), Ok(mut from_other)) = (tcp.try_clone(), other.try_clone()) else {
        return;
    };
    let up = move || {
        let mut other = other;
        io::copy(&mut &from_tcp, &mut other).ok();
        other.shutdown_write();
    };
    let down = move || {
        let mut tcp = tcp;
        io::copy(&mut from_other, &mut tcp).ok();
        tcp.shutdown(Shutdown::Write).ok();
    };
    thread::Builder::new()
        .name("querion-db-up".to_owned())
        .spawn(up)
        .ok();
    thread::Builder::new()
        .name("querion-db-down".to_owned())
        .spawn(down)
        .ok();
}

/// Whether the peer of `stream` is a socket of this process: its end,
/// found in `/proc/net/tcp` by its address, is an open file here.
fn is_own(stream: &TcpStream) -> bool {
    let (Ok(peer), Ok(local)) = (stream.peer_addr(), stream.local_addr()) else {
        return false;
    };
    let Ok(table) = fs::read_to_string("/proc/net/tcp") else {
        return false;
    };
    let Some(inode) = inode_of(&table, peer, local) else {
        return false;
    };
    let wanted = format!("socket:[{inode}]");
    let Ok(fds) = fs::read_dir("/proc/self/fd") else {
        return false;
    };
    fds.filter_map(Result::ok)
        .filter_map(|fd| fs::read_link(fd.path()).ok())
        .any(|link| link.as_os_str() == wanted.as_str())
}

/// The inode of the socket bound to `local` and connected to `remote`
/// in a `/proc/net/tcp` table.
fn inode_of(table: &str, local: SocketAddr, remote: SocketAddr) -> Option<u64> {
    table.lines().skip(1).find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (at, to, inode) = (fields.get(1)?, fields.get(2)?, fields.get(9)?);
        (address(at)? == local && address(to)? == remote).then(|| inode.parse().ok())?
    })
}

/// An address as `/proc/net/tcp` writes it: the IPv4 address as a
/// number in this machine's byte order, then the port, in hex.
fn address(text: &str) -> Option<SocketAddr> {
    let (ip, port) = text.split_once(':')?;
    let ip = u32::from_str_radix(ip, 16).ok()?;
    let port = u16::from_str_radix(port, 16).ok()?;
    Some(SocketAddr::from((Ipv4Addr::from(ip.to_ne_bytes()), port)))
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::process::Command;

    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("querion-db-bridge-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
        dir
    }

    #[test]
    fn proc_addresses_are_read_in_host_order() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   \
            0: 0100007F:1F90 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0\n";
        let local = SocketAddr::from(([127, 0, 0, 1], 8080));
        let remote = SocketAddr::from(([127, 0, 0, 1], 54321));
        if cfg!(target_endian = "little") {
            assert_eq!(inode_of(table, local, remote), Some(4242));
        }
        assert_eq!(inode_of(table, remote, local), None);
    }

    #[test]
    fn bytes_go_both_ways_and_an_end_closes_the_other() {
        let dir = dir("pipe");
        let path = dir.join("s");
        let listener = UnixListener::bind(&path).unwrap_or_else(|err| panic!("{err}"));
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap_or_else(|err| panic!("{err}"));
            let mut got = [0; 4];
            stream
                .read_exact(&mut got)
                .unwrap_or_else(|err| panic!("{err}"));
            stream
                .write_all(b"pong")
                .unwrap_or_else(|err| panic!("{err}"));
            got
        });
        let bridge = Bridge::open(path).unwrap_or_else(|err| panic!("{err}"));
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, bridge.port()))
            .unwrap_or_else(|err| panic!("{err}"));
        stream
            .write_all(b"ping")
            .unwrap_or_else(|err| panic!("{err}"));
        let mut answer = Vec::new();
        stream
            .read_to_end(&mut answer)
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(answer, b"pong");
        assert_eq!(server.join().ok(), Some(*b"ping"));
        drop(bridge);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn another_process_gets_nothing() {
        let dir = dir("other");
        let path = dir.join("s");
        let listener = UnixListener::bind(&path).unwrap_or_else(|err| panic!("{err}"));
        listener
            .set_nonblocking(true)
            .unwrap_or_else(|err| panic!("{err}"));
        let bridge = Bridge::open(path).unwrap_or_else(|err| panic!("{err}"));
        let script = format!(
            "exec 3<>/dev/tcp/127.0.0.1/{}; printf ping >&3; cat <&3",
            bridge.port()
        );
        let output = Command::new("bash")
            .args(["-c", &script])
            .output()
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(listener.accept().is_err(), "the socket was never reached");
        drop(bridge);
        fs::remove_dir_all(dir).ok();
    }
}
