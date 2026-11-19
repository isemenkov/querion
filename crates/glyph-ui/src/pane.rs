use std::ops;

use glyph_core::grapheme::next_grapheme_boundary;
use glyph_core::{Range, RopeSlice};
use glyph_editor::{
    Conflict, Diagnostic, DiffMark, Document, DocumentId, Editor, Focus, FollowX, JumpMark,
    LineInfo, LogView, Marker, Mode, ROW_UNITS, Role, RowMap, Stage, Top, View, ViewId, ViewRow,
    VirtualRow, conflicts_in, cursor_position,
};
use glyph_render::{Carets, ColorSpan, Face, Layer, Quad, Rect, Rgba, TextRun};

use crate::component::{Component, Frame, Size, Viewport, clipped, is_empty, push_clipped};
use crate::graph;
use crate::lines::{Lines, Shaped};

/// Above the first line; the gutter left of the text keeps it off the
/// pane's edge.
pub(crate) const TOP_PADDING: f32 = 4.0;
const BAR_WIDTH: f32 = 2.0;
const UNDERLINE: f32 = 2.0;

/// A view's text, search hits, selections, diagnostics and cursors from
/// the top line the view holds. Unfocused, it draws no current line and its cursors as steady
/// blocks in the secondary cursor color.
#[derive(Debug, Clone, Copy)]
pub struct EditorPane {
    view: ViewId,
    focused: bool,
}

impl EditorPane {
    #[must_use]
    pub const fn new(view: ViewId, focused: bool) -> Self {
        Self { view, focused }
    }

    #[must_use]
    pub const fn view(&self) -> ViewId {
        self.view
    }

    /// Whole lines that fit `area`.
    #[must_use]
    pub fn rows(area: Rect, line_height: f32) -> usize {
        rows_in(area, line_height, f32::floor)
    }

    /// Whole cells that fit `area`.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn columns(area: Rect, cell_width: f32) -> usize {
        if cell_width <= 0.0 {
            return 0;
        }
        (area.width / cell_width).max(0.0).floor() as usize
    }

    pub(crate) fn viewport(self, area: Rect, frame: &Frame<'_>) -> Viewport {
        Viewport {
            view: self.view,
            rows: Self::rows(area, frame.line_height),
            columns: Self::columns(area, frame.cell_width),
            width: area.width.max(0.0),
        }
    }

    /// What the view's text drew in `area` with its lines `shaped`: the
    /// primary cursor's block from its line's start and the widest line.
    pub(crate) fn follow(
        self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<FollowX> {
        let document = document_of(editor, self.view)?;
        let text = document.text().slice(..);
        let view = editor.view(self.view).ok()?;
        let screen = Screen::new(editor, self.view, area, frame.line_height)?;
        let pos = cursor_position(text, view.selection().primary());
        let line = text.char_to_line(pos);
        let rows = Rows::new(
            text,
            shaped,
            &screen,
            LineTable::new(text, line..line + 1),
            area,
            frame,
        );
        let cursor = rows
            .row_at(pos)
            .map(|row| rows.block_x(&row, pos, frame.cell_width));
        Some(FollowX {
            cursor,
            width: area.width.max(0.0),
            widest: rows.widest(),
            cell: frame.cell_width,
        })
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn rows_in(area: Rect, line_height: f32, round: fn(f32) -> f32) -> usize {
    if line_height <= 0.0 {
        return 0;
    }
    round(((area.height - TOP_PADDING) / line_height).max(0.0)) as usize
}

/// The rows of a view drawn in an area, the last one maybe cut.
pub(crate) struct Screen<'a> {
    pub(crate) map: &'a RowMap,
    pub(crate) lines: usize,
    /// The first drawn row.
    pub(crate) top: Top,
    pub(crate) rows: Vec<ViewRow>,
    /// Each drawn text row's char offsets from its line's start, its
    /// line's content end on its last row, and whether it is that row.
    pub(crate) spans: Vec<(usize, usize, bool)>,
    /// Whether the view wraps its lines.
    pub(crate) wraps: bool,
    /// Logical pixels of text scrolled off the left edge.
    pub(crate) left: f32,
    /// Each drawn row's top, below the gap above it.
    pub(crate) ys: Vec<f32>,
    /// The gap above each drawn row in units, of the code blocks ending
    /// above it, of the separator between siblings and of those
    /// starting on it; none above the first.
    pub(crate) gaps: Vec<(usize, usize, usize)>,
    /// The row above the first drawn one, when there is one.
    pub(crate) above: Option<ViewRow>,
    /// The first row's top.
    pub(crate) origin: f32,
    pub(crate) line_height: f32,
    /// Whether the last drawn row is the view's last.
    pub(crate) end: bool,
}

impl<'a> Screen<'a> {
    #[allow(clippy::cast_precision_loss)]
    pub(crate) fn new(
        editor: &'a Editor,
        id: ViewId,
        area: Rect,
        line_height: f32,
    ) -> Option<Self> {
        let view = editor.view(id).ok()?;
        let layout = editor.view_rows(id).ok()?;
        let top = layout.clamp(view.anchor());
        let origin = area.y + TOP_PADDING;
        let bottom = area.y + area.height;
        let unit = line_height / ROW_UNITS as f32;
        let (mut rows, mut ys, mut gaps) = (Vec::new(), Vec::new(), Vec::new());
        let (mut at, mut y, mut end) = (top, origin, false);
        while line_height > 0.0 && y < bottom {
            let gap = if rows.is_empty() {
                (0, 0, 0)
            } else {
                layout.gap(at)
            };
            y += (gap.0 + gap.1 + gap.2) as f32 * unit;
            if y >= bottom {
                break;
            }
            rows.push(layout.at(at));
            ys.push(y);
            gaps.push(gap);
            y += line_height;
            let next = layout.forward(at, 1);
            if next == at {
                end = true;
                break;
            }
            at = next;
        }
        let above = (top != layout.first()).then(|| layout.at(layout.backward(top, 1)));
        let spans = rows
            .iter()
            .map(|row| match *row {
                ViewRow::Line { line, part } => {
                    let (start, end) = layout.span(line, part);
                    (start, end, part + 1 >= layout.parts(line))
                }
                ViewRow::Virtual { .. } => (0, 0, true),
            })
            .collect();
        Some(Self {
            map: layout.map(),
            lines: layout.lines(),
            top,
            rows,
            spans,
            wraps: layout.wraps(),
            left: view.left(),
            ys,
            gaps,
            above,
            origin,
            line_height,
            end,
        })
    }

    /// The top of drawn row `n`, which may lie outside the drawn rows:
    /// rows above them and below them one line height apart.
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_wrap)]
    pub(crate) fn y(&self, n: isize) -> f32 {
        let len = self.ys.len() as isize;
        match usize::try_from(n) {
            Ok(at) if n < len => self.ys[at],
            _ if n < 0 || len == 0 => {
                self.ys.first().copied().unwrap_or(self.origin) + n as f32 * self.line_height
            }
            _ => self.ys[self.ys.len() - 1] + (n - len + 1) as f32 * self.line_height,
        }
    }

    /// The bottom of the row above drawn row `n`: where a mark over rows
    /// up to `n` ends, leaving out the gap above `n`.
    pub(crate) fn bottom_above(&self, n: isize) -> f32 {
        self.y(n - 1) + self.line_height
    }

    /// Whether drawn row `n` has a gap above it.
    pub(crate) fn gap_above(&self, n: usize) -> bool {
        self.gaps
            .get(n)
            .is_some_and(|&(ends, between, starts)| ends + between + starts > 0)
    }

    /// The drawn row showing the first row of `line`.
    pub(crate) fn n_of(&self, line: usize) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| *row == ViewRow::Line { line, part: 0 })
    }

    /// The drawn rows of `line`'s text with their parts.
    pub(crate) fn rows_of(&self, line: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.rows
            .iter()
            .enumerate()
            .filter_map(move |(n, row)| match *row {
                ViewRow::Line { line: at, part } if at == line => Some((n, part)),
                _ => None,
            })
    }

    /// The rows above `line`'s first row and its own up to `skip`, as
    /// `Top` counts them.
    fn skip_of(&self, row: ViewRow) -> (usize, usize) {
        match row {
            ViewRow::Virtual { line, index } => (line, index),
            ViewRow::Line { line, part } => (line, self.map.block_len(line, self.lines) + part),
        }
    }

    /// The drawn row of `at`, counted on from the drawn rows of its line
    /// when it is not drawn; -1 above them all, one past them below.
    #[allow(clippy::cast_possible_wrap)]
    pub(crate) fn index(&self, at: Top) -> isize {
        let found = self
            .rows
            .iter()
            .enumerate()
            .find(|(_, row)| self.skip_of(**row).0 == at.line);
        if let Some((n, row)) = found {
            let (_, skip) = self.skip_of(*row);
            return n as isize + at.skip as isize - skip as isize;
        }
        let before = self
            .rows
            .first()
            .is_none_or(|row| at.line < self.skip_of(*row).0);
        if before && !self.rows.is_empty() {
            -1
        } else {
            self.rows.len() as isize + 1
        }
    }

    /// The drawn lines; empty at the first line below the rows when they
    /// show none.
    pub(crate) fn lines(&self) -> ops::Range<usize> {
        let mut lines = self.rows.iter().filter_map(|row| match *row {
            ViewRow::Line { line, .. } => Some(line),
            ViewRow::Virtual { .. } => None,
        });
        if let Some(first) = lines.next() {
            first..lines.next_back().unwrap_or(first) + 1
        } else {
            let at = if self.top.line < self.lines {
                self.top.line
            } else {
                self.lines
            };
            at..at
        }
    }

    /// The `n`th drawn row's virtual row, when it shows one.
    pub(crate) fn virtual_row(&self, n: usize) -> Option<&'a VirtualRow> {
        match *self.rows.get(n)? {
            ViewRow::Virtual { line, index } => self.map.virtual_row(line, index, self.lines),
            ViewRow::Line { .. } => None,
        }
    }
}

