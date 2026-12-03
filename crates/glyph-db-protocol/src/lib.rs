//! What Glyph and its database helper `glyph-db` say to each other over
//! the helper's stdin and stdout: the messages, their framing and the
//! limits both sides keep.

mod answer;
mod framer;
mod message;
mod schema;

pub use answer::Answer;
pub use framer::{DecodeError, FrameError, Framer, MAX_FRAME, decode, encode, encode_wiped};
pub use message::{
    Access, AskId, BYTES_LIMIT, Cell, Class, ClientCertificate, Column, Commit, ERROR_LIMIT, Error,
    FilePath, FromHelper, KeyringItem, NAME_LIMIT, Of, Origin, PAGE_ROWS, PAGE_WEIGHT, ROW_WEIGHT,
    RunId, Server, SessionId, Sql, TEXT_LIMIT, TYPE_LIMIT, Target, TlsMode, ToHelper, Transaction,
    Tunnel, fit_row, row_weight,
};
pub use schema::{
    CATALOG_COLUMNS, Catalog, CatalogColumn, CatalogTable, ColumnInfo, Definable, EntryKind,
    FUNCTION_LIMIT, ForeignKey, Function, KeyKind, Keyword, LEVEL_LIMIT, Names, Objects, Part,
    Reference, SchemaEntry, SchemaRead, catalog, limited,
};
