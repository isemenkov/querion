use std::error::Error;
use std::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;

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
}

impl Framer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds bytes read from the stream, split anywhere.
    pub fn feed(&mut self, bytes: &[u8]) {
        if self.start == self.buffer.len() {
            self.buffer.clear();
            self.start = 0;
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
        self.start += HEAD + len;
        if self.start > self.buffer.len() / 2 {
            self.buffer.drain(..self.start);
            self.start = 0;
        }
        Ok(Some(payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payload_over_the_limit_has_no_head() {
        assert_eq!(head(0), Ok([0; HEAD]));
        assert_eq!(head(MAX_FRAME), Ok([4, 0, 0, 0]));
        for len in [MAX_FRAME + 1, usize::MAX] {
            assert_eq!(head(len), Err(FrameError::TooLarge(len)));
        }
    }
}
