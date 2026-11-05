mod command;
pub mod commands;
mod cursor;
mod document;
mod editor;
mod error;
mod input;
mod keymap;
mod mode;
mod motion;
mod prompt;
mod register;
mod request;
mod select;
mod typed;
mod view;

pub use command::{Command, Context, Invocation, Registry};
pub use cursor::{cursor_position, grapheme_column};
pub use document::{
    Document, DocumentId, Encoding, FileText, LineEnding, ReadOnly, WHOLE_FILE_LIMIT,
};
pub use editor::{Editor, MAX_HELD};
pub use error::EditorError;
pub use input::{INSERT_REGISTER, KeyPress, MAX_COUNT, Pending, REGISTER_PREFIX};
pub use keymap::{Keymap, Lookup};
pub use mode::Mode;
pub use prompt::{HISTORY_LEN, Prompt, PromptKind};
pub use register::{
    BLACK_HOLE, CLIPBOARD, ClipText, DEFAULT_REGISTER, PRIMARY, Registers, SelectionTarget,
    is_register,
};
pub use request::{PasteError, Request};
pub use typed::{ArgKind, Line, TypedCommand, typed_commands};
pub use view::{View, ViewId};
