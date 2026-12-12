use std::ops::Range;

use crate::lexer::{Dialect, Kind, Token, tokens};
use crate::split::Rules;

/// What fits at a cursor in a statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// Nothing: in a string, comment, number or parameter, or where a
    /// new name is given.
    Nothing,
    /// A keyword: at the start of a statement, after a table.
    Keyword,
    /// A schema, table, view or CTE.
    Table,
    /// After `qualifier.`, its names outermost first; `table` where a
    /// table goes.
    Member { qualifier: Vec<String>, table: bool },
    /// An expression; `join` is the source an `ON` right before the
    /// cursor joins.
    Expression { join: Option<usize> },
    /// The column list of `INSERT INTO t (…)`: the source of `t` and the
    /// columns listed already.
    Columns { table: usize, listed: Vec<String> },
}

/// A column a subquery or CTE gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Name(String),
    /// `*`, or `q.*` with `q`.
    All(Option<String>),
}

/// What a source of rows is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Relation {
    /// A table, view or function: its name's parts, schema first.
    Table(Vec<String>),
    /// A subquery, or the CTE `name`, with its own sources.
    Derived {
        name: Option<String>,
        columns: Vec<Output>,
        sources: Vec<Source>,
    },
}

/// A table, subquery or CTE a query reads, by its alias.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub alias: Option<String>,
    pub relation: Relation,
    /// Queries out from the cursor's: 0 for its own.
    pub depth: usize,
}

impl Source {
    /// The name a qualifier calls it by.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.alias.as_deref().or(match &self.relation {
            Relation::Table(parts) => parts.last().map(String::as_str),
            Relation::Derived { name, .. } => name.as_deref(),
        })
    }
}

/// What a cursor in a statement is at. Names are as the engine reads
/// them: unquoted, and folded to lower case on PostgreSQL unless quoted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub place: Place,
    /// The sources the cursor sees, its own query's first.
    pub sources: Vec<Source>,
    /// The CTEs it sees.
    pub ctes: Vec<String>,
    /// Bytes of the word up to the cursor.
    pub word: Range<usize>,
}

/// Whether two names read as above are the same name to the engine.
#[must_use]
pub fn same_name(dialect: Dialect, a: &str, b: &str) -> bool {
    match dialect {
        Dialect::Postgres => a == b,
        Dialect::Mysql | Dialect::Sqlite => a.eq_ignore_ascii_case(b),
    }
}

/// `name` as `dialect` takes it in a statement: as it is when plain and
/// not a `keyword`, else quoted.
#[must_use]
pub fn quote_name(name: &str, dialect: Dialect, keyword: bool) -> String {
    let plain = !keyword
        && !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| match dialect {
            Dialect::Postgres => c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_',
            Dialect::Mysql | Dialect::Sqlite => c.is_ascii_alphanumeric() || c == '_',
        });
    if plain {
        return name.to_owned();
    }
    let quote = if dialect == Dialect::Mysql { '`' } else { '"' };
    let mut text = String::with_capacity(name.len() + 2);
    text.push(quote);
    for c in name.chars() {
        if c == quote {
            text.push(quote);
        }
        text.push(c);
    }
    text.push(quote);
    text
}

