//! What Querion and its database helper `querion-db` say to each other over
//! the helper's stdin and stdout: the messages, their framing and the
//! limits both sides keep.

mod answer;
mod framer;
mod message;
mod schema;

pub use answer::Answer;
pub use framer::{DecodeError, FrameError, Framer, MAX_FRAME, decode, encode, encode_wiped};
pub use message::{
    Access, Address, Apply, AskId, BYTES_LIMIT, Cell, Change, Class, ClientCertificate, Column,
    Commit, Datum, Docker, ERROR_LIMIT, EditColumn, Engine, Error, Export, FilePath, Format,
    FromHelper, KeyringDocker, KeyringItem, NAME_LIMIT, Of, Origin, PAGE_ROWS, PAGE_WEIGHT,
    ROW_WEIGHT, ReadBack, RunId, Server, SessionId, Set, Sql, TEXT_LIMIT, TYPE_LIMIT, Table,
    Target, TlsMode, ToHelper, Transaction, Tunnel, Value, Way, fit_row, row_weight,
};
pub use schema::{
    CATALOG_COLUMNS, Catalog, CatalogColumn, CatalogTable, ColumnInfo, Constraints, Definable,
    EntryKind, FUNCTION_LIMIT, ForeignKey, Function, KeyKind, Keyword, LEVEL_LIMIT, Names, Objects,
    Part, Reference, SchemaEntry, SchemaRead, catalog, limited,
};
