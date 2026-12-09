use std::ops;

use querion_core::grapheme::next_grapheme_boundary;
use querion_core::line_table::{LineSpan, LineTable};
use querion_core::{Range, RopeSlice};
use querion_editor::database_grid::{Grid, RowState};
use querion_editor::{
    Document, Editor, EndOfLine, Focus, FollowX, Mode, Role, RowMap, Span, Top, View, ViewId,
    ViewRow, ViewRows, VirtualRow, cursor_position,
};
use querion_render::{Carets, ColorSpan, Face, Layer, Quad, Rect, Rgba, Shape, TextRun};

use crate::component::{Component, Frame, Size, Viewport, clipped, is_empty, push_clipped};
use crate::guides::{Cells, Pen};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};
use querion_render::convert;

/// Above the first line; the gutter left of the text keeps it off the
/// pane's edge.
pub(crate) const TOP_PADDING: f32 = 4.0;
const BAR_WIDTH: f32 = 2.0;
const UNDERLINE: f32 = 2.0;
/// The line through a deleted row of a grid.
const STRIKE: f32 = 1.0;

/// How an underline is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stroke {
    Solid,
    /// One dash per cell of the text grid, three quarters of the cell
    /// wide and centred in it, cut to the range.
    Dashed,
}
/// Cells between a line's text and the diagnostic after it.
const END_OF_LINE_GAP: f32 = 2.0;
/// The fewest cells the diagnostic after a line is drawn in.
const END_OF_LINE_ROOM: f32 = 8.0;
const ELLIPSIS: &str = "…";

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
    pub fn columns(area: Rect, cell_width: f32) -> usize {
        if cell_width <= 0.0 {
            return 0;
        }
        convert::usize_from_f32((area.width / cell_width).max(0.0).floor())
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
        screen: &Screen,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<FollowX> {
        let document = document_of(editor, self.view)?;
        let text = document.text().slice(..);
        let view = editor.view(self.view).ok()?;
        let pos = cursor_position(text, view.selection().primary());
        let line = text.char_to_line(pos);
        let table = LineTable::new(text, line..line + 1);
        let rows = Rows::new(view, text, shaped, screen, &table, area, frame);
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

fn rows_in(area: Rect, line_height: f32, round: fn(f32) -> f32) -> usize {
    if line_height <= 0.0 {
        return 0;
    }
    convert::usize_from_f32(round(((area.height - TOP_PADDING) / line_height).max(0.0)))
}

#[cfg(test)]
thread_local! {
    /// The screens built on this thread.
    pub(crate) static SCREENS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The rows of a view drawn in an area, the last one maybe cut. It
/// holds no borrow of the editor, so a frame keeps it from `shape` to
/// `render`: it does not depend on how far the view is scrolled
/// sideways, the one thing that changes between them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Screen {
    pub(crate) lines: usize,
    /// The first drawn row.
    pub(crate) top: Top,
    pub(crate) rows: Vec<ViewRow>,
    /// Each drawn text row's char offsets from its line's start, its
    /// line's content end on its last row, and whether it is that row.
    pub(crate) spans: Vec<(usize, usize, bool)>,
    /// Whether the view wraps its lines.
    pub(crate) wraps: bool,
    /// Each drawn row's top.
    pub(crate) ys: Vec<f32>,
    /// The row above the first drawn one, when there is one.
    pub(crate) above: Option<ViewRow>,
    /// The first row's top.
    pub(crate) origin: f32,
    pub(crate) line_height: f32,
    /// Whether the last drawn row is the view's last.
    pub(crate) end: bool,
}

impl Screen {
    /// The view's rows in `area`, the offsets of the lines they may show
    /// read in one pass over the text.
    pub(crate) fn new(editor: &Editor, id: ViewId, area: Rect, line_height: f32) -> Option<Self> {
        #[cfg(test)]
        SCREENS_BUILT.with(|built| built.set(built.get() + 1));
        let view = editor.view(id).ok()?;
        let layout = editor.view_rows(id).ok()?;
        let top = layout.clamp(view.anchor());
        let most = rows_in(area, line_height, f32::ceil) + 1;
        let layout = layout.with_lines(top.line..top.line.saturating_add(most));
        Some(Self::from_layout(&layout, top, area, line_height))
    }

    fn from_layout(layout: &ViewRows<'_>, top: Top, area: Rect, line_height: f32) -> Self {
        let origin = area.y + TOP_PADDING;
        let bottom = area.y + area.height;
        let (mut rows, mut ys) = (Vec::new(), Vec::new());
        let (mut at, mut y, mut end) = (top, origin, false);
        while line_height > 0.0 && y < bottom {
            rows.push(layout.at(at));
            ys.push(y);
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
        Self {
            lines: layout.lines(),
            top,
            rows,
            spans,
            wraps: layout.wraps(),
            ys,
            above,
            origin,
            line_height,
            end,
        }
    }

    /// The top of drawn row `n`, which may lie outside the drawn rows:
    /// rows above them and below them one line height apart.
    pub(crate) fn y(&self, n: isize) -> f32 {
        let len = isize::try_from(self.ys.len()).unwrap_or(isize::MAX);
        match usize::try_from(n) {
            Ok(at) if n < len => self.ys[at],
            _ if n < 0 || len == 0 => {
                self.ys.first().copied().unwrap_or(self.origin)
                    + convert::f32_from_isize(n) * self.line_height
            }
            _ => {
                self.ys[self.ys.len() - 1] + convert::f32_from_isize(n - len + 1) * self.line_height
            }
        }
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

    /// The `n`th drawn row's virtual row in the view's `map`, when it
    /// shows one.
    pub(crate) fn virtual_row<'m>(&self, map: &'m RowMap, n: usize) -> Option<&'m VirtualRow> {
        match *self.rows.get(n)? {
            ViewRow::Virtual { line, index } => map.virtual_row(line, index, self.lines),
            ViewRow::Line { .. } => None,
        }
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
/// its alpha.
pub(crate) fn row_background(role: Role, frame: &Frame<'_>) -> Option<Rgba> {
    let color = crate::popup::role_color(frame.theme, role)?;
    let Rgba([r, g, b, a]) = color;
    Some(Rgba([r, g, b, a / 4]))
}

/// The y of the `n`th line drawn in `area`.
pub(crate) fn line_y(area: Rect, line_height: f32, n: usize) -> f32 {
    area.y + TOP_PADDING + convert::f32_from_usize(n) * line_height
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
        let Some(screen) = Screen::new(editor, self.view, area, frame.line_height) else {
            return;
        };
        if let Some(measured) = self.follow(editor, &screen, area, frame, shaped) {
            out.push((self.view, measured));
        }
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        if let Some(screen) = Screen::new(editor, self.view, area, frame.line_height) {
            self.lines_in(editor, &screen, frame, lines);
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
        if let Some(screen) = Screen::new(editor, self.view, area, frame.line_height) {
            self.render_in(editor, &screen, area, frame, shaped, layer);
        }
    }

    fn caret(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        let screen = Screen::new(editor, self.view, area, frame.line_height)?;
        self.caret_in(editor, &screen, area, frame, shaped)
    }
}

impl EditorPane {
    /// Pushes what a view waiting for the file of a restored session
    /// says in place of its text, when it waits long enough.
    fn waiting_line(self, editor: &Editor, frame: &Frame<'_>, lines: &mut Lines) -> bool {
        if !editor.view_loading(self.view) {
            return false;
        }
        let Some(name) = editor.waiting_name(self.view) else {
            return false;
        };
        let says = format!("opening {name}…");
        let span = ColorSpan {
            bytes: 0..says.len(),
            color: frame.theme.status_inactive_foreground,
            face: Face::Regular,
        };
        lines.push_str_colored(0, &says, [span]);
        true
    }

    /// Pushes the text lines of `screen`, the view's rows.
    pub(crate) fn lines_in(
        self,
        editor: &Editor,
        screen: &Screen,
        frame: &Frame<'_>,
        lines: &mut Lines,
    ) {
        let Some(text) = text_of(editor, self.view) else {
            return;
        };
        let Ok(view) = editor.view(self.view) else {
            return;
        };
        if text.len_chars() == 0 && self.waiting_line(editor, frame, lines) {
            return;
        }
        let table = LineTable::new(text, screen.lines());
        let grid = editor.grid_of_view(self.view);
        let spans = editor.highlights(self.view, screen.lines());
        let mut next = 0;
        for (n, &row) in screen.rows.iter().enumerate() {
            let line = match row {
                ViewRow::Line { line, .. } => line,
                ViewRow::Virtual { line, .. } => {
                    let shown = screen.virtual_row(view.rows(), n);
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
            let (from, to) = (span.byte + b0, span.byte + b1);
            while spans.get(next).is_some_and(|span| span.bytes.end <= from) {
                next += 1;
            }
            let colors = syntax_colors(&spans[next..], from..to, frame).chain(grid_colors(
                grid,
                line,
                content,
                b0..b1,
                frame,
            ));
            push_row(lines, line, span, content, b0..b1, colors);
        }
        let after = end_of_lines(editor, self.view, screen);
        if !after.is_empty() {
            lines.push(0, ELLIPSIS);
        }
        for shown in &after {
            lines.push(shown.line, &end_of_line_text(shown, frame.options.icons));
        }
    }

    /// Draws `screen`, the view's rows in `area`.
    pub(crate) fn render_in(
        self,
        editor: &Editor,
        screen: &Screen,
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
        let table = LineTable::new(text, screen.lines());
        let rows = Rows::new(view, text, shaped, screen, &table, area, frame);
        layer.base.color = frame.theme.background;
        rows.backgrounds(frame, &mut layer.base.quads);
        let selection = view.selection();
        let primary_line = rows
            .table
            .line_of(cursor_position(text, selection.primary()));
        if self.focused {
            for row in rows.rows_of(primary_line) {
                let rect = Rect::new(area.x, row.y, area.width, frame.line_height);
                push_clipped(&mut layer.base.quads, rect, frame.theme.current_line, area);
            }
        }
        if let Some(tint) = editor.grid_tint(self.view) {
            push_clipped(&mut layer.base.quads, area, Rgba(tint.0), area);
        }
        if let Some(grid) = editor.grid_of_view(self.view) {
            rows.grid_marks(grid, frame, layer);
        }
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
        for item in document.diagnostics() {
            if item.start <= to && item.end >= from {
                let color = frame.theme.severity(item.severity);
                let range = (item.start, item.end);
                rows.underline(range, Stroke::Dashed, color, frame, &mut layer.under);
            }
        }
        rows.guides(frame, &mut layer.shapes);
        rows.text(frame, layer);
        let base = screen.rows.len();
        rows.end_of_lines(&end_of_lines(editor, self.view, screen), base, frame, layer);
        if self.focused && !frame.cursor_visible {
            return;
        }
        let insert = editor.mode() == Mode::Insert && self.focused;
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
            }
        }
    }

    /// The primary cursor's block or bar in `screen`, cut to the pane;
    /// `None` when the view is not focused, a prompt or a picker has the
    /// input or the cursor is outside the pane.
    pub(crate) fn caret_in(
        self,
        editor: &Editor,
        screen: &Screen,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        if !self.focused
            || editor.focused_on() != Focus::View(self.view)
            || editor.prompt().is_some()
            || editor.picker().is_some()
            || is_empty(area)
        {
            return None;
        }
        let document = document_of(editor, self.view)?;
        let text = document.text().slice(..);
        let view = editor.view(self.view).ok()?;
        let pos = cursor_position(text, view.selection().primary());
        let line = text.char_to_line(pos);
        let table = LineTable::new(text, line..line + 1);
        let rows = Rows::new(view, text, shaped, screen, &table, area, frame);
        let rect = if editor.mode() == Mode::Insert {
            rows.bar(pos)
        } else {
            rows.block(pos, frame.cell_width)
        }?;
        clipped(rect, area)
    }
}

/// The pieces of an underline over `lo..hi`: the whole span solid, or
/// dashes on the grid of `cell`-wide columns from x zero.
fn strokes(stroke: Stroke, lo: f32, hi: f32, cell: f32) -> Vec<(f32, f32)> {
    if stroke == Stroke::Solid || cell <= 0.0 {
        return vec![(lo, hi)];
    }
    let (first, end) = (
        convert::i64_from_f32((lo / cell).floor()),
        convert::i64_from_f32((hi / cell).ceil()),
    );
    (first..end)
        .filter_map(|k| {
            let left = convert::f32_from_i64(k) * cell;
            let a = (left + cell / 8.0).max(lo);
            let b = (left + cell * 7.0 / 8.0).min(hi);
            (b > a).then_some((a, b))
        })
        .collect()
}

/// What the drawn lines whose last row is drawn show after their text.
fn end_of_lines<'e>(editor: &'e Editor, view: ViewId, screen: &Screen) -> Vec<EndOfLine<'e>> {
    let mut shown = editor
        .end_of_line_diagnostics(view, screen.lines())
        .unwrap_or_default();
    shown.retain(|after| screen.rows_of(after.line).any(|(n, _)| screen.spans[n].2));
    shown
}

/// The severity's icon, the message's first line and how many more
/// diagnostics the line has: `● unused variable (+2)`.
fn end_of_line_text(shown: &EndOfLine<'_>, icons: bool) -> String {
    let icon = Icon::for_severity(shown.severity).show(icons);
    let message = shown.message.trim();
    if shown.more > 0 {
        format!("{icon} {message} (+{})", shown.more)
    } else {
        format!("{icon} {message}")
    }
}

/// `color` at 70 % of its alpha.
fn faded(color: Rgba) -> Rgba {
    let Rgba([r, g, b, a]) = color;
    Rgba([
        r,
        g,
        b,
        u8::try_from(u16::from(a) * 7 / 10).unwrap_or(u8::MAX),
    ])
}

/// The syntax colors of the line text at `bytes` in the document,
/// starting at the first span that may reach it.
fn syntax_colors<'a>(
    spans: &'a [Span],
    bytes: ops::Range<usize>,
    frame: &'a Frame<'_>,
) -> impl Iterator<Item = ColorSpan> + 'a {
    let ops::Range {
        start: from,
        end: to,
    } = bytes;
    spans
        .iter()
        .take_while(move |span| span.bytes.start < to)
        .filter_map(move |span| {
            let bytes = span.bytes.start.max(from) - from..span.bytes.end.min(to) - from;
            if bytes.is_empty() {
                return None;
            }
            frame
                .theme
                .syntax_span(span.highlight.name(), bytes, frame.theme.foreground)
        })
}

