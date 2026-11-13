use std::error::Error;
use std::fmt;

/// The largest body a message may have.
pub const MAX_BODY: usize = 64 * 1024 * 1024;

/// Header bytes kept while looking for the blank line that ends them.
const MAX_HEADER: usize = 8 * 1024;

const LENGTH: &[u8] = b"Content-Length";
const END: &[u8] = b"\r\n\r\n";

/// Why bytes of the stream were skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// A header that is not `Name: value`, or a `Content-Length` that is
    /// not a number; the text as read.
    BadHeader(String),
    MissingLength,
    /// No blank line within `MAX_HEADER` bytes.
    HeaderTooLong,
    /// A body over `MAX_BODY` bytes; it is skipped.
    TooLarge(usize),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadHeader(header) => write!(f, "bad message header {header:?}"),
            Self::MissingLength => f.write_str("message header without Content-Length"),
            Self::HeaderTooLong => write!(f, "message header over {MAX_HEADER} bytes"),
            Self::TooLarge(len) => write!(f, "message of {len} bytes is over {MAX_BODY}"),
        }
    }
}

impl Error for FrameError {}

/// `Content-Length` framing of the base protocol, both ways.
#[derive(Debug, Default)]
pub struct Framer {
    buffer: Vec<u8>,
    /// Bytes of a skipped body still to come.
    skip: usize,
}

impl Framer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The whole message bodies `bytes` completes, in order; the stream
    /// may be split anywhere. After a bad header the bytes up to the next
    /// `Content-Length` are dropped.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Result<Vec<u8>, FrameError>> {
        let skipped = self.skip.min(bytes.len());
        self.skip -= skipped;
        self.buffer.extend_from_slice(&bytes[skipped..]);
        let mut out = Vec::new();
        while let Some(item) = self.next() {
            out.push(item);
        }
        out
    }

    fn next(&mut self) -> Option<Result<Vec<u8>, FrameError>> {
        let Some(end) = find(&self.buffer, END) else {
            if self.buffer.len() > MAX_HEADER {
                self.resync(1);
                return Some(Err(FrameError::HeaderTooLong));
            }
            return None;
        };
        let length = match header_length(&self.buffer[..end]) {
            Ok(length) => length,
            Err(error) => {
                self.resync(end + END.len());
                return Some(Err(error));
            }
        };
        let start = end + END.len();
        if length > MAX_BODY {
            let present = self.buffer.len() - start;
            self.skip = length.saturating_sub(present);
            self.buffer.drain(..start + length.min(present));
            return Some(Err(FrameError::TooLarge(length)));
        }
        if self.buffer.len() - start < length {
            return None;
        }
        let body = self.buffer[start..start + length].to_vec();
        self.buffer.drain(..start + length);
        Some(Ok(body))
    }

    /// Drops the buffer up to the next `Content-Length` after its start;
    /// without one, all but a tail that may be the start of one, and at
    /// least `min` bytes.
    fn resync(&mut self, min: usize) {
        let next = find(self.buffer.get(1..).unwrap_or_default(), LENGTH).map(|at| at + 1);
        let cut =
            next.unwrap_or_else(|| self.buffer.len().saturating_sub(LENGTH.len() - 1).max(min));
        self.buffer.drain(..cut.min(self.buffer.len()));
    }
}

/// `body` with its header.
#[must_use]
pub fn frame(body: &[u8]) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    out
}

