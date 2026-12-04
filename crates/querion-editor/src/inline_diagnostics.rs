use std::ops;

use querion_core::RopeSlice;
use querion_core::grapheme::{graphemes, next_grapheme_boundary};
use unicode_width::UnicodeWidthStr;

use crate::command::{Command, Context, Scope};
use crate::cursor;
use crate::diagnostic::{Diagnostic, Severity};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::inlays::Affinity;
use crate::markup::{Role, RoleSpan};
use crate::mode::Mode;
use crate::rows::{Block, BlockSource, Guide, RowGuide, VirtualRow};
use crate::view::ViewId;

pub(crate) const BUILTIN: [Command; 1] = [Command {
    name: "toggle_inline_diagnostics",
    doc: "Show diagnostics inside the text, or stop showing them there.",
    run: toggle_inline_diagnostics,
    scope: Scope::Global,
}];

/// The lowest severity each inline placement shows; `None` shows none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InlineDiagnostics {
    /// On rows under the primary cursor's line.
    pub cursor_line: Option<Severity>,
    /// On rows under every other line.
    pub other_lines: Option<Severity>,
    /// After a line's text.
    pub end_of_line: Option<Severity>,
}

impl Default for InlineDiagnostics {
    fn default() -> Self {
        Self {
            cursor_line: Some(Severity::Warning),
            other_lines: None,
            end_of_line: Some(Severity::Warning),
        }
    }
}

/// What a line shows after its text: its most severe diagnostic's first
/// message line, and how many more on the line pass the threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndOfLine<'a> {
    pub line: usize,
    pub severity: Severity,
    pub message: &'a str,
    pub more: usize,
}

/// What a view's diagnostics rows were last built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DiagnosticsKey {
    stamp: u64,
    version: u64,
    /// `None` when every line has the same threshold.
    cursor_line: Option<usize>,
    width: usize,
    /// The wrap width's bits and the measure's generation, when lines wrap.
    wrap: Option<(u32, u64)>,
    /// The generation of the document's inlays.
    inlays: u64,
    settings: InlineDiagnostics,
}

/// Cells of the connector and the space after it before a message.
const CONNECTOR: usize = 3;
/// The fewest cells a message row gets.
const MIN_ROOM: usize = 24;
/// The most rows one diagnostic takes.
const MAX_ROWS: usize = 8;

fn passes(severity: Severity, threshold: Option<Severity>) -> bool {
    threshold.is_some_and(|lowest| severity <= lowest)
}

/// The cells of `text` from its start to char `to`, tabs reaching the
/// next multiple of `tab_width`, with the cells of the texts `inlays`
/// show before the chars they are at, sorted, up to `to` itself. A `to`
/// inside a grapheme counts the whole grapheme.
fn column(text: RopeSlice<'_>, to: usize, tab_width: usize, inlays: &[(usize, &str)]) -> usize {
    let mut at = 0;
    let mut cells = 0;
    let mut inlays = inlays.iter().peekable();
    let mut graphemes = graphemes(text);
    loop {
        while let Some(&&(pos, shown)) = inlays.peek()
            && pos <= at
        {
            cells += shown.width();
            inlays.next();
        }
        if at >= to {
            break;
        }
        let Some(grapheme) = graphemes.next() else {
            break;
        };
        if grapheme == "\t" {
            let tab = tab_width.max(1);
            cells = (cells / tab + 1) * tab;
        } else {
            cells += grapheme.width();
        }
        at += grapheme.chars().count();
    }
    cells
}

/// One row being laid out: its text, the roles of its bytes and its
/// connectors.
#[derive(Debug, Default)]
struct Row {
    text: String,
    spans: Vec<RoleSpan>,
    guides: Vec<RowGuide>,
    cells: usize,
}

impl Row {
    fn push(&mut self, text: &str, role: Role) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        self.cells += text.width();
        if role == Role::Text {
            return;
        }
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