/// One text line: char offsets of its start, content end and break end,
/// byte offsets of its start and content end, and its text without the
/// break when it lies in one chunk.
#[derive(Debug, Clone, Copy)]
struct LineSpan<'a> {
    start: usize,
    content_end: usize,
    end: usize,
    byte: usize,
    content_byte_end: usize,
    chunk: Option<&'a str>,
}

/// The spans of a run of lines, walked with one rope iterator.
struct LineTable<'a> {
    text: RopeSlice<'a>,
    first: usize,
    /// The char `first` starts at; the text's end past its last line.
    at: usize,
    spans: Vec<LineSpan<'a>>,
}

impl<'a> LineTable<'a> {
    fn new(text: RopeSlice<'a>, lines: ops::Range<usize>) -> Self {
        let lines = lines.start..lines.end.min(text.len_lines());
        let first = lines.start;
        let at = if first < text.len_lines() {
            text.line_to_char(first)
        } else {
            text.len_chars()
        };
        let mut walk = Walk {
            text,
            spans: Vec::with_capacity(lines.len()),
            char: at,
            byte: 0,
            head: None,
            split: false,
            chars: 0,
            bytes: 0,
        };
        if !lines.is_empty() {
            walk.byte = text.line_to_byte(first);
            walk.run(lines.len());
        }
        Self {
            text,
            first,
            at,
            spans: walk.spans,
        }
    }

    fn get(&self, line: usize) -> Option<&LineSpan<'a>> {
        self.spans.get(line.checked_sub(self.first)?)
    }

    /// The span's text without its break.
    fn content(&self, span: &LineSpan<'a>) -> RopeSlice<'a> {
        span.chunk.map_or_else(
            || self.text.byte_slice(span.byte..span.content_byte_end),
            RopeSlice::from,
        )
    }

    /// The chars of the lines, from the first one's start to the last
    /// one's break end.
    fn chars(&self) -> (usize, usize) {
        (self.at, self.spans.last().map_or(self.at, |span| span.end))
    }

    /// The line holding `char`, from the table when it is in it.
    fn line_of(&self, char: usize) -> usize {
        let (from, to) = self.chars();
        if (from..to).contains(&char) {
            self.first + self.spans.partition_point(|span| span.start <= char) - 1
        } else {
            self.text.char_to_line(char)
        }
    }
}

