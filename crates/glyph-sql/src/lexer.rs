use std::ops::Range;

/// Whose rules the text is read by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    Postgres,
    Sqlite,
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
    Semicolon,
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
}

#[must_use]
pub const fn tokens(sql: &str, dialect: Dialect) -> Tokens<'_> {
    Tokens {
        text: sql.as_bytes(),
        dialect,
        at: 0,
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

impl Iterator for Tokens<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        let first = self.byte(self.at)?;
        let (kind, end, closed) = self.token(first);
        let range = self.at..end;
        self.at = end;
        Some(Token {
            kind,
            range,
            closed,
        })
    }
}
