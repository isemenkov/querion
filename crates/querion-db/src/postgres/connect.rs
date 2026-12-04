//! The connection to a server: its socket, its TLS and its driver.

use std::error::Error as _;
use std::future::{Future, poll_fn};
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use querion_db_protocol::{Error, Server, TlsMode, Way};
use rustix::net::sockopt;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpStream, UnixStream, lookup_host};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_postgres::config::SslMode;
use tokio_postgres::error::SqlState;
use tokio_postgres::tls::{MakeTlsConnect, TlsConnect};
use tokio_postgres::{AsyncMessage, CancelToken, Client, Config, Connection, NoTls};
use tokio_postgres_rustls::MakeRustlsConnect;

use super::stream::{Followed, Reader, State};
use crate::bridge::Dial;
use crate::secret::{Account, Password, Refused};
use crate::session::Notices;
use crate::tls;
use crate::ways::{self, WAY_WAIT};

/// How long connecting may take, the server's answers included.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A server silent for about a minute is gone.
const KEEPALIVE_IDLE: Duration = Duration::from_secs(30);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const KEEPALIVE_PROBES: u32 = 3;
const USER_TIMEOUT_MS: u32 = 60_000;
/// Notices shown of one statement.
const NOTICES: usize = 100;

/// A connection the driver task holds open.
pub(super) struct Live {
    pub(super) client: Client,
    pub(super) state: State,
    /// Ends with the connection, with why.
    pub(super) driver: JoinHandle<String>,
    pub(super) notices_left: Arc<AtomicUsize>,
    cancel: Cancel,
}

impl Live {
    /// Lets the next statement show its notices.
    pub(super) fn reset_notices(&self) {
        self.notices_left.store(NOTICES, Ordering::Release);
    }

    pub(super) const fn cancel(&self) -> &Cancel {
        &self.cancel
    }
}

/// What a connection needs to stop the statement it runs.
#[derive(Clone)]
pub(super) struct Cancel {
    token: CancelToken,
    address: Address,
    host: String,
    tls: Option<MakeRustlsConnect>,
}

impl Cancel {
    /// Asks the server to stop the running statement and waits until it
    /// has taken that up, so that no later statement is hit.
    pub(super) async fn send(&self) -> Result<(), Error> {
        let work = async {
            let socket = UntilClosed(open(&self.address).await.map_err(|err| err.to_string())?);
            let sent = match &self.tls {
                None => self.token.cancel_query_raw(socket, NoTls).await,
                Some(tls) => {
                    let Ok(tls) = MakeTlsConnect::<UntilClosed>::make_tls_connect(
                        &mut tls.clone(),
                        &self.host,
                    );
                    self.token.cancel_query_raw(socket, tls).await
                }
            };
            sent.map_err(|err| text_of(&err))
        };
        match timeout(CONNECT_TIMEOUT, work).await {
            Ok(sent) => sent.map_err(Error::new),
            Err(_) => Err(Error::new("timed out")),
        }
    }
}