/// Lines read from the rope's chunks in one pass; a line inside one
/// chunk borrows its text from it, one across chunks slices the rope.
struct Walk<'a> {
    text: RopeSlice<'a>,
    spans: Vec<LineSpan<'a>>,
    /// Where the current line starts.
    char: usize,
    byte: usize,
    /// The current line's content so far, while it lies in one chunk.
    head: Option<&'a str>,
    split: bool,
    chars: usize,
    bytes: usize,
}

impl<'a> Walk<'a> {
    fn run(&mut self, want: usize) {
        let (chunks, chunk_byte, _, _) = self.text.chunks_at_byte(self.byte);
        let mut skip = self.byte - chunk_byte;
        let mut after_cr = false;
        for chunk in chunks {
            let mut rest = chunk.get(skip..).unwrap_or_default();
            skip = 0;
            if after_cr {
                after_cr = false;
                if let Some(tail) = rest.strip_prefix('\n') {
                    self.push(2);
                    rest = tail;
                } else {
                    self.push(1);
                }
                if self.spans.len() == want {
                    return;
                }
            }
            while let Some(at) = rest.bytes().position(|b| b == b'\n' || b == b'\r') {
                self.extend(&rest[..at]);
                let tail = &rest[at + 1..];
                if rest.as_bytes()[at] == b'\n' {
                    self.push(1);
                    rest = tail;
                } else if tail.is_empty() {
                    after_cr = true;
                    rest = tail;
                    break;
                } else if let Some(tail) = tail.strip_prefix('\n') {
                    self.push(2);
                    rest = tail;
                } else {
                    self.push(1);
                    rest = tail;
                }
                if self.spans.len() == want {
                    return;
                }
            }
            self.extend(rest);
        }
        if after_cr {
            self.push(1);
        }
        if self.spans.len() < want {
            self.push(0);
        }
    }

    fn extend(&mut self, piece: &'a str) {
        if piece.is_empty() {
            return;
        }
        if self.head.is_none() && !self.split {
            self.head = Some(piece);
        } else {
            self.head = None;
            self.split = true;
        }
        self.chars += piece.chars().count();
        self.bytes += piece.len();
    }

    /// Ends the current line with a break of `break_len` ASCII chars.
    fn push(&mut self, break_len: usize) {
        let chunk = if self.split {
            None
        } else {
            Some(self.head.unwrap_or_default())
        };
        let content_end = self.char + self.chars;
        self.spans.push(LineSpan {
            start: self.char,
            content_end,
            end: content_end + break_len,
            byte: self.byte,
            content_byte_end: self.byte + self.bytes,
            chunk,
        });
        self.char = content_end + break_len;
        self.byte += self.bytes + break_len;
        self.head = None;
        self.split = false;
        self.chars = 0;
        self.bytes = 0;
    }
}

/// A virtual row's colors, by its spans' roles.
fn row_colors(row: &VirtualRow, frame: &Frame<'_>) -> Vec<ColorSpan> {
    row.spans
        .iter()
        .filter_map(|span| {
            let bytes = span.bytes.start.min(row.text.len())..span.bytes.end.min(row.text.len());
            if bytes.is_empty() {
                return None;
            }
            crate::popup::role_span(frame.theme, span.role, bytes, frame.theme.foreground)
        })
        .collect()
}

/// The background of a virtual row: its role's color, at a quarter of
/// its alpha but for the inline changes' colors, which are backgrounds
/// already.
pub(crate) fn row_background(role: Role, frame: &Frame<'_>) -> Option<Rgba> {
    let color = crate::popup::role_color(frame.theme, role)?;
    if matches!(role, Role::Diff { .. }) {
        return Some(color);
    }
    let Rgba([r, g, b, a]) = color;
    Some(Rgba([r, g, b, a / 4]))
}

/// The y of the `n`th line drawn in `area`.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn line_y(area: Rect, line_height: f32, n: usize) -> f32 {
    area.y + TOP_PADDING + n as f32 * line_height
}

impl Component for EditorPane {
    fn size(&self, _editor: &Editor, _frame: &Frame<'_>) -> Size {
        Size::Fill
    }

    fn viewports(&self, _editor: &Editor, area: Rect, frame: &Frame<'_>, out: &mut Vec<Viewport>) {
        out.push(self.viewport(area, frame));
    }

    fn follows(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        out: &mut Vec<(ViewId, FollowX)>,
    ) {
        if let Some(measured) = self.follow(editor, area, frame, shaped) {
            out.push((self.view, measured));
        }
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let Some(text) = text_of(editor, self.view) else {
            return;
        };
        let Ok(view) = editor.view(self.view) else {
            return;
        };
        let Some(screen) = Screen::new(editor, self.view, area, frame.line_height) else {
            return;
        };
        let table = LineTable::new(text, screen.lines());
        if let Some(log) = crate::gutter::log_of(editor, self.view) {
            for line in screen.lines() {
                let Some(span) = table.get(line) else {
                    continue;
                };
                let content = table.content(span);
                let colors = log_colors(content, log.info(line), frame);
                lines.push_colored(line, content, colors);
            }
            return;
        }
        let spans = editor.highlights(self.view, screen.lines());
        let markers = markers(editor, view.document(), screen.lines());
        let labels = shown_labels(&editor.jump_marks(self.view), table.chars());
        let mut next = 0;
        for (n, &row) in screen.rows.iter().enumerate() {
            let line = match row {
                ViewRow::Line { line, .. } => line,
                ViewRow::Virtual { line, .. } => {
                    let shown = screen.virtual_row(n);
                    let text = shown.map_or("", |row| row.text.as_str());
                    let colors = shown.map_or_default(|row| row_colors(row, frame));
                    lines.push_str_colored(line, text, colors);
                    continue;
                }
            };
            let Some(span) = table.get(line) else {
                continue;
            };
            let (start, end, last) = screen.spans[n];
            let content = table.content(span);
            let whole = start == 0 && last;
            let (b0, b1) = if whole {
                (0, content.len_bytes())
            } else {
                (content.char_to_byte(start), content.char_to_byte(end))
            };
            if let Some(&(_, marker)) = markers.iter().find(|(at, _)| *at == line) {
                let marker = last.then_some(marker);
                push_marker(lines, line, content.byte_slice(b0..b1), marker, frame);
                continue;
            }
            let (from, to) = (span.byte + b0, span.byte + b1);
            while spans.get(next).is_some_and(|span| span.bytes.end <= from) {
                next += 1;
            }
            let colors = spans[next..]
                .iter()
                .take_while(|span| span.bytes.start < to)
                .filter_map(|span| {
                    let bytes = span.bytes.start.max(from) - from..span.bytes.end.min(to) - from;
                    if bytes.is_empty() {
                        return None;
                    }
                    frame
                        .theme
                        .syntax_span(span.highlight.name(), bytes, frame.theme.foreground)
                });
            let row_end = if last {
                span.content_end
            } else {
                span.start + end
            };
            let hidden = covered(&labels, text, span, (span.start + start, row_end), |at| {
                content.char_to_byte(at - span.start) - b0
            });
            if hidden.is_empty() {
                push_row(lines, line, span, content, b0..b1, colors);
            } else {
                push_row(lines, line, span, content, b0..b1, hide(colors, &hidden));
            }
        }
        for &(_, label, _) in &labels {
            lines.push(0, label.encode_utf8(&mut [0; 4]));
        }
    }

