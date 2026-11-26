use std::ops::Range;

/// Whose rules the text is read by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    Postgres,
    Sqlite,
    /// MySQL and MariaDB, by the rules of the `mysql` client.
    Mysql,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Space,
    Comment,
    /// A keyword or a name without quotes.
    Word,
    /// A name in quotes.
    Name,
    String,
    Number,
    Parameter,
    Operator,
    /// `(`
    Open,
    /// `)`
    Close,
    /// What ends a statement: `;`, or in MySQL what `DELIMITER` set.
    Semicolon,
    /// The `/*!` that opens a MySQL executable comment, with its version,
    /// or the `*/` that closes one: what is between is SQL the server
    /// runs.
    Executable,
    /// A line the client takes for itself and never sends: MySQL's
    /// `DELIMITER`.
    Command,
    /// A comma, dot, bracket or colon, or a character of no meaning.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    /// In bytes.
    pub range: Range<usize>,
    /// Whether a comment, string or quoted name has its end.
    pub closed: bool,
}

impl Token {
    /// Whether it is neither space nor a comment.
    #[must_use]
    pub const fn counts(&self) -> bool {
        !matches!(self.kind, Kind::Space | Kind::Comment)
    }
}

/// The tokens of a text, one after another without gaps.
#[derive(Debug, Clone)]
pub struct Tokens<'a> {
    text: &'a [u8],
    dialect: Dialect,
    at: usize,
    /// MySQL's: what ends a statement, as `DELIMITER` set it.
    delimiter: Vec<u8>,
    /// Within a MySQL executable comment.
    executable: bool,
    /// Nothing but space and comments since the last statement ended.
    fresh: bool,
}

#[must_use]
pub fn tokens(sql: &str, dialect: Dialect) -> Tokens<'_> {
    Tokens {
        text: sql.as_bytes(),
        dialect,
        at: 0,
        delimiter: b";".to_vec(),
        executable: false,
        fresh: true,
    }
}

const BOM: &[u8] = b"\xef\xbb\xbf";

const fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

