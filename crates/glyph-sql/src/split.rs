use std::ops::Range;

use crate::lexer::{Dialect, Kind, Token, tokens};

/// A statement of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    /// In bytes, without its semicolon and the space and comments around
    /// it.
    pub range: Range<usize>,
    /// Its first word, after any `(` it starts with.
    pub keyword: Option<Range<usize>>,
}

/// The statements of a text; an empty one is none, and a client's command
/// none either.
#[must_use]
pub fn statements(sql: &str, dialect: Dialect) -> Vec<Statement> {
    let mut found = Vec::new();
    let mut rules = Rules::new(dialect);
    let mut open: Option<Statement> = None;
    let mut leading = true;
    for token in tokens(sql, dialect).filter(Token::counts) {
        let text = &sql[token.range.clone()];
        if token.kind == Kind::Command {
            found.extend(open.take());
            continue;
        }
        if rules.ends(token.kind, text) {
            found.extend(open.take());
            rules = Rules::new(dialect);
            leading = true;
            continue;
        }
        let statement = open.get_or_insert(Statement {
            range: token.range.clone(),
            keyword: None,
        });
        statement.range.end = token.range.end;
        if leading && token.kind == Kind::Word {
            statement.keyword = Some(token.range);
        }
        leading &= token.kind == Kind::Open;
    }
    found.extend(open);
    found
}

/// The statement a cursor at byte `at` runs: the one it is in or right
/// after; between two, the one before when it ends on the cursor's line,
/// else the next one.
#[must_use]
pub fn statement_at(sql: &str, dialect: Dialect, at: usize) -> Option<Statement> {
    let at = sql.floor_char_boundary(at);
    let found = statements(sql, dialect);
    let next = found.partition_point(|statement| statement.range.end < at);
    if let Some(statement) = found.get(next)
        && statement.range.start <= at
    {
        return Some(statement.clone());
    }
    let before = next.checked_sub(1).map(|at| &found[at]);
    if let Some(before) = before
        && !sql[before.range.end..at].contains('\n')
    {
        return Some(before.clone());
    }
    found.get(next).cloned()
}

/// The parts of the statements the bytes `range` cover, each cut to it
/// and without the space around it, in order.
#[must_use]
pub fn statements_in(sql: &str, dialect: Dialect, range: Range<usize>) -> Vec<Range<usize>> {
    let (from, to) = (
        sql.floor_char_boundary(range.start),
        sql.floor_char_boundary(range.end),
    );
    statements(sql, dialect)
        .into_iter()
        .filter_map(|statement| {
            let start = statement.range.start.max(from);
            let end = statement.range.end.min(to);
            let part = sql.get(start..end)?;
            let lead = part.len() - part.trim_start().len();
            let trimmed = part.trim();
            (!trimmed.is_empty()).then(|| start + lead..start + lead + trimmed.len())
        })
        .collect()
}

/// What tells the semicolon that ends a statement from those in it.
pub(crate) enum Rules {
    Postgres(Postgres),
    Sqlite(Sqlite),
    /// The `mysql` client's: every delimiter ends one, which is why
    /// routines are written under `DELIMITER`.
    Mysql,
}

impl Rules {
    pub(crate) fn new(dialect: Dialect) -> Self {
        match dialect {
            Dialect::Postgres => Self::Postgres(Postgres::default()),
            Dialect::Sqlite => Self::Sqlite(Sqlite::Start),
            Dialect::Mysql => Self::Mysql,
        }
    }

    /// Takes a token that counts; true when it ends the statement.
    pub(crate) fn ends(&mut self, kind: Kind, text: &str) -> bool {
        match self {
            Self::Postgres(rules) => rules.ends(kind, text),
            Self::Sqlite(rules) => rules.ends(kind, text),
            Self::Mysql => kind == Kind::Semicolon,
        }
    }
}

/// psql's rules: not within parentheses, and not within the `BEGIN` and
/// `END` of a function or procedure being created.
#[derive(Default)]
pub(crate) struct Postgres {
    parens: usize,
    routine: Routine,
    blocks: usize,
}

/// How much of `CREATE [OR REPLACE] {FUNCTION | PROCEDURE}` was there.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Routine {
    #[default]
    Start,
    Create,
    Or,
    Replace,
    Yes,
    No,
}

impl Postgres {
    fn ends(&mut self, kind: Kind, text: &str) -> bool {
        match kind {
            Kind::Open => self.parens += 1,
            Kind::Close => self.parens = self.parens.saturating_sub(1),
            Kind::Semicolon => return self.parens == 0 && self.blocks == 0,
            Kind::Word => self.word(text),
            _ => {}
        }
        false
    }

    fn word(&mut self, word: &str) {
        let is = |what: &str| word.eq_ignore_ascii_case(what);
        self.routine = match self.routine {
            Routine::Start if is("create") => Routine::Create,
            Routine::Create if is("or") => Routine::Or,
            Routine::Or if is("replace") => Routine::Replace,
            Routine::Create | Routine::Replace if is("function") || is("procedure") => Routine::Yes,
            Routine::Yes => Routine::Yes,
            _ => Routine::No,
        };
        if self.routine != Routine::Yes || self.parens > 0 {
            return;
        }
        // CASE ends with END as well.
        if is("begin") || (is("case") && self.blocks > 0) {
            self.blocks += 1;
        } else if is("end") {
            self.blocks = self.blocks.saturating_sub(1);
        }
    }
}

/// The rules of `sqlite3_complete`: a trigger being created ends at the
/// semicolon after the `END` that follows a semicolon.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sqlite {
    Start,
    Explain,
    Create,
    Plain,
    Trigger,
    /// After a semicolon of a trigger.
    Semicolon,
    /// After the `END` that follows one.
    End,
}

impl Sqlite {
    fn ends(&mut self, kind: Kind, text: &str) -> bool {
        let is = |what: &str| kind == Kind::Word && text.eq_ignore_ascii_case(what);
        let semicolon = kind == Kind::Semicolon;
        if semicolon && !matches!(self, Self::Trigger | Self::Semicolon) {
            return true;
        }
        *self = match *self {
            Self::Start if is("explain") => Self::Explain,
            Self::Explain if is("query") || is("plan") => Self::Explain,
            Self::Start | Self::Explain if is("create") => Self::Create,
            Self::Create if is("temp") || is("temporary") => Self::Create,
            Self::Create if is("trigger") => Self::Trigger,
            Self::Start | Self::Explain | Self::Create | Self::Plain => Self::Plain,
            Self::Trigger | Self::Semicolon if semicolon => Self::Semicolon,
            Self::Semicolon if is("end") => Self::End,
            Self::Trigger | Self::Semicolon | Self::End => Self::Trigger,
        };
        false
    }
}
