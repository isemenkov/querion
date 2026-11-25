//! What Glyph and its database helper `glyph-db` say to each other over
//! the helper's stdin and stdout: the messages, their framing and the
//! limits both sides keep.

mod framer;
mod message;

pub use framer::{DecodeError, FrameError, Framer, MAX_FRAME, decode, encode};
pub use message::{
    BYTES_LIMIT, Cell, Class, Column, ERROR_LIMIT, Error, FromHelper, NAME_LIMIT, Of, Origin,
    PAGE_ROWS, PAGE_WEIGHT, ROW_WEIGHT, RunId, SessionId, Sql, TEXT_LIMIT, TYPE_LIMIT, Target,
    ToHelper, fit_row, row_weight,
};