    fn render(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        let (Some(document), Ok(view)) = (document_of(editor, self.view), editor.view(self.view))
        else {
            return;
        };
        let text = document.text().slice(..);
        if is_empty(area) {
            return;
        }
        let Some(screen) = Screen::new(editor, self.view, area, frame.line_height) else {
            return;
        };
        let rows = Rows::new(
            text,
            shaped,
            &screen,
            LineTable::new(text, screen.lines()),
            area,
            frame,
        );
        rows.backgrounds(frame, &mut layer.under);
        let selection = view.selection();
        let primary_line = rows
            .table
            .line_of(cursor_position(text, selection.primary()));
        if self.focused {
            for row in rows.rows_of(primary_line) {
                let rect = Rect::new(area.x, row.y, area.width, frame.line_height);
                push_clipped(&mut layer.under, rect, frame.theme.current_line, area);
            }
        }
        rows.code_blocks(editor, self.view, self.focused, frame, &mut layer.under);
        rows.changes(view, document, frame, &mut layer.under);
        rows.conflicts(editor, view.document(), frame, layer);
        if let Some(hits) = editor
            .search_hits()
            .filter(|hits| hits.document() == view.document())
        {
            let (from, to) = rows.visible();
            for &hit in &*hits.overlapping(from, to) {
                rows.spans(hit, frame.theme.search_hit, frame, &mut layer.under);
            }
        }
        let (from, to) = rows.visible();
        let (skipped, shown) = reaching(selection.ranges(), from, to);
        for &range in shown {
            rows.selection(range, frame, &mut layer.under);
        }
        if let Some(log) = crate::gutter::log_of(editor, self.view) {
            let whole = EditorPane::rows(area, frame.line_height).min(rows.count);
            rows.log_badges(log, whole, frame, layer);
        }
        for item in document.diagnostics() {
            if item.start <= to && item.end >= from {
                rows.underline(item, frame, &mut layer.under);
            }
        }
        let marks = editor.jump_marks(self.view);
        rows.text(&marks, screen.rows.len(), frame, layer);
        if self.focused && !frame.cursor_visible {
            return;
        }
        let insert = editor.mode() == Mode::Insert && self.focused;
        let log = crate::gutter::log_of(editor, self.view).is_some();
        for (n, &range) in shown.iter().enumerate() {
            let color = if self.focused && skipped + n == selection.primary_index() {
                frame.theme.cursor
            } else {
                frame.theme.secondary_cursor
            };
            let pos = cursor_position(text, range);
            let (rect, quads) = if insert {
                (rows.bar(pos), &mut layer.over)
            } else {
                (rows.block(pos, frame.cell_width), &mut layer.under)
            };
            if let Some(rect) = rect {
                push_clipped(quads, rect, color, area);
                if log
                    && !insert
                    && let Some(rect) = clipped(rect, area)
                {
                    layer.shapes.push(glyph_render::Shape::RoundBox {
                        rect,
                        radius: 0.0,
                        color,
                    });
                }
            }
        }
    }

    /// The primary cursor's block or bar, cut to the pane; `None` when the
    /// view is not focused, a prompt or a picker has the input or the
    /// cursor is outside the pane.
    fn caret(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        if !self.focused
            || editor.focused_on() != Focus::View(self.view)
            || editor.prompt().is_some()
            || editor.picker().is_some()
            || editor.explorer().is_some()
            || is_empty(area)
        {
            return None;
        }
        let document = document_of(editor, self.view)?;
        let text = document.text().slice(..);
        let view = editor.view(self.view).ok()?;
        let screen = Screen::new(editor, self.view, area, frame.line_height)?;
        let pos = cursor_position(text, view.selection().primary());
        let line = text.char_to_line(pos);
        let table = LineTable::new(text, line..line + 1);
        let rows = Rows::new(text, shaped, &screen, table, area, frame);
        let rect = if editor.mode() == Mode::Insert {
            rows.bar(pos)
        } else {
            rows.block(pos, frame.cell_width)
        }?;
        clipped(rect, area)
    }
}

/// The labels of `marks` at the chars `from..=to`, each with the char
/// after its pair it is drawn over and whether it is a preview.
fn shown_labels(marks: &[JumpMark], (from, to): (usize, usize)) -> Vec<(usize, char, bool)> {
    marks
        .iter()
        .filter_map(|mark| Some((mark.range.to(), mark.label?, mark.preview)))
        .filter(|&(at, _, _)| from <= at && at <= to)
        .collect()
}

/// The bytes, by `byte_of` a char, of the graphemes labels cover on the
/// row holding the chars `from..to` of the line `span`, sorted.
fn covered(
    labels: &[(usize, char, bool)],
    text: RopeSlice<'_>,
    span: &LineSpan<'_>,
    (from, to): (usize, usize),
    byte_of: impl Fn(usize) -> usize,
) -> Vec<ops::Range<usize>> {
    let mut out: Vec<ops::Range<usize>> = labels
        .iter()
        .filter(|&&(at, _, _)| from <= at && at < to)
        .map(|&(at, _, _)| {
            let end = next_grapheme_boundary(text, at).min(span.content_end);
            byte_of(at)..byte_of(end)
        })
        .collect();
    out.sort_by_key(|bytes| bytes.start);
    out.dedup();
    out
}

