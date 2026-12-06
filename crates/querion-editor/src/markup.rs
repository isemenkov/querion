//! Hover text and cell values as styled rows, laid out for a width in
//! cells, one char one cell, cut on grapheme boundaries.

use std::cell::RefCell;
use std::ops;
use std::sync::Arc;

use querion_core::grapheme::{next_grapheme_boundary, snap_to_grapheme_prev};
use querion_core::{Rope, RopeSlice};
use querion_syntax::{Grammar, Syntax};

use crate::diagnostic::Severity;

/// Code larger than this is shown without highlighting.
const HIGHLIGHT_LIMIT: usize = 64 * 1024;

/// What a stretch of text is; the UI picks its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Text,
    /// A diagnostic's source and code, notes about a value.
    Dim,
    Severity(Severity),
    /// A highlight name such as `function.method`.
    Syntax(&'static str),
}

/// Bytes of a row drawn in a role other than `Text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleSpan {
    pub bytes: ops::Range<usize>,
    pub role: Role,
}

/// One laid-out row.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MarkupRow {
    pub text: String,
    pub spans: Vec<RoleSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Body {
    /// Prose wrapped at word boundaries; `\n` breaks the row.
    Wrap(Vec<(String, Role)>),
    /// Lines cut at the right with `…`, never wrapped.
    Cut(Vec<Vec<(String, Role)>>),
}

/// A block and whether an empty row comes before it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Block {
    body: Body,
    gap: bool,
}

/// Styled text laid out on demand; the rows of the last width are kept.
#[derive(Debug, Default)]
pub struct Markup {
    blocks: Vec<Block>,
    cache: RefCell<Option<(usize, Arc<[MarkupRow]>)>>,
}

impl Clone for Markup {
    fn clone(&self) -> Self {
        Self {
            blocks: self.blocks.clone(),
            cache: RefCell::new(None),
        }
    }
}

impl PartialEq for Markup {
    fn eq(&self, other: &Self) -> bool {
        self.blocks == other.blocks
    }
}

impl Eq for Markup {}

impl Markup {
    /// Plain text, its line breaks kept.
    #[must_use]
    pub fn plain(text: &str) -> Self {
        let mut markup = Self::default();
        markup.push_plain(text);
        markup
    }

