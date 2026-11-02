use std::path::PathBuf;

use glyph_core::Rope;

use crate::document::DocumentId;

/// An effect that needs I/O; the binary carries it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Open {
        path: PathBuf,
    },
    /// `version` is the document's version `text` was taken at.
    Save {
        document: DocumentId,
        version: u64,
        path: PathBuf,
        text: Rope,
    },
    Quit {
        force: bool,
    },
}
