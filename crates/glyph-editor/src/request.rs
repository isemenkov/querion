use std::path::PathBuf;

use glyph_core::{Revision, Rope};

use crate::document::DocumentId;

/// An effect that needs I/O; the binary carries it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// `path` as typed: absolute, relative to the working directory or
    /// starting with `~/`.
    Open {
        path: PathBuf,
    },
    /// `version` and `revision` are the document's version and history
    /// revision `text` was taken at; the history is sealed then, so later
    /// edits start a new revision. `force` writes over a file changed on
    /// disk. `rename` saves to `path` as typed, which the document takes on
    /// success; an existing file there is kept unless `force`.
    Save {
        document: DocumentId,
        version: u64,
        revision: Revision,
        path: PathBuf,
        text: Rope,
        force: bool,
        rename: bool,
    },
    /// Exit once running saves finish, unless `force` is false and a
    /// document is still modified then.
    Quit {
        force: bool,
    },
    OpenLog,
}
