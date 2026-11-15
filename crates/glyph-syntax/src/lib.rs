//! Tree-sitter parsing, highlighting, syntax selections and indentation
//! over a `Rope`: compiled-in grammars, incremental re-parse through
//! `InputEdit`s, highlight spans for a byte range, node and text object
//! ranges around a byte range, the indentation of a new line and the
//! outline of definitions. No threads and no I/O; callers run `parse`
//! on a worker.

mod edit;
mod grammar;
mod highlight;
mod indent;
mod object;
mod parse;
mod symbol;

pub use edit::input_edits;
pub use grammar::{GRAMMARS, Grammar};
pub use highlight::{HIGHLIGHT_LINE_LIMIT, Highlight, Span, highlights};
pub use indent::{Indent, indent_for_newline};
pub use object::{TextObject, expand, shrink, text_object};
pub use parse::{Syntax, Tree, changed_bytes, parse, parse_until};
pub use symbol::{DETAIL_CHARS, SYMBOL_KINDS, SyntaxSymbol, folded, symbol_kind, symbols};
pub use tree_sitter::{InputEdit, Point};
