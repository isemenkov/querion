//! Into a server in a container by the ways Querion found, tried in order:
//! the next one when a way refuses, stays silent or is closed before the
//! server's first byte. Docker's proxy accepts for a port nobody listens
//! on and closes again, so a way is only known good once the server
//! spoke. Nothing secret is sent before that.

use std::borrow::Cow;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use querion_db_protocol::{Address, Server, Way};
use std::os::fd::AsFd;

use rustix::net::RecvFlags;
use tokio::io::Interest;
use tokio::net::{TcpStream, UnixStream};
use tokio::time::timeout;

use crate::bridge::{Dial, Stream};

/// How long a way that is not the last may take to connect, and then
/// to send its first byte.
pub(crate) const WAY_WAIT: Duration = Duration::from_secs(2);

/// `server` with the ways Querion looked up anew, when it did.
pub(crate) fn current(server: &Server, looked_up: Option<Vec<Way>>) -> Cow<'_, Server> {
    match looked_up {
        Some(ways) if server.docker.is_some() => {
            let mut server = server.clone();
            if let Some(docker) = &mut server.docker {
                docker.ways = ways;
            }
            Cow::Owned(server)
        }
        _ => Cow::Borrowed(server),
    }
}

/// Where a way leads, `None` for an address that is not one.
pub(crate) fn dial(way: &Way) -> Option<Dial> {
    match &way.address {
        Address::Unix(path) => Some(Dial::Unix(path.clone())),
        Address::Tcp { host, port } => {
            let ip: IpAddr = host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse()
                .ok()?;
            Some(Dial::Tcp(SocketAddr::new(ip, *port)))
        }
    }
}

/// Says which way a session took; the helper's stderr is logged at
/// `debug`.
pub(crate) fn taken(server: &Server, way: &Way) {
    eprintln!("{}: connected by {}", server.name, way.label);
}

/// The first way whose server speaks first, as MySQL's does, with the
/// stream made to it: its first byte is left unread.
///
/// # Errors
///
/// What the last way gave.
pub(crate) async fn greeted(ways: &[Way]) -> Result<(Stream, Dial, &Way), String> {
    let mut last = "no way into the container".to_owned();
    for (n, way) in ways.iter().enumerate() {
        let wait = (n + 1 < ways.len()).then_some(WAY_WAIT);
        let Some(dial) = dial(way) else {
            continue;
        };
        match hear(&dial, wait).await {
            Ok(stream) => return Ok((stream, dial, way)),
            Err(err) => last = format!("{}: {err}", way.label),
        }
    }
    Err(last)
}

/// A stream to `dial` once its first byte came, each step within
/// `wait` when given.
async fn hear(dial: &Dial, wait: Option<Duration>) -> io::Result<Stream> {
    match dial {
        Dial::Tcp(address) => {
            let stream = within(wait, TcpStream::connect(*address)).await?;
            within(wait, async {
                loop {
                    stream.readable().await?;
                    if let Ok(got) = stream.try_io(Interest::READABLE, || peek(&stream)) {
                        return got;
                    }
                }
            })
            .await?;
            stream.set_nodelay(true)?;
            let stream = stream.into_std()?;
            stream.set_nonblocking(false)?;
            Ok(Stream::Tcp(stream))
        }
        Dial::Unix(path) => {
            let stream = within(wait, UnixStream::connect(path)).await?;
            within(wait, async {
                loop {
                    stream.readable().await?;
                    if let Ok(got) = stream.try_io(Interest::READABLE, || peek(&stream)) {
                        return got;
                    }
                }
            })
            .await?;
            let stream = stream.into_std()?;
            stream.set_nonblocking(false)?;
            Ok(Stream::Unix(stream))
        }
    }
}

async fn within<T>(
    wait: Option<Duration>,
    work: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    match wait {
        Some(wait) => timeout(wait, work)
            .await
            .unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "no answer"))),
        None => work.await,
    }
}

/// `Ok(Ok(()))` once a byte is there, which is left; `Ok(Err)` when
/// the stream was closed first; `Err` with `WouldBlock` before either.
fn peek(stream: &impl AsFd) -> io::Result<io::Result<()>> {
    let mut byte = [0; 1];
    match rustix::net::recv(stream, &mut byte, RecvFlags::PEEK | RecvFlags::DONTWAIT) {
        Ok((0, _)) => Ok(Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "closed before the server spoke",
        ))),
        Ok(_) => Ok(Ok(())),
        Err(rustix::io::Errno::AGAIN) => Err(io::ErrorKind::WouldBlock.into()),
        Err(err) => Ok(Err(err.into())),
    }
}