/// `colors` with the bytes `hidden` cut out of them and drawn clear, so
/// a label drawn there is the only text.
fn hide(colors: impl Iterator<Item = ColorSpan>, hidden: &[ops::Range<usize>]) -> Vec<ColorSpan> {
    let mut out = Vec::new();
    for span in colors {
        let mut at = span.bytes.start;
        for cut in hidden
            .iter()
            .filter(|cut| cut.start < span.bytes.end && cut.end > span.bytes.start)
        {
            if cut.start > at {
                out.push(ColorSpan {
                    bytes: at..cut.start,
                    color: span.color,
                    face: span.face,
                });
            }
            at = at.max(cut.end);
        }
        if at < span.bytes.end {
            out.push(ColorSpan {
                bytes: at..span.bytes.end,
                color: span.color,
                face: span.face,
            });
        }
    }
    out.extend(hidden.iter().map(|cut| ColorSpan {
        bytes: cut.clone(),
        color: Rgba::new(0, 0, 0, 0),
        face: Face::Regular,
    }));
    out.sort_by_key(|span| span.bytes.start);
    out
}

fn push_row(
    lines: &mut Lines,
    line: usize,
    span: &LineSpan<'_>,
    content: RopeSlice<'_>,
    bytes: ops::Range<usize>,
    colors: impl IntoIterator<Item = ColorSpan>,
) {
    if let Some(chunk) = span.chunk {
        lines.push_str_colored(line, &chunk[bytes], colors);
    } else {
        lines.push_colored(line, content.byte_slice(bytes), colors);
    }
}

/// The ranges, sorted and apart as a selection keeps them, that reach
/// the chars `from..=to`, and how many come before them.
fn reaching(ranges: &[Range], from: usize, to: usize) -> (usize, &[Range]) {
    let skipped = ranges.partition_point(|range| range.to() < from);
    let rest = &ranges[skipped..];
    (
        skipped,
        &rest[..rest.partition_point(|range| range.from() <= to)],
    )
}

/// Between a marker line's text and its badge.
const BADGE_GAP: &str = "  ";

/// The badge after a marker line: the side the marker opens.
const fn badge_text(marker: Marker) -> Option<&'static str> {
    match marker {
        Marker::Ours => Some("ours"),
        Marker::Base => Some("base"),
        Marker::Theirs => Some("theirs"),
        Marker::Separator => None,
    }
}

/// The marker lines among `lines` of the document's conflicts.
fn markers(
    editor: &Editor,
    document: DocumentId,
    lines: ops::Range<usize>,
) -> Vec<(usize, Marker)> {
    conflicts_in(editor.git_conflicts(document), lines.clone())
        .iter()
        .flat_map(Conflict::markers)
        .filter(|(line, _)| lines.contains(line))
        .collect()
}

/// A marker line dimmed, its badge's text after it dark on the badge;
/// a row of it before its last has no badge.
fn push_marker(
    lines: &mut Lines,
    line: usize,
    text: RopeSlice<'_>,
    marker: Option<Marker>,
    frame: &Frame<'_>,
) {
    let dim = frame
        .theme
        .syntax_style("comment")
        .and_then(|style| style.color)
        .unwrap_or(frame.theme.status_inactive_foreground);
    let mut shown = String::from(text);
    let mut colors = vec![ColorSpan {
        bytes: 0..shown.len(),
        color: dim,
        face: Face::Regular,
    }];
    if let Some(badge) = marker.and_then(badge_text) {
        shown.push_str(BADGE_GAP);
        let start = shown.len();
        shown.push_str(badge);
        colors.push(ColorSpan {
            bytes: start..shown.len(),
            color: frame.theme.background,
            face: Face::Regular,
        });
    }
    lines.push_colored(line, RopeSlice::from(shown.as_str()), colors);
}

/// A log line's colors: refs dark on their badges, the author, date and
/// hash columns dim.
fn log_colors(line: RopeSlice<'_>, info: Option<&LineInfo>, frame: &Frame<'_>) -> Vec<ColorSpan> {
    let Some(info) = info else {
        return Vec::new();
    };
    let chars = line.len_chars();
    let byte = |char: usize| line.char_to_byte(char.min(chars));
    let mut colors: Vec<ColorSpan> = info
        .refs
        .iter()
        .filter(|(range, _)| range.end <= chars)
        .map(|(range, _)| ColorSpan {
            bytes: byte(range.start)..byte(range.end),
            color: frame.theme.background,
            face: Face::Regular,
        })
        .collect();
    if let Some(right) = info.right.filter(|&right| right < chars) {
        colors.push(ColorSpan {
            bytes: byte(right)..line.len_bytes(),
            color: frame.theme.status_inactive_foreground,
            face: Face::Regular,
        });
    }
    colors
}

fn text_of(editor: &Editor, view: ViewId) -> Option<RopeSlice<'_>> {
    document_of(editor, view).map(|document| document.text().slice(..))
}

pub(crate) fn document_of(editor: &Editor, view: ViewId) -> Option<&Document> {
    let view = editor.view(view).ok()?;
    editor.document(view.document()).ok()
}

/// The pane's drawn rows with their screen places.
struct Rows<'a> {
    text: RopeSlice<'a>,
    shaped: &'a Shaped<'a>,
    screen: &'a Screen<'a>,
    table: LineTable<'a>,
    /// The drawn lines.
    lines: ops::Range<usize>,
    count: usize,
    origin: (f32, f32),
    line_height: f32,
    clip: Rect,
}

/// One drawn row of a line: char offsets of its start, its end (the
/// line's content end on its last row) and the line's break end on its
/// last row, and its carets.
struct Row<'a> {
    y: f32,
    start: usize,
    content_end: usize,
    end: usize,
    last: bool,
    carets: &'a Carets,
}

impl Row<'_> {
    fn x(&self, pos: usize) -> f32 {
        self.carets.x(pos - self.start)
    }
}

impl<'a> Rows<'a> {
    fn new(
        text: RopeSlice<'a>,
        shaped: &'a Shaped<'a>,
        screen: &'a Screen<'a>,
        table: LineTable<'a>,
        area: Rect,
        frame: &Frame<'_>,
    ) -> Self {
        Self {
            text,
            shaped,
            screen,
            table,
            lines: screen.lines(),
            count: screen.rows.len().min(shaped.len()),
            origin: (area.x - screen.left, line_y(area, frame.line_height, 0)),
            line_height: frame.line_height,
            clip: area,
        }
    }