const fn starts_word(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

const fn in_word(byte: u8) -> bool {
    starts_word(byte) || byte.is_ascii_digit() || byte == b'$'
}

const fn is_operator(byte: u8) -> bool {
    matches!(
        byte,
        b'~' | b'!'
            | b'@'
            | b'#'
            | b'^'
            | b'&'
            | b'|'
            | b'`'
            | b'?'
            | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'<'
            | b'>'
            | b'='
    )
}

/// What `mysql` takes after `--` for a comment.
const fn ends_dashes(byte: Option<u8>) -> bool {
    match byte {
        None => true,
        Some(byte) => byte <= b' ',
    }
}

/// The new delimiter of a `DELIMITER` line.
fn delimiter_of(line: &[u8]) -> Vec<u8> {
    line.split(|&byte| is_space(byte))
        .filter(|part| !part.is_empty())
        .nth(1)
        .unwrap_or(b";")
        .to_vec()
}

/// Where a token ends, and whether it is closed.
type End = (Kind, usize, bool);

impl Tokens<'_> {
    fn byte(&self, at: usize) -> Option<u8> {
        self.text.get(at).copied()
    }

    /// The first place from `at` whose byte is not `of`.
    fn skip(&self, at: usize, of: impl Fn(u8) -> bool) -> usize {
        let rest = self.text.get(at..).unwrap_or_default();
        at + rest.iter().take_while(|&&byte| of(byte)).count()
    }

    fn starts_with(&self, at: usize, what: &[u8]) -> bool {
        self.text
            .get(at..)
            .is_some_and(|rest| rest.starts_with(what))
    }

    const fn is_postgres(&self) -> bool {
        matches!(self.dialect, Dialect::Postgres)
    }

    fn token(&self, first: u8) -> End {
        let at = self.at;
        if at == 0 && self.starts_with(0, BOM) {
            return (Kind::Space, BOM.len(), true);
        }
        if matches!(self.dialect, Dialect::Mysql) {
            return self.mysql(first);
        }
        match first {
            byte if is_space(byte) => (Kind::Space, self.skip(at, is_space), true),
            b'-' if self.starts_with(at, b"--") => (Kind::Comment, self.line_comment(at), true),
            b'/' if self.starts_with(at, b"/*") => {
                let (end, closed) = self.block_comment(at + 2);
                (Kind::Comment, end, closed)
            }
            b'(' => (Kind::Open, at + 1, true),
            b')' => (Kind::Close, at + 1, true),
            b';' => (Kind::Semicolon, at + 1, true),
            b'0'..=b'9' => (Kind::Number, self.number(at), true),
            b'.' if self.byte(at + 1).is_some_and(|byte| byte.is_ascii_digit()) => {
                (Kind::Number, self.number(at), true)
            }
            b'\'' => self.string(at + 1, false),
            b'"' => self.quoted(Kind::Name, at + 1, b'"'),
            _ if self.is_postgres() => self.postgres(first),
            _ => self.sqlite(first),
        }
    }

    /// A `'` or `"` string with backslash escapes and doubled quotes, from
    /// after its opening quote.
    fn escaped(&self, mut at: usize, quote: u8) -> End {
        loop {
            at = self.skip(at, |byte| byte != quote && byte != b'\\');
            match (self.byte(at), self.byte(at + 1)) {
                (None, _) => return (Kind::String, at, false),
                (Some(b'\\'), Some(_)) => at = self.after_char(at + 1),
                (Some(b'\\'), None) => at += 1,
                (Some(_), Some(next)) if next == quote => at += 2,
                (Some(_), _) => return (Kind::String, at + 1, true),
            }
        }
    }

    fn line_comment(&self, at: usize) -> usize {
        let cr = self.is_postgres();
        self.skip(at, |byte| byte != b'\n' && !(cr && byte == b'\r'))
    }

    /// From after its `/*`; PostgreSQL's nest.
    fn block_comment(&self, mut at: usize) -> (usize, bool) {
        let mut depth = 1;
        while at < self.text.len() {
            if self.starts_with(at, b"*/") {
                at += 2;
                depth -= 1;
                if depth == 0 {
                    return (at, true);
                }
            } else if self.is_postgres() && self.starts_with(at, b"/*") {
                at += 2;
                depth += 1;
            } else {
                at += 1;
            }
        }
        (at, false)
    }

    /// From after its opening quote; a doubled quote stands for one.
    fn quoted(&self, kind: Kind, mut at: usize, quote: u8) -> End {
        loop {
            at = self.skip(at, |byte| byte != quote);
            match (self.byte(at), self.byte(at + 1)) {
                (None, _) => return (kind, at, false),
                (Some(_), Some(next)) if next == quote => at += 2,
                (Some(_), _) => return (kind, at + 1, true),
            }
        }
    }

    /// From after its opening quote, `escapes` when a backslash takes the
    /// next character along; in PostgreSQL with the parts on the lines
    /// below that continue it.
    fn string(&self, mut at: usize, escapes: bool) -> End {
        loop {
            at = self.skip(at, |byte| byte != b'\'' && !(escapes && byte == b'\\'));
            match (self.byte(at), self.byte(at + 1)) {
                (None, _) => return (Kind::String, at, false),
                (Some(b'\\'), Some(_)) => at = self.after_char(at + 1),
                (Some(b'\\'), None) => at += 1,
                (Some(_), Some(b'\'')) => at += 2,
                (Some(_), _) => match self.continued(at + 1) {
                    Some(next) => at = next,
                    None => return (Kind::String, at + 1, true),
                },
            }
        }
    }

    /// The place after the whole character at `at`.
    fn after_char(&self, at: usize) -> usize {
        self.skip(at + 1, |byte| byte & 0b1100_0000 == 0b1000_0000)
    }

    /// Where the string that ended at `at` goes on: after the quote that
    /// opens its next part, with a line break between the two.
    fn continued(&self, mut at: usize) -> Option<usize> {
        if !self.is_postgres() {
            return None;
        }
        let mut broken = false;
        loop {
            let space = self.skip(at, is_space);
            broken |= self.text[at..space]
                .iter()
                .any(|b| matches!(b, b'\n' | b'\r'));
            at = space;
            match self.byte(at)? {
                b'\'' if broken => return Some(at + 1),
                b'-' if self.starts_with(at, b"--") => at = self.line_comment(at),
                _ => return None,
            }
        }
    }

    /// A number with whatever word follows it without space, which makes
    /// it a wrong one.
    fn number(&self, mut at: usize) -> usize {
        let digit = |byte: u8| byte.is_ascii_digit() || byte == b'_';
        let based = self.byte(at) == Some(b'0')
            && self.byte(at + 1).is_some_and(|byte| {
                byte.is_ascii_alphabetic() && !byte.eq_ignore_ascii_case(&b'e')
            });
        if !based {
            at = self.skip(at, digit);
            let range = self.is_postgres() && self.starts_with(at, b"..");
            if self.byte(at) == Some(b'.') && !range {
                at = self.skip(at + 1, digit);
            }
            if self
                .byte(at)
                .is_some_and(|byte| byte.eq_ignore_ascii_case(&b'e'))
            {
                let sign = usize::from(matches!(self.byte(at + 1), Some(b'+' | b'-')));
                if self
                    .byte(at + 1 + sign)
                    .is_some_and(|byte| byte.is_ascii_digit())
                {
                    at = self.skip(at + 1 + sign, digit);
                }
            }
        }
        self.skip(at, in_word)
    }

    fn word(&self) -> End {
        (Kind::Word, self.skip(self.at, in_word), true)
    }

    fn postgres(&self, first: u8) -> End {
        let at = self.at;
        match first {
            b'e' | b'E' if self.byte(at + 1) == Some(b'\'') => self.string(at + 2, true),
            b'b' | b'B' | b'x' | b'X' | b'n' | b'N' if self.byte(at + 1) == Some(b'\'') => {
                self.string(at + 2, false)
            }
            b'u' | b'U' if self.starts_with(at + 1, b"&'") => self.string(at + 3, false),
            b'u' | b'U' if self.starts_with(at + 1, b"&\"") => {
                self.quoted(Kind::Name, at + 3, b'"')
            }
            byte if starts_word(byte) => self.word(),
            b'$' => self.dollar(),
            b':' if matches!(self.byte(at + 1), Some(b':' | b'=')) => {
                (Kind::Operator, at + 2, true)
            }
            b'.' if self.byte(at + 1) == Some(b'.') => (Kind::Other, at + 2, true),
            byte if is_operator(byte) => (Kind::Operator, self.postgres_operator(), true),
            _ => (Kind::Other, at + 1, true),
        }
    }

    /// A parameter, a dollar-quoted string or a lone `$`.
    fn dollar(&self) -> End {
        let at = self.at;
        match self.byte(at + 1) {
            Some(b'0'..=b'9') => return (Kind::Parameter, self.skip(at + 1, in_word), true),
            Some(byte) if byte == b'$' || starts_word(byte) => {}
            _ => return (Kind::Other, at + 1, true),
        }
        let tag = self.skip(at + 1, |byte| in_word(byte) && byte != b'$');
        if self.byte(tag) != Some(b'$') {
            return (Kind::Other, at + 1, true);
        }
        let mark = &self.text[at..=tag];
        let body = tag + 1;
        let end = self.text[body..]
            .windows(mark.len())
            .position(|part| part == mark);
        match end {
            Some(len) => (Kind::String, body + len + mark.len(), true),
            None => (Kind::String, self.text.len(), false),
        }
    }

    /// The longest operator that ends before a comment, without the `+`
    /// and `-` at its end unless one of its characters allows them.
    fn postgres_operator(&self) -> usize {
        let start = self.at;
        let mut end = self.skip(start, is_operator);
        if let Some(comment) =
            (start + 1..end).find(|&at| self.starts_with(at, b"--") || self.starts_with(at, b"/*"))
        {
            end = comment;
        }
        let keeps_sign = |byte: &u8| {
            matches!(
                byte,
                b'~' | b'!' | b'@' | b'#' | b'^' | b'&' | b'|' | b'`' | b'?' | b'%'
            )
        };
        if !self.text[start..end].iter().any(keeps_sign) {
            while end > start + 1 && matches!(self.text[end - 1], b'+' | b'-') {
                end -= 1;
            }
        }
        end
    }

    fn sqlite(&self, first: u8) -> End {
        let at = self.at;
        match first {
            b'x' | b'X' if self.byte(at + 1) == Some(b'\'') => self.string(at + 2, false),
            byte if starts_word(byte) => self.word(),
            b'`' => self.quoted(Kind::Name, at + 1, b'`'),
            b'[' => {
                let end = self.skip(at, |byte| byte != b']');
                match self.byte(end) {
                    Some(_) => (Kind::Name, end + 1, true),
                    None => (Kind::Name, end, false),
                }
            }
            b'?' => {
                let end = self.skip(at + 1, |byte| byte.is_ascii_digit());
                (Kind::Parameter, end, true)
            }
            b'$' | b'@' | b':' | b'#' => match self.sqlite_variable(at + 1) {
                end if end > at + 1 => (Kind::Parameter, end, true),
                end => (Kind::Other, end, true),
            },
            byte if is_operator(byte) && byte != b'^' => {
                (Kind::Operator, at + self.sqlite_operator(), true)
            }
            _ => (Kind::Other, at + 1, true),
        }
    }

    fn sqlite_variable(&self, mut at: usize) -> usize {
        loop {
            at = self.skip(at, in_word);
            if !self.starts_with(at, b"::") {
                return at;
            }
            at += 2;
        }
    }

    fn sqlite_operator(&self) -> usize {
        const LONG: [&[u8]; 10] = [
            b"->>", b"->", b"==", b"<=", b"<>", b"<<", b">=", b">>", b"!=", b"||",
        ];
        LONG.into_iter()
            .find(|long| self.starts_with(self.at, long))
            .map_or(1, <[u8]>::len)
    }
}

