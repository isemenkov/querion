//! The transaction state, which the driver keeps to itself, read from a
//! copy of what the server sends.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::task::{Context, Poll, ready};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_postgres::tls::{ChannelBinding, TlsStream};

/// How a session is to a transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transaction {
    Idle,
    Open,
    Failed,
    /// What the server sent could not be followed.
    Unknown,
}

/// The state of a session as the server told it last.
#[derive(Debug, Clone, Default)]
pub(crate) struct State(Arc<AtomicU8>);

const UNKNOWN: u8 = 0;

impl State {
    pub(crate) fn get(&self) -> Transaction {
        match self.0.load(Ordering::Acquire) {
            b'I' => Transaction::Idle,
            b'T' => Transaction::Open,
            b'E' => Transaction::Failed,
            _ => Transaction::Unknown,
        }
    }

    fn set(&self, status: u8) {
        self.0.store(status, Ordering::Release);
    }
}

const READY: u8 = b'Z';
/// The tag and the length of a message.
const HEADER: usize = 5;

/// Follows the server's messages.
#[derive(Debug)]
pub(crate) struct Reader {
    state: State,
    at: At,
}

#[derive(Debug)]
enum At {
    /// Bytes to take no notice of.
    Skip(usize),
    Header([u8; HEADER], usize),
    /// The byte of a `ReadyForQuery`.
    Status,
    Broken,
    Off,
}

const START: At = At::Header([0; HEADER], 0);

impl Reader {
    /// Past `skip` bytes that are no message.
    pub(crate) const fn new(state: State, skip: usize) -> Self {
        Self {
            state,
            at: At::Skip(skip),
        }
    }

    /// Another reader follows the messages.
    fn turn_off(&mut self) {
        self.at = At::Off;
    }

    fn feed(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            match &mut self.at {
                At::Skip(left) => {
                    let n = bytes.len().min(*left);
                    bytes = &bytes[n..];
                    *left -= n;
                    if *left == 0 {
                        self.at = START;
                    }
                }
                At::Header(header, have) => {
                    let n = bytes.len().min(HEADER - *have);
                    header[*have..*have + n].copy_from_slice(&bytes[..n]);
                    bytes = &bytes[n..];
                    *have += n;
                    if *have == HEADER {
                        self.at = Self::after(*header);
                    }
                    if matches!(self.at, At::Broken) {
                        self.state.set(UNKNOWN);
                    }
                }
                At::Status => {
                    let status = bytes[0];
                    bytes = &bytes[1..];
                    if matches!(status, b'I' | b'T' | b'E') {
                        self.state.set(status);
                        self.at = START;
                    } else {
                        self.state.set(UNKNOWN);
                        self.at = At::Broken;
                    }
                }
                At::Broken | At::Off => return,
            }
        }
    }

    fn after([tag, length @ ..]: [u8; HEADER]) -> At {
        // Counts itself but not the tag.
        let body = u32::from_be_bytes(length).checked_sub(4);
        match (tag, body.and_then(|body| usize::try_from(body).ok())) {
            (READY, Some(1)) => At::Status,
            (READY, _) | (_, None) => At::Broken,
            (_, Some(0)) => START,
            (_, Some(body)) => At::Skip(body),
        }
    }
}

/// A stream whose messages are followed as they are read.
#[derive(Debug)]
pub(crate) struct Followed<S> {
    inner: S,
    reader: Reader,
}

impl<S> Followed<S> {
    pub(crate) const fn new(inner: S, reader: Reader) -> Self {
        Self { inner, reader }
    }

    /// From here on a stream above this one is followed, with the reader
    /// this gives.
    pub(crate) fn hand_over(&mut self) -> Reader {
        self.reader.turn_off();
        Reader::new(self.reader.state.clone(), 0)
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Followed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        ready!(Pin::new(&mut self.inner).poll_read(cx, buf))?;
        self.reader.feed(&buf.filled()[before..]);
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Followed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl<S: TlsStream + Unpin> TlsStream for Followed<S> {
    fn channel_binding(&self) -> ChannelBinding {
        self.inner.channel_binding()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn message(tag: u8, body: &[u8]) -> Vec<u8> {
        let length = u32::try_from(body.len() + 4).unwrap_or(u32::MAX);
        [&[tag], &length.to_be_bytes()[..], body].concat()
    }

    fn fed(skip: usize, parts: &[&[u8]]) -> Transaction {
        let state = State::default();
        let mut reader = Reader::new(state.clone(), skip);
        for part in parts {
            reader.feed(part);
        }
        state.get()
    }

    #[test]
    fn the_last_status_counts() {
        let data = message(b'D', b"Z\x00\x00\x00\x05I");
        assert_eq!(fed(0, &[]), Transaction::Unknown);
        assert_eq!(fed(0, &[&data]), Transaction::Unknown);
        for (status, state) in [
            (b'I', Transaction::Idle),
            (b'T', Transaction::Open),
            (b'E', Transaction::Failed),
        ] {
            let ready = message(b'Z', &[status]);
            assert_eq!(fed(0, &[&data, &ready]), state);
            assert_eq!(fed(0, &[&ready, &data, &message(b'1', b"")]), state);
            assert_eq!(fed(1, &[b"N", &ready]), state, "after the answer on TLS");
        }
        assert_eq!(
            fed(0, &[&message(b'Z', b"T"), &message(b'Z', b"I")]),
            Transaction::Idle
        );
    }

    #[test]
    fn nonsense_is_unknown_for_good() {
        let ready = message(b'Z', b"I");
        for bad in [
            message(b'Z', b""),
            message(b'Z', b"II"),
            message(b'Z', b"x"),
            b"D\x00\x00\x00\x03".to_vec(),
            b"D\x00\x00\x00\x00".to_vec(),
        ] {
            assert_eq!(fed(0, &[&ready, &bad, &ready]), Transaction::Unknown);
        }
    }

    #[test]
    fn a_reader_turned_off_says_nothing_more() {
        let state = State::default();
        let mut stream = Followed::new((), Reader::new(state.clone(), 0));
        stream.reader.feed(&message(b'Z', b"T"));
        let mut above = stream.hand_over();
        stream.reader.feed(b"\x16\x03\x01");
        stream.reader.feed(&message(b'Z', b"I"));
        assert_eq!(state.get(), Transaction::Open);
        above.feed(&message(b'Z', b"E"));
        assert_eq!(state.get(), Transaction::Failed);
    }

    proptest! {
        #[test]
        fn parts_make_no_difference(
            bodies in proptest::collection::vec(
                (proptest::sample::select(&b"CDSTZ"[..]), proptest::collection::vec(any::<u8>(), 0..20)),
                0..10,
            ),
            cuts in proptest::collection::vec(1_usize..8, 1..40),
        ) {
            let mut all = Vec::new();
            let mut last = Transaction::Unknown;
            for (tag, body) in &bodies {
                if *tag == b'Z' {
                    all.extend(message(b'Z', b"T"));
                    last = Transaction::Open;
                } else {
                    all.extend(message(*tag, body));
                }
            }
            let state = State::default();
            let mut reader = Reader::new(state.clone(), 0);
            let mut rest = &all[..];
            for cut in cuts.iter().cycle() {
                if rest.is_empty() {
                    break;
                }
                let (part, after) = rest.split_at(rest.len().min(*cut));
                reader.feed(part);
                rest = after;
            }
            prop_assert_eq!(state.get(), last);
        }

        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
            fed(0, &[&bytes]);
        }
    }
}