    /// `guide` drawn in `role` over `cells` spaces.
    fn guide(&mut self, guide: Guide, cells: usize, role: Role) {
        self.guides.push(RowGuide {
            byte: self.text.len(),
            guide,
            role,
        });
        self.push(&" ".repeat(cells), Role::Text);
    }

    fn pad_to(&mut self, cells: usize) {
        let pad = cells.saturating_sub(self.cells);
        self.push(&" ".repeat(pad), Role::Text);
    }

    fn finish(self) -> VirtualRow {
        VirtualRow {
            text: self.text,
            spans: self.spans,
            background: None,
            marks: Vec::new(),
            guides: self.guides,
        }
    }
}

#[derive(Debug)]
enum Token<'a> {
    Word(&'a str, Role),
    Space,
    Break,
}

fn tokens<'a>(pieces: &[(&'a str, Role)]) -> Vec<Token<'a>> {
    let mut out = Vec::new();
    for &(text, role) in pieces {
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                out.push(Token::Break);
            }
            let mut rest = line;
            while !rest.is_empty() {
                let space = rest.find([' ', '\t', '\r']).unwrap_or(rest.len());
                if space > 0 {
                    out.push(Token::Word(&rest[..space], role));
                    rest = &rest[space..];
                } else {
                    out.push(Token::Space);
                    rest = &rest[1..];
                }
            }
        }
    }
    out
}

/// `word`'s graphemes in pieces of at most `room` cells, one grapheme at
/// least.
fn split_word(word: &str, room: usize) -> Vec<&str> {
    let slice = RopeSlice::from(word);
    let mut parts = Vec::new();
    let (mut start, mut at, mut cells) = (0, 0, 0);
    let byte = |chars: usize| slice.char_to_byte(chars);
    while at < slice.len_chars() {
        let next = next_grapheme_boundary(slice, at).max(at + 1);
        let width = word[byte(at)..byte(next)].width();
        if cells > 0 && cells + width > room {
            parts.push(&word[byte(start)..byte(at)]);
            start = at;
            cells = 0;
        }
        cells += width;
        at = next;
    }
    if start < at {
        parts.push(&word[byte(start)..]);
    }
    parts
}

/// The pieces in rows of at most `room` cells, broken at spaces, words
/// wider than a row cut by grapheme, the spaces at a break dropped.
fn wrap<'a>(pieces: &[(&'a str, Role)], room: usize) -> Vec<Vec<(&'a str, Role)>> {
    let mut rows = vec![Vec::new()];
    let mut used = 0;
    let mut spaces = 0;
    for token in tokens(pieces) {
        match token {
            Token::Break => {
                rows.push(Vec::new());
                used = 0;
                spaces = 0;
            }
            Token::Space => {
                if used > 0 {
                    spaces += 1;
                }
            }
            Token::Word(word, role) => {
                let width = word.width();
                if used > 0 && used + spaces + width > room {
                    rows.push(Vec::new());
                    used = 0;
                    spaces = 0;
                }
                let row = rows.last_mut().unwrap_or_else(|| unreachable!());
                if spaces > 0 {
                    let joined = row.last().map_or(Role::Text, |&(_, last)| last);
                    row.push((" ", if joined == role { role } else { Role::Text }));
                    used += spaces.min(1);
                    spaces = 0;
                }
                if width <= room.saturating_sub(used) {
                    row.push((word, role));
                    used += width;
                    continue;
                }
                let parts = split_word(word, room);
                let last = parts.len().saturating_sub(1);
                for (i, part) in parts.into_iter().enumerate() {
                    if i > 0 {
                        rows.push(Vec::new());
                    }
                    rows.last_mut()
                        .unwrap_or_else(|| unreachable!())
                        .push((part, role));
                    used = if i == last { part.width() } else { 0 };
                }
            }
        }
    }
    rows
}

/// A diagnostic placed on its line: its column in cells and what it
/// shows.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Placed<'a> {
    pub(crate) column: usize,
    pub(crate) item: &'a Diagnostic,
}

