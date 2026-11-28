use crate::lexer::{Dialect, Kind, Token, tokens};

/// What a statement may do to more than was meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Danger {
    /// An `UPDATE` without a `WHERE` of its own: every row of its table.
    UpdateAll,
    /// A `DELETE` without a `WHERE` of its own.
    DeleteAll,
    Drop,
    Truncate,
    /// An `ALTER` that drops a part.
    AlterDrop,
}

/// The words before an `UPDATE` or `DELETE` that make it a part of
/// another statement: a lock, a trigger's event, a foreign key's action,
/// an upsert, a privilege.
const NOT_A_STATEMENT: [&str; 11] = [
    "for", "on", "do", "key", "then", "before", "after", "of", "or", "grant", "revoke",
];

/// The first danger of one statement, by its keywords and the parentheses
/// they stand in. What is in strings, quoted names and comments is not
/// read; statements a routine's body holds as a string are not seen.
#[must_use]
pub fn danger(sql: &str, dialect: Dialect) -> Option<Danger> {
    let counted: Vec<(Kind, &str)> = tokens(sql, dialect)
        .filter(Token::counts)
        .map(|token| (token.kind, &sql[token.range]))
        .collect();
    let word = |at: usize, any: &[&str]| {
        counted.get(at).is_some_and(|&(kind, text)| {
            kind == Kind::Word && any.iter().any(|one| text.eq_ignore_ascii_case(one))
        })
    };
    let first = counted
        .iter()
        .position(|&(kind, _)| kind != Kind::Open)
        .unwrap_or(counted.len());
    if word(first, &["drop"]) {
        return Some(Danger::Drop);
    }
    if word(first, &["truncate"]) {
        return Some(Danger::Truncate);
    }
    if word(first, &["alter"]) && level(&counted[first..]).any(|at| word(first + at, &["drop"])) {
        return Some(Danger::AlterDrop);
    }
    for (at, &(kind, text)) in counted.iter().enumerate() {
        if kind != Kind::Word {
            continue;
        }
        let danger = if text.eq_ignore_ascii_case("update") {
            Danger::UpdateAll
        } else if text.eq_ignore_ascii_case("delete") {
            Danger::DeleteAll
        } else {
            continue;
        };
        let part = at.checked_sub(1).is_some_and(|before| {
            word(before, &NOT_A_STATEMENT) || counted[before] == (Kind::Other, ",")
        });
        if part {
            continue;
        }
        let rest = &counted[at + 1..];
        if !level(rest)
            .any(|at| rest[at].0 == Kind::Word && rest[at].1.eq_ignore_ascii_case("where"))
        {
            return Some(danger);
        }
    }
    None
}

/// The places of the tokens at the level of the first, up to where that
/// level or its statement ends.
fn level<'a>(counted: &'a [(Kind, &str)]) -> impl Iterator<Item = usize> + 'a {
    let mut depth = 0usize;
    counted
        .iter()
        .enumerate()
        .map_while(move |(at, &(kind, _))| match kind {
            Kind::Open => {
                depth += 1;
                Some(None)
            }
            Kind::Close | Kind::Semicolon if depth == 0 => None,
            Kind::Close => {
                depth -= 1;
                Some(None)
            }
            _ => Some((depth == 0).then_some(at)),
        })
        .flatten()
}
