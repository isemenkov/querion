//! Tree-sitter parsing and highlighting over a `Rope`: compiled-in
//! grammars, incremental re-parse through `InputEdit`s and highlight
//! spans for a byte range. No threads and no I/O; callers run `parse` on
//! a worker.

mod edit;
mod grammar;
mod highlight;
mod parse;

pub use edit::input_edits;
pub use grammar::{GRAMMARS, Grammar};
pub use highlight::{HIGHLIGHT_LINE_LIMIT, Highlight, Span, highlights};
pub use parse::{Syntax, Tree, parse};
pub use tree_sitter::{InputEdit, Point};