#[derive(Debug, Clone)]
enum Address {
    Tcp(SocketAddr),
    Unix(PathBuf),
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Io for S {}

type Socket = Box<dyn Io>;

async fn open(address: &Address) -> io::Result<Socket> {
    Ok(match address {
        Address::Unix(path) => Box::new(UnixStream::connect(path).await?),
        Address::Tcp(address) => {
            let stream = TcpStream::connect(address).await?;
            stream.set_nodelay(true)?;
            sockopt::set_socket_keepalive(&stream, true)?;
            sockopt::set_tcp_keepidle(&stream, KEEPALIVE_IDLE)?;
            sockopt::set_tcp_keepintvl(&stream, KEEPALIVE_INTERVAL)?;
            sockopt::set_tcp_keepcnt(&stream, KEEPALIVE_PROBES)?;
            sockopt::set_tcp_user_timeout(&stream, USER_TIMEOUT_MS)?;
            Box::new(stream)
        }
    })
}

/// The socket of the first address that takes it, and that address.
async fn open_any(host: &str, port: u16) -> Result<(Socket, Address), Error> {
    let failed = |err: &dyn std::fmt::Display| {
        Error::new(format!("cannot connect to {host}, port {port}: {err}"))
    };
    let addresses: Vec<Address> = if host.starts_with('/') {
        vec![Address::Unix(
            Path::new(host).join(format!(".s.PGSQL.{port}")),
        )]
    } else {
        lookup_host((host, port))
            .await
            .map_err(|err| failed(&err))?
            .map(Address::Tcp)
            .collect()
    };
    let count = u32::try_from(addresses.len()).unwrap_or(u32::MAX).max(1);
    let mut last = failed(&"no address");
    for address in addresses {
        match timeout(CONNECT_TIMEOUT / count, open(&address)).await {
            Ok(Ok(socket)) => return Ok((socket, address)),
            Ok(Err(err)) => last = failed(&err),
            Err(_) => last = failed(&"timed out"),
        }
    }
    Err(last)
}

/// The cancel connection: shut down once the server closed it, which it
/// does after the statement was told to stop.
struct UntilClosed(Socket);

impl AsyncRead for UntilClosed {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for UntilClosed {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(Pin::new(&mut self.0).poll_flush(cx))?;
        loop {
            let mut bytes = [0; 256];
            let mut buf = ReadBuf::new(&mut bytes);
            match ready!(Pin::new(&mut self.0).poll_read(cx, &mut buf)) {
                Ok(()) if !buf.filled().is_empty() => {}
                _ => return Poll::Ready(Ok(())),
            }
        }
    }
}

/// A socket that tells when its server first spoke.
struct Heard {
    socket: Socket,
    heard: Arc<AtomicBool>,
}

impl AsyncRead for Heard {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut self.socket).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.heard.store(true, Ordering::Release);
        }
        read
    }
}

impl AsyncWrite for Heard {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}

/// TLS whose messages are followed inside it.
struct Following<C> {
    tls: C,
    encrypted: Arc<AtomicBool>,
}

impl<C> TlsConnect<Followed<Socket>> for Following<C>
where
    C: TlsConnect<Followed<Socket>>,
    C::Future: 'static,
{
    type Stream = Followed<C::Stream>;
    type Error = C::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Stream, Self::Error>>>>;

    fn connect(self, mut stream: Followed<Socket>) -> Self::Future {
        let reader = stream.hand_over();
        let connected = self.tls.connect(stream);
        Box::pin(async move {
            let stream = connected.await?;
            self.encrypted.store(true, Ordering::Release);
            Ok(Followed::new(stream, reader))
        })
    }
}

/// Connects once; gives the server's name too.
pub(super) async fn connect(
    server: &Server,
    account: &Account,
    password: Option<&Password>,
    notices: &Notices,
    read_only: bool,
) -> Result<(Live, String), Refused> {
    let work = connect_now(server, account, password, notices, read_only);
    timeout(CONNECT_TIMEOUT, work).await.unwrap_or_else(|_| {
        Err(Refused::Other(Error::new(format!(
            "cannot connect to {}, port {}: timed out",
            server.host, server.port
        ))))
    })
}

async fn connect_now(
    server: &Server,
    account: &Account,
    password: Option<&Password>,
    notices: &Notices,
    read_only: bool,
) -> Result<(Live, String), Refused> {
    let through = |refused: Refused| match (&server.tunnel, refused) {
        (Some(tunnel), Refused::Other(error)) if error.code.is_none() => {
            let message = error.message;
            let prefix = format!("cannot connect to {}, port {}", server.host, server.port);
            let rest = message
                .strip_prefix(&prefix)
                .and_then(|rest| rest.strip_prefix(": "))
                .unwrap_or(&message);
            Refused::Other(Error::new(format!(
                "{prefix} through {}: {rest}",
                tunnel.ssh
            )))
        }
        (_, refused) => refused,
    };
    connect_with(server, account, password, notices, read_only)
        .await
        .map_err(through)
}