/// The message pieces of a diagnostic: the message in its severity's
/// role, then its source and code dimmed after the first line.
fn pieces(item: &Diagnostic) -> Vec<(&str, Role)> {
    let role = Role::Severity(item.severity);
    let (first, rest) = item
        .message
        .split_once('\n')
        .map_or((item.message.as_str(), None), |(a, b)| (a, Some(b)));
    let mut out = vec![(first.trim_end(), role)];
    let origin: Vec<&str> = [item.source.as_deref(), item.code.as_deref()]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect();
    if !origin.is_empty() {
        if !first.trim().is_empty() {
            out.push((" ", Role::Text));
        }
        for (i, part) in origin.into_iter().enumerate() {
            if i > 0 {
                out.push((" ", Role::Dim));
            }
            out.push((part, Role::Dim));
        }
    }
    if let Some(rest) = rest {
        out.push(("\n", role));
        out.push((rest, role));
    }
    out
}

/// The rows under a line showing `placed`, laid out rightmost first: a
/// last connector at each one's column, a middle one over another at the
/// same column, and a line down from every column still to come, each
/// over spaces. Messages wrap to `width`
/// cells, at least [`MIN_ROOM`] of text, columns moving left to give it.
pub(crate) fn layout(placed: &[Placed<'_>], width: usize) -> Vec<VirtualRow> {
    let limit = width.saturating_sub(MIN_ROOM + CONNECTOR);
    let mut placed: Vec<(usize, &Diagnostic)> = placed
        .iter()
        .map(|p| (p.column.min(limit), p.item))
        .collect();
    placed.sort_by_key(|&(column, item)| (column, item.start, item.severity));
    let mut out = Vec::new();
    for at in (0..placed.len()).rev() {
        let (column, item) = placed[at];
        let pending = &placed[..at];
        let below = |row: &mut Row, own: bool| {
            let mut columns: Vec<(usize, Severity)> = Vec::new();
            for &(c, item) in pending {
                if c < column || (own && c == column) {
                    match columns.last_mut() {
                        Some(last) if last.0 == c => last.1 = item.severity,
                        _ => columns.push((c, item.severity)),
                    }
                }
            }
            for (c, severity) in columns {
                row.pad_to(c);
                row.guide(Guide::Through, 1, Role::Severity(severity));
            }
        };
        let stacked = pending.last().is_some_and(|&(c, _)| c == column);
        let role = Role::Severity(item.severity);
        let room = width.saturating_sub(column + CONNECTOR).max(MIN_ROOM);
        let mut lines = wrap(&pieces(item), room);
        if lines.len() > MAX_ROWS {
            lines.truncate(MAX_ROWS);
            if let Some(last) = lines.last_mut() {
                ellipsize(last, room);
            }
        }
        for (i, line) in lines.into_iter().enumerate() {
            let mut row = Row::default();
            if i == 0 {
                below(&mut row, false);
                row.pad_to(column);
                let guide = if stacked { Guide::Middle } else { Guide::Last };
                row.guide(guide, CONNECTOR, role);
            } else {
                below(&mut row, true);
                row.pad_to(column + CONNECTOR);
            }
            for (text, role) in line {
                row.push(text, role);
            }
            out.push(row.finish());
        }
    }
    out
}

/// The row cut so `…` fits after it in `room` cells, then `…`.
fn ellipsize(row: &mut Vec<(&str, Role)>, room: usize) {
    let role = row.last().map_or(Role::Text, |&(_, role)| role);
    let mut used: usize = row.iter().map(|(text, _)| text.width()).sum();
    while used + 1 > room {
        let Some((text, role)) = row.pop() else {
            break;
        };
        used -= text.width();
        let keep = room.saturating_sub(used + 1);
        if keep > 0 {
            let part = split_word(text, keep).into_iter().next().unwrap_or("");
            if part.width() <= keep {
                row.push((part, role));
                used += part.width();
            }
        }
    }
    row.push(("…", role));
}

/// Each line in `lines` with diagnostics starting on it, its chars and
/// those diagnostics, for diagnostics sorted by start.
fn by_line<'a>(
    text: RopeSlice<'_>,
    items: &'a [Diagnostic],
    lines: ops::Range<usize>,
) -> impl Iterator<Item = (usize, ops::Range<usize>, &'a [Diagnostic])> {
    let total = text.len_lines();
    let lines = lines.start.min(total)..lines.end.min(total);
    let from = text.line_to_char(lines.start);
    let mut at = items.partition_point(|item| item.start < from);
    let end = if lines.end >= total {
        items.len()
    } else {
        let end_char = text.line_to_char(lines.end);
        items.partition_point(|item| item.start < end_char)
    };
    std::iter::from_fn(move || {
        if at >= end {
            return None;
        }
        let line = text.char_to_line(items[at].start);
        let next = if line + 1 < total {
            text.line_to_char(line + 1)
        } else {
            usize::MAX
        };
        let chars = text.line_to_char(line)..next.min(text.len_chars());
        let stop = at + items[at..end].partition_point(|item| item.start < next);
        let found = (line, chars, &items[at..stop]);
        at = stop;
        Some(found)
    })
}

