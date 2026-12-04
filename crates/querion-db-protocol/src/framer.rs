use std::error::Error;
use std::fmt;
use std::io;

use serde::Serialize;
use serde::de::DeserializeOwned;
use zeroize::{Zeroize, Zeroizing};

/// The largest frame either side sends or takes.
pub const MAX_FRAME: usize = 64 * 1024 * 1024;

const HEAD: usize = 4;

/// Why a message has no frame, or a stream no next one: its bytes cannot
/// be trusted any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    TooLarge(usize),
    /// The message has no JSON form.
    Json,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(len) => write!(f, "a message of {len} bytes is over {MAX_FRAME}"),
            Self::Json => f.write_str("a message cannot be written as JSON"),
        }
    }
}

impl Error for FrameError {}

/// A frame that is no message of the other side. Says where in it, not
/// what stood there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeError {
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "an unreadable message, at line {} column {}",
            self.line, self.column
        )
    }
}

impl Error for DecodeError {}

/// The message as a frame: its JSON after the `u32` big-endian length.
///
/// # Errors
///
/// When the JSON is over [`MAX_FRAME`].
pub fn encode<T: Serialize>(message: &T) -> Result<Vec<u8>, FrameError> {
    let mut frame = vec![0; HEAD];
    serde_json::to_writer(&mut frame, message).map_err(|_| FrameError::Json)?;
    let head = head(frame.len() - HEAD)?;
    frame[..HEAD].copy_from_slice(&head);
    Ok(frame)
}

/// As [`encode`], for a message holding a secret: the frame is wiped when
/// dropped and, sized before it is written, left no copy as it grew.
///
/// # Errors
///
/// When the JSON is over [`MAX_FRAME`].
pub fn encode_wiped<T: Serialize>(message: &T) -> Result<Zeroizing<Vec<u8>>, FrameError> {
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, message).map_err(|_| FrameError::Json)?;
    let head = head(counter.0)?;
    let mut frame = Zeroizing::new(Vec::with_capacity(HEAD + counter.0));
    frame.extend_from_slice(&head);
    serde_json::to_writer(&mut *frame, message).map_err(|_| FrameError::Json)?;
    Ok(frame)
}

struct Counter(usize);

impl io::Write for Counter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn head(len: usize) -> Result<[u8; HEAD], FrameError> {
    match u32::try_from(len) {
        Ok(head) if len <= MAX_FRAME => Ok(head.to_be_bytes()),
        _ => Err(FrameError::TooLarge(len)),
    }
}

/// The message in a frame's payload.
///
/// # Errors
///
/// When the payload is not the JSON of a `T`.
pub fn decode<T: DeserializeOwned>(payload: &[u8]) -> Result<T, DecodeError> {
    serde_json::from_slice(payload).map_err(|err| DecodeError {
        line: err.line(),
        column: err.column(),
    })
}

/// Cuts a byte stream into the payloads of its frames.
#[derive(Debug, Default)]
pub struct Framer {
    buffer: Vec<u8>,
    start: usize,
    wiping: bool,
}

impl Framer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// For frames holding secrets: what it read is wiped once cut.
    #[must_use]
    pub fn wiping() -> Self {
        Self {
            buffer: Vec::new(),
            start: 0,
            wiping: true,
        }
    }

    /// Adds bytes read from the stream, split anywhere.
    pub fn feed(&mut self, bytes: &[u8]) {
        let needed = self.buffer.len() + bytes.len();
        if self.wiping && needed > self.buffer.capacity() {
            let mut grown = Vec::with_capacity(needed.saturating_mul(2));
            grown.extend_from_slice(&self.buffer);
            std::mem::replace(&mut self.buffer, grown).zeroize();
        }
        self.buffer.extend_from_slice(bytes);
    }

    /// The next whole payload, `None` until one is complete.
    ///
    /// # Errors
    ///
    /// When a length is over [`MAX_FRAME`]; the framer is useless
    /// afterwards.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        let rest = &self.buffer[self.start..];
        let Some((head, rest)) = rest.split_first_chunk::<HEAD>() else {
            return Ok(None);
        };
        let len = u32::from_be_bytes(*head) as usize;
        if len > MAX_FRAME {
            return Err(FrameError::TooLarge(len));
        }
        let Some(payload) = rest.get(..len) else {
            return Ok(None);
        };
        let payload = payload.to_vec();
        let end = self.start + HEAD + len;
        if self.wiping {
            self.buffer[self.start..end].zeroize();
        }
        self.start = end;
        if self.start > self.buffer.len() / 2 {
            let rest = self.buffer.len() - self.start;
            self.buffer.copy_within(self.start.., 0);
            if self.wiping {
                self.buffer[rest..].zeroize();
            }
            self.buffer.truncate(rest);
            self.start = 0;
        }
        Ok(Some(payload))
    }
}

impl Drop for Framer {
    fn drop(&mut self) {
        if self.wiping {
            self.buffer.zeroize();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wiping_framer_keeps_nothing_of_what_it_cut() {
        let secret = b"hunter2";
        let holds = |framer: &Framer| framer.buffer.windows(7).any(|part| part == secret);
        let frame = encode(&"hunter2").unwrap_or_else(|err| panic!("{err}"));
        let mut framer = Framer::wiping();
        framer.feed(&frame[..8]);
        for rest in [&frame[8..], &frame, &frame[..9]] {
            framer.feed(rest);
        }
        assert!(holds(&framer));
        for _ in 0..2 {
            let payload = framer.next_frame().unwrap_or_else(|err| panic!("{err}"));
            assert_eq!(payload.as_deref(), Some(&frame[HEAD..]));
        }
        assert_eq!(framer.next_frame(), Ok(None));
        assert!(!holds(&framer));
        framer.feed(&frame[9..]);
        assert!(holds(&framer));
        assert_eq!(framer.next_frame().map(|got| got.is_some()), Ok(true));
        assert!(!holds(&framer));
        assert_eq!(framer.buffer, b"");
    }

    #[test]
    fn a_wiping_framer_zeroes_a_frame_once_cut() {
        let frame = encode(&"hunter2").unwrap_or_else(|err| panic!("{err}"));
        let mut framer = Framer::wiping();
        for _ in 0..3 {
            framer.feed(&frame);
        }
        assert_eq!(framer.next_frame().map(|got| got.is_some()), Ok(true));
        assert_eq!(framer.start, frame.len());
        assert!(framer.buffer[..frame.len()].iter().all(|&byte| byte == 0));
        assert_eq!(
            framer.buffer[frame.len()..],
            [&frame[..], &frame[..]].concat()
        );
    }

    #[test]
    fn a_wiped_frame_is_the_same_and_never_moved() {
        for text in ["", "a", "\u{1}é\n"] {
            let frame = encode_wiped(&text).unwrap_or_else(|err| panic!("{err}"));
            assert_eq!(Ok(frame.to_vec()), encode(&text));
            assert_eq!(frame.capacity(), frame.len());
        }
    }

    #[test]
    fn a_payload_over_the_limit_has_no_head() {
        assert_eq!(head(0), Ok([0; HEAD]));
        assert_eq!(head(MAX_FRAME), Ok([4, 0, 0, 0]));
        for len in [MAX_FRAME + 1, usize::MAX] {
            assert_eq!(head(len), Err(FrameError::TooLarge(len)));
        }
    }
}
