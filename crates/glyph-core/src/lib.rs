pub mod change;
pub mod diff;
pub mod grapheme;
pub mod history;
pub mod line_table;
pub mod position;
pub mod search;
pub mod selection;
pub mod text;
pub mod transaction;

pub use change::{Assoc, ChangeError, ChangeSet, Edit, Operation};
pub use history::{DEFAULT_PAUSE, History, HistoryError, Revision};
pub use selection::{Direction, Range, Selection, SelectionError};
pub use text::{Rope, RopeBuilder, RopeSlice};
pub use transaction::Transaction;