impl Editor {
    /// Sets each inline placement's lowest severity; every view shows
    /// them at once.
    pub fn set_inline_diagnostics(&mut self, settings: InlineDiagnostics) {
        self.inline_diagnostics = settings;
        self.sync_diagnostic_blocks();
    }

    #[must_use]
    pub const fn inline_diagnostics(&self) -> InlineDiagnostics {
        self.inline_diagnostics
    }

    /// Whether diagnostics show inside the text; `toggle_inline_diagnostics`
    /// flips it for the run.
    #[must_use]
    pub const fn inline_diagnostics_shown(&self) -> bool {
        self.inline_shown
    }

    /// Shows or hides both inline placements in every view.
    pub fn set_inline_diagnostics_shown(&mut self, shown: bool) {
        self.inline_shown = shown;
        self.sync_diagnostic_blocks();
    }

    /// Gives each view the rows of its diagnostics under their lines,
    /// built again when what they show moved. The focused view keeps its
    /// rows in insert mode, so diagnostics arriving while typing never
    /// move the text.
    pub(crate) fn sync_diagnostic_blocks(&mut self) {
        let ids: Vec<ViewId> = self.views.keys().copied().collect();
        for view in ids {
            self.sync_view_diagnostics(view);
        }
    }

    pub(crate) fn sync_view_diagnostics(&mut self, view: ViewId) {
        if self.window.mode == Mode::Insert && self.window.focused == view {
            return;
        }
        let Some(v) = self.views.get(&view) else {
            return;
        };
        let Some(doc) = self.documents.get(&v.document) else {
            return;
        };
        let settings = self.inline_diagnostics;
        let rows_on = settings.cursor_line.is_some() || settings.other_lines.is_some();
        if !self.inline_shown || !rows_on || doc.diagnostics().is_empty() {
            if v.diagnostics_key.is_some() || !v.diagnostic_lines.is_empty() {
                let v = self.views.get_mut(&view).unwrap_or_else(|| unreachable!());
                v.diagnostics_key = None;
                v.diagnostic_lines.clear();
                let _ = self.set_blocks(view, BlockSource::Diagnostics, Vec::new());
            }
            return;
        }
        let text = doc.rope.slice(..);
        let cursor_line = text.char_to_line(cursor::cursor_position(text, v.selection.primary()));
        let wrap = self.wrap_of(v);
        let key = DiagnosticsKey {
            stamp: doc.diagnostics_stamp,
            version: doc.version,
            cursor_line: (settings.cursor_line != settings.other_lines).then_some(cursor_line),
            width: v.width,
            wrap: wrap.map(|wrap| (wrap.width.to_bits(), wrap.generation)),
            inlays: doc.inlays.generation(),
            settings,
        };
        if v.diagnostics_key == Some(key) {
            return;
        }
        let wrapped = wrap.and_then(|_| self.layout_of(v));
        let mut blocks = Vec::new();
        let mut lines = Vec::new();
        for (line, chars, items) in by_line(text, doc.diagnostics(), 0..text.len_lines()) {
            let threshold = if line == cursor_line {
                settings.cursor_line
            } else {
                settings.other_lines
            };
            let start = chars.start;
            let breaks = wrapped.as_ref().map(|rows| rows.breaks(line));
            let placed: Vec<Placed<'_>> = items
                .iter()
                .filter(|item| passes(item.severity, threshold))
                .map(|item| {
                    let offset = item.start - start;
                    let part = breaks.as_deref().map_or(0, |breaks| {
                        breaks
                            .iter()
                            .rev()
                            .find(|&&at| at <= offset)
                            .copied()
                            .unwrap_or(0)
                    });
                    let row_start = start + part;
                    let from = text.slice(row_start..chars.end);
                    let inlays: Vec<(usize, &str)> = doc
                        .inlays
                        .between(row_start, item.start + 1)
                        .into_iter()
                        .filter(|inlay| {
                            inlay.pos > row_start || part == 0 || inlay.affinity == Affinity::After
                        })
                        .map(|inlay| (inlay.pos - row_start, inlay.content.text()))
                        .collect();
                    Placed {
                        column: column(from, offset - part, self.tab_width, &inlays),
                        item,
                    }
                })
                .collect();
            if placed.is_empty() {
                continue;
            }
            lines.push(line);
            blocks.push(Block {
                line: line + 1,
                rows: layout(&placed, v.width),
            });
        }
        let had = v.diagnostics_key.is_some() || !v.diagnostic_lines.is_empty();
        let v = self.views.get_mut(&view).unwrap_or_else(|| unreachable!());
        v.diagnostics_key = Some(key);
        v.diagnostic_lines = lines;
        if had || !blocks.is_empty() {
            let _ = self.set_blocks(view, BlockSource::Diagnostics, blocks);
        }
    }