async fn connect_with(
    server: &Server,
    account: &Account,
    password: Option<&Password>,
    notices: &Notices,
    read_only: bool,
) -> Result<(Live, String), Refused> {
    let mode = tls::mode(server, account.is_loopback());
    let host = server.host.trim_start_matches('[').trim_end_matches(']');
    let tls = match mode {
        TlsMode::Off => None,
        _ => Some(MakeRustlsConnect::new(
            tls::config(server, mode).map_err(Refused::Other)?,
        )),
    };
    let mut config = Config::new();
    config
        .user(server.user.as_str())
        .application_name("querion")
        .ssl_mode(match mode {
            TlsMode::Off => SslMode::Disable,
            TlsMode::Prefer => SslMode::Prefer,
            TlsMode::Require | TlsMode::Verify => SslMode::Require,
        });
    if let Some(database) = &server.database {
        config.dbname(database.as_str());
    }
    if let Some(password) = password {
        config.password(password.bytes());
    }
    let start = Start {
        server,
        mode,
        host,
        tls,
        config,
        had_password: password.is_some(),
        notices,
        read_only,
    };
    if let Some(docker) = &server.docker {
        return start.through_ways(&docker.ways).await;
    }
    let (socket, address) = match &server.tunnel {
        Some(tunnel) => {
            let address = Address::Unix(tunnel.socket.clone());
            let socket = open(&address).await.map_err(|err| {
                Refused::Other(Error::new(format!(
                    "cannot connect to {host}, port {}: {err}",
                    server.port
                )))
            })?;
            (socket, address)
        }
        None => open_any(host, server.port).await.map_err(Refused::Other)?,
    };
    start.handshake(socket, address).await
}

/// What a connection is made with, whichever way it goes.
struct Start<'a> {
    server: &'a Server,
    mode: TlsMode,
    host: &'a str,
    tls: Option<MakeRustlsConnect>,
    config: Config,
    had_password: bool,
    notices: &'a Notices,
    read_only: bool,
}

impl Start<'_> {
    /// Tries the ways in order; see `ways`.
    async fn through_ways(&self, ways: &[Way]) -> Result<(Live, String), Refused> {
        let mut last = Refused::Other(Error::new("no way into the container"));
        for (n, way) in ways.iter().enumerate() {
            let only = n + 1 == ways.len();
            let address = match ways::dial(way) {
                Some(Dial::Tcp(address)) => Address::Tcp(address),
                Some(Dial::Unix(path)) => Address::Unix(path),
                None => continue,
            };
            let failed = |why: &dyn std::fmt::Display| {
                Refused::Other(Error::new(format!(
                    "cannot connect to {}, port {} by {}: {why}",
                    self.host, self.server.port, way.label
                )))
            };
            let opened = if only {
                open(&address).await
            } else {
                timeout(WAY_WAIT, open(&address))
                    .await
                    .unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "timed out")))
            };
            let socket = match opened {
                Ok(socket) => socket,
                Err(err) => {
                    last = failed(&err);
                    continue;
                }
            };
            let heard = Arc::new(AtomicBool::new(false));
            let socket: Socket = Box::new(Heard {
                socket,
                heard: Arc::clone(&heard),
            });
            let attempt = self.handshake(socket, address);
            let result = if only {
                attempt.await
            } else {
                tokio::select! {
                    result = attempt => result,
                    () = silent(&heard) => Err(failed(&"no answer")),
                }
            };
            match result {
                Ok(connected) => {
                    ways::taken(self.server, way);
                    return Ok(connected);
                }
                Err(Refused::Other(error)) if !only && !heard.load(Ordering::Acquire) => {
                    last = if error.message.starts_with("cannot connect") {
                        Refused::Other(error)
                    } else {
                        failed(&error.message)
                    };
                }
                Err(refused) => return Err(refused),
            }
        }
        Err(last)
    }

    async fn handshake(&self, socket: Socket, address: Address) -> Result<(Live, String), Refused> {
        let Self {
            server: _,
            mode,
            host,
            tls,
            config,
            had_password,
            notices,
            read_only,
        } = self;
        let (mode, host, read_only) = (*mode, *host, *read_only);
        let state = State::default();
        let encrypted = Arc::new(AtomicBool::new(false));
        let notices_left = Arc::new(AtomicUsize::new(NOTICES));
        let refused = |err: tokio_postgres::Error| refused(&err, *had_password);
        let (client, version, driver) = if let Some(tls) = &tls {
            let Ok(connect) =
                MakeTlsConnect::<Followed<Socket>>::make_tls_connect(&mut tls.clone(), host);
            let following = Following {
                tls: connect,
                encrypted: Arc::clone(&encrypted),
            };
            // The server's answer on TLS is one byte and no message.
            let stream = Followed::new(socket, Reader::new(state.clone(), 1));
            let (client, connection) = config
                .connect_raw(stream, following)
                .await
                .map_err(refused)?;
            let version = version(&connection);
            let driver = tokio::spawn(drive(
                connection,
                Notices::clone(notices),
                Arc::clone(&notices_left),
            ));
            (client, version, driver)
        } else {
            let stream = Followed::new(socket, Reader::new(state.clone(), 0));
            let (client, connection) = config.connect_raw(stream, NoTls).await.map_err(refused)?;
            let version = version(&connection);
            let driver = tokio::spawn(drive(
                connection,
                Notices::clone(notices),
                Arc::clone(&notices_left),
            ));
            (client, version, driver)
        };
        if read_only {
            client
                .batch_execute("SET default_transaction_read_only = on")
                .await
                .map_err(|err| Refused::Other(error_of(&err, 0)))?;
        }
        let encrypted = encrypted.load(Ordering::Acquire);
        if mode == TlsMode::Require {
            notices.send("the server's certificate is not checked".to_owned());
        }
        let live = Live {
            cancel: Cancel {
                token: client.cancel_token(),
                address,
                host: host.to_owned(),
                tls: tls.clone(),
            },
            client,
            state,
            driver,
            notices_left,
        };
        let encrypted = if encrypted { ", TLS" } else { "" };
        Ok((live, format!("PostgreSQL {version}{encrypted}")))
    }
}

