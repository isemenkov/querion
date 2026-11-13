use std::ops;

use glyph_core::grapheme::next_grapheme_boundary;
use glyph_core::position::line_content_len;
use glyph_core::{Range, RopeSlice};
use glyph_editor::{Diagnostic, Document, Editor, Focus, LineInfo, Mode, ViewId, cursor_position};
use glyph_render::{Carets, ColorSpan, Layer, Quad, Rect, Rgba, TextRun};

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
        }
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn rows_in(area: Rect, line_height: f32, round: fn(f32) -> f32) -> usize {
    if line_height <= 0.0 {
        return 0;
    }
    round(((area.height - TOP_PADDING) / line_height).max(0.0)) as usize
}

/// The lines from `top` drawn in `area`, the last one maybe cut, within
/// the `len` lines of the text.
pub(crate) fn shown_lines(
    area: Rect,
    line_height: f32,
    top: usize,
    len: usize,
) -> ops::Range<usize> {
    let end = top
        .saturating_add(rows_in(area, line_height, f32::ceil))
        .min(len);
    top.min(end)..end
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

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let Some(text) = text_of(editor, self.view) else {
            return;
        };
        let Ok(view) = editor.view(self.view) else {
            return;
        };
        let end = shown_lines(area, frame.line_height, view.top(), text.len_lines()).end;
        if let Some(log) = crate::gutter::log_of(editor, self.view) {
            for line in view.top()..end {
                let start = text.line_to_char(line);
                let len = line_content_len(text, line).unwrap_or_default();
                let slice = text.slice(start..start + len);
                let colors = log_colors(slice, log.info(line), frame);
                lines.push_colored(line, slice, colors);
            }
            return;
        }
        let spans = editor.highlights(self.view, view.top()..end);
        let mut next = 0;
        for line in view.top()..end {
            let start = text.line_to_char(line);
            let len = line_content_len(text, line).unwrap_or_default();
            let slice = text.slice(start..start + len);
            let from = text.char_to_byte(start);
            let to = from + slice.len_bytes();
            while spans.get(next).is_some_and(|span| span.bytes.end <= from) {
                next += 1;
            }
            let colors = spans[next..]
                .iter()
                .take_while(|span| span.bytes.start < to)
                .filter_map(|span| {
                    let color = frame.theme.syntax_color(span.highlight.name())?;
                    let bytes = span.bytes.start.max(from) - from..span.bytes.end.min(to) - from;
                    (!bytes.is_empty()).then_some(ColorSpan { bytes, color })
                });
            lines.push_colored(line, slice, colors);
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
        let rows = Rows::new(text, shaped, view.top(), area, frame);
        let selection = view.selection();
        let primary_line = text.char_to_line(cursor_position(text, selection.primary()));
        if self.focused
            && let Some(y) = rows.y(primary_line)
        {
            let rect = Rect::new(area.x, y, area.width, frame.line_height);
            push_clipped(&mut layer.under, rect, frame.theme.current_line, area);
        }
        if let Some(hits) = editor
            .search_hits()
            .filter(|hits| hits.document() == view.document())
        {
            let (from, to) = rows.visible();
            for &hit in hits.overlapping(from, to) {
                rows.spans(hit, frame.theme.search_hit, frame, &mut layer.under);
            }
        }
        for &range in selection.ranges() {
            rows.selection(range, frame, &mut layer.under);
        }
        if let Some(log) = crate::gutter::log_of(editor, self.view) {
            let whole = EditorPane::rows(area, frame.line_height).min(rows.count);
            for line in view.top()..view.top() + whole {
                let (Some(row), Some(info)) = (rows.row(line), log.info(line)) else {
                    continue;
                };
                for (range, kind) in &info.refs {
                    let (a, b) = (row.start + range.start, row.start + range.end);
                    if b > row.content_end {
                        continue;
                    }
                    layer.shapes.push(graph::badge(
                        rows.origin.0 + row.x(a),
                        rows.origin.0 + row.x(b),
                        row.y,
                        frame.line_height,
                        graph::badge_color(frame.theme, *kind),
                    ));
                }
            }
        }
        let (from, to) = rows.visible();
        for item in document.diagnostics() {
            if item.start <= to && item.end >= from {
                rows.underline(item, frame, &mut layer.under);
            }
        }
        let first = shaped.lines().start;
        if rows.count > 0 {
            layer.text.push(TextRun {
                lines: first..first + rows.count,
                origin: rows.origin,
                clip: area,
                color: frame.theme.foreground,
            });
        }
        if self.focused && !frame.cursor_visible {
            return;
        }
        let insert = editor.mode() == Mode::Insert && self.focused;
        let log = crate::gutter::log_of(editor, self.view).is_some();
        for (n, &range) in selection.ranges().iter().enumerate() {
            let color = if self.focused && n == selection.primary_index() {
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
        let rows = Rows::new(text, shaped, view.top(), area, frame);
        let pos = cursor_position(text, view.selection().primary());
        let rect = if editor.mode() == Mode::Insert {
            rows.bar(pos)
        } else {
            rows.block(pos, frame.cell_width)
        }?;
        clipped(rect, area)
    }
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
        })
        .collect();
    if let Some(right) = info.right.filter(|&right| right < chars) {
        colors.push(ColorSpan {
            bytes: byte(right)..line.len_bytes(),
            color: frame.theme.status_inactive_foreground,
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

/// The pane's visible lines with their screen places.
struct Rows<'a> {
    text: RopeSlice<'a>,
    shaped: &'a Shaped<'a>,
    top: usize,
    count: usize,
    origin: (f32, f32),
    line_height: f32,
    clip: Rect,
}

/// One visible line: char offsets of its start, content end and break
/// end, and its carets.
struct Row {
    y: f32,
    start: usize,
    content_end: usize,
    end: usize,
    carets: Carets,
}

impl Row {
    fn x(&self, pos: usize) -> f32 {
        self.carets.x(pos - self.start)
    }
}

impl<'a> Rows<'a> {
    fn new(
        text: RopeSlice<'a>,
        shaped: &'a Shaped<'a>,
        top: usize,
        area: Rect,
        frame: &Frame<'_>,
    ) -> Self {
        let shown = shown_lines(area, frame.line_height, top, text.len_lines());
        Self {
            text,
            shaped,
            top,
            count: shown.len().min(shaped.len()),
            origin: (area.x, line_y(area, frame.line_height, 0)),
            line_height: frame.line_height,
            clip: area,
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn y(&self, line: usize) -> Option<f32> {
        let n = line.checked_sub(self.top)?;
        (n < self.count).then_some(self.origin.1 + n as f32 * self.line_height)
    }

    fn row(&self, line: usize) -> Option<Row> {
        let y = self.y(line)?;
        let shaped = self.shaped.get(line - self.top)?;
        let start = self.text.line_to_char(line);
        let content_end = start + line_content_len(self.text, line).unwrap_or_default();
        let end = if line + 1 < self.text.len_lines() {
            self.text.line_to_char(line + 1)
        } else {
            self.text.len_chars()
        };
        Some(Row {
            y,
            start,
            content_end,
            end,
            carets: shaped.carets(),
        })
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

    /// The chars of the visible lines.
    fn visible(&self) -> (usize, usize) {
        let lines = self.text.len_lines();
        let start = self.text.line_to_char(self.top.min(lines));
        let end = self.text.line_to_char((self.top + self.count).min(lines));
        (start, end.max(start))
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
        let first = self.text.char_to_line(from).max(self.top);
        let last = self.text.char_to_line(to - 1).min(self.top + self.count);
        for line in first..=last {
            let Some(row) = self.row(line) else {
                continue;
            };
            let (a, b) = (from.max(row.start), to.min(row.content_end));
            if a < b {
                self.span(&row, row.x(a), row.x(b), color, quads);
            }
            if to > row.content_end && from < row.end && row.end > row.content_end {
                let x = row.x(row.content_end);
                self.span(&row, x, x + frame.cell_width, color, quads);
            }
        }
    }

    /// A line under the diagnostic's text, row by row; under one cell
    /// where it is empty or covers only a line break.
    fn underline(&self, item: &Diagnostic, frame: &Frame<'_>, quads: &mut Vec<Quad>) {
        let color = frame.theme.severity(item.severity);
        let first = self.text.char_to_line(item.start).max(self.top);
        let last_char = if item.end > item.start {
            item.end - 1
        } else {
            item.end
        };
        let last = self.text.char_to_line(last_char).min(self.top + self.count);
        for line in first..=last {
            let Some(row) = self.row(line) else {
                continue;
            };
            let (a, b) = (item.start.max(row.start), item.end.min(row.content_end));
            let (x1, x2) = if a < b {
                (row.x(a), row.x(b))
            } else if line == self.text.char_to_line(item.start) {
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

    /// Over the grapheme at `pos`, or one cell on a line break or the end.
    fn block(&self, pos: usize, cell: f32) -> Option<Rect> {
        let row = self.row(self.text.char_to_line(pos))?;
        let x1 = row.x(pos);
        let x2 = if pos < row.content_end {
            row.x(next_grapheme_boundary(self.text, pos).min(row.content_end))
        } else {
            x1 + cell
        };
        let x2 = if (x2 - x1).abs() > 0.0 { x2 } else { x1 + cell };
        Some(self.rect(&row, x1, x2))
    }

    fn bar(&self, pos: usize) -> Option<Rect> {
        let row = self.row(self.text.char_to_line(pos))?;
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
}