    fn y_of(&self, n: usize) -> f32 {
        self.screen.y(n.cast_signed())
    }

    /// Each drawn virtual row's background across the pane and its marks
    /// under their text.
    fn backgrounds(&self, frame: &Frame<'_>, quads: &mut Vec<Quad>) {
        for n in 0..self.count {
            let Some(row) = self.screen.virtual_row(n) else {
                continue;
            };
            let y = self.y_of(n);
            if let Some(color) = row.background.and_then(|role| row_background(role, frame)) {
                let rect = Rect::new(self.clip.x, y, self.clip.width, self.line_height);
                push_clipped(quads, rect, color, self.clip);
            }
            let Some(shaped) = self.shaped.get(n).filter(|_| !row.marks.is_empty()) else {
                continue;
            };
            let carets = shaped.carets();
            let char_at = |byte: usize| row.text.get(..byte).map_or(0, |text| text.chars().count());
            for mark in &row.marks {
                let Some(color) = crate::popup::role_color(frame.theme, mark.role) else {
                    continue;
                };
                let (x1, x2) = (
                    carets.x(char_at(mark.bytes.start)),
                    carets.x(char_at(mark.bytes.end)),
                );
                let rect = Rect::new(
                    self.origin.0 + x1.min(x2),
                    y,
                    (x2 - x1).abs(),
                    self.line_height,
                );
                push_clipped(quads, rect, color, self.clip);
            }
        }
    }

    /// The view's code blocks tinted by depth under the drawn rows, and
    /// in the focused view a rule beside the cursor's block.
    fn code_blocks(
        &self,
        editor: &Editor,
        view: ViewId,
        focused: bool,
        frame: &Frame<'_>,
        quads: &mut Vec<Quad>,
    ) {
        let above = match self.screen.above {
            Some(ViewRow::Line { line, .. }) => line,
            Some(ViewRow::Virtual { line, .. }) => line.saturating_sub(1),
            None => self.lines.start,
        };
        let found = editor.code_blocks(view, above.min(self.lines.start)..self.lines.end);
        let place = crate::code_block::Place {
            rows: &self.screen.rows[..self.count],
            ys: &self.screen.ys[..self.count],
            gaps: &self.screen.gaps[..self.count],
            line_height: self.line_height,
            clip: self.clip,
            origin: self.origin.0,
            cell: frame.cell_width,
            end: self.screen.end && self.count == self.screen.rows.len(),
        };
        crate::code_block::tints(&found.blocks, &place, &frame.theme.code_blocks, quads);
        if focused && let Some(cursor) = &found.cursor {
            for rect in crate::code_block::rule(&found.blocks, cursor, &place) {
                push_clipped(quads, rect, frame.theme.code_block_scope, self.clip);
            }
        }
    }

    /// The inline changes on the drawn lines: the lines of added and
    /// changed hunks on the new lines' background across the pane, their
    /// changed words marked.
    fn changes(&self, view: &View, document: &Document, frame: &Frame<'_>, quads: &mut Vec<Quad>) {
        if !view.changes_shown() {
            return;
        }
        let Some(changes) = document.git_changes() else {
            return;
        };
        for hunk in changes.hunks_in(self.lines.clone()) {
            let staged = hunk.stage == Stage::Staged;
            let line_color = frame.theme.diff_mark(DiffMark::New, staged);
            let word_color = frame.theme.diff_mark(DiffMark::NewWord, staged);
            let from = hunk.current.start.max(self.lines.start);
            let to = hunk.current.end.min(self.lines.end);
            for line in from..to {
                let Some(span) = self.table.get(line) else {
                    continue;
                };
                let runs = hunk
                    .words
                    .as_ref()
                    .and_then(|words| words.new.get(line - hunk.current.start));
                for row in self.rows_of(line) {
                    let rect = Rect::new(self.clip.x, row.y, self.clip.width, self.line_height);
                    push_clipped(quads, rect, line_color, self.clip);
                    for run in runs.into_iter().flatten() {
                        let a = (span.start + run.start).clamp(row.start, row.content_end);
                        let b = (span.start + run.end).clamp(row.start, row.content_end);
                        if a < b {
                            self.span(&row, row.x(a), row.x(b), word_color, quads);
                        }
                    }
                }
            }
        }
    }

    /// The merge conflicts on the drawn lines: each side's lines on its
    /// background across the pane, a badge under the side's name after
    /// each marker that opens one.
    fn conflicts(
        &self,
        editor: &Editor,
        document: DocumentId,
        frame: &Frame<'_>,
        layer: &mut Layer,
    ) {
        let theme = frame.theme;
        for conflict in conflicts_in(editor.git_conflicts(document), self.lines.clone()) {
            let sides = [
                (Some(&conflict.ours), theme.conflict_ours_background),
                (conflict.base.as_ref(), theme.conflict_base_background),
                (Some(&conflict.theirs), theme.conflict_theirs_background),
            ];
            for (lines, color) in sides {
                for line in lines.into_iter().flat_map(Clone::clone) {
                    for row in self.rows_of(line) {
                        let rect = Rect::new(self.clip.x, row.y, self.clip.width, self.line_height);
                        push_clipped(&mut layer.under, rect, color, self.clip);
                    }
                }
            }
            for (line, marker) in conflict.markers() {
                let last = self.rows_of(line).into_iter().find(|row| row.last);
                let (Some(badge), Some(row)) = (badge_text(marker), last) else {
                    continue;
                };
                let start = row.content_end + BADGE_GAP.len();
                let end = start + badge.len();
                layer.shapes.push(graph::badge(
                    self.origin.0 + row.x(start),
                    self.origin.0 + row.x(end),
                    row.y,
                    self.line_height,
                    theme.conflict,
                ));
            }
        }
    }