    /// Code cut at the right, never wrapped, highlighted with `grammar`.
    #[must_use]
    pub fn code(text: &str, grammar: Option<Grammar>) -> Self {
        let mut markup = Self::default();
        let text = text.replace("\r\n", "\n");
        markup.push_block(Body::Cut(code_lines(grammar, &text)));
        markup
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn push_plain(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n");
        let text = text.trim_end_matches('\n');
        if text.is_empty() {
            return;
        }
        self.push_block(Body::Wrap(vec![(text.to_owned(), Role::Text)]));
    }

    /// A paragraph of pieces; `\n` in them breaks the row.
    pub fn push_paragraph(&mut self, pieces: Vec<(String, Role)>) {
        if pieces.iter().all(|(text, _)| text.is_empty()) {
            return;
        }
        self.push_block(Body::Wrap(pieces));
    }

    /// The other markup's blocks after these.
    pub fn append(&mut self, other: Self) {
        for (n, mut block) in other.blocks.into_iter().enumerate() {
            if n == 0 {
                block.gap = !self.blocks.is_empty();
            }
            self.blocks.push(block);
        }
        self.cache.replace(None);
    }

    fn push_block(&mut self, body: Body) {
        let gap = !self.blocks.is_empty();
        self.blocks.push(Block { body, gap });
        self.cache.replace(None);
    }

    /// The rows for `width` cells; none for width 0. The last answer is
    /// kept for the same width.
    #[must_use]
    pub fn rows(&self, width: usize) -> Arc<[MarkupRow]> {
        if let Some((cached, rows)) = self.cache.borrow().as_ref()
            && *cached == width
        {
            return Arc::clone(rows);
        }
        let rows: Arc<[MarkupRow]> = self.layout(width).into();
        self.cache.replace(Some((width, Arc::clone(&rows))));
        rows
    }

    fn layout(&self, width: usize) -> Vec<MarkupRow> {
        let mut rows = Vec::new();
        if width == 0 {
            return rows;
        }
        for block in &self.blocks {
            if block.gap {
                rows.push(MarkupRow::default());
            }
            block.layout(width, &mut rows);
        }
        rows
    }
}

impl Block {
    fn layout(&self, width: usize, rows: &mut Vec<MarkupRow>) {
        match &self.body {
            Body::Cut(lines) => {
                for line in lines {
                    let mut row = MarkupRow::default();
                    push_cut(&mut row, line, width);
                    rows.push(row);
                }
            }
            Body::Wrap(pieces) => {
                for line in wrap(pieces, width) {
                    let mut row = MarkupRow::default();
                    for (text, role) in line {
                        row.push(&text, role);
                    }
                    rows.push(row);
                }
            }
        }
    }
}

impl MarkupRow {
    fn push(&mut self, text: &str, role: Role) {
        let start = self.text.len();
        self.text.push_str(text);
        if role != Role::Text && !text.is_empty() {
            match self.spans.last_mut() {
                Some(last) if last.role == role && last.bytes.end == start => {
                    last.bytes.end = self.text.len();
                }
                _ => self.spans.push(RoleSpan {
                    bytes: start..self.text.len(),
                    role,
                }),
            }
        }
    }
}

fn cells(text: &str) -> usize {
    text.chars().count()
}

/// The first `keep` chars of `text`, snapped back to a grapheme boundary.
fn head(text: &str, keep: usize) -> &str {
    let chars = snap_to_grapheme_prev(RopeSlice::from(text), keep);
    let byte = text
        .char_indices()
        .nth(chars)
        .map_or(text.len(), |(at, _)| at);
    &text[..byte]
}

/// The line in `room` cells, cut with `…` when wider.
fn push_cut(row: &mut MarkupRow, line: &[(String, Role)], room: usize) {
    let total: usize = line.iter().map(|(text, _)| cells(text)).sum();
    if total <= room {
        for (text, role) in line {
            row.push(text, *role);
        }
        return;
    }
    let mut left = room.saturating_sub(1);
    for (text, role) in line {
        let len = cells(text);
        if len <= left {
            row.push(text, *role);
            left -= len;
        } else {
            row.push(head(text, left), *role);
            break;
        }
    }
    row.push("…", Role::Text);
}

#[derive(Debug, Default)]
struct Word {
    pieces: Vec<(String, Role)>,
    cells: usize,
}

impl Word {
    fn push(&mut self, c: char, role: Role) {
        match self.pieces.last_mut() {
            Some((text, last)) if *last == role => text.push(c),
            _ => self.pieces.push((c.to_string(), role)),
        }
        self.cells += 1;
    }
}

#[derive(Debug)]
enum Token {
    Word(Word),
    /// A run of spaces, kept between words on a row.
    Space(Vec<(String, Role)>, usize),
    Break,
}

fn tokens(pieces: &[(String, Role)]) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    for (text, role) in pieces {
        for c in text.chars() {
            if c == '\n' {
                out.push(Token::Break);
                continue;
            }
            let space = c == ' ' || c == '\t';
            let c = if c == '\t' { ' ' } else { c };
            match out.last_mut() {
                Some(Token::Word(word)) if !space => word.push(c, *role),
                Some(Token::Space(run, n)) if space => {
                    match run.last_mut() {
                        Some((text, last)) if last == role => text.push(c),
                        _ => run.push((c.to_string(), *role)),
                    }
                    *n += 1;
                }
                _ if space => out.push(Token::Space(vec![(c.to_string(), *role)], 1)),
                _ => {
                    let mut word = Word::default();
                    word.push(c, *role);
                    out.push(Token::Word(word));
                }
            }
        }
    }
    out
}

