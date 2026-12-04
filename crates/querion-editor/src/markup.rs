//! Hover text and documentation as styled rows: markdown parsed once
//! into blocks, laid out into rows for a width in cells, one char one
//! cell, cut on grapheme boundaries.

use std::cell::RefCell;
use std::ops;
use std::sync::Arc;

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use querion_config::Languages;
use querion_core::grapheme::{next_grapheme_boundary, snap_to_grapheme_prev};
use querion_core::{Rope, RopeSlice};
use querion_syntax::{Grammar, Syntax};

use crate::diagnostic::Severity;
use crate::git_diff::DiffMark;

/// Fenced code larger than this is shown without highlighting.
const HIGHLIGHT_LIMIT: usize = 64 * 1024;
const QUOTE: &str = "│ ";
const BULLET: &str = "• ";
const INDENT: usize = 2;
const RULE: char = '─';

/// What a stretch of text is; the UI picks its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Text,
    Heading,
    Code,
    Link,
    Emphasis,
    /// Quote bars, a diagnostic's source and code.
    Dim,
    Severity(Severity),
    /// The active parameter of a signature.
    Active,
    /// A highlight name such as `function.method`.
    Syntax(&'static str),
    /// A background of the inline git changes, half strong when `staged`.
    Diff {
        mark: DiffMark,
        staged: bool,
    },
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
    Rule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Block {
    body: Body,
    quotes: usize,
    indent: usize,
    /// Drawn before the first row, the later rows indented by its width.
    marker: String,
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

    /// Markdown with tables; fences whose info string names a language
    /// of `languages`, by name or file type, highlighted.
    #[must_use]
    pub fn markdown(text: &str, languages: &Languages) -> Self {
        let mut markup = Self::default();
        markup.push_markdown(text, languages);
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
        self.push_block(Body::Wrap(vec![(text.to_owned(), Role::Text)]), 0, 0, "");
    }

    pub fn push_markdown(&mut self, text: &str, languages: &Languages) {
        let text = text.replace("\r\n", "\n");
        Builder::new(self, languages).run(&text);
    }

    /// A paragraph of pieces; `\n` in them breaks the row.
    pub fn push_paragraph(&mut self, pieces: Vec<(String, Role)>) {
        if pieces.iter().all(|(text, _)| text.is_empty()) {
            return;
        }
        self.push_block(Body::Wrap(pieces), 0, 0, "");
    }

    /// A line across the width.
    pub fn push_rule(&mut self) {
        self.push_block(Body::Rule, 0, 0, "");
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

    fn push_block(&mut self, body: Body, quotes: usize, indent: usize, marker: &str) {
        let gap = !self.blocks.is_empty();
        self.push_spaced(body, quotes, indent, marker, gap);
    }

    fn push_spaced(&mut self, body: Body, quotes: usize, indent: usize, marker: &str, gap: bool) {
        self.blocks.push(Block {
            body,
            quotes,
            indent,
            marker: marker.to_owned(),
            gap,
        });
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

    /// Rules are as wide as the widest other row, at least one cell.
    fn layout(&self, width: usize) -> Vec<MarkupRow> {
        let mut rows = Vec::new();
        if width == 0 {
            return rows;
        }
        let mut rules = Vec::new();
        for block in &self.blocks {
            if block.gap {
                rows.push(MarkupRow::default());
            }
            if block.body == Body::Rule {
                rules.push(rows.len());
            }
            block.layout(width, &mut rows);
        }
        let widest = rows
            .iter()
            .enumerate()
            .filter(|(n, _)| !rules.contains(n))
            .map(|(_, row)| cells(&row.text))
            .max()
            .unwrap_or(0)
            .clamp(1, width);
        for n in rules {
            if let Some(row) = rows.get_mut(n) {
                let lead = cells(&row.text);
                row.push(
                    &RULE.to_string().repeat(widest.saturating_sub(lead).max(1)),
                    Role::Dim,
                );
            }
        }
        rows
    }
}

impl Block {
    fn layout(&self, width: usize, rows: &mut Vec<MarkupRow>) {
        let quote: String = QUOTE.repeat(self.quotes);
        let marker_cells = cells(&self.marker);
        let lead = cells(&quote) + self.indent + marker_cells;
        let (lead, quote, indent, marker) = if lead < width {
            (lead, quote, self.indent, self.marker.as_str())
        } else {
            (0, String::new(), 0, "")
        };
        let room = width - lead;
        let start = |first: bool| {
            let mut row = MarkupRow::default();
            if !quote.is_empty() {
                row.push(&quote, Role::Dim);
            }
            row.text.extend(std::iter::repeat_n(' ', indent));
            if first {
                row.text.push_str(marker);
            } else {
                row.text.extend(std::iter::repeat_n(' ', cells(marker)));
            }
            row
        };
        match &self.body {
            Body::Rule => rows.push(start(true)),
            Body::Cut(lines) => {
                for (n, line) in lines.iter().enumerate() {
                    let mut row = start(n == 0);
                    push_cut(&mut row, line, room);
                    rows.push(row);
                }
            }
            Body::Wrap(pieces) => {
                let mut first = true;
                for line in wrap(pieces, room) {
                    let mut row = start(first);
                    first = false;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Container {
    Quote,
    List(Option<u64>),
}

/// Markdown events to blocks.
struct Builder<'a> {
    markup: &'a mut Markup,
    languages: &'a Languages,
    containers: Vec<Container>,
    /// The marker of the item whose first block is still to come.
    marker: Option<String>,
    /// Inline roles open now, innermost last.
    roles: Vec<Role>,
    pieces: Vec<(String, Role)>,
    code: Option<(Option<String>, String)>,
    table: Option<Vec<Vec<(String, Role)>>>,
    row: Vec<Vec<(String, Role)>>,
    /// Whether the next block follows another of the same list.
    tight: bool,
}

impl<'a> Builder<'a> {
    fn new(markup: &'a mut Markup, languages: &'a Languages) -> Self {
        Self {
            markup,
            languages,
            containers: Vec::new(),
            marker: None,
            roles: Vec::new(),
            pieces: Vec::new(),
            code: None,
            table: None,
            row: Vec::new(),
            tight: false,
        }
    }

    fn run(mut self, text: &str) {
        let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
        for event in Parser::new_ext(text, options) {
            self.event(event);
        }
        self.flush();
    }

    fn role(&self) -> Role {
        self.roles.last().copied().unwrap_or(Role::Text)
    }

    fn text(&mut self, text: &str, role: Role) {
        if let Some((_, code)) = &mut self.code {
            code.push_str(text);
            return;
        }
        match self.pieces.last_mut() {
            Some((last, r)) if *r == role => last.push_str(text),
            _ => self.pieces.push((text.to_owned(), role)),
        }
    }

    fn quotes(&self) -> usize {
        self.containers
            .iter()
            .filter(|c| **c == Container::Quote)
            .count()
    }

    fn lists(&self) -> usize {
        self.containers
            .iter()
            .filter(|c| matches!(c, Container::List(_)))
            .count()
    }

    fn push(&mut self, body: Body) {
        let lists = self.lists();
        let indent = INDENT * lists.saturating_sub(1);
        let (marker, indent) = match self.marker.take() {
            Some(marker) => (marker, indent),
            None if lists > 0 => (String::new(), indent + INDENT),
            None => (String::new(), indent),
        };
        let gap = !self.markup.blocks.is_empty() && (!self.tight || lists == 0);
        let quotes = self.quotes();
        self.markup.push_spaced(body, quotes, indent, &marker, gap);
        self.tight = lists > 0;
    }

    /// The inline text gathered so far as a paragraph.
    fn flush(&mut self) {
        let pieces = std::mem::take(&mut self.pieces);
        let pieces = trim(pieces);
        if pieces.is_empty() {
            return;
        }
        self.push(Body::Wrap(pieces));
    }

    #[allow(clippy::too_many_lines)]
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => self.flush(),
                Tag::Heading { .. } => {
                    self.flush();
                    self.roles.push(Role::Heading);
                }
                Tag::BlockQuote(_) => {
                    self.flush();
                    self.containers.push(Container::Quote);
                    self.tight = false;
                }
                Tag::CodeBlock(kind) => {
                    self.flush();
                    let info = match kind {
                        CodeBlockKind::Fenced(info) => info
                            .split(|c: char| c.is_whitespace() || c == ',')
                            .next()
                            .filter(|name| !name.is_empty())
                            .map(str::to_owned),
                        CodeBlockKind::Indented => None,
                    };
                    self.code = Some((info, String::new()));
                }
                Tag::List(start) => {
                    self.flush();
                    if self.lists() == 0 {
                        self.tight = false;
                    }
                    self.containers.push(Container::List(start));
                }
                Tag::Item => {
                    self.flush();
                    let marker = match self.containers.last_mut() {
                        Some(Container::List(Some(n))) => {
                            let marker = format!("{n}. ");
                            *n += 1;
                            marker
                        }
                        _ => BULLET.to_owned(),
                    };
                    self.marker = Some(marker);
                }
                Tag::Table(_) => {
                    self.flush();
                    self.table = Some(Vec::new());
                }
                Tag::TableHead | Tag::TableRow => self.row.clear(),
                Tag::TableCell => self.pieces.clear(),
                Tag::Emphasis | Tag::Strong | Tag::Strikethrough => {
                    self.roles.push(Role::Emphasis);
                }
                Tag::Link { .. } | Tag::Image { .. } => self.roles.push(Role::Link),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph | TagEnd::Item => self.flush(),
                TagEnd::Heading(_) => {
                    self.roles.pop();
                    self.flush();
                    self.tight = false;
                }
                TagEnd::BlockQuote(_) => {
                    self.flush();
                    self.containers.pop();
                    self.tight = false;
                }
                TagEnd::CodeBlock => {
                    if let Some((info, code)) = self.code.take() {
                        let lines = self.code_lines(info.as_deref(), &code);
                        self.push(Body::Cut(lines));
                    }
                }
                TagEnd::List(_) => {
                    self.flush();
                    self.containers.pop();
                    self.marker = None;
                    if self.lists() == 0 {
                        self.tight = false;
                    }
                }
                TagEnd::TableCell => {
                    let cell = trim(std::mem::take(&mut self.pieces));
                    self.row.push(cell);
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    let mut line: Vec<(String, Role)> = Vec::new();
                    for (n, cell) in std::mem::take(&mut self.row).into_iter().enumerate() {
                        if n > 0 {
                            line.push(("  ".to_owned(), Role::Text));
                        }
                        line.extend(cell);
                    }
                    if let Some(table) = &mut self.table {
                        table.push(line);
                    }
                }
                TagEnd::Table => {
                    if let Some(table) = self.table.take() {
                        self.push(Body::Cut(table));
                    }
                }
                TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image => {
                    self.roles.pop();
                }
                _ => {}
            },
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                let role = self.role();
                self.text(&text, role);
            }
            Event::Code(text) => {
                let role = if self.role() == Role::Text {
                    Role::Code
                } else {
                    self.role()
                };
                self.text(&text, role);
            }
            Event::SoftBreak => {
                let role = self.role();
                self.text(" ", role);
            }
            Event::HardBreak => self.text("\n", Role::Text),
            Event::Rule => {
                self.flush();
                self.push(Body::Rule);
                self.tight = false;
            }
            Event::TaskListMarker(done) => {
                self.text(if done { "[x] " } else { "[ ] " }, Role::Text);
            }
            Event::InlineMath(text) | Event::DisplayMath(text) => self.text(&text, Role::Code),
            Event::FootnoteReference(name) => self.text(&format!("[{name}]"), Role::Link),
        }
    }

    /// The code's lines, highlighted when `info` names a language with a
    /// grammar.
    fn code_lines(&self, info: Option<&str>, code: &str) -> Vec<Vec<(String, Role)>> {
        let code = code.strip_suffix('\n').unwrap_or(code);
        let grammar = info.and_then(|info| grammar_for(self.languages, info));
        let spans = match grammar {
            Some(grammar) if code.len() <= HIGHLIGHT_LIMIT => highlight(grammar, code).0,
            _ => Vec::new(),
        };
        let plain = if spans.is_empty() {
            Role::Code
        } else {
            Role::Text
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
                    pieces.push((code[at..from].to_owned(), plain));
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
                pieces.push((code[at..end].to_owned(), plain));
            }
            lines.push(pieces);
            start = end + 1;
        }
        lines
    }
}

/// Leading and trailing spaces and breaks of the pieces dropped.
fn trim(mut pieces: Vec<(String, Role)>) -> Vec<(String, Role)> {
    while let Some((text, _)) = pieces.first_mut() {
        let trimmed = text.trim_start_matches([' ', '\n']);
        if trimmed.is_empty() {
            pieces.remove(0);
        } else {
            *text = trimmed.to_owned();
            break;
        }
    }
    while let Some((text, _)) = pieces.last_mut() {
        let trimmed = text.trim_end_matches([' ', '\n']);
        if trimmed.is_empty() {
            pieces.pop();
        } else {
            text.truncate(trimmed.len());
            break;
        }
    }
    pieces
}

/// The grammar of the language named `info` or having it as a file type.
#[must_use]
pub fn grammar_for(languages: &Languages, info: &str) -> Option<Grammar> {
    let info = info.to_lowercase();
    languages
        .iter()
        .find(|language| language.name == info || language.file_types.contains(&info))
        .and_then(|language| Grammar::from_name(&language.grammar))
}

/// Byte ranges of `code` with their highlight names, and whether the
/// parse found an error; the code blocks of markup and the completion
/// menu's rows are highlighted with it.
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

    fn languages() -> Languages {
        Languages::builtin()
    }

    fn md(text: &str) -> Markup {
        Markup::markdown(text, &languages())
    }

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
        let markup = md("one two three four\nfive\n\nsecond");
        assert_eq!(
            texts(&markup, 10),
            ["one two", "three four", "five", "", "second"]
        );
        assert_eq!(
            texts(&markup, 40),
            ["one two three four five", "", "second"]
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
    fn headings_emphasis_code_and_links_have_roles() {
        let markup = md("# Title\n\nsome *em* `code` [link](http://x) **b**");
        let rows = markup.rows(80);
        assert_eq!(rows[0].text, "Title");
        assert_eq!(roles(&rows[0]), [("Title", Role::Heading)]);
        assert_eq!(rows[1].text, "");
        assert_eq!(rows[2].text, "some em code link b");
        assert_eq!(
            roles(&rows[2]),
            [
                ("em", Role::Emphasis),
                ("code", Role::Code),
                ("link", Role::Link),
                ("b", Role::Emphasis)
            ]
        );
    }

    #[test]
    fn nested_lists_hang_under_their_text() {
        let markup =
            md("- first item here\n- second\n  - inner one\n\n3. x\n\npara\n\n1. one\n2. two\n");
        assert_eq!(
            texts(&markup, 11),
            [
                "• first",
                "  item here",
                "• second",
                "  • inner",
                "    one",
                "",
                "3. x",
                "",
                "para",
                "",
                "1. one",
                "2. two"
            ]
        );
    }

    #[test]
    fn quotes_rules_and_tables() {
        let markup = md("> quoted text\n> more\n\n---\n\n| a | bb |\n|---|---|\n| 1 | 2 |\n");
        let rows = markup.rows(10);
        let shown: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(
            shown,
            [
                "│ quoted",
                "│ text",
                "│ more",
                "",
                "────────",
                "",
                "a  bb",
                "1  2"
            ]
        );
        assert_eq!(roles(&rows[0]), [("│ ", Role::Dim)]);
    }

    #[test]
    fn hard_and_soft_breaks() {
        assert_eq!(texts(&md("a  \nb\nc"), 20), ["a", "b c"]);
        assert_eq!(texts(&md("a\\\nb"), 20), ["a", "b"]);
    }

    #[test]
    fn fences_of_known_languages_are_highlighted() {
        for fence in ["rust", "rs"] {
            let markup = md(&format!("```{fence}\nfn main() {{}}\n```"));
            let rows = markup.rows(40);
            assert_eq!(rows[0].text, "fn main() {}");
            assert!(
                roles(&rows[0])
                    .iter()
                    .any(|(text, role)| *text == "fn" && matches!(role, Role::Syntax(_))),
                "{:?}",
                roles(&rows[0])
            );
        }
    }

    #[test]
    fn unknown_fences_and_indented_code_are_code_cut_not_wrapped() {
        let markup = md("```zzz\nlong line of code\n```\n\n    indented code\n");
        let rows = markup.rows(8);
        let shown: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(shown, ["long li…", "", "indente…"]);
        assert_eq!(roles(&rows[0]), [("long li", Role::Code)]);
    }

    #[test]
    fn html_is_shown_as_text() {
        assert_eq!(texts(&md("a <b>c</b>"), 20), ["a <b>c</b>"]);
    }

    #[test]
    fn rows_are_cached_per_width() {
        let markup = md("one two three");
        let first = markup.rows(5);
        assert!(Arc::ptr_eq(&first, &markup.rows(5)));
        assert_eq!(texts(&markup, 20), ["one two three"]);
        assert!(!Arc::ptr_eq(&first, &markup.rows(5)));
    }

    #[test]
    fn paragraphs_rules_and_appending() {
        let mut markup = Markup::default();
        markup.push_paragraph(vec![
            ("error".to_owned(), Role::Severity(Severity::Error)),
            (": bad\nthing".to_owned(), Role::Text),
            (" (rustc)".to_owned(), Role::Dim),
        ]);
        markup.push_rule();
        markup.append(Markup::plain("doc"));
        let rows = markup.rows(12);
        let shown: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(
            shown,
            [
                "error: bad",
                "thing",
                "(rustc)",
                "",
                "──────────",
                "",
                "doc"
            ]
        );
        assert_eq!(
            roles(&rows[0]),
            [("error", Role::Severity(Severity::Error))]
        );
    }

    #[test]
    fn grammars_by_name_or_file_type() {
        assert_eq!(grammar_for(&languages(), "rust"), Some(Grammar::Rust));
        assert_eq!(grammar_for(&languages(), "RS"), Some(Grammar::Rust));
        assert_eq!(grammar_for(&languages(), "cobol"), None);
    }
}