    /// What each line of `lines` in the view shows after its text, for
    /// the lines with a diagnostic passing the `end_of_line` threshold;
    /// none on lines whose diagnostics show on rows under them, nor on
    /// the focused view's cursor line in insert mode.
    ///
    /// # Errors
    ///
    /// `UnknownView`.
    pub fn end_of_line_diagnostics(
        &self,
        view: ViewId,
        lines: ops::Range<usize>,
    ) -> Result<Vec<EndOfLine<'_>>, EditorError> {
        let v = self
            .views
            .get(&view)
            .ok_or(EditorError::UnknownView(view))?;
        let threshold = self.inline_diagnostics.end_of_line;
        let Some(doc) = self.documents.get(&v.document) else {
            return Ok(Vec::new());
        };
        if !self.inline_shown || threshold.is_none() {
            return Ok(Vec::new());
        }
        let text = doc.rope.slice(..);
        let typing = (self.window.mode == Mode::Insert && self.window.focused == view)
            .then(|| text.char_to_line(cursor::cursor_position(text, v.selection.primary())));
        let mut out = Vec::new();
        for (line, _, items) in by_line(text, doc.diagnostics(), lines) {
            if typing == Some(line) || v.diagnostic_lines.binary_search(&line).is_ok() {
                continue;
            }
            let mut shown = items.iter().filter(|item| passes(item.severity, threshold));
            let Some(first) = shown.next() else {
                continue;
            };
            let mut best = first;
            let mut count = 1;
            for item in shown {
                count += 1;
                if item.severity < best.severity {
                    best = item;
                }
            }
            out.push(EndOfLine {
                line,
                severity: best.severity,
                message: best.message.lines().next().unwrap_or_default(),
                more: count - 1,
            });
        }
        Ok(out)
    }
}