/// The context of a cursor at byte `at` of `sql`, in the statement it is
/// in. Unfinished statements give what is there.
#[must_use]
pub fn context(sql: &str, dialect: Dialect, at: usize) -> Context {
    let at = sql.floor_char_boundary(at.min(sql.len()));
    let all: Vec<Token> = tokens(sql, dialect).collect();
    let nothing = |word: Range<usize>| Context {
        place: Place::Nothing,
        sources: Vec::new(),
        ctes: Vec::new(),
        word,
    };
    let mut word = at..at;
    for token in &all {
        let Range { start, end } = token.range;
        if start >= at {
            break;
        }
        if end < at {
            continue;
        }
        let inside = at < end || !token.closed;
        match token.kind {
            Kind::Comment => {
                let line = sql[start..].starts_with("--") || sql[start..].starts_with('#');
                if inside || line {
                    return nothing(at..at);
                }
            }
            Kind::String | Kind::Name if inside => return nothing(at..at),
            Kind::Number | Kind::Parameter => return nothing(at..at),
            Kind::Word => word = start..at,
            _ => {}
        }
    }
    let toks = statement_tokens(sql, dialect, &all, at, &word);
    let prev = toks.iter().rposition(|tok| tok.range.end <= word.start);
    let mut scan = Scan::new(toks, dialect, prev);
    let end = scan.toks.len();
    scan.query(0, end, None, false);
    let (scope, place) = match prev {
        None => (0, Place::Keyword),
        Some(_) => scan
            .found
            .take()
            .unwrap_or((0, Place::Expression { join: None })),
    };
    let place = match prev {
        Some(dot) if scan.toks[dot].text == "." => match scan.qualifier(dot) {
            Some(qualifier) => Place::Member {
                qualifier,
                table: place == Place::Table,
            },
            None => Place::Nothing,
        },
        _ => place,
    };
    let (sources, ctes) = scan.visible(scope);
    Context {
        place,
        sources,
        ctes,
        word,
    }
}

#[derive(Debug, Clone)]
struct Tok<'a> {
    kind: Kind,
    range: Range<usize>,
    text: &'a str,
}

/// The tokens that count of the statement the cursor is in, without the
/// word being typed.
fn statement_tokens<'a>(
    sql: &'a str,
    dialect: Dialect,
    all: &[Token],
    at: usize,
    word: &Range<usize>,
) -> Vec<Tok<'a>> {
    let mut rules = Rules::new(dialect);
    let (mut begin, mut end) = (0, all.len());
    for (n, token) in all.iter().enumerate() {
        if !token.counts() {
            continue;
        }
        let ends = token.kind == Kind::Command || {
            let ends = rules.ends(token.kind, &sql[token.range.clone()]);
            if ends {
                rules = Rules::new(dialect);
            }
            ends
        };
        if !ends {
            continue;
        }
        if token.range.start >= at {
            end = n;
            break;
        }
        begin = n + 1;
    }
    all[begin..end]
        .iter()
        .filter(|token| {
            token.counts()
                && !matches!(token.kind, Kind::Executable | Kind::Command)
                && !(token.kind == Kind::Word
                    && token.range.start == word.start
                    && !word.is_empty())
        })
        .map(|token| Tok {
            kind: token.kind,
            range: token.range.clone(),
            text: &sql[token.range.clone()],
        })
        .collect()
}

/// `text` of a quoted name without its quotes.
fn unquote(text: &str) -> String {
    let text = text
        .strip_prefix("U&")
        .or_else(|| text.strip_prefix("u&"))
        .unwrap_or(text);
    let Some(open) = text.chars().next() else {
        return String::new();
    };
    let close = if open == '[' { ']' } else { open };
    let body = &text[open.len_utf8()..];
    let body = body.strip_suffix(close).unwrap_or(body);
    if open == '[' {
        return body.to_owned();
    }
    let doubled: String = [close, close].iter().collect();
    body.replace(&doubled, &close.to_string())
}

/// Words that end a table's alias or never are one.
const NOT_ALIAS: [&str; 8] = [
    "force",
    "ignore",
    "use",
    "tablesample",
    "partition",
    "lock",
    "natural",
    "straight_join",
];

/// Words that name the statement `EXPLAIN` explains; the words before
/// one are its options.
const EXPLAINED: [&str; 13] = [
    "select", "insert", "update", "delete", "replace", "merge", "values", "table", "create",
    "drop", "alter", "execute", "declare",
];