/// Ends `WAY_WAIT` after the start unless the server spoke by then.
async fn silent(heard: &AtomicBool) {
    tokio::time::sleep(WAY_WAIT).await;
    if heard.load(Ordering::Acquire) {
        std::future::pending::<()>().await;
    }
}

fn version<S, T>(connection: &Connection<S, T>) -> String
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    let version = connection.parameter("server_version").unwrap_or("?");
    version.split(' ').next().unwrap_or(version).to_owned()
}

/// Holds the connection open until it ends; gives why it did.
async fn drive<S, T>(
    mut connection: Connection<S, T>,
    notices: Notices,
    left: Arc<AtomicUsize>,
) -> String
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    loop {
        match poll_fn(|cx| connection.poll_message(cx)).await {
            Some(Ok(AsyncMessage::Notice(notice))) => {
                let before = left.try_update(Ordering::AcqRel, Ordering::Acquire, |left| {
                    left.checked_sub(1)
                });
                match before {
                    Ok(1) => notices.send("more notices are not shown".to_owned()),
                    Ok(_) => {
                        notices.send(format!("{}: {}", notice.severity(), notice.message()));
                    }
                    Err(_) => {}
                }
            }
            Some(Ok(_)) => {}
            Some(Err(err)) if err.is_closed() => return "the server closed the connection".into(),
            Some(Err(err)) => return text_of(&err),
            None => return "the connection was closed".to_owned(),
        }
    }
}

fn refused(err: &tokio_postgres::Error, had_password: bool) -> Refused {
    let error = error_of(err, 0);
    if err.code() == Some(&SqlState::INVALID_PASSWORD) {
        return Refused::Password(error);
    }
    // The driver has no kind of its own for this.
    let missing = || {
        err.source()
            .is_some_and(|source| source.to_string() == "password missing")
    };
    if !had_password && missing() {
        return Refused::Password(Error::new("no password supplied"));
    }
    Refused::Other(error)
}

/// The error with what caused it, as the driver has it.
pub(super) fn text_of(err: &tokio_postgres::Error) -> String {
    if let Some(error) = err.as_db_error() {
        return error.message().to_owned();
    }
    let mut text = err.to_string();
    let mut cause = err.source();
    while let Some(err) = cause {
        text.push_str(": ");
        text.push_str(&err.to_string());
        cause = err.source();
    }
    text
}

/// The error of a statement sent after `prefix` characters of Querion's.
pub(super) fn error_of(err: &tokio_postgres::Error, prefix: usize) -> Error {
    use tokio_postgres::error::ErrorPosition;

    let mut error = Error::new(text_of(err));
    if let Some(db) = err.as_db_error() {
        error.code = Some(db.code().code().to_owned());
        error.detail = db.detail().map(|text| Error::new(text).message);
        error.hint = db.hint().map(|text| Error::new(text).message);
        if let Some(ErrorPosition::Original(position)) = db.position() {
            error.position = usize::try_from(*position)
                .ok()
                .and_then(|position| position.checked_sub(prefix + 1));
        }
    }
    error
}
