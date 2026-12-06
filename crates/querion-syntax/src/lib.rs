//! Tree-sitter parsing, highlighting, syntax selections and indentation
//! over a `Rope`: compiled-in grammars (SQL, JSON, TOML), incremental
//! re-parse through `InputEdit`s, highlight spans for a byte range, node
//! and text object ranges around a byte range and the indentation of a
//! new line. One parse tree per document. No threads and no I/O; callers
//! run `parse` on a worker.

mod edit;
#[cfg(test)]
mod fixtures;
mod grammar;
mod highlight;
mod indent;
mod object;
mod parse;

pub use edit::input_edits;
pub use grammar::{GRAMMARS, Grammar};
pub use highlight::{HIGHLIGHT_LINE_LIMIT, Highlight, Span, highlights};
pub use indent::{Indent, LineIndent, indent_for_line, indent_for_newline};
pub use object::{TextObject, expand, shrink, text_object};
pub use parse::{Syntax, Tree, changed_bytes, parse};
pub use tree_sitter::{InputEdit, Point};
