//! SQL text cut into tokens and statements by the rules of the engines'
//! own clients. Text being typed, cut off or wrong is never an error:
//! what is not closed runs to the end.

mod lexer;
mod mysql;
mod postgres;
mod split;

pub use lexer::{Dialect, Kind, Token, Tokens, tokens};
pub use mysql::{MysqlAction, mysql_action};
pub use postgres::{Action, action};
pub use split::{Statement, statements};
