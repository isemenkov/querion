use std::path::PathBuf;

use glyph_core::{Revision, Rope};

use crate::document::DocumentId;

/// An effect that needs I/O; the binary carries it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Open {
        path: PathBuf,
    },
    /// `version` and `revision` are the document's version and history
    /// revision `text` was taken at; the history is sealed then, so later
    /// edits start a new revision.
    Save {
        document: DocumentId,
        version: u64,
        revision: Revision,
        path: PathBuf,
        text: Rope,
    },
    Quit {
        force: bool,
    },
}
