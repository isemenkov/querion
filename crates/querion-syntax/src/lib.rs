//! Tree-sitter parsing, highlighting, syntax selections and indentation
//! over a `Rope`: compiled-in grammars, incremental re-parse through
//! `InputEdit`s, highlight spans for a byte range, node and text object
//! ranges around a byte range, the indentation of a new line, the
//! outline of definitions, the blocks around a byte range and a
//! script's imports, exports and Vue component tags. Code of
//! another language inside a document (HTML in PHP, script and style in
//! HTML) parses as injection layers, each innermost one taking over the
//! bytes it covers. No threads and no I/O; callers run `parse` on a
//! worker.

mod block;
mod edit;
#[cfg(test)]
mod fixtures;
mod grammar;
mod highlight;
mod imports;
mod indent;
mod inject;
mod layers;
mod object;
mod parse;
mod symbol;

pub use block::code_blocks;
pub use edit::input_edits;
pub use grammar::{GRAMMARS, Grammar};
pub use highlight::{HIGHLIGHT_LINE_LIMIT, Highlight, Span, highlights};
pub use imports::{
    Exports, Import, Imported, ReExport, Registered, Script, component_key, component_tag_at,
    exports, script,
};
pub use indent::{Indent, LineIndent, indent_for_line, indent_for_newline};
pub use inject::LanguageNames;
pub use object::{TextObject, expand, shrink, text_object};
pub use parse::{Syntax, Tree, changed_bytes, parse, parse_until, parse_until_with, parse_with};
pub use symbol::{DETAIL_CHARS, SYMBOL_KINDS, SyntaxSymbol, folded, symbol_kind, symbols};
pub use tree_sitter::{InputEdit, Point};
