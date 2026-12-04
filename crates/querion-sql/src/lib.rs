//! SQL text cut into tokens and statements by the rules of the engines'
//! own clients, and what a cursor in a statement is at. Text being
//! typed, cut off or wrong is never an error: what is not closed runs to
//! the end.

mod context;
mod danger;
mod lexer;
mod mysql;
mod postgres;
mod split;
mod transaction;

pub use context::{Context, Output, Place, Relation, Source, context, quote_name, same_name};
pub use danger::{Danger, danger};
pub use lexer::{Dialect, Kind, Token, Tokens, tokens};
pub use mysql::{MysqlAction, mysql_action, mysql_commits};
pub use postgres::{Action, action};
pub use split::{Statement, statement_at, statements, statements_in};
pub use transaction::{begins_transaction, controls_transaction, ends_transaction};
