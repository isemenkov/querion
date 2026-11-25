//! What Glyph and its database helper `glyph-db` say to each other over
//! the helper's stdin and stdout: the messages, their framing and the
//! limits both sides keep.

mod answer;
mod framer;
mod message;

pub use answer::Answer;
pub use framer::{DecodeError, FrameError, Framer, MAX_FRAME, decode, encode, encode_wiped};
pub use message::{
    AskId, BYTES_LIMIT, Cell, Class, ClientCertificate, Column, ERROR_LIMIT, Error, FilePath,
    FromHelper, KeyringItem, NAME_LIMIT, Of, Origin, PAGE_ROWS, PAGE_WEIGHT, ROW_WEIGHT, RunId,
    Server, SessionId, Sql, TEXT_LIMIT, TYPE_LIMIT, Target, TlsMode, ToHelper, fit_row, row_weight,
};