/// The pieces in rows of at most `room` cells, broken at spaces, a
/// word wider than a row cut by grapheme, the spaces at a break dropped.
fn wrap(pieces: &[(String, Role)], room: usize) -> Vec<Vec<(String, Role)>> {
    let mut rows: Vec<Vec<(String, Role)>> = Vec::new();
    let mut row: Vec<(String, Role)> = Vec::new();
    let mut used = 0;
    let mut space: Option<(Vec<(String, Role)>, usize)> = None;
    let push = |row: &mut Vec<(String, Role)>, text: &str, role: Role| match row.last_mut() {
        Some((last, r)) if *r == role => last.push_str(text),
        _ => row.push((text.to_owned(), role)),
    };
    for token in tokens(pieces) {
        match token {
            Token::Break => {
                rows.push(std::mem::take(&mut row));
                used = 0;
                space = None;
            }
            Token::Space(run, n) => {
                if used > 0 {
                    space = Some((run, n));
                }
            }
            Token::Word(word) => {
                let gap = space.as_ref().map_or(0, |(_, n)| *n);
                if used > 0 && used + gap + word.cells > room {
                    rows.push(std::mem::take(&mut row));
                    used = 0;
                    space = None;
                }
                if let Some((run, n)) = space.take() {
                    for (text, role) in run {
                        push(&mut row, &text, role);
                    }
                    used += n;
                }
                for (text, role) in word.pieces {
                    let mut rest = text.as_str();
                    while !rest.is_empty() {
                        let left = room - used;
                        let len = cells(rest);
                        if len <= left {
                            push(&mut row, rest, role);
                            used += len;
                            break;
                        }
                        let mut cut = head(rest, left);
                        if cut.is_empty() && used == 0 {
                            let next = next_grapheme_boundary(RopeSlice::from(rest), 0);
                            cut = &rest[..rest
                                .char_indices()
                                .nth(next)
                                .map_or(rest.len(), |(at, _)| at)];
                        }
                        if !cut.is_empty() {
                            push(&mut row, cut, role);
                        }
                        rest = &rest[cut.len()..];
                        rows.push(std::mem::take(&mut row));
                        used = 0;
                    }
                }
            }
        }
    }
    if !row.is_empty() || rows.is_empty() {
        rows.push(row);
    }
    rows
}

/// The code's lines, highlighted with `grammar` when it is small enough.
fn code_lines(grammar: Option<Grammar>, code: &str) -> Vec<Vec<(String, Role)>> {
    let code = code.strip_suffix('\n').unwrap_or(code);
    let spans = match grammar {
        Some(grammar) if code.len() <= HIGHLIGHT_LIMIT => highlight(grammar, code).0,
        _ => Vec::new(),
    };
    let mut lines = Vec::new();
    let mut next = 0;
    let mut start = 0;
    for line in code.split('\n') {
        let end = start + line.len();
        let mut pieces: Vec<(String, Role)> = Vec::new();
        let mut at = start;
        while let Some((bytes, name)) = spans.get(next) {
            if bytes.start >= end {
                break;
            }
            let from = bytes.start.max(at);
            let to = bytes.end.min(end);
            if from > at {
                pieces.push((code[at..from].to_owned(), Role::Text));
            }
            if to > from {
                pieces.push((code[from..to].to_owned(), Role::Syntax(name)));
                at = to;
            }
            if bytes.end <= end {
                next += 1;
            } else {
                break;
            }
        }
        if at < end {
            pieces.push((code[at..end].to_owned(), Role::Text));
        }
        lines.push(pieces);
        start = end + 1;
    }
    lines
}

