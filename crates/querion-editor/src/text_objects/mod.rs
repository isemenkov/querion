//! Text objects: ranges found from the syntax tree or the plain text
//! around a selection, and the surround edits built on them.

pub(crate) mod object;
pub(crate) mod scan;
pub(crate) mod surround;