/// Words that never alias a select item without `AS`.
const NOT_ITEM_ALIAS: [&str; 14] = [
    "end", "null", "true", "false", "and", "or", "not", "else", "then", "is", "in", "like",
    "distinct", "all",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Clause {
    #[default]
    Start,
    Select,
    From,
    /// A join's `ON`, which a `,` ends.
    On,
    Expr,
    Into,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Want {
    #[default]
    Nothing,
    Table,
    /// A table's name being read; `dot` after a `.`.
    Name {
        parts: Vec<String>,
        dot: bool,
    },
    /// After a table, its source.
    After(usize),
    /// After its `AS`.
    Alias(usize),
    Aliased,
    /// After a join word such as `LEFT`, before its `JOIN`.
    Join,
}

/// Where the select items of a query are read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Items {
    #[default]
    Before,
    Reading,
    Read,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Cte {
    #[default]
    None,
    Name,
    After {
        name: String,
        columns: Option<Vec<String>>,
    },
    Body {
        name: String,
        columns: Option<Vec<String>>,
    },
    /// After a body, before `,` or the query.
    Between,
}

/// One query being read.
#[derive(Debug, Default)]
struct Query {
    first: Option<String>,
    clause: Clause,
    want: Want,
    cte: Cte,
    /// The select items' tokens, of the first `SELECT` only.
    items: Vec<Vec<usize>>,
    reading: Items,
    /// A `JOIN` waits for its table.
    joining: bool,
    /// The source the last `JOIN` brought, until its `ON`.
    joined: Option<usize>,
    /// The source whose `ON` is being read.
    on: Option<usize>,
    /// The last token was an `AS` that gives a name.
    naming: bool,
    last: Option<String>,
    /// The table of `INSERT INTO`.
    insert: Option<usize>,
    /// The subquery to come is `LATERAL`.
    lateral: bool,
    lead: Lead,
}

/// What comes before a statement's first word.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Lead {
    #[default]
    Nothing,
    /// An `EXPLAIN` and its options, waiting for the statement.
    Explain,
}

impl Query {
    /// Reads a token of a `WITH` list; true when it was one.
    fn cte_token(&mut self, word: Option<&str>, name: &mut Option<String>, text: &str) -> bool {
        match &mut self.cte {
            Cte::Name => {
                if word == Some("recursive") {
                    return true;
                }
                if let Some(name) = name.take() {
                    self.cte = Cte::After {
                        name,
                        columns: None,
                    };
                    return true;
                }
            }
            Cte::After { name, columns } if word == Some("as") => {
                self.cte = Cte::Body {
                    name: std::mem::take(name),
                    columns: columns.take(),
                };
                return true;
            }
            Cte::Body { .. } if matches!(word, Some("not" | "materialized")) => return true,
            Cte::Between if text == "," => {
                self.cte = Cte::Name;
                return true;
            }
            _ => {}
        }
        false
    }

    /// Reads a keyword that moves the clause; false when `word` is not one.
    fn keyword(&mut self, word: &str, start: bool) -> bool {
        match word {
            "with" if self.opens_ctes() => self.cte = Cte::Name,
            "with" => {}
            "ordinality" if self.last.as_deref() == Some("with") => {}
            "select" => {
                self.clause = Clause::Select;
                self.want = Want::Nothing;
                self.cte = Cte::None;
                if self.reading == Items::Before {
                    self.reading = Items::Reading;
                    self.items.push(Vec::new());
                }
            }
            "from" if self.last.as_deref() != Some("distinct") => {
                self.clause = Clause::From;
                self.want = Want::Table;
                self.stop_items();
                self.on = None;
            }
            "join" | "straight_join" => {
                self.clause = Clause::From;
                self.want = Want::Table;
                self.joining = true;
                self.on = None;
            }
            "inner" | "left" | "right" | "full" | "cross" | "natural" | "outer" => {
                match self.want {
                    Want::After(_) | Want::Aliased | Want::Join => self.want = Want::Join,
                    _ => self.want = Want::Nothing,
                }
                self.on = None;
            }
            "lateral" if self.want == Want::Table => self.lateral = true,
            "only" if self.want == Want::Table => {}
            "on" if self.last.as_deref() == Some("distinct") => {}
            "on" if self.first.as_deref() == Some("create") => self.want = Want::Table,
            "on" => {
                self.clause = Clause::On;
                self.want = Want::Nothing;
                self.on = self.joined.take();
            }
            "using" if self.first.as_deref() == Some("delete") && self.clause == Clause::From => {
                self.want = Want::Table;
            }
            "using" | "where" | "having" | "group" | "order" | "limit" | "offset" | "returning"
            | "window" | "qualify" | "fetch" | "values" | "set" | "for" => {
                self.clause = Clause::Expr;
                self.want = Want::Nothing;
                self.on = None;
                self.stop_items();
            }
            "into" => {
                self.clause = Clause::Into;
                self.want = Want::Table;
                self.stop_items();
            }
            "update" if start => {
                self.first.get_or_insert_with(|| "update".to_owned());
                self.clause = Clause::From;
                self.want = Want::Table;
            }
            "table" => {
                if self.clause == Clause::Start {
                    self.clause = Clause::From;
                }
                self.want = Want::Table;
            }
            "truncate" | "describe" | "desc" if start => {
                self.first.get_or_insert_with(|| word.to_owned());
                self.clause = Clause::From;
                self.want = Want::Table;
            }
            "union" | "intersect" | "except" | "minus" => {
                self.reading = Items::Read;
                self.clause = Clause::Start;
                self.want = Want::Nothing;
                self.on = None;
            }
            "as" => match self.want {
                Want::After(source) => {
                    self.want = Want::Alias(source);
                    self.naming = true;
                }
                _ => self.naming = self.clause == Clause::Select,
            },
            _ => return false,
        }
        true
    }

    /// Whether a `WITH` here starts a list of CTEs: at a statement's
    /// start, after the `AS` of a `CREATE`, or after an `INSERT`'s table.
    fn opens_ctes(&self) -> bool {
        match self.first.as_deref() {
            None => true,
            Some("create") => self.last.as_deref() == Some("as"),
            Some(_) => self.clause == Clause::Into && self.insert.is_some(),
        }
    }

    fn stop_items(&mut self) {
        if self.reading == Items::Reading {
            self.reading = Items::Read;
        }
    }

    fn collecting(&self) -> bool {
        self.clause == Clause::Select && self.reading == Items::Reading
    }

    fn place(&self) -> Place {
        if self.naming {
            return Place::Nothing;
        }
        match self.cte {
            Cte::Name => return Place::Nothing,
            Cte::After { .. } | Cte::Body { .. } => return Place::Keyword,
            Cte::None | Cte::Between => {}
        }
        match self.want {
            Want::Table | Want::Name { dot: true, .. } => Place::Table,
            Want::Alias(_) => Place::Nothing,
            Want::Name { .. } | Want::After(_) | Want::Aliased | Want::Join => Place::Keyword,
            Want::Nothing => match self.clause {
                Clause::Start | Clause::Into => Place::Keyword,
                Clause::Select | Clause::From | Clause::On | Clause::Expr => {
                    Place::Expression { join: None }
                }
            },
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Scope {
    parent: Option<usize>,
    /// A CTE's body or a subquery in `FROM`, which sees no outer table.
    closed: bool,
    /// The parent's source it is.
    becomes: Option<usize>,
    sources: Vec<Source>,
    ctes: Vec<(String, Vec<Output>, Vec<Source>)>,
    outputs: Vec<Output>,
}

struct Scan<'a> {
    toks: Vec<Tok<'a>>,
    /// For each `(`, its `)`, or the end when it has none.
    close: Vec<usize>,
    dialect: Dialect,
    prev: Option<usize>,
    scopes: Vec<Scope>,
    found: Option<(usize, Place)>,
}

impl<'a> Scan<'a> {
    fn new(toks: Vec<Tok<'a>>, dialect: Dialect, prev: Option<usize>) -> Self {
        let mut close = vec![toks.len(); toks.len()];
        let mut open = Vec::new();
        for (n, tok) in toks.iter().enumerate() {
            match tok.kind {
                Kind::Open => open.push(n),
                Kind::Close => {
                    if let Some(at) = open.pop() {
                        close[at] = n;
                    }
                }
                _ => {}
            }
        }
        Self {
            toks,
            close,
            dialect,
            prev,
            scopes: Vec::new(),
            found: None,
        }
    }

    fn snap(&mut self, scope: usize, place: Place) {
        if self.found.is_none() {
            self.found = Some((scope, place));
        }
    }

    fn keyword(&self, n: usize) -> Option<String> {
        let tok = self.toks.get(n)?;
        (tok.kind == Kind::Word).then(|| tok.text.to_ascii_lowercase())
    }

    fn name(&self, n: usize) -> Option<String> {
        let tok = self.toks.get(n)?;
        match tok.kind {
            Kind::Word if self.dialect == Dialect::Postgres => Some(tok.text.to_ascii_lowercase()),
            Kind::Word => Some(tok.text.to_owned()),
            Kind::Name => Some(unquote(tok.text)),
            _ => None,
        }
    }

    /// The names before the `.` at `dot`, outermost first.
    fn qualifier(&self, dot: usize) -> Option<Vec<String>> {
        let mut parts = Vec::new();
        let mut at = dot;
        loop {
            let name = self.name(at.checked_sub(1)?)?;
            parts.push(name);
            match at.checked_sub(2) {
                Some(before) if self.toks[before].text == "." => at = before,
                _ => break,
            }
        }
        parts.reverse();
        Some(parts)
    }

    /// The sources and CTEs scope `scope` sees, its own first.
    fn visible(&self, scope: usize) -> (Vec<Source>, Vec<String>) {
        let (mut sources, mut ctes) = (Vec::new(), Vec::new());
        let mut at = Some(scope);
        let mut depth = 0;
        let mut hidden = false;
        let mut itself = None;
        while let Some(n) = at {
            let Some(scope) = self.scopes.get(n) else {
                break;
            };
            if !hidden {
                sources.extend(
                    scope
                        .sources
                        .iter()
                        .enumerate()
                        .filter(|&(k, _)| Some(k) != itself)
                        .map(|(_, source)| Source {
                            depth,
                            ..source.clone()
                        }),
                );
            }
            hidden |= scope.closed;
            itself = scope.becomes;
            ctes.extend(scope.ctes.iter().map(|(name, _, _)| name.clone()));
            at = scope.parent;
            depth += 1;
        }
        (sources, ctes)
    }

    fn cte_named(&self, scope: usize, name: &str) -> Option<(Vec<Output>, Vec<Source>)> {
        let mut at = Some(scope);
        while let Some(n) = at {
            let scope = &self.scopes[n];
            if let Some((_, columns, sources)) = scope
                .ctes
                .iter()
                .find(|(cte, _, _)| same_name(self.dialect, cte, name))
            {
                return Some((columns.clone(), sources.clone()));
            }
            at = scope.parent;
        }
        None
    }

    /// Reads the query of tokens `from..to`; its scope.
    fn query(&mut self, from: usize, to: usize, parent: Option<usize>, closed: bool) -> usize {
        let me = self.scopes.len();
        self.scopes.push(Scope {
            parent,
            closed,
            ..Scope::default()
        });
        if from > 0 && self.prev == Some(from - 1) {
            self.snap(me, Place::Keyword);
        }
        let mut q = Query::default();
        let mut n = from;
        while n < to {
            let last = if self.toks[n].kind == Kind::Open {
                let end = self.close[n].min(to);
                self.open(&mut q, me, n, end)
            } else {
                self.token(&mut q, me, n);
                n
            };
            if self.prev == Some(last) {
                let mut place = q.place();
                if let Place::Expression { join } = &mut place
                    && self.keyword(last).as_deref() == Some("on")
                {
                    *join = q.on;
                }
                self.snap(me, place);
            }
            n = last + 1;
        }
        self.end_name(&mut q, me);
        let outputs = q
            .items
            .iter()
            .filter_map(|item| self.output(item))
            .collect();
        self.scopes[me].outputs = outputs;
        me
    }

    /// The table name being read becomes a source.
    fn end_name(&mut self, q: &mut Query, me: usize) {
        if let Want::Name { parts, .. } = std::mem::take(&mut q.want) {
            self.add_table(q, me, parts);
        }
    }

    fn add_table(&mut self, q: &mut Query, me: usize, parts: Vec<String>) {
        let relation = match parts.as_slice() {
            [name] => match self.cte_named(me, name) {
                Some((columns, sources)) => Relation::Derived {
                    name: Some(name.clone()),
                    columns,
                    sources,
                },
                None => Relation::Table(parts),
            },
            _ => Relation::Table(parts),
        };
        self.add_source(q, me, relation);
    }

    fn add_source(&mut self, q: &mut Query, me: usize, relation: Relation) {
        let sources = &mut self.scopes[me].sources;
        sources.push(Source {
            alias: None,
            relation,
            depth: 0,
        });
        let at = sources.len() - 1;
        q.want = Want::After(at);
        if std::mem::take(&mut q.joining) {
            q.joined = Some(at);
        }
        if q.clause == Clause::Into
            && matches!(q.first.as_deref(), Some("insert" | "replace"))
            && q.insert.is_none()
        {
            q.insert = Some(at);
        }
    }

    fn set_alias(&mut self, me: usize, source: usize, alias: String) {
        if let Some(source) = self.scopes[me].sources.get_mut(source) {
            source.alias = Some(alias);
        }
    }

    /// The `(` at `n` closed at `end`: the last token it takes.
    fn open(&mut self, q: &mut Query, me: usize, n: usize, end: usize) -> usize {
        let starts_query = matches!(
            self.keyword(n + 1).as_deref(),
            Some("select" | "with" | "values")
        );
        if q.collecting()
            && let Some(item) = q.items.last_mut()
        {
            item.push(n);
        }
        q.naming = false;
        if starts_query {
            let closed = matches!(q.cte, Cte::Body { .. })
                || (q.want == Want::Table && !std::mem::take(&mut q.lateral));
            let child = self.query(n + 1, end, Some(me), closed);
            let scope = &self.scopes[child];
            let (outputs, sources) = (scope.outputs.clone(), scope.sources.clone());
            if let Cte::Body { name, columns } = std::mem::take(&mut q.cte) {
                let columns = columns.map_or(outputs, |names| {
                    names.into_iter().map(Output::Name).collect()
                });
                self.scopes[me].ctes.push((name, columns, sources));
                q.cte = Cte::Between;
            } else if q.want == Want::Table {
                let relation = Relation::Derived {
                    name: None,
                    columns: outputs,
                    sources,
                };
                self.add_source(q, me, relation);
                self.scopes[child].becomes = Some(self.scopes[me].sources.len() - 1);
            }
            return end;
        }
        if matches!(q.want, Want::Name { .. }) {
            self.end_name(q, me);
        }
        if q.want == Want::Table {
            return n;
        }
        let inside = self.prev.is_some_and(|prev| (n..end).contains(&prev));
        if let Cte::After { columns, .. } = &mut q.cte {
            *columns = Some(self.names_in(n, end));
            if inside {
                self.snap(me, Place::Nothing);
            }
            return end;
        }
        if let (Some(table), Want::After(_) | Want::Aliased) = (q.insert, &q.want)
            && q.clause == Clause::Into
        {
            if inside {
                let listed = self.names_in(n, end);
                self.snap(me, Place::Columns { table, listed });
            }
            return end;
        }
        let aliased = q.want == Want::Aliased && self.name(n - 1).is_some();
        if aliased {
            let names = self.names_in(n, end);
            if let Some(Source {
                relation: Relation::Derived { columns, .. },
                ..
            }) = self.scopes[me].sources.last_mut()
            {
                *columns = names.into_iter().map(Output::Name).collect();
            }
            if inside {
                self.snap(me, Place::Nothing);
            }
            return end;
        }
        self.expression(me, n, end);
        end
    }

    /// The names at the top of the group `(` `n` to `end`.
    fn names_in(&self, n: usize, end: usize) -> Vec<String> {
        let mut names = Vec::new();
        let mut depth = 0;
        for k in n + 1..end {
            match self.toks[k].kind {
                Kind::Open => depth += 1,
                Kind::Close => depth -= 1,
                _ if depth == 0 => names.extend(self.name(k)),
                _ => {}
            }
        }
        names
    }

    /// An expression in parentheses: its subqueries read, and the place
    /// of a cursor in it.
    fn expression(&mut self, me: usize, n: usize, end: usize) {
        if self.prev == Some(n) {
            self.snap(me, Place::Expression { join: None });
        }
        let mut k = n + 1;
        while k < end {
            let last = if self.toks[k].kind == Kind::Open {
                let close = self.close[k].min(end);
                let starts_query = matches!(
                    self.keyword(k + 1).as_deref(),
                    Some("select" | "with" | "values")
                );
                if starts_query {
                    self.query(k + 1, close, Some(me), false);
                } else {
                    self.expression(me, k, close);
                }
                close
            } else {
                k
            };
            if self.prev == Some(last) {
                self.snap(me, Place::Expression { join: None });
            }
            k = last + 1;
        }
    }

    fn token(&mut self, q: &mut Query, me: usize, n: usize) {
        let word = self.keyword(n);
        let mut name = self.name(n);
        let text = self.toks[n].text;
        q.naming = false;
        if let Want::Name { parts, dot } = &mut q.want {
            if *dot {
                if let Some(name) = name {
                    parts.push(name);
                    *dot = false;
                    return;
                }
            } else if text == "." {
                *dot = true;
                return;
            }
            self.end_name(q, me);
        }
        if q.cte_token(word.as_deref(), &mut name, text) {
            return;
        }
        if text == "," {
            match q.clause {
                Clause::Select => q.items.push(Vec::new()),
                Clause::From | Clause::On => {
                    q.clause = Clause::From;
                    q.want = Want::Table;
                    q.on = None;
                }
                _ => {}
            }
            q.last = None;
            return;
        }
        let Some(word) = word else {
            if let Some(name) = name {
                self.name_token(q, me, name, "");
            }
            collect(q, n);
            q.last = None;
            return;
        };
        let start = q.clause == Clause::Start;
        let handled = q.keyword(&word, start);
        if !handled && let Some(name) = name {
            self.name_token(q, me, name, &word);
        }
        if start && q.first.is_none() {
            match word.as_str() {
                "with" => {}
                "explain" => q.lead = Lead::Explain,
                _ if q.lead == Lead::Nothing || EXPLAINED.contains(&word.as_str()) => {
                    q.first = Some(word.clone());
                }
                _ => {}
            }
        }
        if word != "select" {
            collect(q, n);
        }
        q.last = Some(word);
    }

    /// A name where the query may take one: a table, or an alias.
    fn name_token(&mut self, q: &mut Query, me: usize, name: String, word: &str) {
        match q.want {
            Want::Table => {
                q.want = Want::Name {
                    parts: vec![name],
                    dot: false,
                };
            }
            Want::After(_) if NOT_ALIAS.contains(&word) => q.want = Want::Nothing,
            Want::After(source) | Want::Alias(source) => {
                self.set_alias(me, source, name);
                q.want = Want::Aliased;
            }
            _ => {}
        }
    }

    /// The column a select item gives, when it is plain.
    fn output(&self, item: &[usize]) -> Option<Output> {
        let mut item = item;
        while let Some((&first, rest)) = item.split_first() {
            match self.keyword(first).as_deref() {
                Some("distinct" | "all") => item = rest,
                Some("on") => {
                    item = rest.get(1..).unwrap_or_default();
                }
                _ => break,
            }
        }
        let (&last, before) = item.split_last()?;
        if self.toks[last].text == "*" {
            return match before {
                [] => Some(Output::All(None)),
                [q, dot] if self.toks[*dot].text == "." => Some(Output::All(Some(self.name(*q)?))),
                _ => None,
            };
        }
        let name = self.name(last)?;
        let Some(&previous) = before.last() else {
            return Some(Output::Name(name));
        };
        if self.keyword(previous).as_deref() == Some("as") {
            return Some(Output::Name(name));
        }
        let chain = item.iter().enumerate().all(|(k, &tok)| {
            if k % 2 == 1 {
                self.toks[tok].text == "."
            } else {
                matches!(self.toks[tok].kind, Kind::Word | Kind::Name)
            }
        });
        if chain {
            return Some(Output::Name(name));
        }
        let keyword = self
            .keyword(last)
            .is_some_and(|word| NOT_ITEM_ALIAS.contains(&word.as_str()));
        let joins = self.toks[previous].text == "." || self.toks[previous].kind == Kind::Operator;
        (!keyword && !joins).then_some(Output::Name(name))
    }
}

/// Token `n` is part of the select item being read.
fn collect(q: &mut Query, n: usize) {
    if q.collecting()
        && let Some(item) = q.items.last_mut()
    {
        item.push(n);
    }
}