/// The grid's colors of row `line`, cut to `bytes` of its content.
fn grid_colors(
    grid: Option<&Grid>,
    line: usize,
    content: RopeSlice<'_>,
    bytes: ops::Range<usize>,
    frame: &Frame<'_>,
) -> impl Iterator<Item = ColorSpan> {
    let ops::Range { start: b0, end: b1 } = bytes;
    grid.map(|grid| crate::grid::colors(grid, line, content, frame))
        .into_iter()
        .flatten()
        .filter_map(move |span| {
            let bytes = span.bytes.start.max(b0) - b0..span.bytes.end.min(b1).max(b0) - b0;
            (!bytes.is_empty()).then_some(ColorSpan { bytes, ..span })
        })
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
    screen: &'a Screen,
    map: &'a RowMap,
    table: &'a LineTable<'a>,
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
    /// The left edge of the char `pos`.
    fn x(&self, pos: usize) -> f32 {
        self.carets.x(pos - self.start)
    }
}

impl<'a> Rows<'a> {
    fn new(
        view: &'a View,
        text: RopeSlice<'a>,
        shaped: &'a Shaped<'a>,
        screen: &'a Screen,
        table: &'a LineTable<'a>,
        area: Rect,
        frame: &Frame<'_>,
    ) -> Self {
        Self {
            text,
            shaped,
            screen,
            map: view.rows(),
            table,
            lines: screen.lines(),
            count: screen.rows.len().min(shaped.len()),
            origin: (area.x - view.left(), line_y(area, frame.line_height, 0)),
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
            let Some(row) = self.screen.virtual_row(self.map, n) else {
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
                    let (x1, x2) = (row.x(a), row.x(b));
                    self.span(&row, x1, x2, color, quads);
                }
                if row.last && to > row.content_end && from < row.end && row.end > row.content_end {
                    let x = row.x(row.content_end);
                    self.span(&row, x, x + frame.cell_width, color, quads);
                }
            }
        }
    }

    /// The changes of a grid's drawn rows: changed cells, added rows and
    /// deleted rows tinted, deleted rows struck through.
    fn grid_marks(&self, grid: &Grid, frame: &Frame<'_>, layer: &mut Layer) {
        for line in self.lines.clone() {
            let state = grid.row_state(line);
            if state == RowState::Read {
                continue;
            }
            let start = self.text.line_to_char(line);
            let whole = || {
                let len =
                    querion_core::position::line_content_len(self.text, line).unwrap_or_default();
                Range::new(start, start + len)
            };
            match state {
                RowState::Read => {}
                RowState::Changed => {
                    for span in grid.changed_cells(line) {
                        let range = Range::new(start + span.start, start + span.end);
                        self.spans(range, frame.theme.grid_changed, frame, &mut layer.under);
                    }
                }
                RowState::Added => {
                    self.spans(whole(), frame.theme.grid_added, frame, &mut layer.under);
                }
                RowState::Deleted => {
                    self.spans(whole(), frame.theme.grid_deleted, frame, &mut layer.under);
                    for row in self.rows_of(line) {
                        let (x1, x2) = (row.x(row.start), row.x(row.content_end));
                        let y = row.y + (self.line_height - STRIKE) / 2.0;
                        let rect = Rect::new(self.origin.0 + x1, y, x2 - x1, STRIKE);
                        push_clipped(&mut layer.over, rect, frame.theme.foreground, self.clip);
                    }
                }
            }
        }
    }

    /// A line under the chars `start..end`, row by row; under one cell
    /// where the range is empty or covers only a line break.
    fn underline(
        &self,
        (start, end): (usize, usize),
        stroke: Stroke,
        color: Rgba,
        frame: &Frame<'_>,
        quads: &mut Vec<Quad>,
    ) {
        let start_line = self.table.line_of(start);
        let first = start_line.max(self.lines.start);
        let last_char = if end > start { end - 1 } else { end };
        let last = self.table.line_of(last_char).min(self.lines.end);
        for line in first..=last {
            for row in self.rows_of(line) {
                let (a, b) = (start.max(row.start), end.min(row.content_end));
                let holds_start = row.start <= start && (start < row.content_end || row.last);
                let (x1, x2) = if a < b {
                    (row.x(a), row.x(b))
                } else if line == start_line && holds_start {
                    let at = start.clamp(row.start, row.content_end);
                    (row.x(at), row.x(at) + frame.cell_width)
                } else {
                    continue;
                };
                let y = row.y + self.line_height - UNDERLINE;
                let (lo, hi) = (x1.min(x2), x1.max(x2));
                for (a, b) in strokes(stroke, lo, hi, frame.cell_width) {
                    let rect = Rect::new(self.origin.0 + a, y, b - a, UNDERLINE);
                    push_clipped(quads, rect, color, self.clip);
                }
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

    /// The drawn rows' text.
    fn text(&self, frame: &Frame<'_>, layer: &mut Layer) {
        if self.count == 0 {
            return;
        }
        let first = self.shaped.lines().start;
        layer.text.push(TextRun {
            lines: first..first + self.count,
            origin: (self.origin.0, self.y_of(0)),
            clip: self.clip,
            color: frame.theme.foreground,
        });
    }

    /// Each line's diagnostic after its last row's text, the frame's
    /// line `base` the `…` and those after it the texts in order: two
    /// cells after the text, cut with `…` at the pane's right edge, left
    /// out with less than [`END_OF_LINE_ROOM`] cells there.
    fn end_of_lines(
        &self,
        shown: &[EndOfLine<'_>],
        base: usize,
        frame: &Frame<'_>,
        layer: &mut Layer,
    ) {
        let Some(ellipsis) = self.shaped.get(base).filter(|_| !shown.is_empty()) else {
            return;
        };
        let first = self.shaped.lines().start;
        let right = self.clip.x + self.clip.width;
        for (k, after) in shown.iter().enumerate() {
            let n = base + 1 + k;
            let Some(line) = self.shaped.get(n) else {
                continue;
            };
            let Some(row) = self.rows_of(after.line).into_iter().find(|row| row.last) else {
                continue;
            };
            let x = self.origin.0 + row.x(row.content_end) + END_OF_LINE_GAP * frame.cell_width;
            let room = right - x;
            if room < END_OF_LINE_ROOM * frame.cell_width {
                continue;
            }
            let color = faded(frame.theme.severity(after.severity));
            let width = if line.width() <= room {
                room
            } else {
                let carets = line.carets();
                let fits = room - ellipsis.width();
                let mut cut = carets.offset(fits);
                while cut > 0 && carets.x(cut) > fits {
                    cut -= 1;
                }
                let end = carets.x(cut);
                layer.text.push(TextRun {
                    lines: first + base..first + base + 1,
                    origin: (x + end, row.y),
                    clip: self.clip,
                    color,
                });
                end
            };
            let Some(clip) = clipped(Rect::new(x, row.y, width, self.line_height), self.clip)
            else {
                continue;
            };
            layer.text.push(TextRun {
                lines: first + n..first + n + 1,
                origin: (x, row.y),
                clip,
                color,
            });
        }
    }

    /// The guides of each drawn virtual row, from its shaped text, in
    /// their roles' colors.
    fn guides(&self, frame: &Frame<'_>, shapes: &mut Vec<Shape>) {
        for n in 0..self.count {
            let Some(row) = self
                .screen
                .virtual_row(self.map, n)
                .filter(|row| !row.guides.is_empty())
            else {
                continue;
            };
            let Some(carets) = self.shaped.get(n).map(|line| line.carets()) else {
                continue;
            };
            let top = self.y_of(n);
            for guide in &row.guides {
                let Some(color) = crate::popup::role_color(frame.theme, guide.role) else {
                    continue;
                };
                let at = row
                    .text
                    .get(..guide.byte)
                    .map_or(0, |text| text.chars().count());
                let pen = Pen {
                    color,
                    scale: frame.scale,
                    clip: self.clip,
                };
                let cells = Cells {
                    edges: [0, 1, 2].map(|k| self.origin.0 + carets.x(at + k)),
                    top,
                    height: self.line_height,
                };
                pen.draw(guide.guide, cells, shapes);
            }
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
    use std::fmt::Write;
    use std::path::PathBuf;

    use querion_core::Rope;
    use querion_editor::{Block, BlockSource, Measure, Request};

    use super::*;

    #[test]
    fn dashes_sit_on_the_cell_grid_and_are_cut_to_the_range() {
        assert_eq!(strokes(Stroke::Solid, 3.0, 17.0, 8.0), [(3.0, 17.0)]);
        assert_eq!(
            strokes(Stroke::Dashed, 8.0, 24.0, 8.0),
            [(9.0, 15.0), (17.0, 23.0)]
        );
        assert_eq!(
            strokes(Stroke::Dashed, 12.0, 18.0, 8.0),
            [(12.0, 15.0), (17.0, 18.0)]
        );
        assert_eq!(strokes(Stroke::Dashed, 15.0, 17.0, 8.0), []);
        assert_eq!(strokes(Stroke::Dashed, 0.0, 4.0, 0.0), [(0.0, 4.0)]);
        let cell = 8.4;
        let dashes = strokes(Stroke::Dashed, 0.0, 100.0 * cell, cell);
        assert_eq!(dashes.len(), 100);
        for (k, &(a, b)) in dashes.iter().enumerate() {
            let left = convert::f32_from_usize(k) * cell;
            assert!((a - left - cell / 8.0).abs() < 1e-3, "{k}: {a}");
            assert!((b - a - cell * 0.75).abs() < 1e-3, "{k}: {b}");
        }
    }

    /// Rust nested four deep, every tenth line too long for one row,
    /// some lines ending in CR LF, over many rope chunks.
    fn nested() -> String {
        let mut text = String::from("mod m {\n");
        for n in 0..60 {
            text.push_str("    fn f() {\n        if a {\n            match b {\r\n");
            for k in 0..8 {
                if k == 3 {
                    let _ = writeln!(text, "                call({});", "x, ".repeat(30 + n));
                } else {
                    text.push_str("                call(1, 2);\n");
                }
            }
            text.push_str("            }\n        }\n    }\n");
        }
        text.push_str("}\n");
        text
    }

    fn editor_of(text: &str, wrap: bool) -> (Editor, ViewId) {
        let mut editor = Editor::with_builtin_commands();
        let empty = editor.focused_view().document();
        let document = editor.open_document(Rope::from_str(text), Some(PathBuf::from("/p/m.rs")));
        editor.open_view(document).expect("a view");
        editor.close_document(empty).expect("closed scratch");
        editor.set_measure(Measure::cells(8.0, 4));
        editor.set_soft_wrap(wrap);
        for request in editor.take_requests() {
            if let Request::Parse {
                document,
                version,
                grammar,
                text,
                old,
            } = request
            {
                let tree = querion_syntax::parse(grammar, &text, old.as_ref()).expect("a tree");
                assert!(editor.parse_result(document, version, tree, None).is_ok());
            }
        }
        let view = editor.focused();
        editor.set_view_size(view, 30, 60).expect("sized");
        editor.set_view_width(view, 480.0).expect("width");
        let virtual_rows = [5, 6, 40, 200]
            .into_iter()
            .map(|line| Block {
                line,
                rows: vec![VirtualRow::default(); 2],
            })
            .collect();
        editor
            .set_blocks(view, BlockSource::Test, virtual_rows)
            .expect("blocks");
        (editor, view)
    }

    #[test]
    fn screens_from_a_line_table_equal_screens_from_the_rope() {
        let text = nested();
        assert!(Rope::from_str(&text).chunks().count() > 10);
        let area = Rect::new(0.0, 0.0, 480.0, 610.0);
        for wrap in [false, true] {
            let (mut editor, view) = editor_of(&text, wrap);
            let mut parts = false;
            loop {
                let screen = Screen::new(&editor, view, area, 20.0).expect("a screen");
                let layout = editor.view_rows(view).expect("rows");
                let top = layout.clamp(editor.view(view).expect("a view").anchor());
                assert_eq!(
                    screen,
                    Screen::from_layout(&layout, top, area, 20.0),
                    "wrap {wrap}, top {top:?}"
                );
                parts |= screen
                    .rows
                    .iter()
                    .any(|row| matches!(row, ViewRow::Line { part: 1.., .. }));
                if !editor.scroll_view(view, 7).expect("scrolled") {
                    break;
                }
            }
            assert_eq!(parts, wrap, "wrap {wrap}");
        }
    }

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
