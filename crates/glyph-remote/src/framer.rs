use std::error::Error;
use std::fmt;

/// The largest packet accepted: OpenSSH sends at most 256 KiB, this
/// leaves room for other servers without trusting any length.
pub const MAX_PACKET: usize = 4 * 1024 * 1024;

/// A length prefix over [`MAX_PACKET`]: the stream cannot be trusted
/// after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    TooLarge(usize),
    Empty,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(len) => write!(f, "sftp packet of {len} bytes is over {MAX_PACKET}"),
            Self::Empty => f.write_str("empty sftp packet"),
        }
    }
}

impl Error for FrameError {}

/// Cuts a byte stream into SFTP packet payloads, each after its `u32`
/// length.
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
        self.buffer.extend_from_slice(bytes);
    }

    /// The next whole payload, `None` until one is complete.
    ///
    /// # Errors
    ///
    /// When a length is zero or over [`MAX_PACKET`]; the framer is
    /// useless afterwards.
    pub fn next_packet(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        let rest = &self.buffer[self.start..];
        let Some(head) = rest.get(..4) else {
            return Ok(None);
        };
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if len == 0 {
            return Err(FrameError::Empty);
        }
        if len > MAX_PACKET {
            return Err(FrameError::TooLarge(len));
        }
        let Some(payload) = rest.get(4..4 + len) else {
            return Ok(None);
        };
        let payload = payload.to_vec();
        self.start += 4 + len;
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
    fn read_packets_leave_the_buffer() {
        let packet = [0, 0, 0, 3, 1, 2, 3];
        let mut framer = Framer::new();
        for _ in 0..100 {
            framer.feed(&packet);
            framer.feed(&packet[..2]);
            assert_eq!(framer.next_packet(), Ok(Some(vec![1, 2, 3])));
            assert_eq!(framer.buffer.len(), 2);
            framer.feed(&packet[2..]);
            assert_eq!(framer.next_packet(), Ok(Some(vec![1, 2, 3])));
            assert_eq!(framer.buffer.len(), 0);
        }
    }
}