fn header_length(header: &[u8]) -> Result<usize, FrameError> {
    let mut length = None;
    for line in header.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let bad = || FrameError::BadHeader(String::from_utf8_lossy(line).into_owned());
        let colon = line.iter().position(|&b| b == b':').ok_or_else(bad)?;
        let (name, value) = (&line[..colon], &line[colon + 1..]);
        if name.eq_ignore_ascii_case(LENGTH) {
            let value = std::str::from_utf8(value).map_err(|_| bad())?.trim();
            length = Some(value.parse::<usize>().map_err(|_| bad())?);
        }
    }
    length.ok_or(FrameError::MissingLength)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn bodies(framer: &mut Framer, bytes: &[u8]) -> Vec<Result<String, FrameError>> {
        framer
            .feed(bytes)
            .into_iter()
            .map(|item| item.map(|body| String::from_utf8_lossy(&body).into_owned()))
            .collect()
    }

    fn ok(texts: &[&str]) -> Vec<Result<String, FrameError>> {
        texts.iter().map(|text| Ok((*text).to_owned())).collect()
    }

    #[test]
    fn frames_round_trip() {
        let mut framer = Framer::new();
        let mut stream = frame(b"{\"a\":1}");
        stream.extend(frame(b""));
        stream.extend(frame("{\"é\":2}".as_bytes()));
        assert_eq!(
            bodies(&mut framer, &stream),
            ok(&["{\"a\":1}", "", "{\"é\":2}"])
        );
        assert_eq!(frame(b"xy"), b"Content-Length: 2\r\n\r\nxy");
    }

    #[test]
    fn other_headers_and_any_case_are_read() {
        let mut framer = Framer::new();
        let stream = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length:  3 \r\n\r\nabc";
        assert_eq!(bodies(&mut framer, stream), ok(&["abc"]));
    }

    #[test]
    fn every_split_of_a_short_stream_gives_the_same_bodies() {
        let mut stream = frame(b"{}");
        stream.extend(frame(b"[1,2]"));
        stream.extend(frame(b"null"));
        for at in 0..=stream.len() {
            let mut framer = Framer::new();
            let mut got = bodies(&mut framer, &stream[..at]);
            got.extend(bodies(&mut framer, &stream[at..]));
            assert_eq!(got, ok(&["{}", "[1,2]", "null"]), "split at {at}");
        }
    }

    #[test]
    fn a_bad_header_resyncs_at_the_next_length() {
        let mut framer = Framer::new();
        let mut stream = b"garbage\r\n\r\n".to_vec();
        stream.extend(frame(b"ok"));
        assert_eq!(
            bodies(&mut framer, &stream),
            vec![
                Err(FrameError::BadHeader("garbage".to_owned())),
                Ok("ok".to_owned())
            ]
        );
        let mut stream = b"Content-Length: x\r\n\r\n".to_vec();
        stream.extend(frame(b"ok"));
        assert_eq!(
            bodies(&mut framer, &stream),
            vec![
                Err(FrameError::BadHeader("Content-Length: x".to_owned())),
                Ok("ok".to_owned())
            ]
        );
        let mut stream = b"Content-Type: a\r\n\r\n".to_vec();
        stream.extend(frame(b"ok"));
        assert_eq!(
            bodies(&mut framer, &stream),
            vec![Err(FrameError::MissingLength), Ok("ok".to_owned())]
        );
    }

    #[test]
    fn a_header_without_end_is_dropped_past_the_limit() {
        let mut framer = Framer::new();
        let junk = vec![b'x'; MAX_HEADER + 1];
        assert_eq!(
            bodies(&mut framer, &junk),
            vec![Err(FrameError::HeaderTooLong)]
        );
        assert!(framer.buffer.len() < LENGTH.len());
        assert_eq!(
            bodies(&mut framer, &frame(b"ok")),
            vec![Err(FrameError::MissingLength), Ok("ok".to_owned())]
        );
        let mut alone = Framer::new();
        assert_eq!(
            bodies(&mut alone, b"Content-Length: x\r\n\r\n"),
            vec![Err(FrameError::BadHeader("Content-Length: x".to_owned()))]
        );
        assert_eq!(alone.buffer, Vec::<u8>::new());
        assert_eq!(bodies(&mut alone, &frame(b"ok")), ok(&["ok"]));
    }

    #[test]
    fn an_oversize_body_is_skipped_across_feeds() {
        let mut framer = Framer::new();
        let length = MAX_BODY + 10;
        let header = format!("Content-Length: {length}\r\n\r\n");
        assert_eq!(
            bodies(&mut framer, header.as_bytes()),
            vec![Err(FrameError::TooLarge(length))]
        );
        assert_eq!(bodies(&mut framer, &vec![b'{'; MAX_BODY]), Vec::new());
        let mut rest = vec![b'}'; 10];
        rest.extend(frame(b"ok"));
        assert_eq!(bodies(&mut framer, &rest), ok(&["ok"]));
    }

    #[test]
    fn the_largest_body_is_64_mib() {
        let mut framer = Framer::new();
        assert_eq!(
            bodies(&mut framer, b"Content-Length: 67108864\r\n\r\n"),
            Vec::new()
        );
        let mut framer = Framer::new();
        assert_eq!(
            bodies(&mut framer, b"Content-Length: 67108865\r\n\r\n"),
            vec![Err(FrameError::TooLarge(67_108_865))]
        );
    }

    #[test]
    fn a_header_of_8192_bytes_waits_for_its_end() {
        let mut framer = Framer::new();
        assert_eq!(bodies(&mut framer, &[b'x'; 8192]), Vec::new());
        assert_eq!(framer.buffer.len(), 8192);
        assert_eq!(
            bodies(&mut framer, b"x"),
            vec![Err(FrameError::HeaderTooLong)]
        );
    }

    #[test]
    fn a_short_bad_header_is_dropped_whole() {
        let mut framer = Framer::new();
        assert_eq!(
            bodies(&mut framer, b"x\r\n\r\n"),
            vec![Err(FrameError::BadHeader("x".to_owned()))]
        );
        assert_eq!(framer.buffer, Vec::<u8>::new());
        assert_eq!(bodies(&mut framer, &frame(b"ok")), ok(&["ok"]));
    }

    #[test]
    fn an_oversize_body_partly_present_is_skipped() {
        let mut framer = Framer::new();
        assert_eq!(
            bodies(&mut framer, b"Content-Length: 67108865\r\n\r\n{{{{{"),
            vec![Err(FrameError::TooLarge(67_108_865))]
        );
        assert_eq!(framer.buffer, Vec::<u8>::new());
        let mut rest = vec![b'}'; 67_108_860];
        rest.extend(frame(b"ok"));
        assert_eq!(bodies(&mut framer, &rest), ok(&["ok"]));
    }

    #[test]
    fn errors_name_the_fact() {
        assert_eq!(
            FrameError::BadHeader("x".to_owned()).to_string(),
            "bad message header \"x\""
        );
        assert_eq!(
            FrameError::MissingLength.to_string(),
            "message header without Content-Length"
        );
        assert_eq!(
            FrameError::HeaderTooLong.to_string(),
            "message header over 8192 bytes"
        );
        assert_eq!(
            FrameError::TooLarge(7).to_string(),
            format!("message of 7 bytes is over {MAX_BODY}")
        );
    }

    proptest! {
        #[test]
        fn any_split_gives_the_same_bodies(
            texts in proptest::collection::vec("[a-z{}\\r\\n:é]{0,40}", 0..6),
            cuts in proptest::collection::vec(0usize..400, 0..8),
        ) {
            let stream: Vec<u8> = texts.iter().flat_map(|text| frame(text.as_bytes())).collect();
            let mut cuts: Vec<usize> = cuts.into_iter().map(|cut| cut.min(stream.len())).collect();
            cuts.push(0);
            cuts.push(stream.len());
            cuts.sort_unstable();
            let mut framer = Framer::new();
            let mut got = Vec::new();
            for pair in cuts.windows(2) {
                got.extend(bodies(&mut framer, &stream[pair[0]..pair[1]]));
            }
            let expected: Vec<Result<String, FrameError>> =
                texts.into_iter().map(Ok).collect();
            prop_assert_eq!(got, expected);
        }
    }
}