    /// A badge under each ref of the git log's first `whole` drawn
    /// lines.
    fn log_badges(&self, log: LogView<'_>, whole: usize, frame: &Frame<'_>, layer: &mut Layer) {
        let shown = self.lines.clone();
        for line in shown.start..shown.end.min(shown.start + whole) {
            let first = self.rows_of(line).into_iter().next();
            let (Some(row), Some(info)) = (first, log.info(line)) else {
                continue;
            };
            for (range, kind) in &info.refs {
                let (a, b) = (row.start + range.start, row.start + range.end);
                if b > row.content_end {
                    continue;
                }
                layer.shapes.push(graph::badge(
                    self.origin.0 + row.x(a),
                    self.origin.0 + row.x(b),
                    row.y,
                    frame.line_height,
                    graph::badge_color(frame.theme, *kind),
                ));
            }
        }
    }

    /// The `n`th drawn row, when it shows text of `line`.
    fn row_n(&self, n: usize, line: usize) -> Option<Row<'a>> {
        if n >= self.count {
            return None;
        }
        let shaped = self.shaped.get(n)?;
        let span = self.table.get(line)?;
        let (start, end, last) = self.screen.spans[n];
        let content_end = if last {
            span.content_end
        } else {
            span.start + end
        };
        Some(Row {
            y: self.y_of(n),
            start: span.start + start,
            content_end,
            end: if last { span.end } else { content_end },
            last,
            carets: shaped.carets(),
        })
    }

    /// The drawn rows of `line`.
    fn rows_of(&self, line: usize) -> Vec<Row<'a>> {
        self.screen
            .rows_of(line)
            .filter_map(|(n, _)| self.row_n(n, line))
            .collect()
    }

    /// The drawn row holding the char `pos`; a row's end is the next
    /// row's start but on the line's last row.
    fn row_at(&self, pos: usize) -> Option<Row<'a>> {
        self.rows_of(self.table.line_of(pos))
            .into_iter()
            .find(|row| row.start <= pos && (pos < row.content_end || row.last))
    }

    fn rect(&self, row: &Row, x1: f32, x2: f32) -> Rect {
        Rect::new(
            self.origin.0 + x1.min(x2),
            row.y,
            (x2 - x1).abs(),
            self.line_height,
        )
    }

    fn span(&self, row: &Row, x1: f32, x2: f32, color: Rgba, quads: &mut Vec<Quad>) {
        push_clipped(quads, self.rect(row, x1, x2), color, self.clip);
    }

    /// The chars of the drawn lines.
    fn visible(&self) -> (usize, usize) {
        self.table.chars()
    }

    /// Ranges longer than one grapheme, line by line; a selected line
    /// break adds a cell at the line end.
    fn selection(&self, range: Range, frame: &Frame<'_>, quads: &mut Vec<Quad>) {
        let (from, to) = (range.from(), range.to());
        if from == to || next_grapheme_boundary(self.text, from) >= to {
            return;
        }
        self.spans(range, frame.theme.selection, frame, quads);
    }

    /// `range` line by line in `color`; a line break in it adds a cell at
    /// the line end.
    fn spans(&self, range: Range, color: Rgba, frame: &Frame<'_>, quads: &mut Vec<Quad>) {
        let (from, to) = (range.from(), range.to());
        if from == to {
            return;
        }
        let first = self.table.line_of(from).max(self.lines.start);
        let last = self.table.line_of(to - 1).min(self.lines.end);
        for line in first..=last {
            for row in self.rows_of(line) {
                let (a, b) = (from.max(row.start), to.min(row.content_end));
                if a < b {
                    self.span(&row, row.x(a), row.x(b), color, quads);
                }
                if row.last && to > row.content_end && from < row.end && row.end > row.content_end {
                    let x = row.x(row.content_end);
                    self.span(&row, x, x + frame.cell_width, color, quads);
                }
            }
        }
    }

    /// A line under the diagnostic's text, row by row; under one cell
    /// where it is empty or covers only a line break.
    fn underline(&self, item: &Diagnostic, frame: &Frame<'_>, quads: &mut Vec<Quad>) {
        let color = frame.theme.severity(item.severity);
        let start_line = self.table.line_of(item.start);
        let first = start_line.max(self.lines.start);
        let last_char = if item.end > item.start {
            item.end - 1
        } else {
            item.end
        };
        let last = self.table.line_of(last_char).min(self.lines.end);
        for line in first..=last {
            for row in self.rows_of(line) {
                let (a, b) = (item.start.max(row.start), item.end.min(row.content_end));
                let holds_start =
                    row.start <= item.start && (item.start < row.content_end || row.last);
                let (x1, x2) = if a < b {
                    (row.x(a), row.x(b))
                } else if line == start_line && holds_start {
                    let at = item.start.clamp(row.start, row.content_end);
                    (row.x(at), row.x(at) + frame.cell_width)
                } else {
                    continue;
                };
                let y = row.y + self.line_height - UNDERLINE;
                let rect = Rect::new(self.origin.0 + x1.min(x2), y, (x2 - x1).abs(), UNDERLINE);
                push_clipped(quads, rect, color, self.clip);
            }
        }
    }

    /// The block's edges from its line's start, as `block`.
    fn block_x(&self, row: &Row, pos: usize, cell: f32) -> (f32, f32) {
        let x1 = row.x(pos);
        let x2 = if pos < row.content_end {
            row.x(next_grapheme_boundary(self.text, pos).min(row.content_end))
        } else {
            x1 + cell
        };
        let x2 = if (x2 - x1).abs() > 0.0 { x2 } else { x1 + cell };
        (x1, x2)
    }

    /// Over the grapheme at `pos`, or one cell on a line break or the end.
    fn block(&self, pos: usize, cell: f32) -> Option<Rect> {
        let row = self.row_at(pos)?;
        let (x1, x2) = self.block_x(&row, pos, cell);
        Some(self.rect(&row, x1, x2))
    }

    /// The drawn rows' text, the pairs of a label jump, and each label on
    /// the cell after its pair, its text the frame's line `base` and on:
    /// a live one over its own background, a preview one dimmed.
    fn text(&self, marks: &[JumpMark], base: usize, frame: &Frame<'_>, layer: &mut Layer) {
        let first = self.shaped.lines().start;
        let mut from = 0;
        for n in 1..=self.count {
            if n < self.count && !self.screen.gap_above(n) {
                continue;
            }
            layer.text.push(TextRun {
                lines: first + from..first + n,
                origin: (self.origin.0, self.y_of(from)),
                clip: self.clip,
                color: frame.theme.foreground,
            });
            from = n;
        }
        for mark in marks {
            self.spans(mark.range, frame.theme.jump_target, frame, &mut layer.under);
        }
        let labels = shown_labels(marks, self.visible());
        for (k, &(at, _, preview)) in labels.iter().enumerate() {
            let n = base + k;
            if self.shaped.get(n).is_none() {
                continue;
            }
            let Some(row) = self.row_at(at) else {
                continue;
            };
            let (x1, x2) = self.block_x(&row, at, frame.cell_width);
            let color = if preview {
                frame.theme.jump_label_preview
            } else {
                push_clipped(
                    &mut layer.under,
                    self.rect(&row, x1, x2),
                    frame.theme.jump_label_background,
                    self.clip,
                );
                frame.theme.jump_label
            };
            layer.text.push(TextRun {
                lines: first + n..first + n + 1,
                origin: (self.origin.0 + x1, row.y),
                clip: self.clip,
                color,
            });
        }
    }

    /// The widest drawn row.
    fn widest(&self) -> f32 {
        (0..self.count)
            .filter_map(|n| self.shaped.get(n))
            .map(|line| line.width())
            .fold(0.0, f32::max)
    }

    fn bar(&self, pos: usize) -> Option<Rect> {
        let row = self.row_at(pos)?;
        let x = row.x(pos);
        Some(self.rect(&row, x, x + BAR_WIDTH))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_count_whole_lines_below_the_padding() {
        let area = |height| Rect::new(0.0, 0.0, 100.0, height);
        assert_eq!(EditorPane::rows(area(0.0), 20.0), 0);
        assert_eq!(EditorPane::rows(area(3.0), 20.0), 0);
        assert_eq!(EditorPane::rows(area(23.9), 20.0), 0);
        assert_eq!(EditorPane::rows(area(24.0), 20.0), 1);
        assert_eq!(EditorPane::rows(area(484.0), 20.0), 24);
        assert_eq!(EditorPane::rows(area(500.0), 20.0), 24);
        assert_eq!(EditorPane::rows(area(500.0), 0.0), 0);
        assert_eq!(rows_in(area(500.0), 20.0, f32::ceil), 25);
    }

    fn texts(alphabet: &[&str], max: usize) -> Vec<String> {
        let mut all = vec![String::new()];
        let mut last = vec![String::new()];
        for _ in 0..max {
            last = last
                .iter()
                .flat_map(|text| alphabet.iter().map(move |part| format!("{text}{part}")))
                .collect();
            all.extend(last.iter().cloned());
        }
        all
    }

    fn assert_table_matches_rope(text: &str, lines: ops::Range<usize>) {
        let rope = glyph_core::Rope::from_str(text);
        let text = rope.slice(..);
        let table = LineTable::new(text, lines.clone());
        for line in lines.clone() {
            let span = table.get(line).expect("a span per line");
            let start = text.line_to_char(line);
            let len = glyph_core::position::line_content_len(text, line).expect("a line");
            let end = if line + 1 < text.len_lines() {
                text.line_to_char(line + 1)
            } else {
                text.len_chars()
            };
            assert_eq!(
                (span.start, span.content_end, span.end, span.byte),
                (start, start + len, end, text.char_to_byte(start)),
                "{text:?} line {line}"
            );
            assert_eq!(table.content(span), text.slice(start..start + len));
            assert_eq!(span.content_byte_end, text.char_to_byte(start + len));
        }
        assert!(table.get(lines.end).is_none());
        for char in 0..=text.len_chars() {
            assert_eq!(
                table.line_of(char),
                text.char_to_line(char),
                "{text:?} {lines:?} char {char}"
            );
        }
    }

    #[test]
    fn line_table_equals_the_ropes_own_lookups() {
        for text in texts(&["a", "日", "👍", "\u{85}", "\r", "\n", "\r\n"], 4) {
            let count = glyph_core::Rope::from_str(&text).len_lines();
            for first in 0..=count {
                for last in first..=count {
                    assert_table_matches_rope(&text, first..last);
                }
            }
        }
    }

    #[test]
    fn line_table_equals_the_ropes_own_lookups_across_chunks() {
        let parts = ["a", "日", "👍", "\r", "\n", "\r\n"];
        let mut seed = 7_u64;
        let mut text = String::new();
        for _ in 0..30 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let len = usize::try_from(seed >> 54).expect("a short line");
            for i in 0..len {
                text.push_str(parts[(i + len) % 3]);
            }
            text.push_str(parts[3 + usize::try_from(seed >> 62).expect("a part") % 3]);
        }
        let rope = glyph_core::Rope::from_str(&text);
        assert!(rope.chunks().count() > 10);
        let count = rope.len_lines();
        for (first, last) in [(0, count), (3, 17), (count - 1, count), (count, count)] {
            assert_table_matches_rope(&text, first..last);
        }
    }

    #[test]
    fn line_table_of_an_empty_run_spans_no_chars() {
        let rope = glyph_core::Rope::from_str("ab\ncd");
        let table = LineTable::new(rope.slice(..), 1..1);
        assert_eq!(table.chars(), (3, 3));
        let table = LineTable::new(rope.slice(..), 2..2);
        assert_eq!(table.chars(), (5, 5));
        let empty = glyph_core::Rope::from_str("");
        let table = LineTable::new(empty.slice(..), 0..1);
        assert_eq!(table.chars(), (0, 0));
        assert_eq!(table.line_of(0), 0);
    }

    #[test]
    fn ranges_reaching_the_screen_include_its_edges_and_spans_across_it() {
        let ranges = [
            Range::new(0, 2),
            Range::new(3, 5),
            Range::new(5, 30),
            Range::new(40, 41),
            Range::new(50, 50),
            Range::new(51, 52),
        ];
        let (skipped, shown) = reaching(&ranges, 5, 50);
        assert_eq!((skipped, shown), (1, &ranges[1..5]));
        let (skipped, shown) = reaching(&ranges, 10, 20);
        assert_eq!((skipped, shown), (2, &ranges[2..3]));
        assert_eq!(reaching(&ranges, 60, 70), (6, &[][..]));
        assert_eq!(reaching(&ranges, 0, 0), (0, &ranges[..1]));
    }
}