#[allow(clippy::unnecessary_wraps)]
fn toggle_inline_diagnostics(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    let shown = !editor.inline_diagnostics_shown();
    editor.set_inline_diagnostics_shown(shown);
    editor.set_message(if shown {
        "inline diagnostics shown"
    } else {
        "inline diagnostics hidden"
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use querion_core::Rope;

    use super::*;

    fn item(start: usize, severity: Severity, message: &str) -> Diagnostic {
        Diagnostic {
            start,
            end: start,
            severity,
            message: message.to_owned(),
            source: None,
            code: None,
            docs: None,
            server: 0,
        }
    }

    fn texts(rows: &[VirtualRow]) -> Vec<String> {
        rows.iter().map(VirtualRow::sketch).collect()
    }

    fn guides(row: &VirtualRow) -> Vec<(usize, Guide, Severity)> {
        row.guides
            .iter()
            .map(|guide| {
                let Role::Severity(severity) = guide.role else {
                    panic!("{guide:?}");
                };
                (guide.byte, guide.guide, severity)
            })
            .collect()
    }

    fn rows(placed: &[(usize, &Diagnostic)], width: usize) -> Vec<VirtualRow> {
        let placed: Vec<Placed<'_>> = placed
            .iter()
            .map(|&(column, item)| Placed { column, item })
            .collect();
        layout(&placed, width)
    }

    #[test]
    fn one_diagnostic_points_at_its_column() {
        let a = item(0, Severity::Error, "bad");
        assert_eq!(texts(&rows(&[(4, &a)], 80)), ["    └─ bad"]);
    }

    #[test]
    fn rightmost_first_keeps_bars_of_those_to_come() {
        let a = item(0, Severity::Warning, "unused variable: `input`");
        let b = item(0, Severity::Error, "cannot add `&str` to `u32`");
        let out = rows(&[(12, &a), (27, &b)], 80);
        assert_eq!(
            texts(&out),
            [
                "            │              └─ cannot add `&str` to `u32`",
                "            └─ unused variable: `input`",
            ]
        );
        assert_eq!(
            guides(&out[0]),
            [
                (12, Guide::Through, Severity::Warning),
                (27, Guide::Last, Severity::Error)
            ]
        );
        assert_eq!(guides(&out[1]), [(12, Guide::Last, Severity::Warning)]);
        assert_eq!(
            out[0].spans,
            [RoleSpan {
                bytes: 30..out[0].text.len(),
                role: Role::Severity(Severity::Error)
            }]
        );
    }

    #[test]
    fn connectors_are_spaces_in_the_text() {
        let a = item(0, Severity::Warning, "left");
        let b = item(1, Severity::Error, "a\nb");
        let c = item(2, Severity::Hint, "top");
        let out = rows(&[(0, &a), (0, &c), (4, &b)], 80);
        assert_eq!(texts(&out), ["│   └─ a", "│      b", "├─ top", "└─ left"]);
        assert!(out.iter().all(|row| row.text.is_ascii()));
        assert_eq!(out[0].text, "       a");
        assert_eq!(
            guides(&out[0]),
            [
                (0, Guide::Through, Severity::Hint),
                (4, Guide::Last, Severity::Error)
            ]
        );
        assert_eq!(guides(&out[1]), [(0, Guide::Through, Severity::Hint)]);
        assert_eq!(guides(&out[2]), [(0, Guide::Middle, Severity::Hint)]);
        assert_eq!(guides(&out[3]), [(0, Guide::Last, Severity::Warning)]);
    }

    #[test]
    fn same_column_stacks_with_a_tee() {
        let a = item(0, Severity::Error, "first");
        let b = item(1, Severity::Error, "second");
        let out = rows(&[(2, &a), (2, &b)], 80);
        assert_eq!(texts(&out), ["  ├─ second", "  └─ first"]);
    }

    #[test]
    fn continuation_rows_keep_bars_and_indent() {
        let a = item(0, Severity::Error, "left");
        let b = item(1, Severity::Error, "line one\nline two");
        let out = rows(&[(0, &a), (4, &b)], 80);
        assert_eq!(
            texts(&out),
            ["│   └─ line one", "│      line two", "└─ left"]
        );
        let c = item(2, Severity::Error, "top\nmore");
        let out = rows(&[(0, &a), (0, &c)], 80);
        assert_eq!(texts(&out), ["├─ top", "│  more", "└─ left"]);
    }

    #[test]
    fn source_and_code_are_dim_after_the_first_line() {
        let mut a = item(0, Severity::Error, "mismatched\nnote");
        a.source = Some("rustc".to_owned());
        a.code = Some("E0308".to_owned());
        let out = rows(&[(0, &a)], 80);
        assert_eq!(texts(&out), ["└─ mismatched rustc E0308", "   note"]);
        assert_eq!(
            out[0].spans,
            [
                RoleSpan {
                    bytes: "   ".len().."   mismatched".len(),
                    role: Role::Severity(Severity::Error)
                },
                RoleSpan {
                    bytes: "   mismatched ".len()..out[0].text.len(),
                    role: Role::Dim
                },
            ]
        );
    }

    #[test]
    fn long_messages_wrap_at_words() {
        let a = item(0, Severity::Error, "aaaa bbbb cccc dddd eeee ffff gggg");
        let out = rows(&[(0, &a)], 27);
        assert_eq!(texts(&out), ["└─ aaaa bbbb cccc dddd eeee", "   ffff gggg"]);
        let long = "x".repeat(30);
        let b = item(0, Severity::Error, &long);
        let out = rows(&[(0, &b)], 27);
        assert_eq!(
            texts(&out),
            [
                format!("└─ {}", "x".repeat(24)),
                format!("   {}", "x".repeat(6))
            ]
        );
    }

    #[test]
    fn rows_stop_at_eight_with_an_ellipsis() {
        let message: Vec<String> = (0..12).map(|i| format!("line {i}")).collect();
        let a = item(0, Severity::Hint, &message.join("\n"));
        let out = rows(&[(0, &a)], 80);
        assert_eq!(out.len(), MAX_ROWS);
        assert_eq!(out[7].text, "   line 7…");
        let full = item(
            0,
            Severity::Hint,
            &format!("{}{}\nw", "y\n".repeat(7), "z".repeat(24)),
        );
        let out = rows(&[(0, &full)], 27);
        assert_eq!(out.len(), MAX_ROWS);
        assert_eq!(out[7].text, format!("   {}…", "z".repeat(23)));
    }

    #[test]
    fn a_column_near_the_right_edge_moves_left() {
        let a = item(0, Severity::Error, "near the edge");
        let out = rows(&[(70, &a)], 80);
        assert_eq!(texts(&out), [format!("{}└─ near the edge", " ".repeat(53))]);
        let out = rows(&[(10, &a)], 20);
        assert_eq!(texts(&out), ["└─ near the edge"]);
    }

    #[test]
    fn columns_count_tabs_and_wide_chars() {
        let text = RopeSlice::from("\tab\u{4e2d}x");
        assert_eq!(column(text, 0, 4, &[]), 0);
        assert_eq!(column(text, 1, 4, &[]), 4);
        assert_eq!(column(text, 3, 4, &[]), 6);
        assert_eq!(column(text, 4, 4, &[]), 8);
        assert_eq!(column(RopeSlice::from("ab\tc"), 3, 4, &[]), 4);
        assert_eq!(column(RopeSlice::from("e\u{301}x"), 2, 4, &[]), 1);
        assert_eq!(column(RopeSlice::from("ab"), 9, 4, &[]), 2);
        let inlays = [(0, "xy"), (3, crate::SWATCH_TEXT), (4, "no")];
        assert_eq!(column(RopeSlice::from("ab\tc"), 3, 4, &inlays), 10);
    }

    #[test]
    fn an_empty_message_shows_only_its_origin() {
        let mut a = item(0, Severity::Error, "");
        a.source = Some("lint".to_owned());
        assert_eq!(texts(&rows(&[(3, &a)], 80)), ["   └─ lint"]);
    }

    #[test]
    fn diagnostics_group_by_their_start_line() {
        let text = RopeSlice::from("ab\ncd\nef");
        let items = [
            item(0, Severity::Error, "a"),
            item(2, Severity::Error, "b"),
            item(6, Severity::Error, "c"),
            item(8, Severity::Error, "d"),
        ];
        let lines: Vec<(usize, usize)> = by_line(text, &items, 0..3)
            .map(|(line, _, items)| (line, items.len()))
            .collect();
        assert_eq!(lines, [(0, 2), (2, 2)]);
        let chars: Vec<ops::Range<usize>> = by_line(text, &items, 0..3)
            .map(|(_, chars, _)| chars)
            .collect();
        assert_eq!(chars, [0..3, 6..8]);
        let lines: Vec<usize> = by_line(text, &items, 1..2)
            .map(|(line, _, _)| line)
            .collect();
        assert_eq!(lines, Vec::<usize>::new());
        let lines: Vec<usize> = by_line(text, &items, 2..9)
            .map(|(line, _, _)| line)
            .collect();
        assert_eq!(lines, [2]);
    }

    #[test]
    fn thresholds_pass_the_more_severe() {
        assert!(passes(Severity::Error, Some(Severity::Warning)));
        assert!(passes(Severity::Warning, Some(Severity::Warning)));
        assert!(!passes(Severity::Info, Some(Severity::Warning)));
        assert!(!passes(Severity::Error, None));
    }

    fn stepped_column(
        text: RopeSlice<'_>,
        to: usize,
        tab_width: usize,
        inlays: &[(usize, &str)],
    ) -> usize {
        let to = to.min(text.len_chars());
        let mut at = 0;
        let mut cells = 0;
        let mut inlays = inlays.iter().peekable();
        loop {
            while let Some(&&(pos, shown)) = inlays.peek()
                && pos <= at
            {
                cells += shown.width();
                inlays.next();
            }
            if at >= to {
                break;
            }
            let next = next_grapheme_boundary(text, at).max(at + 1);
            let grapheme = text.slice(at..next.min(text.len_chars())).to_string();
            if grapheme == "\t" {
                let tab = tab_width.max(1);
                cells = (cells / tab + 1) * tab;
            } else {
                cells += grapheme.width();
            }
            at = next;
        }
        cells
    }

    fn piece() -> impl Strategy<Value = &'static str> {
        prop::sample::select(vec![
            "a", "b", " ", "\t", "\r\n", "\n", "\u{301}", "\u{4e2d}", "🇺", "🇦", "\u{200d}", "👩",
            "💻", "\u{2764}", "\u{fe0f}", "\u{94d}", "\u{915}",
        ])
    }

    proptest! {
        #[test]
        fn column_on_the_line_matches_steps_on_the_rest_of_the_text(
            pieces in prop::collection::vec(piece(), 1..3000),
            at in 0usize..6000,
            tab_width in 0usize..9,
            inlays in prop::collection::vec((0usize..200, "[xy]{0,3}"), 0..4),
        ) {
            let rope = Rope::from_str(&pieces.concat());
            let text = rope.slice(..);
            let at = at % (text.len_chars() + 1);
            let line = text.char_to_line(at);
            let start = text.line_to_char(line);
            let end = if line + 1 < text.len_lines() {
                text.line_to_char(line + 1)
            } else {
                text.len_chars()
            };
            let to = at - start;
            let mut inlays: Vec<(usize, &str)> = inlays
                .iter()
                .map(|(pos, shown)| (pos % (to + 1), shown.as_str()))
                .collect();
            inlays.sort_by_key(|&(pos, _)| pos);
            prop_assert_eq!(
                column(text.slice(start..end), to, tab_width, &inlays),
                stepped_column(text.slice(start..), to, tab_width, &inlays)
            );
        }
    }
}