/// Byte ranges of `code` with their highlight names, and whether the
/// parse found an error; code markup and the completion menu's rows
/// are highlighted with it.
pub(crate) fn highlight(
    grammar: Grammar,
    code: &str,
) -> (Vec<(ops::Range<usize>, &'static str)>, bool) {
    let rope = Rope::from_str(code);
    let Some(tree) = querion_syntax::parse(grammar, &rope, None) else {
        return (Vec::new(), true);
    };
    let error = tree.has_error();
    let mut syntax = Syntax::new(grammar);
    syntax.set_tree(tree);
    let spans = querion_syntax::highlights(&syntax, &rope, 0..rope.len_bytes())
        .into_iter()
        .map(|span| (span.bytes, span.highlight.name()))
        .filter(|(_, name)| !name.is_empty())
        .collect();
    (spans, error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(markup: &Markup, width: usize) -> Vec<String> {
        markup
            .rows(width)
            .iter()
            .map(|row| row.text.clone())
            .collect()
    }

    fn roles(row: &MarkupRow) -> Vec<(&str, Role)> {
        row.spans
            .iter()
            .map(|span| (&row.text[span.bytes.clone()], span.role))
            .collect()
    }

    #[test]
    fn paragraphs_wrap_at_word_boundaries() {
        let mut markup = Markup::default();
        markup.push_paragraph(vec![("one two three four\nfive".to_owned(), Role::Text)]);
        markup.push_paragraph(vec![("second".to_owned(), Role::Text)]);
        assert_eq!(
            texts(&markup, 10),
            ["one two", "three four", "five", "", "second"]
        );
        assert_eq!(
            texts(&markup, 40),
            ["one two three four", "five", "", "second"]
        );
    }

    #[test]
    fn a_word_wider_than_the_row_is_cut_by_grapheme() {
        let markup = Markup::plain("abcde\u{301}fgh xy");
        assert_eq!(texts(&markup, 5), ["abcd", "e\u{301}fgh", "xy"]);
        assert_eq!(
            texts(&markup, 1),
            ["a", "b", "c", "d", "e\u{301}", "f", "g", "h", "x", "y"]
        );
        assert_eq!(texts(&markup, 0), Vec::<String>::new());
    }

    #[test]
    fn plain_text_keeps_its_breaks_and_spaces() {
        let markup = Markup::plain("a  b\r\n\r\n*c*\n");
        assert_eq!(texts(&markup, 20), ["a  b", "", "*c*"]);
        assert!(Markup::plain("\n").is_empty());
    }

    #[test]
    fn code_is_highlighted_and_cut_not_wrapped() {
        let markup = Markup::code("{\"key\": 1}\nlong line of code\n", Some(Grammar::Json));
        let rows = markup.rows(8);
        let shown: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(shown, ["{\"key\":…", "long li…"]);
        assert!(
            roles(&rows[0])
                .iter()
                .any(|(_, role)| matches!(role, Role::Syntax(_))),
            "{:?}",
            roles(&rows[0])
        );
        let plain = Markup::code("select 1;", None);
        assert_eq!(roles(&plain.rows(20)[0]), []);
    }

    #[test]
    fn rows_are_cached_per_width() {
        let markup = Markup::plain("one two three");
        let first = markup.rows(5);
        assert!(Arc::ptr_eq(&first, &markup.rows(5)));
        assert_eq!(texts(&markup, 20), ["one two three"]);
        assert!(!Arc::ptr_eq(&first, &markup.rows(5)));
    }

    #[test]
    fn paragraphs_and_appending() {
        let mut markup = Markup::default();
        markup.push_paragraph(vec![
            ("error".to_owned(), Role::Severity(Severity::Error)),
            (": bad\nthing".to_owned(), Role::Text),
            (" (rustc)".to_owned(), Role::Dim),
        ]);
        markup.append(Markup::plain("doc"));
        let rows = markup.rows(12);
        let shown: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(shown, ["error: bad", "thing", "(rustc)", "", "doc"]);
        assert_eq!(
            roles(&rows[0]),
            [("error", Role::Severity(Severity::Error))]
        );
    }
}