impl Tokens<'_> {
    fn mysql(&self, first: u8) -> End {
        let at = self.at;
        if self.starts_with(at, &self.delimiter) {
            return (Kind::Semicolon, at + self.delimiter.len(), true);
        }
        if let Some(end) = self.delimiter_command() {
            return (Kind::Command, end, true);
        }
        match first {
            byte if is_space(byte) => (Kind::Space, self.skip(at, is_space), true),
            b'#' => (Kind::Comment, self.line_comment(at), true),
            b'-' if self.starts_with(at, b"--") && ends_dashes(self.byte(at + 2)) => {
                (Kind::Comment, self.line_comment(at), true)
            }
            b'*' if self.executable && self.starts_with(at, b"*/") => {
                (Kind::Executable, at + 2, true)
            }
            b'/' if self.starts_with(at, b"/*") => match self.executable_start() {
                Some(end) if !self.executable => (Kind::Executable, end, true),
                _ => {
                    let (end, closed) = self.block_comment(at + 2);
                    (Kind::Comment, end, closed)
                }
            },
            b'(' => (Kind::Open, at + 1, true),
            b')' => (Kind::Close, at + 1, true),
            b'0'..=b'9' => (Kind::Number, self.number(at), true),
            b'.' if self.byte(at + 1).is_some_and(|byte| byte.is_ascii_digit()) => {
                (Kind::Number, self.number(at), true)
            }
            b'\'' | b'"' => self.escaped(at + 1, first),
            b'`' => self.quoted(Kind::Name, at + 1, b'`'),
            b'x' | b'X' | b'b' | b'B' if self.byte(at + 1) == Some(b'\'') => {
                self.string(at + 2, false)
            }
            b'n' | b'N' if self.byte(at + 1) == Some(b'\'') => self.escaped(at + 2, b'\''),
            byte if starts_word(byte) => self.word(),
            b'?' => (Kind::Parameter, at + 1, true),
            b'@' => self.mysql_variable(),
            byte if is_operator(byte) || byte == b':' => self.mysql_operator(),
            _ => (Kind::Other, at + 1, true),
        }
    }

    /// The end of the `/*!` or `/*M!` and version that open an executable
    /// comment.
    fn executable_start(&self) -> Option<usize> {
        let at = self.at;
        let bang = if self.starts_with(at, b"/*!") {
            at + 3
        } else if self.starts_with(at, b"/*M!") {
            at + 4
        } else {
            return None;
        };
        let digits = self.skip(bang, |byte| byte.is_ascii_digit()) - bang;
        Some(bang + if digits >= 5 { digits.min(6) } else { 0 })
    }

    /// `DELIMITER` and the new delimiter, first on a line at the start of
    /// a statement: where its line ends.
    fn delimiter_command(&self) -> Option<usize> {
        const WORD: &[u8] = b"delimiter";
        let at = self.at;
        if !self.fresh || self.executable {
            return None;
        }
        let before = &self.text[..at];
        let indent = before
            .iter()
            .rev()
            .take_while(|&&byte| matches!(byte, b' ' | b'\t'))
            .count();
        let line = &before[..before.len() - indent];
        if !(line.is_empty() || line == BOM || line.ends_with(b"\n")) {
            return None;
        }
        let word = self.text.get(at..at + WORD.len())?;
        if !word.eq_ignore_ascii_case(WORD) {
            return None;
        }
        let gap = at + WORD.len();
        if !matches!(self.byte(gap), Some(b' ' | b'\t')) {
            return None;
        }
        let argument = self.skip(gap, |byte| matches!(byte, b' ' | b'\t'));
        if self.skip(argument, |byte| !is_space(byte)) == argument {
            return None;
        }
        Some(self.skip(at, |byte| byte != b'\n'))
    }

    /// A user's `@name` or a system's `@@name`, quoted or not.
    fn mysql_variable(&self) -> End {
        let at = self.at;
        let name = if self.byte(at + 1) == Some(b'@') {
            at + 2
        } else {
            at + 1
        };
        match self.byte(name) {
            Some(quote @ (b'\'' | b'"')) => {
                let (_, end, closed) = self.escaped(name + 1, quote);
                (Kind::Parameter, end, closed)
            }
            Some(b'`') => {
                let (_, end, closed) = self.quoted(Kind::Name, name + 1, b'`');
                (Kind::Parameter, end, closed)
            }
            _ => {
                let end = self.skip(name, |byte| in_word(byte) || byte == b'.');
                if end == name {
                    (Kind::Other, at + 1, true)
                } else {
                    (Kind::Parameter, end, true)
                }
            }
        }
    }

    fn mysql_operator(&self) -> End {
        const LONG: [&[u8]; 12] = [
            b"<=>", b"->>", b"->", b":=", b"<<", b">>", b"<=", b">=", b"<>", b"!=", b"&&", b"||",
        ];
        let at = self.at;
        let long = LONG.into_iter().find(|long| self.starts_with(at, long));
        match long {
            Some(long) => (Kind::Operator, at + long.len(), true),
            None if self.byte(at) == Some(b':') => (Kind::Other, at + 1, true),
            None => (Kind::Operator, at + 1, true),
        }
    }
}

impl Iterator for Tokens<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        let first = self.byte(self.at)?;
        let (kind, end, closed) = self.token(first);
        let range = self.at..end;
        if matches!(self.dialect, Dialect::Mysql) {
            match kind {
                Kind::Semicolon => self.fresh = true,
                Kind::Command => self.delimiter = delimiter_of(&self.text[range.clone()]),
                Kind::Executable => {
                    self.executable = !self.executable;
                    self.fresh = false;
                }
                Kind::Space | Kind::Comment => {}
                _ => self.fresh = false,
            }
        }
        self.at = end;
        Some(Token {
            kind,
            range,
            closed,
        })
    }
}
